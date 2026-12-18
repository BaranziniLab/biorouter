import { type RefObject, useEffect, useLayoutEffect, useRef } from 'react';
import type { PreviewState } from './previewState';

/**
 * Keeping the reader's place while content is drawn again in the same tab (panel.md 14.4). What
 * was scrolled and what was selected is read in the render that brings the new content, which is
 * before React touches the page, and put back in the layout effect after it. Content that arrives
 * in steps (a PDF page by page) is waited for, and anything the person does ends the wait.
 *
 * It answers only for the same entry: another tab's place is `useEntryScroll`'s.
 */

/** How long content is waited for. */
export const KEEP_PLACE_MS = 3000;
/** How long a place must hold before it counts as kept. */
const SETTLED_MS = 250;
/** How far, in characters, selected text is looked for when it is not where it was. */
export const SELECTION_REACH = 20_000;

interface KeptScroll {
  element: HTMLElement;
  /** Where it was in the content, for when React replaced it. */
  path: number[];
  top: number;
  left: number;
}

interface KeptSelection {
  start: number;
  text: string;
}

interface KeptPlace {
  scrolls: KeptScroll[];
  selection: KeptSelection | null;
}

const near = (a: number, b: number) => Math.abs(a - b) <= 1;

function pathTo(element: Element, root: Element): number[] {
  const path: number[] = [];
  let current: Element | null = element;
  while (current && current !== root) {
    const parent: Element | null = current.parentElement;
    if (!parent) break;
    path.unshift([...parent.children].indexOf(current));
    current = parent;
  }
  return path;
}

function elementAt(root: Element, path: number[]): HTMLElement | null {
  let current: Element | undefined = root;
  for (const index of path) current = current?.children[index];
  return current instanceof HTMLElement ? current : null;
}

function textNodes(root: Element): Text[] {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  while (walker.nextNode()) nodes.push(walker.currentNode as Text);
  return nodes;
}

/** Characters of text in `root` before a point in it. */
function offsetOf(root: Element, node: Node, offset: number): number {
  const before = document.createRange();
  before.setStart(root, 0);
  before.setEnd(node, offset);
  return before.toString().length;
}

function selectedIn(root: Element): KeptSelection | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.startContainer) || !root.contains(range.endContainer)) return null;
  const text = range.toString();
  if (!text.trim()) return null;
  return { start: offsetOf(root, range.startContainer, range.startOffset), text };
}

function readPlace(root: HTMLElement, scrolled: ReadonlySet<HTMLElement>): KeptPlace {
  const scrolls: KeptScroll[] = [];
  for (const element of scrolled) {
    if (!root.contains(element) || (element.scrollTop <= 0 && element.scrollLeft <= 0)) continue;
    scrolls.push({
      element,
      path: pathTo(element, root),
      top: element.scrollTop,
      left: element.scrollLeft,
    });
  }
  return { scrolls, selection: selectedIn(root) };
}

/** Where `text` is now: where it was, else the nearest place, else nowhere. */
export function findNear(content: string, text: string, start: number): number {
  if (content.startsWith(text, start)) return start;
  const after = content.indexOf(text, start);
  const before = content.lastIndexOf(text, start);
  const found = before < 0 || (after >= 0 && after - start <= start - before) ? after : before;
  return found >= 0 && Math.abs(found - start) <= SELECTION_REACH ? found : -1;
}

/** Selects the kept text again. True when it is selected, or was already. */
function selectAgain(root: Element, kept: KeptSelection): boolean {
  if (selectedIn(root)?.text === kept.text) return true;
  const nodes = textNodes(root);
  const at = findNear(nodes.map((node) => node.data).join(''), kept.text, kept.start);
  if (at < 0) return false;
  const point = (offset: number, end: boolean) => {
    let passed = 0;
    for (const node of nodes) {
      const within = offset - passed;
      // An end sits after its last character, a start before its first.
      if (end ? within <= node.length : within < node.length) return { node, offset: within };
      passed += node.length;
    }
    return null;
  };
  const start = point(at, false);
  const end = point(at + kept.text.length, true);
  const selection = window.getSelection();
  if (!start || !end || !selection) return false;
  const range = document.createRange();
  range.setStart(start.node, start.offset);
  range.setEnd(end.node, end.offset);
  selection.removeAllRanges();
  selection.addRange(range);
  return true;
}

/** Puts a place back, and holds it while the content settles. Returns stop. */
function holdPlace(root: HTMLElement, kept: KeptPlace): () => void {
  let stopped = false;
  let settle: ReturnType<typeof setTimeout> | null = null;
  const mutations = new MutationObserver(() => attempt());
  const resizes =
    typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => attempt());
  const observed = new Set<Element>();
  const intents = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const;

  const stop = () => {
    if (stopped) return;
    stopped = true;
    mutations.disconnect();
    resizes?.disconnect();
    clearTimeout(giveUp);
    if (settle !== null) clearTimeout(settle);
    for (const intent of intents) window.removeEventListener(intent, stop, true);
  };
  const giveUp = setTimeout(stop, KEEP_PLACE_MS);

  function attempt() {
    if (stopped) return;
    let held = true;
    for (const scroll of kept.scrolls) {
      const element = root.contains(scroll.element) ? scroll.element : elementAt(root, scroll.path);
      if (!element) {
        held = false;
        continue;
      }
      for (const each of [element, element.firstElementChild]) {
        if (each && resizes && !observed.has(each)) {
          observed.add(each);
          resizes.observe(each);
        }
      }
      if (!near(element.scrollTop, scroll.top)) element.scrollTop = scroll.top;
      if (!near(element.scrollLeft, scroll.left)) element.scrollLeft = scroll.left;
      held &&= near(element.scrollTop, scroll.top) && near(element.scrollLeft, scroll.left);
    }
    if (kept.selection) held = selectAgain(root, kept.selection) && held;
    if (settle !== null) clearTimeout(settle);
    settle = held ? setTimeout(stop, SETTLED_MS) : null;
  }

  for (const intent of intents) window.addEventListener(intent, stop, true);
  mutations.observe(root, { childList: true, subtree: true, characterData: true });
  attempt();
  return stop;
}

/**
 * `contentRef` holds the front entry's content, `state` is what it draws. Call it in the component
 * that renders that content, so the state it is given and the page it reads are the same render's.
 */
export function useKeepPlace(
  contentRef: RefObject<HTMLElement | null>,
  entryId: string | null,
  state: PreviewState
): void {
  const scrolled = useRef(new Set<HTMLElement>());
  const drawn = useRef({ entryId, state });
  const kept = useRef<KeptPlace | null>(null);

  if (
    entryId !== null &&
    drawn.current.entryId === entryId &&
    drawn.current.state !== state &&
    drawn.current.state.kind !== 'loading' &&
    contentRef.current
  ) {
    kept.current = readPlace(contentRef.current, scrolled.current);
  }

  useLayoutEffect(() => {
    const place = kept.current;
    kept.current = null;
    drawn.current = { entryId, state };
    const root = contentRef.current;
    if (!root || !place || (place.scrolls.length === 0 && !place.selection)) return;
    return holdPlace(root, place);
  }, [contentRef, entryId, state]);

  // Scroll does not bubble, but it is captured on the way down: what has scrolled is known
  // without asking every element.
  useEffect(() => {
    const root = contentRef.current;
    const seen = scrolled.current;
    if (!root) return;
    const onScroll = (event: Event) => {
      if (event.target instanceof HTMLElement) seen.add(event.target);
      if (seen.size > 32) for (const each of seen) if (!root.contains(each)) seen.delete(each);
    };
    root.addEventListener('scroll', onScroll, true);
    return () => {
      root.removeEventListener('scroll', onScroll, true);
      seen.clear();
    };
  }, [contentRef, entryId]);
}
