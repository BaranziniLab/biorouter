import type { LibraryItem, LibraryKind } from './types';

type SearchEntry = Pick<LibraryItem, 'name' | 'description' | 'keywords' | 'tags' | 'category'>;

function escape(term: string) {
  return term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

export function terms(query: string) {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

function scorer(query: string) {
  const patterns = terms(query).map((term) => ({
    term,
    start: new RegExp('(^|[^a-z0-9])' + escape(term), 'i'),
  }));
  return (item: SearchEntry) => {
    let total = 0;
    for (const { term, start } of patterns) {
      if (item.name.toLowerCase().startsWith(term)) total += 100;
      else if (start.test(item.name)) total += 80;
      else if (item.keywords?.some((k) => start.test(k)) || item.tags?.some((k) => start.test(k)))
        total += 40;
      else if (start.test(item.category ?? '')) total += 30;
      else if (start.test(item.description)) total += 20;
      else return 0;
    }
    return total;
  };
}

function best<T extends SearchEntry>(items: T[], score: (item: T) => number) {
  return items
    .map((item) => ({ item, score: score(item) }))
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.item.name.localeCompare(b.item.name));
}

export function rank<T extends SearchEntry & { members?: SearchEntry[] }>(
  items: T[],
  query: string
): T[] {
  return rankBundles(items, query).rows;
}

/**
 * The matching rows, best first. A bundle is one row, found by its own words or by a member's.
 * `found` holds the members that match better than the bundle itself does: those rows open, and
 * show only these.
 */
function rankBundles<M extends SearchEntry, T extends SearchEntry & { members?: M[] }>(
  items: T[],
  query: string
) {
  const score = scorer(query);
  const found = new Map<T, M[]>();
  const rows = best(items, (item) => {
    const own = score(item);
    const members = best(item.members ?? [], score).filter((member) => member.score > own);
    if (!members.length) return own;
    found.set(
      item,
      members.map((member) => member.item)
    );
    // Just under a row of that name: the thing itself comes before what holds one.
    return members[0].score - 1;
  }).map((entry) => entry.item);
  return { rows, found };
}

export function highlightedParts(name: string, query: string) {
  const words = terms(query).sort((a, b) => b.length - a.length);
  if (!words.length) return [name];
  return name.split(new RegExp('(?<![a-z0-9])(' + words.map(escape).join('|') + ')', 'ig'));
}

export function searchLibrary(items: LibraryItem[], query: string, stay: ReadonlySet<string>) {
  const yours = items.filter(
    (item) => item.source !== 'market' && !(item.registryId && stay.has(item.registryId))
  );
  const installed = new Set(yours.map((item) => item.registryId));
  const market = items.filter(
    (item) => item.source === 'market' && !(item.registryId && installed.has(item.registryId))
  );
  const { rows, found } = rankBundles<LibraryItem, LibraryItem>(yours, query);
  return { yours: rows, market: rank(market, query), found };
}

export const titles: Record<LibraryKind, string> = {
  skill: 'Skills',
  extension: 'Extensions',
  workflow: 'Workflows',
};

export function publicKey(kind: LibraryKind, item?: LibraryItem) {
  const id = item?.registryId;
  return id && /^[a-z0-9][a-z0-9_.-]*$/i.test(id) ? kind + ':' + id : null;
}

export function trustedUrl(address?: string, download = false) {
  if (!address) return false;
  try {
    const url = new URL(address);
    return (
      url.protocol === 'https:' &&
      ['github.com', 'biorouter.ucsf.edu'].includes(url.host) &&
      !url.username &&
      !url.password &&
      (!download || /\.(zip|brxt|ya?ml)$/i.test(url.pathname))
    );
  } catch {
    return false;
  }
}
