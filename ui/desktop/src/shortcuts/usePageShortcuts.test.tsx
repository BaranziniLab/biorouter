import { fireEvent, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { atKeyboard } from '../test/keyboard';
import { chordFor, parseChord } from './format';
import {
  COMMANDS,
  type CommandId,
  type ShortcutCommand,
  type ShortcutSurface,
  type ShortcutSystem,
} from './registry';
import { ANSWERED_THERE, usePageShortcuts } from './usePageShortcuts';

const terminal = vi.hoisted(() => ({ focused: false }));
vi.mock('../utils/terminalFocus', () => ({ isTerminalFocused: () => terminal.focused }));

const SYSTEMS = ['mac', 'windows', 'linux'] as const satisfies readonly ShortcutSystem[];
const KEYS: Record<string, string> = {
  Up: 'ArrowUp',
  Down: 'ArrowDown',
  Left: 'ArrowLeft',
  Right: 'ArrowRight',
  Plus: '+',
};
const CODES: Record<string, string> = { ',': 'Comma', '/': 'Slash', '`': 'Backquote' };

/** The event a US keyboard sends for a chord as the registry writes it. */
function eventOf(chord: string): globalThis.KeyboardEventInit {
  const { modifiers, key } = parseChord(chord);
  const letter = /^[A-Z]$/.test(key);
  const shift = modifiers.includes('Shift');
  return {
    key: letter && !shift ? key.toLowerCase() : (KEYS[key] ?? key),
    code: letter
      ? `Key${key}`
      : /^\d$/.test(key)
        ? `Digit${key}`
        : (CODES[key] ?? KEYS[key] ?? key),
    metaKey: modifiers.includes('Cmd'),
    ctrlKey: modifiers.includes('Ctrl'),
    altKey: modifiers.includes('Alt'),
    shiftKey: shift,
  };
}

let run = vi.fn();
let restore = () => {};

function sit(system: ShortcutSystem, surface: ShortcutSurface = 'desktop') {
  restore();
  restore = atKeyboard(system, surface);
}

/** Presses a key where the person is. Returns the command it ran, and whether it was taken. */
function press(
  chord: string,
  more: globalThis.KeyboardEventInit = {},
  on: Element | Window = document.body
) {
  run.mockClear();
  const left = fireEvent.keyDown(on, { ...eventOf(chord), ...more });
  return { ran: run.mock.calls.map(([id]) => id as string), taken: !left };
}

beforeEach(() => {
  terminal.focused = false;
  run = vi.fn();
  renderHook(() => usePageShortcuts(run));
});

afterEach(() => {
  restore();
  restore = () => {};
  document.body.replaceChildren();
});

/** The page hears these beside the menu, and why is in `usePageShortcuts.ts`. */
const alsoHeard = (command: ShortcutCommand, chord: string) =>
  /^page\./.test(command.id) ||
  (/^go\.(back|forward)$/.test(command.id) && command.keys.mac !== chord);

describe.each(SYSTEMS)('the desktop app on %s', (system) => {
  beforeEach(() => sit(system));

  it('leaves every key of the application menu to the menu', () => {
    const heard = COMMANDS.filter((command) => command.owner !== 'page').flatMap((command) =>
      [command.keys[system], ...(command.also?.[system] ?? [])]
        .filter((chord) => chord !== null)
        .filter((chord) => !alsoHeard(command, chord))
        .map((chord) => ({ id: command.id, chord, ...press(chord) }))
    );
    expect(heard.length).toBeGreaterThan(15);
    expect(heard.filter(({ ran, taken }) => ran.length > 0 || taken)).toEqual([]);
  });

  it('answers every key that has no item in the menu, and takes it', () => {
    const own = COMMANDS.filter(
      (command) =>
        command.owner === 'page' && !command.when && !ANSWERED_THERE.has(command.id as CommandId)
    ).flatMap((command) =>
      [command.keys[system], ...(command.also?.[system] ?? [])]
        .filter((chord) => chord !== null)
        .map((chord) => ({ id: command.id, chord }))
    );
    expect(own.map(({ id }) => id)).toEqual(
      expect.arrayContaining(['tab.1', 'tab.next', 'tab.last', 'area.next', 'terminal.toggle'])
    );
    for (const { id, chord } of own) {
      expect({ chord, ...press(chord) }).toEqual({ chord, ran: [id], taken: true });
    }
  });

  it('hears the numbered pages by their place, for a French keyboard', () => {
    const chord = system === 'mac' ? 'Cmd+Alt+3' : 'Alt+3';
    expect(press(chord, { key: '"' })).toEqual({ ran: ['page.history'], taken: true });
  });

  it('leaves the keys of a field, a row or an editor where they are', () => {
    const contextual = COMMANDS.filter((command) => command.when && command.when !== 'terminal');
    for (const command of contextual) {
      const chord = command.keys[system];
      // F2 is Rename this chat too, off the Mac.
      if (!chord || chord === 'F2') continue;
      expect({ chord, ...press(chord) }).toEqual({ chord, ran: [], taken: false });
    }
    const dictate = chordFor(
      COMMANDS.find(({ id }) => id === 'dictate.toggle')!,
      system,
      'desktop'
    )!;
    expect(press(dictate)).toEqual({ ran: [], taken: false });
  });
});

describe.each(['mac', 'windows', 'linux'] as const)('a page in a browser on %s', (system) => {
  beforeEach(() => sit(system, 'served'));

  it('answers every key it is given, since there is no menu', () => {
    const served = COMMANDS.filter(
      (command) => !command.when && chordFor(command, system, 'served') !== null
    );
    expect(served.map(({ id }) => id)).toEqual(
      expect.arrayContaining(['chat.new', 'chats.search', 'conversations.toggle', 'panel.toggle'])
    );
    for (const command of served) {
      const chord = chordFor(command, system, 'served')!;
      // Find is the chat's or the filter's own there (`SearchView.searchUi.test.tsx`).
      const own = ANSWERED_THERE.has(command.id as CommandId);
      expect({ chord, ...press(chord) }).toEqual({
        chord,
        ran: own ? [] : [command.id],
        taken: !own,
      });
    }
  });

  it('leaves the browser its own keys', () => {
    const modifier = system === 'mac' ? 'Cmd' : 'Ctrl';
    for (const key of ['T', 'W', 'N', 'L', 'R', '1', '9', 'Shift+T', ',']) {
      const chord = `${modifier}+${key}`;
      expect({ chord, ...press(chord) }).toEqual({ chord, ran: [], taken: false });
    }
  });
});

describe('a menu, a dialog or a popover the person is in has the keyboard', () => {
  beforeEach(() => sit('mac'));

  const open = (html: string) => {
    document.body.innerHTML = html;
    document.querySelector<HTMLElement>('[data-focus]')?.focus();
  };

  it.each([
    ['a menu', '<div role="menu"><button role="menuitem" data-focus>Rename</button></div>'],
    ['a dialog', '<div role="dialog" aria-modal="true"><button data-focus>Cancel</button></div>'],
    ['a question', '<div role="alertdialog"><button data-focus>Delete</button></div>'],
    ['a popover', '<div role="dialog"><input data-focus /></div>'],
  ])('%s', (_name, html) => {
    open(html);
    for (const chord of ['Cmd+1', 'Ctrl+Tab', 'Cmd+/', 'Ctrl+`', 'Cmd+Alt+R', 'Cmd+Shift+E']) {
      expect({ chord, ...press(chord, {}, document.activeElement!) }).toEqual({
        chord,
        ran: [],
        taken: false,
      });
    }
  });

  it('and a card that only shows something has not, nor has a menu on its way out', () => {
    open('<div role="dialog">12% of the window</div><textarea data-focus></textarea>');
    expect(press('Cmd+2').ran).toEqual(['tab.2']);
    open('<div role="menu" data-state="closed"></div>');
    expect(press('Cmd+2').ran).toEqual(['tab.2']);
  });
});

describe('F2', () => {
  beforeEach(() => sit('windows'));

  it('is the focused row’s first, and renames this chat when no row takes it', () => {
    document.body.innerHTML = '<button>A chat</button>';
    const row = document.querySelector('button')!;
    expect(press('F2', {}, row)).toEqual({ ran: ['chat.rename'], taken: true });
    row.addEventListener('keydown', (event) => event.preventDefault());
    expect(press('F2', {}, row).ran).toEqual([]);
  });
});

describe('Back and Forward on a Mac', () => {
  it('⌘Left and ⌘Right go back and forward, and move the caret while a field has focus', () => {
    sit('mac');
    expect(press('Cmd+Left').ran).toEqual(['go.back']);
    expect(press('Cmd+Right').ran).toEqual(['go.forward']);
    document.body.innerHTML = '<textarea></textarea>';
    document.querySelector('textarea')!.focus();
    expect(press('Cmd+Left', {}, document.activeElement!)).toEqual({ ran: [], taken: false });
  });
});

describe('the terminal has focus', () => {
  beforeEach(() => (terminal.focused = true));

  it.each(['windows', 'linux'] as const)('the shell gets its keys on %s', (system) => {
    sit(system);
    const letters = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split('').map((letter) => `Ctrl+${letter}`);
    for (const chord of [...letters, 'Alt+1', 'Alt+Left', 'Ctrl+/', 'Escape', 'F2']) {
      expect({ chord, ...press(chord) }).toEqual({ chord, ran: [], taken: false });
    }
    // Its own pair: `InAppTerminalDock.tsx` answers them.
    expect(press('Ctrl+Shift+C').ran).toEqual([]);
    expect(press('Ctrl+Shift+V').ran).toEqual([]);
  });

  it.each(['windows', 'linux'] as const)('Biorouter keeps the rest on %s', (system) => {
    sit(system);
    const kept = {
      'Ctrl+Shift+T': 'terminal.new',
      'Ctrl+Shift+W': 'terminal.close',
      'Ctrl+Tab': 'tab.next',
      'Ctrl+Shift+Tab': 'tab.previous',
      'Ctrl+1': 'tab.1',
      'Ctrl+9': 'tab.last',
      'Ctrl+`': 'terminal.toggle',
      'Ctrl+,': 'settings.open',
      F6: 'area.next',
      'Ctrl+Shift+B': 'panel.toggle',
      'Ctrl+Shift+E': 'model.open',
    };
    const reached = vi.fn();
    document.body.addEventListener('keydown', reached);
    for (const [chord, id] of Object.entries(kept)) {
      expect({ chord, ...press(chord) }).toEqual({ chord, ran: [id], taken: true });
    }
    document.body.removeEventListener('keydown', reached);
    // The terminal sends a key to the shell whether or not it was prevented.
    expect(reached).not.toHaveBeenCalled();
  });

  it('changes nothing on a Mac, where the menu has its keys still', () => {
    sit('mac');
    expect(press('Cmd+T')).toEqual({ ran: [], taken: false });
    expect(press('Cmd+1').ran).toEqual(['tab.1']);
    expect(press('Ctrl+R')).toEqual({ ran: [], taken: false });
  });
});

describe('one press', () => {
  beforeEach(() => sit('mac'));

  it('counts once while it is held, and its repeats reach nothing else', () => {
    expect(press('Cmd+/')).toEqual({ ran: ['shortcuts.show'], taken: true });
    expect(press('Cmd+/', { repeat: true })).toEqual({ ran: [], taken: true });
    // A key that was not the page's stays what it was.
    expect(press('Cmd+C', { repeat: true })).toEqual({ ran: [], taken: false });
  });

  it('is no press while an input method is composing, or when something nearer took it', () => {
    expect(press('Cmd+/', { isComposing: true })).toEqual({ ran: [], taken: false });
    const prevented = new KeyboardEvent('keydown', {
      ...eventOf('Cmd+/'),
      bubbles: true,
      cancelable: true,
    });
    prevented.preventDefault();
    run.mockClear();
    document.body.dispatchEvent(prevented);
    expect(run).not.toHaveBeenCalled();
  });

  it('is left alone when the command means nothing here', () => {
    run.mockReturnValue(false);
    run.mockClear();
    const left = fireEvent.keyDown(document.body, eventOf('Cmd+1'));
    expect(run).toHaveBeenCalledWith('tab.1', expect.any(KeyboardEvent));
    expect(left).toBe(true);
  });
});
