import { screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { GENERATED_THEMES, THEME_FAMILY_IDS } from '../../../styles/themes.generated';
import { PREVIEW_COPY } from '../copy';
import { panelStore } from '../panel/panelStore';
import { MAX_TABLE_ROWS } from './CodeBlock';
import { VIEWER_COPY } from './viewerCopy';
import { installViewerElectron, resetViewersForTests, showFile, textFile } from './viewerTestKit';

const { copied } = vi.hoisted(() => ({ copied: vi.fn(async (_text: string) => true) }));
vi.mock('../../../utils/clipboard', () => ({ copyToClipboard: copied }));

/** The `rgb(r, g, b)` spelling jsdom reports for an inline `#rrggbb` colour. */
function hexToRgb(hex: string) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  return `rgb(${r}, ${g}, ${b})`;
}

const tokens = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>('.br-paper-code code .token')].filter(
    (token) => token.textContent
  );
const atLine = (container: HTMLElement, line: number) =>
  container.querySelector(`[data-source-line="${line}"][aria-current="location"]`);

beforeEach(() => {
  resetViewersForTests();
  installViewerElectron();
  copied.mockClear();
});

describe('a text file’s bar', () => {
  // panel.md 8.2: a view switch where there are two ways to read it, Copy, and the file's menu.
  it.each([
    ['report.md', '# Findings', [PREVIEW_COPY.preview, PREVIEW_COPY.raw]],
    ['genes.csv', 'gene\nMYC', [PREVIEW_COPY.table, PREVIEW_COPY.raw]],
    ['page.html', '<p>Hello</p>', [PREVIEW_COPY.preview, PREVIEW_COPY.raw]],
    ['analysis.sql', 'select 1;', undefined],
  ])('offers for %s what that kind can do', (name, text, views) => {
    const shown = showFile(textFile(`/w/${name}`, text));
    expect(shown.bar()?.view?.options.map((option) => option.label)).toEqual(views);
    expect(shown.bar()?.copy?.label).toBe(VIEWER_COPY.copyText);
    expect(shown.more().slice(0, 3)).toEqual([
      VIEWER_COPY.openInDefaultApp,
      PREVIEW_COPY.revealInFinder,
      VIEWER_COPY.copyPath,
    ]);
  });

  it('can zoom what is drawn as a page, in the items a website has', () => {
    const zoom = [PREVIEW_COPY.zoomOut, VIEWER_COPY.actualSize(100), PREVIEW_COPY.zoomIn];
    const page = showFile(textFile('/w/page.html', '<p>Hello</p>'));
    expect(page.more().slice(3)).toEqual(zoom);
    page.choose('raw');
    expect(page.more()).toHaveLength(3);
    page.unmount();
    const text = showFile(textFile('/w/report.md', '# Findings'));
    expect(text.more()).toHaveLength(3);
  });

  it('copies the file’s text in either view, and its path', async () => {
    const shown = showFile(textFile('/w/report.md', '# Findings\n\n412 genes.'));
    await expect(shown.bar()!.copy!.run()).resolves.toBe(true);
    shown.choose('raw');
    await shown.bar()!.copy!.run();
    expect(copied.mock.calls.map(([text]) => text)).toEqual([
      '# Findings\n\n412 genes.',
      '# Findings\n\n412 genes.',
    ]);
    shown.item(VIEWER_COPY.copyPath).run();
    expect(copied).toHaveBeenLastCalledWith('/w/report.md', null);
  });

  it('states no count anywhere but a capped table’s corner', () => {
    const shown = showFile(textFile('/w/analysis.R', 'library(ggplot2)\nggsave("volcano.png")\n'));
    expect(shown.container).not.toHaveTextContent(/lines?\b/);
  });
});

describe('a text file', () => {
  it('renders a written markdown report as prose, with the raw text one click away', async () => {
    const { container, choose, bar } = showFile(
      textFile('/w/report.md', '# Findings\n\n412 genes pass **FDR < 0.05**.')
    );
    // Rendered, not raw: the heading is an <h1>, not a literal "# Findings".
    expect(await screen.findByRole('heading', { name: 'Findings' })).toBeInTheDocument();
    expect(screen.getByText('FDR < 0.05').tagName).toBe('STRONG');
    // No front matter, so the body's `# Findings` is the document's title.
    expect(container.querySelector('.br-paper-doc > .br-paper-prose')).not.toHaveAttribute(
      'data-demote-h1'
    );
    choose('raw');
    expect(bar()?.view?.value).toBe('raw');
    expect(screen.queryByRole('heading', { name: 'Findings' })).not.toBeInTheDocument();
    expect(container.textContent).toContain('# Findings');
    // Only a switch fades the incoming view in; a file that opens does not.
    expect(container.querySelector('.br-preview-view')).toHaveAttribute('data-enter');
  });

  // Prism's bundled `csv` grammar has two token kinds, so a raw results table rendered in one
  // colour. The raw grammars (styles/prismGrammars.ts) give the header, quoted strings, a missing
  // value and the delimiter their own stops, and leave numbers in ink: a column of amber digits is
  // a wall, not a hint.
  it('highlights a raw CSV by structure and leaves its numbers in ink', () => {
    const { container, choose } = showFile(
      textFile(
        '/w/deseq.csv',
        'gene,baseMean,padj,description\nMYC,1204.5,1.2e-03,"proto-oncogene, bHLH"\nCDK4,980,NA,"cyclin dependent kinase 4"\n'
      )
    );
    choose('raw');
    const colours = new Set(
      tokens(container)
        .map((token) => token.style.color)
        .filter(Boolean)
    );
    expect(colours.size, [...colours].join(' ')).toBeGreaterThanOrEqual(4);
    const numberInks = new Set(
      THEME_FAMILY_IDS.flatMap((family) =>
        (['light', 'dark'] as const).map((mode) =>
          hexToRgb(GENERATED_THEMES[family][mode].syntax.number)
        )
      )
    );
    for (const token of tokens(container)) {
      expect(numberInks.has(token.style.color), `"${token.textContent}" is number-coloured`).toBe(
        false
      );
    }
  });

  it('highlights a raw TSV, which Prism has no grammar for', () => {
    const { container, choose } = showFile(
      textFile('/w/samples.tsv', 'sample\tcondition\nS1\ttumour\nS2\tNA\n')
    );
    choose('raw');
    expect(tokens(container).length).toBeGreaterThan(0);
  });

  it('highlights a .txt that is really a run log', () => {
    const { container } = showFile(
      textFile(
        '/w/run.txt',
        '2026-09-14 08:05:51 INFO  [nextflow] Launching\n' +
          '2026-09-14 08:31:13 WARN  [process] retrying\n' +
          '2026-09-14 08:48:05 ERROR [multiqc] truncated\n'
      )
    );
    // As `text` this rendered zero token spans; the log grammar marks the levels.
    expect(tokens(container).length).toBeGreaterThan(2);
  });

  it('renders an HTML file in its sandbox, and its source on Raw', async () => {
    const { container, choose } = showFile(
      textFile('/w/report.html', '<!doctype html><html><body><h1>Volcano</h1></body></html>')
    );
    await waitFor(() =>
      expect(container.querySelector('iframe')).toHaveAttribute(
        'sandbox',
        'allow-scripts allow-downloads'
      )
    );
    choose('raw');
    expect(container.querySelector('iframe')).toBeNull();
    expect(container.textContent).toContain('<h1>Volcano</h1>');
  });

  it('says in its corner how much of a long table shows, and why', () => {
    const rows = MAX_TABLE_ROWS + 120;
    const body = Array.from({ length: rows }, (_, row) => `GENE${row},${row}`).join('\n');
    const { choose } = showFile(textFile('/w/big.csv', `gene,count\n${body}\n`));
    const shownRows = PREVIEW_COPY.rowsShown(MAX_TABLE_ROWS, rows);
    expect(screen.getByTestId('artifact-rows-shown')).toHaveTextContent(shownRows);
    expect(screen.getByRole('button', { name: `About ${shownRows}` })).toHaveAccessibleDescription(
      PREVIEW_COPY.rowsCapHint(120)
    );
    // The text has every row.
    choose('raw');
    expect(screen.queryByTestId('artifact-rows-shown')).toBeNull();
  });
});

describe('how a text file was looked at', () => {
  it('opens each file rendered, whatever the last one was set to', () => {
    const first = showFile(textFile('/w/report.md', '# Findings\n'));
    first.choose('raw');
    first.unmount();
    const second = showFile(textFile('/w/genes.csv', 'gene,log2fc\nMYC,2.4\n'));
    expect(screen.getByRole('table')).toBeInTheDocument();
    expect(second.bar()?.view?.value).toBe('preview');
  });

  it('comes back on Raw when that is how the tab was left', () => {
    const file = textFile('/w/report.md', '# Findings\n');
    const first = showFile(file);
    first.choose('raw');
    first.unmount();
    expect(panelStore.view(first.entryId).mode).toBe('raw');
    expect(showFile(file).bar()?.view?.value).toBe('raw');
  });

  it('keeps each view’s own scroll, and the entry the front one’s', () => {
    const scrollTo = vi.fn();
    Object.defineProperty(Element.prototype, 'scrollTo', { configurable: true, value: scrollTo });
    const shown = showFile(textFile('/w/report.md', '# Findings\n'));
    const scroller = shown.container.querySelector<HTMLElement>('[data-preview-scroller]')!;
    scroller.scrollTop = 140;
    shown.choose('raw');
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 0, left: 0 });
    expect(panelStore.view(shown.entryId).scroll).toEqual({ top: 0, left: 0 });
    scroller.scrollTop = 30;
    shown.choose('preview');
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 140, left: 0 });
    expect(panelStore.view(shown.entryId).scroll).toEqual({ top: 140, left: 0 });
  });

  it.each(['report.md', 'report.csv', 'report.html'])(
    'shows the line an opening names, in Raw: %s',
    (name) => {
      const file = textFile(`/w/${name}`, 'first_sentinel\nsecond_sentinel');
      const shown = showFile(file, {}, 2);
      expect(shown.bar()?.view?.value).toBe('raw');
      expect(atLine(shown.container, 2)).toHaveTextContent('second_sentinel');
      expect(shown.container.querySelector('iframe')).toBeNull();
      // The person's own choice then stands, until the next line.
      shown.choose('preview');
      expect(shown.bar()?.view?.value).toBe('preview');
    }
  );

  it('goes to the line an open tab is sent to, and to the same one again', () => {
    const shown = showFile(textFile('/w/report.md', '# One\ntwo\nthree\n'));
    shown.goTo({ line: 3 });
    expect(shown.bar()?.view?.value).toBe('raw');
    expect(atLine(shown.container, 3)).toHaveTextContent('three');
    shown.goTo({ line: 2 });
    expect(atLine(shown.container, 2)).toHaveTextContent('two');
    expect(atLine(shown.container, 3)).toBeNull();
    shown.choose('preview');
    shown.goTo({ line: 2 });
    expect(shown.bar()?.view?.value).toBe('raw');
  });

  it('says in its corner when the line is past the end', () => {
    showFile(textFile('/w/analysis.R', 'x <- 1\n'), {}, 40);
    expect(within(document.body).getByRole('status')).toHaveTextContent(
      PREVIEW_COPY.lineOutsideFile
    );
  });
});
