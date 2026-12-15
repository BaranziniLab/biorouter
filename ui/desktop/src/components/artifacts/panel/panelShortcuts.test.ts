import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { panelKeyAction } from './panelShortcuts';

/** The panel's own keys on both kinds of computer (shortcuts.md 1.4, panel.md 11). */

const press = (
  key: string,
  mods: Partial<Record<'meta' | 'ctrl' | 'alt' | 'shift', boolean>> = {}
) =>
  new KeyboardEvent('keydown', {
    key,
    code: /^\d$/.test(key) ? `Digit${key}` : /^[a-z]$/i.test(key) ? `Key${key.toUpperCase()}` : key,
    metaKey: mods.meta ?? false,
    ctrlKey: mods.ctrl ?? false,
    altKey: mods.alt ?? false,
    shiftKey: mods.shift ?? false,
  });

const on = (platform: 'darwin' | 'linux') =>
  Object.defineProperty(window, 'electron', { configurable: true, value: { platform } });

const button = document.createElement('button');
const input = document.createElement('input');

afterEach(() => Reflect.deleteProperty(window, 'electron'));

describe('on a Mac', () => {
  beforeEach(() => on('darwin'));

  it.each([
    ['⌘L', press('l', { meta: true }), { do: 'location' }],
    ['⌘1', press('1', { meta: true }), { do: 'tab', place: 1 }],
    ['⌘8', press('8', { meta: true }), { do: 'tab', place: 8 }],
    ['⌘9', press('9', { meta: true }), { do: 'tab', place: 'last' }],
    ['⌃Tab', press('Tab', { ctrl: true }), { do: 'cycle', offset: 1 }],
    ['⌃⇧Tab', press('Tab', { ctrl: true, shift: true }), { do: 'cycle', offset: -1 }],
    ['⌘[', press('[', { meta: true }), { do: 'back' }],
    ['⌘]', press(']', { meta: true }), { do: 'forward' }],
  ])('%s', (_name, event, action) => {
    expect(panelKeyAction(event, button)).toEqual(action);
  });

  it('leaves every other key to the window', () => {
    for (const event of [
      press('l'),
      press('l', { ctrl: true }),
      press('1'),
      press('w', { meta: true }),
      press('Tab'),
    ]) {
      expect(panelKeyAction(event, button)).toBeNull();
    }
  });

  it('⌘Left and ⌘Right move the caret in a field, and go nowhere there', () => {
    const left = press('ArrowLeft', { meta: true });
    expect(panelKeyAction(left, button)).toEqual({ do: 'back' });
    expect(panelKeyAction(left, input)).toBeNull();
    expect(panelKeyAction(press('[', { meta: true }), input)).toEqual({ do: 'back' });
  });
});

describe('on Windows and Linux', () => {
  beforeEach(() => on('linux'));

  it.each([
    ['Ctrl+L', press('l', { ctrl: true }), { do: 'location' }],
    ['Ctrl+1', press('1', { ctrl: true }), { do: 'tab', place: 1 }],
    ['Alt+Left', press('ArrowLeft', { alt: true }), { do: 'back' }],
    ['Alt+Right', press('ArrowRight', { alt: true }), { do: 'forward' }],
  ])('%s', (_name, event, action) => {
    expect(panelKeyAction(event, button)).toEqual(action);
  });
});
