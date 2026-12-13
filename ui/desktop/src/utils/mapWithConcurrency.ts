/**
 * `Promise.all(items.map(fn))` with at most `limit` calls of `fn` in flight,
 * answered in the order of `items`.
 *
 * For a batch of filesystem work on the main process: every `fs` callback runs
 * in libuv's thread pool (four threads unless `UV_THREADPOOL_SIZE` says
 * otherwise), shared with every other `fs` call, DNS lookup and zlib job in the
 * process. Queuing thousands of operations at once
 * makes an unrelated read wait behind all of them; a bounded number in flight
 * keeps the pool busy and lets other work in between.
 *
 * Rejects with the first rejection, like `Promise.all`; calls already started
 * still run to completion, and no new one starts after it.
 */
export async function mapWithConcurrency<T, R>(
  items: readonly T[],
  limit: number,
  fn: (item: T, index: number) => Promise<R>
): Promise<R[]> {
  const results = new Array<R>(items.length);
  let next = 0;
  let failed = false;
  const worker = async () => {
    while (!failed && next < items.length) {
      const index = next++;
      try {
        results[index] = await fn(items[index], index);
      } catch (error) {
        failed = true;
        throw error;
      }
    }
  };
  const workers = Math.min(Math.max(1, Math.floor(limit) || 1), items.length);
  await Promise.all(Array.from({ length: workers }, worker));
  return results;
}
