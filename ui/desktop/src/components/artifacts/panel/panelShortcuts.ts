import { useEffect, useRef } from 'react';
import { firstPress } from '../../../shortcuts/firstPress';
import { matches, type KeyPress } from '../../../shortcuts/match';
import { takesText } from '../../../shortcuts/overlays';
import type { CommandId } from '../../../shortcuts/registry';
import {
  isTabCycleEvent,
  isWithinArtifactPanel,
  nextTabIndex,
  numberedTabIndex,
  tabCycleOffset,
  tabPlaceOf,
} from '../../../utils/tabCycle';
import { panelStore } from './panelStore';
import type { PanelKey } from './panelTypes';

/**
 * The keys of the side panel, while the focus is in it (panel.md 11). Which keys they are is
 * `shortcuts/registry.ts`'s; ⌘W and the panel's own show and hide come through the window's
 * commands (`panelToggleRegistry.ts`). With the focus anywhere else these keys are the chat's.
 */

const NUMBERED = [
  'tab.1',
  'tab.2',
  'tab.3',
  'tab.4',
  'tab.5',
  'tab.6',
  'tab.7',
  'tab.8',
  'tab.last',
] as const satisfies readonly CommandId[];

export type PanelKeyAction =
  | { do: 'location' | 'back' | 'forward' }
  | { do: 'cycle'; offset: 1 | -1 }
  | { do: 'tab'; place: number | 'last' };

/** What a press in the panel asks for. Null when the key is not the panel's. */
export function panelKeyAction(event: KeyPress, target: EventTarget | null): PanelKeyAction | null {
  if (isTabCycleEvent(event)) return { do: 'cycle', offset: tabCycleOffset(event) };
  // ⌘Left and ⌘Right, which also go back and forward on macOS, move the caret in a field.
  const line = event.key === 'ArrowLeft' || event.key === 'ArrowRight';
  if (!(line && target instanceof Element && takesText(target))) {
    if (matches(event, 'go.back')) return { do: 'back' };
    if (matches(event, 'go.forward')) return { do: 'forward' };
  }
  if (matches(event, 'composer.focus')) return { do: 'location' };
  const number = NUMBERED.find((id) => matches(event, id));
  const place = number && tabPlaceOf(number);
  return place ? { do: 'tab', place } : null;
}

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

export function usePanelShortcuts(keys: PanelKeys): void {
  const now = useRef(keys);
  now.current = keys;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const { panelKey, isOpen, editLocation, back, forward } = now.current;
      if (!isOpen || event.defaultPrevented) return;
      if (!isWithinArtifactPanel(event.target, panelKey)) return;
      const action = panelKeyAction(firstPress(event), event.target);
      if (!action) return;
      if (action.do === 'cycle' || action.do === 'tab') {
        const { tabs, activeTabId } = panelStore.get(panelKey);
        const index =
          action.do === 'tab'
            ? numberedTabIndex(tabs.length, action.place)
            : nextTabIndex(
                tabs.length,
                tabs.findIndex((tab) => tab.id === activeTabId),
                action.offset
              );
        if (index === null && action.do === 'cycle') return;
        if (index !== null) panelStore.activate(panelKey, tabs[index].id);
      } else if (action.do === 'location') {
        if (!editLocation()) return;
      } else if (!event.repeat) {
        // A held key goes one place, not through the whole history.
        if (action.do === 'back') back();
        else forward();
      }
      event.preventDefault();
      event.stopPropagation();
    };
    /** After everything nearer had its turn: the field, the find bar, a menu, an area. */
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      const { panelKey, isOpen, foldTree } = now.current;
      if (!isOpen || !isWithinArtifactPanel(event.target, panelKey)) return;
      if (foldTree()) event.preventDefault();
    };
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keydown', onEscape);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('keydown', onEscape);
    };
  }, []);
}
