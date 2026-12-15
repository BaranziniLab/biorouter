import type { ThemeFamily } from '../../contexts/ThemeContext';
import { stripHiddenCharacters } from '../../utils/untrustedText';
import { withFigureInView } from './copyArtifact';
import { buildFrameDocument, prepareFrameHtml } from './frameDocument';
import { FIGURE_FILE_WAIT_MS, figureFile, registerFrame } from './frameMessages';
import type { QuickLook } from './quickLooks';

/**
 * Saving a figure as a file (artifacts.md 3.7, hover.md 4.7): ask, wait, check, name, write.
 *
 * A saved figure is the one for a paper, whatever the app looks like now. The same document is
 * drawn once more where nobody sees it: light, as wide as a page, at the plain text size, with the
 * looks the person picked under it, no zoom and no held series. The frame that draws it is trusted
 * no more than any other (`trustedFigureFile` reads what comes back), and it names neither the file
 * nor the place.
 */

export type PictureKind = 'svg' | 'png';

/** The plot's width in the saved picture, and the 8px the document keeps free at its rim. */
const PAGE_WIDTH = 760;
const RIM = 8;

/** The title without what a file system refuses. */
export function pictureFileName(title: string, kind: PictureKind): string {
  const name = stripHiddenCharacters(title)
    .replace(/[\\/:*?"<>|]/g, ' ')
    .replace(/\s+/g, ' ')
    .replace(/^[.\s]+|[.\s]+$/g, '')
    .slice(0, 120)
    .trim();
  return `${name || 'Figure'}.${kind}`;
}

const PER_METER = 11_811; // 300 dots per inch
const HEADER = 33; // a PNG's signature and its first block, which the size goes after

/**
 * A canvas writes no print size into a PNG. One block after the header says 300 dots per inch, so
 * a page places a 2,161px picture at 183 mm.
 */
export function pngAt300Dpi(dataUrl: string): Blob {
  const raw = Uint8Array.from(atob(dataUrl.slice(dataUrl.indexOf(',') + 1)), (c) =>
    c.charCodeAt(0)
  );
  const block = new DataView(new ArrayBuffer(21));
  block.setUint32(0, 9);
  for (const [i, letter] of [...'pHYs'].entries()) block.setUint8(4 + i, letter.charCodeAt(0));
  block.setUint32(8, PER_METER);
  block.setUint32(12, PER_METER);
  block.setUint8(16, 1);
  let crc = ~0;
  for (let i = 4; i < 17; i++) {
    crc ^= block.getUint8(i);
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  block.setUint32(17, ~crc >>> 0);
  return new Blob([raw.slice(0, HEADER), block.buffer, raw.slice(HEADER)], { type: 'image/png' });
}

/** Draws the figure once more, unseen, and asks it for the file. Gone after eight seconds at most. */
export async function drawnForPaper({
  artifactKey,
  html,
  family,
  quick,
  kind,
}: {
  artifactKey: string;
  html: string;
  family: ThemeFamily;
  quick?: readonly QuickLook[];
  kind: PictureKind;
}): Promise<string | null> {
  const prepared = await prepareFrameHtml(artifactKey, html);
  const { srcDoc } = buildFrameDocument({
    html: prepared,
    host: { mode: 'light', family, scale: 1, quick, place: 'chat', hideTitle: true },
  });
  const frame = document.createElement('iframe');
  frame.name = 'biorouter-artifact-preview';
  frame.setAttribute('sandbox', 'allow-scripts allow-downloads');
  frame.setAttribute('scrolling', 'no');
  frame.setAttribute('aria-hidden', 'true');
  frame.dataset.savingFigure = '';
  frame.tabIndex = -1;
  // Inside the window and clear as glass: a frame out of the window's reach is not drawn at all.
  frame.style.cssText =
    `position:fixed;inset:0 auto auto 0;width:${PAGE_WIDTH + 2 * RIM}px;height:700px;border:0;` +
    'opacity:0;pointer-events:none;z-index:-1;color-scheme:light';
  frame.srcdoc = srcDoc;
  return new Promise((resolve) => {
    let forget = () => {};
    let over = false;
    const done = (data: string | null) => {
      if (over) return;
      over = true;
      window.clearTimeout(timer);
      forget();
      frame.remove();
      resolve(data);
    };
    const timer = window.setTimeout(() => done(null), FIGURE_FILE_WAIT_MS);
    let asked = false;
    document.body.append(frame);
    forget = registerFrame(frame, {
      place: 'chat',
      review: false,
      title: '',
      onError: () => done(null),
      // Its first word is that it is drawn.
      onFigureState: (state) => {
        if (asked) return;
        asked = true;
        if (!state.can.includes(kind)) done(null);
        else void figureFile(frame, kind).then(done);
      },
    });
  });
}

/** What is on screen, at the screen's own resolution: for a page that cannot draw its own file. */
export async function capturedPicture(body: HTMLElement): Promise<Blob | null> {
  const { captureRegion, readTempImageAsBase64, deleteTempFile } = window.electron ?? {};
  if (!captureRegion || !readTempImageAsBase64) return null;
  const shot = await withFigureInView(body, (box) => captureRegion({ ...box, label: 'figure' }));
  if (!shot) return null;
  try {
    const { data, mimeType } = await readTempImageAsBase64(shot.path);
    return new Blob([Uint8Array.from(atob(data), (c) => c.charCodeAt(0))], { type: mimeType });
  } finally {
    deleteTempFile?.(shot.path);
  }
}

/** Hands the file to the app's own download, which asks where it goes. */
export function writePicture(file: Blob, name: string) {
  const url = URL.createObjectURL(file);
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.hidden = true;
  document.body.append(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

/** Whether this window can save pictures at all. A browser page cannot. */
export const canSavePictures = () => typeof window.electron?.captureRegion === 'function';

export async function saveFigure({
  artifactKey,
  html,
  title,
  family,
  quick,
  kind,
  draws,
  body,
}: {
  artifactKey: string;
  html: string;
  title: string;
  family: ThemeFamily;
  /** The looks the person picked under it. */
  quick?: readonly QuickLook[];
  kind: PictureKind;
  /** The figure said that it can draw this kind of file itself. */
  draws: boolean;
  body: HTMLElement;
}): Promise<boolean> {
  try {
    let file: Blob | null = null;
    if (draws) {
      const data = await drawnForPaper({ artifactKey, html, family, quick, kind });
      if (data)
        file = kind === 'png' ? pngAt300Dpi(data) : new Blob([data], { type: 'image/svg+xml' });
    } else if (kind === 'png') {
      return savePicture(body, title);
    }
    if (!file) return false;
    writePicture(file, pictureFileName(title, kind));
    return true;
  } catch {
    return false;
  }
}

/** A chart the app draws itself is saved as it is on screen. */
export async function savePicture(body: HTMLElement, title: string): Promise<boolean> {
  try {
    const file = await capturedPicture(body);
    if (file) writePicture(file, pictureFileName(title, 'png'));
    return !!file;
  } catch {
    return false;
  }
}
