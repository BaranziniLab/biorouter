import { shortcutAria, shortcutText } from './format';
import { shortcutSurface, shortcutSystem } from './platform';
import { shortcut, type CommandId } from './registry';

/**
 * A command's key where the person is, for a control that does the same thing: in its tooltip, and
 * in `aria-keyshortcuts` for a screen reader. Nothing when the key is not answered here.
 */

/** `⌘B` or `Ctrl+B`. Undefined leaves the hint out. */
export const keyHint = (id: CommandId): string | undefined =>
  shortcutText(shortcut(id), shortcutSystem(), shortcutSurface()) ?? undefined;

/** `Meta+B` or `Control+B`. Undefined leaves the attribute out. */
export const keyAria = (id: CommandId): string | undefined =>
  shortcutAria(shortcut(id), shortcutSystem(), shortcutSurface());

/** The control's name with its key after it, as every tooltip writes them: `Close terminal · ⌃\``. */
export function withKeyHint(label: string, id: CommandId): string {
  const key = keyHint(id);
  return key ? `${label} · ${key}` : label;
}
