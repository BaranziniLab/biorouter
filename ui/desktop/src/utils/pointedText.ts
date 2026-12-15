/// <reference lib="es2022.intl" />
/**
 * What a right click is about when nothing is selected: the word under the pointer.
 *
 * On a Mac, Chromium selects that word itself, but only after the page has had its
 * `contextmenu`, so a menu that reads the selection in that event finds none and the system's
 * opens in its place. On Windows and Linux no word is ever selected. So the page picks the
 * word first, on every system, and its own menu opens on it.
 */

/**
 * The word under a point, or null over empty space. Between two words, or on a comma, it is
 * the word beside it.
 *
 * ⚠ It also runs inside a previewed page, as its own source text (`previewInteraction.ts`):
 * it may use nothing from this module or any other.
 */
export function pointedWord(doc: Document, x: number, y: number): Range | null {
  const caret = doc.caretPositionFromPoint?.(x, y);
  const spot = caret ? null : doc.caretRangeFromPoint?.(x, y);
  const node = caret?.offsetNode ?? spot?.startContainer;
  const offset = caret?.offset ?? spot?.startOffset ?? 0;
  if (!node || node.nodeType !== 3 || !node.parentElement) return null;
  const pointed = node as Text;
  const style = doc.defaultView!.getComputedStyle(node.parentElement);
  const box = (text: Text, index: number) => {
    const range = doc.createRange();
    range.setStart(text, index);
    range.setEnd(text, index + 1);
    return range.getBoundingClientRect();
  };
  // The caret falls on the nearer side of a character. This is the character, in the height
  // of its line, so the space after a short line or between two paragraphs is empty space.
  const under = [offset, offset - 1].find((index) => {
    if (index < 0 || index >= pointed.length) return false;
    const rect = box(pointed, index);
    const gap = Math.max(0, (parseFloat(style.lineHeight) - rect.height) / 2) || 0;
    return (
      rect.width > 0 &&
      x >= rect.left &&
      x <= rect.right &&
      y >= rect.top - gap &&
      y <= rect.bottom + gap
    );
  });
  if (under === undefined) return null;

  // A word can run on through markup: CO<sub>2</sub>, or code in coloured tokens.
  const texts = [pointed];
  const walker = doc.createTreeWalker(doc.body, 4);
  for (const back of [true, false]) {
    walker.currentNode = pointed;
    for (let steps = 0; steps < 8 && (back ? walker.previousNode() : walker.nextNode()); steps++) {
      const next = walker.currentNode as Text;
      if (!next.length) continue;
      const edge = back ? texts[0] : texts[texts.length - 1];
      const [left, right] = back
        ? [box(next, next.length - 1), box(edge, 0)]
        : [box(edge, edge.length - 1), box(next, 0)];
      const joined =
        Math.abs(left.right - right.left) < 1 && left.bottom > right.top && right.bottom > left.top;
      if (!joined) break;
      if (back) texts.unshift(next);
      else texts.push(next);
    }
  }
  const before = texts.slice(0, texts.indexOf(pointed)).reduce((sum, text) => sum + text.length, 0);
  const segments = new Intl.Segmenter(undefined, { granularity: 'word' }).segment(
    texts.map((text) => text.data).join('')
  );
  const here = segments.containing(before + under)!;
  // Where a line break in the text is one on screen, the word beside is on the same line.
  const oneLine = style.whiteSpace.startsWith('pre') || style.whiteSpace === 'break-spaces';
  const beside = (back: boolean) => {
    let found: Intl.SegmentData | undefined = here;
    while (found && !found.isWordLike) {
      if (oneLine && found.segment.includes('\n')) return undefined;
      found = segments.containing(back ? found.index - 1 : found.index + found.segment.length);
    }
    return found;
  };
  const word = beside(true) ?? beside(false) ?? (here.segment.trim() ? here : undefined);
  if (!word) return null;

  const range = doc.createRange();
  const end = word.index + word.segment.length;
  let start = 0;
  for (const text of texts) {
    const stop = start + text.length;
    if (word.index >= start && word.index < stop) range.setStart(text, word.index - start);
    if (end > start && end <= stop) range.setEnd(text, end - start);
    start = stop;
  }
  return range;
}

const CONTROL = 'a[href],button,summary,[role="button"],[role="link"],[role="tab"]';

/** What the click could be about, the closest first. */
function* candidates(root: HTMLElement, hit: Element, point: { x: number; y: number }) {
  const whole = (element: Element | null | undefined) => {
    if (!element || element === root || !root.contains(element)) return [];
    const range = element.ownerDocument.createRange();
    range.selectNodeContents(element);
    return [range];
  };
  // A link or a button is one thing, wherever it is pressed: a tool's row, an address.
  yield* whole(hit.closest(CONTROL));
  const word = pointedWord(hit.ownerDocument, point.x, point.y);
  if (word && root.contains(word.commonAncestorContainer)) yield word;
  // Beside the text of a table's cell, or on the arrow that sorts it.
  yield* whole(hit.closest('td,th'));
  // The line above a block of code, with its language and its buttons.
  yield* whole(hit.closest('.br-md-code-head')?.nextElementSibling);
}

/**
 * What a right click is about, as `read` makes it of the selection of the moment: what is
 * selected, and otherwise what is under the pointer, which is selected first. Nothing is when
 * the click was on empty space, or on something that is not text a person may take.
 *
 * A press away from the selected words has already cleared them, so a second click is about
 * its own word. Chromium keeps them on a link or a button, which is then about itself.
 */
export function readPointed<T>(
  root: HTMLElement,
  hit: Element,
  point: { x: number; y: number },
  read: () => T | null
): T | null {
  const selected = read();
  const selection = root.ownerDocument.getSelection();
  const control = hit.closest(CONTROL);
  const elsewhere =
    control && selection?.rangeCount && !selection.getRangeAt(0).intersectsNode(control);
  if (!selection || (selected && !elsewhere)) return selected;
  const { anchorNode, anchorOffset, focusNode, focusOffset } = selection;
  for (const range of candidates(root, hit, point)) {
    selection.removeAllRanges();
    selection.addRange(range);
    const found = read();
    if (found) return found;
  }
  if (anchorNode && focusNode)
    selection.setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset);
  else selection.removeAllRanges();
  return selected;
}
