/** What the viewers say that `copy.ts` (the shell's file in step 3) does not have yet. */
export const VIEWER_COPY = {
  copyText: 'Copy text',
  copyPicture: 'Copy picture',
  copyPath: 'Copy path',
  couldNotCopyPath: 'Could not copy the path',
  openInDefaultApp: 'Open in its default app',
  openInBrowser: 'Open in browser',
  couldNotOpenInBrowser: 'Could not open this in your browser',
  tryAgain: 'Try again.',
  actualSize: (percent: number) => `Actual size (${percent}%)`,
  fitWidth: (percent: number) => `Fit width (${percent}%)`,
  couldNotCopyPicture: 'Could not copy this picture',
  askAboutPicture: 'Ask about the picture',
  couldNotAskPicture: 'Could not attach this picture',
  page: (page: number, count: number) => `Page ${page} of ${count}`,
  slide: (slide: number, count: number) => `Slide ${slide} of ${count}`,
} as const;
