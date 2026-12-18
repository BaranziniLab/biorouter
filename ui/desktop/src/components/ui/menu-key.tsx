import * as React from 'react';

import { MENU_KEYS, menuKeyOf, type MenuAction } from '../../shortcuts/menuKeys';
import { Backspace } from '../icons/app-icons';

/**
 * One letter runs one item while a menu is open, and the letter is drawn at the item's end.
 *
 * `dropdown-menu.tsx` and `context-menu.tsx` use all of this, so a menu built from them only
 * names each item's `action`. A menu built by hand puts `data-menu-keys` on its list, hands its
 * key presses to `handleMenuKey`, and gives each item `menuKeyProps` and a `MenuKeyHint`.
 *
 * The letters are in `shortcuts/menuKeys.ts`. No call site spells one.
 */

/** A menu's own box. A submenu is one too, inside its parent's. */
const MENU_ROOT = '[data-radix-menu-content], [data-menu-keys]';

/** An item's action. `null` is no key on purpose; leaving it out says nothing about a key. */
export type MenuKeyAction = MenuAction | null;

/** What an item carries so `handleMenuKey` finds it and a screen reader says its key. */
export function menuKeyProps(action: MenuKeyAction | undefined): {
  'data-menu-key'?: string;
  'aria-keyshortcuts'?: string;
} {
  if (action === undefined) return {};
  if (action === null) return { 'data-menu-key': '' };
  const key = MENU_KEYS[action];
  return { 'data-menu-key': key, 'aria-keyshortcuts': key };
}

/**
 * The letter beside an item, or the delete glyph. Hidden from a screen reader, which reads it from
 * `aria-keyshortcuts`, so the item's name stays its label.
 */
export function MenuKeyHint({ action }: { action?: MenuKeyAction }) {
  if (!action) return null;
  const key = MENU_KEYS[action];
  return (
    <span
      aria-hidden="true"
      data-slot="menu-key"
      className="br-menu-key ms-auto text-supporting text-text-muted"
    >
      {key === 'Backspace' ? <Backspace size={14} className="size-3.5" /> : key}
    </span>
  );
}

/** The items of this menu, and not those of a submenu inside it. */
function ownItems(menu: Element): HTMLElement[] {
  return Array.from(menu.querySelectorAll<HTMLElement>('[data-menu-key]')).filter(
    (item) => item.closest(MENU_ROOT) === menu
  );
}

const NOT_TEXT_INPUTS = /^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/;

function isTextField(element: Element): boolean {
  if (element instanceof HTMLInputElement) return !NOT_TEXT_INPUTS.test(element.type);
  return (
    element instanceof HTMLTextAreaElement ||
    element.closest('[contenteditable]:not([contenteditable="false"])') !== null
  );
}

/**
 * Runs the item whose letter was pressed, the way Enter on it would. Goes on the menu's own
 * `onKeyDown`, before the menu's other handling.
 *
 * - The press is always prevented when an item has the letter. Without that, a name field the
 *   action opens would receive the letter, and typing to find would move the highlight.
 * - A letter no item has is left alone, so typing to find still works.
 * - React passes a submenu's keys up to its parent. A key belongs to the menu it was pressed in.
 * - A held key runs its item once.
 */
export function handleMenuKey(event: React.KeyboardEvent<HTMLElement>): void {
  if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
  // 229 is the press an input method is holding.
  if (event.nativeEvent.isComposing || event.keyCode === 229) return;
  const menu = event.currentTarget;
  const target = event.target;
  if (!(target instanceof Element) || target.closest(MENU_ROOT) !== menu) return;
  if (isTextField(target)) return;
  const key = menuKeyOf(event.nativeEvent);
  const item = key ? ownItems(menu).find((own) => own.dataset.menuKey === key) : undefined;
  if (!item) return;
  event.preventDefault();
  if (event.repeat) return;
  if (item.hasAttribute('data-disabled') || item.getAttribute('aria-disabled') === 'true') return;
  // A submenu the pointer already opened: a click would leave the focus where it is.
  const open =
    item.getAttribute('aria-expanded') === 'true' ? item.getAttribute('aria-controls') : null;
  const submenu = open ? item.ownerDocument.getElementById(open) : null;
  if (submenu) submenu.focus();
  else item.click();
}

/** An item's own words, without the letter after them. */
function labelOf(item: Element): string {
  const hint = item.querySelector('[data-slot="menu-key"]')?.textContent ?? '';
  return (item.textContent ?? '').slice(0, -hint.length || undefined).trim();
}

/**
 * Throws when two items of one menu have the same key, and when a menu with letters has an item
 * that says nothing about one. A menu with no letters at all is a list of values, and so is a
 * radio item wherever it stands.
 */
export function checkMenuKeys(menu: Element): void {
  const seen = new Map<string, string>();
  for (const item of ownItems(menu)) {
    const key = item.dataset.menuKey;
    if (!key) continue;
    const label = labelOf(item);
    const other = seen.get(key);
    if (other !== undefined) {
      throw new Error(
        `Two items of one menu have the key ${key}: "${other}" and "${label}". ` +
          'Give one another action (shortcuts/menuKeys.ts), and list the menu in shortcuts/menuCensus.ts.'
      );
    }
    seen.set(key, label);
  }
  if (seen.size === 0) return;
  const silent = Array.from(
    menu.querySelectorAll(':is([role="menuitem"], [role="menuitemcheckbox"]):not([data-menu-key])')
  ).find((item) => item.closest(MENU_ROOT) === menu);
  if (silent) {
    throw new Error(
      `"${labelOf(silent)}" is in a menu with letters and has no \`action\`. ` +
        'Name one (shortcuts/menuKeys.ts), or say `action={null}` for no key on purpose.'
    );
  }
}

/**
 * In development and in tests, checks a menu's keys as it opens, so every test that opens a menu
 * guards it. Returns the ref to put on the menu, with the caller's own inside it.
 */
export function useCheckedMenu<T extends HTMLElement>(
  ref: React.Ref<T> | undefined
): React.RefCallback<T> {
  return React.useCallback(
    (node: T | null) => {
      const release = setRef(ref, node);
      // Its items are in it already: React builds the children before it hands out the ref.
      if (node && process.env.NODE_ENV !== 'production') checkMenuKeys(node);
      return release;
    },
    [ref]
  );
}

/** Hands the node to the caller's ref. Returns what to run when the node goes. */
function setRef<T>(ref: React.Ref<T> | undefined, node: T | null): () => void {
  if (typeof ref === 'function') {
    const release = ref(node);
    return typeof release === 'function' ? release : () => void ref(null);
  }
  if (!ref) return () => {};
  const object = ref as React.RefObject<T | null>;
  object.current = node;
  return () => {
    object.current = null;
  };
}
