/**
 * THE PDF PAGE A SELECTION IS ON (panel.md 22: the quote's locator gets `, page N`).
 *
 * In a module of its own because the quote menu is in the main bundle and `DocumentPreview`, with
 * its PDF, Word and PowerPoint renderers, loads only when a document is opened.
 *
 * Each page is a `[data-pdf-page]` holding its words in a `.textLayer`. A page counts when the
 * selection takes words from it, not when an end merely touches it: a drag over a page's last line
 * that stops at the next page's first letter ends in that next page. Empty when the selection takes no words from a
 * PDF page inside `root`, so a caller can append it to any locator.
 */
export function pdfPageLocator(root: HTMLElement | null): string {
  const selection = root?.ownerDocument.getSelection();
  if (!root || !selection || selection.rangeCount === 0 || selection.isCollapsed) return '';
  const range = selection.getRangeAt(0);
  const layers = Array.from(
    root.querySelectorAll<HTMLElement>('[data-pdf-page] .textLayer')
  ).filter((layer) => range.intersectsNode(layer));
  const first = layers.find((layer) => takesWordsFrom(range, layer));
  const last = layers.reverse().find((layer) => takesWordsFrom(range, layer));
  if (!first || !last) return '';
  const from = pageNumber(first);
  const to = pageNumber(last);
  return from === to ? `, page ${from}` : `, pages ${from} to ${to}`;
}

function takesWordsFrom(range: Range, layer: HTMLElement): boolean {
  const part = range.cloneRange();
  if (!layer.contains(range.startContainer)) part.setStart(layer, 0);
  if (!layer.contains(range.endContainer)) part.setEnd(layer, layer.childNodes.length);
  return part.toString().trim() !== '';
}

function pageNumber(layer: HTMLElement): string {
  return layer.closest<HTMLElement>('[data-pdf-page]')?.dataset.pdfPage ?? '';
}
