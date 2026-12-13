import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import { ChatState } from '../types/chatState';
import { onQuotedText, quoteTag } from '../utils/quotedText';
import { refTag } from '../utils/resourceRefs';
import ProgressiveMessageList from './ProgressiveMessageList';
import { SessionMessages } from './sessions/SessionViewComponents';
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

function transcript(message: Message, live: boolean, scope = target.scope) {
  return (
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
      <UserMessage message={user('Change me')} quoteTarget={target} onMessageUpdate={vi.fn()} />
    );
    expect(screen.getByRole('button', { name: /copy message/i })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /edit message:/i }));
    const field = screen.getByRole('textbox') as HTMLTextAreaElement;
    field.select();
    expect(fireEvent.contextMenu(field)).toBe(true);
    expect(screen.queryByRole('menuitem')).toBeNull();
  });

  it('excludes commands, attached references and quotes while retaining adjacent prose', async () => {
    const quote = quoteTag({
      kind: 'quote',
      label: 'File',
      value: 'Attached text',
      start: 0,
      end: 0,
    });
    const text = '/bug investigate ' + refTag('skill', 'run analysis') + ' ' + quote + ' now';
    render(<UserMessage message={user(text)} quoteTarget={target} />);
    for (const node of [
      prose(),
      screen.getByTestId('command-chip'),
      screen.getByTestId('resource-ref-chip'),
      screen.getByTestId('quoted-text-chip'),
    ]) {
      select(node);
      expect(fireEvent.contextMenu(node)).toBe(true);
      expect(screen.queryByRole('menuitem')).toBeNull();
    }
    select(prose().lastChild!, 'now');
    fireEvent.contextMenu(prose());
    expect(await screen.findByRole('menuitem', { name: ask })).toBeEnabled();
  });

  it('ignores clipped text, hidden messages, secret-shaped strings and injected content', () => {
    const base = user('raw words');
    const rows: Message[] = [
      user('long words '.repeat(80)),
      user('gsk_' + 'a'.repeat(40)),
      { ...base, role: 'system' },
      { ...base, metadata: { userVisible: false, agentVisible: true } },
      { ...base, metadata: { ...base.metadata, provenance: { kind: 'harness_replay' } } },
      { ...base, content: [...base.content, { type: 'toolResponse', id: 'r', toolResult: {} }] },
    ];
    const { rerender } = render(<UserMessage message={base} quoteTarget={target} />);
    for (const row of rows) {
      rerender(<UserMessage message={row} quoteTarget={target} />);
      select(prose());
      expect(fireEvent.contextMenu(prose())).toBe(true);
      expect(screen.queryByRole('menuitem')).toBeNull();
    }
  });
});
