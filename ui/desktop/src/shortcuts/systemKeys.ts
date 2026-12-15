import { chordText } from './format';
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
