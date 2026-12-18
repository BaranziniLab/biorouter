import type { Message } from '../../api';
import { presentStoredTurnError } from '../../components/conversation/ChatTurnError';
import {
  isTurnStoppedNotice,
  transcriptEndsStopped,
} from '../../components/conversation/turnStoppedNotice';
import {
  getElicitationContent,
  getTextContent,
  getToolRequests,
  getToolResponses,
} from '../../types/message';
import type { AskState } from './types';

/**
 * When a question can be answered, worked out from the messages alone. A reload, a second window, a
 * rewind and a diverged chat therefore all agree, and there is nothing to keep in step.
 */

/** Something the person said: not a tool's result, which the store also keeps as a user row. */
const isFromPerson = (message: Message): boolean =>
  message.role === 'user' &&
  message.metadata.userVisible &&
  message.content.some((content) => content.type !== 'toolResponse');

/** The answer stored for a waiting question: the data, `null` for a skip, `undefined` for none yet. */
function storedAnswer(messages: readonly Message[], id: string): unknown {
  for (const message of messages) {
    for (const content of message.content) {
      if (
        content.type === 'actionRequired' &&
        content.data.actionType === 'elicitationResponse' &&
        content.data.id === id
      )
        return content.data.user_data ?? null;
    }
  }
  return undefined;
}

function waitingId(message: Message): string | undefined {
  const data = getElicitationContent(message)?.data;
  return data?.actionType === 'elicitation' ? data.id : undefined;
}

/**
 * Whether the call that asked is still waiting. Its result comes when the question was answered,
 * skipped or given up, so it waits while some call made before the question has none. A bridged call
 * may have no row of its own: then it waits until the agent says or does something more.
 */
function callIsParked(messages: readonly Message[], index: number): boolean {
  const done = new Set(
    messages.flatMap((message) => getToolResponses(message).map(({ id }) => id))
  );
  let asked = false;
  for (let at = index; at >= 0 && !isFromPerson(messages[at]); at--) {
    const calls = getToolRequests(messages[at]);
    if (calls.some(({ id }) => !done.has(id))) return true;
    asked ||= calls.length > 0;
  }
  return !asked && !messages.slice(index + 1).some((later) => later.role === 'assistant');
}

/**
 * The state of the ask that message `index` holds. `live` is false where nothing can be answered:
 * History, a shared chat, a subagent's tab. `running` is whether the chat's turn still runs.
 */
export function askState(
  messages: Message[],
  index: number,
  live: boolean,
  running: boolean
): AskState {
  const message = messages[index];
  if (!live || !message) return 'closed';
  const id = waitingId(message);
  if (id !== undefined && storedAnswer(messages, id) !== undefined) return 'closed';
  const after = messages.slice(index + 1);
  if (after.some((later) => isFromPerson(later) || isTurnStoppedNotice(later))) return 'closed';
  if (!running) return 'open';
  return id !== undefined && callIsParked(messages, index) ? 'waiting' : 'soon';
}

/**
 * Whether a waiting question was skipped: it is stored as answered with nothing, and the agent went
 * on without words from the person in between. Until it goes on, those words may still be on the way.
 */
export function wasSkipped(messages: Message[], index: number): boolean {
  const id = messages[index] && waitingId(messages[index]);
  if (id === undefined || storedAnswer(messages, id) !== null) return false;
  const next = messages
    .slice(index + 1)
    .find((later) => isFromPerson(later) || later.role === 'assistant');
  return next?.role === 'assistant' && !isTurnStoppedNotice(next);
}

/**
 * Whether **Continue** fits: the last turn was stopped, or it ended with no words from the agent
 * after its last tool. A failed turn has its own Retry, and a chat with no agent row has nothing to
 * go on with.
 */
export function continueFits(messages: Message[]): boolean {
  if (transcriptEndsStopped(messages)) return true;
  for (let at = messages.length - 1; at >= 0; at--) {
    const message = messages[at];
    if (isFromPerson(message)) return false;
    if (getToolResponses(message).length) return true;
    if (message.role !== 'assistant' || !message.metadata.userVisible) continue;
    if (isTurnStoppedNotice(message)) continue;
    const text = getTextContent(message);
    if (presentStoredTurnError(text) || text.trim()) return false;
    if (getToolRequests(message).length) return true;
  }
  return false;
}
