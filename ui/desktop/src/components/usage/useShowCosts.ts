import { useEffect, useState } from 'react';
import { useSettingRevision } from '../../settings/useSettingValue';

/** Whether costs are shown (Settings > Chats > Show costs): on unless the person turned them off. */
export function readShowCosts(): boolean {
  try {
    return localStorage.getItem('show_pricing') !== 'false';
  } catch {
    return true;
  }
}

/**
 * The Show costs setting, live: a change in this window (`settings/appliers.ts`), from a chat, or
 * from another window (a `storage` event naming the key, or none when storage was cleared) is
 * read at once.
 */
export function useShowCosts(): boolean {
  const [show, setShow] = useState(readShowCosts);
  const revision = useSettingRevision('display.show_costs');
  useEffect(() => {
    if (revision > 0) setShow(readShowCosts());
  }, [revision]);
  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === 'show_pricing') setShow(readShowCosts());
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);
  return show;
}
