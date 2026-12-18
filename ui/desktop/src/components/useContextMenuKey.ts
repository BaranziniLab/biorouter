import { useCallback, useEffect, useRef, type RefObject } from 'react';
import { EDITABLE_FIELD } from '../utils/conversationSelection';
import { isContextMenuKey } from './ui/keyboardContextMenu';

/** A box that scrolls a whole conversation or document has the focus for no one part of it. */
const SCROLLER =
  '[data-radix-scroll-area-viewport],[data-preview-scroller],.artifact-document-scroll,.br-preview-zoom';

/**
 * Shift+F10 and the Menu key in a box of text, for its right-click menu: on what is selected
 * in it, and otherwise on the part that has the focus (a tool's row, a link, a block of code
 * that scrolls), which is selected first. The menu opens at those words.
 *
 * The page has to do this itself, because a Mac sends no `contextmenu` for the keys
 * (`ui/keyboardContextMenu.ts`). It listens on the document: after a drag over text the focus
 * is on no element of the box.
 *
 * @param reads Whether the selection of the moment is one the box's menu can open on.
 * @returns Gives the focus back when that menu closes, unless something took it.
 */
export function useContextMenuKey(
  box: RefObject<HTMLElement | null>,
  reads: (root: HTMLElement) => boolean
): () => void {
  const read = useRef(reads);
  read.current = reads;
  const from = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const page = box.current?.ownerDocument ?? document;
    const open = (event: KeyboardEvent) => {
      const root = box.current;
      const focused = page.activeElement;
      const selection = page.getSelection();
      if (!root || !focused || !selection || event.defaultPrevented || !isContextMenuKey(event))
        return;
      // The key is for the control that has the focus, and typing keeps the system's menu.
      if (!root.contains(focused) && !focused.contains(root)) return;
      if (focused.closest(EDITABLE_FIELD) || root.closest('[inert],[hidden]')) return;

      let selected = read.current(root);
      if (!selected) {
        if (!root.contains(focused) || focused === root || focused.matches(SCROLLER)) return;
        // A figure's own menu knows what its part stands for. A picture has no text.
        if (!focused.closest('.br-a2ui-inspect')) {
          selection.selectAllChildren(focused);
          selected = read.current(root);
        }
        if (!selected) selection.removeAllRanges();
      }
      event.preventDefault();

      const range = selected ? selection.getRangeAt(0) : null;
      const start = range?.startContainer;
      const words = start instanceof Element ? start : start?.parentElement;
      const target = !range ? focused : words && root.contains(words) ? words : root;
      const { left, bottom } = (range ?? focused).getBoundingClientRect();
      // The words can run past the box, or be scrolled out of it.
      const shown = root.getBoundingClientRect();
      const within = (value: number, low: number, high: number) =>
        Math.max(low, Math.min(value, high));
      from.current = focused instanceof HTMLElement ? focused : null;
      target.dispatchEvent(
        new MouseEvent('contextmenu', {
          bubbles: true,
          cancelable: true,
          composed: true,
          clientX: within(left, shown.left + 1, shown.right - 1),
          clientY: within(bottom - 1, shown.top + 1, shown.bottom - 1),
        })
      );
    };
    const forget = () => void (from.current = null);
    page.addEventListener('keydown', open);
    page.addEventListener('pointerdown', forget, true);
    return () => {
      page.removeEventListener('keydown', open);
      page.removeEventListener('pointerdown', forget, true);
    };
  }, [box]);

  return useCallback(() => {
    const element = from.current;
    from.current = null;
    const { activeElement, body } = element?.ownerDocument ?? document;
    if (activeElement === body && element !== body) element?.focus({ preventScroll: true });
  }, []);
}
