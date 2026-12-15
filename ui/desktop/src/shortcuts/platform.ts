import { isBrowserSurface } from '../utils/surface';
import type { ShortcutSurface, ShortcutSystem } from './registry';

/**
 * Which keyboard the person is at: the one place that decides it, for a hint and for a listener.
 *
 * - On the desktop, what Electron says.
 * - In a page `biorouter serve` gives a browser, what the browser says. The stand-in for
 *   `window.electron` there always reports Linux, because the server can be any machine, so a Mac
 *   browser would be shown Ctrl.
 *
 * Both are asked on every call. `renderer.tsx` marks the page as served after a module here may
 * already have been read (see `utils/surface.ts`), and a test changes them as it goes.
 */

/** A Node or Electron platform name as one of the three systems. The main process passes
 * `process.platform`. */
export function systemFromPlatform(platform: string): ShortcutSystem {
  if (platform === 'darwin') return 'mac';
  return platform === 'win32' ? 'windows' : 'linux';
}

function systemFromBrowser(): ShortcutSystem {
  if (typeof navigator === 'undefined') return 'linux';
  const name =
    (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ||
    navigator.platform ||
    '';
  // An iPad or an iPhone with a keyboard has a Command key.
  if (/mac|iphone|ipad|ipod|ios/i.test(name)) return 'mac';
  return /win/i.test(name) ? 'windows' : 'linux';
}

/** The desktop app, or a served page. */
export function shortcutSurface(): ShortcutSurface {
  return isBrowserSurface() ? 'served' : 'desktop';
}

/** The system whose keys to show and to answer. */
export function shortcutSystem(): ShortcutSystem {
  const platform =
    typeof window === 'undefined'
      ? undefined
      : (window as Window & { electron?: { platform?: string } }).electron?.platform;
  if (platform && shortcutSurface() === 'desktop') return systemFromPlatform(platform);
  return systemFromBrowser();
}
