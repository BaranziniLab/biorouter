import { describe, expect, it } from 'vitest';

import { ACTION_MENUS } from './menuCensus';
import {
  FIXED_ACTIONS,
  MENU_ACTION_NAMES,
  MENU_KEYS,
  menuKeyOf,
  type MenuAction,
} from './menuKeys';

const ACTIONS = Object.keys(MENU_KEYS) as MenuAction[];

describe('the letters', () => {
  it('are one letter each, or Backspace for delete alone', () => {
    for (const action of ACTIONS) {
      expect(MENU_KEYS[action], action).toMatch(action === 'delete' ? /^Backspace$/ : /^[A-Z]$/);
    }
  });

  it('mean one thing everywhere for the fixed actions', () => {
    for (const fixed of FIXED_ACTIONS) {
      const sharing = ACTIONS.filter((action) => MENU_KEYS[action] === MENU_KEYS[fixed]);
      expect(sharing, MENU_KEYS[fixed]).toEqual([fixed]);
    }
  });

  it('have a name each for the docs, in sentence case', () => {
    for (const action of ACTIONS)
      expect(MENU_ACTION_NAMES[action], action).toMatch(/^[A-Z].*[^.]$/);
  });
});

describe('every menu', () => {
  it.each(ACTION_MENUS.map((menu) => [menu.menu, menu] as const))(
    '%s has no two items with one key',
    (_name, { actions }) => {
      const seen = new Map<string, MenuAction>();
      const clashes: string[] = [];
      for (const action of actions) {
        const key = MENU_KEYS[action];
        expect(key, `${action} is not in menuKeys.ts`).toBeTruthy();
        const other = seen.get(key);
        if (other) clashes.push(`${key}: ${other} and ${action}`);
        seen.set(key, action);
      }
      expect(clashes).toEqual([]);
    }
  );

  it('is named once, and every action is in one of them', () => {
    const names = ACTION_MENUS.map(({ menu }) => menu);
    expect(new Set(names).size).toBe(names.length);
    const used = new Set(ACTION_MENUS.flatMap(({ actions }) => actions));
    expect(ACTIONS.filter((action) => !used.has(action))).toEqual([]);
  });
});

describe('menuKeyOf', () => {
  it.each([
    ['a letter', 'r', 'KeyR', 'R'],
    ['a capital, from Shift or Caps Lock', 'R', 'KeyR', 'R'],
    ['AZERTY: the letter typed, not its place', 'a', 'KeyQ', 'A'],
    ['Dvorak: the letter typed, not its place', 'r', 'KeyO', 'R'],
    ['Russian: the place', 'к', 'KeyR', 'R'],
    ['Greek: the place', 'ρ', 'KeyR', 'R'],
    ['Arabic: the place, where one key types two characters', 'لا', 'KeyB', 'B'],
    ['Hebrew: the place', 'ר', 'KeyR', 'R'],
    ['Hindi: the place, where a vowel is a mark', 'ा', 'KeyE', 'E'],
    ['Turkish dotless ı', 'ı', 'KeyI', 'I'],
    ['Turkish F: dotless ı in the place of R', 'ı', 'KeyR', 'I'],
    ['Turkish F: İ, from Caps Lock, in the place of S', 'İ', 'KeyS', 'I'],
    ['Hebrew: Q types a mark', '/', 'KeyQ', 'Q'],
    ['Bulgarian: Q types a mark', ',', 'KeyQ', 'Q'],
    ['Greek: Q types a mark', ';', 'KeyQ', 'Q'],
    ['Hebrew: W types a mark', '׳', 'KeyW', 'W'],
    ['Hebrew on Windows: W types a mark', "'", 'KeyW', 'W'],
    ['Dvorak: the period in the place of E', '.', 'KeyE', null],
    ['Dvorak: the comma in the place of W', ',', 'KeyW', null],
    ['Dvorak: the apostrophe in the place of Q', "'", 'KeyQ', null],
    ['Dvorak: the semicolon in the place of Z', ';', 'KeyZ', null],
    ['AZERTY: the comma in the place of M', ',', 'KeyM', null],
    ['Colemak: the semicolon in the place of P', ';', 'KeyP', null],
    ['Dvorak for one hand: a digit in the place of W', '6', 'KeyW', null],
    ['AZERTY: an accented letter in the number row', 'é', 'Digit2', null],
    ['Backspace', 'Backspace', 'Backspace', 'Backspace'],
    ['forward Delete', 'Delete', 'Delete', 'Backspace'],
    ['a dead key', 'Dead', 'KeyE', null],
    ['a digit', '1', 'Digit1', null],
    ['an arrow', 'ArrowDown', 'ArrowDown', null],
    ['Enter', 'Enter', 'Enter', null],
    ['space', ' ', 'Space', null],
    ['Tab', 'Tab', 'Tab', null],
    ['Escape', 'Escape', 'Escape', null],
    ['no key at all', '', '', null],
  ])('%s', (_name, key, code, expected) => {
    expect(menuKeyOf({ key, code })).toBe(expected);
  });
});
