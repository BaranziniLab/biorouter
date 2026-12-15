import { afterEach, describe, expect, it, vi } from 'vitest';

import { BROWSER_SURFACE_MARKER } from '../utils/surface';
import { shortcutSurface, shortcutSystem, systemFromPlatform } from './platform';

const electron = window.electron;

function at(platform: string | undefined, browser: string, served = false) {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: platform === undefined ? undefined : { ...electron, platform },
  });
  vi.spyOn(navigator, 'platform', 'get').mockReturnValue(browser);
  if (served) document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
}

afterEach(() => {
  vi.restoreAllMocks();
  delete document.documentElement.dataset.biorouterSurface;
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: electron,
  });
});

it('reads a platform name of Node or Electron', () => {
  expect(systemFromPlatform('darwin')).toBe('mac');
  expect(systemFromPlatform('win32')).toBe('windows');
  expect(systemFromPlatform('linux')).toBe('linux');
  expect(systemFromPlatform('freebsd')).toBe('linux');
});

describe('which keyboard', () => {
  it('is what Electron says on the desktop, whatever the browser says', () => {
    at('win32', 'MacIntel');
    expect(shortcutSurface()).toBe('desktop');
    expect(shortcutSystem()).toBe('windows');
  });

  it('is what the browser says in a served page, where the stand-in always says Linux', () => {
    at('linux', 'MacIntel', true);
    expect(shortcutSurface()).toBe('served');
    expect(shortcutSystem()).toBe('mac');
    at('linux', 'Win32', true);
    expect(shortcutSystem()).toBe('windows');
    at('linux', 'iPad', true);
    expect(shortcutSystem()).toBe('mac');
    at('linux', 'Linux x86_64', true);
    expect(shortcutSystem()).toBe('linux');
  });

  it('is what the browser says where there is no Electron', () => {
    at(undefined, 'MacIntel');
    expect(shortcutSystem()).toBe('mac');
  });
});
