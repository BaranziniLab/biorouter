/**
 * A drag that starts beside a line of a PDF page, as on paper. The page's text is placed line by
 * line over its picture (pdf.js's text layer), so the space around a line belongs to no text, and
 * a browser starts no selection there. This starts one in the nearest line and follows the pointer
 * until it is let go.
 */

type Caret = { node: Text; offset: number };

/** The place in the nearest line that a point of the page is level with. */
function caretNear(layer: Element, x: number, y: number): Caret | null {
  let nearest: { node: Text; box: DOMRect } | null = null;
  let least = Infinity;
  for (const line of layer.querySelectorAll('span')) {
    const node = line.firstChild;
    if (!(node instanceof Text) || !node.data.trim()) continue;
    const box = line.getBoundingClientRect();
    // A line at the point's own height comes before any that is only nearer across the page.
    const away =
      Math.max(box.top - y, y - box.bottom, 0) * 1000 + Math.max(box.left - x, x - box.right, 0);
    if (away >= least) continue;
    least = away;
    nearest = { node, box };
  }
  if (!nearest) return null;
  const { node, box } = nearest;
  if (x <= box.left) return { node, offset: 0 };
  if (x >= box.right) return { node, offset: node.length };
  const at = layer.ownerDocument.caretPositionFromPoint?.(x, box.top + box.height / 2);
  return { node, offset: at?.offsetNode === node ? at.offset : 0 };
}

/** Call for a press on the layer itself, beside its words. */
export function selectFromMargin(event: MouseEvent, layer: HTMLElement): void {
  if (event.button !== 0 || event.shiftKey) return;
  const page = layer.ownerDocument;
  const selection = page.getSelection();
  const start = caretNear(layer, event.clientX, event.clientY);
  if (!selection || !start) return;
  event.preventDefault();
  // What a press on the page does by itself: the box that was being typed in lets go.
  if (page.activeElement instanceof HTMLElement) page.activeElement.blur();
  selection.collapse(start.node, start.offset);

  const until = new AbortController();
  const { signal } = until;
  page.addEventListener(
    'mousemove',
    (move) => {
      if (!(move.buttons & 1)) return until.abort();
      // The page under the pointer, which may be another than the one the drag started on.
      const over = page.elementFromPoint(move.clientX, move.clientY)?.closest('.textLayer');
      const to = over && caretNear(over, move.clientX, move.clientY);
      if (to) selection.extend(to.node, to.offset);
    },
    { signal }
  );
  page.addEventListener('mouseup', () => until.abort(), { signal });
}
