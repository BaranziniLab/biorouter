/**
 * The tab keys, shared by the chat strip and the side panel's: which tab is next, which one a
 * number means, and which strip answers. The keys themselves are `tab.next`, `tab.previous` and
 * `tab.1` to `tab.last` in `shortcuts/registry.ts`, and `shortcuts/useAppCommands.ts` hears them.
 *
 * They are ⌃Tab on macOS too: ⌘Tab is the system's, and Safari and Chrome use ⌃Tab. They work
 * while you type, because ⌃Tab means nothing in a text field and the composer is where the
 * keyboard mostly is.
 */
import type { CommandId } from '../shortcuts/registry';

/** The place a number key asks for, counted from 1, or `'last'` for ⌘9. Null for any other key. */
export function tabPlaceOf(id: CommandId): number | 'last' | null {
  if (id === 'tab.last') return 'last';
  const number = /^tab\.([1-8])$/.exec(id);
  return number ? Number(number[1]) : null;
}

/**
 * The index of the tab in that place, or null when there is none and the key does nothing.
 *
 * Places go left to right as the strip is drawn, with the tabs behind the overflow button
 * included: that is the order of the strip's own list, never of what fits on screen.
 */
export function numberedTabIndex(length: number, place: number | 'last'): number | null {
  const index = place === 'last' ? length - 1 : place - 1;
  return index >= 0 && index < length ? index : null;
}

/**
 * The index of the tab to activate, or null when there is nothing to do.
 *
 * Null for 0 tabs, for 1 tab (cycling to yourself is not a move), and for an
 * unknown active index. Wraps in both directions — the last tab's Ctrl+Tab
 * lands on the first, which is the browser behaviour users are reaching for.
 */
export function nextTabIndex(length: number, activeIndex: number, offset: 1 | -1): number | null {
  if (length < 2) return null;
  if (activeIndex < 0 || activeIndex >= length) return null;
  // `+ length` before the modulo: JS's % keeps the sign of the dividend, so
  // (0 - 1) % 3 is -1, not 2, and Ctrl+Shift+Tab off the first tab would index
  // out of the array instead of wrapping to the last.
  return (activeIndex + offset + length) % length;
}

/**
 * The marker the artifact/preview panel puts on its root element.
 *
 * Focus is the arbiter between the two strips, so it needs a stable anchor. A
 * `data-testid` would have worked mechanically, but a testid is a promise to
 * tests, not to production code — behaviour hanging off one is how a harmless
 * testid rename becomes a broken shortcut.
 */
export const ARTIFACT_PANEL_ATTR = 'data-br-panel-artifact';

/**
 * Is the event aimed at the side panel? With `key`, at that chat's panel: in a split each pane has
 * one, and the attribute's value says whose it is.
 *
 * A key pressed inside a figure's sandboxed frame never reaches this document, so with the focus
 * there the tab keys do nothing. A click on the panel's own controls brings them back.
 */
export function isWithinArtifactPanel(target: EventTarget | null, key?: string): boolean {
  if (!(target instanceof Element)) return false;
  const panel = target.closest(`[${ARTIFACT_PANEL_ATTR}]`);
  return panel !== null && (key === undefined || panel.getAttribute(ARTIFACT_PANEL_ATTR) === key);
}
