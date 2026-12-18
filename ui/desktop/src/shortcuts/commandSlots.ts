import { useEffect, useRef } from 'react';

/**
 * What only a part of the page can do, because what it changes lives there: the conversations
 * column, the terminal of the chat in use, the menu of its model, the files for its message, a name
 * to edit, the search field of History, the list of shortcuts. The key or the menu item is answered
 * once, at the app's root (`useAppCommands.ts`), which asks the part here.
 *
 * A part registers while it is mounted. The latest one is asked first, and one that answers false
 * passes the question on: in a split every pane's model menu is here, and the pane in use says yes.
 */
export type CommandSlot =
  | 'conversations'
  | 'terminal'
  | 'model'
  /** The file chooser of the message box. */
  | 'attach-files'
  /** The list of every shortcut. */
  | 'shortcuts'
  /** The name of the chat in use, edited in its row of the conversations. */
  | 'rename-row'
  /** The same name in the chat's own header, for a chat whose row is not loaded. */
  | 'rename-header'
  | 'search-history';

/** Does it. False when this part is not the one that is meant. */
export type SlotHandler = () => boolean | void;

const slots = new Map<CommandSlot, SlotHandler[]>();

/** Asked for on a page that has not opened yet. The last one wins, and it does not wait for long. */
let waiting: { slot: CommandSlot; until: number } | null = null;
const WAIT_MS = 5000;

export function registerCommandSlot(slot: CommandSlot, handler: SlotHandler): () => void {
  const handlers = slots.get(slot) ?? [];
  slots.set(slot, handlers);
  handlers.push(handler);
  if (waiting?.slot === slot) {
    const inTime = Date.now() <= waiting.until;
    waiting = null;
    if (inTime) handler();
  }
  return () => {
    const at = handlers.indexOf(handler);
    if (at !== -1) handlers.splice(at, 1);
  };
}

/** True when a part of the page did it. */
export function askCommandSlot(slot: CommandSlot): boolean {
  waiting = null;
  return [...(slots.get(slot) ?? [])].reverse().some((handler) => handler() !== false);
}

/** Has the part do it as soon as its page is there. The caller opens the page. */
export function askCommandSlotOnceThere(slot: CommandSlot): void {
  waiting = { slot, until: Date.now() + WAIT_MS };
}

/** Registers a part for as long as it is mounted and `enabled`. */
export function useCommandSlot(slot: CommandSlot, handler: SlotHandler, enabled = true): void {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    if (!enabled) return;
    return registerCommandSlot(slot, () => latest.current());
  }, [slot, enabled]);
}

/** Tests only: the list is the window's. */
export function resetCommandSlots(): void {
  slots.clear();
  waiting = null;
}
