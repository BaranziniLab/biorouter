import { apiKeyShapeIn } from './apiKeyShape';
import { hasInvalidQuoteUnicode, MAX_QUOTE_CHARS } from './quotedText';

/** The editable fields whose own context menu (spelling, Paste) must stay. */
export const EDITABLE_FIELD =
  'input,textarea,select,[contenteditable]:not([contenteditable="false"])';

/** Whether a click in a box is the box's to answer: not a portalled dialog's, not a field's. */
export function answersClick(box: Element, hit: EventTarget): hit is Element {
  return hit instanceof Element && box.contains(hit) && !hit.closest(EDITABLE_FIELD);
}

/** The characters `from` to `to` of one text node. */
type Run = { node: Text; from: number; to: number };

function visible(element: Element | null, seen: Map<Element, boolean>): boolean {
  if (!element) return false;
  const known = seen.get(element);
  if (known !== undefined) return known;
  const shown =
    !element.closest('[hidden],[inert],.sr-only') &&
    element.checkVisibility?.({ visibilityProperty: true }) !== false &&
    element.ownerDocument.defaultView?.getComputedStyle(element).userSelect !== 'none';
  seen.set(element, shown);
  return shown;
}

/**
 * The text a range really highlights, in order. A triple click ends at offset 0
 * of the next block, which may be another message or the page around the
 * conversation, and a drag can pass over controls that are not selectable:
 * neither is something the person selected.
 */
export function highlightedText(range: Range): Run[] {
  const top = range.commonAncestorContainer;
  const texts: Text[] = [];
  if (top.nodeType === Node.TEXT_NODE) texts.push(top as Text);
  else {
    const walker = (top.ownerDocument ?? document).createTreeWalker(top, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode as Text;
      if (range.intersectsNode(node)) texts.push(node);
      else if (texts.length > 0) break;
    }
  }
  const seen = new Map<Element, boolean>();
  return texts.flatMap((node) => {
    const from = node === range.startContainer ? range.startOffset : 0;
    const to = node === range.endContainer ? range.endOffset : node.length;
    return node.data.slice(from, to).trim() && visible(node.parentElement, seen)
      ? [{ node, from, to }]
      : [];
  });
}

/** Line breaks a selection picks up from the empty block it ends in. */
export function withoutEdgeBreaks(text: string): string {
  return text.replace(/^\n+|\n+$/g, '');
}

/**
 * Whether the selection covers `target` and text outside `box` as well, so it
 * is not about `box` alone.
 */
export function selectionReachesOutside(box: HTMLElement, target: Node): boolean {
  const selection = box.ownerDocument.getSelection();
  if (!selection || selection.isCollapsed) return false;
  return Array.from({ length: selection.rangeCount }, (_, i) => selection.getRangeAt(i)).some(
    (range) =>
      !box.contains(range.commonAncestorContainer) &&
      range.intersectsNode(target) &&
      highlightedText(range).some(({ node }) => !box.contains(node))
  );
}

/**
 * Cut a run at the fold of a collapsed message. The clamp leaves the whole
 * message in the DOM for Find and for Copy message, so a selection can run
 * below what is on screen. Without a layout to measure, nothing counts as shown.
 */
function aboveFold(run: Run): Run | null {
  const bubble = run.node.parentElement?.closest('[data-clamped]')?.parentElement;
  if (!bubble) return run;
  const fold = bubble.getBoundingClientRect().bottom + 1;
  const range = run.node.ownerDocument.createRange();
  range.setStart(run.node, 0);
  const shownTo = (end: number) => {
    range.setEnd(run.node, end);
    const bounds = range.getBoundingClientRect?.();
    return !!bounds?.height && bounds.bottom <= fold;
  };
  let low = 0;
  let high = run.to;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (shownTo(middle)) low = middle;
    else high = middle - 1;
  }
  return run.node.data.slice(run.from, low).trim() ? { ...run, to: low } : null;
}

const INTERNAL_TAG = /<\/?(?:info-msg|tool-output|private|system)\b/i;

/** Why text a person can see must not become a quotation, or null. */
function heldBack(node: Text, prose: Map<Element, string | null>): string | null {
  const parent = node.parentElement;
  if (parent?.closest('.br-quote-chip')) return 'This text is already a quotation.';
  const message = parent?.closest('[data-user-prose]');
  if (!message) return null;
  const known = prose.get(message);
  if (known !== undefined) return known;
  const text = message.textContent ?? '';
  const reason = apiKeyShapeIn(text)
    ? 'This message may hold an API key.'
    : INTERNAL_TAG.test(text)
      ? 'This message contains internal tags.'
      : null;
  prose.set(message, reason);
  return reason;
}

function rangeOver(first: Run, last: Run): Range {
  const range = first.node.ownerDocument.createRange();
  range.setStart(first.node, first.from);
  range.setEnd(last.node, last.to);
  return range;
}

/**
 * Text for parts of the selection. Only the selection itself gives text as the
 * screen lays it out (a line per block, a tab per cell), so each part is
 * selected for the read and the person's own selection is put back.
 */
function readParts(selection: Selection, parts: Run[][], between: string): string {
  const { anchorNode, anchorOffset, focusNode, focusOffset } = selection;
  const ranges = Array.from({ length: selection.rangeCount }, (_, i) =>
    selection.getRangeAt(i).cloneRange()
  );
  const texts = parts.map((part) => {
    selection.removeAllRanges();
    selection.addRange(rangeOver(part[0], part[part.length - 1]));
    return selection.toString();
  });
  selection.removeAllRanges();
  if (ranges.length === 1 && anchorNode && focusNode)
    selection.setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset);
  else ranges.forEach((range) => selection.addRange(range));
  return texts.join(between);
}

export type ConversationSelection = {
  /** What the person sees selected, for Copy. */
  copy: string;
  /** What a quotation may carry. */
  ask: { text: string } | { unavailable: string };
  /** The selected text alone, without the edges a triple click adds. */
  range: Range;
};

/**
 * The selection inside a conversation, or null when none of its visible text is
 * selected. Text outside `root` (the composer, the page) never joins it.
 */
export function readConversationSelection(root: HTMLElement): ConversationSelection | null {
  const selection = root.ownerDocument.getSelection();
  if (!selection || selection.isCollapsed) return null;
  const shown: Run[][] = [];
  const quotable: Run[][] = [];
  const prose = new Map<Element, string | null>();
  let reason: string | null = null;
  // A part ends where something selected is left out, so a read cannot span it.
  let shownBroken: boolean;
  let quotableBroken: boolean;
  let everything = true;
  const add = (parts: Run[][], run: Run, broken: boolean) => {
    if (broken) parts.push([run]);
    else parts[parts.length - 1].push(run);
  };
  for (let i = 0; i < selection.rangeCount; i++) {
    const range = selection.getRangeAt(i);
    if (!range.intersectsNode(root)) continue;
    shownBroken = quotableBroken = true;
    for (const run of highlightedText(range)) {
      const above = root.contains(run.node) ? aboveFold(run) : null;
      if (above) {
        add(shown, above, shownBroken);
        shownBroken = false;
        const held = heldBack(run.node, prose);
        if (held) {
          reason ??= held;
          quotableBroken = true;
        } else {
          add(quotable, above, quotableBroken);
          quotableBroken = false;
        }
      }
      if (!above || above.to < run.to) {
        everything = false;
        shownBroken = true;
        quotableBroken = true;
      }
    }
  }
  if (shown.length === 0) return null;
  const last = shown[shown.length - 1];
  const copy = everything
    ? withoutEdgeBreaks(selection.toString())
    : readParts(selection, shown, '\n');
  const text =
    reason === null && shown.length === 1 ? copy : readParts(selection, quotable, '\n[…]\n');
  return {
    copy,
    ask: quotation(root, text, reason),
    range: rangeOver(shown[0][0], last[last.length - 1]),
  };
}

function quotation(
  root: HTMLElement,
  text: string,
  reason: string | null
): ConversationSelection['ask'] {
  if (root.closest('[hidden],[inert],[data-active-group="false"]'))
    return { unavailable: "Select this chat's pane first." };
  if (!text.trim()) return { unavailable: reason ?? "This text can't be quoted." };
  if (text.length > MAX_QUOTE_CHARS)
    return { unavailable: `Select at most ${MAX_QUOTE_CHARS.toLocaleString()} characters.` };
  if (hasInvalidQuoteUnicode(text))
    return { unavailable: "This text has a character that can't be quoted." };
  return { text };
}
