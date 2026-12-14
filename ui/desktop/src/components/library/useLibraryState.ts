import { useEffect, useRef, useState } from 'react';
import type { LibraryAction, LibraryItem, LibraryKind } from './types';

const FOLD_KEY = 'biorouter:library-folds';
function readFolds(): string[] {
  try {
    const stored = JSON.parse(sessionStorage.getItem(FOLD_KEY) ?? '[]');
    return Array.isArray(stored) ? stored.filter((key) => typeof key === 'string') : [];
  } catch {
    return [];
  }
}

export function useFolds(kind: LibraryKind) {
  const [expanded, setExpanded] = useState(() => new Set(readFolds()));
  function isOpen(key: string) {
    return expanded.has(kind + ':' + key);
  }
  function setOpen(keys: string[], value = true) {
    const next = new Set([
      ...readFolds().filter((key) => !key.startsWith(kind + ':')),
      ...[...expanded].filter((key) => key.startsWith(kind + ':')),
    ]);
    for (const key of keys) {
      if (value) next.add(kind + ':' + key);
      else next.delete(kind + ':' + key);
    }
    try {
      sessionStorage.setItem(FOLD_KEY, JSON.stringify([...next]));
    } catch {
      /* In-memory folds still work when storage is blocked. */
    }
    setExpanded(next);
  }
  return { isOpen, setOpen };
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
