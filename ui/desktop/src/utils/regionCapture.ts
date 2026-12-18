/**
 * A rectangle of a window as a picture (context.md 7): the checks and the compositor grab that
 * `capture-region` (a PNG file for the agent, or for a message) and `copy-region` (the clipboard,
 * no file) share, and `copy-image-file` (an image file the panel may read, to the clipboard).
 *
 * `capturePage` is a compositor grab, not a DOM walk: it sees inside the sandboxed `srcdoc` frame
 * of a preview and the native view of a page, which nothing in the renderer can reach.
 *
 * Electron is not imported here: the window, the image and the clipboard writer are handed in,
 * so the tests run without Electron and never touch the real clipboard.
 */

export type RegionRect = { x: number; y: number; width: number; height: number };

/** The most pixels on a side, and in all, that one grab may take. */
export const MAX_REGION_SIDE = 8192;
export const MAX_REGION_PIXELS = 32_000_000;

/** The parts of an Electron `NativeImage` used here. */
export interface RegionImage {
  isEmpty(): boolean;
  getSize(): { width: number; height: number };
}

/** The parts of a `BrowserWindow` used here. */
export interface CapturableWindow<I extends RegionImage> {
  getContentBounds(): { width: number; height: number };
  webContents: { capturePage(rect: RegionRect): Promise<I> };
}

function finite(values: unknown[]): values is number[] {
  return values.every((value) => typeof value === 'number' && Number.isFinite(value));
}

/**
 * The rectangle rounded to whole CSS pixels, or null when it is not one this window can give:
 * not four finite numbers, empty, larger than the limits, outside the window's content, or
 * outside the `containment` rectangle the caller named (the panel's own area).
 */
export function validateRegion(
  payload: unknown,
  contentBounds: { width: number; height: number }
): RegionRect | null {
  if (!payload || typeof payload !== 'object') return null;
  const p = payload as Record<string, unknown>;
  if (!finite([p.x, p.y, p.width, p.height])) return null;
  const width = Math.round(p.width as number);
  const height = Math.round(p.height as number);
  if (
    width <= 0 ||
    height <= 0 ||
    width > MAX_REGION_SIDE ||
    height > MAX_REGION_SIDE ||
    width * height > MAX_REGION_PIXELS
  ) {
    return null;
  }
  const x = Math.round(p.x as number);
  const y = Math.round(p.y as number);
  if (x < 0 || y < 0 || x + width > contentBounds.width || y + height > contentBounds.height) {
    return null;
  }
  if (p.containment !== undefined && p.containment !== null) {
    if (typeof p.containment !== 'object') return null;
    const c = p.containment as Record<string, unknown>;
    if (!finite([c.x, c.y, c.width, c.height])) return null;
    const cx = c.x as number;
    const cy = c.y as number;
    const cw = c.width as number;
    const ch = c.height as number;
    const left = Math.round(cx);
    const top = Math.round(cy);
    const right = Math.round(cx + cw);
    const bottom = Math.round(cy + ch);
    if (cw <= 0 || ch <= 0 || x < left || y < top || x + width > right || y + height > bottom) {
      return null;
    }
  }
  return { x, y, width, height };
}

/**
 * The rectangle as an image, or null when it is refused or comes back empty. A view hidden and
 * then navigated gives a zero-byte image and does NOT reject, so the empty case is checked.
 */
export async function captureValidatedRegion<I extends RegionImage>(
  window: CapturableWindow<I>,
  payload: unknown
): Promise<I | null> {
  const rect = validateRegion(payload, window.getContentBounds());
  if (!rect) return null;
  const image = await window.webContents.capturePage(rect);
  return image.isEmpty() ? null : image;
}

/** Copy a rectangle of the window to the clipboard as a picture. No file is written. */
export async function copyRegionToClipboard<I extends RegionImage>(
  window: CapturableWindow<I>,
  payload: unknown,
  writeImage: (image: I) => void
): Promise<boolean> {
  let image: I | null;
  try {
    image = await captureValidatedRegion(window, payload);
  } catch {
    return false;
  }
  if (!image) return false;
  writeImage(image);
  return true;
}

export interface CopyImageFileDeps<I extends RegionImage> {
  /** The file's bytes when it is a plain file no larger than `maxBytes`, else null. */
  readBounded(filePath: string, maxBytes: number): Promise<Buffer | null>;
  /** `nativeImage.createFromBuffer`. */
  createImage(bytes: Buffer): I;
  writeImage(image: I): void;
}

/**
 * Copy an image file to the clipboard as a picture. The caller has already decided the panel may
 * read the path; this reads at most `maxBytes` and answers false for a file larger than that, one
 * that is not an image the platform decodes, or one that cannot be read.
 */
export async function copyImageFileToClipboard<I extends RegionImage>(
  filePath: string,
  maxBytes: number,
  deps: CopyImageFileDeps<I>
): Promise<boolean> {
  let bytes: Buffer | null;
  try {
    bytes = await deps.readBounded(filePath, maxBytes);
  } catch {
    return false;
  }
  if (!bytes || bytes.length === 0) return false;
  let image: I;
  try {
    image = deps.createImage(bytes);
  } catch {
    return false;
  }
  if (image.isEmpty()) return false;
  deps.writeImage(image);
  return true;
}
