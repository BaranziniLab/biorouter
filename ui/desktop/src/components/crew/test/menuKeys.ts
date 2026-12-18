/**
 * Reading a menu in tests. Tests only: nothing in the app imports this file.
 *
 * An item draws its letter after its label (`ui/menu-key.tsx`), so its `textContent` is both.
 */
import { within } from '@testing-library/react';
import { expect } from 'vitest';

const HINT = '[data-slot="menu-key"]';

/** What an item says, without the letter at its end. */
export function itemLabel(item: Element): string {
  const copy = item.cloneNode(true) as Element;
  copy.querySelectorAll(HINT).forEach((hint) => hint.remove());
  return copy.textContent ?? '';
}

/**
 * Every item of a menu with the key that runs it, in order, or null for an item with none.
 *
 * It also holds the drawn letter to that key. A submenu's item has a chevron in the letter's place.
 */
export function menuKeys(menu: HTMLElement): [label: string, key: string | null][] {
  return within(menu)
    .getAllByRole('menuitem')
    .map((item) => {
      const key = item.getAttribute('aria-keyshortcuts');
      const hint = item.querySelector(HINT);
      const drawn = hint?.querySelector('svg') ? 'Backspace' : (hint?.textContent ?? null);
      const label = itemLabel(item);
      expect([label, drawn]).toEqual([
        label,
        item.getAttribute('aria-haspopup') === 'menu' ? null : key,
      ]);
      return [label, key];
    });
}
