import { noteWindowSettingChanged } from '../../settings/windowSettingChanged';
import { DEFAULT_USAGE_RANGE, isUsageRange, type UsageRange } from '../../utils/usageStats';

/**
 * Home's usage range (Year, 30 days, 7 days): per viewer, so `localStorage` holds it. A module
 * store rather than state seeded once, so a chat's change (applied by `settings/appliers.ts`)
 * moves the card in this window without a reload, and another window's write arrives through the
 * `storage` event.
 */
export const HOME_USAGE_RANGE_STORAGE_KEY = 'biorouter-home-usage-range';

function readStoredRange(): UsageRange {
  try {
    const stored = window.localStorage.getItem(HOME_USAGE_RANGE_STORAGE_KEY);
    return isUsageRange(stored) ? stored : DEFAULT_USAGE_RANGE;
  } catch {
    return DEFAULT_USAGE_RANGE;
  }
}

const listeners = new Set<() => void>();
/** A range storage would not keep (site data blocked), held for this window until it reloads. */
let unsaved: UsageRange | null = null;

export const homeUsageRangeStore = {
  get(): UsageRange {
    return unsaved ?? readStoredRange();
  },
  set(range: UsageRange): void {
    try {
      window.localStorage.setItem(HOME_USAGE_RANGE_STORAGE_KEY, range);
      unsaved = null;
    } catch {
      // Blocked storage: the range still applies for this visit.
      unsaved = range;
    }
    for (const listener of listeners) listener();
    noteWindowSettingChanged();
  },
  subscribe(listener: () => void): () => void {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== HOME_USAGE_RANGE_STORAGE_KEY && event.key !== null) return;
      unsaved = null;
      listener();
    };
    listeners.add(listener);
    window.addEventListener('storage', onStorage);
    return () => {
      listeners.delete(listener);
      window.removeEventListener('storage', onStorage);
    };
  },
};
