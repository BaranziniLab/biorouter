/**
 * The live check could not reach the provider's address, so it says nothing about the key
 * (`CheckProviderResponse.unreachable`, a 200, where a rejected key is a 422). Nothing has been
 * saved when it is thrown; the dialog offers **Save anyway** and **Try again**.
 *
 * In its own module, not beside the submit handler that throws it, so a test that replaces the
 * handler still has the class the dialog tells this failure apart by.
 */
export class UnreachableProviderError extends Error {
  /** The daemon's error class: `network`, `server` or `rate_limit`, when it names one. */
  readonly errorClass: string | null;
  constructor(errorClass: string | null | undefined) {
    super('The provider could not be reached, so the key was not checked.');
    this.name = 'UnreachableProviderError';
    this.errorClass = errorClass ?? null;
  }
}
