import { createContext, useContext, useLayoutEffect, useMemo, useRef, type RefObject } from 'react';
import type { Message } from '../api';
import { COMPOSER_COPY } from '../components/composer/copy';
import { transcriptEndsStopped } from '../components/conversation/turnStoppedNotice';
import type { WaitingAnswerOutcome } from '../hooks/chatStreamStore';
import { toastWarning } from '../toasts';
import { getToolRequests, getToolResponses } from '../types/message';
import { createAskHost, type AskHost } from './ask/askHost';
import { continueFits } from './ask/openState';
import type { AskState } from './ask/types';
import { literal } from './composerDraft';
import { VERSION, type Prompt, type RendererAction } from './protocol';

/** What the composer does for the questions of its pane. `ChatInput` fills it in. */
export interface ComposerSeat {
  /** It is on screen, wide enough and empty: it can hold a question's answers. */
  isFree(): boolean;
  isEmpty(): boolean;
  focus(): void;
}

/**
 * One chat pane, for the questions in it: where their answers stand and the ways to send one.
 * Everything that answers goes through here, so a question drawn in the transcript and the same
 * question drawn above the composer do the same thing.
 */
export interface AskPane {
  host: AskHost;
  seat: RefObject<ComposerSeat | null>;
  /**
   * The turn ended: sends the words as the person's own message. `false` when they were not sent.
   * Words that only went into a draft are changed there when the same question (`key`) is answered
   * again, so the draft never holds two answers to one question.
   */
  send(words: string, key?: string): boolean;
  /** Puts the words in the composer, for the person to change and send. */
  edit(words: string): void;
  /**
   * The agent waits: answers it. `words` go to the composer if it went on in the meantime. A failure
   * is thrown for the question to say beside itself, since it stays and can be answered again.
   */
  answer(id: string, data: Record<string, unknown>, words: string): Promise<boolean>;
  /** The agent waits: words of the person's own. They join the turn, and only then does the wait end. */
  say(id: string, words: string): Promise<boolean>;
  /** The agent waits: it goes on without an answer. */
  skip(id: string): Promise<void>;
}

export interface AskPaneParts {
  prompt: Prompt | undefined;
  answerWaiting(id: string, data: Record<string, unknown> | null): Promise<WaitingAnswerOutcome>;
  steer(words: string): Promise<boolean>;
  /** Adds words to the composer's draft. */
  draft(words: string): boolean;
  /** Puts words where earlier ones stand as a paragraph of the draft. */
  swap?(old: string, words: string): boolean;
}

/** A press on one of the app's own buttons: nothing a view in an answer can make. */
const pressed = (name: string): RendererAction => ({
  version: VERSION,
  action: {
    name,
    surfaceId: 'composer',
    sourceComponentId: 'root',
    timestamp: new Date().toISOString(),
    context: {},
  },
});

export function createAskPane(parts: () => AskPaneParts): AskPane {
  const seat: AskPane['seat'] = { current: null };
  /** Runs a send, then gives the composer the focus unless the person moved it elsewhere meanwhile. */
  const thenFocus = async <T>(run: () => Promise<T>): Promise<T> => {
    const from = document.activeElement;
    const result = await run();
    const at = document.activeElement;
    if (!at || at === from || at === document.body) seat.current?.focus();
    return result;
  };
  const pass = (id: string) => parts().answerWaiting(id, null);
  /** The words of each question that went into the draft and were not sent, by the question. */
  const drafted = new Map<string, string>();
  return {
    host: createAskHost(() => seat.current?.isFree() ?? false),
    seat,
    send(words, key) {
      const text = literal(words);
      const earlier = key === undefined ? undefined : drafted.get(key);
      if (key !== undefined && earlier !== undefined && parts().swap?.(earlier, text)) {
        // The draft shows the new words in place of the old: nothing else to say.
        drafted.set(key, text);
        return false;
      }
      const added = parts().prompt?.(text, pressed('answer'), 'submit');
      // Added to a draft, or held by one of the composer's own questions: not sent yet.
      const sent = added === true && (seat.current?.isEmpty() ?? false);
      if (key !== undefined) {
        if (added === true && !sent) drafted.set(key, text);
        else drafted.delete(key);
      }
      return sent;
    },
    edit: (words) => void parts().prompt?.(literal(words), pressed('edit'), 'draft'),
    answer: (id, data, words) =>
      thenFocus(async () => {
        if ((await parts().answerWaiting(id, data)) === 'taken') return true;
        if (parts().draft(literal(words))) {
          const { title, message } = COMPOSER_COPY.toasts.agentWentOn;
          toastWarning({ title, msg: message });
        }
        return false;
      }),
    say: (id, words) =>
      thenFocus(async () => {
        if (!(await parts().steer(literal(words)))) return false;
        // The words are on their way. A wait that could not be ended here ends by itself.
        await pass(id).catch(() => undefined);
        return true;
      }),
    skip: (id) =>
      thenFocus(async () => {
        await pass(id);
      }),
  };
}

/** Makes the pane of one chat. `undefined` where nothing can be answered. */
export function useNewAskPane(
  enabled: boolean,
  sessionId: string | null | undefined,
  parts: AskPaneParts
): AskPane | undefined {
  const latest = useRef(parts);
  useLayoutEffect(() => {
    latest.current = parts;
  });
  return useMemo(
    () => (enabled && sessionId ? createAskPane(() => latest.current) : undefined),
    [enabled, sessionId]
  );
}

export const AskPaneContext = createContext<AskPane | undefined>(undefined);

/** The pane a question in the transcript belongs to. Absent in History and in a shared chat. */
export const useAskPane = () => useContext(AskPaneContext);

/**
 * Whether what a message asks can be answered, worked out from the chat's messages (`askState`).
 * Closed wherever nobody says otherwise, so a view that may not ask never can.
 */
export const AskStateContext = createContext<AskState>('closed');

const DRAWS_IN_THE_ANSWER = /^(?:a2ui|autovisualiser|autovisualizer)__/;

/**
 * Whether the composer offers **Continue**: the last turn was stopped, or it ended with nothing for
 * the person. A question or a figure is something, also without a word beside it.
 */
export function offersContinue(messages: Message[]): boolean {
  if (!continueFits(messages)) return false;
  if (transcriptEndsStopped(messages)) return true;
  const results = messages.map(getToolResponses).filter(({ length }) => length > 0);
  const answered = new Set(results[results.length - 1]?.map(({ id }) => id));
  return !messages.some((message) =>
    getToolRequests(message).some(
      ({ id, toolCall }) => answered.has(id) && DRAWS_IN_THE_ANSWER.test(toolName(toolCall))
    )
  );
}

export function toolName(toolCall: unknown): string {
  const call = toolCall as { value?: { name?: string }; name?: string } | undefined;
  return call?.value?.name ?? call?.name ?? '';
}
