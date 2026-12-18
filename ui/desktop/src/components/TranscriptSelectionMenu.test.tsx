import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { menuKeys } from '../test/menuKeys';
import { onQuotedText, type QuotedText } from '../utils/quotedText';
import { setTermDoor } from './dictionary/termDoor';
import { QuotableBox, TranscriptSelectionMenu } from './TranscriptSelectionMenu';

const target = { sessionId: 'chat-one', scope: 'incarnation-1' };
const copySelectedText = vi.fn(async () => {});
const quotes: QuotedText[] = [];
let off = () => {};

function Conversation({ live = true, children }: { live?: boolean; children?: React.ReactNode }) {
  return (
    <TranscriptSelectionMenu target={live ? target : undefined}>
      <div data-testid="conversation">
        <div data-message-id="m1" data-quote-title="Agent response">
          <p>The answer</p>
          <div data-quote-title="Tool call">
            <pre>1204 counts.tsv</pre>
          </div>
        </div>
        <div data-message-id="m2" data-quote-title="Your message">
          <p>My question</p>
        </div>
        <p role="alert">The turn stopped</p>
        {children}
      </div>
    </TranscriptSelectionMenu>
  );
}

function select(from: string, to = from) {
  act(() => {
    const last = screen.getByText(to).firstChild as Text;
    document
      .getSelection()!
      .setBaseAndExtent(screen.getByText(from).firstChild!, 0, last, last.length);
  });
}

async function ask() {
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  return quotes[quotes.length - 1];
}

beforeEach(() => {
  quotes.length = 0;
  copySelectedText.mockClear();
  vi.stubGlobal('electron', { ...window.electron, copySelectedText });
  off = onQuotedText(target.sessionId, (quote) => quotes.push(quote), undefined, target.scope);
});

afterEach(() => {
  off();
  setTermDoor(null);
  document.getSelection()?.removeAllRanges();
  vi.unstubAllGlobals();
});

describe("the conversation's selection menu", () => {
  it.each([
    ['The answer', 'The answer', 'Agent response', '/message:m1'],
    ['1204 counts.tsv', '1204 counts.tsv', 'Tool call', '/message:m1'],
    ['The answer', '1204 counts.tsv', 'Agent response', '/message:m1'],
    ['My question', 'My question', 'Your message', '/message:m2'],
    ['The answer', 'My question', 'Conversation', ''],
    ['The turn stopped', 'The turn stopped', 'Conversation', ''],
  ])('names what holds all of "%s" to "%s"', async (from, to, title, message) => {
    render(<Conversation />);
    select(from, to);
    // Prevented: the system's menu never opens beside this one.
    expect(fireEvent.contextMenu(screen.getByText(from))).toBe(false);
    expect((await ask()).source).toEqual({
      ...target,
      title,
      locator: `conversation:chat-one${message}`,
    });
  });

  it('opens on a right click beside the selected words too', async () => {
    render(<Conversation />);
    select('The answer');
    expect(fireEvent.contextMenu(screen.getByTestId('conversation'))).toBe(false);
    expect((await ask()).text).toBe('The answer');
  });

  // The word under the pointer needs a layout: `transcriptSelection.browser.test.tsx`.
  it('leaves a field to the system, and nothing else', () => {
    render(
      <Conversation>
        <textarea defaultValue="A reply" />
      </Conversation>
    );
    expect(fireEvent.contextMenu(screen.getByText('The answer'))).toBe(false);
    expect(fireEvent.contextMenu(screen.getByTestId('conversation'))).toBe(false);
    expect(screen.queryByRole('menu')).toBeNull();
    expect(fireEvent.contextMenu(screen.getByRole('textbox'))).toBe(true);
    select('The answer');
    expect(fireEvent.contextMenu(screen.getByRole('textbox'))).toBe(true);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('asks about the words it opened on, whatever is selected next', async () => {
    render(<Conversation />);
    select('The answer');
    fireEvent.contextMenu(screen.getByText('The answer'));
    await screen.findByRole('menu');
    select('My question');
    expect((await ask()).text).toBe('The answer');
  });

  it('cannot ask once the conversation is another one, or has no composer', async () => {
    const { rerender } = render(<Conversation />);
    select('The answer');
    fireEvent.contextMenu(screen.getByText('The answer'));
    const item = await screen.findByRole('menuitem', { name: 'Ask about it' });
    expect(item).not.toHaveAttribute('aria-disabled');
    rerender(<Conversation live={false} />);
    expect(screen.queryByRole('menuitem', { name: 'Ask about it' })).toBeNull();
    expect(screen.getByRole('menuitem', { name: 'Copy' })).toBeInTheDocument();
  });

  it('offers Copy alone without a composer, and no reason for the missing Ask', async () => {
    render(
      <Conversation live={false}>
        <span className="br-quote-chip">Their words</span>
      </Conversation>
    );
    select('Their words');
    fireEvent.contextMenu(screen.getByText('Their words'));
    const copy = await screen.findByRole('menuitem', { name: 'Copy' });
    expect(menuKeys(screen.getByRole('menu'))).toEqual([['Copy', 'C']]);
    expect(screen.getByRole('menu')).toHaveTextContent(/^CopyC$/);
    fireEvent.click(copy);
    expect(copySelectedText).toHaveBeenCalledExactlyOnceWith('Their words');
  });

  it('adds the words it opened on to the dictionary, last in the menu, when they can be a term', async () => {
    const add = vi.fn();
    const door = vi.fn(() => add as (() => void) | null);
    setTermDoor(door);
    render(<Conversation />);
    select('The answer');
    fireEvent.contextMenu(screen.getByText('The answer'), { clientX: 12, clientY: 34 });
    await screen.findByRole('menu');
    expect(door).toHaveBeenCalledExactlyOnceWith({ selectionText: 'The answer', x: 12, y: 34 });
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Ask about it', 'A'],
      ['Copy', 'C'],
      ['Add to Biorouter dictionary…', 'B'],
    ]);
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('menuitem', { name: 'Add to Biorouter dictionary…' }));
    expect(add).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());

    door.mockReturnValue(null);
    select('The answer');
    fireEvent.contextMenu(screen.getByText('The answer'));
    await screen.findByRole('menu');
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Ask about it', 'A'],
      ['Copy', 'C'],
    ]);
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'a', code: 'KeyA' });
    expect(quotes).toHaveLength(1);
    expect(quotes[0].text).toBe('The answer');
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  });

  it('names the Chat summary as the source of its words', async () => {
    render(
      <QuotableBox quoteTarget={target} quoteTitle="Chat summary" data-testid="summary">
        <p>Two of three done</p>
      </QuotableBox>
    );
    select('Two of three done');
    expect(fireEvent.contextMenu(screen.getByText('Two of three done'))).toBe(false);
    expect(await ask()).toEqual({
      text: 'Two of three done',
      source: { ...target, title: 'Chat summary', locator: 'conversation:chat-one' },
    });
  });
});
