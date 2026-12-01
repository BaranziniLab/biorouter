function tooLarge(maxBytes: number): Error {
  return new Error(
    `The download is larger than ${Math.round(maxBytes / (1024 * 1024))} MB, more than any extension bundle needs. Nothing was changed.`
  );
}

export async function readBoundedResponse(
  res: Response,
  maxBytes: number,
  onProgress?: (percent: number) => void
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

  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    received += value.length;
    if (received > maxBytes) {
      await reader.cancel().catch(() => {});
      throw tooLarge(maxBytes);
    }
    chunks.push(value);
    if (total > 0) onProgress?.(Math.round((received / total) * 100));
  }

  return Buffer.concat(chunks);
}
