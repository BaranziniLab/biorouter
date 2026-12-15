import { THEME_FAMILIES, type ThemeFamily } from '../../../contexts/ThemeContext';
import { currentFontSize, FONT_SIZE_SCALE } from '../../../hooks/useFontSize';
import type { PanelCopyDoc } from '../../../preload';
import { createPdfWorker } from '../../../utils/pdfCompat';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { imageSourceForPreview, sandboxedSurface } from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import { buildFrameDocument, prepareFrameHtml, type FrameLook } from '../frameDocument';
import { sandboxFontBody, sandboxFontStyles } from '../previewFonts';
import { safeTiffDimensions } from '../viewers/ImageFile';
import { xlsxSheetNames } from '../xlsxSheetNames';
import { resolveArtifact, type ArtifactIndexLike } from './artifactBodies';
import { loadContent } from './loadContent';
import { textRevision } from './panelText';
import type { PanelPlace } from './panelTypes';
import type { PanelSpot } from './panelWire';
import type { PreviewState } from './previewState';

/**
 * What the model is shown of a tab nobody is looking at (context.md 4.6, 4.7). Nothing here touches
 * the screen. A PDF page and an image are pictures made from the file's own bytes. An HTML file, a
 * figure, a report, a sheet and a Word document become one page, the same that the panel draws, which
 * the main process shows in a window of its own.
 */

export type { PanelCopyDoc };

/** What the caller already knows, so nothing is read twice. */
export interface PictureHow {
  index?: ArtifactIndexLike | null;
  /** `loadContent(place, { html: 'raw' })`, when the caller has just read it. */
  state?: PreviewState;
}

type File<K extends ArtifactFilePreview['kind']> = Extract<ArtifactFilePreview, { kind: K }>;

const PDF_PIXELS_WIDE = 1600;
const MAX_IMAGE_SIDE = 2000;
/** What main takes (`panelBench.ts`, `savePicture`). */
const MAX_PICTURE_BYTES = 32 * 1024 * 1024;
const MAX_COPY_BYTES = 16 * 1024 * 1024;

/** The size a copy is drawn at: wide enough for its content, one screen tall. */
const SIZES = {
  page: { width: 900, height: 900 },
  sheet: { width: 1200, height: 900 },
  paper: { width: 900, height: 1150 },
} as const;

async function contentOf(place: PanelPlace, how: PictureHow): Promise<PreviewState> {
  return how.state ?? loadContent(place, { index: how.index ?? null, html: 'raw' });
}

/** PNG of a PDF page or an image. Null: this tab has no picture of that kind, or none could be made. */
export async function panelPicture(
  place: PanelPlace,
  at: PanelSpot,
  how: PictureHow = {}
): Promise<Uint8Array | null> {
  if (place.kind !== 'file') return null;
  const state = await contentOf(place, how);
  if (state.kind !== 'file') return null;
  const file = state.preview;
  try {
    const png =
      file.kind === 'image'
        ? await picturedImage(file)
        : file.kind === 'document' && file.format === 'pdf'
          ? await picturedPdfPage(file.data, at.page ?? 1)
          : null;
    return png && png.byteLength <= MAX_PICTURE_BYTES ? png : null;
  } catch {
    return null;
  }
}

async function picturedPdfPage(data: ArrayBuffer, wanted: number): Promise<Uint8Array | null> {
  const pdfjs = await import('pdfjs-dist/legacy/build/pdf.mjs');
  const worker = typeof Worker === 'undefined' ? null : createPdfWorker();
  if (worker) pdfjs.GlobalWorkerOptions.workerPort = worker;
  const base = new URL('pdfjs/', window.document.baseURI).href;
  const task = pdfjs.getDocument({
    data: new Uint8Array(data.slice(0)),
    maxImageSize: 64_000_000,
    cMapUrl: `${base}cmaps/`,
    cMapPacked: true,
    standardFontDataUrl: `${base}standard_fonts/`,
    wasmUrl: `${base}wasm/`,
    iccUrl: `${base}iccs/`,
  });
  const canvas = document.createElement('canvas');
  try {
    const pdf = await task.promise;
    const page = await pdf.getPage(Math.min(Math.max(1, Math.floor(wanted)), pdf.numPages));
    const natural = page.getViewport({ scale: 1 });
    // A tall page is bounded by its height, so a poster is not a picture of 60 megapixels.
    const viewport = page.getViewport({
      scale: Math.min(PDF_PIXELS_WIDE / natural.width, (2 * PDF_PIXELS_WIDE) / natural.height),
    });
    canvas.width = Math.max(1, Math.floor(viewport.width));
    canvas.height = Math.max(1, Math.floor(viewport.height));
    await page.render({ canvas, viewport }).promise;
    return await pngOf(canvas);
  } finally {
    canvas.width = 0;
    canvas.height = 0;
    await task.destroy();
    worker?.terminate();
    if (pdfjs.GlobalWorkerOptions.workerPort === worker) {
      pdfjs.GlobalWorkerOptions.workerPort = null;
    }
  }
}

async function picturedImage(file: File<'image'>): Promise<Uint8Array | null> {
  const bytes = imageBytes(file);
  if (file.mimeType === 'image/png' && bytes) {
    const size = pngSize(bytes);
    if (size && size.width <= MAX_IMAGE_SIDE && size.height <= MAX_IMAGE_SIDE) return bytes;
  }
  if (file.mimeType === 'image/tiff') return bytes ? picturedTiff(bytes) : null;
  const source = imageSourceForPreview(file);
  try {
    const image = new Image();
    image.src = source.src;
    await image.decode();
    // An SVG may say no size of its own; 2,000 pixels is the bound either way.
    const natural = {
      width: image.naturalWidth || MAX_IMAGE_SIDE / 2,
      height: image.naturalHeight || MAX_IMAGE_SIDE / 2,
    };
    const longest = Math.max(natural.width, natural.height);
    const scale =
      file.mimeType === 'image/svg+xml'
        ? MAX_IMAGE_SIDE / 2 / longest
        : Math.min(1, MAX_IMAGE_SIDE / longest);
    return await drawn(image, natural.width * scale, natural.height * scale);
  } finally {
    source.revoke();
  }
}

function imageBytes(file: File<'image'>): Uint8Array | null {
  if (file.bytes) return new Uint8Array(file.bytes.slice(0));
  const base64 = /^data:[^,]*;base64,/i.exec(file.dataUrl ?? '');
  if (!file.dataUrl || !base64) return null;
  return Uint8Array.from(atob(file.dataUrl.slice(base64[0].length)), (c) => c.charCodeAt(0));
}

/** A PNG's size, from its first block. */
function pngSize(bytes: Uint8Array): { width: number; height: number } | null {
  const signature = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (bytes.byteLength < 24 || signature.some((byte, index) => bytes[index] !== byte)) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset);
  return { width: view.getUint32(16), height: view.getUint32(20) };
}

async function picturedTiff(bytes: Uint8Array): Promise<Uint8Array | null> {
  const UTIF = await import('utif2');
  const buffer = bytes.slice().buffer;
  const [page] = UTIF.decode(buffer);
  if (!page) return null;
  const { width, height } = safeTiffDimensions(page);
  UTIF.decodeImage(buffer, page);
  const full = document.createElement('canvas');
  full.width = width;
  full.height = height;
  try {
    full
      .getContext('2d')
      ?.putImageData(new ImageData(new Uint8ClampedArray(UTIF.toRGBA8(page)), width, height), 0, 0);
    const scale = Math.min(1, MAX_IMAGE_SIDE / Math.max(width, height));
    return await drawn(full, width * scale, height * scale);
  } finally {
    full.width = 0;
    full.height = 0;
  }
}

/** On white: a see-through picture is made for paper, and nothing else says what is behind it. */
async function drawn(source: HTMLImageElement | HTMLCanvasElement, width: number, height: number) {
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(width));
  canvas.height = Math.max(1, Math.round(height));
  try {
    const context = canvas.getContext('2d');
    if (!context) return null;
    context.fillStyle = 'white';
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.drawImage(source, 0, 0, canvas.width, canvas.height);
    return await pngOf(canvas);
  } finally {
    canvas.width = 0;
    canvas.height = 0;
  }
}

async function pngOf(canvas: HTMLCanvasElement): Promise<Uint8Array | null> {
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
  return blob ? new Uint8Array(await blob.arrayBuffer()) : null;
}

/** The newest copies, so asking again about a tab that did not change builds nothing. */
const KEPT_COPIES = 2;
const copies = new Map<string, PanelCopyDoc>();

/** The theme, family and Text size the app shows now, read outside React. */
function lookNow(): FrameLook {
  const root = document.documentElement;
  const family = root.getAttribute('data-theme');
  return {
    mode: root.classList.contains('dark') ? 'dark' : 'light',
    family: (THEME_FAMILIES as readonly string[]).includes(family ?? '')
      ? (family as ThemeFamily)
      : 'parchment',
    scale: FONT_SIZE_SCALE[currentFontSize()],
  };
}

/**
 * The page of an HTML file, a figure, a report, a sheet or a Word document. Its revision is the
 * content's, with the sheet: the same content in another theme is the same revision.
 */
export async function panelCopyDoc(
  place: PanelPlace,
  at: PanelSpot,
  how: PictureHow = {}
): Promise<PanelCopyDoc | null> {
  if (place.kind !== 'file' && place.kind !== 'artifact') return null;
  const source = place.kind === 'artifact' ? resolveArtifact(how.index ?? null, place.key) : null;
  const state = await contentOf(place, how);
  const revision = copyRevision(place, state, at, source);
  if (!revision) return null;
  const look = lookNow();
  const name = place.kind === 'file' ? place.path : place.key;
  const key = [name, revision, look.mode, look.family, look.scale].join('\u0000');
  const kept = copies.get(key);
  if (kept) {
    copies.delete(key);
    copies.set(key, kept);
    return kept;
  }
  let built: { html: string; width: number; height: number } | null;
  try {
    built = await build(name, state, at, look);
  } catch {
    return null;
  }
  if (!built || new Blob([built.html]).size > MAX_COPY_BYTES) return null;
  const doc = { revision, ...built };
  copies.set(key, doc);
  while (copies.size > KEPT_COPIES) {
    const oldest = copies.keys().next().value;
    if (oldest === undefined) break;
    copies.delete(oldest);
  }
  return doc;
}

/** What of a place can be copied, and which version of it this is. */
function copyRevision(
  place: PanelPlace,
  state: PreviewState,
  at: PanelSpot,
  source: ArtifactSource | null
): string | null {
  if (state.kind === 'html') {
    return place.kind === 'artifact' && source ? textRevision(state.html) : null;
  }
  if (state.kind !== 'file') return null;
  const file = state.preview;
  if (file.kind === 'html') return file.revision ?? textRevision(file.text);
  if (file.kind !== 'document') return null;
  if (file.format !== 'xlsx' && file.format !== 'docx') return null;
  const revision = file.revision ?? `${file.size}`;
  return (file.format === 'xlsx' ? `${revision}#${at.sheet ?? ''}` : revision).slice(0, 256);
}

async function build(name: string, state: PreviewState, at: PanelSpot, look: FrameLook) {
  if (state.kind === 'html') return framed(name, state.html, look);
  if (state.kind !== 'file') return null;
  const file = state.preview;
  if (file.kind === 'html') return framed(`file:${name}`, file.text, look);
  if (file.kind !== 'document') return null;
  if (file.format === 'xlsx') return sheetPage(file.data, at.sheet, look);
  if (file.format === 'docx') return wordPage(file.data, look);
  return null;
}

/** With its own ground and title: there is no panel around a copy. */
async function framed(key: string, html: string, look: FrameLook) {
  const prepared = await prepareFrameHtml(key, html);
  const { srcDoc } = buildFrameDocument({
    html: prepared,
    host: { ...look, place: 'page', hideTitle: false },
  });
  return { html: srcDoc, ...SIZES.page };
}

/** The page of one sheet: the one named, else the first. */
async function sheetPage(data: ArrayBuffer, wanted: string | undefined, look: FrameLook) {
  const { xlsx2Html } = await import('xlsx-preview');
  const [sheets, names] = await Promise.all([
    xlsx2Html(data.slice(0), { output: 'string', separateSheets: true }),
    xlsxSheetNames(data),
  ]);
  if (!Array.isArray(sheets) || !sheets.every((sheet) => typeof sheet === 'string')) return null;
  const pictures = sheets.flatMap((sheet) => sheet.match(/blob:[^"'\s<>]+/g) ?? []);
  try {
    const named = wanted
      ? sheets.findIndex((_, index) => sheetName(names, index).trim() === wanted.trim())
      : 0;
    const sheet = sheets[Math.max(0, named)];
    if (sheet === undefined) return null;
    const page = new DOMParser().parseFromString(sheet, 'text/html');
    await stillPage(page);
    const surface = sandboxedSurface(look.family, look.mode);
    styled(
      page,
      look,
      `td{min-width:4rem}table{background:${surface.card}}` +
        `body table[class] tbody[class],body table[class] tbody[class] td{border-color:${surface.border}}` +
        `body table[class] tbody[class] td.order{background:${surface.fill};color:${surface.muted};` +
        `font-size:calc(12px * ${look.scale})}`
    );
    return { html: wholePage(page), ...SIZES.sheet };
  } finally {
    for (const url of pictures) URL.revokeObjectURL(url);
  }
}

export function sheetName(names: readonly string[] | null, index: number): string {
  return names?.[index]?.trim() || PREVIEW_COPY.sheet(index + 1);
}

async function wordPage(data: ArrayBuffer, look: FrameLook) {
  const { renderAsync } = await import('docx-preview');
  const page = document.implementation.createHTMLDocument('');
  const body = document.createElement('div');
  await renderAsync(data.slice(0), body, body, {
    breakPages: true,
    ignoreLastRenderedPageBreak: false,
    renderHeaders: true,
    renderFooters: true,
    renderFootnotes: true,
    renderEndnotes: true,
    useBase64URL: true,
  });
  page.body.append(page.adoptNode(body));
  await stillPage(page);
  const surface = sandboxedSurface(look.family, look.mode);
  // The sheets of paper stay white in every theme, as the panel draws them.
  styled(
    page,
    look,
    `body .docx-wrapper{background:${surface.background};padding:16px}body .docx-wrapper>section.docx{color:#000}`
  );
  return { html: wholePage(page), ...SIZES.paper };
}

/** Takes out whatever could run, load or lead away, and brings the pictures into the page. */
async function stillPage(page: Document) {
  page
    .querySelectorAll(
      'script, base, link, iframe, frame, frameset, embed, form, input, button, textarea, select, video, audio, meta[http-equiv]'
    )
    .forEach((element) => element.remove());
  page.querySelectorAll<HTMLObjectElement>('object[type^="image/"][data]').forEach((object) => {
    const image = page.createElement('img');
    image.setAttribute('src', object.getAttribute('data') ?? '');
    image.setAttribute('style', object.getAttribute('style') ?? '');
    object.replaceWith(image);
  });
  for (const element of page.querySelectorAll<HTMLElement>('*')) {
    for (const attribute of [...element.attributes]) {
      const name = attribute.name.toLowerCase();
      if (
        name.startsWith('on') ||
        ['href', 'action', 'formaction', 'srcdoc', 'target'].includes(name) ||
        (name === 'src' &&
          !(element.tagName === 'IMG' && /^(data:image\/|blob:)/i.test(attribute.value)))
      ) {
        element.removeAttribute(attribute.name);
      }
    }
  }
  for (const element of page.querySelectorAll<HTMLElement>('[style]')) {
    for (const property of ['color', 'backgroundColor'] as const) {
      const value = element.style[property];
      const opaque = value.replace(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*0\)$/, 'rgb($1, $2, $3)');
      if (opaque !== value) element.style[property] = opaque;
    }
  }
  // A `blob:` address means nothing in another window.
  await Promise.all(
    [...page.querySelectorAll<HTMLImageElement>('img[src^="blob:"]')].map(async (image) => {
      const data = await blobPicture(image.getAttribute('src') ?? '');
      if (data) image.setAttribute('src', data);
      else image.removeAttribute('src');
    })
  );
}

/** Read through a canvas: the app's own policy lets a picture load from `blob:`, not a fetch. */
async function blobPicture(url: string): Promise<string | null> {
  const canvas = document.createElement('canvas');
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    canvas.getContext('2d')?.drawImage(image, 0, 0);
    return canvas.toDataURL('image/png');
  } catch {
    return null;
  } finally {
    canvas.width = 0;
    canvas.height = 0;
  }
}

function styled(page: Document, look: FrameLook, css: string) {
  const surface = sandboxedSurface(look.family, look.mode);
  const policy = page.createElement('meta');
  policy.httpEquiv = 'Content-Security-Policy';
  policy.content = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:";
  page.head.prepend(policy);
  const style = page.createElement('style');
  style.textContent =
    sandboxFontStyles(look.family, page.documentElement.outerHTML) +
    `html,body{min-height:100%}body{margin:0;color:${surface.foreground};background:${surface.background};` +
    `font-family:${sandboxFontBody(look.family)};font-size:calc(14px * ${look.scale})}${css}`;
  page.head.append(style);
}

function wholePage(page: Document): string {
  return `<!doctype html>${page.documentElement.outerHTML}`;
}

/** Tests only. */
export function resetPanelCopiesForTests(): void {
  copies.clear();
}
