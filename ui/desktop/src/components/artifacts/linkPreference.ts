import {
  noteWindowSettingChanged,
  WINDOW_SETTING_CHANGED_EVENT,
} from '../../settings/windowSettingChanged';

/**
 * Where a link clicked in a message opens (BB-02, Settings > Chat > Display > Open links in).
 *
 * The Biorouter Browser in the chat's panel by default, or the person's default browser. It is a
 * per viewer convenience, so it lives in this window's `localStorage`; storage that is closed or
 * cleared simply means the default.
 */
export type LinkTarget = 'biorouter' | 'default';

export const LINK_TARGET_STORAGE_KEY = 'biorouter:open-links-in';
export const DEFAULT_LINK_TARGET: LinkTarget = 'biorouter';

export function readLinkTarget(): LinkTarget {
  try {
    return localStorage.getItem(LINK_TARGET_STORAGE_KEY) === 'default' ? 'default' : 'biorouter';
  } catch {
    return DEFAULT_LINK_TARGET;
  }
}

export function writeLinkTarget(target: LinkTarget): void {
  try {
    localStorage.setItem(LINK_TARGET_STORAGE_KEY, target);
  } catch {
    // Storage closed: the default still applies.
  }
  noteWindowSettingChanged();
}

/**
 * Call `onChange` whenever the stored choice may have moved: another window wrote it (a `storage`
 * event naming the key, or naming none when storage was cleared), or this window did (a click, or
 * a chat's change applied here). Returns the unsubscribe, for `useSyncExternalStore`.
 */
export function subscribeLinkTarget(onChange: () => void): () => void {
  if (typeof window === 'undefined') return () => {};
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === LINK_TARGET_STORAGE_KEY) onChange();
  };
  window.addEventListener('storage', onStorage);
  window.addEventListener(WINDOW_SETTING_CHANGED_EVENT, onChange);
  return () => {
    window.removeEventListener('storage', onStorage);
    window.removeEventListener(WINDOW_SETTING_CHANGED_EVENT, onChange);
  };
}
