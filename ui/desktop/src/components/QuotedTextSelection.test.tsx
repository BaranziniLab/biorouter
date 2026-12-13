import { useRef } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  QuotedTextSelection,
  useTextSelection,
  type SelectionSnapshot,
} from './QuotedTextSelection';
import { onQuotedText } from '../utils/quotedText';

function Fixture({
  text,
  sourceKey = 'response',
  readOnly = false,
  onAsk,
}: {
  text: string;
  sourceKey?: string;
  readOnly?: boolean;
  onAsk?: (selection: SelectionSnapshot) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const selection = useTextSelection(ref, sourceKey);
  return (
    <QuotedTextSelection
      source={{ sessionId: 'selection-test', title: sourceKey }}
      selection={selection}
      readOnly={readOnly}
      onAsk={onAsk}
    >
      <section>
        {text ? (
          <div ref={ref} data-testid="source">
            {text}
          </div>
        ) : null}
      </section>
    </QuotedTextSelection>
  );
}

function selectText() {
  const range = document.createRange();
  range.selectNodeContents(screen.getByTestId('source'));
  const selection = document.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent(document, new Event('selectionchange'));
}

describe('response selection menu', () => {
  it('subscribes before streamed text mounts and keeps Copy alongside quote actions', async () => {
    const receive = vi.fn();
    const off = onQuotedText('selection-test', receive);
    const { rerender } = render(<Fixture text="" />);
    rerender(<Fixture text={'Exact "text"\nsecond line'} />);
    act(selectText);
    fireEvent.contextMenu(screen.getByTestId('source'));
    expect(await screen.findByRole('menuitem', { name: 'Copy' })).toBeInTheDocument();
    expect(screen.getAllByRole('menuitem').map((item) => item.textContent)).toEqual([
      'Ask about it',
      'Copy',
    ]);
    rerender(<Fixture text="A later streamed token" />);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Ask about it' }));
    expect(receive).toHaveBeenCalledWith({
      source: { sessionId: 'selection-test', title: 'response' },
      text: 'Exact "text"\nsecond line',
    });
    off();
  });
  it('delegates a frozen selection to the originating picker without a second attachment', async () => {
    const receive = vi.fn();
    const onAsk = vi.fn();
    const off = onQuotedText('selection-test', receive);
    try {
      render(<Fixture text="File excerpt" onAsk={onAsk} />);
      act(selectText);
      fireEvent.contextMenu(screen.getByTestId('source'));
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      expect(onAsk).toHaveBeenCalledExactlyOnceWith({ text: 'File excerpt', sort: undefined });
      expect(receive).not.toHaveBeenCalled();
    } finally {
      off();
    }
  });
  it('retains Copy alone on a read-only transcript', async () => {
    const copySelectedText = vi.fn(async () => {});
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(<Fixture text="Visible text" readOnly />);
      act(selectText);
      fireEvent.contextMenu(screen.getByTestId('source'));
      const copy = await screen.findByRole('menuitem', { name: 'Copy' });
      expect(screen.getAllByRole('menuitem')).toHaveLength(1);
      fireEvent.click(copy);
      expect(copySelectedText).toHaveBeenCalledWith('Visible text');
    } finally {
      vi.unstubAllGlobals();
    }
  });
  it('disables a frozen selection after changing source with the menu open', async () => {
    const { rerender } = render(<Fixture text="Old" />);
    act(selectText);
    fireEvent.contextMenu(screen.getByTestId('source'));
    const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
    rerender(<Fixture text="New" sourceKey="next" />);
    expect(ask).toHaveAttribute('aria-disabled', 'true');
  });
  it('clears the selection when the source changes', () => {
    const { rerender } = render(<Fixture text="Old text" />);
    act(selectText);
    rerender(<Fixture text="New text" sourceKey="new" />);
    fireEvent.contextMenu(screen.getByTestId('source'));
    expect(screen.queryByRole('menuitem')).not.toBeInTheDocument();
  });
});
