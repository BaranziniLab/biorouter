import { describe, expect, it } from 'vitest';

import { isComposing, matches, matchesChord, type KeyPress } from './match';

/** A press as a browser reports it: what the key types, its place, and what is held. */
const press = (key: string, code: string, held: string = '', more: Partial<KeyPress> = {}) => ({
  key,
  code,
  metaKey: held.includes('cmd'),
  ctrlKey: held.includes('ctrl'),
  altKey: held.includes('alt'),
  shiftKey: held.includes('shift'),
  ...more,
});

describe('modifiers are exact', () => {
  it('⌘B is not ⇧⌘B, ⌥⌘B or Ctrl+B', () => {
    expect(matchesChord(press('b', 'KeyB', 'cmd'), 'Cmd+B')).toBe(true);
    expect(matchesChord(press('B', 'KeyB', 'cmd shift'), 'Cmd+B')).toBe(false);
    expect(matchesChord(press('∫', 'KeyB', 'cmd alt'), 'Cmd+B')).toBe(false);
    expect(matchesChord(press('b', 'KeyB', 'ctrl'), 'Cmd+B')).toBe(false);
    expect(matchesChord(press('b', 'KeyB', 'cmd ctrl'), 'Cmd+B')).toBe(false);
    expect(matchesChord(press('b', 'KeyB'), 'Cmd+B')).toBe(false);
  });
});

describe('a letter is the one the key types', () => {
  it('on a US keyboard, with Caps Lock on or off', () => {
    expect(matchesChord(press('t', 'KeyT', 'cmd'), 'Cmd+T')).toBe(true);
    expect(matchesChord(press('T', 'KeyT', 'cmd'), 'Cmd+T')).toBe(true);
    // Caps Lock with Shift types a small letter.
    expect(matchesChord(press('t', 'KeyT', 'cmd shift'), 'Cmd+Shift+T')).toBe(true);
  });

  it('on a French keyboard, where A is in Q’s place', () => {
    expect(matchesChord(press('w', 'KeyZ', 'ctrl'), 'Ctrl+W')).toBe(true);
    expect(matchesChord(press('z', 'KeyW', 'ctrl'), 'Ctrl+W')).toBe(false);
  });

  it('on Dvorak, and a mark other chords use is never a letter', () => {
    expect(matchesChord(press('k', 'KeyV', 'ctrl'), 'Ctrl+K')).toBe(true);
    expect(matchesChord(press('t', 'KeyK', 'ctrl'), 'Ctrl+K')).toBe(false);
    // The comma is where W is elsewhere.
    expect(matchesChord(press(',', 'KeyW', 'cmd'), 'Cmd+W')).toBe(false);
    expect(matchesChord(press(',', 'KeyW', 'cmd'), 'Cmd+,')).toBe(true);
  });

  it('by its place on a Russian keyboard, and with ⌥ on a Mac', () => {
    expect(matchesChord(press('к', 'KeyR', 'ctrl'), 'Ctrl+R')).toBe(true);
    expect(matchesChord(press('е', 'KeyT', 'cmd shift'), 'Cmd+Shift+T')).toBe(true);
    expect(matchesChord(press('®', 'KeyR', 'cmd alt'), 'Cmd+Alt+R')).toBe(true);
    expect(matchesChord(press('Dead', 'KeyE', 'cmd alt'), 'Cmd+Alt+E')).toBe(true);
  });
});

describe('a digit is the key in the number row', () => {
  it('with no Shift on a French keyboard', () => {
    expect(matchesChord(press('&', 'Digit1', 'ctrl'), 'Ctrl+1')).toBe(true);
    expect(matchesChord(press('1', 'Digit1', 'ctrl'), 'Ctrl+1')).toBe(true);
    expect(matchesChord(press('¡', 'Digit1', 'cmd alt'), 'Cmd+Alt+1')).toBe(true);
  });

  it('and never the number pad', () => {
    expect(matchesChord(press('1', 'Numpad1', 'alt'), 'Alt+1')).toBe(false);
  });
});

describe('marks', () => {
  it('/ is what the key types, with or without Shift', () => {
    expect(matchesChord(press('/', 'Slash', 'cmd'), 'Cmd+/')).toBe(true);
    expect(matchesChord(press('/', 'Digit7', 'cmd shift'), 'Cmd+/')).toBe(true);
    expect(matchesChord(press('?', 'Slash', 'cmd shift'), 'Cmd+/')).toBe(false);
  });

  it('` is what the key types, or the key above Tab', () => {
    expect(matchesChord(press('`', 'Backquote', 'ctrl'), 'Ctrl+`')).toBe(true);
    expect(matchesChord(press('^', 'Backquote', 'ctrl'), 'Ctrl+`')).toBe(true);
    expect(matchesChord(press('`', 'Equal', 'ctrl shift'), 'Ctrl+`')).toBe(true);
    expect(matchesChord(press('1', 'Digit1', 'ctrl'), 'Ctrl+`')).toBe(false);
  });

  it('a bracket with Shift, as the key reports it', () => {
    expect(matchesChord(press('}', 'BracketRight', 'cmd shift'), 'Cmd+Shift+]')).toBe(true);
    expect(matchesChord(press(']', 'BracketRight', 'cmd'), 'Cmd+Shift+]')).toBe(false);
  });

  it('+ with or without Shift', () => {
    expect(matchesChord(press('+', 'Equal', 'cmd shift'), 'Cmd+Plus')).toBe(true);
    expect(matchesChord(press('+', 'BracketRight', 'cmd'), 'Cmd+Plus')).toBe(true);
  });
});

describe('named keys', () => {
  it.each([
    ['Cmd+Alt+Down', press('ArrowDown', 'ArrowDown', 'cmd alt')],
    ['Alt+Left', press('ArrowLeft', 'ArrowLeft', 'alt')],
    ['Ctrl+Shift+Tab', press('Tab', 'Tab', 'ctrl shift')],
    ['Shift+F6', press('F6', 'F6', 'shift')],
    ['Escape', press('Escape', 'Escape')],
  ])('%s', (chord, event) => {
    expect(matchesChord(event, chord)).toBe(true);
    expect(matchesChord({ ...event, shiftKey: !event.shiftKey }, chord)).toBe(false);
  });
});

describe('what is no press at all', () => {
  it('a held key, and a key an input method is holding', () => {
    expect(matchesChord(press('t', 'KeyT', 'cmd', { repeat: true }), 'Cmd+T')).toBe(false);
    for (const held of [
      { isComposing: true },
      { nativeEvent: { isComposing: true } },
      { keyCode: 229 },
    ]) {
      expect(isComposing(press('Enter', 'Enter', '', held))).toBe(true);
      expect(matchesChord(press('Enter', 'Enter', '', held), 'Enter')).toBe(false);
    }
  });
});

describe('matches', () => {
  it('answers the keys of this system and surface, the extra ones too', () => {
    expect(matches(press('t', 'KeyT', 'cmd'), 'chat.new', 'mac', 'desktop')).toBe(true);
    expect(matches(press('O', 'KeyO', 'cmd shift'), 'chat.new', 'mac', 'desktop')).toBe(true);
    expect(matches(press('t', 'KeyT', 'cmd'), 'chat.new', 'mac', 'served')).toBe(false);
    expect(matches(press('t', 'KeyT', 'cmd'), 'chat.new', 'windows', 'desktop')).toBe(false);
    expect(matches(press('t', 'KeyT', 'ctrl'), 'chat.new', 'linux', 'desktop')).toBe(true);
    expect(matches(press('w', 'KeyW', 'ctrl'), 'tab.close', 'linux', 'served')).toBe(false);
  });
});
