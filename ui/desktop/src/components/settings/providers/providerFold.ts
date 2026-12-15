import type { ProviderDetails } from '../../../api';
import { foldedCount } from '../../ui/show-all';

/** A folded section draws at least this many rows, so a tab with nothing set up has a start. */
export const FOLDED_PROVIDER_ROWS = 5;

/** One section's rows as they were arranged when the catalog opened, by provider name. */
export interface ProviderFold {
  order: readonly string[];
  /** The rows a folded section draws. Every row of `order` when the section is too short to fold. */
  shown: readonly string[];
}

/** An account (`claude_code@lab`) belongs to the provider named before its `@`. */
const baseOf = (name: string) => name.split('@')[0];

/** Keys saved, or saved and unable to run just now (`unavailable_reason`): either is the person's. */
export const isSetUp = (provider: ProviderDetails) =>
  provider.is_configured || Boolean(provider.unavailable_reason);

/**
 * How a section of the catalog opens: the providers in use, then the ones set up, then the rest,
 * each in the order the section already has (`getOrderedProviderGroups`: the pinned suggestions,
 * then by name). Folded, it draws every provider in use or set up, however many, and tops up with
 * suggestions to {@link FOLDED_PROVIDER_ROWS}.
 *
 * A provider and its accounts move and fold as one block, in the standing of the best of them.
 */
export function foldProviders(
  providers: readonly ProviderDetails[],
  inUse: ReadonlySet<string>
): ProviderFold {
  const blocks = new Map<string, ProviderDetails[]>();
  for (const provider of providers) {
    const base = baseOf(provider.name);
    blocks.set(base, [...(blocks.get(base) ?? []), provider]);
  }
  const standing = (block: readonly ProviderDetails[]) =>
    block.some((provider) => inUse.has(provider.name)) ? 0 : block.some(isSetUp) ? 1 : 2;
  const ordered = [...blocks.values()]
    .map((block) => ({ block, rank: standing(block) }))
    .sort((a, b) => a.rank - b.rank);

  let shown = 0;
  for (const { block, rank } of ordered) {
    if (rank === 2 && shown >= FOLDED_PROVIDER_ROWS) break;
    shown += block.length;
  }
  const order = ordered.flatMap(({ block }) => block.map((provider) => provider.name));
  return { order, shown: order.slice(0, foldedCount(order.length, shown)) };
}

/**
 * The section's providers in the order it opened with. A provider that arrived since (a custom
 * provider, a new account) sits after its own provider's rows, or at the end.
 */
export function arrangeProviders(
  providers: readonly ProviderDetails[],
  order: readonly string[]
): ProviderDetails[] {
  const byName = new Map(providers.map((provider) => [provider.name, provider]));
  const rows = order.flatMap((name) => byName.get(name) ?? []);
  for (const provider of providers) {
    if (order.includes(provider.name)) continue;
    let at = rows.length;
    while (at > 0 && baseOf(rows[at - 1].name) !== baseOf(provider.name)) at -= 1;
    rows.splice(at || rows.length, 0, provider);
  }
  return rows;
}

/**
 * The rows a folded section draws now: those it opened with, those that arrived since, and any
 * other `stays` names (in use or set up by now, or holding something the person has open).
 */
export function foldedProviders(
  rows: readonly ProviderDetails[],
  fold: ProviderFold,
  stays: (provider: ProviderDetails) => boolean
): ProviderDetails[] {
  const drawn = new Set(
    rows
      .filter(
        (provider) =>
          fold.shown.includes(provider.name) ||
          !fold.order.includes(provider.name) ||
          stays(provider)
      )
      .map((provider) => baseOf(provider.name))
  );
  const folded = rows.filter((provider) => drawn.has(baseOf(provider.name)));
  return foldedCount(rows.length, folded.length) === rows.length ? [...rows] : folded;
}
