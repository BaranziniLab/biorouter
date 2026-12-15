import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../contexts/ThemeContext';
import MarkdownContent from './MarkdownContent';
import { useRef, type ReactElement } from 'react';
import { QuotedTextSelection, textSelectedInside, useTextSelection } from './QuotedTextSelection';
import { selectionSort, sourceWithSort } from './tableSortSelection';
import { onQuotedText, quoteReference } from '../utils/quotedText';
import { PREVIEW_SELECTION_MESSAGE_TYPE } from '../utils/previewTextSelection';
import DelimitedTable from './artifacts/DelimitedTable';
import PanelViewer from './artifacts/ArtifactViewer';
import { PREVIEW_COPY } from './artifacts/copy';
import {
  useLayoutEffect as useShimLayoutEffect,
  useState as useShimState,
  type ComponentProps as ShimProps,
} from 'react';
import { beforeEach as beforeEachShim } from 'vitest';
import type { ArtifactSource as ShimSource } from './artifacts/artifactTypes';
import { resetPanelStoreForTests } from './artifacts/panel/panelStore';
import { openSourceInPanel } from './artifacts/panel/usePanel';
import { resetPageHostForTests } from './artifacts/web/pageHost';

/**
 * The chat whose side panel this test draws: a new chat for each test, so a viewer an earlier
 * test left mounted (one that timed out) draws its own chat and not this one.
 */
let TEST_PANEL: `chat:${string}` = 'chat:viewer-test-0';
let testPanelSerial = 0;

/**
 * The panel as a chat shows it: `artifact` opened in the chat's panel the way BaseChat opens a
 * card from the transcript, and the viewer drawing that panel's tabs from the store.
 */
function ArtifactViewer({
  artifact,
  onOpenArtifact: _onOpenArtifact,
  ...props
}: Omit<ShimProps<typeof PanelViewer>, 'panelKey'> & {
  artifact: ShimSource | null;
  onOpenArtifact?: (artifact: ShimSource) => void;
}) {
  // The chat this viewer mounted with stays its chat.
  const [panelKey] = useShimState(() => TEST_PANEL);
  useShimLayoutEffect(() => {
    if (artifact) openSourceInPanel(panelKey, artifact);
  }, [artifact, panelKey]);
  return <PanelViewer panelKey={panelKey} {...props} />;
}

beforeEachShim(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  TEST_PANEL = `chat:viewer-test-${++testPanelSerial}`;
});

afterEach(() => {
  document.getSelection()?.removeAllRanges();
  cleanup();
  vi.unstubAllGlobals();
});

const displayed = (column = 0) =>
  Array.from(
    screen.getByRole<HTMLTableElement>('table').tBodies[0].rows,
    (row) => row.cells[column].textContent
  );

const markdown = [
  '| **Sample** | Score |',
  '| :--- | ---: |',
  '| A10 | 1,200 |',
  '| B | null |',
  '| A2 | −0.5 |',
  '| C | 2e-2 |',
  '| D | *2%* |',
  '| E | |',
].join('\n');

describe('sorting a table without changing its source', () => {
  it.each(['chat', 'document'] as const)(
    'cycles a %s table by keyboard, with ties stable and missing values last',
    async (variant) => {
      const user = userEvent.setup();
      render(<MarkdownContent content={markdown} variant={variant} />);
      const sort = screen.getByRole('button', { name: 'Sort by Score ascending' });
      const header = screen.getByRole('columnheader', { name: 'Score' });
      const original = ['A10', 'B', 'A2', 'C', 'D', 'E'];
      expect(displayed()).toEqual(original);
      const first = screen.getByRole('cell', { name: 'A10' });
      sort.focus();
      await user.keyboard('{Enter}');
      expect(header).toHaveAttribute('aria-sort', 'ascending');
      expect(sort).toHaveFocus();
      expect(displayed()).toEqual(['A2', 'C', 'D', 'A10', 'B', 'E']);
      expect(screen.getByText('2%').tagName).toBe('EM');
      expect(screen.getByRole('cell', { name: '2e-2' })).toHaveStyle({ textAlign: 'right' });
      await user.keyboard(' ');
      expect(header).toHaveAttribute('aria-sort', 'descending');
      expect(displayed()).toEqual(['A10', 'C', 'D', 'A2', 'B', 'E']);
      expect(sort).toHaveAccessibleName('Restore original row order');
      await user.keyboard('{Enter}');
      expect(header).not.toHaveAttribute('aria-sort');
      expect(displayed()).toEqual(original);
      expect(screen.getByRole('cell', { name: 'A10' })).toBe(first);
      await user.click(screen.getByRole('button', { name: 'Sort by Sample ascending' }));
      expect(displayed()).toEqual(['A2', 'A10', 'B', 'C', 'D', 'E']);
      await user.click(sort);
      expect(screen.getByRole('columnheader', { name: 'Sample' })).not.toHaveAttribute('aria-sort');
      expect(header).toHaveAttribute('aria-sort', 'ascending');

      const selection = document.getSelection()!;
      selection.selectAllChildren(header);
      expect(textSelectedInside(screen.getByRole('table'))).toBe('Score');
      selection.selectAllChildren(first);
      expect(textSelectedInside(screen.getByRole('table'))).toBe('A10');
    }
  );

  it('preserves interactive Markdown and never flattens it into a sort key', () => {
    render(
      <MarkdownContent content={'| Name |\n| --- |\n| [Docs](https://example.org) |\n| Sample |'} />
    );
    expect(screen.getByRole('link', { name: 'Docs' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Sort by/ })).toBeNull();
  });

  it('keeps the original file row numbers and cap, disambiguates headers and resets on a file change', () => {
    const rows = [
      ['Value', 'Value'],
      ['Z', '10'],
      ['X', 'NA'],
      ['Y', '-1'],
      ['Hidden', '-50'],
    ];
    const before = rows.map((row) => [...row]);
    const { rerender } = render(<DelimitedTable rows={rows} maxRows={3} />);
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Value (column 2) ascending' }));
    expect(displayed(1)).toEqual(['Y', 'Z', 'X']);
    expect(displayed()).toEqual(['3', '1', '2']);
    expect(screen.queryByText('Hidden')).toBeNull();
    expect(rows).toEqual(before);
    rerender(<DelimitedTable rows={[['Name'], ['Z'], ['A']]} maxRows={3} />);
    expect(displayed(1)).toEqual(['Z', 'A']);
    expect(screen.getByRole('columnheader', { name: 'Name' })).not.toHaveAttribute('aria-sort');
    rerender(<DelimitedTable rows={[['Name'], ['One']]} maxRows={3} />);
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('copies the original CSV including its quoting and line endings from the preview bar', async () => {
    const text = 'Item,Score\r\n"Z, Y",10\r\nA,-2\r\n';
    const artifact = { kind: 'file', path: '/work/results.csv', title: 'results.csv' } as const;
    vi.stubGlobal('electron', {
      readArtifactFile: vi.fn().mockResolvedValue({
        ...artifact,
        kind: 'text',
        mimeType: 'text/csv',
        text,
        size: text.length,
        revision: 'file-revision',
        found: true,
      }),
      openExternal: vi.fn(),
    });
    const receive = vi.fn();
    const off = onQuotedText('sorted-preview', receive);
    const writeText = vi.fn().mockResolvedValue(undefined);
    const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    try {
      render(
        <ThemeProvider>
          <ArtifactViewer
            artifact={artifact}
            sessionId="sorted-preview"
            onClose={vi.fn()}
            onOpenArtifact={vi.fn()}
          />
        </ThemeProvider>
      );
      fireEvent.click(await screen.findByRole('button', { name: 'Sort by Score ascending' }));
      expect(displayed(1)).toEqual(['A', 'Z, Y']);
      selectContents(screen.getByRole('cell', { name: 'Z, Y' }));
      fireEvent.click(await screen.findByTestId('artifact-quote'));
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        text: 'Z, Y',
        source: expect.objectContaining({
          title: 'results.csv · Sorted by Score (ascending)',
          locator: artifact.path,
          revision: 'file-revision',
          sessionId: 'sorted-preview',
        }),
      });
      fireEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.copy }));
      await waitFor(() => expect(writeText).toHaveBeenCalledExactlyOnceWith(text));
    } finally {
      off();
      if (original) Object.defineProperty(navigator, 'clipboard', original);
      else Reflect.deleteProperty(navigator, 'clipboard');
    }
  });
});

function selectContents(element: HTMLElement) {
  document.getSelection()!.selectAllChildren(element);
  fireEvent(document, new Event('selectionchange'));
}

const source = {
  sessionId: 'quoted-table',
  title: 'Agent response',
  locator: 'conversation:quoted-table/message:42',
  revision: 'rev3',
};

function Quotable({ children }: { children: ReactElement }) {
  const root = useRef<HTMLDivElement>(null);
  const selection = useTextSelection(root, 'same-source');
  return (
    <QuotedTextSelection selection={selection} source={source}>
      <div ref={root}>{children}</div>
    </QuotedTextSelection>
  );
}

describe('table order on a selected quotation', () => {
  it.each([
    [0, source.title],
    [1, 'Agent response · Sorted by Score (ascending)'],
    [2, 'Agent response · Sorted by Score (descending)'],
    [3, source.title],
  ] as const)('quotes the same Markdown cell after %i sort clicks', async (clicks, title) => {
    const receive = vi.fn();
    const off = onQuotedText(source.sessionId, receive);
    try {
      render(
        <Quotable>
          <MarkdownContent content={markdown} />
        </Quotable>
      );
      const button = screen.getByRole('button', { name: 'Sort by Score ascending' });
      for (let i = 0; i < clicks; i++) fireEvent.click(button);
      const cell = screen.getByRole('cell', { name: 'A10' });
      selectContents(cell);
      fireEvent.contextMenu(cell);
      const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
      expect(receive).not.toHaveBeenCalled();
      fireEvent.click(ask);
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source: { ...source, title },
        text: 'A10',
      });
    } finally {
      off();
    }
  });

  it('keeps Copy literal and takes only a bounded, single-line header from the active sort', async () => {
    const copySelectedText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('electron', { copySelectedText });
    render(
      <Quotable>
        <DelimitedTable
          rows={[
            ['Na\u202eme\nlabel', 'Other'],
            ['  Exact words  ', 'not selected'],
            ['Z', 'unrelated'],
          ]}
          maxRows={2}
        />
      </Quotable>
    );
    fireEvent.click(screen.getAllByRole('button')[0]);
    const cell = screen.getByRole('cell', { name: 'Exact words' });
    selectContents(cell);
    const order = selectionSort(screen.getByRole('table'));
    expect(order).toBe('Sorted by Name label (ascending)');
    const label = sourceWithSort({ ...source, title: '🟦'.repeat(200) }, order);
    expect(quoteReference({ source: label, text: 'Exact words' }).label).toEqual(label.title);
    expect(label.title.length).toBeLessThanOrEqual(256);
    expect(label.title.endsWith(order!)).toBe(true);
    fireEvent.contextMenu(cell);
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Copy' }));
    expect(copySelectedText).toHaveBeenCalledExactlyOnceWith('  Exact words  ');
  });

  it('ignores copied controls, hidden controls and selections spanning multiple tables', () => {
    const { container } = render(
      <>
        <MarkdownContent content={markdown} />
        <MarkdownContent content={markdown} />
      </>
    );
    for (const button of screen.getAllByRole('button', { name: 'Sort by Score ascending' }))
      fireEvent.click(button);
    const [first, second] = screen.getAllByRole('table');
    const cloned = first.cloneNode(true) as HTMLTableElement;
    container.append(cloned);
    selectContents(cloned.tBodies[0].rows[0].cells[0]);
    expect(selectionSort(container)).toBeUndefined();
    const cells = screen.getAllByRole('cell', { name: 'A10' });
    const range = document.createRange();
    range.setStart(cells[0], 0);
    range.setEnd(cells[1], 1);
    const selection = document.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    expect(selectionSort(container)).toBeUndefined();
    selectContents(cells[0]);
    first.querySelector<HTMLButtonElement>('th[aria-sort] button')!.hidden = true;
    expect(selectionSort(container)).toBeUndefined();
    second.setAttribute('inert', '');
    selectContents(cells[1]);
    expect(textSelectedInside(container)).toBe('');
    expect(selectionSort(container)).toBeUndefined();
  });

  it('never borrows a host table sort for an iframe-reported selection of identical text', async () => {
    const receive = vi.fn();
    const off = onQuotedText(source.sessionId, receive);
    try {
      render(
        <Quotable>
          <div>
            <MarkdownContent content={markdown} />
            <iframe name="biorouter-artifact-preview" title="Preview" />
          </div>
        </Quotable>
      );
      fireEvent.click(screen.getByRole('button', { name: 'Sort by Score ascending' }));
      selectContents(screen.getByRole('cell', { name: 'A10' }));
      const frame = screen.getByTitle('Preview') as HTMLIFrameElement;
      fireEvent(
        window,
        new MessageEvent('message', {
          source: frame.contentWindow,
          data: { type: PREVIEW_SELECTION_MESSAGE_TYPE, text: 'A10', length: 3 },
        })
      );
      fireEvent.contextMenu(frame);
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      expect(receive).toHaveBeenCalledExactlyOnceWith({ source, text: 'A10' });
    } finally {
      off();
    }
  });
});
