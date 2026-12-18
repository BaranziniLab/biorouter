import { useEffect, useRef } from 'react';
import type { CommandId } from '../../../shortcuts/registry';
import {
  ARTIFACT_PANEL_ATTR,
  isWithinArtifactPanel,
  nextTabIndex,
  numberedTabIndex,
  tabPlaceOf,
} from '../../../utils/tabCycle';
import { panelStore } from './panelStore';
import type { PanelKey } from './panelTypes';

/**
 * The side panel's share of the app's shortcuts, while the focus is in it (panel.md 11): its tabs,
 * back and forward in the tab in front, and its location where the chat has a message box. With
 * the focus anywhere else these are the chat's, or the page's.
 *
 * The panel listens for no key but Escape. The app's one listener and its menu hear the rest, and
 * ask the panel first (`shortcuts/useAppCommands.ts`). Its own show and hide, and ⌘W, are in
 * `panelToggleRegistry.ts`.
 */

export interface PanelKeys {
  panelKey: PanelKey;
  isOpen: boolean;
  /** False when the place can only be read (an artifact, a replay). */
  editLocation(): boolean;
  back(): void;
  forward(): void;
  /** Folds the tree that lies over the content. False when there is none. */
  foldTree(): boolean;
}

/** The panels on screen, one for each pane of a split. */
const panels = new Map<PanelKey, () => PanelKeys>();

/**
 * Runs a command in this chat's panel. False when there is nothing to do, and the key is left
 * alone. Null when the command is not the panel's to run.
 */
export function runPanelCommandIn(key: PanelKey, id: CommandId): boolean | null {
  const panel = panels.get(key)?.();
  if (!panel?.isOpen) return null;
  const { tabs, activeTabId } = panelStore.get(key);
  const show = (index: number | null) => {
    if (index !== null) panelStore.activate(key, tabs[index].id);
    return index !== null;
  };
  const step = (offset: 1 | -1) =>
    show(
      nextTabIndex(
        tabs.length,
        tabs.findIndex((tab) => tab.id === activeTabId),
        offset
      )
    );
  switch (id) {
    case 'tab.next':
      return step(1);
    case 'tab.previous':
      return step(-1);
    case 'go.back':
      panel.back();
      return true;
    case 'go.forward':
      panel.forward();
      return true;
    // A place that can only be read has nothing to type in. The message box has.
    case 'composer.focus':
      return panel.editLocation() || null;
    default: {
      const place = tabPlaceOf(id);
      if (place === null) return null;
      show(numberedTabIndex(tabs.length, place));
      return true;
    }
  }
}

/** The same for the panel that holds the focus. Null when none does. */
export function runPanelCommand(id: CommandId, target: EventTarget | null): boolean | null {
  if (!(target instanceof Element)) return null;
  const key = target.closest(`[${ARTIFACT_PANEL_ATTR}]`)?.getAttribute(ARTIFACT_PANEL_ATTR);
  return key ? runPanelCommandIn(key as PanelKey, id) : null;
}

export function usePanelShortcuts(keys: PanelKeys): void {
  const now = useRef(keys);
  now.current = keys;
  const { panelKey } = keys;
  useEffect(() => {
    const read = () => now.current;
    panels.set(panelKey, read);
    return () => {
      if (panels.get(panelKey) === read) panels.delete(panelKey);
    };
  }, [panelKey]);
  useEffect(() => {
    /** After everything nearer had its turn: the field, the find bar, a menu, an area. */
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      const { panelKey, isOpen, foldTree } = now.current;
      if (!isOpen || !isWithinArtifactPanel(event.target, panelKey)) return;
      if (foldTree()) event.preventDefault();
    };
    window.addEventListener('keydown', onEscape);
    return () => window.removeEventListener('keydown', onEscape);
  }, []);
}
