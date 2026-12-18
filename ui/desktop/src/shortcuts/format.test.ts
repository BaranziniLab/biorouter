import { describe, expect, it } from 'vitest';

import {
  allChordsFor,
  canonicalChord,
  chordAria,
  chordFor,
  chordText,
  chordWords,
  nativeLabel,
  parseChord,
  shortcutAccelerator,
  shortcutAria,
  shortcutText,
} from './format';
import { MENU_KEYS } from './menuKeys';
import { shortcut } from './registry';

describe('a chord', () => {
  it('is taken apart, and put back in one order', () => {
    expect(parseChord('Cmd+Alt+B')).toEqual({ modifiers: ['Cmd', 'Alt'], key: 'B' });
    expect(canonicalChord('Shift+Cmd+T')).toBe('Cmd+Shift+T');
    expect(canonicalChord('F2')).toBe('F2');
  });

  it.each(['', 'Cmd+', 'Command+T', 'Cmd+Cmd+T'])('refuses %j', (chord) => {
    expect(() => parseChord(chord)).toThrow(/is not a chord/);
  });

  // Apple's order on a Mac, and words elsewhere.
  it.each([
    ['Cmd+T', '⌘T', 'Cmd+T', 'Meta+T'],
    ['Cmd+Shift+T', '⇧⌘T', 'Shift+Cmd+T', 'Meta+Shift+T'],
    ['Cmd+Alt+B', '⌥⌘B', 'Option+Cmd+B', 'Meta+Alt+B'],
    ['Cmd+Alt+Shift+G', '⌥⇧⌘G', 'Option+Shift+Cmd+G', 'Meta+Alt+Shift+G'],
    ['Cmd+Ctrl+F', '⌃⌘F', 'Ctrl+Cmd+F', 'Meta+Control+F'],
    ['Ctrl+Shift+Tab', '⌃⇧Tab', 'Ctrl+Shift+Tab', 'Control+Shift+Tab'],
    ['Cmd+Plus', '⌘+', 'Cmd++', 'Meta+Plus'],
    ['Escape', 'Esc', 'Esc', 'Escape'],
    ['Cmd+Up', '⌘Up', 'Cmd+Up', 'Meta+ArrowUp'],
  ])('%s on macOS', (chord, text, words, aria) => {
    expect(chordText(chord, 'mac')).toBe(text);
    expect(chordWords(chord, 'mac')).toBe(words);
    expect(chordAria(chord)).toBe(aria);
  });

  it.each([
    ['Ctrl+Shift+T', 'Ctrl+Shift+T'],
    ['Alt+Left', 'Alt+Left'],
    ['Ctrl+PageDown', 'Ctrl+Page Down'],
    ['F6', 'F6'],
  ])('%s on Windows and Linux', (chord, text) => {
    expect(chordText(chord, 'windows')).toBe(text);
    expect(chordText(chord, 'linux')).toBe(text);
  });
});

describe('a command', () => {
  it('has the key of the system, or the browser’s one when served', () => {
    const newChat = shortcut('chat.new');
    expect(chordFor(newChat, 'mac', 'desktop')).toBe('Cmd+T');
    expect(chordFor(newChat, 'windows', 'desktop')).toBe('Ctrl+T');
    expect(chordFor(newChat, 'mac', 'served')).toBe('Cmd+Shift+O');
    expect(chordFor(newChat, 'linux', 'served')).toBe('Ctrl+Shift+O');
    expect(allChordsFor(newChat, 'mac', 'desktop')).toEqual(['Cmd+T', 'Cmd+Shift+O']);
    expect(allChordsFor(newChat, 'mac', 'served')).toEqual(['Cmd+Shift+O']);
  });

  it('shows nothing where it has no key', () => {
    const close = shortcut('tab.close');
    expect(shortcutText(close, 'mac', 'desktop')).toBe('⌘W');
    expect(shortcutText(close, 'mac', 'served')).toBeNull();
    expect(shortcutAria(close, 'linux', 'desktop')).toBe('Control+W');
    expect(shortcutAria(close, 'linux', 'served')).toBeUndefined();
  });

  it('gives Electron the chord as the registry writes it', () => {
    expect(shortcutAccelerator(shortcut('view.zoomIn'), 'mac')).toBe('Cmd+Plus');
    expect(shortcutAccelerator(shortcut('go.back'), 'windows')).toBe('Alt+Left');
    expect(shortcutAccelerator(shortcut('window.front'), 'linux')).toBeUndefined();
  });
});

describe('nativeLabel', () => {
  it('underlines the letter at the start of a word, else where it first appears', () => {
    expect(nativeLabel('Copy', MENU_KEYS.copy, 'windows')).toBe('&Copy');
    expect(nativeLabel('Cut', 'T', 'linux')).toBe('Cu&t');
    expect(nativeLabel('Export to file', 'F', 'windows')).toBe('Export to &file');
  });

  it('leaves macOS, a missing letter and a suggestion alone, and doubles an &', () => {
    expect(nativeLabel('Copy', 'C', 'mac')).toBe('Copy');
    expect(nativeLabel('Look up', 'Z', 'windows')).toBe('Look up');
    expect(nativeLabel('R&D', null, 'windows')).toBe('R&&D');
    expect(nativeLabel('R&D', null, 'mac')).toBe('R&D');
    expect(nativeLabel('Copy R&D', 'C', 'windows')).toBe('&Copy R&&D');
  });
});
