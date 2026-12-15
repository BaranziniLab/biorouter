import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import { toastWarning } from '../toasts';
import { createAskPane, offersContinue, useNewAskPane, type AskPaneParts } from './askPane';

vi.mock('../toasts', () => ({ toastWarning: vi.fn() }));

const SRC = path.join(process.cwd(), 'src');
const parts = {
  prompt: vi.fn<NonNullable<AskPaneParts['prompt']>>(),
  answerWaiting: vi.fn<AskPaneParts['answerWaiting']>(),
  steer: vi.fn<AskPaneParts['steer']>(),
  draft: vi.fn<AskPaneParts['draft']>(),
};
let field: HTMLTextAreaElement;
let empty = true;

function pane() {
  const made = createAskPane(() => parts);
  made.seat.current = {
    isFree: () => empty,
    isEmpty: () => empty,
    focus: () => field.focus(),
  };
  return made;
}

beforeEach(() => {
  vi.clearAllMocks();
  empty = true;
  field = document.body.appendChild(document.createElement('textarea'));
});
afterEach(() => document.body.replaceChildren());

describe('the ways to answer', () => {
  it('sends an answer as the person’s own message, and says when it was only drafted', () => {
    parts.prompt.mockReturnValue(true);
    expect(pane().send('Stage II')).toBe(true);
    expect(parts.prompt).toHaveBeenCalledWith('Stage II', expect.anything(), 'submit');

    empty = false;
    expect(pane().send('Stage II')).toBe(false);
    empty = true;
    parts.prompt.mockReturnValue(false);
    expect(pane().send('Stage II')).toBe(false);
  });

  it('answers a waiting question and gives the composer the focus', async () => {
    parts.answerWaiting.mockResolvedValue('taken');
    await expect(pane().answer('q', { next: 'Stage II' }, 'Stage II')).resolves.toBe(true);
    expect(parts.answerWaiting).toHaveBeenCalledWith('q', { next: 'Stage II' });
    expect(parts.draft).not.toHaveBeenCalled();
    expect(field).toHaveFocus();
  });

  it('puts the words in the composer when the agent went on without them', async () => {
    parts.answerWaiting.mockResolvedValue('gone');
    parts.draft.mockReturnValue(true);
    await expect(pane().answer('q', { next: 'Stage II' }, 'Stage II')).resolves.toBe(false);
    expect(parts.draft).toHaveBeenCalledWith('Stage II');
    expect(toastWarning).toHaveBeenCalledWith({
      title: 'The agent went on',
      msg: 'Send this as a message.',
    });
  });

  it('says so when an answer or Skip did not arrive, and leaves the question to be tried again', async () => {
    parts.answerWaiting.mockRejectedValue(new Error('offline'));
    for (const tried of [pane().answer('q', { next: 'Stage II' }, 'Stage II'), pane().skip('q')])
      await expect(tried).rejects.toThrow('offline');
    expect(vi.mocked(toastWarning).mock.calls).toEqual(
      Array(2).fill([{ title: 'Biorouter did not get the answer', msg: 'Try again.' }])
    );
    expect(parts.draft).not.toHaveBeenCalled();
  });

  it('ends the wait for words of their own only once they joined the turn', async () => {
    parts.steer.mockResolvedValueOnce(false);
    await expect(pane().say('q', 'Neither')).resolves.toBe(false);
    expect(parts.answerWaiting).not.toHaveBeenCalled();

    parts.steer.mockResolvedValueOnce(true);
    parts.answerWaiting.mockRejectedValueOnce(new Error('offline'));
    await expect(pane().say('q', 'Neither')).resolves.toBe(true);
    expect(parts.answerWaiting).toHaveBeenCalledWith('q', null);
    expect(parts.steer.mock.invocationCallOrder[1]).toBeLessThan(
      parts.answerWaiting.mock.invocationCallOrder[0]
    );
  });

  it('leaves the focus where the person moved it while the answer was on its way', async () => {
    const other = document.body.appendChild(document.createElement('button'));
    let finish!: (outcome: 'taken') => void;
    parts.answerWaiting.mockReturnValue(new Promise((done) => (finish = done)));
    const skipped = pane().skip('q');
    other.focus();
    finish('taken');
    await skipped;
    expect(other).toHaveFocus();
  });
});

describe('where questions can be answered', () => {
  it('is one pane per chat, and none where nothing can be answered', () => {
    const { result, rerender } = renderHook(
      ({ enabled, chat }: { enabled: boolean; chat: string }) =>
        useNewAskPane(enabled, chat, { ...parts }),
      { initialProps: { enabled: true, chat: 'a' } }
    );
    const first = result.current;
    expect(first).toBeDefined();
    rerender({ enabled: true, chat: 'a' });
    expect(result.current).toBe(first);
    rerender({ enabled: true, chat: 'b' });
    expect(result.current).not.toBe(first);
    rerender({ enabled: false, chat: 'b' });
    expect(result.current).toBeUndefined();
  });

  it('is not a decision chat, a read only tab or Home', () => {
    // BaseChat cannot be mounted in jsdom, so its side is read from its source.
    const read = (file: string) => readFileSync(path.join(SRC, file), 'utf8');
    expect(read('components/BaseChat.tsx')).toContain(
      'useNewAskPane(!subagentTabReadOnly && !decisionChat, sessionId, {'
    );
    expect(read('components/Hub.tsx')).not.toContain('askPane');
  });

  it('decides once where the answers stand', async () => {
    const { host } = pane();
    const open = (key: string) =>
      host.open({ key, title: key, options: ['Yes', 'No'], waiting: false, choose: () => {} });
    await act(async () => void open('first'));
    expect(host.place('first')).toBe('composer');
    empty = false;
    await act(async () => void open('second'));
    expect(host.place('first')).toBe('composer');
    expect(host.place('second')).toBe('transcript');
  });
});

describe('Continue', () => {
  const row = (role: 'user' | 'assistant', ...content: unknown[]) =>
    ({ role, content, metadata: { userVisible: true, agentVisible: true } }) as unknown as Message;
  const text = (words: string) => ({ type: 'text', text: words });
  const call = (id: string, name: string) => ({
    type: 'toolRequest',
    id,
    toolCall: { status: 'success', value: { name, arguments: {} } },
  });
  const result = (id: string) => ({
    type: 'toolResponse',
    id,
    toolResult: { status: 'success', value: [] },
  });
  const asked = row('user', text('Compare the arms'));

  it('fits a stopped turn and one that ended with nothing for the person', () => {
    const stopped = row('assistant', text('The person canceled this turn before it finished.'));
    expect(offersContinue([asked, row('assistant', text('The treated')), stopped])).toBe(true);
    expect(
      offersContinue([
        asked,
        row('assistant', call('1', 'developer__shell')),
        row('user', result('1')),
      ])
    ).toBe(true);
  });

  it('does not fit an answer, a question or figure with no words, or a failed turn', () => {
    expect(offersContinue([asked, row('assistant', text('They differ.'))])).toBe(false);
    expect(offersContinue([asked])).toBe(false);
    for (const name of ['a2ui__present_surface', 'a2ui__render_figure'])
      expect(
        offersContinue([asked, row('assistant', call('1', name)), row('user', result('1'))])
      ).toBe(false);
    const failed = 'Ran into this error: Server error: overloaded.\n\nPlease retry if you think';
    expect(offersContinue([asked, row('assistant', text(failed))])).toBe(false);
    // A failure the transcript does not hold yet: `BaseChat` asks the stream too.
    expect(readFileSync(path.join(SRC, 'components/BaseChat.tsx'), 'utf8')).toContain(
      'chatState === ChatState.Idle && !turnError && offersContinue(messages)'
    );
  });
});

/**
 * An answer that sends itself is the app's own button, pressed by a person. A view in an answer can
 * only ever add to the draft, so every place that names the sending delivery is listed here.
 */
it('lets only the listed files send a message for the person', () => {
  const files = readdirSync(SRC, { recursive: true, encoding: 'utf8' }).filter(
    (file) => /\.tsx?$/.test(file) && !/\.test\.tsx?$/.test(file)
  );
  const senders = files.flatMap((file) => {
    const source = readFileSync(path.join(SRC, file), 'utf8');
    if (!/\b(?:onPrompt|Prompt)\b/.test(source)) return [];
    // Not a form's own event of that name.
    const times = source.match(/(?<!Event\()(['"])submit\1/g)?.length;
    return times ? [`${file.split(path.sep).join('/')}: ${times}`] : [];
  });
  expect(senders.sort()).toEqual([
    'a2ui/InlineQuestion.tsx: 1',
    'a2ui/askPane.ts: 1',
    // Where the delivery is declared and carried out.
    'a2ui/composerDraft.ts: 3',
    'a2ui/protocol.ts: 1',
  ]);
});
