import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../contexts/ThemeContext';
import MarkdownContent from './MarkdownContent';
import { textSelectedInside } from './QuotedTextSelection';
import DelimitedTable from './artifacts/DelimitedTable';
import ArtifactViewer from './artifacts/ArtifactViewer';
import { PREVIEW_COPY } from './artifacts/copy';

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
      readArtifactFile: vi
        .fn()
        .mockResolvedValue({
          ...artifact,
          kind: 'text',
          mimeType: 'text/csv',
          text,
          size: text.length,
          found: true,
        }),
      openExternal: vi.fn(),
    });
    const writeText = vi.fn().mockResolvedValue(undefined);
    const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    try {
      render(
        <ThemeProvider>
          <ArtifactViewer artifact={artifact} onClose={vi.fn()} onOpenArtifact={vi.fn()} />
        </ThemeProvider>
      );
      fireEvent.click(await screen.findByRole('button', { name: 'Sort by Score ascending' }));
      expect(displayed(1)).toEqual(['A', 'Z, Y']);
      fireEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.copy }));
      await waitFor(() => expect(writeText).toHaveBeenCalledExactlyOnceWith(text));
    } finally {
      if (original) Object.defineProperty(navigator, 'clipboard', original);
      else Reflect.deleteProperty(navigator, 'clipboard');
    }
  });
});
