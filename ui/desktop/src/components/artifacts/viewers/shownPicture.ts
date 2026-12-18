import { sendArtifactAnnotation } from '../../../utils/annotationChannel';

/**
 * A picture a viewer shows, given to the chat or to the clipboard whole (panel.md 22).
 *
 * The bytes come from the `<img>` on screen, so a TIFF, which no other part of the app can read,
 * goes out as the picture that was decoded here.
 */

/** A model sees no more than this; a larger picture is only a larger message. */
const ASK_MAX_SIDE = 2048;
/** The longest side a copy is drawn at: past it a canvas can fail, and the copy with it. */
const COPY_MAX_SIDE = 8192;
/** What the main process takes as a pasted image (`save-data-url-to-temp`): 3 MB of bytes. */
const ASK_MAX_CHARS = 4 * 1024 * 1024;

function sizeOf(image: HTMLImageElement) {
  // An SVG can have no size of its own; what it is drawn at is then its size.
  return {
    width: image.naturalWidth || image.clientWidth,
    height: image.naturalHeight || image.clientHeight,
  };
}

function draw(image: HTMLImageElement, maxSide: number, ground?: string): HTMLCanvasElement | null {
  const { width, height } = sizeOf(image);
  if (width <= 0 || height <= 0) return null;
  const scale = Math.min(1, maxSide / Math.max(width, height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const context = canvas.getContext('2d');
  if (!context) return null;
  if (ground) {
    context.fillStyle = ground;
    context.fillRect(0, 0, canvas.width, canvas.height);
  }
  context.drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas;
}

/** Attaches the whole picture to the chat's composer. False when it could not be taken. */
export async function askAboutPicture(
  image: HTMLImageElement,
  source: {
    sessionId: string;
    title: string;
    /** The file it is, or the address it was loaded from. A picture in a tool's output has none. */
    path?: string;
    revision?: string;
    /** It came from a website. */
    untrusted?: boolean;
    inConversation?: boolean;
  }
): Promise<boolean> {
  let dataUrl = draw(image, ASK_MAX_SIDE)?.toDataURL('image/png');
  // A photograph is far larger as a PNG. JPEG has no transparency, so it gets a white ground.
  if (dataUrl && dataUrl.length > ASK_MAX_CHARS) {
    dataUrl = draw(image, ASK_MAX_SIDE, '#ffffff')?.toDataURL('image/jpeg', 0.9);
  }
  if (!dataUrl) return false;
  const saved = await window.electron?.saveDataUrlToTemp(dataUrl, `picture-${Date.now()}`);
  if (!saved?.filePath) return false;
  const { width, height } = sizeOf(image);
  sendArtifactAnnotation({
    sessionId: source.sessionId,
    imagePath: saved.filePath,
    sourceTitle: source.title,
    sourceLocator: source.path,
    sourceRevision: source.revision,
    sourceTrust: source.untrusted ? 'untrusted_external' : 'local',
    region: { x: 0, y: 0, width, height, surfaceWidth: width, surfaceHeight: height },
    width,
    height,
    whole: true,
    inConversation: source.inConversation,
  });
  return true;
}

const writePng = (png: Promise<Blob>) =>
  navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);

/**
 * Copies the picture itself. The desktop reads the file again, so nothing is lost; what it cannot
 * read (it decodes PNG and JPEG), and every picture in `biorouter serve`, is copied as it is shown.
 */
export async function copyPicture(
  path: string | undefined,
  image: HTMLImageElement | null,
  write: (png: Promise<Blob>) => Promise<void> = writePng
): Promise<boolean> {
  try {
    if (path && (await window.electron?.copyImageFile?.(path)) === true) return true;
    const canvas = image && draw(image, COPY_MAX_SIDE);
    if (!canvas) return false;
    await write(
      new Promise((resolve, reject) =>
        canvas.toBlob(
          (blob) => (blob ? resolve(blob) : reject(new Error('no picture'))),
          'image/png'
        )
      )
    );
    return true;
  } catch {
    return false;
  }
}
