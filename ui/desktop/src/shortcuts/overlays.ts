import type { CommandId } from './registry';

/**
 * What is open over the page, read from the page itself: every menu, popover, card and dialog of
 * the app says what it is in its `role`.
 */

const MENU = '[role="menu"]';
const MODAL = '[role="alertdialog"], [aria-modal="true"], dialog[open]';
const DIALOG = '[role="dialog"]';
/**
 * The conversations as a drawer, in a narrow browser window. It is a dialog, and the key that
 * opened it closes it.
 */
const CONVERSATIONS_DRAWER = '[data-sidebar="sidebar"][data-mobile="true"]';
/** The list of shortcuts (`components/shortcuts/ShortcutsDialog.tsx`), which its key closes too. */
const SHORTCUTS_DIALOG = '.br-shortcuts-dialog';

/** What a command would close: it is not in that command's way. */
const CLOSED_BY: Partial<Record<CommandId, string>> = {
  'conversations.toggle': CONVERSATIONS_DRAWER,
  'shortcuts.show': SHORTCUTS_DIALOG,
};

/** On screen, and not on its way out. */
function shown(element: Element): boolean {
  if (element.getAttribute('data-state') === 'closed') return false;
  if (element.closest('[inert], [hidden]')) return false;
  // jsdom has no `checkVisibility`.
  return typeof element.checkVisibility === 'function' ? element.checkVisibility() : true;
}

const anyShown = (selector: string, apart?: string) =>
  typeof document !== 'undefined' &&
  Array.from(document.querySelectorAll(selector)).some(
    (element) => !(apart && element.matches(apart)) && shown(element)
  );

/** A menu, a popover, a card or a dialog is open, whoever opened it. */
export function overlayOpen(): boolean {
  return anyShown(`${MENU}, ${MODAL}, ${DIALOG}`);
}

/**
 * What is open has the keyboard: a menu, a dialog, or a popover the person is in. A card that only
 * shows something, such as the one a pointer opens over the context ring, has not.
 *
 * @param command The command the person asks for. What it would close is not in its way.
 */
export function overlayHasTheKeyboard(command?: CommandId): boolean {
  const apart = command && CLOSED_BY[command];
  if (anyShown(`${MENU}, ${MODAL}`, apart)) return true;
  const focused = typeof document === 'undefined' ? null : document.activeElement;
  const dialog = focused?.closest(DIALOG);
  return Boolean(dialog && !(apart && dialog.matches(apart)) && shown(dialog));
}

/** Whether typing goes into this element. */
export function takesText(element: Element | null): boolean {
  if (element instanceof HTMLTextAreaElement) return !element.readOnly;
  if (element instanceof HTMLInputElement) {
    return (
      !element.readOnly &&
      !/^(button|checkbox|color|file|image|radio|range|reset|submit)$/.test(element.type)
    );
  }
  return (
    element instanceof HTMLElement &&
    (element.isContentEditable || element.contentEditable === 'true')
  );
}
