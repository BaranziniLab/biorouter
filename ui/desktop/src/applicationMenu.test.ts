import type { BaseWindow, MenuItem, MenuItemConstructorOptions } from 'electron';
import { describe, expect, it, vi } from 'vitest';

import {
  ALWAYS_ON_TOP_ITEM,
  applicationMenuTemplate,
  type ApplicationMenuActions,
  type ApplicationMenuState,
} from './applicationMenu';
import { chordText } from './shortcuts/format';
import { COMMANDS, shortcut, type CommandId } from './shortcuts/registry';

const PLATFORMS = [
  ['darwin', 'mac'],
  ['win32', 'windows'],
  ['linux', 'linux'],
] as const;

type Item = MenuItemConstructorOptions;

function build(platform: string, state: Partial<ApplicationMenuState> = {}) {
  const actions = {
    send: vi.fn(),
    newWindow: vi.fn(),
    openFolder: vi.fn(),
    openRecentFolder: vi.fn(),
    openQuickLauncher: vi.fn(),
    setAppearance: vi.fn(),
    openWebsite: vi.fn(),
    checkForUpdates: vi.fn(),
    checkDependencies: vi.fn(),
    checkExtensionAndSkillUpdates: vi.fn(),
    toggleAlwaysOnTop: vi.fn(),
  } satisfies ApplicationMenuActions;
  const menu = applicationMenuTemplate({
    platform,
    actions,
    state: {
      recentFolders: ['/work/one', '/work/R&D'],
      alwaysOnTop: false,
      dictionary: true,
      version: '1.2.3',
      ...state,
    },
  });
  return { actions, menu };
}

const inside = (item: Item) => (Array.isArray(item.submenu) ? (item.submenu as Item[]) : []);
/** Every item, submenus included. */
const flat = (items: readonly Item[]): Item[] =>
  items.flatMap((item) => [item, ...flat(inside(item))]);
const names = (items: readonly Item[]) =>
  items.filter((item) => item.type !== 'separator' && item.visible !== false).map(nameOf);
const nameOf = (item: Item) => item.label ?? String(item.role);
const menuNamed = (menu: readonly Item[], name: string) =>
  inside(menu.find((item) => nameOf(item) === name)!);
const commandOf = (items: readonly Item[], id: CommandId) =>
  flat(items).find((one) => one.id === id)!;

const FRONT = { name: 'the window the item was chosen in' } as unknown as BaseWindow;
/** Chooses the item, in a window or, as happens, in none. */
const choose = (item: Item, ...window: [BaseWindow | undefined] | []) =>
  item.click!(item as unknown as MenuItem, window.length ? window[0] : FRONT, {} as never);

/** Electron's keys for the roles the registry has no command for, on every system alike. */
const ROLE_KEYS = {
  undo: 'CommandOrControl+Z',
  cut: 'CommandOrControl+X',
  copy: 'CommandOrControl+C',
  paste: 'CommandOrControl+V',
  selectAll: 'CommandOrControl+A',
  minimize: 'CommandOrControl+M',
  forceReload: 'Shift+CmdOrCtrl+R',
} as const;
/** Roles that have a key of Electron's own when the item gives none. */
const ROLES_WITH_A_KEY = [
  'close',
  'quit',
  'reload',
  'toggleDevTools',
  'resetZoom',
  'zoomIn',
  'zoomOut',
  'togglefullscreen',
];

describe.each(PLATFORMS)('the application menu on %s', (platform, system) => {
  it('gives every command of the menu its key in the registry, once', () => {
    const items = flat(build(platform).menu);
    for (const command of COMMANDS.filter(({ owner }) => owner === 'menu')) {
      const key = command.keys[system];
      const mine = items.filter(({ id }) => id === command.id);
      // Use the selection to find has no key and no item off the Mac.
      if (key === null && command.id === 'find.selection') {
        expect(mine).toEqual([]);
        continue;
      }
      expect({ id: command.id, found: mine.length }).toEqual({ id: command.id, found: 1 });
      expect(mine[0].label).toBe(command.menuLabel);
      expect({ id: command.id, key: mine[0].accelerator ?? null }).toEqual({ id: command.id, key });
      expect(mine[0].registerAccelerator).toBeUndefined();
    }
  });

  it('answers the other keys of a command on an item nobody sees', () => {
    const hidden = flat(build(platform).menu).filter((item) => item.visible === false);
    const expected = COMMANDS.filter(
      ({ id, owner }) => owner === 'menu' && !/^go\.(back|forward)$/.test(id)
    ).flatMap((command) => [...(command.also?.[system] ?? [])]);
    expect(hidden.map(({ accelerator }) => accelerator)).toEqual(expected);
    expect(expected).toHaveLength(2);
  });

  it('registers no key of a command the page answers, and shows it where that can be said', () => {
    const items = flat(build(platform).menu);
    const pages = items.filter(({ id }) =>
      COMMANDS.some((command) => command.id === id && command.owner === 'page')
    );
    expect(pages.map(({ id }) => id)).toEqual(['terminal.toggle', 'shortcuts.show']);
    for (const item of pages) {
      if (system === 'mac') expect(item.accelerator).toBeUndefined();
      else {
        expect(item.accelerator).toBe(shortcut(item.id as CommandId).keys[system]);
        expect(item.registerAccelerator).toBe(false);
      }
    }
  });

  it('has no key twice, Electron’s own for a role included', () => {
    const keys = flat(build(platform).menu).flatMap((item) => {
      if (item.accelerator) return [String(item.accelerator)];
      return item.role && item.role in ROLE_KEYS
        ? [ROLE_KEYS[item.role as keyof typeof ROLE_KEYS]]
        : [];
    });
    const modifier = system === 'mac' ? 'Cmd' : 'Ctrl';
    const told = keys.map((key) =>
      // ⇧⌘R and ⌘⇧R are one key.
      chordText(key.replace(/CommandOrControl|CmdOrCtrl/, modifier), system)
    );
    expect(told.filter((key, index) => told.indexOf(key) !== index)).toEqual([]);
  });

  it('gives a role that has a key of its own the one in the registry', () => {
    const bare = flat(build(platform).menu).filter(
      (item) => ROLES_WITH_A_KEY.includes(String(item.role)) && !item.accelerator
    );
    // Quit keeps the system's.
    expect(bare.map(({ role }) => role)).toEqual(['quit']);
  });

  it('sends to the window the item was chosen in, and says when there was none', () => {
    const { actions, menu } = build(platform);
    choose(commandOf(menu, 'tab.close'));
    expect(actions.send).toHaveBeenLastCalledWith(FRONT, 'close-active-tab', false);
    choose(commandOf(menu, 'tab.close'), undefined);
    expect(actions.send).toHaveBeenLastCalledWith(undefined, 'close-active-tab', false);
  });

  it('opens a page with `set-view`, and asks the page for the rest by name', () => {
    const { actions, menu } = build(platform);
    const sent = (id: CommandId) => {
      actions.send.mockClear();
      choose(commandOf(menu, id));
      return actions.send.mock.calls[0]?.slice(1);
    };
    expect(sent('page.home')).toEqual(['set-view', '']);
    expect(sent('page.history')).toEqual(['set-view', 'sessions']);
    expect(sent('page.scheduler')).toEqual(['set-view', 'schedules']);
    expect(sent('page.models')).toEqual(['set-view', 'models']);
    expect(sent('settings.open')).toEqual(['set-view', 'settings']);
    expect(sent('chat.new')).toEqual(['new-chat-tab', false]);
    expect(sent('panel.toggle')).toEqual(['toggle-side-panel']);
    expect(sent('find.open')).toEqual(['find-command']);
    expect(sent('find.next')).toEqual(['find-next']);
    expect(sent('find.previous')).toEqual(['find-previous']);
    for (const id of [
      'tab.reopen',
      'conversations.toggle',
      'terminal.toggle',
      'go.back',
      'go.forward',
      'chats.search',
      'composer.focus',
      'shortcuts.show',
    ] as const) {
      expect(sent(id)).toEqual(['run-command', id, false]);
    }
    // The hidden item does what the one on show does.
    actions.send.mockClear();
    choose(flat(menu).find(({ label, visible }) => label === 'New Chat' && visible === false)!);
    expect(actions.send).toHaveBeenCalledWith(FRONT, 'new-chat-tab', false);
  });

  // ⌘T, ⌘W and ⌘K are a terminal's own keys while it has the keyboard. The items do what they say.
  it.each([
    ['chats.search', ['run-command', 'chats.search']],
    ['chat.new', ['new-chat-tab']],
    ['tab.close', ['close-active-tab']],
  ] as const)('says whether %s was chosen or its key was pressed', (id, sent) => {
    const { actions, menu } = build(platform);
    const item = commandOf(menu, id);
    item.click!(item as unknown as MenuItem, FRONT, { triggeredByAccelerator: true } as never);
    expect(actions.send).toHaveBeenLastCalledWith(FRONT, ...sent, true);
    choose(item);
    expect(actions.send).toHaveBeenLastCalledWith(FRONT, ...sent, false);
  });

  it('leaves the work that is main’s to main', () => {
    const { actions, menu } = build(platform);
    const items = flat(menu);
    const named = (label: string) => items.find((item) => item.label === label)!;
    choose(commandOf(menu, 'window.new'));
    expect(actions.newWindow).toHaveBeenCalledTimes(1);
    choose(commandOf(menu, 'folder.open'));
    expect(actions.openFolder).toHaveBeenCalledTimes(1);
    choose(commandOf(menu, 'launcher.open'));
    expect(actions.openQuickLauncher).toHaveBeenCalledTimes(1);
    choose(named('/work/one'));
    expect(actions.openRecentFolder).toHaveBeenCalledWith('/work/one');
    choose(named('Dark Mode'));
    choose(named('System Mode'));
    expect(actions.setAppearance.mock.calls).toEqual([['dark'], ['system']]);
    choose(named('Check for Extension and Skill Updates'));
    expect(actions.checkExtensionAndSkillUpdates).toHaveBeenCalledTimes(1);
    choose(named('Report a Bug…'));
    expect(actions.openWebsite).toHaveBeenLastCalledWith(
      'https://github.com/BaranziniLab/biorouter/issues/new?template=bug_report.md'
    );
    choose(named('Always on Top'));
    expect(actions.toggleAlwaysOnTop).toHaveBeenCalledTimes(1);
    expect(named('v1.2.3').enabled).toBe(false);
  });

  it('marks Always on Top as main says, on an item main can find', () => {
    const marked = (alwaysOnTop: boolean) =>
      flat(build(platform, { alwaysOnTop }).menu).find(({ id }) => id === ALWAYS_ON_TOP_ITEM)!
        .checked;
    expect([marked(true), marked(false)]).toEqual([true, false]);
  });

  it('leaves out Dictionary where a policy hides it, and Recent Directories when there are none', () => {
    const { menu } = build(platform, { dictionary: false, recentFolders: [] });
    expect(names(menuNamed(menu, 'Go'))).not.toContain('Dictionary');
    expect(names(menuNamed(menu, 'File'))).not.toContain('Recent Directories');
  });

  it('holds the pages in the rail’s order', () => {
    expect(names(menuNamed(build(platform).menu, 'Go'))).toEqual([
      'Back',
      'Forward',
      'Search Chats',
      'Message Box',
      'Home',
      'Crew',
      'History',
      'Workflows',
      'Scheduler',
      'Extensions',
      'Skills',
      'Knowledge',
      'Dictionary',
      'Applications',
      'Models',
    ]);
  });
});

describe('what differs between the systems', () => {
  const FILE = [
    'New Chat',
    'New Window',
    'Open Directory…',
    'Recent Directories',
    'Reopen Closed Tab',
    'Close Tab',
    'Close Window',
    'Quick Launcher',
  ];

  it('a Mac has Settings and Quit in the app’s own menu', () => {
    const { actions, menu } = build('darwin');
    expect(names(menu)).toEqual([
      'Biorouter',
      'File',
      'editMenu',
      'View',
      'Go',
      'Extensions',
      'Providers',
      'windowMenu',
      'Help',
    ]);
    expect(names(menuNamed(menu, 'File'))).toEqual(FILE);
    const app = menuNamed(menu, 'Biorouter');
    expect(names(app)).toContain('Settings…');
    choose(app.find(({ label }) => label === 'Check for Dependencies…')!);
    expect(actions.checkDependencies).toHaveBeenCalledWith(FRONT);
    choose(app.find(({ label }) => label === 'Check for Updates…')!);
    expect(actions.checkForUpdates).toHaveBeenCalledTimes(1);
  });

  it.each(['win32', 'linux'])('%s has them in File', (platform) => {
    const { menu } = build(platform);
    expect(names(menu)[0]).toBe('File');
    expect(names(menuNamed(menu, 'File'))).toEqual([...FILE, 'Settings…', 'Exit']);
  });

  // Electron's Window menu ends in Close off the Mac, with Close Tab's key.
  it.each(['win32', 'linux'])('one Close on %s, and it is not Close Tab’s key', (platform) => {
    const closes = flat(build(platform).menu).filter(({ role }) => role === 'close');
    expect(closes.map(({ accelerator }) => accelerator)).toEqual(['Ctrl+Shift+W']);
  });

  it('a folder’s & is drawn off the Mac, where one alone underlines a letter', () => {
    const recent = (platform: string) =>
      names(
        inside(
          menuNamed(build(platform).menu, 'File').find(
            ({ label }) => label === 'Recent Directories'
          )!
        )
      );
    expect(recent('darwin')).toEqual(['/work/one', '/work/R&D']);
    expect(recent('win32')).toEqual(['/work/one', '/work/R&&D']);
  });

  it('Find sits in Edit after Select All', () => {
    for (const platform of ['darwin', 'win32', 'linux']) {
      const edit = names(menuNamed(build(platform).menu, 'editMenu'));
      expect(edit[edit.indexOf('selectAll') + 1]).toBe('Find');
    }
  });
});
