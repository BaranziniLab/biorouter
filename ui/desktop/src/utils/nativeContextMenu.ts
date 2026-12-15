/** The parts of Electron's `ContextMenuParams` the edit items depend on. */
export interface EditMenuFacts {
  selectionText?: string;
  isEditable?: boolean;
}

/** One edit item of the window's own context menu, ready for `new MenuItem`. */
export interface EditMenuItem {
  label: string;
  accelerator: string;
  role: 'cut' | 'copy' | 'paste';
}

const CUT: EditMenuItem = { label: 'Cut', accelerator: 'CmdOrCtrl+X', role: 'cut' };
const COPY: EditMenuItem = { label: 'Copy', accelerator: 'CmdOrCtrl+C', role: 'copy' };
const PASTE: EditMenuItem = { label: 'Paste', accelerator: 'CmdOrCtrl+V', role: 'paste' };

/**
 * Cut and Paste change text, so only an editable field offers them; selected
 * text anywhere else offers Copy alone. A conversation never gets here: its own
 * menu (`TranscriptSelectionMenu`) prevents the event, and Chromium then sends
 * the main process no `context-menu`.
 */
export function editMenuItems({ selectionText, isEditable }: EditMenuFacts): EditMenuItem[] {
  return [
    ...(selectionText && isEditable ? [CUT] : []),
    ...(selectionText ? [COPY] : []),
    ...(isEditable ? [PASTE] : []),
  ];
}
