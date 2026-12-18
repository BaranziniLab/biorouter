import { createPdfWorker } from '../../../utils/pdfCompat';
import type { RenderedHtmlLayout } from '../renderedHtmlReview';
import type { PreviewState } from './previewState';

/**
 * The text of what a side panel tab shows, for the model (context.md 4.5). Read from what
 * `loadContent` returned, so a tab behind another one reads the same as the one in front.
 */

export interface PanelText {
  text: string;
  /** Where things sit, for a page read as it is drawn (`rendered`). */
  layout?: RenderedHtmlLayout;
  /** The text stops before the content does. */
  truncated?: boolean;
}

/** A folder says its first level, one name a line. */
export const FOLDER_LINES = 500;
/** Text is read from this many pages of a PDF. */
const PDF_PAGES = 200;

/**
 * The words a state holds, or null for what has none: a picture, a website, the decisions view, a
 * file that is not text. A PDF is null too, because its words are not in the state
 * (`readPdfText`). An empty file is an empty text, not null.
 */
export function previewText(state: PreviewState): PanelText | null {
  if (state.kind === 'html') return { text: htmlText(state.html) };
  if (state.kind !== 'file') return null;
  const file = state.preview;
  switch (file.kind) {
    case 'text':
      return { text: file.text };
    case 'html':
      // A page that a script builds has no words of its own: its source, and not an empty file.
      return { text: htmlText(file.text) || file.text };
    case 'document':
      return file.extractedText
        ? { text: file.extractedText, ...(file.textTruncated ? { truncated: true } : {}) }
        : null;
    case 'directory':
    case 'gitDirectory': {
      const level = file.entries.filter((entry) => !entry.parentPath);
      return {
        text: level
          .slice(0, FOLDER_LINES)
          .map((entry) => (entry.isDirectory ? `${entry.name}/` : entry.name))
          .join('\n'),
        ...(level.length > FOLDER_LINES ? { truncated: true } : {}),
      };
    }
    default:
      return null;
  }
}

const BLOCKS =
  'address, article, aside, blockquote, dd, details, div, dl, dt, fieldset, figcaption, figure, footer, form, h1, h2, h3, h4, h5, h6, header, hr, li, main, nav, ol, p, pre, section, summary, table, tr, ul';

/**
 * The words of an HTML document as written, a line for each block and a bar between cells. Nothing
 * in it runs. A parsed document has no layout, so `innerText` would join the blocks together.
 */
export function htmlText(html: string): string {
  const page = new DOMParser().parseFromString(html, 'text/html');
  if (!page.body) return '';
  page.querySelectorAll('script, style, template, noscript').forEach((node) => node.remove());
  const words = page.createTreeWalker(page.body, NodeFilter.SHOW_TEXT);
  while (words.nextNode()) {
    const node = words.currentNode as Text;
    if (!node.parentElement?.closest('pre')) node.data = node.data.replace(/\s+/g, ' ');
  }
  page.querySelectorAll('br').forEach((node) => node.replaceWith('\n'));
  page.querySelectorAll('td, th').forEach((cell) => {
    if (cell.previousElementSibling) cell.before(' | ');
  });
  page.querySelectorAll(BLOCKS).forEach((node) => {
    node.before('\n');
    node.after('\n');
  });
  return (page.body.textContent ?? '')
    .replace(/[^\S\n]+/g, ' ')
    .replace(/\s*\n\s*/g, '\n')
    .trim();
}

/** A PDF's words, a page at a time, until there is enough. */
export async function readPdfText(data: ArrayBuffer, maxChars: number): Promise<PanelText> {
  const pdfjs = await import('pdfjs-dist/legacy/build/pdf.mjs');
  const worker = typeof Worker === 'undefined' ? null : createPdfWorker();
  if (worker) pdfjs.GlobalWorkerOptions.workerPort = worker;
  const task = pdfjs.getDocument({ data: new Uint8Array(data.slice(0)) });
  try {
    const document = await task.promise;
    let text = '';
    let truncated = document.numPages > PDF_PAGES;
    for (let number = 1; number <= Math.min(document.numPages, PDF_PAGES); number += 1) {
      const page = await document.getPage(number);
      const content = await page.getTextContent();
      const words = content.items
        .map((item) => ('str' in item ? item.str : ''))
        .filter(Boolean)
        .join(' ');
      text += `${text ? '\n\n' : ''}[Page ${number}]\n${words}`;
      page.cleanup();
      if (text.length > maxChars) {
        truncated = true;
        break;
      }
    }
    return { text: text.slice(0, maxChars), ...(truncated ? { truncated } : {}) };
  } finally {
    await task.destroy();
    worker?.terminate();
    if (pdfjs.GlobalWorkerOptions.workerPort === worker) {
      pdfjs.GlobalWorkerOptions.workerPort = null;
    }
  }
}

/** A short name for a text nothing else gives a revision to: its length and a hash of all of it. */
export function textRevision(text: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash = Math.imul(hash ^ text.charCodeAt(index), 0x01000193);
  }
  return `${text.length}-${(hash >>> 0).toString(16)}`;
}
