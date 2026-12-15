/**
 * The keys Biorouter leaves alone, and why. `registry.test.ts` refuses a command that takes one.
 *
 * Chords are written as in `registry.ts`. Nothing is imported at run time: the main process, the
 * renderer and plain Node read this file as it is.
 */

/** Where a chord would be taken: a system's desktop app, a browser tab, or the terminal. */
export type ReservedPlace = 'mac' | 'windows' | 'linux' | 'servedMac' | 'servedOther' | 'terminal';

interface ReservedRule {
  readonly places: readonly ReservedPlace[];
  readonly chords: readonly string[];
  readonly why: string;
}

const LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split('');
const DIGITS = '0123456789'.split('');
const ARROWS = ['Up', 'Down', 'Left', 'Right'];

const prefixed = (prefix: string, keys: readonly string[]) => keys.map((key) => `${prefix}${key}`);

/** A, C, V, X, Z, Y, redo, and a selection made with the arrows. */
const textEditing = (modifier: 'Cmd' | 'Ctrl') => [
  ...prefixed(`${modifier}+`, ['A', 'C', 'V', 'X', 'Z', 'Y', 'Shift+Z']),
  ...prefixed(`${modifier}+Shift+`, ARROWS),
  ...prefixed('Shift+', ARROWS),
];

const browserOwned = (modifier: 'Cmd' | 'Ctrl') => [
  ...prefixed(`${modifier}+`, ['N', 'T', 'W', 'L', 'R', 'Shift+T', 'Shift+N', ...DIGITS]),
  'Ctrl+Tab',
  'Ctrl+Shift+Tab',
  'F5',
  'F6',
  'F11',
  'F12',
];

const EVERYWHERE_ELSE = ['windows', 'linux', 'servedOther'] as const;
const EVERY_MAC = ['mac', 'servedMac'] as const;

const RULES: readonly ReservedRule[] = [
  {
    places: EVERYWHERE_ELSE,
    chords: [
      ...prefixed('Ctrl+Alt+', [...LETTERS, ...DIGITS]),
      ...prefixed('Ctrl+Alt+Shift+', [...LETTERS, ...DIGITS]),
    ],
    why: 'AltGr is Ctrl+Alt, so the key types a character on some keyboards',
  },
  {
    places: EVERYWHERE_ELSE,
    chords: ['Ctrl+Shift+U', 'Ctrl+.', 'Ctrl+;'],
    why: 'Linux input methods use it',
  },
  {
    places: EVERYWHERE_ELSE,
    chords: prefixed('Alt+', LETTERS),
    why: 'Alt with a letter opens a menu',
  },
  {
    places: EVERYWHERE_ELSE,
    chords: ['Alt+F4', 'Alt+Tab', 'Alt+Space'],
    why: 'the system uses it for windows',
  },
  {
    places: EVERYWHERE_ELSE,
    chords: textEditing('Ctrl'),
    why: 'it edits text',
  },
  {
    places: ['terminal'],
    chords: ['Ctrl+Shift+C', 'Ctrl+Shift+V', 'Ctrl+Insert', 'Shift+Insert'],
    why: 'it copies and pastes in the terminal',
  },
  {
    places: EVERY_MAC,
    chords: [
      ...prefixed('Cmd+', ['Space', 'Tab', '`', 'H', 'M', 'Q']),
      ...prefixed('Cmd+Alt+', ['H', 'D', '8', 'Escape']),
      ...prefixed('Cmd+Shift+', ['3', '4', '5', '6', '/', 'M', 'A']),
      ...prefixed('Ctrl+', [...ARROWS, ...DIGITS]),
    ],
    why: 'macOS uses it',
  },
  {
    places: EVERY_MAC,
    chords: [...textEditing('Cmd'), ...prefixed('Alt+', ARROWS), ...prefixed('Alt+Shift+', ARROWS)],
    why: 'it edits text',
  },
  // Five keys are taken on purpose although a browser has a use for them, because web apps do:
  // Find, Search chats, Conversations, the side panel and New chat. The button is there if a
  // browser keeps the key. So they are not in this list.
  { places: ['servedMac'], chords: browserOwned('Cmd'), why: 'the browser uses it' },
  { places: ['servedOther'], chords: browserOwned('Ctrl'), why: 'the browser uses it' },
];

/** Why the chord may not be taken there, or null when it is free. */
export function reservedReason(chord: string, place: ReservedPlace): string | null {
  const rule = RULES.find(({ places, chords }) => places.includes(place) && chords.includes(chord));
  return rule ? rule.why : null;
}
