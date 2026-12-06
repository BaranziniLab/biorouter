import type { ProviderLineProps } from './ProviderLine';

/**
 * The provider dialog's `ProviderLine`, for an address being typed: the same reading the daemon
 * gives a saved row (`model_setup/destinations.rs`, `judge` and `display_host`), computed in the
 * renderer so the warning follows every keystroke.
 */

/** `https://api.openai.com/v1` reads `api.openai.com`; a port is kept; other text is trimmed. */
export function displayHost(address: string): string {
  const trimmed = address.trim();
  try {
    const url = new URL(trimmed);
    if (url.hostname) return url.port ? `${url.hostname}:${url.port}` : url.hostname;
  } catch {
    // Not a URL: shown as typed.
  }
  return trimmed.replace(/\/+$/, '');
}

/** A key that names a host rather than a path, a region or a program (`names_a_host`). */
export function namesAHost(name: string): boolean {
  const upper = name.toUpperCase();
  return (
    upper.endsWith('_HOST') || upper.endsWith('_ENDPOINT') || upper.startsWith('AWS_ENDPOINT_URL')
  );
}

/**
 * Where the key goes for the address in the field (`value`, else the declared default), and the
 * warning line when it is not the declared default. No line for a provider that sends no key.
 */
export function addressLine({
  value,
  declaredDefault,
  sendsKey,
}: {
  value: string | null | undefined;
  declaredDefault: string | null | undefined;
  sendsKey: boolean;
}): ProviderLineProps {
  const typed = value?.trim() ?? '';
  const fallback = declaredDefault?.trim() ?? '';
  const address = typed || fallback;
  if (!sendsKey || !address) return { host: null, note: null };
  const host = displayHost(address);
  const moved = typed !== '' && fallback !== '' && typed !== fallback;
  return {
    host,
    note: moved ? `Sends your key to ${host}, not ${displayHost(fallback)}.` : null,
  };
}
