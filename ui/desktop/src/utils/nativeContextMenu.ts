import { nativeLabel } from '../shortcuts/format';
import { systemFromPlatform } from '../shortcuts/platform';

/** The parts of Electron's `ContextMenuParams` the edit items depend on. */
export interface EditMenuFacts {
  selectionText?: string;
  isEditable?: boolean;
}

/** One edit item of the window's own context menu, ready for `new MenuItem`. Its key is the
 * role's own, which Electron draws. */
export interface EditMenuItem {
  label: string;
  role: 'cut' | 'copy' | 'paste';
}

/** The letters are the system's own: T for Cut, C for Copy, P for Paste. */
const EDIT_ITEMS: Record<EditMenuItem['role'], [label: string, letter: string]> = {
  cut: ['Cut', 'T'],
  copy: ['Copy', 'C'],
  paste: ['Paste', 'P'],
};

/**
 * Cut and Paste change text, so only an editable field offers them; selected
 * text anywhere else offers Copy alone. A conversation never gets here: its own
 * menu (`TranscriptSelectionMenu`) prevents the event, and Chromium then sends
 * the main process no `context-menu`.
 */
export function editMenuItems(
  { selectionText, isEditable }: EditMenuFacts,
  system = systemFromPlatform(process.platform)
): EditMenuItem[] {
  const item = (role: EditMenuItem['role']): EditMenuItem => ({
    label: nativeLabel(...EDIT_ITEMS[role], system),
    role,
  });
  return [
    ...(selectionText && isEditable ? [item('cut')] : []),
    ...(selectionText ? [item('copy')] : []),
    ...(isEditable ? [item('paste')] : []),
  ];
}
