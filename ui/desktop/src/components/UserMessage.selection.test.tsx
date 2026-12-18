import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import { ChatState } from '../types/chatState';
import { onQuotedText, quoteTag } from '../utils/quotedText';
import { refTag } from '../utils/resourceRefs';
import ProgressiveMessageList from './ProgressiveMessageList';
import { SessionMessages } from './sessions/SessionViewComponents';
import { TranscriptSelectionMenu } from './TranscriptSelectionMenu';
import UserMessage from './UserMessage';

const target = { sessionId: 'chat-one', scope: 'incarnation-1' };
const copySelectedText = vi.fn(async () => {});
const ask = 'Ask about it';

function user(text: string): Message {
  return {
    id: 'user-1',
    created: 10,
    role: 'user',
    metadata: { agentVisible: true, userVisible: true },
    content: [{ type: 'text', text }],
  };
}

/** The rows under the conversation's menu, as the chat's scroll box mounts them. */
function transcript(message: Message, live: boolean, scope = target.scope) {
  return (
    <TranscriptSelectionMenu target={live ? { ...target, scope } : undefined}>
      <div data-testid="conversation">
        <ProgressiveMessageList
          messages={[message]}
          chat={{ sessionId: target.sessionId }}
          chatState={live ? ChatState.Streaming : undefined}
          isStreamingMessage={live}
          isUserMessage={(row) => row.role === 'user'}
          quoteScope={scope}
          onA2UIPrompt={vi.fn()}
          onOpenArtifact={vi.fn()}
          onRunInTerminal={null}
        />
      </div>
    </TranscriptSelectionMenu>
  );
}

function prose() {
  return screen.getByTestId('user-message-bubble').firstElementChild as HTMLElement;
}

function select(node: Node, fragment?: string) {
  const range = document.createRange();
  range.selectNodeContents(node);
  if (fragment) {
    const start = node.textContent!.indexOf(fragment);
    range.setStart(node, start);
    range.setEnd(node, start + fragment.length);
  }
  act(() => {
    const selection = document.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent(document, new Event('selectionchange'));
  });
}

/** Right-clicks `node` with it selected; the menu takes the event from the system's. */
async function open(node: HTMLElement, selected: Node = node) {
  select(selected);
  expect(fireEvent.contextMenu(node)).toBe(false);
  return screen.findByRole('menuitem', { name: ask });
}

const closed = () => waitFor(() => expect(screen.queryByRole('menu')).toBeNull());

beforeEach(() => {
  copySelectedText.mockClear();
  vi.stubGlobal('electron', { ...window.electron, logInfo: vi.fn(), copySelectedText });
});

afterEach(() => {
  document.getSelection()?.removeAllRanges();
  vi.unstubAllGlobals();
});

describe('selecting my message', () => {
  it('waits for an explicit Ask, attaches just the selected words while streaming and leaves markup inert', async () => {
    const receive = vi.fn();
    const off = onQuotedText(target.sessionId, receive, undefined, target.scope);
    try {
      const text = 'Check two groups\n<a2ui>\nroot = Text("Example")\n</a2ui>';
      const message = user('<info-msg>not for display</info-msg>' + text);
      message.content.push({
        type: 'text',
        text: 'assistant context',
        annotations: { audience: ['assistant'] },
      });
      const { container, rerender } = render(transcript(message, true));
      expect(container.querySelector('.br-a2ui')).toBeNull();
      expect(prose().textContent).toBe(text);
      select(prose().firstChild!, 'two groups');
      expect(receive).not.toHaveBeenCalled();
      fireEvent.contextMenu(prose());
      const action = await screen.findByRole('menuitem', { name: ask });
      expect(screen.getByRole('menuitem', { name: 'Copy' })).toBeInTheDocument();
      expect(receive).not.toHaveBeenCalled();
      rerender(transcript(message, true));
      fireEvent.click(action);
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        text: 'two groups',
        source: {
          ...target,
          title: 'Your message',
          locator: 'conversation:chat-one/message:user-1',
        },
      });
      expect(copySelectedText).not.toHaveBeenCalled();
    } finally {
      off();
    }
  });

  it.each(['history', 'shared'])('offers only selected-text Copy in %s', async (mode) => {
    const message = user('<info-msg>internal</info-msg>Shown words');
    message.content.push({
      type: 'text',
      text: 'assistant context',
      annotations: { audience: ['assistant'] },
    });
    render(
      mode === 'shared' ? (
        <SessionMessages
          messages={[message]}
          sessionId="shared:one"
          isLoading={false}
          error={null}
          onRetry={vi.fn()}
          onOpenArtifact={vi.fn()}
        />
      ) : (
        transcript(message, false)
      )
    );
    const visible = screen.getByText('Shown words');
    select(visible.firstChild!, 'words');
    fireEvent.contextMenu(visible);
    const copy = await screen.findByRole('menuitem', { name: 'Copy' });
    expect(screen.getAllByRole('menuitem')).toHaveLength(1);
    fireEvent.click(copy);
    expect(copySelectedText).toHaveBeenCalledWith('words');
  });

  it('invalidates a selected excerpt when a different incarnation replaces the chat', async () => {
    const message = user('First question');
    const { rerender } = render(transcript(message, true));
    select(prose());
    fireEvent.contextMenu(prose());
    const action = await screen.findByRole('menuitem', { name: ask });
    rerender(transcript(message, true, 'next'));
    expect(action).toHaveAttribute('aria-disabled', 'true');
  });

  it('leaves native editing and whole-message controls alone', () => {
    render(
      <TranscriptSelectionMenu target={target}>
        <div>
          <UserMessage message={user('Change me')} onMessageUpdate={vi.fn()} />
        </div>
      </TranscriptSelectionMenu>
    );
    expect(screen.getByRole('button', { name: /copy message/i })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /edit message:/i }));
    const field = screen.getByRole('textbox') as HTMLTextAreaElement;
    field.select();
    expect(fireEvent.contextMenu(field)).toBe(true);
    expect(screen.queryByRole('menuitem')).toBeNull();
  });

  it('opens on commands and references, and quotes everything but a quotation', async () => {
    const quote = quoteTag({
      kind: 'quote',
      label: 'File',
      value: 'Attached text',
      start: 0,
      end: 0,
    });
    const receive = vi.fn();
    const off = onQuotedText(target.sessionId, receive, undefined, target.scope);
    try {
      const text = '/bug investigate ' + refTag('skill', 'run analysis') + ' ' + quote + ' now';
      render(transcript(user(text), true));
      for (const chip of ['command-chip', 'resource-ref-chip']) {
        const node = screen.getByTestId(chip);
        fireEvent.click(await open(node));
        expect(receive).toHaveBeenLastCalledWith(
          expect.objectContaining({ text: node.textContent })
        );
        await closed();
      }

      // The quotation is another author's words: Copy alone can take it.
      const chip = screen.getByTestId('quoted-text-chip');
      const held = await open(chip);
      expect(held).toHaveAttribute('aria-disabled', 'true');
      expect(screen.getByText('This text is already a quotation.')).toBeInTheDocument();
      fireEvent.click(screen.getByRole('menuitem', { name: 'Copy' }));
      expect(copySelectedText).toHaveBeenCalledWith(chip.textContent);
      await closed();

      // Around it, the person's own words are quoted and the gap is marked.
      receive.mockClear();
      fireEvent.click(await open(prose()));
      const sent = receive.mock.calls[0][0].text as string;
      expect(sent).toMatch(/^Report a bug investigate .*run analysis\s*\n\[…\]\n now$/);
    } finally {
      off();
    }
  });

  it.each([
    ['gsk_' + 'a'.repeat(40), 'This message may hold an API key.'],
    ['see <private>this</private>', 'This message contains internal tags.'],
  ])('keeps Copy but not Ask for %s', async (text, reason) => {
    const receive = vi.fn();
    const off = onQuotedText(target.sessionId, receive, undefined, target.scope);
    try {
      render(transcript(user(text), true));
      const held = await open(prose());
      expect(held).toHaveAttribute('aria-disabled', 'true');
      expect(screen.getByRole('menu')).toHaveAccessibleDescription(reason);
      fireEvent.click(held);
      expect(receive).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole('menuitem', { name: 'Copy' }));
      expect(copySelectedText).toHaveBeenCalledWith(text);
    } finally {
      off();
    }
  });

  it('names the conversation, not me, for words I did not type', async () => {
    const base = user('raw words');
    const rows: Message[] = [
      { ...base, metadata: { ...base.metadata, provenance: { kind: 'harness_replay' } } },
      { ...base, metadata: { ...base.metadata, decisionId: 'decision-1' } },
      { ...base, content: [...base.content, { type: 'toolResponse', id: 'r', toolResult: {} }] },
    ];
    const receive = vi.fn();
    const off = onQuotedText(target.sessionId, receive, undefined, target.scope);
    try {
      for (const row of rows) {
        const view = render(transcript(row, true));
        const words = screen.getByText('raw words');
        fireEvent.click(await open(words));
        expect(receive).toHaveBeenLastCalledWith({
          text: 'raw words',
          source: {
            ...target,
            title: 'Conversation',
            locator: 'conversation:chat-one/message:user-1',
          },
        });
        view.unmount();
      }
      expect(receive).toHaveBeenCalledTimes(rows.length);
    } finally {
      off();
    }
  });

  it('draws no row for a message hidden from me, so nothing of it can be selected', () => {
    const hidden = user('kept from view');
    hidden.metadata.userVisible = false;
    render(transcript(hidden, true));
    expect(screen.getByTestId('conversation')).not.toHaveTextContent('kept from view');
  });

  it('never offers what a collapsed message hides', () => {
    // jsdom measures no line, so nothing here counts as above the fold:
    // `transcriptSelection.browser.test.tsx` selects across a real one.
    render(transcript(user('long words '.repeat(80)), true));
    expect(prose()).toHaveAttribute('data-clamped');
    select(prose());
    expect(fireEvent.contextMenu(prose())).toBe(false);
    expect(screen.queryByRole('menuitem')).toBeNull();
  });
});
