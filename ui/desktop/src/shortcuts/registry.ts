/**
 * Every key the app answers, in one list.
 *
 * The application menu, the page's listener, the hints in tooltips, `aria-keyshortcuts`, the list
 * of shortcuts and the docs are made from these entries. Add or change a key here and nowhere
 * else, then run `npm run shortcuts`. The letters of a menu are in `menuKeys.ts`.
 *
 * How a chord is written: modifiers in the order `Cmd`, `Ctrl`, `Alt`, `Shift`, then the key, as
 * in `Cmd+Alt+Shift+G`. `Cmd` is for macOS only. `format.ts` draws it and `match.ts` answers it.
 *
 * ⚠ No Ctrl+Alt with a letter or a digit on Windows and Linux. AltGr is Ctrl+Alt there, and those
 * keys type characters. `reserved.ts` lists the keys that stay free, and a test refuses them.
 *
 * Nothing is imported here: the Electron main process, the renderer and
 * `scripts/generate-shortcuts.mjs`, which plain Node runs, all read this file as it is. So no
 * `enum`, no `namespace` and no import that runs.
 */

/** The systems that have keys of their own. */
export type ShortcutSystem = 'mac' | 'windows' | 'linux';

/** The desktop app, or the page `biorouter serve` gives a browser. */
export type ShortcutSurface = 'desktop' | 'served';

export type ShortcutGroup = 'chats' | 'around' | 'message' | 'view' | 'anywhere';

/** The terminal's own commands. While it has focus they answer before the app's. */
export type TerminalCommandId =
  | 'terminal.new'
  | 'terminal.close'
  | 'terminal.clear'
  | 'terminal.copy'
  | 'terminal.paste';

interface ShortcutEntry {
  id: string;
  /** The name in the list and in the docs, in sentence case. */
  label: string;
  /** The application menu's name for it, in title case, when the menu has an item. */
  menuLabel?: string;
  group: ShortcutGroup;
  /**
   * Who answers the key on the desktop. `menu`: the application menu, and no page listener.
   * `page`: the page. `global`: registered with the system, so it works from any app.
   */
  owner: 'menu' | 'page' | 'global';
  keys: Readonly<Record<ShortcutSystem, string | null>>;
  /** The key in a browser, where there is no application menu. Null when the browser owns it. */
  served: { readonly mac: string | null; readonly other: string | null } | null;
  /** Keys that also work on the desktop. Only the docs name them. */
  also?: Readonly<Partial<Record<ShortcutSystem, readonly string[]>>>;
  /** The key only means this while the context holds. Without it the key works everywhere. */
  when?: 'composer' | 'row' | 'panel' | 'editor' | 'terminal';
  /** Commands that share the key and give way to this one while its `when` holds. */
  insteadOf?: readonly string[];
  /**
   * Windows and Linux, while the terminal has focus: the shell gets the key, the app keeps it, or
   * it runs the terminal's own command. On macOS a shell never uses Command, so nothing is needed.
   */
  inTerminal: 'shell' | 'app' | TerminalCommandId;
  /** In the app's list of shortcuts, on a system where it has a key. */
  listed: boolean;
  /** False leaves it out of the docs as well: it has no key. */
  documented?: false;
  /** Commands with one `range` are one row: "Tab 1 to 8". */
  range?: string;
  /** The person picks the key in Settings. This is the one Biorouter suggests. */
  suggested?: Readonly<Record<ShortcutSystem, string>>;
}

/** The same key everywhere, with Ctrl in place of Command: `T` is ⌘T and Ctrl+T. */
const same = <const Key extends string>(key: Key) =>
  ({ mac: `Cmd+${key}`, windows: `Ctrl+${key}`, linux: `Ctrl+${key}` }) as const;

/** One key on macOS, another on Windows and Linux. */
const split = <const Mac extends string | null, const Other extends string | null>(
  mac: Mac,
  other: Other
) => ({ mac, windows: other, linux: other }) as const;

const servedSame = <const Key extends string>(key: Key) =>
  ({ mac: `Cmd+${key}`, other: `Ctrl+${key}` }) as const;

const NO_KEY = { mac: null, windows: null, linux: null } as const;

const tabNumber = <const N extends 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8>(n: N) =>
  ({
    id: `tab.${n}`,
    label: `Tab ${n}`,
    group: 'chats',
    owner: 'page',
    keys: same(`${n}`),
    served: null,
    inTerminal: 'app',
    listed: true,
    range: 'Tab 1 to 8',
  }) as const;

/** A page with a number: its place on the rail, counting pages and not the New chat button. */
const numberedPage = <const Id extends string>(
  id: Id,
  label: string,
  n: 1 | 2 | 3 | 4 | 5 | 6 | 7
) =>
  ({
    id: `page.${id}`,
    label,
    menuLabel: label,
    group: 'around',
    owner: 'menu',
    keys: split(`Cmd+Alt+${n}`, `Alt+${n}`),
    served: null,
    inTerminal: 'shell',
    listed: true,
  }) as const;

/** A page with no number. It is here for the Go menu. */
const plainPage = <const Id extends string>(id: Id, label: string) =>
  ({
    id: `page.${id}`,
    label,
    menuLabel: label,
    group: 'around',
    owner: 'menu',
    keys: NO_KEY,
    served: null,
    inTerminal: 'shell',
    listed: false,
    documented: false,
  }) as const;

const ENTRIES = [
  // Chats and tabs. Tab keys act on the strip in use: the terminal, the side panel or the chats.
  {
    id: 'chat.new',
    label: 'New chat',
    menuLabel: 'New Chat',
    group: 'chats',
    owner: 'menu',
    keys: same('T'),
    // The browser owns ⌘T.
    served: servedSame('Shift+O'),
    also: { mac: ['Cmd+Shift+O'], windows: ['Ctrl+Shift+O'], linux: ['Ctrl+Shift+O'] },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'window.new',
    label: 'New window',
    menuLabel: 'New Window',
    group: 'chats',
    owner: 'menu',
    keys: same('N'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'tab.close',
    label: 'Close tab',
    menuLabel: 'Close Tab',
    group: 'chats',
    owner: 'menu',
    keys: same('W'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'tab.reopen',
    label: 'Reopen closed tab',
    menuLabel: 'Reopen Closed Tab',
    group: 'chats',
    owner: 'menu',
    keys: same('Shift+T'),
    served: null,
    inTerminal: 'terminal.new',
    listed: true,
  },
  {
    id: 'tab.next',
    label: 'Next tab',
    group: 'chats',
    owner: 'page',
    keys: split('Ctrl+Tab', 'Ctrl+Tab'),
    served: null,
    also: { mac: ['Cmd+Shift+]'], windows: ['Ctrl+PageDown'], linux: ['Ctrl+PageDown'] },
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'tab.previous',
    label: 'Previous tab',
    group: 'chats',
    owner: 'page',
    keys: split('Ctrl+Shift+Tab', 'Ctrl+Shift+Tab'),
    served: null,
    also: { mac: ['Cmd+Shift+['], windows: ['Ctrl+PageUp'], linux: ['Ctrl+PageUp'] },
    inTerminal: 'app',
    listed: true,
  },
  tabNumber(1),
  tabNumber(2),
  tabNumber(3),
  tabNumber(4),
  tabNumber(5),
  tabNumber(6),
  tabNumber(7),
  tabNumber(8),
  {
    id: 'tab.last',
    label: 'Last tab',
    group: 'chats',
    owner: 'page',
    keys: same('9'),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'window.close',
    label: 'Close window',
    menuLabel: 'Close Window',
    group: 'chats',
    owner: 'menu',
    keys: same('Shift+W'),
    served: null,
    inTerminal: 'terminal.close',
    listed: true,
  },
  {
    id: 'folder.open',
    label: 'Open a folder in a new window',
    menuLabel: 'Open Directory…',
    group: 'chats',
    owner: 'menu',
    keys: same('O'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'chats.search',
    label: 'Search chats',
    menuLabel: 'Search Chats',
    group: 'chats',
    owner: 'menu',
    keys: same('K'),
    served: servedSame('K'),
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'chat.rename',
    label: 'Rename this chat',
    group: 'chats',
    owner: 'page',
    // Ctrl+Alt+R is an AltGr key, and F2 is the Windows key for it. ⌥⌘R in a page on a Mac is the
    // browser's: Safari reloads past its cache and Firefox opens its reader view.
    keys: split('Cmd+Alt+R', 'F2'),
    served: { mac: 'F2', other: 'F2' },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'row.rename',
    label: 'Rename a focused row or tab',
    group: 'chats',
    owner: 'page',
    keys: split('F2', 'F2'),
    served: { mac: 'F2', other: 'F2' },
    when: 'row',
    insteadOf: ['chat.rename'],
    inTerminal: 'shell',
    listed: false,
  },
  {
    id: 'row.menu',
    label: 'Open the right-click menu of a focused row or the selected text',
    group: 'chats',
    owner: 'page',
    // The Menu key does it too, on a keyboard that has one.
    keys: split('Shift+F10', 'Shift+F10'),
    served: { mac: 'Shift+F10', other: 'Shift+F10' },
    when: 'row',
    inTerminal: 'shell',
    listed: false,
  },

  // Getting around.
  numberedPage('home', 'Home', 1),
  numberedPage('crew', 'Crew', 2),
  numberedPage('history', 'History', 3),
  numberedPage('workflows', 'Workflows', 4),
  numberedPage('scheduler', 'Scheduler', 5),
  numberedPage('extensions', 'Extensions', 6),
  numberedPage('skills', 'Skills', 7),
  // The numbers stop here: a policy can hide Dictionary, so the later ones would move.
  plainPage('knowledge', 'Knowledge'),
  plainPage('dictionary', 'Dictionary'),
  plainPage('applications', 'Applications'),
  plainPage('models', 'Models'),
  {
    id: 'go.back',
    label: 'Back',
    menuLabel: 'Back',
    group: 'around',
    owner: 'menu',
    keys: split('Cmd+[', 'Alt+Left'),
    served: null,
    // A German or French keyboard has no plain [ key. Only while no text field has focus.
    also: { mac: ['Cmd+Left'] },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'go.forward',
    label: 'Forward',
    menuLabel: 'Forward',
    group: 'around',
    owner: 'menu',
    keys: split('Cmd+]', 'Alt+Right'),
    served: null,
    also: { mac: ['Cmd+Right'] },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'settings.open',
    label: 'Settings',
    menuLabel: 'Settings…',
    group: 'around',
    owner: 'menu',
    keys: same(','),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'conversations.toggle',
    label: 'Show or hide conversations',
    menuLabel: 'Show or Hide Conversations',
    group: 'around',
    owner: 'menu',
    keys: same('B'),
    served: servedSame('B'),
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'panel.toggle',
    label: 'Show or hide the side panel',
    menuLabel: 'Show or Hide Side Panel',
    group: 'around',
    owner: 'menu',
    keys: split('Cmd+Alt+B', 'Ctrl+Shift+B'),
    served: { mac: 'Cmd+Alt+B', other: 'Ctrl+Shift+B' },
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'terminal.toggle',
    label: 'Show or hide the terminal',
    menuLabel: 'Show or Hide Terminal',
    group: 'around',
    // The key above Tab moves between keyboards, so the page matches it (`match.ts`).
    owner: 'page',
    keys: split('Ctrl+`', 'Ctrl+`'),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'composer.focus',
    label: 'Go to the message box',
    menuLabel: 'Message Box',
    group: 'around',
    owner: 'menu',
    keys: same('L'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'area.next',
    label: 'Next area',
    group: 'around',
    owner: 'page',
    // F6 is a media key on a Mac laptop, so macOS shows the pane keys.
    keys: split('Cmd+Alt+Down', 'F6'),
    served: null,
    also: { mac: ['F6'] },
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'area.previous',
    label: 'Previous area',
    group: 'around',
    owner: 'page',
    keys: split('Cmd+Alt+Up', 'Shift+F6'),
    served: null,
    also: { mac: ['Shift+F6'] },
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'shortcuts.show',
    label: 'Keyboard shortcuts',
    menuLabel: 'Keyboard Shortcuts',
    group: 'around',
    // Many keyboards need Shift for /, which a menu key would miss.
    owner: 'page',
    keys: same('/'),
    served: servedSame('/'),
    inTerminal: 'shell',
    listed: true,
  },

  // Message box.
  {
    id: 'message.send',
    label: 'Send, or queue during an answer',
    group: 'message',
    owner: 'page',
    keys: split('Enter', 'Enter'),
    served: { mac: 'Enter', other: 'Enter' },
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'message.newline',
    label: 'New line',
    group: 'message',
    owner: 'page',
    keys: split('Shift+Enter', 'Shift+Enter'),
    served: { mac: 'Shift+Enter', other: 'Shift+Enter' },
    also: { mac: ['Alt+Enter'], windows: ['Alt+Enter'], linux: ['Alt+Enter'] },
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'turn.steer',
    label: 'Add to the running answer',
    group: 'message',
    owner: 'page',
    keys: same('Enter'),
    // A served page cannot add to a running answer at all.
    served: null,
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'turn.stop',
    label: 'Stop the answer',
    group: 'message',
    owner: 'page',
    keys: split('Escape', 'Escape'),
    served: { mac: 'Escape', other: 'Escape' },
    also: { mac: ['Cmd+.'] },
    // The transcript counts as the composer: both belong to the chat in use.
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'model.open',
    label: 'Model and effort',
    group: 'message',
    owner: 'page',
    // A known limit: Linux input methods older than IBus 1.5.25 use Ctrl+Shift+E for emoji, and
    // there the button opens the menu.
    keys: same('Shift+E'),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'files.attach',
    label: 'Attach files',
    group: 'message',
    owner: 'page',
    keys: same('U'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'composer.earlier',
    label: 'Earlier message',
    group: 'message',
    owner: 'page',
    keys: same('Up'),
    served: servedSame('Up'),
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'composer.later',
    label: 'Later message',
    group: 'message',
    owner: 'page',
    keys: same('Down'),
    served: servedSame('Down'),
    when: 'composer',
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'message.save',
    label: 'Save an edited message',
    group: 'message',
    owner: 'page',
    keys: same('Enter'),
    served: servedSame('Enter'),
    when: 'editor',
    inTerminal: 'shell',
    listed: false,
  },
  {
    id: 'message.cancel',
    label: 'Cancel the edit',
    group: 'message',
    owner: 'page',
    keys: split('Escape', 'Escape'),
    served: { mac: 'Escape', other: 'Escape' },
    when: 'editor',
    inTerminal: 'shell',
    listed: false,
  },
  {
    id: 'dictate.toggle',
    label: 'Dictate (tap, or hold to talk)',
    group: 'message',
    owner: 'page',
    keys: same('Shift+D'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },

  // Find and view.
  {
    id: 'find.open',
    label: 'Find',
    menuLabel: 'Find…',
    group: 'view',
    owner: 'menu',
    keys: same('F'),
    served: servedSame('F'),
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'find.next',
    label: 'Find next',
    menuLabel: 'Find Next',
    group: 'view',
    owner: 'menu',
    keys: same('G'),
    served: servedSame('G'),
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'find.previous',
    label: 'Find previous',
    menuLabel: 'Find Previous',
    group: 'view',
    owner: 'menu',
    keys: same('Shift+G'),
    served: servedSame('Shift+G'),
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'find.selection',
    label: 'Use the selection to find',
    menuLabel: 'Use Selection for Find',
    group: 'view',
    owner: 'menu',
    keys: split('Cmd+E', null),
    served: { mac: 'Cmd+E', other: null },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'view.zoomIn',
    label: 'Zoom in',
    menuLabel: 'Zoom In',
    group: 'view',
    owner: 'menu',
    keys: same('Plus'),
    served: null,
    also: { mac: ['Cmd+='], windows: ['Ctrl+='], linux: ['Ctrl+='] },
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'view.zoomOut',
    label: 'Zoom out',
    menuLabel: 'Zoom Out',
    group: 'view',
    owner: 'menu',
    keys: same('-'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'view.zoomReset',
    label: 'Actual size',
    menuLabel: 'Actual Size',
    group: 'view',
    owner: 'menu',
    keys: same('0'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'view.fullScreen',
    label: 'Full screen',
    menuLabel: 'Toggle Full Screen',
    group: 'view',
    owner: 'menu',
    keys: split('Cmd+Ctrl+F', 'F11'),
    served: null,
    inTerminal: 'shell',
    listed: true,
  },
  {
    id: 'view.reload',
    label: 'Reload',
    menuLabel: 'Reload',
    group: 'view',
    owner: 'menu',
    keys: same('R'),
    served: null,
    inTerminal: 'shell',
    listed: false,
  },
  {
    id: 'view.devTools',
    label: 'Developer tools',
    menuLabel: 'Toggle Developer Tools',
    group: 'view',
    owner: 'menu',
    keys: split('Cmd+Alt+I', 'Ctrl+Shift+I'),
    served: null,
    inTerminal: 'shell',
    listed: false,
  },

  // From any app. Windows and Linux have none of their own: see the note on Ctrl+Alt above.
  {
    id: 'window.front',
    label: 'Bring Biorouter forward',
    group: 'anywhere',
    owner: 'global',
    keys: split('Cmd+Alt+G', null),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'launcher.open',
    label: 'Quick launcher',
    menuLabel: 'Quick Launcher',
    group: 'anywhere',
    owner: 'global',
    keys: split('Cmd+Alt+Shift+G', null),
    served: null,
    inTerminal: 'app',
    listed: true,
  },
  {
    id: 'dictate.clipboard',
    label: 'Dictate to clipboard',
    group: 'anywhere',
    owner: 'global',
    // Off until it is turned on in Settings, where the person picks the key.
    keys: NO_KEY,
    suggested: { mac: 'Cmd+Alt+Shift+D', windows: 'Ctrl+Shift+F9', linux: 'Ctrl+Shift+F9' },
    served: null,
    inTerminal: 'app',
    listed: true,
  },

  // The terminal, while it has focus.
  {
    id: 'terminal.new',
    label: 'New terminal',
    group: 'around',
    owner: 'page',
    keys: split('Cmd+T', 'Ctrl+Shift+T'),
    served: null,
    when: 'terminal',
    insteadOf: ['chat.new', 'tab.reopen'],
    inTerminal: 'terminal.new',
    listed: false,
  },
  {
    id: 'terminal.close',
    label: 'Close the terminal',
    group: 'around',
    owner: 'page',
    keys: split('Cmd+W', 'Ctrl+Shift+W'),
    served: null,
    when: 'terminal',
    insteadOf: ['tab.close', 'window.close'],
    inTerminal: 'terminal.close',
    listed: false,
  },
  {
    id: 'terminal.clear',
    label: 'Clear the terminal',
    group: 'around',
    owner: 'page',
    keys: split('Cmd+K', null),
    served: null,
    when: 'terminal',
    insteadOf: ['chats.search'],
    inTerminal: 'terminal.clear',
    listed: false,
  },
  {
    id: 'terminal.copy',
    label: 'Copy',
    group: 'around',
    owner: 'page',
    // On macOS ⌘C is the Edit menu's, as everywhere.
    keys: split(null, 'Ctrl+Shift+C'),
    served: null,
    also: { windows: ['Ctrl+Insert'], linux: ['Ctrl+Insert'] },
    when: 'terminal',
    inTerminal: 'terminal.copy',
    listed: false,
  },
  {
    id: 'terminal.paste',
    label: 'Paste',
    group: 'around',
    owner: 'page',
    keys: split(null, 'Ctrl+Shift+V'),
    served: null,
    also: { windows: ['Shift+Insert'], linux: ['Shift+Insert'] },
    when: 'terminal',
    inTerminal: 'terminal.paste',
    listed: false,
  },
] as const satisfies readonly ShortcutEntry[];

export type CommandId = (typeof ENTRIES)[number]['id'];

/** One command and its keys. */
export interface ShortcutCommand extends ShortcutEntry {
  id: CommandId;
}

/** Every command, in the order the list and the docs show them. */
export const COMMANDS: readonly ShortcutCommand[] = ENTRIES;

/** The groups' headings, in the order the list and the docs show them. */
export const SHORTCUT_GROUPS: readonly { id: ShortcutGroup; label: string }[] = [
  { id: 'chats', label: 'Chats and tabs' },
  { id: 'around', label: 'Getting around' },
  { id: 'message', label: 'Message box' },
  { id: 'view', label: 'Find and view' },
  { id: 'anywhere', label: 'From any app' },
];

const BY_ID: ReadonlyMap<string, ShortcutCommand> = new Map(
  COMMANDS.map((command) => [command.id, command])
);

/** The command with this id. */
export function shortcut(id: CommandId): ShortcutCommand {
  const command = BY_ID.get(id);
  if (!command) throw new Error(`No shortcut is named ${id}.`);
  return command;
}
