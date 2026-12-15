import { vi } from 'vitest';

import type { ShortcutSurface, ShortcutSystem } from '../shortcuts/registry';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';

const PLATFORM = { mac: 'darwin', windows: 'win32', linux: 'linux' } as const;
const BROWSER = { mac: 'MacIntel', windows: 'Win32', linux: 'Linux x86_64' } as const;

/**
 * Puts the test at this keyboard, in the desktop app or in a page `biorouter serve` gives a
 * browser, where the stand-in for `window.electron` always says Linux. Returns what undoes it.
 */
export function atKeyboard(
  system: ShortcutSystem,
  surface: ShortcutSurface = 'desktop'
): () => void {
  const electron = Object.getOwnPropertyDescriptor(window, 'electron');
  const served = surface === 'served';
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: { ...window.electron, platform: served ? 'linux' : PLATFORM[system] },
  });
  const browser = vi.spyOn(navigator, 'platform', 'get').mockReturnValue(BROWSER[system]);
  const root = document.documentElement.dataset;
  if (served) root.biorouterSurface = BROWSER_SURFACE_MARKER;
  else delete root.biorouterSurface;
  return () => {
    browser.mockRestore();
    delete root.biorouterSurface;
    if (electron) Object.defineProperty(window, 'electron', electron);
    else delete (window as { electron?: unknown }).electron;
  };
}
