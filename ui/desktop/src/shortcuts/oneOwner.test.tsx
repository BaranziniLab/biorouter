import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, renderHook } from '@testing-library/react';
import type { MenuItemConstructorOptions } from 'electron';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { applicationMenuTemplate, type ApplicationMenuActions } from '../applicationMenu';
import { atKeyboard, eventOf } from '../test/keyboard';
import { allChordsFor } from './format';
import { COMMANDS, shortcut, type CommandId, type ShortcutCommand } from './registry';
import { ANSWERED_THERE, usePageShortcuts } from './usePageShortcuts';

/**
 * Each key is answered once, whichever of the three that could hears it: the application menu, the
 * page's listener, and the keys the computer gives to Biorouter from any app.
 *
 * The test presses every chord a keyboard can make against all three, on each system, in the app,
 * in the app while its terminal has the keyboard, and in a page `biorouter serve` gives a browser.
 */

const terminal = vi.hoisted(() => ({ focused: false }));
vi.mock('../utils/terminalFocus', () => ({ isTerminalFocused: () => terminal.focused }));

const PLATFORMS = { mac: 'darwin', windows: 'win32', linux: 'linux' } as const;
type System = keyof typeof PLATFORMS;

const PLACES = (['mac', 'windows', 'linux'] as const).flatMap((system) => [
  { name: `the app on ${system}`, system, surface: 'desktop' as const, inTerminal: false },
  { name: `the terminal on ${system}`, system, surface: 'desktop' as const, inTerminal: true },
  { name: `a browser on ${system}`, system, surface: 'served' as const, inTerminal: false },
]);
type Place = (typeof PLACES)[number];

const MAIN = readFileSync(resolve(__dirname, '../main.ts'), 'utf8');
const PRELOAD = readFileSync(resolve(__dirname, '../preload.ts'), 'utf8');

type Item = MenuItemConstructorOptions;
const flat = (items: readonly Item[]): Item[] =>
  items.flatMap((item) => [item, ...flat(Array.isArray(item.submenu) ? item.submenu : [])]);

/** Electron's own keys for the roles that give none. */
const ROLE_KEYS: Readonly<Record<string, string>> = {
  undo: 'Z',
  redo: 'Shift+Z',
  cut: 'X',
  copy: 'C',
  paste: 'V',
  selectAll: 'A',
  minimize: 'M',
  forceReload: 'Shift+R',
  quit: 'Q',
};

/** What each key of the application menu does: a command's id, or an item with none. */
function menuKeys(system: System): Map<string, string[]> {
  const nothing = {} as ApplicationMenuActions;
  const menu = applicationMenuTemplate({
    platform: PLATFORMS[system],
    actions: new Proxy(nothing, { get: () => () => {} }),
    state: { recentFolders: [], alwaysOnTop: false, dictionary: true, version: '1.2.3' },
  });
  const modifier = system === 'mac' ? 'Cmd' : 'Ctrl';
  const commandOf = (chord: string) =>
    COMMANDS.find(
      (command) =>
        command.owner === 'menu' && allChordsFor(command, system, 'desktop').includes(chord)
    )?.id;
  const keys = new Map<string, string[]>();
  for (const item of flat(menu)) {
    if (item.registerAccelerator === false) continue;
    const role = ROLE_KEYS[String(item.role)];
    const chord = item.accelerator ? String(item.accelerator) : role && `${modifier}+${role}`;
    if (!chord) continue;
    const does = item.id ?? commandOf(chord) ?? item.label ?? String(item.role);
    keys.set(chord, [...(keys.get(chord) ?? []), does]);
  }
  return keys;
}

/** The commands main registers with the system, as `main.ts` writes them. */
const GLOBAL = [...MAIN.matchAll(/registerGlobalKey\('([\w.]+)'/g)].map(
  ([, id]) => id as CommandId
);

const KEYS = [
  ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789,./`[]-=',
  ...['Plus', 'Space', 'Tab', 'Enter', 'Escape', 'Up', 'Down', 'Left', 'Right', 'Home', 'End'],
  ...['PageUp', 'PageDown', 'Insert', 'Delete', 'Backspace'],
  ...Array.from({ length: 12 }, (_, index) => `F${index + 1}`),
];

/** Every chord this system's keyboard can make, modifiers in the order the registry writes them. */
const chordsOf = (system: System) =>
  ['', ...(system === 'mac' ? ['Cmd+'] : [])].flatMap((cmd) =>
    ['', 'Ctrl+'].flatMap((ctrl) =>
      ['', 'Alt+'].flatMap((alt) =>
        ['', 'Shift+'].flatMap((shift) => KEYS.map((key) => `${cmd}${ctrl}${alt}${shift}${key}`))
      )
    )
  );

const run = vi.fn();
let restore = () => {};

beforeEach(() => {
  renderHook(() => usePageShortcuts(run));
});

afterEach(() => {
  terminal.focused = false;
  restore();
  restore = () => {};
});

/** Who answers this press here, and with what. */
function answers(place: Place): (chord: string) => string[] {
  const { system, surface, inTerminal } = place;
  restore = atKeyboard(system, surface);
  terminal.focused = inTerminal;
  // `setIgnoreMenuShortcuts`: the window's menu answers no key then.
  const menuIsOff = surface === 'served' || (inTerminal && system !== 'mac');
  const menu = menuIsOff ? new Map<string, string[]>() : menuKeys(system);
  // A key the whole computer gives to Biorouter never reaches the window.
  const global = new Map(
    surface === 'served'
      ? []
      : GLOBAL.flatMap((id) => allChordsFor(shortcut(id), system, surface).map((key) => [key, id]))
  );
  return (chord) => {
    run.mockClear();
    const own = global.get(chord);
    if (own) return [`global ${own}`];
    fireEvent.keyDown(document.body, eventOf(chord));
    return [
      ...(menu.get(chord) ?? []).map((id) => `menu ${id}`),
      ...run.mock.calls.map(([id]) => `page ${id}`),
    ];
  };
}

/** The one key two of them hear: the page listens for a page's number by its place as well, for a
 * French keyboard, and opening a page twice is harmless (`pageCommand.ts`). */
const isPageNumber = (who: readonly string[]) =>
  who.length === 2 && /^menu page\./.test(who[0]) && who[1] === who[0].replace('menu', 'page');

describe.each(PLACES)('$name', (place) => {
  const { system, surface, inTerminal } = place;

  it('answers no key twice', () => {
    const ask = answers(place);
    const told = chordsOf(system).map((chord) => ({ chord, who: ask(chord) }));
    const twice = told.filter(({ who }) => who.length > 1 && !isPageNumber(who));
    expect(twice).toEqual([]);
    const numbers = told.filter(({ who }) => isPageNumber(who)).map(({ chord }) => chord);
    const menuHearsThem = surface === 'desktop' && (system === 'mac' || !inTerminal);
    expect(numbers).toHaveLength(menuHearsThem ? 7 : 0);
  });

  it('answers every key it has, with its own command', () => {
    const ask = answers(place);
    /** In the terminal off the Mac, the shell gets the keys the registry leaves it. */
    const shells = (command: ShortcutCommand) =>
      inTerminal && system !== 'mac' && command.inTerminal === 'shell';
    const told = COMMANDS.flatMap((command) =>
      allChordsFor(command, system, surface)
        // A key of one place is that place's: see the last test.
        .filter(
          () => !command.when && !(ANSWERED_THERE.has(command.id) && command.owner !== 'menu')
        )
        .map((chord) => ({
          command,
          chord,
          who: new Set(ask(chord).map((one) => one.split(' ')[1])),
        }))
    );
    expect(told.length).toBeGreaterThan(8);
    for (const { command, chord, who } of told) {
      const own: CommandId =
        inTerminal && system !== 'mac' && command.inTerminal !== 'app'
          ? (command.inTerminal as CommandId)
          : command.id;
      const there = surface === 'served' && ANSWERED_THERE.has(command.id);
      expect({ chord, who: [...who] }).toEqual({
        chord,
        who: shells(command) || there ? [] : [own],
      });
    }
  });

  it('answers no key that is in no list', () => {
    const ask = answers(place);
    const known = new Set([
      ...COMMANDS.flatMap((command) => allChordsFor(command, system, surface)),
      ...Object.values(ROLE_KEYS).map((key) => `${system === 'mac' ? 'Cmd' : 'Ctrl'}+${key}`),
    ]);
    const extra = chordsOf(system).filter((chord) => !known.has(chord) && ask(chord).length > 0);
    expect(extra).toEqual([]);
  });
});

it('the page can ask main which global keys the system gave, so the list has no other', () => {
  expect(MAIN).toMatch(/globalShortcut\.register\(accelerator, run\)\) \{\s+heldGlobalKeys\[id\]/);
  expect(MAIN).toContain("ipcMain.handle('shortcuts:global-keys'");
  expect(PRELOAD).toContain("ipcRenderer.invoke('shortcuts:global-keys')");
});

describe('a key that means something in one place only', () => {
  const source = (file: string) => readFileSync(resolve(__dirname, '..', file), 'utf8');

  it.each([
    ['terminal.copy', 'components/InAppTerminalDock.tsx'],
    ['terminal.paste', 'components/InAppTerminalDock.tsx'],
    ['dictate.toggle', 'components/dictation/useDictationComposer.ts'],
    ['find.open', 'components/conversation/SearchView.tsx'],
    ['find.next', 'components/conversation/SearchView.tsx'],
    ['find.previous', 'components/conversation/SearchView.tsx'],
    ['find.selection', 'components/conversation/SearchView.tsx'],
  ] as const)('%s is asked for where it acts', (id, file) => {
    expect(ANSWERED_THERE.has(id)).toBe(true);
    expect(source(file)).toMatch(new RegExp(`matches\\([^)]*'${id.replace('.', '\\.')}'\\)`));
  });

  it('is the only kind the page’s listener leaves out', () => {
    expect([...ANSWERED_THERE]).toHaveLength(7);
  });

  it('gives way to nothing but the commands it names', () => {
    for (const system of ['mac', 'windows', 'linux'] as const) {
      for (const command of COMMANDS.filter(({ when }) => when)) {
        const keys = allChordsFor(command, system, 'desktop');
        const others = COMMANDS.filter(
          (other) =>
            other.id !== command.id &&
            !other.when &&
            allChordsFor(other, system, 'desktop').some((chord) => keys.includes(chord))
        ).map(({ id }) => id as string);
        const named = command.insteadOf ?? [];
        expect({ id: command.id, others: others.filter((id) => !named.includes(id)) }).toEqual({
          id: command.id,
          others: [],
        });
      }
    }
  });
});

// The sweep above takes the menu out while a terminal has the keyboard. This is what does it.
describe('the menu’s keys while a terminal has the keyboard', () => {
  it('are off on Windows and Linux, and on a Mac they stay', () => {
    const at = MAIN.indexOf("ipcMain.on('terminal-focused'");
    expect(at).toBeGreaterThan(-1);
    const handler = MAIN.slice(at, MAIN.indexOf('\n});', at));
    expect(handler).toContain("if (SYSTEM === 'mac' || !isDictationSender(event)) return;");
    expect(handler).toContain('event.sender.setIgnoreMenuShortcuts(focused === true);');
  });
});

describe('the whole computer’s keys', () => {
  it('are the registry’s, and each has one registration', () => {
    const named = COMMANDS.filter(
      ({ owner, keys }) => owner === 'global' && Object.values(keys).some(Boolean)
    ).map(({ id }) => id);
    expect([...GLOBAL].sort()).toEqual([...named].sort());
  });

  it('are none on Windows and Linux, where Ctrl+Alt types characters', () => {
    for (const id of GLOBAL) {
      expect(shortcut(id).keys.windows).toBeNull();
      expect(shortcut(id).keys.linux).toBeNull();
    }
  });
});
