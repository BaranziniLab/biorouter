/**
 * The letters of every menu: while an action menu is open, one letter runs one item, and the same
 * action has the same letter in every menu.
 *
 * A menu item names its `action` and never spells a letter (`ui/menu-key.tsx` draws it and answers
 * it). `action={null}` means no key on purpose: an item that destroys something with no question
 * and no Undo, or a value among the actions. A list of values (a language, a model, a sheet) has no
 * letters at all, and typing finds an item there as before.
 *
 * - `FIXED_ACTIONS` mean one thing in the whole app, and no other action may take their letter.
 * - Every other letter may serve several actions that never meet in one menu. `menuCensus.ts`
 *   lists every menu, and `menuKeys.test.ts` fails when two items of one menu share a letter.
 * - A letter need not be the first of its label (Run is N, because R is Rename everywhere and a
 *   person who means Rename must never start a workflow). It is always drawn beside the item.
 * - Delete is Backspace, drawn as the delete glyph. The item still asks before it deletes.
 *
 * Nothing is imported here: the Electron main process, the renderer and
 * `scripts/generate-shortcuts.mjs`, which plain Node runs, all read this file as it is.
 */

export const MENU_KEYS = {
  // One meaning each, everywhere (FIXED_ACTIONS).
  rename: 'R',
  edit: 'E',
  copy: 'C',
  'copy-id': 'I',
  'copy-link': 'L',
  export: 'X',
  details: 'V',
  update: 'U',
  delete: 'Backspace',
  // A
  ask: 'A',
  archive: 'A',
  attach: 'A',
  'auto-updates': 'A',
  'add-account': 'A',
  'add-provider': 'A',
  'add-workspace': 'A',
  // B
  browse: 'B',
  bookmark: 'B',
  'add-to-dictionary': 'B',
  replace: 'B',
  // D
  diverge: 'D',
  'download-again': 'D',
  disconnect: 'D',
  monitors: 'D',
  downloads: 'D',
  dictate: 'D',
  // F
  find: 'F',
  files: 'F',
  configure: 'F',
  connection: 'F',
  'install-source': 'F',
  upload: 'F',
  'quote-file': 'F',
  reveal: 'F',
  // G
  'agent-access': 'G',
  'select-area': 'G',
  // H
  history: 'H',
  host: 'H',
  'show-in-place': 'H',
  'hide-from-agent': 'H',
  // J
  join: 'J',
  // K
  'check-updates': 'K',
  'mark-read': 'K',
  keys: 'K',
  bookmarks: 'K',
  // M
  members: 'M',
  import: 'M',
  mention: 'M',
  'change-model': 'M',
  'warm-up': 'M',
  'refresh-marketplace': 'M',
  'slash-command': 'M',
  // N
  new: 'N',
  run: 'N',
  // O
  open: 'O',
  'close-others': 'O',
  support: 'O',
  reconnect: 'O',
  // P
  publicity: 'P',
  'add-people': 'P',
  paste: 'P',
  'pause-resume': 'P',
  'share-path': 'P',
  'private-terms': 'P',
  'copy-path': 'P',
  provenance: 'P',
  // Q
  'close-tab': 'Q',
  // S
  schedule: 'S',
  'sign-in-out': 'S',
  refresh: 'S',
  save: 'S',
  use: 'S',
  restore: 'S',
  'delete-saved': 'S',
  'install-many': 'S',
  commands: 'S',
  // T
  'open-tab': 'T',
  toggle: 'T',
  transfer: 'T',
  'try-again': 'T',
  'ws-settings': 'T',
  // W
  'open-window': 'W',
  // Y
  privacy: 'Y',
} as const;

export type MenuAction = keyof typeof MENU_KEYS;

/** The actions whose letter means one thing in the whole app and is used for nothing else. */
export const FIXED_ACTIONS = [
  'rename',
  'edit',
  'copy',
  'copy-id',
  'copy-link',
  'export',
  'details',
  'update',
  'delete',
] as const satisfies readonly MenuAction[];

/** What each action does, in a few words, for the table of letters in the docs. */
export const MENU_ACTION_NAMES: Record<MenuAction, string> = {
  rename: 'Rename',
  edit: 'Edit',
  copy: 'Copy',
  'copy-id': 'Copy ID',
  'copy-link': 'Copy link or address',
  export: 'Export',
  details: 'Show details',
  update: 'Update',
  delete: 'Delete or remove',
  ask: 'Ask about it',
  archive: 'Archive',
  attach: 'Attach files',
  'auto-updates': 'Stop or resume automatic updates',
  'add-account': 'Add another account',
  'add-provider': 'Add custom provider',
  'add-workspace': 'Add a workspace',
  browse: 'Browse the marketplace or the channels',
  bookmark: 'Add or remove bookmark',
  'add-to-dictionary': 'Add to dictionary',
  replace: 'Replace with the BAAM version',
  diverge: 'Diverge',
  'download-again': 'Download again',
  disconnect: 'Disconnect',
  monitors: 'Decision models and monitors',
  downloads: 'Show downloads',
  dictate: 'Dictate into this application',
  find: 'Find in page',
  files: 'Files',
  configure: 'Configure',
  connection: 'Connection settings',
  'install-source': 'Install from a file or repository',
  upload: 'Upload a file',
  'quote-file': 'Quote from a file',
  reveal: 'Show in the file manager',
  'agent-access': 'Agent access',
  'select-area': 'Select an area',
  history: 'History or change log',
  host: 'Host a workspace',
  'show-in-place': 'Show in chat history',
  'hide-from-agent': 'Hide from or show to the agent',
  join: 'Join a workspace',
  'check-updates': 'Check for updates',
  'mark-read': 'Mark as read',
  keys: 'Keys and security',
  bookmarks: 'Bookmarks',
  members: 'Members',
  import: 'Import',
  mention: 'Mention',
  'change-model': 'Change model',
  'warm-up': 'Warm up',
  'refresh-marketplace': 'Refresh the marketplace',
  'slash-command': 'Slash command',
  new: 'New, write, add or create',
  run: 'Run',
  open: 'Open',
  'close-others': 'Close other tabs',
  support: 'Copy for support',
  reconnect: 'Reconnect',
  publicity: 'Make public or private',
  'add-people': 'Add people',
  paste: 'Paste a list',
  'pause-resume': 'Pause or resume',
  'share-path': 'Share a server path',
  'private-terms': 'Include private terms',
  'copy-path': 'Copy path',
  provenance: 'Show provenance',
  'close-tab': 'Close tab',
  schedule: 'Schedule',
  'sign-in-out': 'Sign in or out',
  refresh: 'Refresh',
  save: 'Save',
  use: 'Use this speech model',
  restore: 'Restore',
  'delete-saved': 'Delete saved copies',
  'install-many': 'Install multiple skills',
  commands: 'Commands',
  'open-tab': 'Open in new tab',
  toggle: 'Turn on or off',
  transfer: 'Transfer ownership',
  'try-again': 'Try again',
  'ws-settings': 'Workspace settings',
  'open-window': 'Open or run in new window',
  privacy: 'Privacy',
};

/** What `menuKeyOf` reads of a key event. */
export interface MenuKeyPress {
  /** What the key types (`KeyboardEvent.key`). */
  key: string;
  /** Which key it is (`KeyboardEvent.code`). */
  code: string;
}

/** Marks that another alphabet's keyboard types on the key of a letter: Q in Hebrew, Bulgarian and
 * Greek, and W in Hebrew. */
const MARKS_IN_A_LETTERS_PLACE: Readonly<Record<string, string>> = { KeyQ: '/,;', KeyW: "'\u05F3" };

/**
 * The menu key a press stands for: `'R'`, `'Backspace'`, or null when it is neither.
 *
 * - A typed A to Z wins, in either case, so the letter drawn beside an item is the key to press on
 *   AZERTY and Dvorak too. Shift and Caps Lock change nothing. Both of the Turkish i keys are I.
 * - A key that types a letter of another alphabet goes by its place (`KeyR` is R): Cyrillic, Greek,
 *   Arabic (one key types two characters there), Hebrew and Thai, whose vowels are marks, all work.
 * - A key that types a mark or a digit is no menu key, wherever it is: on Dvorak the period is in
 *   E's place, and on AZERTY the comma is in M's. The few marks above are the exception.
 * - Delete (forward delete) is the same as Backspace.
 * - A dead key, an arrow, Enter, or a key an input method is holding (`Process`) is no menu key.
 */
export function menuKeyOf({ key, code }: MenuKeyPress): string | null {
  // The dotless i has I as its capital. The dotted capital is a letter of its own.
  const typed = key === '\u0130' ? 'I' : key.toUpperCase();
  if (/^[A-Z]$/.test(typed)) return typed;
  if (key === 'Backspace' || key === 'Delete') return 'Backspace';
  // `Dead`, `Enter`, `ArrowDown`, `F2`, `Process`, `Unidentified`: a named key types nothing.
  if (key === '' || /^[A-Z][A-Za-z0-9]+$/.test(key)) return null;
  const isLetter = /^[\p{L}\p{M}]+$/u.test(key) || MARKS_IN_A_LETTERS_PLACE[code]?.includes(key);
  return isLetter ? (/^Key([A-Z])$/.exec(code)?.[1] ?? null) : null;
}
