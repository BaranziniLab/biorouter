import { describe, expect, it } from 'vitest';

import { chordOfAccelerator, clipboardKeyText, typesCharacters } from './systemKeys';

describe('the keys that are the system’s', () => {
  it('writes copy and paste as each system does', () => {
    expect(clipboardKeyText('C', 'mac')).toBe('⌘C');
    expect(clipboardKeyText('V', 'windows')).toBe('Ctrl+V');
    expect(clipboardKeyText('C', 'linux')).toBe('Ctrl+C');
  });

  it.each([
    'CommandOrControl+Alt+Shift+D',
    'Ctrl+Alt+E',
    'ctrl + alt + 2',
    'Alt+Control+q',
    'CmdOrCtrl+Option+A',
  ])('%s types a character off the Mac', (typed) => {
    expect(typesCharacters(typed, 'windows')).toBe(true);
    expect(typesCharacters(typed, 'linux')).toBe(true);
    expect(typesCharacters(typed, 'mac')).toBe(false);
  });

  it.each(['Ctrl+Shift+F9', 'Ctrl+Alt+F9', 'Alt+D', 'Ctrl+Shift+D', 'Ctrl+Alt', ''])(
    '"%s" types none',
    (typed) => expect(typesCharacters(typed, 'windows')).toBe(false)
  );

  it.each([
    ['CommandOrControl+Alt+Shift+D', 'Cmd+Alt+Shift+D', 'Ctrl+Alt+Shift+D'],
    ['shift + ctrl + f9', 'Ctrl+Shift+F9', 'Ctrl+Shift+F9'],
    ['Option+Space', 'Alt+Space', 'Alt+Space'],
    ['F8', null, null],
    ['Super+D', null, null],
    ['Cmd+', null, null],
  ])('reads "%s" as the list writes it', (typed, mac, windows) => {
    expect(chordOfAccelerator(typed, 'mac')).toBe(mac);
    expect(chordOfAccelerator(typed, 'windows')).toBe(windows);
  });
});
