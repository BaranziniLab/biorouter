import type { ContextMenuFacts } from './contextMenu';

/**
 * The door's entrance for a menu the renderer draws. A right click on selected text in a
 * conversation opens Biorouter's own menu (`TranscriptSelectionMenu`), which prevents the event,
 * so `main.ts` never builds the menu that offers **Add to Biorouter dictionary…** there.
 *
 * Asked while that click is handled, it answers with what the item does, or with `null` when the
 * item is not shown. `DictionaryTermDoor` sets it for as long as the window offers the item.
 */
export type TermDoor = (facts: ContextMenuFacts) => (() => void) | null;

let door: TermDoor | null = null;

export function setTermDoor(next: TermDoor | null): void {
  door = next;
}

export const offerTerm: TermDoor = (facts) => door?.(facts) ?? null;
