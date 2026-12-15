import type { BaseWindow, MenuItem, MenuItemConstructorOptions } from 'electron';

import { nativeLabel, shortcutAccelerator } from './shortcuts/format';
import { systemFromPlatform } from './shortcuts/platform';
import { shortcut, type CommandId, type ShortcutSystem } from './shortcuts/registry';

/**
 * The application menu, as a template for `Menu.buildFromTemplate`. It only says what is in it:
 * `main.ts` does the work, through `actions`. Nothing of Electron's runs here, so its test needs
 * no Electron.
 *
 * - A key comes from `shortcuts/registry.ts` and is never written here. A command whose `owner` is
 *   `menu` answers its key here and nowhere else, whatever has focus in the window.
 * - A command the page answers shows its key on Windows and Linux and registers none
 *   (`registerAccelerator: false`). macOS has no such choice, so there it shows none.
 * - Cut, Copy, Minimize and the like are Electron's roles, with Electron's keys.
 */

type ItemWindow = BaseWindow | undefined;

/** What the items do, in `main.ts`. */
export interface ApplicationMenuActions {
  /**
   * Sends a message to the page of the window the item was chosen in. The window is the one
   * Electron hands the click; without one, the window with focus. Never ask for the window with
   * focus first: there is often none, and then the key does nothing.
   */
  send: (window: ItemWindow, channel: string, ...args: unknown[]) => void;
  newWindow: () => void;
  openFolder: () => void;
  openRecentFolder: (folder: string) => void;
  openQuickLauncher: () => void;
  /** Changes Light, Dark or System in every window. */
  setAppearance: (appearance: 'light' | 'dark' | 'system') => void;
  openWebsite: (url: string) => void;
  checkForUpdates: () => void;
  checkDependencies: (window: ItemWindow) => void;
  checkExtensionAndSkillUpdates: () => void;
  toggleAlwaysOnTop: (item: MenuItem) => void;
}

export interface ApplicationMenuState {
  /** Full paths, the latest first. */
  recentFolders: readonly string[];
  /** Whether the window with focus is on top of the others. */
  alwaysOnTop: boolean;
  /** Whether the Dictionary page is offered. A policy can hide it. */
  dictionary: boolean;
  version: string;
}

export interface ApplicationMenuInput {
  /** `process.platform`. */
  platform: string;
  actions: ApplicationMenuActions;
  state: ApplicationMenuState;
}

/** The item main keeps in step with the window in front: `menu.getMenuItemById(...)`. A command's
 * item has the command's id. */
export const ALWAYS_ON_TOP_ITEM = 'always-on-top';

const SEPARATOR: MenuItemConstructorOptions = { type: 'separator' };
const ISSUES = 'https://github.com/BaranziniLab/biorouter/issues/new?template=';

/** The pages of the Go menu in the rail's order, with the view `set-view` opens. */
const NUMBERED_PAGES = [
  ['page.home', ''],
  ['page.crew', 'crew'],
  ['page.history', 'sessions'],
  ['page.workflows', 'workflows'],
  ['page.scheduler', 'schedules'],
  ['page.extensions', 'extensions'],
  ['page.skills', 'skills'],
] as const satisfies readonly (readonly [CommandId, string])[];
const OTHER_PAGES = [
  ['page.knowledge', 'knowledge'],
  ['page.dictionary', 'dictionary'],
  ['page.applications', 'applications'],
  ['page.models', 'models'],
] as const satisfies readonly (readonly [CommandId, string])[];

/** A command's item, with its name and its key from the registry. */
function commandItem(
  id: CommandId,
  system: ShortcutSystem,
  does: MenuItemConstructorOptions
): MenuItemConstructorOptions {
  const command = shortcut(id);
  const accelerator = command.owner === 'global' ? undefined : shortcutAccelerator(command, system);
  const pagesKey = command.owner === 'page';
  return {
    id,
    label: command.menuLabel ?? command.label,
    ...(accelerator && !(pagesKey && system === 'mac')
      ? { accelerator, ...(pagesKey ? { registerAccelerator: false } : {}) }
      : {}),
    ...does,
  };
}

/**
 * The other keys of a command, each on an item nobody sees. A hidden item still answers its key.
 * Not for Back and Forward: theirs move the caret in a text field, so the page answers them.
 */
function otherKeys(
  id: CommandId,
  system: ShortcutSystem,
  does: MenuItemConstructorOptions
): MenuItemConstructorOptions[] {
  const command = shortcut(id);
  return (command.also?.[system] ?? []).map((accelerator) => ({
    label: command.menuLabel ?? command.label,
    ...does,
    accelerator,
    visible: false,
  }));
}

export function applicationMenuTemplate({
  platform,
  actions,
  state,
}: ApplicationMenuInput): MenuItemConstructorOptions[] {
  const system = systemFromPlatform(platform);
  const mac = system === 'mac';

  const sends = (channel: string, ...args: unknown[]): MenuItemConstructorOptions => ({
    click: (_item, window) => actions.send(window, channel, ...args),
  });
  const item = (id: CommandId, does: MenuItemConstructorOptions) => commandItem(id, system, does);
  /** The page does what the command says. One message for all of them. */
  const runs = (id: CommandId) => item(id, sends('run-command', id));
  const role = (id: CommandId, name: MenuItemConstructorOptions['role']) =>
    item(id, { role: name });
  const opens = ([id, view]: readonly [CommandId, string]) => item(id, sends('set-view', view));

  const settings = item('settings.open', sends('set-view', 'settings'));
  const extensionAndSkillUpdates: MenuItemConstructorOptions = {
    label: 'Check for Extension and Skill Updates',
    click: () => actions.checkExtensionAndSkillUpdates(),
  };

  const appMenu: MenuItemConstructorOptions = {
    label: 'Biorouter',
    submenu: [
      { role: 'about' },
      SEPARATOR,
      settings,
      SEPARATOR,
      { label: 'Check for Updates…', click: () => actions.checkForUpdates() },
      {
        label: 'Check for Dependencies…',
        click: (_item, window) => actions.checkDependencies(window),
      },
      extensionAndSkillUpdates,
      SEPARATOR,
      { role: 'quit', label: 'Quit Biorouter' },
    ],
  };

  const newChat = sends('new-chat-tab');
  const fileMenu: MenuItemConstructorOptions = {
    label: 'File',
    submenu: [
      item('chat.new', newChat),
      ...otherKeys('chat.new', system, newChat),
      item('window.new', { click: () => actions.newWindow() }),
      SEPARATOR,
      item('folder.open', { click: () => actions.openFolder() }),
      ...(state.recentFolders.length > 0
        ? [
            {
              label: 'Recent Directories',
              submenu: state.recentFolders.map((folder) => ({
                label: nativeLabel(folder, null, system),
                click: () => actions.openRecentFolder(folder),
              })),
            },
          ]
        : []),
      SEPARATOR,
      runs('tab.reopen'),
      // Close Tab has to be here. `role: 'close'` takes the same key when it is given none, and
      // would close the window with every tab in it. The page decides what there is to close.
      item('tab.close', sends('close-active-tab')),
      role('window.close', 'close'),
      SEPARATOR,
      item('launcher.open', { click: () => actions.openQuickLauncher() }),
      ...(mac ? [] : [SEPARATOR, settings, SEPARATOR, { role: 'quit', label: 'Exit' } as const]),
    ],
  };

  const find: MenuItemConstructorOptions = {
    label: 'Find',
    submenu: [
      item('find.open', sends('find-command')),
      item('find.next', sends('find-next')),
      item('find.previous', sends('find-previous')),
      ...(mac ? [item('find.selection', sends('use-selection-find'))] : []),
    ],
  };
  // Electron's own Edit menu with Find after Select All: a role's menu takes no more items.
  const editMenu: MenuItemConstructorOptions = {
    role: 'editMenu',
    submenu: [
      { role: 'undo' },
      { role: 'redo' },
      SEPARATOR,
      { role: 'cut' },
      { role: 'copy' },
      { role: 'paste' },
      ...(mac
        ? ([
            { role: 'pasteAndMatchStyle' },
            { role: 'delete' },
            { role: 'selectAll' },
            find,
            SEPARATOR,
            {
              label: 'Substitutions',
              submenu: [
                { role: 'showSubstitutions' },
                SEPARATOR,
                { role: 'toggleSmartQuotes' },
                { role: 'toggleSmartDashes' },
                { role: 'toggleTextReplacement' },
              ],
            },
            { label: 'Speech', submenu: [{ role: 'startSpeaking' }, { role: 'stopSpeaking' }] },
          ] satisfies MenuItemConstructorOptions[])
        : ([
            { role: 'delete' },
            SEPARATOR,
            { role: 'selectAll' },
            find,
          ] satisfies MenuItemConstructorOptions[])),
    ],
  };

  const viewMenu: MenuItemConstructorOptions = {
    label: 'View',
    submenu: [
      { label: 'Light Mode', click: () => actions.setAppearance('light') },
      { label: 'Dark Mode', click: () => actions.setAppearance('dark') },
      { label: 'System Mode', click: () => actions.setAppearance('system') },
      SEPARATOR,
      runs('conversations.toggle'),
      item('panel.toggle', sends('toggle-side-panel')),
      runs('terminal.toggle'),
      SEPARATOR,
      role('view.reload', 'reload'),
      { role: 'forceReload' },
      role('view.devTools', 'toggleDevTools'),
      SEPARATOR,
      role('view.zoomReset', 'resetZoom'),
      role('view.zoomIn', 'zoomIn'),
      ...otherKeys('view.zoomIn', system, { role: 'zoomIn' }),
      role('view.zoomOut', 'zoomOut'),
      SEPARATOR,
      role('view.fullScreen', 'togglefullscreen'),
    ],
  };

  const goMenu: MenuItemConstructorOptions = {
    label: 'Go',
    submenu: [
      runs('go.back'),
      runs('go.forward'),
      SEPARATOR,
      runs('chats.search'),
      runs('composer.focus'),
      SEPARATOR,
      ...NUMBERED_PAGES.map(opens),
      SEPARATOR,
      ...OTHER_PAGES.filter(([id]) => id !== 'page.dictionary' || state.dictionary).map(opens),
    ],
  };

  const extensionsMenu: MenuItemConstructorOptions = {
    label: 'Extensions',
    submenu: [
      { label: 'Install Extension (.brxt)', ...sends('set-view', 'extensions') },
      {
        label: 'Browse Extensions',
        click: () => actions.openWebsite('http://biorouter.ucsf.edu/baam'),
      },
      { label: 'Add Custom Extension…', ...sends('set-view', 'extensions') },
      SEPARATOR,
      extensionAndSkillUpdates,
    ],
  };

  const providersMenu: MenuItemConstructorOptions = {
    label: 'Providers',
    submenu: [
      { label: 'Configure Providers…', ...sends('set-view', 'configure-providers') },
      { label: 'Switch Model…', ...sends('set-view', 'models') },
      { label: 'Reset Provider', ...sends('set-view', 'configure-providers') },
    ],
  };

  // Electron's own Window menu and Always on Top. Off the Mac its last item is a second Close, and
  // a Close with no key of its own takes the key of Close Tab: File has Close Window instead.
  const windowMenu: MenuItemConstructorOptions = {
    role: 'windowMenu',
    submenu: [
      { role: 'minimize' },
      { role: 'zoom' },
      ...(mac ? [SEPARATOR, { role: 'front' } as const] : []),
      SEPARATOR,
      // No key. It was one press away from New Chat, and a window that stays on top of every
      // other one, with nothing to say why, is hard to put right.
      {
        id: ALWAYS_ON_TOP_ITEM,
        label: 'Always on Top',
        type: 'checkbox',
        checked: state.alwaysOnTop,
        click: (menuItem) => actions.toggleAlwaysOnTop(menuItem),
      },
    ],
  };

  const helpMenu: MenuItemConstructorOptions = {
    label: 'Help',
    submenu: [
      runs('shortcuts.show'),
      {
        label: 'Biorouter Documentation',
        click: () => actions.openWebsite('http://biorouter.ucsf.edu/docs'),
      },
      SEPARATOR,
      {
        label: 'Report a Bug…',
        click: () => actions.openWebsite(`${ISSUES}bug_report.md`),
      },
      {
        label: 'Request a Feature…',
        click: () => actions.openWebsite(`${ISSUES}feature_request.md`),
      },
      SEPARATOR,
      { label: `v${state.version}`, enabled: false },
    ],
  };

  return [
    ...(mac ? [appMenu] : []),
    fileMenu,
    editMenu,
    viewMenu,
    goMenu,
    extensionsMenu,
    providersMenu,
    windowMenu,
    helpMenu,
  ];
}
