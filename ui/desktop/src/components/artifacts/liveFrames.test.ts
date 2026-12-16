import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  expectedHeight,
  MAX_LIVE_FRAMES,
  MOUNT_AFTER_MS,
  rememberedHeight,
  rememberHeight,
  reportCut,
  resetLiveFramesForTests,
  watchFrame,
} from './liveFrames';

/**
 * A stand-in for the layout: each figure has a top, the window is 800px tall, and `scroll` tells
 * the observers what the browser would.
 */
const WINDOW = 800;
const TALL = 400;
let at = 0;
const observers: { margin: number; tell(): void }[] = [];

class Observer {
  private seen = new Map<Element, boolean | undefined>();
  readonly margin: number;
  constructor(
    private callback: (records: { target: Element; isIntersecting: boolean }[]) => void,
    { rootMargin }: { rootMargin: string }
  ) {
    this.margin = parseInt(rootMargin, 10) / 100;
    observers.push(this);
  }
  observe(target: Element) {
    this.seen.set(target, undefined);
  }
  unobserve(target: Element) {
    this.seen.delete(target);
  }
  disconnect() {
    this.seen.clear();
  }
  tell() {
    const records = [...this.seen].flatMap(([target, before]) => {
      const { top, bottom } = target.getBoundingClientRect();
      const room = this.margin * WINDOW;
      const isIntersecting = bottom > -room && top < WINDOW + room;
      this.seen.set(target, isIntersecting);
      return isIntersecting === before ? [] : [{ target, isIntersecting }];
    });
    if (records.length) this.callback(records);
  }
}

const scroll = (to: number) => {
  at = to;
  for (const observer of observers) observer.tell();
};
/** Enough frames for every waiting figure, and the wait before the first of them. */
const settle = () => vi.advanceTimersByTime(MOUNT_AFTER_MS + 16 * 20);

function figure(n: number, held = () => false) {
  const box = document.createElement('div');
  const top = n * 500;
  box.getBoundingClientRect = () =>
    ({ top: top - at, bottom: top + TALL - at, width: 700, height: TALL }) as DOMRect;
  document.body.append(box);
  const state = { n, box, live: false, visible: false, mounts: 0, stop: () => {} };
  state.stop = watchFrame({
    box,
    held,
    setLive(live) {
      state.live = live;
      if (live) state.mounts++;
    },
    setVisible(visible) {
      state.visible = visible;
    },
  });
  return state;
}
const live = (all: { n: number; live: boolean }[]) =>
  all.filter((each) => each.live).map((each) => each.n);

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('IntersectionObserver', Observer);
  vi.stubGlobal('innerHeight', WINDOW);
});
afterEach(() => {
  resetLiveFramesForTests();
  observers.length = 0;
  at = 0;
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('which figures are drawn', () => {
  it('draws what is near, after a moment, and never more than six', () => {
    const all = Array.from({ length: 30 }, (_, n) => figure(n));
    scroll(0);
    expect(live(all)).toEqual([]);
    settle();
    expect(live(all)).toEqual([0, 1, 2, 3]);
    const down = Array.from({ length: 36 }, (_, step) => step * 400);
    for (const to of [...down, ...[...down].reverse()]) {
      scroll(to);
      settle();
      expect(live(all).length).toBeLessThanOrEqual(MAX_LIVE_FRAMES);
      for (const each of all.filter(({ visible }) => visible)) expect(each.live).toBe(true);
    }
    expect(MAX_LIVE_FRAMES).toBe(6);
  });

  it('does not draw a figure that only passes by', () => {
    const all = Array.from({ length: 20 }, (_, n) => figure(n));
    for (let to = 0; to < 8000; to += 1600) {
      scroll(to);
      vi.advanceTimersByTime(MOUNT_AFTER_MS / 4);
    }
    scroll(0);
    settle();
    expect(all.filter(({ mounts }) => mounts > 0).map(({ n }) => n)).toEqual([0, 1, 2, 3]);
  });

  it('keeps one a person changed, and takes the farthest of them when one in view needs its place', () => {
    let changed = true;
    const all = Array.from({ length: 30 }, (_, n) => figure(n, () => n < 6 && changed));
    scroll(0);
    settle();
    scroll(1200);
    settle();
    expect(live(all)).toEqual([0, 1, 2, 3, 4, 5]);
    scroll(6000);
    settle();
    expect(live(all)).toHaveLength(6);
    for (const each of all.filter(({ visible }) => visible)) expect(each.live).toBe(true);
    expect(live(all), 'the farthest went first').not.toContain(0);
    changed = false;
    scroll(6600);
    settle();
    expect(live(all).every((n) => n > 5)).toBe(true);
  });

  it('gives up its place when it leaves the chat', () => {
    const all = Array.from({ length: 4 }, (_, n) => figure(n));
    scroll(0);
    settle();
    all[0].stop();
    scroll(0);
    settle();
    expect(live(all.slice(1))).toEqual([1, 2, 3]);
  });

  it('draws at once where nothing can be watched', () => {
    vi.stubGlobal('IntersectionObserver', undefined);
    const only = figure(40);
    expect(only).toMatchObject({ live: true, visible: true });
  });
});

describe('the place of a figure', () => {
  const size = { aspect: 0.58, minHeight: 320, maxHeight: 580 };

  it('is what the figure last took at this width', () => {
    expect(rememberedHeight('fig:a', 700)).toBeUndefined();
    rememberHeight('fig:a', 700, 431);
    expect(rememberedHeight('fig:a', 735)?.height).toBe(431);
    expect(rememberedHeight('fig:a', 760)).toBeUndefined();
    for (let n = 0; n < 500; n++) rememberHeight(`fig:n${n}`, 700, 300);
    expect(rememberedHeight('fig:a', 700)).toBeUndefined();
  });

  it('ends under the third figure when a report is cut, and never cuts three or fewer', () => {
    /** A report of this many figures, one under the other, each this tall. */
    const column = (figures: number, tall = 420) =>
      Array.from({ length: figures }, (_, i) => ({
        at: 80 + tall * (i + 1),
        hidden: figures - i - 1,
        shown: i + 1,
      }));
    for (const figures of [1, 2, 3]) expect(reportCut(column(figures)), `${figures}`).toBeNull();
    // However tall the three are, they are shown whole.
    expect(reportCut(column(3, 1400))).toBeNull();
    expect(reportCut(column(4))).toEqual({ at: 1340, hidden: 1, shown: 3 });
    expect(reportCut(column(10))).toEqual({ at: 1340, hidden: 7, shown: 3 });
    // Two figures side by side, where a window is wide: the cut is never under a fourth.
    const rows = [
      { at: 500, hidden: 3, shown: 2 },
      { at: 900, hidden: 1, shown: 4 },
      { at: 1300, hidden: 0, shown: 5 },
    ];
    expect(reportCut(rows)).toEqual(rows[0]);
    expect(reportCut([{ at: 500, hidden: 2, shown: 4 }])).toEqual({ at: 500, hidden: 2, shown: 4 });
    expect(reportCut([])).toBeNull();
  });

  it('is a guess from the style before that', () => {
    expect(expectedHeight({ kind: 'volcano' }, 760, size)).toBe(Math.round(760 * 0.58) + 48);
    expect(expectedHeight({ kind: 'volcano' }, 300, size)).toBe(320 + 48);
    expect(expectedHeight({}, 2000, size)).toBe(580 + 48);
    expect(expectedHeight({ kind: 'gauge' }, 760, size)).toBe(240);
    expect(expectedHeight({ kind: 'flowchart' }, 760, size)).toBe(360);
    expect(expectedHeight({ kind: 'custom' }, 760, size)).toBe(360);
    expect(expectedHeight({ kind: 'dashboard', report: true }, 760, size)).toBe(560);
  });
});
