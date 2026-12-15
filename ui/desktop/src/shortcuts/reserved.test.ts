import { describe, expect, it } from 'vitest';

import { canonicalChord } from './format';
import { reservedReason, type ReservedPlace } from './reserved';

describe('the keys that stay free', () => {
  it.each<[string, ReservedPlace]>([
    ['Ctrl+Alt+G', 'windows'],
    ['Ctrl+Alt+Shift+D', 'linux'],
    ['Ctrl+Shift+U', 'linux'],
    ['Alt+F', 'windows'],
    ['Ctrl+Shift+C', 'terminal'],
    ['Cmd+H', 'mac'],
    ['Cmd+Z', 'servedMac'],
    ['Cmd+Shift+4', 'mac'],
    ['Cmd+T', 'servedMac'],
    ['Ctrl+W', 'servedOther'],
    ['Ctrl+1', 'servedOther'],
  ])('%s on %s', (chord, place) => {
    expect(chord).toBe(canonicalChord(chord));
    expect(reservedReason(chord, place)).toMatch(/\w/);
  });

  it.each<[string, ReservedPlace]>([
    ['Cmd+T', 'mac'],
    ['Alt+1', 'windows'],
    ['Cmd+Alt+G', 'mac'],
    // Web apps take these from a browser.
    ['Ctrl+F', 'servedOther'],
    ['Cmd+K', 'servedMac'],
  ])('%s is free on %s', (chord, place) => {
    expect(reservedReason(chord, place)).toBeNull();
  });
});
