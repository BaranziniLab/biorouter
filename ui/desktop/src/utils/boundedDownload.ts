function tooLarge(maxBytes: number): Error {
  return new Error(
    `The download is larger than ${Math.round(maxBytes / (1024 * 1024))} MB, more than any extension bundle needs. Nothing was changed.`
  );
}

export interface BoundedReadOptions {
  /**
   * Stops the read. A read waiting on a stalled body is ended by cancelling the
   * reader, so this holds whatever the fetch implementation does with its own
   * signal, and the read then rejects with the signal's reason.
   */
  signal?: AbortSignal;
  /** Called for each chunk that arrives, before it is counted. */
  onData?: () => void;
}

export async function readBoundedResponse(
  res: Response,
  maxBytes: number,
  onProgress?: (percent: number) => void,
  { signal, onData }: BoundedReadOptions = {}
): Promise<Buffer> {
  const total = Number(res.headers.get('content-length') || 0);
  if (total > maxBytes) {
    await res.body?.cancel().catch(() => {});
    throw tooLarge(maxBytes);
  }
  let received = 0;
  const chunks: Uint8Array[] = [];

  const reader = res.body?.getReader();
  if (!reader) throw new Error('No response body');

  // A cancelled reader ends a pending read with `done`, so the check after
  // each read is what turns it into the abort rather than a short download.
  const onAbort = () => void reader.cancel(signal?.reason).catch(() => {});
  signal?.addEventListener('abort', onAbort, { once: true });
  try {
    while (true) {
      signal?.throwIfAborted();
      const { done, value } = await reader.read();
      signal?.throwIfAborted();
      if (done) break;
      onData?.();
      received += value.length;
      if (received > maxBytes) {
        await reader.cancel().catch(() => {});
        throw tooLarge(maxBytes);
      }
      chunks.push(value);
      if (total > 0) onProgress?.(Math.round((received / total) * 100));
    }
  } finally {
    signal?.removeEventListener('abort', onAbort);
    // Also when the signal had aborted before the listener was added.
    if (signal?.aborted) onAbort();
  }

  return Buffer.concat(chunks);
}
