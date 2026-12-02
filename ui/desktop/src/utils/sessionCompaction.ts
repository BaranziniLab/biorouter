import {
  getSessionCompaction,
  putSessionCompaction,
  type SessionCompactionResponse,
} from '../api';
import { userActionHeaders } from './userAction';

const pendingWrites = new Map<string, Promise<SessionCompactionResponse>>();

export async function readSessionCompaction(sessionId: string, signal: AbortSignal) {
  await pendingWrites.get(sessionId)?.catch(() => undefined);
  signal.throwIfAborted();
  const { data } = await getSessionCompaction({
    path: { session_id: sessionId },
    headers: await userActionHeaders(),
    signal,
    throwOnError: true,
  });
  return data;
}

export function writeSessionCompaction(
  sessionId: string,
  incarnation: string,
  threshold: number | null
) {
  const previous = pendingWrites.get(sessionId);
  const write = (async () => {
    const proof = await userActionHeaders();
    await previous?.catch(() => undefined);
    const { data } = await putSessionCompaction({
      path: { session_id: sessionId },
      headers: { ...proof, 'X-Biorouter-Session-Incarnation': incarnation },
      body: { threshold },
      throwOnError: true,
    });
    return data;
  })();
  pendingWrites.set(sessionId, write);
  const remove = () => {
    if (pendingWrites.get(sessionId) === write) pendingWrites.delete(sessionId);
  };
  void write.then(remove, remove);
  return write;
}
