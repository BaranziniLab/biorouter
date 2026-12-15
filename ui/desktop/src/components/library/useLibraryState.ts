import { useEffect, useRef, useState } from 'react';
import type { LibraryAction, LibraryItem, LibraryKind } from './types';

const FOLD_KEY = 'biorouter:library-folds';
function readFolds(): Record<string, boolean> {
  try {
    const stored = JSON.parse(sessionStorage.getItem(FOLD_KEY) ?? '{}');
    if (!stored || Array.isArray(stored)) return {};
    return Object.fromEntries(
      Object.entries(stored).filter((entry): entry is [string, boolean] => entry[1] === !!entry[1])
    );
  } catch {
    return {};
  }
}

/**
 * The page's folds. Each is open or closed by default, and what the person chose wins for the
 * rest of the window's session, so only their choices are stored.
 */
export function useFolds(kind: LibraryKind, openByDefault: string[]) {
  const [chosen, setChosen] = useState(() =>
    Object.entries(readFolds()).filter(([key]) => key.startsWith(kind + ':'))
  );
  const folds = new Map(chosen);
  function isOpen(key: string) {
    return folds.get(kind + ':' + key) ?? openByDefault.includes(key);
  }
  function setOpen(keys: string[], value = true) {
    for (const key of keys) folds.set(kind + ':' + key, value);
    try {
      sessionStorage.setItem(
        FOLD_KEY,
        JSON.stringify({ ...readFolds(), ...Object.fromEntries(folds) })
      );
    } catch {
      /* In-memory folds still work when storage is blocked. */
    }
    setChosen([...folds]);
  }
  return { isOpen, setOpen };
}

/**
 * Where a row sits in its group: first what has an update or arrived since the page opened, then
 * what was on when the row first showed, then what was off, each by name. A row keeps its place
 * while the person is here, so switching one off or updating it never moves it.
 */
export function useRowOrder(items: LibraryItem[], ready: boolean) {
  const [places, setPlaces] = useState(new Map<string, number>());
  const placeOf = (item: LibraryItem) => (item.updateVersion ? 0 : item.enabled === false ? 2 : 1);
  const moved = items.filter(
    (item) => !places.has(item.id) || (item.updateVersion && places.get(item.id))
  );
  if (ready && moved.length) {
    const next = new Map(places);
    for (const item of moved) next.set(item.id, places.size ? 0 : placeOf(item));
    setPlaces(next);
  }
  const rank = (item: LibraryItem) => places.get(item.id) ?? placeOf(item);
  return {
    inOrder: (a: LibraryItem, b: LibraryItem) => rank(a) - rank(b) || a.name.localeCompare(b.name),
    reset: () => setPlaces(new Map()),
  };
}

export function useItemActions(items: LibraryItem[], close: () => void) {
  const running = useRef(new Set<string>());
  const [waiting, setWaiting] = useState(new Map<string, string>());
  const [progress, setProgress] = useState(new Map<string, string>());
  const [error, setError] = useState<{ id: string; message: string }>();
  const busy = new Map(waiting);
  for (const item of items) if (item.busy) busy.set(item.id, item.busy);
  const key = JSON.stringify([...busy]);
  useEffect(() => {
    const requests = new Map<string, string>(JSON.parse(key));
    setProgress((previous) => new Map([...previous].filter(([id]) => requests.has(id))));
    const timer = setTimeout(() => setProgress(requests), 400);
    return () => clearTimeout(timer);
  }, [key]);
  async function run(item: LibraryItem, action: LibraryAction) {
    if (item.busy || action.disabled || running.current.has(item.id)) return;
    running.current.add(item.id);
    setError(undefined);
    if (action.closeCard) close();
    try {
      const result = action.onSelect();
      if (result) {
        setWaiting((previous) => new Map(previous).set(item.id, action.label + '…'));
        await result;
      }
    } catch (err) {
      setError({ id: item.id, message: err instanceof Error ? err.message : String(err) });
    } finally {
      running.current.delete(item.id);
      setWaiting((previous) => {
        if (!previous.has(item.id)) return previous;
        const next = new Map(previous);
        next.delete(item.id);
        return next;
      });
    }
  }
  return { run, error, progress, busy };
}

export function grouped(items: LibraryItem[], fallback: string, order: string[] = []) {
  const groups = new Map<string, LibraryItem[]>(order.map((key) => [key, []]));
  for (const item of items) {
    const name = (item.source === 'market' ? item.category : item.group) || fallback;
    const group = groups.get(name) ?? [];
    group.push(item);
    groups.set(name, group);
  }
  return [...groups].filter(([, rows]) => rows.length);
}
