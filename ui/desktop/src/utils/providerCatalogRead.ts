/**
 * How a provider catalog read (`ConfigContext.getProviders`) may be answered.
 *
 * - `false`: the cached rows, or the request already out, or a new one.
 * - `true`: always a new request. Every refresh made after a write that did not pass
 *   through the config context (a custom provider saved, a profile removed, a coding
 *   agent signed in) asks this way, so it can never be answered by a request that left
 *   before the write did.
 * - `{ maxAgeMs }`: rows from a request that started at most `maxAgeMs` ago and after
 *   the last write the config context made or learned of, answered or still out;
 *   otherwise a new request. For readers that want a recent list but follow no write of
 *   their own: a page or a composer mounting. Readers mounting together (a page and its
 *   StrictMode twin, a composer per pane, a quick run of tab switches) share one
 *   request, so the per-provider probes the daemon runs for each `/config/providers`
 *   run once rather than once per reader.
 *
 * Kept out of `ConfigContext.tsx` so a test that replaces that module with a factory
 * does not have to know about it.
 */
export type ProviderCatalogRead = boolean | { maxAgeMs: number };

/**
 * What a page asks for when it mounts warm (the Models page, the provider setup page): a
 * list asked within the last second will do. A refresh after a setup write still asks
 * `true`.
 */
export const PAGE_MOUNT_PROVIDER_CATALOG: ProviderCatalogRead = { maxAgeMs: 1_000 };
