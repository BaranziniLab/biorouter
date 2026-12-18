import { allChordsFor, parseChord } from './format';
import { shortcutSurface, shortcutSystem } from './platform';
import { shortcut, type CommandId, type ShortcutSurface, type ShortcutSystem } from './registry';

/**
 * Does this press mean this key? One answer for the page, the terminal and every field.
 *
 * - Modifiers are exact: ⌘B is not ⇧⌘B, and not Ctrl+B on a Mac.
 * - A letter is the one the key types, in either case, so the key to press is the one with that
 *   letter on it (Dvorak, AZERTY). A key that types no Latin letter goes by its place: Cyrillic,
 *   Greek, and ⌥ on a Mac, where R types ®.
 * - A digit is the key in the number row, whatever it types, so a French keyboard needs no Shift.
 *   The number pad is left alone, because Alt with it types characters on Windows.
 * - `/` is what the key types, with or without Shift: a German keyboard has it on ⇧7.
 * - `` ` `` is what the key types, or the key above Tab, so a German keyboard has it too.
 * - A held key and a key an input method is holding are no press at all.
 */

/** What is read of a key event. A DOM event and React's both fit. */
export interface KeyPress {
  key: string;
  code: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  repeat?: boolean;
  keyCode?: number;
  isComposing?: boolean;
  /** React keeps `isComposing` on the event it wraps. */
  nativeEvent?: { isComposing?: boolean };
}

const NAMED_KEYS: Readonly<Record<string, string>> = {
  Up: 'ArrowUp',
  Down: 'ArrowDown',
  Left: 'ArrowLeft',
  Right: 'ArrowRight',
  Space: ' ',
};

/** What a US keyboard types for a key while Shift is held. */
const SHIFTED: Readonly<Record<string, string>> = { '[': '{', ']': '}', '=': '+', '-': '_' };

/**
 * The marks other chords use. On Dvorak the comma is on the key that is W elsewhere: ⌘, there is
 * Settings, and never Close tab.
 */
const MARKS = new Set([',', '.', '/', '[', ']', '`', '-', '=', '+', '?', '{', '}']);

export function isComposing(event: KeyPress): boolean {
  return Boolean(event.isComposing || event.nativeEvent?.isComposing || event.keyCode === 229);
}

function keyMatches(event: KeyPress, key: string, shift: boolean): boolean {
  if (/^[A-Z]$/.test(key)) {
    if (/^[A-Za-z]$/.test(event.key)) {
      return event.shiftKey === shift && event.key.toUpperCase() === key;
    }
    // With ⌥ a Mac types marks of its own on the letter keys, so there the place decides.
    if (MARKS.has(event.key) && !event.altKey) return false;
    return event.shiftKey === shift && event.code === `Key${key}`;
  }
  if (/^[0-9]$/.test(key)) return event.shiftKey === shift && event.code === `Digit${key}`;
  if (key === '/') return event.key === '/';
  if (key === 'Plus') return event.key === '+';
  if (key === '`') {
    return event.key === '`' || (event.code === 'Backquote' && event.shiftKey === shift);
  }
  if (event.shiftKey !== shift) return false;
  return event.key === (NAMED_KEYS[key] ?? key) || (shift && event.key === SHIFTED[key]);
}

/** Whether the press is this chord, as `registry.ts` writes it. */
export function matchesChord(event: KeyPress, chord: string): boolean {
  if (event.repeat || isComposing(event)) return false;
  const { modifiers, key } = parseChord(chord);
  return (
    event.metaKey === modifiers.includes('Cmd') &&
    event.ctrlKey === modifiers.includes('Ctrl') &&
    event.altKey === modifiers.includes('Alt') &&
    keyMatches(event, key, modifiers.includes('Shift'))
  );
}

/**
 * Whether the press runs this command here: any of its keys on this system, in this surface.
 * Whether its `when` holds is for the caller, which is the field or the row the key belongs to.
 */
export function matches(
  event: KeyPress,
  id: CommandId,
  system: ShortcutSystem = shortcutSystem(),
  surface: ShortcutSurface = shortcutSurface()
): boolean {
  return allChordsFor(shortcut(id), system, surface).some((chord) => matchesChord(event, chord));
}
