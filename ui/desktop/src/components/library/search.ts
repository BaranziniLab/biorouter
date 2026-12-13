import type { LibraryItem, LibraryKind } from './types';

type SearchEntry = Pick<LibraryItem, 'name' | 'description' | 'keywords' | 'tags' | 'category'>;

function escape(term: string) {
  return term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

export function terms(query: string) {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

export function rank<T extends SearchEntry>(items: T[], query: string): T[] {
  const patterns = terms(query).map((term) => ({
    term,
    start: new RegExp('(^|[^a-z0-9])' + escape(term), 'i'),
  }));
  function score(item: T) {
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
  }
  return items
    .map((item) => ({ item, score: score(item) }))
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.item.name.localeCompare(b.item.name))
    .map((entry) => entry.item);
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
  return { yours: rank(yours, query), market: rank(market, query) };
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
