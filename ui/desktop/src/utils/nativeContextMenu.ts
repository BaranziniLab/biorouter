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

/**
 * Whether a right click the page left unanswered opens this menu. A conversation and a preview
 * answer every click that is not in a field (`TranscriptSelectionMenu`, `QuotedTextSelection`),
 * and Chromium then sends the main process no `context-menu`. A frame is a page of its own,
 * though, written by a model or read from a file: only figures, documents and HTML files stand
 * in one, so a click one lets through is still not the system's to answer. Its fields are.
 */
export function opensSystemMenu({
  isEditable,
  frame,
}: {
  isEditable?: boolean;
  frame?: { parent: unknown } | null;
}): boolean {
  return !!isEditable || !frame?.parent;
}

/** The letters are the system's own: T for Cut, C for Copy, P for Paste. */
const EDIT_ITEMS: Record<EditMenuItem['role'], [label: string, letter: string]> = {
  cut: ['Cut', 'T'],
  copy: ['Copy', 'C'],
  paste: ['Paste', 'P'],
};

/**
 * Cut and Paste change text, so only an editable field offers them; selected
 * text anywhere else offers Copy alone.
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
