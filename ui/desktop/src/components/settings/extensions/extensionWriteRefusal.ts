/**
 * An extension write the daemon refused for a reason the person can act on.
 *
 * `POST /config/extensions` answers a name Biorouter keeps for one of its own capabilities (for
 * example `crew`) with a 400 whose body is one sentence saying so. Every other failure of that
 * route is a bare 500. Until the daemon refused it, such a write was kept in `config.yaml`, the
 * dialog said "Extension added and enabled", and the next read dropped the extension.
 *
 * The dialog that made the write shows `message` and stays open, so the person can choose
 * another name without typing the rest again (`ExtensionModal`).
 */
export class ExtensionWriteRefused extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ExtensionWriteRefused';
  }
}

/**
 * The sentence a refused extension write carries, or `null` for any other failure.
 *
 * The generated client throws the response BODY, not an `Error` (`describeRequestFailure` in
 * `utils/conversionUtils.ts`): the route's refusal is plain text, so it arrives as a string,
 * while its bare 500 arrives as `{}`. Markup is never shown as a sentence: a page some proxy
 * wrote in front of the daemon is a failure, not a refusal.
 */
export function extensionWriteRefusal(error: unknown): string | null {
  if (error instanceof ExtensionWriteRefused) return error.message;
  if (typeof error !== 'string') return null;
  const sentence = error.trim();
  return sentence && !sentence.includes('<') ? sentence : null;
}
