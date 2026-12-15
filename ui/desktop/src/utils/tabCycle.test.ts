import { afterEach, beforeEach, describe, it, expect } from 'vitest';
import {
  isTabCycleEvent,
  numberedTabIndex,
  tabCycleOffset,
  tabPlaceOf,
  nextTabIndex,
  isWithinArtifactPanel,
  ARTIFACT_PANEL_ATTR,
} from './tabCycle';

const electron = window.electron;
const at = (platform: string) =>
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: { ...electron, platform },
  });

beforeEach(() => void at('darwin'));
afterEach(() => {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: electron,
  });
});

const evt = (over: Partial<Parameters<typeof isTabCycleEvent>[0]> = {}) => ({
  key: 'Tab',
  code: 'Tab',
  ctrlKey: true,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...over,
});

describe('isTabCycleEvent — what counts as the gesture', () => {
  it('accepts Ctrl+Tab', () => {
    expect(isTabCycleEvent(evt())).toBe(true);
  });

  it('accepts Ctrl+Shift+Tab (shift picks direction, not whether it fires)', () => {
    expect(isTabCycleEvent(evt({ shiftKey: true }))).toBe(true);
  });

  it('ignores plain Tab, so Tab still moves focus normally', () => {
    // The whole reason the shortcut can live without a text-input guard.
    expect(isTabCycleEvent(evt({ ctrlKey: false }))).toBe(false);
  });

  it('ignores Cmd+Tab — the OS owns it and we must never appear to handle it', () => {
    expect(isTabCycleEvent(evt({ ctrlKey: false, metaKey: true }))).toBe(false);
    // Even Ctrl+Cmd+Tab is not ours.
    expect(isTabCycleEvent(evt({ metaKey: true }))).toBe(false);
  });

  it('ignores Ctrl+Alt+Tab', () => {
    expect(isTabCycleEvent(evt({ altKey: true }))).toBe(false);
  });

  it('ignores other Ctrl keys', () => {
    expect(isTabCycleEvent(evt({ key: 'w', code: 'KeyW' }))).toBe(false);
  });

  it('goes on while the keys are held', () => {
    expect(isTabCycleEvent(evt({ repeat: true }))).toBe(true);
    expect(tabCycleOffset(evt({ repeat: true, shiftKey: true }))).toBe(-1);
  });
});

/** The second keys of `tab.next` and `tab.previous`, which hold Shift in both directions on a Mac. */
const BRACKET_RIGHT = evt({
  key: '}',
  code: 'BracketRight',
  ctrlKey: false,
  metaKey: true,
  shiftKey: true,
});
const BRACKET_LEFT = { ...BRACKET_RIGHT, key: '{', code: 'BracketLeft' };
const PAGE_DOWN = evt({ key: 'PageDown', code: 'PageDown' });
const PAGE_UP = evt({ key: 'PageUp', code: 'PageUp' });

describe('tabCycleOffset — which way', () => {
  it('forward without Shift', () => {
    expect(tabCycleOffset(evt())).toBe(1);
  });
  it('backward with Shift', () => {
    expect(tabCycleOffset(evt({ shiftKey: true }))).toBe(-1);
  });
  it('⇧⌘] forward and ⇧⌘[ back, on macOS', () => {
    expect(isTabCycleEvent(BRACKET_RIGHT)).toBe(true);
    expect(tabCycleOffset(BRACKET_RIGHT)).toBe(1);
    expect(isTabCycleEvent(BRACKET_LEFT)).toBe(true);
    expect(tabCycleOffset(BRACKET_LEFT)).toBe(-1);
    expect(isTabCycleEvent(PAGE_DOWN)).toBe(false);
  });
  it('Ctrl+Page Down forward and Ctrl+Page Up back, on Windows and Linux', () => {
    at('win32');
    expect(isTabCycleEvent(PAGE_DOWN)).toBe(true);
    expect(tabCycleOffset(PAGE_DOWN)).toBe(1);
    expect(isTabCycleEvent(PAGE_UP)).toBe(true);
    expect(tabCycleOffset(PAGE_UP)).toBe(-1);
    expect(isTabCycleEvent(BRACKET_RIGHT)).toBe(false);
  });
});

describe('numbered tabs', () => {
  it('reads the place from the command', () => {
    expect(tabPlaceOf('tab.1')).toBe(1);
    expect(tabPlaceOf('tab.8')).toBe(8);
    expect(tabPlaceOf('tab.last')).toBe('last');
    expect(tabPlaceOf('tab.next')).toBeNull();
    expect(tabPlaceOf('chat.new')).toBeNull();
  });

  it('counts from the left, and the last is the last however many there are', () => {
    expect(numberedTabIndex(3, 1)).toBe(0);
    expect(numberedTabIndex(3, 3)).toBe(2);
    expect(numberedTabIndex(3, 'last')).toBe(2);
    expect(numberedTabIndex(12, 'last')).toBe(11);
  });

  it('does nothing for a number with no tab', () => {
    expect(numberedTabIndex(3, 4)).toBeNull();
    expect(numberedTabIndex(0, 1)).toBeNull();
    expect(numberedTabIndex(0, 'last')).toBeNull();
  });
});

describe('nextTabIndex — which tab is next', () => {
  it('steps left to right', () => {
    expect(nextTabIndex(3, 0, 1)).toBe(1);
    expect(nextTabIndex(3, 1, 1)).toBe(2);
  });

  it('wraps forward off the last tab to the first', () => {
    expect(nextTabIndex(3, 2, 1)).toBe(0);
  });

  it('wraps backward off the first tab to the LAST, not to -1', () => {
    // JS % keeps the dividend's sign: (0 - 1) % 3 === -1. The `+ length` in the
    // implementation is the whole point of this case.
    expect(nextTabIndex(3, 0, -1)).toBe(2);
  });

  it('steps backward', () => {
    expect(nextTabIndex(3, 2, -1)).toBe(1);
  });

  it('no-ops with one tab — cycling to yourself is not a move', () => {
    expect(nextTabIndex(1, 0, 1)).toBeNull();
    expect(nextTabIndex(1, 0, -1)).toBeNull();
  });

  it('no-ops with zero tabs', () => {
    expect(nextTabIndex(0, -1, 1)).toBeNull();
  });

  it('no-ops when the active index is unknown or out of range', () => {
    expect(nextTabIndex(3, -1, 1)).toBeNull();
    expect(nextTabIndex(3, 3, 1)).toBeNull();
  });

  it('a full forward cycle returns to the start and visits every tab once', () => {
    const seen: number[] = [];
    let i = 0;
    for (let n = 0; n < 4; n++) {
      i = nextTabIndex(4, i, 1)!;
      seen.push(i);
    }
    expect(seen).toEqual([1, 2, 3, 0]);
  });

  it('forward then backward is the identity, at every position', () => {
    for (let i = 0; i < 4; i++) {
      expect(nextTabIndex(4, nextTabIndex(4, i, 1)!, -1)).toBe(i);
    }
  });
});

describe('isWithinArtifactPanel — the sole arbiter between the two strips', () => {
  it('true for an element inside the panel', () => {
    const panel = document.createElement('aside');
    panel.setAttribute(ARTIFACT_PANEL_ATTR, '');
    const inner = document.createElement('button');
    panel.appendChild(inner);
    document.body.appendChild(panel);

    expect(isWithinArtifactPanel(inner)).toBe(true);
    // The panel root itself counts — closest() includes self.
    expect(isWithinArtifactPanel(panel)).toBe(true);
    panel.remove();
  });

  it('false for an element outside it — the chat strip answers there', () => {
    const outside = document.createElement('textarea');
    document.body.appendChild(outside);
    expect(isWithinArtifactPanel(outside)).toBe(false);
    outside.remove();
  });

  it('false for a non-Element target (window/document keydowns)', () => {
    // The default when nothing is focused: keydown targets document.body or
    // window. Chat must answer, which is the browser default.
    expect(isWithinArtifactPanel(null)).toBe(false);
    expect(isWithinArtifactPanel(window)).toBe(false);
  });
});
