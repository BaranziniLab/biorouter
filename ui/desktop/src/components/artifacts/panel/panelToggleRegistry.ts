import { useEffect, useRef } from 'react';
import { isWithinArtifactPanel } from '../../../utils/tabCycle';
import { panelStore } from './panelStore';
import type { PanelKey } from './panelTypes';

/**
 * Show or Hide Side Panel (Option+Cmd+B, Ctrl+Alt+B) and Cmd+W inside the panel (panel.md 11).
 *
 * The keys arrive at the app root (App.tsx: the desktop menu's `toggle-side-panel` event, or one
 * keydown listener in `biorouter serve`; Cmd+W through the close ladder), and the panel that
 * answers is the active chat's. The idiom is `closeActiveTabRegistry.ts`: the host registers while
 * it is the one on screen, the root asks, and a disposer clears only its own handler, so a
 * StrictMode double mount cannot leave the registry empty.
 */
export interface PanelCommandHandler {
  /** The panel on screen: the active chat's, or Home's. */
  key: PanelKey;
  /** Shows the panel, or hides it. */
  toggle(): void;
  /** Closes the panel's tab in front when focus is inside the open panel; true when it did. */
  closeFocusedTab(): boolean;
}

let handler: PanelCommandHandler | null = null;

export function registerPanelCommands(next: PanelCommandHandler): () => void {
  handler = next;
  return () => {
    if (handler === next) handler = null;
  };
}

/** True when a panel took the toggle. */
export function requestPanelToggle(): boolean {
  if (!handler) return false;
  handler.toggle();
  return true;
}

/** The Cmd+W rung: true when a panel tab was closed. */
export function requestClosePanelTab(): boolean {
  return handler ? handler.closeFocusedTab() : false;
}

/** The panel on screen, if a host is registered. */
export function activePanelKey(): PanelKey | null {
  return handler?.key ?? null;
}

/** Whether a key event is the side panel's chord: Option+Cmd+B on a Mac, Ctrl+Alt+B elsewhere. */
export function isPanelToggleChord(event: KeyboardEvent): boolean {
  // `code`, not `key`: Option changes the character a key types.
  return (
    event.code === 'KeyB' && event.altKey && (event.metaKey || event.ctrlKey) && !event.shiftKey
  );
}

/**
 * A host registers its panel while it is the one on screen. Cmd+W closes the panel's tab in front
 * only while focus is inside the open panel; anywhere else it falls through to the chat's tab.
 */
export function usePanelCommands({
  key,
  enabled,
  toggle,
}: {
  key: PanelKey;
  enabled: boolean;
  toggle: () => void;
}): void {
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;
  useEffect(() => {
    if (!enabled) return;
    return registerPanelCommands({
      key,
      toggle: () => toggleRef.current(),
      closeFocusedTab: () => {
        const panel = panelStore.get(key);
        if (!panel.open || !panel.activeTabId) return false;
        if (typeof document === 'undefined' || !isWithinArtifactPanel(document.activeElement)) {
          return false;
        }
        panelStore.closeTab(key, panel.activeTabId);
        return true;
      },
    });
  }, [enabled, key]);
}

/** Tests only. */
export function resetPanelCommands(): void {
  handler = null;
}
