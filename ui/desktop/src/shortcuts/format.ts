import type { ShortcutCommand, ShortcutSurface, ShortcutSystem } from './registry';

/**
 * A chord from `registry.ts`, spelled for whoever reads it: a person, a screen reader or
 * Electron's menu. Every function takes the command or the chord, so this file imports nothing at
 * run time and plain Node can load it (`scripts/generate-shortcuts.mjs` does).
 */

const MODIFIERS = ['Cmd', 'Ctrl', 'Alt', 'Shift'] as const;
export type ChordModifier = (typeof MODIFIERS)[number];

export interface ParsedChord {
  modifiers: readonly ChordModifier[];
  /** `T`, `1`, `[`, `Plus`, `Up`, `F2`, `Enter`. */
  key: string;
}

/** `'Cmd+Shift+T'` in parts. */
export function parseChord(chord: string): ParsedChord {
  const parts = chord.split('+');
  const key = parts.pop() ?? '';
  const modifiers = MODIFIERS.filter((modifier) => parts.includes(modifier));
  if (!key || modifiers.length !== parts.length) {
    throw new Error(`"${chord}" is not a chord. Write modifiers as ${MODIFIERS.join(', ')}.`);
  }
  return { modifiers, key };
}

/** The chord in the one order the registry writes it. */
export function canonicalChord(chord: string): string {
  const { modifiers, key } = parseChord(chord);
  return [...modifiers, key].join('+');
}

/** The key that runs a command where the person is, or null when it has none there. */
export function chordFor(
  command: ShortcutCommand,
  system: ShortcutSystem,
  surface: ShortcutSurface
): string | null {
  if (surface === 'desktop') return command.keys[system];
  return command.served ? command.served[system === 'mac' ? 'mac' : 'other'] : null;
}

/** Every key that runs a command where the person is: the one shown first, then the others. */
export function allChordsFor(
  command: ShortcutCommand,
  system: ShortcutSystem,
  surface: ShortcutSurface
): readonly string[] {
  const shown = chordFor(command, system, surface);
  const also = surface === 'desktop' ? (command.also?.[system] ?? []) : [];
  return shown ? [shown, ...also] : also;
}

// ---------------------------------------------------------------------------
// For a person
// ---------------------------------------------------------------------------

/** Apple's order for modifiers, and each one's sign and name. */
const MAC_MODIFIERS: readonly (readonly [ChordModifier, sign: string, name: string])[] = [
  ['Ctrl', '⌃', 'Ctrl'],
  ['Alt', '⌥', 'Option'],
  ['Shift', '⇧', 'Shift'],
  ['Cmd', '⌘', 'Cmd'],
];
const OTHER_MODIFIERS: readonly ChordModifier[] = ['Ctrl', 'Alt', 'Shift'];

const KEY_NAMES: Readonly<Record<string, string>> = {
  Plus: '+',
  Escape: 'Esc',
  PageUp: 'Page Up',
  PageDown: 'Page Down',
};

const keyName = (key: string) => KEY_NAMES[key] ?? key;

/** The chord as a hint shows it: `⇧⌘T` on macOS, `Ctrl+Shift+T` elsewhere. */
export function chordText(chord: string, system: ShortcutSystem): string {
  if (system !== 'mac') return chordWords(chord, system);
  const { modifiers, key } = parseChord(chord);
  const signs = MAC_MODIFIERS.filter(([modifier]) => modifiers.includes(modifier));
  return signs.map(([, sign]) => sign).join('') + keyName(key);
}

/** The chord in words, as the website writes it: `Shift+Cmd+T`, `Ctrl+Shift+T`. */
export function chordWords(chord: string, system: ShortcutSystem): string {
  const { modifiers, key } = parseChord(chord);
  const names =
    system === 'mac'
      ? MAC_MODIFIERS.filter(([modifier]) => modifiers.includes(modifier)).map(([, , name]) => name)
      : OTHER_MODIFIERS.filter((modifier) => modifiers.includes(modifier));
  return [...names, keyName(key)].join('+');
}

/** What a hint says for a command where the person is, or null when it has no key there. */
export function shortcutText(
  command: ShortcutCommand,
  system: ShortcutSystem,
  surface: ShortcutSurface
): string | null {
  const chord = chordFor(command, system, surface);
  return chord ? chordText(chord, system) : null;
}

// ---------------------------------------------------------------------------
// For a screen reader (`aria-keyshortcuts`)
// ---------------------------------------------------------------------------

const ARIA_MODIFIERS: Readonly<Record<ChordModifier, string>> = {
  Cmd: 'Meta',
  Ctrl: 'Control',
  Alt: 'Alt',
  Shift: 'Shift',
};

const ARIA_KEYS: Readonly<Record<string, string>> = {
  Up: 'ArrowUp',
  Down: 'ArrowDown',
  Left: 'ArrowLeft',
  Right: 'ArrowRight',
};

/** The chord as `aria-keyshortcuts` wants it: `Meta+Shift+T`. */
export function chordAria(chord: string): string {
  const { modifiers, key } = parseChord(chord);
  return [...modifiers.map((modifier) => ARIA_MODIFIERS[modifier]), ARIA_KEYS[key] ?? key].join(
    '+'
  );
}

/** `aria-keyshortcuts` for a command where the person is. Undefined leaves the attribute out. */
export function shortcutAria(
  command: ShortcutCommand,
  system: ShortcutSystem,
  surface: ShortcutSurface
): string | undefined {
  const chord = chordFor(command, system, surface);
  return chord ? chordAria(chord) : undefined;
}

// ---------------------------------------------------------------------------
// For the system's menus
// ---------------------------------------------------------------------------

/** A command's `accelerator` in the application menu, or for `globalShortcut.register`. The
 * registry spells a key the way Electron does, so this only leaves out a missing one. */
export function shortcutAccelerator(
  command: ShortcutCommand,
  system: ShortcutSystem
): string | undefined {
  return command.keys[system] ?? undefined;
}

/**
 * A label for a menu the system draws. On Windows and Linux an `&` underlines the letter after it,
 * and that letter runs the item. macOS has no such letters, so the label is left alone.
 *
 * @param key The item's letter: `MENU_KEYS.copy`, or the system's own (T for Cut, P for Paste).
 *   A label without the letter gets none, and so does a label passed with null, such as a
 *   spelling suggestion. An `&` that is part of the label is doubled, which draws one.
 */
export function nativeLabel(label: string, key: string | null, system: ShortcutSystem): string {
  if (system === 'mac') return label;
  const at = key && /^[A-Z]$/.test(key) ? letterPosition(label, key) : -1;
  const escape = (text: string) => text.replace(/&/g, '&&');
  return at < 0 ? escape(label) : `${escape(label.slice(0, at))}&${escape(label.slice(at))}`;
}

/** Where the letter starts a word, or else where it first appears. */
function letterPosition(label: string, letter: string): number {
  const atWordStart = label.search(new RegExp(`\\b${letter}`, 'i'));
  return atWordStart >= 0 ? atWordStart : label.toUpperCase().indexOf(letter);
}
