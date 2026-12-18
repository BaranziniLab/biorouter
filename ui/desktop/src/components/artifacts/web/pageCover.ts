import type { EmbeddedBrowserStill } from '../../../preload';

/**
 * Nothing is ever drawn under a page (panel.md 13.5). A website or an application in the panel is a
 * native view that main paints above every part of this window, so a menu, a dialog or a selection
 * rectangle over it would be hidden or cut. One rule covers every case: while something needs the
 * page's place, the slot shows a still picture of the page and the page itself is hidden; when the
 * last such thing goes, the page comes back and then the picture is dropped.
 *
 * What needs the place:
 * - a surface outside the app's own tree, a direct child of `body` (a menu, a dialog, a popover, the
 *   person's dragged tab), when it overlaps the slot. Tooltips do not count: the bar's and the
 *   rows' open upward, away from the page;
 * - the conversations column where it lies over the content (a narrow window);
 * - an area being selected, the panel's edge being dragged, and what the panel draws over its own
 *   content: the list under the location, the layer that takes a drop (`coverPage`).
 *
 * Toasts are moved instead: they stand over the chat, left of the page. Where there is no room
 * beside the page (a stacked sheet, a narrow chat) a toast over it counts as a surface.
 *
 * The picture is main's (`embeddedBrowser.still`): in memory, never a file, never for the agent. It
 * is drawn here as a plain element, outside React, so the page is hidden only once it is on screen.
 */

/** How long the picture may take; after that the slot shows the panel's paper. */
export const STILL_WAIT_MS = 120;
/** The gap between a toast and the page it stands beside. */
export const TOAST_PAGE_GAP = 16;
/** The narrowest toast (App.tsx) and its inset from the window's edge: less room moves nothing. */
export const TOAST_ROOM = 280 + 16;
export const TOAST_PAGE_INSET = '--toast-page-inset';

export interface PageSlot {
  viewId: string;
  /** The box the page is painted over. Nothing scrolls it. */
  element: HTMLElement;
  /** Tells main where the slot is now. Called before the page is shown again. */
  place(): void;
}

interface Covering {
  slot: PageSlot;
  /** Something needs the slot now. */
  wanted: boolean;
  /** One more at each change, so a late answer is known to be late. */
  turn: number;
  picture: HTMLImageElement | null;
  still: EmbeddedBrowserStill | null;
  /** The page is hidden and the slot shows its picture or paper. */
  hidden: boolean;
}

const slots = new Map<string, Covering>();
const reasons = new Set<symbol>();
const listeners = new Set<() => void>();
let observer: MutationObserver | null = null;
let sizes: ResizeObserver | null = null;
let watched = new Set<Element>();
let toastsWatched: Element | null = null;

const browser = () =>
  typeof window === 'undefined' ? undefined : window.electron?.embeddedBrowser;

async function setVisible(viewId: string, visible: boolean) {
  try {
    await browser()?.setVisible(viewId, visible);
  } catch {
    // The window is closing.
  }
}

function tell() {
  for (const listener of [...listeners]) listener();
}

// ── What covers a page ──────────────────────────────────────────────────────

/** Never a surface over the page: they hold no box, or they open away from it. */
const NOT_A_SURFACE = [
  'script',
  'style',
  'link',
  'template',
  '[data-radix-focus-guard]',
  '[data-slot="tooltip-content"]',
  '.shell-tip',
].join(',');

function isSurface(element: Element): boolean {
  if (element.matches(NOT_A_SURFACE)) return false;
  // A tooltip from the shared primitive sits in Radix's own positioning box.
  return !(
    element.hasAttribute('data-radix-popper-content-wrapper') &&
    element.firstElementChild?.matches('[data-slot="tooltip-content"]')
  );
}

/** The boxes an element draws: its own, or its children's when it has none (a portal's wrapper). */
function boxesOf(element: Element, depth = 3): DOMRect[] {
  const box = element.getBoundingClientRect();
  if (box.width > 2 && box.height > 2) {
    return getComputedStyle(element).visibility === 'hidden' ? [] : [box];
  }
  if (depth === 0) return [];
  return [...element.children].flatMap((child) => boxesOf(child, depth - 1));
}

type Box = Pick<DOMRect, 'left' | 'top' | 'right' | 'bottom'>;

const overlaps = (a: Box, b: Box) =>
  a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;

/** The conversations column over the content, where it will stand once it has slid in. */
function columnBox(): Box | null {
  if (!document.body.classList.contains('biorouter-sidebar-compact')) return null;
  const column = document.querySelector<HTMLElement>(
    '[data-slot="sidebar"][data-state="expanded"] > [data-slot="sidebar-container"]'
  );
  if (!column) return null;
  const left = column.offsetLeft;
  const top = column.offsetTop;
  return { left, top, right: left + column.offsetWidth, bottom: top + column.offsetHeight };
}

/** Room for a toast between the window's left edge and the page. */
const roomBeside = (page: Box) => page.left - TOAST_PAGE_GAP >= TOAST_ROOM;

function isCovered(element: HTMLElement): boolean {
  const page = element.getBoundingClientRect();
  if (page.width <= 0 || page.height <= 0) return false;
  for (const child of document.body.children) {
    if (child.contains(element) || !isSurface(child)) continue;
    if (boxesOf(child).some((box) => overlaps(box, page))) return true;
  }
  const column = columnBox();
  if (column && overlaps(column, page)) return true;
  if (roomBeside(page)) return false;
  // The stack's own box: a toast slides in, and its box is not where it will stand yet.
  return [...document.querySelectorAll('.Toastify__toast-container')].some(
    (stack) => stack.childElementCount > 0 && overlaps(stack.getBoundingClientRect(), page)
  );
}

// ── Covering and showing again ──────────────────────────────────────────────

const nextFrame = () =>
  new Promise<void>((resolve) => {
    // A window that is not on screen draws no frames, and nobody sees the order there.
    const timer = setTimeout(resolve, 50);
    requestAnimationFrame(() => {
      clearTimeout(timer);
      resolve();
    });
  });

/** The page's picture, decoded and ready to draw, or null. */
async function pictureOf(covering: Covering): Promise<{
  image: HTMLImageElement;
  still: EmbeddedBrowserStill;
} | null> {
  const bridge = browser();
  if (typeof bridge?.still !== 'function') return null;
  const box = covering.slot.element.getBoundingClientRect();
  const still = await bridge.still(covering.slot.viewId).catch(() => null);
  if (!still) return null;
  const image = new Image();
  image.alt = '';
  image.setAttribute('data-br-page-still', covering.slot.viewId);
  image.className = 'br-page-still';
  // The page's own size, from its top left corner: while the panel is dragged the picture keeps
  // its scale and the slot clips it or shows paper beside it.
  image.style.width = `${box.width}px`;
  image.style.height = `${box.height}px`;
  image.src = still.dataUrl;
  if (typeof image.decode === 'function') await image.decode().catch(() => undefined);
  return { image, still };
}

async function cover(covering: Covering) {
  const turn = ++covering.turn;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const picture = await Promise.race([
    pictureOf(covering),
    new Promise<null>((resolve) => {
      timer = setTimeout(() => resolve(null), STILL_WAIT_MS);
    }),
  ]);
  clearTimeout(timer);
  if (covering.turn !== turn) return;
  // A picture that is still there belongs to a cover that was lifted only a moment ago; it stays
  // when the page could not be pictured again.
  if (picture) {
    covering.picture?.remove();
    covering.slot.element.append(picture.image);
    covering.picture = picture.image;
    covering.still = picture.still;
    await nextFrame();
    if (covering.turn !== turn) return;
  }
  hidePage(covering);
}

function hidePage(covering: Covering) {
  covering.hidden = true;
  covering.slot.element.setAttribute('data-covered', '');
  void setVisible(covering.slot.viewId, false);
  tell();
}

async function uncover(covering: Covering) {
  const turn = ++covering.turn;
  covering.slot.place();
  await setVisible(covering.slot.viewId, true);
  if (covering.turn !== turn) return;
  covering.hidden = false;
  covering.slot.element.removeAttribute('data-covered');
  tell();
  if (covering.picture) await nextFrame();
  if (covering.turn !== turn) return;
  covering.picture?.remove();
  covering.picture = null;
  covering.still = null;
}

/** Looks again at what covers each page on screen, and where toasts may stand. */
function look() {
  let inset = 0;
  for (const covering of slots.values()) {
    const { element } = covering.slot;
    const wanted = reasons.size > 0 || isCovered(element);
    if (wanted !== covering.wanted) {
      covering.wanted = wanted;
      void (wanted ? cover(covering) : uncover(covering));
    }
    const page = element.getBoundingClientRect();
    if (page.width > 0 && page.height > 0 && roomBeside(page)) {
      inset = Math.max(inset, window.innerWidth - page.left + TOAST_PAGE_GAP);
    }
  }
  const root = document.documentElement;
  if (inset > 0) root.style.setProperty(TOAST_PAGE_INSET, `${Math.round(inset)}px`);
  else root.style.removeProperty(TOAST_PAGE_INSET);
}

// ── Watching ────────────────────────────────────────────────────────────────

/**
 * One observer: which surfaces `body` holds, each one's own position (a menu is placed a moment
 * after it is added), the conversations column, and the toasts.
 */
function watch() {
  if (!observer) return;
  const now = new Set<Element>(
    [...document.body.children].filter(
      (child) => child.id !== 'root' && !child.matches(NOT_A_SURFACE)
    )
  );
  const column = document.querySelector('[data-slot="sidebar"]');
  if (column) now.add(column);
  const toasts = document.querySelector('.Toastify');
  const same = now.size === watched.size && [...now].every((element) => watched.has(element));
  if (same && watched.size > 0 && toastsWatched === toasts) return;
  observer.disconnect();
  observer.observe(document.body, {
    childList: true,
    attributes: true,
    attributeFilter: ['class'],
  });
  for (const element of now) {
    observer.observe(element, {
      attributes: true,
      attributeFilter: ['style', 'class', 'data-state', 'hidden'],
      childList: true,
    });
  }
  if (toasts) observer.observe(toasts, { childList: true, subtree: true });
  // A menu or a popover that grows over the page (a submenu, a list that loads).
  sizes?.disconnect();
  for (const element of now) sizes?.observe(element);
  toastsWatched = toasts;
  watched = now;
}

function start() {
  if (observer || typeof MutationObserver === 'undefined') return;
  observer = new MutationObserver(() => {
    watch();
    look();
  });
  sizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => look());
  watched = new Set();
  toastsWatched = null;
  watch();
}

function stop() {
  observer?.disconnect();
  observer = null;
  sizes?.disconnect();
  sizes = null;
  watched = new Set();
  toastsWatched = null;
}

// ── For the page's slot (WebPageView) ───────────────────────────────────────

/**
 * A page is on screen in `slot`: it is shown there, unless something covers the slot already. Call
 * `moved` when the slot's box changed, and `release` when the panel stops showing the page.
 */
export function showPageIn(slot: PageSlot): { moved(): void; release(): void } {
  const covering: Covering = {
    slot,
    wanted: reasons.size > 0 || isCovered(slot.element),
    turn: 0,
    picture: null,
    still: null,
    hidden: false,
  };
  slots.set(slot.viewId, covering);
  start();
  slot.place();
  // A page that was not on screen yet has no picture: the slot starts as paper.
  if (covering.wanted) hidePage(covering);
  else void setVisible(slot.viewId, true);
  look();
  let released = false;
  return {
    moved: () => {
      if (!released) look();
    },
    release: () => {
      if (released) return;
      released = true;
      covering.turn += 1;
      covering.picture?.remove();
      covering.slot.element.removeAttribute('data-covered');
      if (slots.get(slot.viewId) === covering) slots.delete(slot.viewId);
      look();
      if (slots.size === 0) stop();
      tell();
    },
  };
}

// ── For the rest of the panel ───────────────────────────────────────────────

/**
 * Something in the panel needs the page's place: an area being selected, the panel's edge being
 * dragged, the list of places or a drop's layer lying over it. Returns the function that gives it back. Until then every page on screen is covered.
 */
export function coverPage(reason: 'area' | 'resize' | 'over'): () => void {
  const held = Symbol(reason);
  reasons.add(held);
  look();
  return () => {
    if (reasons.delete(held)) look();
  };
}

/** Whether the page is hidden behind its picture (or paper) now. */
export function isPageCovered(viewId: string): boolean {
  return slots.get(viewId)?.hidden === true;
}

/** Told when a page is covered or shown again. */
export function onPageCoverChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Resolves once the page is covered, with its picture (null where none could be taken), or at once
 * when the page is not on screen. Ask after `coverPage`. A selected area is cut from that picture,
 * and its attachment names the address and revision it was taken at.
 */
export function whenPageCovered(viewId: string): Promise<EmbeddedBrowserStill | null> {
  return new Promise((resolve) => {
    const check = () => {
      const covering = slots.get(viewId);
      if (covering?.wanted && !covering.hidden) return false;
      resolve(covering?.hidden ? covering.still : null);
      return true;
    };
    if (check()) return;
    const stopListening = onPageCoverChange(() => {
      if (check()) stopListening();
    });
  });
}

/** Resolves once nothing covers the page, so main may act in it again. At once when it is shown. */
export function whenPageShown(viewId: string): Promise<void> {
  return new Promise((resolve) => {
    const shown = () => {
      const covering = slots.get(viewId);
      return !covering || (!covering.wanted && !covering.hidden);
    };
    if (shown()) {
      resolve();
      return;
    }
    const stopListening = onPageCoverChange(() => {
      if (!shown()) return;
      stopListening();
      resolve();
    });
  });
}

/** Tests only. */
export function resetPageCoverForTests(): void {
  for (const covering of slots.values()) {
    covering.turn += 1;
    covering.picture?.remove();
  }
  slots.clear();
  reasons.clear();
  listeners.clear();
  stop();
  if (typeof document !== 'undefined') {
    document.documentElement.style.removeProperty(TOAST_PAGE_INSET);
  }
}
