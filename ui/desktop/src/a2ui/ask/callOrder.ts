import type { Message } from '../../api';
import { getElicitationContent, getToolRequests, getToolResponses } from '../../types/message';

/**
 * The transcript in the order a live chat drew it. Pure.
 *
 * The daemon keeps a question the moment it is asked, and the row that holds the call which asked
 * only when that step of the turn is over (`drain_elicitation_messages` in `agents/agent.rs`). Read
 * back, after a reload, the question stood above its own call: the call's row ("Presenting an
 * interactive view") moved below the question and the answer, and a question reloaded while it
 * waited read as "Ready when the reply ends", because its call seemed to come after it.
 *
 * A row is moved back above the question when it is the next thing the agent did after it (past
 * the person's answer and the rows nobody sees), it calls the extension that asks, none of those
 * calls has its result yet, and it was made no later than the question. A later call of the same
 * extension is made after the answer, so it stays where it is. Nothing else moves, and the same
 * array comes back when nothing does.
 */
export function inCallOrder(messages: Message[]): Message[] {
  let order: Message[] | undefined;
  for (let at = 0; at < (order ?? messages).length; at++) {
    const list = order ?? messages;
    const server = askingServer(list[at]);
    if (!server) continue;
    const found = asker(list, at, server);
    if (found === undefined) continue;
    order = [...list.slice(0, at), list[found], ...list.slice(at, found), ...list.slice(found + 1)];
    // The question is one row further down now.
    at++;
  }
  return order ?? messages;
}

const askingServer = (message: Message): string | undefined => {
  const data = getElicitationContent(message)?.data;
  return data?.actionType === 'elicitation' ? (data.server ?? undefined) : undefined;
};

const nameOf = (toolCall: unknown): string => {
  const call = toolCall as { value?: { name?: string }; name?: string } | undefined;
  return call?.value?.name ?? call?.name ?? '';
};

/** Something the person said: their answer, a steer. Not a tool's result. */
const isFromPerson = (message: Message): boolean =>
  message.role === 'user' &&
  message.metadata.userVisible &&
  message.content.some((content) => content.type !== 'toolResponse');

/** Where the row that asked the question at `at` stands, when it stands after it. */
function asker(messages: Message[], at: number, server: string): number | undefined {
  const question = messages[at];
  const prefix = `${server}__`;
  for (let next = at + 1; next < messages.length; next++) {
    const row = messages[next];
    if (!row.metadata.userVisible || isFromPerson(row) || getElicitationContent(row)) continue;
    const calls = getToolRequests(row);
    if (row.role !== 'assistant' || calls.length === 0) return undefined;
    const answered = new Set(
      messages.slice(0, at).flatMap((earlier) => getToolResponses(earlier).map(({ id }) => id))
    );
    const asks = calls.some(
      ({ id, toolCall }) => nameOf(toolCall).startsWith(prefix) && !answered.has(id)
    );
    return asks && row.created <= question.created ? next : undefined;
  }
  return undefined;
}
