import { chordFor } from './format';
import { matchesChord, type KeyPress } from './match';
import {
  COMMANDS,
  type CommandId,
  type ShortcutCommand,
  type ShortcutSurface,
  type ShortcutSystem,
} from './registry';

/**
 * Which command a key press runs in the page. Read by the page's listener (`usePageShortcuts.ts`)
 * and, for a press made in a web page the side panel shows, by the main process
 * (`utils/embeddedBrowser.ts`). So nothing of the page's is imported here.
 *
 * Each key has one owner:
 * - On the desktop, a command with an item in the application menu is the menu's. The page answers
 *   the rest.
 * - In a page `biorouter serve` gives a browser there is no menu, so the page answers every
 *   command that has a key there.
 * - While the terminal has focus on Windows and Linux, main turns the menu's keys off, and
 *   `inTerminal` in the registry says which ones the app still takes.
 *
 * A key that means something only in one place stays with that place, which asks
 * `matches(event, id)`: the ones with a `when` in the registry (Send, Rename a row), and
 * `ANSWERED_THERE`. Escape to stop an answer has its own listener (`useStopKey.ts`).
 */

/** Where a press is made. */
export interface PressPlace {
  system: ShortcutSystem;
  surface: ShortcutSurface;
  /** The terminal has focus. */
  inTerminal: boolean;
  /** A text field has focus. */
  inText: boolean;
}

/**
 * Keys the page leaves to the part of it they act on, which listens with `matches(event, id)`:
 * the terminal, where the selection is; the message box, which also hears the key come up; and, in
 * a served page, the chat or the filter that is searched.
 */
export const ANSWERED_THERE: ReadonlySet<CommandId> = new Set([
  'terminal.copy',
  'terminal.paste',
  'dictate.toggle',
  'find.open',
  'find.next',
  'find.previous',
  'find.selection',
]);

/**
 * The pages with a number. A French keyboard's number row types letters, and the menu may miss it
 * there, so the page listens for the same keys by their place. Opening a page twice is harmless.
 */
const NUMBERED_PAGE = /^page\./;

/** ⌘Left and ⌘Right move the caret in a text field, so the menu cannot have them. */
const UNLESS_TYPING: ReadonlySet<CommandId> = new Set(['go.back', 'go.forward']);

/** The keys of a command that are the page's to answer in this place. */
function pageChords(command: ShortcutCommand, place: PressPlace): readonly string[] {
  const { system, surface } = place;
  if (command.when || command.owner === 'global') return [];
  const shown = chordFor(command, system, surface);
  const keys = shown ? [shown] : [];
  if (surface === 'served') return keys;
  const also = command.also?.[system] ?? [];
  if (place.inTerminal && system !== 'mac') {
    return command.inTerminal === 'shell' ? [] : [...keys, ...also];
  }
  if (command.owner === 'page') return [...keys, ...also];
  if (NUMBERED_PAGE.test(command.id)) return keys;
  return UNLESS_TYPING.has(command.id) && !place.inText ? also : [];
}

/** The command this press runs in the page, or null when the key is someone else's. */
export function pageCommand(event: KeyPress, place: PressPlace): CommandId | null {
  const command = COMMANDS.find((one) =>
    pageChords(one, place).some((chord) => matchesChord(event, chord))
  );
  if (!command) return null;
  const { inTerminal } = command;
  if (!place.inTerminal || place.system === 'mac' || place.surface === 'served') return command.id;
  // Ctrl+Shift+T is Reopen closed tab, and a new terminal while you are in one.
  return inTerminal === 'shell' || inTerminal === 'app' ? command.id : inTerminal;
}
