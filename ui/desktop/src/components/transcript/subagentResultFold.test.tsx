import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { Message } from '../../api';
import { ChatState } from '../../types/chatState';
import ProgressiveMessageList from '../ProgressiveMessageList';
import { transcriptCopy } from './copy';
import { foldSubagentResults } from './subagentResultFold';

vi.mock('../MarkdownContent', () => ({
  default: ({ content }: { content: string }) => <div data-testid="markdown">{content}</div>,
}));

const copy = transcriptCopy.subagentResult;

const say = (id: string, text: string, overrides: Partial<Message> = {}): Message => ({
  id,
  role: 'assistant',
  created: 1,
  metadata: { userVisible: true, agentVisible: true },
  content: [{ type: 'text', text }],
  ...overrides,
});

/** One subagent's result as the daemon stores it; `id` is also the subagent's name. */
const result = (id: string, status = 'completed', rest: Record<string, unknown> = {}): Message =>
  say(
    id,
    `Delegated subagent ${id} (child-${id}, generation 1) reached a terminal result:\n` +
      `<workspace-injection untrusted="true" from="${id}">\n` +
      `${status === 'unreadable' ? 'not json' : JSON.stringify({ status, summary: `What ${id} said`, ...rest })}\n` +
      '</workspace-injection>',
    {
      metadata: {
        userVisible: true,
        agentVisible: true,
        provenance: { kind: 'agent_injection', fromSessionId: `child-${id}`, fromSessionName: id },
      },
    }
  );

const question = say('q', 'Read the papers', { role: 'user' });
const answer = say('a', 'All read.');
/** The count the daemon writes for the model after a stage. */
const hiddenCount = say('count', '3 subagents: 3 completed', {
  role: 'user',
  metadata: { userVisible: false, agentVisible: true },
});

const NONE: ReadonlySet<string> = new Set();
/** The order drawn, with each fold as a list of its own. */
function shape(messages: Message[], opened = NONE) {
  const { messages: ordered, folds } = foldSubagentResults(messages, opened);
  const inFold = new Map(folds.flatMap((fold) => fold.map((at) => [at, fold] as const)));
  return ordered.flatMap((message, at): unknown[] => {
    const fold = inFold.get(at);
    if (!fold) return [message.id];
    return at === fold[0] ? [fold.map((place) => ordered[place].id)] : [];
  });
}

describe('foldSubagentResults', () => {
  it('folds three or more finished results and leaves two alone', () => {
    const two = [question, result('1'), result('2'), answer];
    expect(shape(two)).toEqual(['q', '1', '2', 'a']);
    expect(foldSubagentResults(two, NONE).messages).toBe(two);
    expect(shape([question, result('1'), result('2'), result('3'), answer])).toEqual([
      'q',
      ['1', '2', '3'],
      'a',
    ]);
  });

  it('keeps a failed, early stopped, asking or unreadable result as its own row, after the fold', () => {
    expect(
      shape([
        result('1'),
        result('failed', 'error', { error: 'no reply' }),
        result('2'),
        result('early', 'incomplete'),
        result('asks', 'blocked', { question: 'Which year?' }),
        result('3'),
        result('unreadable', 'unreadable'),
        result('4'),
        answer,
      ])
    ).toEqual([['1', '2', '3', '4'], 'failed', 'early', 'asks', 'unreadable', 'a']);
  });

  it('counts only finished results towards a fold, and moves nothing when there is none', () => {
    const messages = [result('1'), result('failed', 'error'), result('2'), answer];
    expect(shape(messages)).toEqual(['1', 'failed', '2', 'a']);
  });

  it('ends a run at anything the person sees, and not at what they do not', () => {
    const stage = (from: number) => [0, 1, 2].map((n) => result(String(from + n)));
    expect(shape([...stage(1), say('p', 'Now the check.'), ...stage(4)])).toEqual([
      ['1', '2', '3'],
      'p',
      ['4', '5', '6'],
    ]);
    expect(shape([...stage(1), question, ...stage(4)])).toEqual([
      ['1', '2', '3'],
      'q',
      ['4', '5', '6'],
    ]);
    expect(shape([result('1'), result('2'), hiddenCount, say('e', ''), result('3')])).toEqual([
      ['1', '2', '3'],
      'count',
      'e',
    ]);
  });

  it('leaves out a result the person opened before the run folded, in its place', () => {
    const run = ['1', '2', '3', '4'].map((id) => result(id));
    expect(shape(run, new Set(['1']))).toEqual(['1', ['2', '3', '4']]);
    expect(shape(run, new Set(['2']))).toEqual([['1', '3', '4'], '2']);
  });
});

const list = (messages: Message[]) => (
  <ProgressiveMessageList
    messages={messages}
    chat={{ sessionId: 'parent' }}
    toolCallNotifications={new Map()}
    isUserMessage={(message) => message.role === 'user'}
    isStreamingMessage
    chatState={ChatState.Thinking}
    onRunInTerminal={null}
    onOpenArtifact={vi.fn()}
  />
);

const rowNames = () =>
  screen
    .getAllByRole('button', { name: /^Subagent|subagents finished$/ })
    .map((b) => b.textContent);
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const finished = (id: string) => copy.label(copy.outcome.completed, id);

describe('a run of subagent results in the transcript', () => {
  it('reads as one line, with the failure beside it, and opens onto the ordinary rows', () => {
    const messages = [
      question,
      result('1'),
      result('2', 'error', { error: 'no reply' }),
      result('3'),
      result('4'),
      answer,
    ];
    render(list(messages));
    expect(rowNames()).toEqual([copy.finishedMany(3), copy.label(copy.outcome.error, '2')]);

    press(copy.finishedMany(3));
    const fold = screen.getByTestId('subagent-results-fold');
    expect(within(fold).getAllByTestId('subagent-result-row')).toHaveLength(3);
    press(finished('3'));
    expect(within(fold).getByTestId('markdown')).toHaveTextContent('What 3 said');
  });

  it('grows while results arrive, and stays open with the row the person opened in it', () => {
    const arrived = [question, result('1'), result('2')];
    const { rerender } = render(list(arrived));
    expect(rowNames()).toEqual([finished('1'), finished('2')]);

    rerender(list([...arrived, result('3')]));
    expect(rowNames()).toEqual([copy.finishedMany(3)]);
    const fold = screen.getByTestId('subagent-results-fold');
    press(copy.finishedMany(3));
    press(finished('2'));

    rerender(list([...arrived, result('3'), result('bad', 'error'), result('4')]));
    expect(screen.getByTestId('subagent-results-fold')).toBe(fold);
    expect(rowNames()).toEqual([
      copy.finishedMany(4),
      finished('1'),
      finished('2'),
      finished('3'),
      finished('4'),
      copy.label(copy.outcome.error, 'bad'),
    ]);
    expect(screen.getByTestId('markdown')).toHaveTextContent('What 2 said');
  });

  it('does not fold away a result that is being read', () => {
    const arrived = [question, result('1'), result('2')];
    const { rerender } = render(list(arrived));
    press(finished('1'));
    const read = screen.getByTestId('markdown');

    rerender(list([...arrived, result('3'), result('4')]));
    expect(rowNames()).toEqual([finished('1'), copy.finishedMany(3)]);
    expect(screen.getByTestId('markdown')).toBe(read);
  });
});
