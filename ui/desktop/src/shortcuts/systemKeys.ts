import { canonicalChord, chordText } from './format';
import type { ShortcutSystem } from './registry';

/**
 * Keys that are the system's and not a command of Biorouter's, where a sentence names them. The
 * main process reads this file too.
 */

/** Copy (C) or paste (V) as the system writes it, for a message about the clipboard. */
export function clipboardKeyText(letter: 'C' | 'V', system: ShortcutSystem): string {
  return chordText(`${system === 'mac' ? 'Cmd' : 'Ctrl'}+${letter}`, system);
}

/** Shown beside a key the person typed that `typesCharacters`. The key is still saved. */
export const TYPES_CHARACTERS =
  'Ctrl+Alt types characters on some keyboards. Ctrl+Shift with a key is safer.';

const CONTROL = ['ctrl', 'control', 'cmdorctrl', 'commandorcontrol'];

/**
 * Whether a key combination the person typed, in Electron's words, also types a character: Ctrl
 * and Alt with a letter or a number, off the Mac, where AltGr is Ctrl and Alt together.
 */
export function typesCharacters(accelerator: string, system: ShortcutSystem): boolean {
  if (system === 'mac') return false;
  const parts = accelerator.split('+').map((part) => part.trim().toLowerCase());
  const alt = parts.includes('alt') || parts.includes('option');
  const control = parts.some((part) => CONTROL.includes(part));
  return control && alt && /^[a-z0-9]$/.test(parts[parts.length - 1]);
}

const MODIFIERS: Readonly<Record<string, 'Cmd' | 'Ctrl' | 'Alt' | 'Shift'>> = {
  cmd: 'Cmd',
  command: 'Cmd',
  ctrl: 'Ctrl',
  control: 'Ctrl',
  alt: 'Alt',
  option: 'Alt',
  shift: 'Shift',
};

/**
 * A key combination the person typed, in Electron's words, as the registry writes one, so it is
 * drawn like every other key. Null for one the registry has no words for, such as the Windows key.
 */
export function chordOfAccelerator(accelerator: string, system: ShortcutSystem): string | null {
  const parts = accelerator.split('+').map((part) => part.trim());
  const key = parts.pop();
  if (!key || parts.length === 0) return null;
  const modifiers = parts.map((part) => {
    const name = part.toLowerCase();
    if (name === 'cmdorctrl' || name === 'commandorcontrol') {
      return system === 'mac' ? 'Cmd' : 'Ctrl';
    }
    return MODIFIERS[name];
  });
  if (modifiers.some((modifier) => !modifier)) return null;
  return canonicalChord([...modifiers, key[0].toUpperCase() + key.slice(1)].join('+'));
}
