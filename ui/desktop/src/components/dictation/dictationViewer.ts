import { noteWindowSettingChanged } from '../../settings/windowSettingChanged';

/**
 * The microphone's per viewer settings, kept in this window's `localStorage`. They live apart from
 * the status store (`dictationStore.ts`, which re-exports them) so that a module that only reads or
 * writes them, such as the settings appliers, does not load the daemon client with them.
 */

export const DICTATION_VIEWER_KEY = 'biorouter:dictation-viewer';

/**
 * Per viewer settings in `localStorage`, never state that must persist: the
 * device, noise reduction, whether the microphone shows, the hosts whose
 * disclosure was shown or whose plain `http:` address was confirmed, and whether
 * the last status said policy forbade dictation (`policyOffHint`). Nothing hides
 * the microphone on that hint: under policy it stays in place, disabled, with the
 * policy's sentence (`resolveDictationPhase`). Every read and write is wrapped,
 * so a blocked storage behaves as the defaults.
 */
export interface DictationViewerSettings {
  deviceId?: string;
  deviceLabel?: string;
  noiseReduction: boolean;
  showButton: boolean;
  ackHosts: string[];
  policyOffHint: boolean;
}

const VIEWER_DEFAULTS: DictationViewerSettings = {
  noiseReduction: false,
  showButton: true,
  ackHosts: [],
  policyOffHint: false,
};

export function readDictationViewer(): DictationViewerSettings {
  try {
    const raw = window.localStorage.getItem(DICTATION_VIEWER_KEY);
    if (!raw) return { ...VIEWER_DEFAULTS };
    const parsed = JSON.parse(raw) as Partial<DictationViewerSettings>;
    return {
      ...(typeof parsed.deviceId === 'string' ? { deviceId: parsed.deviceId } : {}),
      ...(typeof parsed.deviceLabel === 'string' ? { deviceLabel: parsed.deviceLabel } : {}),
      noiseReduction: parsed.noiseReduction === true,
      showButton: parsed.showButton !== false,
      ackHosts: Array.isArray(parsed.ackHosts)
        ? parsed.ackHosts.filter((host): host is string => typeof host === 'string').slice(0, 64)
        : [],
      policyOffHint: parsed.policyOffHint === true,
    };
  } catch {
    return { ...VIEWER_DEFAULTS };
  }
}

export function writeDictationViewer(patch: Partial<DictationViewerSettings>): void {
  try {
    const next = { ...readDictationViewer(), ...patch };
    window.localStorage.setItem(DICTATION_VIEWER_KEY, JSON.stringify(next));
  } catch {
    // A private window or blocked storage: the setting lasts for this page only.
  }
  for (const listener of viewerListeners) listener();
  noteWindowSettingChanged();
}

const viewerListeners = new Set<() => void>();

/**
 * Hear every change to the viewer settings: a write in this window (Settings, or a chat's change
 * applied by `settings/appliers.ts`), and another window's through the `storage` event. The
 * floating microphone reads `showButton` through it, so hiding it from a chat hides it at once.
 */
export function subscribeDictationViewer(listener: () => void): () => void {
  const onStorage = (event: StorageEvent) => {
    if (event.key === DICTATION_VIEWER_KEY || event.key === null) listener();
  };
  viewerListeners.add(listener);
  window.addEventListener('storage', onStorage);
  return () => {
    viewerListeners.delete(listener);
    window.removeEventListener('storage', onStorage);
  };
}
