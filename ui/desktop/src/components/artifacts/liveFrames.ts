import type { ReportCut } from './frameMessages';

/**
 * Which figures of the chat hold a live frame (artifacts.md 3.2, 3.3).
 *
 * A figure is a page of its own, so a chat with thirty of them keeps at most six drawn: the ones a
 * person sees and the ones nearest to them. A row is never taken away, only the frame in it, and
 * its box keeps the figure's height, so nothing moves while the chat scrolls.
 */

/** Per window. Not counted: the side panel's frame, and the hidden one Save draws for a moment. */
export const MAX_LIVE_FRAMES = 6;
/** A figure that only passes by is not drawn. */
export const MOUNT_AFTER_MS = 120;

export interface FrameSlot {
  box: HTMLElement;
  /** Focus is in it, text is selected in it, or a person changed it: it is kept when out of view. */
  held(): boolean;
  setLive(live: boolean): void;
  setVisible(visible: boolean): void;
}

interface Entry {
  slot: FrameSlot;
  root: Element | null;
  near: boolean;
  far: boolean;
  visible: boolean;
  live: boolean;
  timer?: number;
  /** Waited long enough; draws as soon as there is a place. */
  ready: boolean;
}

interface Watch {
  entries: Map<Element, Entry>;
  near: IntersectionObserver;
  far: IntersectionObserver;
  view: IntersectionObserver;
}

const watches = new Map<Element | null, Watch>();
const all = new Set<Entry>();
let frame: number | undefined;

const VIEWPORT = '[data-radix-scroll-area-viewport]';

function watchOf(root: Element | null): Watch {
  const known = watches.get(root);
  if (known) return known;
  const entries = new Map<Element, Entry>();
  const observe = (margin: number, change: (entry: Entry, inside: boolean) => void) =>
    new IntersectionObserver(
      (records) => {
        for (const record of records) {
          const entry = entries.get(record.target);
          if (entry) change(entry, record.isIntersecting);
        }
        settle();
      },
      { root, rootMargin: `${margin}% 0px` }
    );
  const watch: Watch = {
    entries,
    near: observe(100, (entry, inside) => {
      if (entry.near === inside) return;
      entry.near = inside;
      window.clearTimeout(entry.timer);
      entry.ready = entry.ready && inside;
      if (inside && !entry.live)
        entry.timer = window.setTimeout(() => {
          entry.ready = true;
          settle();
        }, MOUNT_AFTER_MS);
    }),
    far: observe(300, (entry, inside) => {
      entry.far = inside;
    }),
    view: observe(0, (entry, inside) => {
      if (entry.visible === inside) return;
      entry.visible = inside;
      entry.slot.setVisible(inside);
    }),
  };
  watches.set(root, watch);
  return watch;
}

/** How far a box is from what a person sees, in px; one that is not laid out is farthest. */
function distance({ slot, root }: Entry): number {
  const box = slot.box.getBoundingClientRect();
  if (!box.width && !box.height) return Infinity;
  const seen = root?.getBoundingClientRect() ?? { top: 0, bottom: window.innerHeight };
  return Math.max(0, seen.top - box.bottom, box.top - seen.bottom);
}

function setLive(entry: Entry, live: boolean) {
  if (entry.live === live) return;
  entry.live = live;
  entry.ready = false;
  entry.slot.setLive(live);
}

const liveNow = () => [...all].filter((entry) => entry.live);

/** A live frame to give up for `wanted`, the farthest first, or undefined when all must stay. */
function giveUp(wanted: Entry): Entry | undefined {
  const hidden = liveNow()
    .filter((entry) => !entry.visible)
    .map((entry) => ({ entry, away: distance(entry), held: entry.slot.held() }))
    .sort((a, b) => b.away - a.away);
  const away = distance(wanted);
  const free = hidden.find((each) => !each.held && (wanted.visible || each.away > away));
  if (free) return free.entry;
  // Six figures someone zoomed or opened the table of, all out of view: the one in view wins over
  // the farthest of them, except the one the keyboard is in.
  if (!wanted.visible) return undefined;
  return hidden.find(({ entry }) => !entry.slot.box.contains(document.activeElement))?.entry;
}

/** One pass: what is past the far edge goes, then one waiting figure is drawn. */
function pass() {
  frame = undefined;
  for (const entry of all)
    if (entry.live && !entry.far && !entry.near && !entry.visible && !entry.slot.held())
      setLive(entry, false);
  const waiting = [...all]
    .filter((entry) => entry.ready && !entry.live && entry.near)
    .map((entry) => ({ entry, away: distance(entry) }))
    .sort((a, b) => Number(b.entry.visible) - Number(a.entry.visible) || a.away - b.away);
  for (const { entry } of waiting) {
    if (liveNow().length >= MAX_LIVE_FRAMES) {
      const other = giveUp(entry);
      if (!other) continue;
      setLive(other, false);
      other.ready = other.near; // it draws again when there is a place
    }
    setLive(entry, true);
    if (waiting.length > 1) settle();
    return;
  }
}

function settle() {
  frame ??= requestAnimationFrame(pass);
}

/** Watches a figure's box until the returned function is called. */
export function watchFrame(slot: FrameSlot): () => void {
  if (typeof IntersectionObserver !== 'function') {
    slot.setVisible(true);
    slot.setLive(true);
    return () => {};
  }
  const root = slot.box.closest(VIEWPORT);
  const watch = watchOf(root);
  const entry: Entry = {
    slot,
    root,
    near: false,
    far: false,
    visible: false,
    live: false,
    ready: false,
  };
  watch.entries.set(slot.box, entry);
  all.add(entry);
  const observers = [watch.near, watch.far, watch.view];
  for (const observer of observers) observer.observe(slot.box);
  return () => {
    window.clearTimeout(entry.timer);
    for (const observer of observers) observer.unobserve(slot.box);
    watch.entries.delete(slot.box);
    all.delete(entry);
    if (!watch.entries.size) {
      for (const observer of observers) observer.disconnect();
      watches.delete(root);
    }
    if (all.size) settle();
  };
}

// The height of a figure, so its place is the right size before it is drawn again.

interface Height {
  width: number;
  height: number;
  /** A report's: where it may be cut. */
  cuts?: readonly ReportCut[];
}
const heights = new Map<string, Height>();
const MAX_HEIGHTS = 500;
const SAME_WIDTH = 40;

export function rememberHeight(
  key: string,
  width: number,
  height: number,
  cuts?: readonly ReportCut[]
) {
  heights.delete(key);
  heights.set(key, { width, height, cuts });
  if (heights.size > MAX_HEIGHTS) heights.delete(heights.keys().next().value!);
}

/** The height a figure last had at about this width. */
export function rememberedHeight(key: string, width: number): Height | undefined {
  const known = heights.get(key);
  return known && Math.abs(known.width - width) <= SAME_WIDTH ? known : undefined;
}

/** A figure at this size is shown whole; a taller one is cut and opens beside the chat. */
export const TALLEST_WHOLE = 720;
export const CUT_HEIGHT = 560;
/** A tall report shows this many figures in an answer, and the rest open under them. */
export const REPORT_SHOWS = 3;

/**
 * Where a tall report is cut in an answer: under its third figure, or the last whole row before
 * it. Null when no figure would be hidden, so a report of three figures or fewer is shown whole.
 */
export function reportCut(cuts: readonly ReportCut[]): ReportCut | null {
  const fits = cuts.filter(({ shown }) => shown <= REPORT_SHOWS);
  const cut = fits[fits.length - 1] ?? cuts[0];
  return !cut || cut.hidden === 0 ? null : cut;
}

const DIAGRAMS = new Set([
  'mermaid',
  'flowchart',
  'gantt',
  'sequence',
  'mindmap',
  'timeline',
  'er_diagram',
  'state_diagram',
  'class_diagram',
]);

/** The place a figure is given before it was ever drawn, from the style file's own sizes. */
export function expectedHeight(
  { kind, report = false }: { kind?: string; report?: boolean },
  width: number,
  size: { aspect: number; minHeight: number; maxHeight: number }
): number {
  if (report) return CUT_HEIGHT;
  if (kind === 'gauge') return 240;
  if (kind === 'custom' || (kind && DIAGRAMS.has(kind))) return 360;
  // The plot, its names and its key.
  return Math.round(Math.min(size.maxHeight, Math.max(size.minHeight, width * size.aspect))) + 48;
}

export function resetLiveFramesForTests() {
  if (frame !== undefined) cancelAnimationFrame(frame);
  frame = undefined;
  for (const watch of watches.values())
    for (const observer of [watch.near, watch.far, watch.view]) observer.disconnect();
  watches.clear();
  all.clear();
  heights.clear();
}
