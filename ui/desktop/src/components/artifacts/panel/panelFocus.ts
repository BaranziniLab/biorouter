import { useLayoutEffect, useRef, type RefObject } from 'react';
import { panelStore } from './panelStore';
import type { PanelKey } from './panelTypes';

/**
 * Where the keyboard goes (panel.md 16). A person who opens the panel or a tab of their own is put
 * into the field of an empty tab, else onto the tab in front. Opening something from the chat says
 * nothing here, so the focus stays in the chat.
 *
 * Asked for beside the store change that shows the panel, and taken by the panel once it is drawn.
 */
let wanted: PanelKey | null = null;

export function focusPanelSoon(key: PanelKey): void {
  wanted = key;
}

/** True once for a panel that was asked to take the focus. */
function takePanelFocus(key: PanelKey): boolean {
  if (wanted !== key) return false;
  wanted = null;
  return true;
}

/**
 * Keeps the keyboard in a panel that takes away the control it was on (a tab that was closed, a
 * place that was opened), and gives it back to the header's button when the panel itself goes, by
 * whichever way it was closed.
 */
export function usePanelFocus({
  panelKey,
  panelId,
  isOpen,
  panelRef,
  tabListRef,
  activeTabRef,
  fieldRef,
  isEditing,
}: {
  panelKey: PanelKey;
  /** The panel's element id, which the header's button names. */
  panelId: string | undefined;
  isOpen: boolean;
  panelRef: RefObject<HTMLElement | null>;
  tabListRef: RefObject<HTMLElement | null>;
  activeTabRef: RefObject<HTMLElement | null>;
  /** The field of the location, drawn while `isEditing`. */
  fieldRef: RefObject<HTMLElement | null>;
  isEditing: boolean;
}): void {
  // Read in the render, before React takes anything away.
  const before = !holdsFocus(panelRef.current)
    ? null
    : holdsFocus(tabListRef.current)
      ? 'strip'
      : 'below';
  useLayoutEffect(() => {
    const asked = takePanelFocus(panelKey);
    const focused = document.activeElement;
    const lost = !focused || focused === document.body || focused.closest('[inert]') !== null;
    if (!asked && !(before && lost)) return;
    if (isEditing) {
      fieldRef.current?.focus({ preventScroll: true });
      return;
    }
    const location =
      asked || before === 'strip'
        ? null
        : panelRef.current?.querySelector<HTMLElement>('button[data-testid="panel-location"]');
    (location ?? activeTabRef.current)?.focus({ preventScroll: true });
  });

  // Only when it is hidden: a panel that has just been shown is drawn closed first, for its
  // entrance, with the focus already in it.
  const wasOpen = useRef(isOpen);
  useLayoutEffect(() => {
    const hidden = wasOpen.current && !isOpen;
    wasOpen.current = isOpen;
    if (hidden && holdsFocus(panelRef.current)) focusHeaderButton(panelId);
  }, [isOpen, panelId, panelRef]);

  // The last tab takes the panel with it. Here it is still on the page, and so is its focus.
  const idRef = useRef(panelId);
  idRef.current = panelId;
  useLayoutEffect(() => {
    const panel = panelRef.current;
    return () => {
      if (panelStore.get(panelKey).tabs.length === 0 && holdsFocus(panel)) {
        focusHeaderButton(idRef.current);
      }
    };
  }, [panelKey, panelRef]);
}

const holdsFocus = (element: HTMLElement | null) =>
  Boolean(element && element.contains(document.activeElement));

/** The header's side panel button of this panel's chat. */
function focusHeaderButton(panelId: string | undefined) {
  const buttons = [
    ...document.querySelectorAll<HTMLElement>('[data-testid="panel-header-button"]'),
  ];
  const own = buttons.find((button) => button.getAttribute('aria-controls') === panelId);
  (own ?? buttons[0])?.focus({ preventScroll: true });
}
