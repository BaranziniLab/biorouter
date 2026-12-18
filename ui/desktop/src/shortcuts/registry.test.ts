import { describe, expect, it } from 'vitest';

import { allChordsFor, canonicalChord, parseChord } from './format';
import {
  COMMANDS,
  SHORTCUT_GROUPS,
  shortcut,
  type ShortcutCommand,
  type ShortcutSurface,
  type ShortcutSystem,
} from './registry';
import { reservedReason, type ReservedPlace } from './reserved';

const SYSTEMS: readonly ShortcutSystem[] = ['mac', 'windows', 'linux'];
const PLACES: readonly (readonly [ShortcutSystem, ShortcutSurface, ReservedPlace])[] = [
  ['mac', 'desktop', 'mac'],
  ['windows', 'desktop', 'windows'],
  ['linux', 'desktop', 'linux'],
  ['mac', 'served', 'servedMac'],
  ['linux', 'served', 'servedOther'],
];

/** Whether one press would run both. Each has its own context, or one says it gives way. */
function clash(a: ShortcutCommand, b: ShortcutCommand): boolean {
  if (a.when && b.when && a.when !== b.when) return false;
  return !a.insteadOf?.includes(b.id) && !b.insteadOf?.includes(a.id);
}

describe('the list', () => {
  it('names each command once', () => {
    const ids = COMMANDS.map(({ id }) => id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const when of [undefined, 'terminal'] as const) {
      const labels = COMMANDS.filter((command) =>
        when ? command.when === when : command.when !== 'terminal'
      ).map(({ label }) => label);
      expect(new Set(labels).size, `labels, ${when ?? 'the app'}`).toBe(labels.length);
    }
  });

  it('puts each command in a group the list draws', () => {
    const groups = new Set(SHORTCUT_GROUPS.map(({ id }) => id));
    expect(COMMANDS.filter(({ group }) => !groups.has(group))).toEqual([]);
  });

  it('writes labels in sentence case and without an em dash', () => {
    for (const { id, label, menuLabel } of COMMANDS) {
      expect(label, id).toMatch(/^[A-Z][^—]*[^.—]$/);
      expect(menuLabel ?? '', id).not.toContain('—');
    }
  });

  it('gives every listed command a key, or one to suggest', () => {
    const without = COMMANDS.filter(
      (command) =>
        command.listed && !command.suggested && SYSTEMS.every((system) => !command.keys[system])
    );
    expect(without.map(({ id }) => id)).toEqual([]);
  });

  it('names a menu item for every command the menu owns', () => {
    const without = COMMANDS.filter(({ owner, menuLabel }) => owner === 'menu' && !menuLabel);
    expect(without.map(({ id }) => id)).toEqual([]);
  });
});

describe('a key', () => {
  const every = COMMANDS.flatMap((command) =>
    PLACES.flatMap(([system, surface, place]) =>
      allChordsFor(command, system, surface).map((chord) => ({ command, system, place, chord }))
    )
  );

  it('is written in one order, so two spellings of one key are seen as one', () => {
    for (const { command, chord } of every) expect(chord, command.id).toBe(canonicalChord(chord));
  });

  it('runs one command in each context', () => {
    const clashes: string[] = [];
    for (const [system, surface, place] of PLACES) {
      const seen = new Map<string, ShortcutCommand[]>();
      for (const command of COMMANDS) {
        for (const chord of allChordsFor(command, system, surface)) {
          const others = seen.get(chord) ?? [];
          for (const other of others) {
            if (clash(command, other)) {
              clashes.push(`${chord} on ${place}: ${other.id} and ${command.id}`);
            }
          }
          seen.set(chord, [...others, command]);
        }
      }
    }
    expect(clashes).toEqual([]);
  });

  it('is not one that stays free', () => {
    const taken = every.flatMap(({ command, place, chord }) => {
      const reason =
        reservedReason(chord, place) ??
        // The app never takes these from a shell on Windows and Linux.
        (command.when === 'terminal' || place === 'mac' ? null : reservedReason(chord, 'terminal'));
      return reason ? [`${command.id} ${chord} on ${place}: ${reason}`] : [];
    });
    expect(taken).toEqual([]);
  });

  it('never has Ctrl and Alt together off macOS, nor Command', () => {
    for (const { command, system, chord } of every) {
      if (system === 'mac') continue;
      const { modifiers } = parseChord(chord);
      expect(modifiers, command.id).not.toContain('Cmd');
      expect(modifiers.includes('Ctrl') && modifiers.includes('Alt'), command.id).toBe(false);
    }
  });

  it('the one suggested for Dictate to clipboard is free too', () => {
    const { suggested } = shortcut('dictate.clipboard');
    expect(suggested).toBeDefined();
    for (const system of SYSTEMS) {
      const chord = suggested![system];
      expect(chord).toBe(canonicalChord(chord));
      expect(reservedReason(chord, system)).toBeNull();
      if (system !== 'mac') expect(parseChord(chord).modifiers).not.toContain('Alt');
      const others = COMMANDS.filter((command) =>
        allChordsFor(command, system, 'desktop').includes(chord)
      );
      expect(others.map(({ id }) => id)).toEqual([]);
    }
  });
});

describe('while the terminal has focus, off macOS', () => {
  it('a command that becomes the terminal’s own has the same key, and that one gives way to it', () => {
    for (const command of COMMANDS) {
      if (command.inTerminal === 'shell' || command.inTerminal === 'app') continue;
      const own = shortcut(command.inTerminal);
      if (command.when === 'terminal') {
        expect(own.id).toBe(command.id);
        continue;
      }
      expect(own.insteadOf, command.id).toContain(command.id);
      expect(own.keys.windows).toBe(command.keys.windows);
    }
  });

  it('the shell keeps the keys of a command line', () => {
    // Ctrl with B, F, G, K, L, N, O, R, T, U or W edits or searches a line in bash and zsh.
    const kept = new Set('BFGKLNORTUW'.split('').map((letter) => `Ctrl+${letter}`));
    const takes = COMMANDS.filter(
      (command) =>
        command.when !== 'terminal' &&
        command.inTerminal !== 'shell' &&
        kept.has(command.keys.windows ?? '')
    );
    expect(takes.map(({ id }) => id)).toEqual([]);
  });
});

it('gives a command by its id', () => {
  expect(shortcut('tab.reopen').keys).toEqual({
    mac: 'Cmd+Shift+T',
    windows: 'Ctrl+Shift+T',
    linux: 'Ctrl+Shift+T',
  });
});
