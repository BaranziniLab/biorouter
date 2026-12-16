/**
 * The composer's part in a question (`a2ui/askPane.ts`): the answers above the card, the typed
 * answer to a question the agent waits for, and Continue. What it looks like is measured in
 * `ChatInput.ask.browser.test.tsx`.
 */
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../toasts', () => ({
  toastWarning: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
  toastInfo: vi.fn(),
  toastService: { error: vi.fn(), configure: vi.fn() },
}));
vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ getProviders: vi.fn(async () => []), read: vi.fn(async () => null) }),
}));
vi.mock('./ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    getCurrentModelAndProvider: vi.fn(async () => ({ model: 'gpt-5.5', provider: 'versa_azure' })),
    currentModel: 'gpt-5.5',
    currentProvider: 'versa_azure',
    modelConfigStatus: 'ready',
    currentModelSupportsVision: true,
    currentModelSupportedInputMimeTypes: null,
  }),
}));
vi.mock('../hooks/useDiverge', () => ({ useDiverge: () => ({ diverge: vi.fn() }) }));
// The pickers and the footer are mocked by path; their insides are tested where they live.
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MentionPopover', async () => ({
  ...(await vi.importActual<typeof import('./MentionPopover')>('./MentionPopover')),
  default: () => null,
}));
vi.mock('../api', () => ({
  getSession: vi.fn(async () => ({ data: null })),
  llamacppStatus: vi.fn(async () => ({ data: {} })),
  updateWorkingDir: vi.fn(async () => ({ data: {} })),
}));

import { AskBlock } from '../a2ui/ask/AskBlock';
import type { Ask, AskState } from '../a2ui/ask/types';
import { useNewAskPane } from '../a2ui/askPane';
import { useAnswerDraft } from '../a2ui/composerDraft';
import type { DroppedFile } from '../hooks/useFileDrop';
import { toastWarning } from '../toasts';
import { ChatState } from '../types/chatState';
import { KEY_PASTE_COPY } from '../utils/apiKeyShape';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';
import {
  composerQueueKey,
  parkComposerQueue,
  resetComposerQueuesForTests,
  type ParkedComposerQueue,
} from '../utils/composerQueues';
import { LocalMessageStorage } from '../utils/localMessageStorage';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';
import ChatInput from './ChatInput';
import { COMPOSER_COPY } from './composer/copy';

const ASK: Ask = {
  key: 'q1',
  kind: 'question',
  title: 'Which patients next?',
  fields: [
    {
      name: 'next',
      label: 'Which patients next?',
      type: 'choice',
      required: true,
      options: ['Stage II', 'Stage III', 'All stages'],
    },
  ],
};

const send = vi.fn(async (_words: string) => true);
const steer = vi.fn(async (_words: string) => true);
const answerWaiting = vi.fn(async () => 'taken' as const);
const stop = vi.fn();
const log: string[] = [];

interface Scene {
  state?: AskState;
  canContinue?: boolean;
  canAsk?: boolean;
  files?: DroppedFile[];
  chatState?: ChatState;
  draft?: string;
}

/** A pane as `BaseChat` builds it, with the question in its transcript. */
function Pane({ state, canContinue, canAsk = true, files = [], chatState, draft = '' }: Scene) {
  const { editor, prompt } = useAnswerDraft('chat', undefined, canAsk);
  const pane = useNewAskPane(canAsk, 'chat', {
    prompt,
    answerWaiting,
    steer,
    draft: (words) => editor.current?.append(words) ?? false,
    swap: (old, words) => editor.current?.swap?.(old, words) ?? false,
  });
  return (
    <>
      {state && pane && (
        <AskBlock
          ask={ASK}
          state={state}
          host={pane.host}
          send={(words, { values }) =>
            state === 'waiting' ? pane.answer('q1', values, words) : pane.send(words, ASK.key)
          }
          skip={() => pane.skip('q1')}
        />
      )}
      <ChatInput
        sessionId="chat"
        answerEditor={prompt ? editor : undefined}
        askPane={pane}
        canContinue={canContinue}
        handleSubmit={(event) => send((event as unknown as CustomEvent).detail.value)}
        chatState={
          chatState ?? (state === 'waiting' ? ChatState.WaitingForUserInput : ChatState.Idle)
        }
        onStop={stop}
        onSteer={steer}
        initialValue={draft}
        setView={vi.fn()}
        totalTokens={0}
        accumulatedInputTokens={0}
        accumulatedOutputTokens={0}
        droppedFiles={files}
        onFilesProcessed={vi.fn()}
        messagesLength={2}
        toolCount={0}
        onWorkingDirChange={vi.fn()}
      />
    </>
  );
}

/** Draws a pane and lets the question find its place. */
async function show(scene: Scene) {
  const view = render(<Pane {...scene} />);
  await act(async () => {});
  return { ...view, change: (next: Scene) => view.rerender(<Pane {...next} />) };
}

let clock = 0;
const later = () => {
  clock += 1000;
};
const field = () => screen.getByTestId('chat-input') as HTMLTextAreaElement;
const type = (value: string) =>
  fireEvent.change(field(), {
    target: { value, selectionStart: value.length, selectionEnd: value.length },
  });
const row = () => document.querySelector<HTMLElement>('.br-composer-answers');
const chip = (name: string) => within(row()!).getByRole('button', { name, hidden: true });
const key = (target: HTMLElement, name: string, held = {}) =>
  fireEvent.keyDown(target, { key: name, ...held });

beforeEach(() => {
  vi.clearAllMocks();
  log.length = 0;
  clock = 0;
  resetComposerDraftsForTests();
  resetComposerQueuesForTests();
  const now = performance.now.bind(performance);
  vi.spyOn(performance, 'now').mockImplementation(() => now() + clock);
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(760);
  steer.mockImplementation(async (words) => {
    log.push(`steer ${words}`);
    return true;
  });
  answerWaiting.mockImplementation(async (...told: unknown[]) => {
    log.push(`answer ${JSON.stringify(told)}`);
    return 'taken';
  });
  Object.assign(window, {
    appConfig: { get: () => undefined },
    electron: { logInfo: vi.fn(), on: vi.fn(), off: vi.fn(), getPathForFile: () => '' },
  });
});
afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  vi.restoreAllMocks();
});

describe('the answers above the card', () => {
  it('sends one press as the person’s message, and the field has the focus again', async () => {
    await show({ state: 'open' });
    expect(field()).toHaveAttribute('placeholder', COMPOSER_COPY.placeholderAnswer);
    later();
    fireEvent.click(chip('Stage III'));
    await waitFor(() => expect(send).toHaveBeenCalledWith('Stage III'));
    expect(send).toHaveBeenCalledTimes(1);
    expect(field()).toHaveFocus();
    expect(field().value).toBe('');
  });

  it('ignores a press in the first 300ms', async () => {
    await show({ state: 'open' });
    fireEvent.click(chip('Stage II'));
    expect(send).not.toHaveBeenCalled();
    later();
    fireEvent.click(chip('Stage II'));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  });

  it('steps aside with the first character and returns when the field is emptied', async () => {
    await show({ state: 'open' });
    expect(row()).not.toHaveAttribute('inert');
    type('S');
    expect(row()).toHaveAttribute('inert');
    type('');
    expect(row()).not.toHaveAttribute('inert');
  });

  it('keeps its place: answers that opened above a draft stay in the transcript', async () => {
    await show({ state: 'open', draft: 'Something half written' });
    expect(row()).toBeNull();
    expect(screen.getByRole('button', { name: 'Stage II' })).toBeInTheDocument();
    type('');
    expect(row()).toBeNull();
    expect(field()).toHaveAttribute('placeholder', COMPOSER_COPY.placeholderFollowUp);
  });

  it('never sends beside a draft or a file', async () => {
    const file = {
      id: 'f',
      name: 'counts.csv',
      path: '/work/counts.csv',
      type: 'text/csv',
      isImage: false,
    } as unknown as DroppedFile;
    const { change } = await show({ state: 'open', files: [file] });
    later();
    // Opened beside a file, so the answers are under the question.
    expect(row()).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Stage II' }));
    expect(send).not.toHaveBeenCalled();
    expect(field().value).toBe('Stage II');

    change({ state: 'closed', files: [] });
    expect(field().value).toBe('Stage II');
  });

  it('changes its answer in a draft, and never adds a second one', async () => {
    await show({ state: 'open', draft: 'Something half written' });
    const press = async (name: string) => {
      later();
      fireEvent.click(screen.getByRole('button', { name }));
      await act(async () => {});
    };
    await press('Stage II');
    expect(field().value).toBe('Something half written\n\nStage II');
    await press('Stage II');
    await press('Stage III');
    expect(field().value).toBe('Something half written\n\nStage III');
    expect(send).not.toHaveBeenCalled();
    // The field shows each press, so no toast says it again.
    expect(toastWarning).not.toHaveBeenCalled();
    // Once the draft no longer holds it, the next press is a message of its own.
    type('');
    await press('All stages');
    expect(send).toHaveBeenCalledWith('All stages');
  });

  it('leaves the answers in the transcript beside a queue, and sends none of them', async () => {
    parkComposerQueue(composerQueueKey('chat')!, {
      messages: [{ id: 'm1', content: 'Queued before' }],
      paused: true,
      interruption: null,
      sendWhenIdle: false,
    } as unknown as ParkedComposerQueue);
    await show({ state: 'open' });
    later();
    expect(screen.getByText('Queued before')).toBeInTheDocument();
    expect(row()).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Stage II' }));
    await act(async () => {});
    expect(send).not.toHaveBeenCalled();
    expect(field().value).toBe('Stage II');
  });

  it('are in no pane too narrow to hold them, and nowhere without a pane', async () => {
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(240);
    const { unmount } = await show({ state: 'open' });
    expect(row()).toBeNull();
    unmount();
    await show({ state: 'open', canAsk: false, canContinue: true });
    expect(row()).toBeNull();
    expect(field()).toHaveAttribute('placeholder', COMPOSER_COPY.placeholderFollowUp);
  });
});

describe('the keys', () => {
  it('goes up to the answers from an empty field, along them, and back', async () => {
    LocalMessageStorage.addMessage('Sent before');
    await show({ state: 'open' });
    act(() => field().focus());
    // With Command it is the history of sent messages, as ever.
    key(field(), 'ArrowUp', { metaKey: true });
    expect(field().value).toBe('Sent before');
    type('');
    key(field(), 'ArrowUp');
    expect(chip('Stage II')).toHaveFocus();
    key(chip('Stage II'), 'ArrowRight');
    expect(chip('Stage III')).toHaveFocus();
    key(chip('Stage III'), 'Escape');
    expect(field()).toHaveFocus();
    expect(stop).not.toHaveBeenCalled();
    // The last used one, not the first again.
    key(field(), 'ArrowUp');
    expect(chip('Stage III')).toHaveFocus();
    key(chip('Stage III'), 'x');
    expect(field()).toHaveFocus();

    type('A draft');
    key(field(), 'ArrowUp');
    expect(field()).toHaveFocus();
  });

  it('chooses with a digit only while an answer has the focus', async () => {
    await show({ state: 'open' });
    later();
    key(field(), '2');
    expect(send).not.toHaveBeenCalled();
    key(field(), 'ArrowUp');
    key(chip('Stage II'), '2');
    await waitFor(() => expect(send).toHaveBeenCalledWith('Stage III'));
  });
});

describe('while the agent waits', () => {
  it('answers with a press, passes with Skip, and Stop is quiet', async () => {
    const { unmount } = await show({ state: 'waiting' });
    expect(screen.getByTestId('chat-stop-button')).toHaveClass('br-fill-rest');
    expect(document.querySelector('.biorouter-composer-card')).not.toHaveAttribute('data-working');
    later();
    fireEvent.click(chip('Stage II'));
    await waitFor(() => expect(log).toEqual(['answer ["q1",{"next":"Stage II"}]']));
    expect(field()).toHaveFocus();
    unmount();

    log.length = 0;
    await show({ state: 'waiting' });
    later();
    fireEvent.click(chip('Skip'));
    await waitFor(() => expect(log).toEqual(['answer ["q1",null]']));
    expect(send).not.toHaveBeenCalled();
    expect(steer).not.toHaveBeenCalled();
  });

  it.each([
    ['Enter', () => key(field(), 'Enter')],
    ['Cmd Enter', () => key(field(), 'Enter', { metaKey: true })],
    ['Send', () => fireEvent.click(screen.getByRole('button', { name: 'Send message' }))],
  ])('takes typed words as the answer with %s: first the turn, then the wait', async (_, press) => {
    await show({ state: 'waiting' });
    // On its own "no" would stop a running turn.
    type('No');
    press();
    await waitFor(() => expect(log).toEqual(['steer No', 'answer ["q1",null]']));
    expect(stop).not.toHaveBeenCalled();
    expect(field().value).toBe('');
    expect(field()).toHaveFocus();
  });

  it('keeps the words and the question when the turn does not take them', async () => {
    steer.mockResolvedValue(false);
    await show({ state: 'waiting' });
    type('Neither of them');
    key(field(), 'Enter');
    await waitFor(() => expect(steer).toHaveBeenCalled());
    await waitFor(() => expect(field().value).toBe('Neither of them'));
    expect(answerWaiting).not.toHaveBeenCalled();
    expect(send).not.toHaveBeenCalled();
    expect(row()).toBeInTheDocument();
  });

  it('asks about a key shape in a typed answer, and sends it only when told to', async () => {
    const secret = `sk-ant-api03-${'a1B2'.repeat(20)}`;
    await show({ state: 'waiting' });
    type(secret);
    key(field(), 'Enter');
    expect(steer).not.toHaveBeenCalled();
    const notice = screen.getByTestId('composer-key-paste-notice');
    fireEvent.click(within(notice).getByRole('button', { name: KEY_PASTE_COPY.sendAnyway }));
    await waitFor(() => expect(log).toEqual([`steer ${secret}`, 'answer ["q1",null]']));
  });

  it('leaves a command to the queue, and takes a path as an answer', async () => {
    const { unmount } = await show({ state: 'waiting' });
    type('/compact now');
    key(field(), 'Enter');
    expect(steer).not.toHaveBeenCalled();
    expect(screen.getByText('/compact now')).toBeInTheDocument();
    unmount();
    resetComposerQueuesForTests();
    await show({ state: 'waiting' });
    type('/work/counts.csv');
    key(field(), 'Enter');
    await waitFor(() => expect(steer).toHaveBeenCalledWith('/work/counts.csv'));
  });

  it('keeps typed words in the queue where nothing can join the running turn', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    await show({ state: 'waiting' });
    type('Neither of them');
    key(field(), 'Enter');
    expect(field().value).toBe('');
    expect(screen.getByText('Neither of them')).toBeInTheDocument();
    await act(async () => {});
    expect(log).toEqual([]);
    expect(row()).toBeInTheDocument();
  });
});

describe('Continue', () => {
  it('sends its name, and gives way to a question and to a running turn', async () => {
    const { change } = await show({ canContinue: true });
    expect(field()).toHaveAttribute('placeholder', COMPOSER_COPY.placeholderFollowUp);
    key(field(), 'ArrowUp');
    expect(chip('Continue')).toHaveFocus();
    later();
    fireEvent.click(chip('Continue'));
    await waitFor(() => expect(send).toHaveBeenCalledWith('Continue'));

    change({ canContinue: true, chatState: ChatState.Streaming });
    expect(row()).toBeNull();
    change({ canContinue: true, state: 'open' });
    await act(async () => {});
    expect(within(row()!).queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(chip('Stage II')).toBeInTheDocument();
  });

  it('is sent once by two fast presses, before the chat has started to answer', async () => {
    const { change } = await show({ canContinue: true });
    later();
    fireEvent.click(chip('Continue'));
    fireEvent.click(chip('Continue'));
    await act(async () => {});
    expect(send.mock.calls).toEqual([['Continue']]);

    // That answer was stopped too, so it can be asked to go on again.
    change({ canContinue: false, chatState: ChatState.Streaming });
    change({ canContinue: true });
    later();
    fireEvent.click(chip('Continue'));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  });

  it('can be pressed again when the chat did not take it', async () => {
    send.mockResolvedValueOnce(false);
    await show({ canContinue: true });
    later();
    fireEvent.click(chip('Continue'));
    // Handed back, to send or to clear.
    await waitFor(() => expect(field().value).toBe('Continue'));
    type('');
    fireEvent.click(chip('Continue'));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  });
});
