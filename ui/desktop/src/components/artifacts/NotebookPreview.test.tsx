import { readFileSync } from 'node:fs';
import { render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { GENERATED_THEMES, THEME_FAMILY_IDS } from '../../styles/themes.generated';
import NotebookPreview from './NotebookPreview';
import type { ArtifactFilePreview } from './artifactTypes';
import { PREVIEW_COPY } from './copy';
import { installViewerElectron, resetViewersForTests, showFile } from './viewers/viewerTestKit';

const { copied } = vi.hoisted(() => ({ copied: vi.fn(async (_text: string) => true) }));
vi.mock('../../utils/clipboard', () => ({ copyToClipboard: copied }));

function notebookFile(text: string) {
  return {
    kind: 'text',
    title: 'analysis.ipynb',
    path: '/work/analysis.ipynb',
    mimeType: 'application/x-ipynb+json',
    text,
    size: text.length,
    found: true,
  } satisfies Extract<ArtifactFilePreview, { kind: 'text' | 'html' }>;
}

describe('NotebookPreview', () => {
  it('renders markdown, code, execution output, images, and sandboxed HTML', () => {
    const text = JSON.stringify({
      metadata: { kernelspec: { display_name: 'Python 3', language: 'python' } },
      cells: [
        { cell_type: 'markdown', source: ['# Expression analysis\n', 'A notebook summary.'] },
        {
          cell_type: 'code',
          execution_count: 4,
          source: ['print("ready")\n'],
          outputs: [
            { output_type: 'stream', text: ['ready\n'] },
            { output_type: 'display_data', data: { 'image/png': 'aGVsbG8=' } },
            { output_type: 'display_data', data: { 'text/html': '<strong>HTML result</strong>' } },
          ],
        },
      ],
    });

    resetViewersForTests();
    installViewerElectron();
    showFile(notebookFile(text));

    expect(screen.getByRole('heading', { name: 'Expression analysis' })).toBeInTheDocument();
    expect(screen.getByText('ready')).toBeInTheDocument();
    expect(screen.getByAltText('Notebook output')).toHaveAttribute(
      'src',
      'data:image/png;base64,aGVsbG8='
    );
    const htmlOutput = screen.getByLabelText('HTML notebook output');
    expect(htmlOutput).toHaveAttribute('sandbox', 'allow-scripts allow-downloads');
    expect(htmlOutput.getAttribute('srcdoc')).toContain('<strong>HTML result</strong>');
    expect(htmlOutput.getAttribute('srcdoc')).toContain("default-src 'none'");
  });

  // panel.md 8.2: Preview and Raw, Copy of what is read, and no count or kernel in the bar.
  it('is read as cells or as its file, and copies the one that shows', async () => {
    resetViewersForTests();
    installViewerElectron();
    const text = JSON.stringify({
      cells: [
        { cell_type: 'markdown', source: ['# Expression analysis'] },
        { cell_type: 'code', source: ['x <- 1\n', 'x\n'], outputs: [] },
        { cell_type: 'code', source: [], outputs: [] },
      ],
    });
    const shown = showFile(notebookFile(text));
    expect(shown.bar()?.view?.options.map((option) => option.label)).toEqual([
      PREVIEW_COPY.preview,
      PREVIEW_COPY.raw,
    ]);
    await shown.bar()!.copy!.run();
    expect(copied).toHaveBeenLastCalledWith('# Expression analysis\n\nx <- 1\nx', null);
    shown.choose('raw');
    expect(screen.queryByRole('heading', { name: 'Expression analysis' })).toBeNull();
    await shown.bar()!.copy!.run();
    expect(copied).toHaveBeenLastCalledWith(text, null);
  });

  it('shows the line a link names, in its file', () => {
    resetViewersForTests();
    installViewerElectron();
    const shown = showFile(notebookFile('{\n  "cells": []\n}'), {}, 2);
    expect(shown.bar()?.view?.value).toBe('raw');
    expect(
      shown.container.querySelector('[data-source-line="2"][aria-current="location"]')
    ).toHaveTextContent('"cells"');
  });

  // IRkernel declares its language as `R`; Prism's registry is case-sensitive,
  // so these cells used to render as plain text.
  it('highlights an R-kernel notebook', () => {
    const { container } = render(
      <ThemeProvider>
        <NotebookPreview
          file={notebookFile(
            JSON.stringify({
              metadata: { kernelspec: { language: 'R' }, language_info: { name: 'R' } },
              cells: [{ cell_type: 'code', source: ['x <- TRUE\n', 'y <- 15'], outputs: [] }],
            })
          )}
          resolvedTheme="light"
        />
      </ThemeProvider>
    );
    // Plain text renders no token spans; the R grammar does (`TRUE`, `15`).
    expect(container.querySelector('section[aria-label="Code cell 1"] code .token')).not.toBeNull();
    // No cell cards: the source sits in the paper well, the prompt in the margin.
    expect(
      container.querySelector('section[aria-label="Code cell 1"] .br-paper-well')
    ).not.toBeNull();
  });

  it('restates the light selection tint inside the sandboxed output', () => {
    render(
      <ThemeProvider>
        <NotebookPreview
          file={notebookFile(
            JSON.stringify({
              cells: [
                {
                  cell_type: 'code',
                  source: ['df'],
                  outputs: [
                    {
                      output_type: 'execute_result',
                      data: { 'text/html': '<table border="1"></table>' },
                    },
                  ],
                },
              ],
            })
          )}
          resolvedTheme="light"
        />
      </ThemeProvider>
    );
    const srcdoc = screen.getByLabelText('HTML notebook output').getAttribute('srcdoc') ?? '';
    expect(srcdoc).toContain('::selection{background:rgba(207,109,71,0.24)}');
  });

  it('shows a readable error for malformed notebook JSON', () => {
    render(
      <ThemeProvider>
        <NotebookPreview file={notebookFile('{broken')} resolvedTheme="light" />
      </ThemeProvider>
    );

    expect(screen.getByText(/could not preview this notebook/i)).toBeInTheDocument();
  });
});

describe('NotebookPreview HTML output theming', () => {
  afterEach(() => localStorage.clear());

  const htmlOutputNotebook = JSON.stringify({
    cells: [
      {
        cell_type: 'code',
        source: ['df.head()\n'],
        outputs: [{ output_type: 'display_data', data: { 'text/html': '<table></table>' } }],
      },
    ],
  });

  function srcdocFor(family: string, resolvedTheme: 'light' | 'dark', text = htmlOutputNotebook) {
    localStorage.setItem('theme_family', family);
    const view = render(
      <ThemeProvider>
        <NotebookPreview file={notebookFile(text)} resolvedTheme={resolvedTheme} />
      </ThemeProvider>
    );
    const srcdoc = screen.getByLabelText('HTML notebook output').getAttribute('srcdoc') ?? '';
    view.unmount();
    return srcdoc;
  }

  it('embeds only the local faces needed by each output and follows text size', () => {
    const code = htmlOutputNotebook.replace('<table></table>', '<pre>n = 3</pre>');
    const payloads = (doc: string) =>
      [...doc.matchAll(/data:font\/woff2;base64,([\w+/=]+)/g)].map((match) => match[1]);
    const font = (name: string) =>
      readFileSync(`public/fonts/files/${name}-latin-wght-normal.woff2`, 'base64');
    expect(payloads(srcdocFor('parchment', 'light'))).toEqual([font('schibsted-grotesk')]);
    expect(payloads(srcdocFor('alma-mater', 'light', code))).toEqual([font('jetbrains-mono')]);
    localStorage.setItem('biorouter:text-size', 'large');
    const alma = srcdocFor('alma-mater', 'dark');
    expect(payloads(alma)).toEqual([]);
    expect(alma).toContain('font:calc(14px * 1.15)/calc(20px * 1.15) "Helvetica Neue"');
  });

  // A notebook's `text/html` output is sandboxed under `default-src 'none'`, so
  // it cannot read the app stylesheet and has to be handed literal hexes. Those
  // hexes used to be one hardcoded light/dark pair, which painted every family
  // Parchment. Assert they come from the ACTIVE family's generated tokens.
  it.each(THEME_FAMILY_IDS)('paints the %s ground and ink in both modes', (family) => {
    for (const mode of ['light', 'dark'] as const) {
      const { background, foreground, border } = GENERATED_THEMES[family][mode].surface;
      const srcdoc = srcdocFor(family, mode);
      expect(srcdoc).toContain(`background:${background}`);
      expect(srcdoc).toContain(`color:${foreground}`);
      expect(srcdoc).toContain(`1px solid ${border}`);
    }
  });

  it('takes out of an output what would run, load or link, and keeps what is drawn', () => {
    const output = [
      '<style scoped>.dataframe td{vertical-align:top}</style>',
      '<table onclick="go()"><tr><td>APOE</td></tr></table><script>go()</script>',
      '<img src="https://track.test/p.png" onerror="go()" alt="plot"><img src="data:image/png;base64,AA==">',
      '<a href="javascript:go()">Report</a><svg><a xlink:href="javascript:go()"><text>GFAP</text></a></svg>',
      '<noscript><p title="</noscript><img src=x onerror=go()>">x</p></noscript>',
      '<iframe srcdoc="<script>go()</script>"></iframe><form action="https://track.test"><input></form>',
    ].join('');
    const srcdoc = srcdocFor(
      'parchment',
      'light',
      JSON.stringify({
        cells: [{ cell_type: 'code', source: [], outputs: [{ data: { 'text/html': output } }] }],
      })
    );
    const shown = new DOMParser().parseFromString(srcdoc, 'text/html').querySelector('.output')!;
    expect(shown.innerHTML).not.toMatch(/go\(|track\.test|javascript:/);
    expect(shown.querySelector('script, iframe, form, input, noscript')).toBeNull();
    expect(shown.textContent).toContain('APOE');
    expect(shown.textContent).toContain('Report');
    expect(shown.textContent).toContain('GFAP');
    expect(shown.querySelector('style')?.textContent).toContain('vertical-align:top');
    expect(shown.querySelectorAll('img')[1].getAttribute('src')).toBe('data:image/png;base64,AA==');
  });

  it('renders a distinct dark notebook for every family', () => {
    const rendered = THEME_FAMILY_IDS.map((family) => srcdocFor(family, 'dark'));
    expect(new Set(rendered).size).toBe(THEME_FAMILY_IDS.length);
  });

  it.each(['light', 'dark'] as const)('uses Alma Mater’s teal selection in %s mode', (mode) => {
    const tint = mode === 'light' ? 'rgba(22,160,172,0.18)' : 'rgba(93,191,197,0.18)';
    expect(srcdocFor('alma-mater', mode)).toContain(`::selection{background:${tint}}`);
  });

  it('keeps the strict sandbox and CSP while theming', () => {
    const frame = (() => {
      localStorage.setItem('theme_family', 'roche-limit');
      render(
        <ThemeProvider>
          <NotebookPreview file={notebookFile(htmlOutputNotebook)} resolvedTheme="dark" />
        </ThemeProvider>
      );
      return screen.getByLabelText('HTML notebook output');
    })();

    // Scripts run there for Biorouter's own reporters (its text can be selected), never the
    // output's, which are gone ("takes out of an output what would run"). No origin, no network.
    expect(frame).toHaveAttribute('sandbox', 'allow-scripts allow-downloads');
    const srcdoc = frame.getAttribute('srcdoc') ?? '';
    expect(srcdoc).toContain("default-src 'none'");
    expect(srcdoc).toContain("style-src 'unsafe-inline'");
    expect(srcdoc).toContain('font-src data:');
    expect(srcdoc).toContain("connect-src 'none'");
    // A separate document: the renderer's orange selection and the app's one
    // table (spec section 0, filled under R-27: a subtle fill with a transparent
    // border, top rules only between rows) are restated inside it, since it
    // cannot load main.css. pandas writes `<table border="1">`: the table's own
    // border replaces it, and every cell is cleared before its top rule. The
    // dark tint is the renderer's: #e8895f at 24%.
    expect(srcdoc).toContain('::selection{background:rgba(232,137,95,0.24)}');
    expect(srcdoc).toContain('table{border:1px solid transparent;background:');
    expect(srcdoc).toContain('td,th{border:0;border-top:1px solid');
    expect(srcdoc).toContain('font-weight:400');
  });

  it.each(THEME_FAMILY_IDS)(
    'uses the exact %s table fill and selection in both modes',
    (family) => {
      for (const mode of ['light', 'dark'] as const) {
        const { fill, selection } = GENERATED_THEMES[family][mode].surface;
        const srcdoc = srcdocFor(family, mode);
        expect(srcdoc).toContain(
          `table{border:1px solid transparent;background:${fill};background-clip:padding-box`
        );
        expect(srcdoc).toContain(`::selection{background:${selection}}`);
        expect(srcdoc).toContain('thead th{color:');
        expect(srcdoc).not.toMatch(/thead th\{background/);
        expect(srcdoc).toContain('@media (forced-colors:active){table{border-color:CanvasText}}');
      }
    }
  );
});
