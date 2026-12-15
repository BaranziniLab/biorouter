/**
 * The side panel's user-facing strings (panel.md, copy rules in spec 1).
 *
 * Sentence case, "chat" not "conversation", no dashes as punctuation, the
 * typographic ellipsis. Tests import these rather than restating them, so a
 * wording change is one edit.
 */
export const PREVIEW_COPY = {
  // The tab strip and its actions.
  tabList: 'Side panel tabs',
  overflow: 'Show all tabs',
  currentTab: 'Current tab',
  closeTab: (title: string) => `Close ${title}`,
  close: 'Close',
  closePanel: 'Close side panel',
  moreActions: 'More actions',
  zoomControls: 'Preview zoom',
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  zoomViewport: 'Preview viewport',
  revealInFinder: 'Reveal in Finder',
  showInFolder: 'Show in folder',
  foldPreview: 'Fold the side panel to its tabs',
  unfoldPreview: 'Unfold the side panel',
  resizePanel: 'Resize side panel',
  retryUpdate: 'Retry update',
  retryUpdateHint: 'Could not read the update. The previous version is still shown.',

  // The preview bar.
  copied: 'Copied',
  copyFailed:
    'Biorouter could not write to the clipboard. Select the text and copy it with your keyboard.',
  copyFailedShort: 'Copy failed',
  viewLabel: 'View',
  preview: 'Preview',
  table: 'Table',
  raw: 'Raw',
  fit: 'Fit',
  actualSize: '1:1',
  rowsShown: (shown: number, total: number) =>
    `${shown.toLocaleString()} of ${total.toLocaleString()} rows`,
  rowsCapHint: (hidden: number) =>
    `${hidden.toLocaleString()} more row${hidden === 1 ? '' : 's'} are not shown. Switch to Raw for the full file.`,
  lineOutsideFile: 'The requested source line is outside this file.',
  lineTooLarge: 'Source-line highlighting is unavailable for this large file.',

  // Documents.
  sheet: (index: number) => `Sheet ${index}`,
  sheetPicker: 'Sheet',
  documentFormat: {
    pdf: 'PDF',
    docx: 'Word document',
    xlsx: 'Workbook',
    pptx: 'Presentation',
  },

  // Bodies.
  fileNotAvailable: 'File not available',
  imageUndecodable: 'This image could not be decoded. It may be truncated or corrupt.',
  binaryFallbackReason:
    'This file can’t be previewed here. Open it in the app your system uses for this file type.',
  openFile: 'Open the file',
  openHere: 'Open here',
  openInBrowser: 'Open in default browser',
  openInBrowserShort: 'Open in browser',
  pageUnavailable: 'This page can’t be opened here. Open it in your browser instead.',
  noMatchingFiles: 'No matching files',
  filterFiles: 'Filter files…',
  filterFolder: 'Filter folder files',
  notebookUnreadable: (reason: string) => `Could not preview this notebook: ${reason}`,

  // The panel's own tabs and its header button.
  panel: 'Side panel',
  newTab: 'New tab',
  showPanel: 'Show side panel',
  hidePanel: 'Hide side panel',
  filterTabs: 'Filter tabs',
  noMatchingTabs: 'No tabs match',
  hideFromAgent: 'Hide from the agent',
  showToAgent: 'Show to the agent',
  hiddenFromAgent: 'Hidden from the agent',

  // The bar's parts.
  controls: (name: string) => `${name} controls`,
  showFiles: 'Show files',
  hideFiles: 'Hide files',
  back: 'Back',
  forward: 'Forward',
  reload: 'Reload',
  stopLoading: 'Stop loading',
  selectArea: 'Select an area',
  cancelArea: 'Cancel selecting an area',
  update: 'Update',
  updateHint: 'The file changed',
  appUpdateHint: 'The application changed',

  // The location, and the list under it while it is edited.
  location: 'Location',
  editLocation: (full: string) => `Location: ${full}. Edit`,
  typeAddressOrPath: 'Type a web address or a path',
  typeAddress: 'Type a web address, or words to search for',
  typePath: 'Type the path of a file',
  couldNotOpenTyped: 'Biorouter could not open that. Check it and try again.',
  openAFile: 'Open a file…',
  openAFolder: 'Open a folder…',
  openAWebsite: 'Open a website',
  decisionsInChat: 'Decisions in this chat',
  fromThisChat: 'From this chat',
  pagesVisited: 'Pages you visited',
  bookmarks: 'Bookmarks',
  orDrop: 'Or drop a file, a folder or a link here',
  dropToOpen: 'Drop to open here',
  couldNotOpenDropped: (name: string) => `Could not open ${name}`,
  tryAgain: 'Try again.',
  // A path that could not be read. Choosing it in the system's own window is what grants it.
  couldNotOpenPath:
    'Biorouter could not open this. It may not exist, or it may be outside the folders this chat can read.',
  chooseIt: 'Choose it…',
  onlyOnDesktop: 'Folders and websites open in the Biorouter desktop app.',
} as const;
