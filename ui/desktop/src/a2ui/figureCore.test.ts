// @vitest-environment node
/**
 * The figure core and the look layer on their own, with no DOM.
 *
 * `figure-core.mjs` is the arithmetic every HTML figure and the app's own charts share: text sizes,
 * ticks, label placement, what the pointer is near and the colors of each family and mode.
 * `look.mjs` turns the look a model or a person asks for into styles, and `look-cases.json` is the
 * table Rust's `look.rs` runs too, so the two languages cannot drift apart.
 *
 * Widths here come from a plain rule (a character is 0.55 of the size): the checks need order and
 * room, not pixels. Pixels are `figures.browser.test.ts`'s.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  figureCore,
  type FigureCore,
  type FigureStyle,
  type Look,
  type Mode,
} from '../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import { contrast, deltaE00, luminance, simulateCvd } from '../../scripts/lib/theme-tokens.mjs';

const FIGURE = resolve(
  dirname(fileURLToPath(import.meta.url)),
  '../../../../crates/biorouter-mcp/src/autovisualiser/figure'
);
const UI = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const read = <T>(name: string): T => JSON.parse(readFileSync(resolve(FIGURE, name), 'utf8')) as T;

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Env = { mode: Mode; colors: Look & { defaultColors: Look['colors'] } };
type Style = Record<string, Json>;
interface Binding {
  labels: Json;
  groups: string[];
  text(px: number): number;
  width(available: number): number;
  height(width: number, natural: number): number;
  gap(share: number): number;
  colors(names: string[], roles?: string[]): string[];
  style(type: string, i: number | null, base: Style): Style;
  key(entries: KeyEntry[]): KeyEntry[];
  singled(type: string): Set<number>;
}
type KeyEntry = { name: string; group?: string; color: string; mark?: string };
interface Normalized {
  look: Json;
  issues: { say: string }[];
}
interface LookLayer {
  normalize(look: unknown): Normalized;
  canonical(look: Json): Json;
  merge(stored: Json, next: Json, issues?: { say: string }[]): Json;
  uncover(look: Json, chosen: string[]): Json;
  bind(look: Json, kind: string, payload: unknown, env: Env): Binding;
  check(look: Json, kind: string, payload: unknown, env: Env[]): { canonical?: Json; say: string };
  lch(hex: string): [number, number, number];
  offers(kind: string, payload: unknown): string[];
}
type LookCases = {
  payloads: Record<string, unknown>;
  cases: {
    name: string;
    kind: string;
    payload: string;
    look: Json;
    canonical: Json;
    say: string;
    labels?: Json;
    frame?: Json;
    colors?: string[];
    key?: Json;
    styles: { type: string; i: number; base: Style; mode: Mode; out: Style }[];
  }[];
  merges: { name: string; stored: Json; next: Json; merged: Json; say?: string[] }[];
};
type ThemeFile = { default: Record<Mode, { tokens: Record<string, string> }> };

const S = read<FigureStyle>('figure-style.json');
const W = read<Json>('look-words.json');
const A = read<Json>('look-adapters.json');
const T = read<LookCases>('look-cases.json');
// The page runs look.mjs as a plain script; here it is the module it is written as. It has no
// type declarations of its own, so it is imported by address and typed by what this file uses.
const { lookLayer } = (await import(
  /* @vite-ignore */ pathToFileURL(resolve(FIGURE, 'look.mjs')).href
)) as { lookLayer: (words: Json, style: FigureStyle, adapters: Json) => LookLayer };
const LL = lookLayer(W, S, A);

const measure = (text: string, size: number) => String(text).length * size * 0.55;
const C: FigureCore = figureCore(S, measure);
const FAMILIES = ['parchment', 'alma-mater', 'roche-limit'] as const;
const MODES = ['light', 'dark'] as const;
const env = (mode: Mode): Env => {
  const L = figureCore(S, () => 0).look('parchment', mode);
  return { mode, colors: { ...L, defaultColors: L.colors } };
};

/** One object merged over another, as a quick look is laid over the style. */
const merge = (a: unknown, b: unknown): unknown =>
  b && typeof b === 'object' && !Array.isArray(b) && a && typeof a === 'object' && !Array.isArray(a)
    ? Object.fromEntries(
        [...new Set([...Object.keys(a), ...Object.keys(b)])].map((k) => [
          k,
          k in b ? merge((a as Style)[k], (b as Style)[k]) : (a as Style)[k],
        ])
      )
    : (b ?? a);
/** Every leaf's path, to compare the shape of two styles. */
const shape = (v: unknown, at = ''): string[] =>
  v && typeof v === 'object' && !Array.isArray(v)
    ? Object.entries(v).flatMap(([k, x]) => shape(x, at ? `${at}.${k}` : k))
    : [at];

describe('figure core', () => {
  it('steps its sizes with the width, as the style file says', () => {
    expect([C.textSize(360), C.textSize(720), C.textSize(1000)]).toEqual([15, 18, 20]);
    expect(C.titleSize(720)).toBe(C.textSize(720));
    expect([C.diameter(100), C.diameter(1000), C.diameter(5000)]).toEqual([9.5, 7.5, 4.5]);
    expect(C.diameter(1000, 360)).toBeLessThan(C.diameter(1000, 720));
  });

  it('gives round ticks and one form for every number', () => {
    const t = C.ticks(0, 63, 400, 72);
    expect(t.values.every((v) => v % 10 === 0 || v % 5 === 0 || v % 2 === 0)).toBe(true);
    expect(t.text[0]).toBe('0');
    expect(C.format(-2.31, 0.01)).toBe('−2.31');
    expect(C.parts('log2 Fold Change')).toEqual([
      { text: 'log' },
      { text: '2', sub: 1 },
      { text: ' Fold Change' },
    ]);
  });

  it('gives an axis at least three ticks when their numbers fit', () => {
    // A step of 5 gives 0 and 5 over bars that reach 9.
    expect(C.ticks(0, 9.1, 230, 72).text).toEqual(['0', '2', '4', '6', '8']);
    for (const [low, high] of [
      [0, 9.1],
      [-3.7, 4.4],
      [0, 0.00042],
      [100, 1900],
    ])
      for (const length of [240, 320, 560, 1000])
        expect(C.ticks(low, high, length, 72).values.length).toBeGreaterThanOrEqual(3);
    // Where a finer step would print numbers over each other, the round step stays.
    expect(C.ticks(0, 9.1, 60, 72, () => 22).text).toEqual(['0', '5']);
    // An axis too short for three numbers that do not touch, beside long names on a phone, keeps two.
    const room = (t: string) => C.widthOf(t, 16) + 12;
    expect(C.ticks(0, 19, 64, 130, room).text).toEqual(['0', '10']);
    expect(C.ticks(0, 19, 120, 130, room).text).toEqual(['0', '5', '10', '15']);
  });

  it('draws no grid and leaves room for both axis titles', () => {
    const a = C.layout({
      width: 700,
      height: 400,
      size: 18,
      x: { domain: [0, 10], title: 'Dose (mg)' },
      y: { domain: [0, 1], title: 'Response (Fraction)' },
    });
    expect(a.grid).toBe(false);
    expect(a.plot.left).toBeGreaterThan(18);
    expect(a.plot.bottom).toBeLessThan(400 - 18);
    expect(a.xTitle.length && a.yTitle.length).toBeTruthy();
  });

  it('keeps names off thresholds, other marks and each other', () => {
    expect(
      C.crosses(
        [10, 10, 50, 30],
        [
          { x: 0, y: 20 },
          { x: 100, y: 20 },
        ]
      )
    ).toBe(true);
    expect(
      C.crosses(
        [10, 10, 50, 30],
        [
          { x: 0, y: 60 },
          { x: 100, y: 60 },
        ]
      )
    ).toBe(false);
    const plot = { left: 40, right: 640, top: 0, bottom: 400 };
    const rule: [{ x: number; y: number }, { x: number; y: number }] = [
      { x: 200, y: 0 },
      { x: 200, y: 400 },
    ];
    const picks = Array.from({ length: 12 }, (_, i) => ({
      name: 'GENE' + i,
      x: 190 + (i % 3) * 6,
      y: 40 + i * 26,
      r: 4,
    }));
    const placed = C.placeNames(picks, picks, 18, plot, { lines: [rule] });
    expect(placed.length).toBeGreaterThan(0);
    expect(placed.length).toBeLessThanOrEqual(S.marks.namesUpTo);
    expect(placed.every((p) => !C.crosses(p.box, rule, 0))).toBe(true);
    const apart = (p: number[], q: number[]) =>
      p[2] < q[0] || q[2] < p[0] || p[3] < q[1] || q[3] < p[1];
    expect(placed.every((p, i) => placed.every((q, j) => i === j || apart(p.box, q.box)))).toBe(
      true
    );
    expect(
      placed.every((p) =>
        picks.every(
          (m) =>
            m === p.mark ||
            p.box[2] < m.x - m.r ||
            p.box[0] > m.x + m.r ||
            p.box[3] < m.y - m.r ||
            p.box[1] > m.y + m.r
        )
      )
    ).toBe(true);
  });

  it('finds what the pointer is on, and puts a reading beside what it reads', () => {
    const marks = [
      { x: 100, y: 100, r: 4 },
      { box: [200, 50, 240, 300] as [number, number, number, number], x: 220, y: 50 },
      { x: 400, y: 100, inside: (x: number, y: number) => x > 380 && x < 420 && y > 80 && y < 120 },
    ];
    expect(C.nearest(marks, 104, 103)).toBe(0);
    expect(C.nearest(marks, 230, 280)).toBe(1);
    expect(C.nearest(marks, 415, 85)).toBe(2);
    expect(C.nearest(marks, 300, 300)).toBe(-1);
    const plot = { left: 40, right: 640, top: 0, bottom: 400 };
    const spot = C.placeLabel(120, 40, [300, 100, 340, 380], {
      plot,
      width: 680,
      size: 18,
      kind: 'up',
    });
    expect(spot[0] < 340 && spot[0] + 120 > 300 && spot[1] < 380 && spot[1] + 40 > 100).toBe(false);
    const full = C.placeLabel(300, 40, [40, 2, 640, 30], {
      plot,
      width: 640,
      size: 18,
      kind: 'along',
      hides: (_x, y) => (y < 200 ? 5 : 0),
    });
    expect(full.far).toBe(true);
    const cell = C.placeLabel(80, 40, [100, 100, 140, 130], {
      plot,
      width: 680,
      size: 18,
      kind: 'cell',
    });
    expect(cell[1] + 40 <= 100 || cell[1] >= 130).toBe(true);
  });

  it.each(MODES)(
    'fills a mark a step nearer the ground with an edge of its own hue, %s',
    (mode) => {
      const L = C.look('parchment', mode);
      const b = L.body(L.series[0]);
      expect(b.fill).not.toBe(L.series[0]);
      expect(b.stroke).toBe(L.edgeOf(L.series[0]));
      expect(b['stroke-width']).toBe(S.marks.areaEdge);
      expect(L.body(L.series[0], true).fill).not.toBe(b.fill);
      expect(L.body(L.other).fill).toBe(L.otherArea);
      expect(L.dot(L.other).fill).toBe(L.otherPoint);
      expect(L.lineOf(L.series[1])).toBe(L.lines[1]);
      expect(C.look('parchment', mode, 'panel').ground).toBe(S.families.parchment[mode].panel);
    }
  );

  it('turns series past ten gray and lets a quiet name use up no color', () => {
    const L = C.look('parchment', 'light');
    const twelve = L.colors(Array.from({ length: 12 }, (_, k) => 'S' + k));
    expect(twelve.slice(10)).toEqual([S.modes.light.other, S.modes.light.other]);
    expect(new Set(L.colors(Array.from({ length: 10 }, (_, k) => 'S' + k))).size).toBe(10);
    expect(L.colors(['Other', 'Cases', 'Controls'])).toEqual([
      S.modes.light.other,
      ...S.modes.light.series.slice(0, 2),
    ]);
  });

  const long = [
    'Healthy controls',
    'Clinically isolated syndrome',
    'Relapsing remitting',
    'Secondary progressive',
    'Primary progressive',
    'Radiologically isolated',
    'Neuromyelitis optica',
    'MOG antibody disease',
  ];
  const patients = Array.from({ length: 25 }, (_, i) => 'Patient ' + (i + 1));
  // The names of a live check: twelve groups, each with a long description.
  const longNames = [
    'high-dose untreated cohort',
    'low-dose treated cohort',
    'placebo-controlled baseline cohort',
    'extended follow-up responder cohort',
    'early-onset non-responder cohort',
    'late-onset combination therapy cohort',
    'pediatric standard-of-care cohort',
    'elderly reduced-dose cohort',
    'high-risk adjuvant therapy cohort',
    'low-risk observation-only cohort',
    'crossover rescue therapy cohort',
    'maintenance-phase long-term cohort',
  ].map((d, i) => `Group ${i + 1} ${d}`);
  it.each([
    [['Healthy', 'Stage I', 'Stage II', 'Stage III'], 700, 18],
    [long, 700, 18],
    [long, 360, 22.5],
    [patients, 360, 15],
    [patients, 1000, 20],
    [['Supercalifragilistic', 'B', 'Cardiomyopathy'], 300, 18],
  ] as const)('prints names along the bottom apart and inside (%#)', (names, width, size) => {
    const L = C.layout({
      width,
      height: 400,
      size,
      x: { names: [...names], title: 'Group' },
      y: { domain: [0, 10], title: 'Value (au)' },
    });
    const t = L.xTicks;
    const printed = names
      .map((n, i) => ({
        w: C.widthOf(n, size),
        x: t.at?.[i] ?? L.x(i),
        row: t.dodge?.[i] ?? 0,
        on: [t.text[i]].flat().length > 0,
      }))
      .filter((p) => p.on);
    const apart = printed.every((p, k) =>
      printed
        .slice(0, k)
        .every(
          (q) =>
            q.row !== p.row ||
            Math.abs(p.x - q.x) >= (p.w + q.w) / 2 + (t.dodge ? 10 : 0) - 0.01 ||
            !t.dodge
        )
    );
    const inside =
      !t.dodge || printed.every((p) => p.x - p.w / 2 >= -0.01 && p.x + p.w / 2 <= width + 0.01);
    expect(apart && inside).toBe(true);
    expect(printed.length).toBeGreaterThanOrEqual(1);
    expect(Math.max(0, ...(t.dodge ?? [0]))).toBeLessThanOrEqual(2);
    // Turned names are apart across their slope, and the first stays inside the figure.
    if (t.turn) {
      const r = (t.turn * Math.PI) / 180;
      const kept = printed.map((p) => p.x);
      kept.forEach(
        (x, k) =>
          k &&
          expect((x - kept[k - 1]) * Math.sin(r)).toBeGreaterThanOrEqual(
            S.axis.turnClear * size - 0.01
          )
      );
      expect(printed[0].x - printed[0].w * Math.cos(r)).toBeGreaterThanOrEqual(0);
    }
    // A name is left out only where even upright names would touch, and then the figure says so.
    if (printed.length < names.length) expect(t.note).toMatch(/is printed, for room/);
  });

  it('keeps names that fit in one row and thins 25 names on a phone', () => {
    const fits = C.layout({
      width: 700,
      height: 400,
      size: 18,
      x: { names: ['Healthy', 'Stage I', 'Stage II', 'Stage III'], title: 'Stage' },
      y: { domain: [0, 1], title: 'Value' },
    });
    expect(fits.xTicks.dodge).toBeUndefined();
    const phone = C.layout({
      width: 360,
      height: 400,
      size: 15,
      x: { names: patients, title: 'Group' },
      y: { domain: [0, 1], title: 'Value' },
    });
    // Even upright, 25 names do not clear each other on a phone: every second is printed, and the figure says so.
    expect(phone.xTicks.turn).toBe(90);
    expect(phone.xTicks.every).toBe(2);
    expect(phone.xTicks.note).toMatch(/^Every second name along the bottom is printed, for room/);
  });

  it('turns a dozen names it cannot wrap, prints every one, and keeps the plot its height', () => {
    const dozen = Array.from({ length: 12 }, (_, i) => 'Group ' + (i + 1));
    for (const [width, size, groups] of [
      [360, 14, dozen],
      [760, 16, patients],
    ] as const) {
      const spec = {
        width,
        height: 360,
        size,
        y: { domain: [0, 10] as [number, number], title: 'Value' },
      };
      const flat = C.layout({ ...spec, x: { names: ['A', 'B', 'C'] } });
      const L = C.layout({ ...spec, x: { names: [...groups] } });
      const t = L.xTicks;
      expect(t.dodge, `${width}px`).toBeUndefined();
      // 45° is enough where neighbours stand far enough apart at that angle.
      expect(t.turn, `${width}px`).toBe(S.axis.turn);
      expect(t.every ?? 1).toBe(1);
      expect(t.note).toBeUndefined();
      // Every name is printed, and neighbours, turned, stand clear of each other.
      expect(groups.every((_, i) => [t.text[i]].flat().join('') === groups[i])).toBe(true);
      const pitch = L.x(1) - L.x(0),
        r = (t.turn! * Math.PI) / 180;
      expect(pitch * Math.sin(r)).toBeGreaterThanOrEqual(S.axis.turnClear * size - 0.01);
      // The first name runs down to the left of its tick and stays inside the figure.
      expect(L.x(0) - C.widthOf(groups[0], size) * Math.cos(r)).toBeGreaterThanOrEqual(0);
      // Drawn as tall as it asks, the plot is as tall as with one row of names.
      expect(L.grow).toBeGreaterThan(0);
      const grown = C.layout({ ...spec, height: spec.height + L.grow, x: { names: [...groups] } });
      expect(grown.plot.bottom - grown.plot.top).toBe(flat.plot.bottom - flat.plot.top);
    }
    // Closer together, the same names turn steeper, so that they still stand clear, and every one is still printed.
    const steep = C.layout({
      width: 280,
      height: 360,
      size: 14,
      y: { domain: [0, 10], title: 'Value' },
      x: { names: [...dozen] },
    });
    const pitch = steep.x(1) - steep.x(0);
    expect(steep.xTicks.turn).toBeGreaterThan(S.axis.turn);
    expect(steep.xTicks.turn).toBeLessThan(90);
    expect(steep.xTicks.turn).toBe(C.turnOf(pitch, 14));
    expect(pitch * Math.sin((steep.xTicks.turn! * Math.PI) / 180)).toBeGreaterThanOrEqual(
      S.axis.turnClear * 14 - 0.01
    );
    expect(steep.xTicks.every ?? 1).toBe(1);
    expect(steep.xTicks.note).toBeUndefined();
  });

  // Twelve long names down the side of a phone-wide chart wrapped to four lines each in a third of the width, so every row
  // was four lines tall and the answer cut the figure after five of them.
  it('gives long names down the side the width for two lines each, so the rows stay tight', () => {
    const value = { domain: [0, 100] as [number, number], title: 'Value' };
    // The figure in an answer in a window 360px wide.
    const narrow = C.layout({
      width: 300,
      height: 320,
      size: 15,
      x: value,
      y: { names: longNames },
    });
    expect(narrow.yTicks.text.map((t) => [t].flat().length)).toEqual(longNames.map(() => 2));
    expect(narrow.yTicks.text.map((t) => [t].flat().join(' '))).toEqual(longNames);
    // Rows two lines tall: the figure is shorter than the height an answer shows whole.
    expect(narrow.needs).toBeLessThanOrEqual(600);
    expect(narrow.plot.right - narrow.plot.left).toBeGreaterThan(4 * 15 - 1);
    // On that short axis the numbers still stand apart.
    const xs = narrow.xTicks.values.map(narrow.x),
      ws = narrow.xTicks.text.map((t) => C.widthOf([t].flat().join(''), 15));
    xs.forEach(
      (x, i) => i && expect(x - xs[i - 1]).toBeGreaterThan((ws[i] + ws[i - 1]) / 2 + 15 / 2)
    );
    // Names that take two lines in a third of the width keep it, so a wide figure is as it was.
    const wide = C.layout({ width: 760, height: 441, size: 18, x: value, y: { names: longNames } });
    expect(wide.yTicks.text).toEqual(longNames.map((n) => C.wrap(n, 760 * 0.36, 18).lines));
    // With too little room for two lines, the names still take what makes the rows least tall, and the plot keeps its room.
    const tight = C.layout({
      width: 280,
      height: 320,
      size: 15,
      x: value,
      y: { names: longNames },
    });
    const row = (text: string[][]) => {
      const halves = text.map((t) => (t.length * 15 * 1.25) / 2);
      const apart = halves.map((h, i) => h + Math.max(halves[i - 1] ?? h, halves[i + 1] ?? h));
      return Math.max(...apart) + 15 * 0.25;
    };
    const frame = 320 - (tight.plot.bottom - tight.plot.top);
    const third = longNames.map((n) => C.wrap(n, 280 * 0.36, 15).lines);
    expect(tight.needs).toBeLessThan(frame + longNames.length * row(third));
    expect(tight.plot.right - tight.plot.left).toBeGreaterThan(4 * 15 - 1);
  });

  // Bars stood up by request, twelve long names under them: turned less than upright, the first names took so much room
  // to the left that every second name was left out, where hanging straight down all of them fit.
  it('hangs long names straight down rather than leave any out', () => {
    const L = C.layout({
      width: 344,
      height: 320,
      size: 15,
      x: { names: longNames },
      y: { domain: [0, 100], title: 'Value' },
    });
    expect(L.xTicks.turn).toBe(90);
    expect(L.xTicks.every ?? 1).toBe(1);
    expect(L.xTicks.note).toBeUndefined();
    expect(L.xTicks.text.map((t) => [t].flat().join(' '))).toEqual(longNames);
    expect(L.x(1) - L.x(0)).toBeGreaterThanOrEqual(S.axis.turnClear * 15);
  });

  it('reads a run of times or doses as a scale, and numbered groups as names', () => {
    const run = (labels: string[]) => C.runOf(labels);
    expect(run(Array.from({ length: 12 }, (_, i) => 'Group ' + (i + 1)))).toBeNull();
    expect(run(['Sample 1', 'Sample 2', 'Sample 3'])).toBeNull();
    expect(run(['Patient 1', 'Patient 2', 'Patient 3'])).toBeNull();
    for (const labels of [
      ['Week 0', 'Week 4', 'Week 12'],
      ['Day 1', 'Day 3', 'Day 7'],
      ['T1', 'T2', 'T3'],
      ['50 mg', '100 mg', '200 mg'],
      ['2022', '2023', '2024'],
      ['2024-01-01', '2024-02-01'],
      ['1', '2', '3'],
    ])
      expect(run(labels)?.labels, labels.join()).toEqual(labels);
  });

  it('draws a quick look through the same core', () => {
    const other = merge(S, S.quick.other) as FigureStyle;
    expect(figureCore(other, measure).look('alma-mater', 'dark').series[0]).toBe(
      other.modes.dark.series[0]
    );
    expect(other.modes.dark.series[0]).not.toBe(S.modes.dark.series[0]);
  });
});

describe('figure style', () => {
  it('has the three quick looks, each naming only keys that exist', () => {
    expect(S.version).toBe(2);
    const keys = new Set(shape({ ...S, quick: null }));
    for (const name of ['larger', 'fewer', 'other'] as const) {
      expect(S.quick[name]).toBeTruthy();
      for (const key of shape(S.quick[name]))
        expect(
          keys.has(key) ||
            [...keys].some((x) => x.startsWith(key + '.')) ||
            /^type\.(text|title)$/.test(key),
          `quick.${name} names ${key}`
        ).toBe(true);
    }
  });

  it.each(MODES)('has ten series of hex colors in %s, and text that never shrinks', (mode) => {
    const M = S.modes[mode];
    const Q = S.quick.other.modes[mode];
    expect([M.series.length, M.lines.length, Q.series.length, Q.lines.length]).toEqual([
      10, 10, 10, 10,
    ]);
    expect([S.dash.length, S.shape.length]).toEqual([10, 10]);
    for (const [key, value] of Object.entries(M))
      for (const color of [value].flat()) expect(color, key).toMatch(/^#[0-9A-Fa-f]{6}$/);
    for (const key of ['text', 'title'] as const)
      expect(S.type[key].every((s, i, l) => s.size >= 15 && (!i || s.size >= l[i - 1].size))).toBe(
        true
      );
  });

  it.each(FAMILIES)("takes %s's grounds and inks from the app's own tokens", async (family) => {
    const theme = (
      (await import(
        /* @vite-ignore */ pathToFileURL(resolve(UI, `themes/${family}.theme.mjs`)).href
      )) as ThemeFile
    ).default;
    for (const mode of MODES) {
      const tokens = theme[mode].tokens;
      const F = S.families[family][mode] as Record<string, string>;
      for (const [mine, app] of [
        // The chat area's own canvas is the page's default ground (shell.css).
        ['ground', 'background-default'],
        ['panel', 'background-default'],
        ['ink', 'text-default'],
        ['muted', 'text-muted'],
      ])
        expect(F[mine].toLowerCase(), `${mode} ${mine}`).toBe(tokens[app].toLowerCase());
    }
  });
});

describe('figure colors', () => {
  // Each floor is a little under what was measured on 2026-12-14, so a later palette can only be as
  // calm and no weaker.
  const FLOOR = {
    line: 3,
    point: 3,
    first2: 38,
    first4: 12,
    regions: 9,
    ends: 34,
    label: 4.5,
    chroma: 0.125,
    endsApart: 1.6,
  };
  const VISIONS = ['normal', 'protan', 'deutan', 'tritan'] as const;
  const PLACES = ['chat', 'panel'] as const;
  const places = FAMILIES.flatMap((family) =>
    MODES.flatMap((mode) => PLACES.map((place) => [family, mode, place] as const))
  );
  it.each(places)('%s %s %s reads and keeps colors apart', (family, mode, place) => {
    const L = C.look(family, mode, place);
    const g = L.ground;
    const low: string[] = [];
    const floor = (value: number, least: number, what: string) => {
      if (!(value >= least)) low.push(`${what}: ${value.toFixed(2)} under ${least}`);
    };
    L.lines.forEach((c, i) => floor(contrast(c, g), FLOOR.line, `line ${i + 1}`));
    L.series.forEach((c, i) =>
      floor(Math.max(contrast(c, g), contrast(L.edgeOf(c), g)), FLOOR.point, `point ${i + 1}`)
    );
    floor(contrast(L.ink, g), 7, 'ink');
    floor(contrast(L.muted, g), 4.5, 'caption text');
    const fills = [
      ...[...L.series, L.other].flatMap((c) => [L.body(c).fill, L.body(c, true).fill]),
      ...Array.from({ length: 21 }, (_, i) => L.ramp(i / 20)),
      ...Array.from({ length: 41 }, (_, i) => L.diverge(i / 20 - 1)),
    ];
    for (const fill of fills) floor(contrast(L.inkOn(fill), fill), FLOOR.label, `label on ${fill}`);
    const lum = (fn: (t: number) => string) =>
      Array.from({ length: 21 }, (_, i) => luminance(fn(i / 20)));
    const oneWay = (v: number[]) =>
      v.every(
        (y, i) =>
          !i ||
          Math.sign(y - v[i - 1]) === Math.sign(v[v.length - 1] - v[0]) ||
          Math.abs(y - v[i - 1]) < 1e-6
      );
    if (!oneWay(lum(L.ramp))) low.push('the ramp turns back');
    if (!oneWay(lum((t) => L.diverge(t))) || !oneWay(lum((t) => L.diverge(-t))))
      low.push('a side of the diverging ramp turns back');
    if (!(Math.abs(contrast(L.diverge(-1), g) - contrast(L.diverge(1), g)) < FLOOR.endsApart))
      low.push('the diverging ends differ in strength');
    for (const vision of VISIONS) {
      const seen = (c: string) => (vision === 'normal' ? c : simulateCvd(c, vision));
      const least = (list: string[]) =>
        Math.min(
          ...list.flatMap((a, i) => list.slice(i + 1).map((b) => deltaE00(seen(a), seen(b))))
        );
      floor(
        deltaE00(seen(L.series[0]), seen(L.series[1])),
        FLOOR.first2,
        `${vision}: first two apart`
      );
      floor(least(L.series.slice(0, 4)), FLOOR.first4, `${vision}: first four apart`);
      floor(
        least(L.series.slice(0, 4).map((c) => L.body(c, true).fill)),
        FLOOR.regions,
        `${vision}: four regions apart`
      );
      floor(deltaE00(seen(L.diverge(-1)), seen(L.diverge(1))), FLOOR.ends, `${vision}: ends apart`);
    }
    // Never a plain primary: pure red is 0.26 in OKLCH, pure blue 0.31.
    for (const c of L.series) floor(FLOOR.chroma - LL.lch(c)[1], 0, `${c} chroma`);
    expect(low).toEqual([]);
  });
});

// Round 3 of the figure acceptance: two custom views threw "h.slice is not a function" when a model
// gave the color helpers rgb(), a CSS name or a figure variable, and the figure drew nothing.
describe('a color a script writes', () => {
  const blue = '#3B6FB6';
  it.each([
    ['#3b6fb6', blue],
    ['#3B6FB680', blue],
    ['#abc', '#AABBCC'],
    ['#abcd', '#AABBCC'],
    ['rgb(59, 111, 182)', blue],
    ['rgba(59,111,182,0.5)', blue],
    ['rgb(59 111 182 / 50%)', blue],
    ['rgb(23% 43.5% 71.4%)', blue],
    ['hsl(210, 50%, 40%)', '#336699'],
    ['hsla(210 50% 40% / 0.3)', '#336699'],
    ['hsl(0.5833turn 50% 40%)', '#336699'],
    ['steelblue', '#4682B4'],
    ['SteelBlue', '#4682B4'],
    ['dark-slate-grey', '#2F4F4F'],
    ['lightgrey', '#D3D3D3'],
    [[59, 111, 182], blue],
    [[59, 111, 182, 0.5], blue],
    [0x3b6fb6, blue],
    [{ fill: '#3b6fb6', stroke: '#000000' }, blue],
    ['var(--missing, #3b6fb6)', blue],
  ] as const)('reads %j as one #RRGGBB', (given, hex) => {
    expect(C.colorOf(given as never)).toBe(hex);
  });

  it('reads a figure variable as the look it is drawn in', () => {
    for (const family of FAMILIES)
      for (const mode of MODES) {
        const L = C.look(family, mode);
        expect(L.colorOf('var(--fig-series-1)'), `${family} ${mode}`).toBe(C.colorOf(L.series[0]));
        expect(L.colorOf('var(--fig-series-2)')).toBe(C.colorOf(L.series[1]));
        expect(L.colorOf('var(--fig-ink)')).toBe(C.colorOf(L.ink));
        expect(L.colorOf('currentColor')).toBe(C.colorOf(L.ink));
      }
  });

  it('keeps the transparency apart, from 0 to 1', () => {
    expect(C.alphaOf('#3b6fb680')).toBeCloseTo(0.5, 2);
    expect(C.alphaOf('#abc8')).toBeCloseTo(0.53, 2);
    expect(C.alphaOf('rgba(59, 111, 182, 0.25)')).toBe(0.25);
    expect(C.alphaOf('hsl(210 50% 40% / 40%)')).toBe(0.4);
    expect(C.alphaOf([59, 111, 182, 0.7])).toBe(0.7);
    for (const solid of ['#3b6fb6', 'steelblue', 'rgb(1, 2, 3)', null, 'nonsense'])
      expect(C.alphaOf(solid as never)).toBe(1);
  });

  it('answers null for what is no color, and every helper draws it in ink without throwing', () => {
    const cycle: Record<string, unknown> = {};
    cycle.fill = cycle;
    const odd: unknown[] = [
      'blurple',
      '',
      'rgb(1, 2)',
      'hsl(red)',
      '#12345',
      null,
      undefined,
      Number.NaN,
      -1,
      0x1000000,
      [1, 2],
      ['a', 'b', 'c'],
      {},
      cycle,
      () => '#000000',
      Symbol('blue'),
      10n,
      true,
    ];
    for (const mode of MODES) {
      const L = C.look('parchment', mode);
      for (const v of odd) {
        const c = v as never;
        expect(C.colorOf(c), String(typeof v)).toBeNull();
        expect(L.edgeOf(c)).toBe(L.edgeOf(L.ink));
        expect(L.lineOf(c)).toBe(L.lineOf(L.ink));
        expect(L.wordOf(c)).toBe(L.wordOf(L.ink));
        expect(L.body(c)).toEqual(L.body(L.ink));
        expect(L.dot(c)).toEqual(L.dot(L.ink));
        expect(L.inkOn(c)).toBe(L.inkOn(L.ink));
        expect(C.mix(c, '#FFFFFF', 0.5)).toBe(C.mix(L.ink, '#FFFFFF', 0.5));
        expect(Number.isFinite(C.contrast(c, L.ground))).toBe(true);
      }
    }
  });

  it('names each value it could not read, as written, once', () => {
    const fresh = figureCore(S, measure);
    const L = fresh.look('parchment', 'light');
    expect(fresh.strays()).toEqual([]);
    L.body('rgb(59, 111, 182)');
    L.dot('steelblue');
    expect(fresh.strays()).toEqual([]);
    L.body('blurple');
    L.edgeOf('blurple');
    fresh.mix(['a', 'b', 'c'] as never, '#FFFFFF', 0.5);
    const cycle: Record<string, unknown> = {};
    cycle.fill = cycle;
    L.dot(cycle as never);
    expect(fresh.strays()).toEqual(['"blurple"', '["a","b","c"]', '[object Object]']);
  });
});

// Live check, 2026-12-15: series seven and eight were both the Other gray, so Eta and Theta looked
// alike and shared one entry in the key.
describe('ten series', () => {
  // Each floor is a little under what was measured on 2026-12-16: normal 12.2, color blind 5.5, and
  // the house's later colors within 0.03 of the lightness of its blue and terracotta.
  const FLOOR = { normal: 12, colorBlind: 5.4, band: 0.04 };
  const VISIONS = ['normal', 'protan', 'deutan', 'tritan'] as const;
  const OTHER = figureCore(merge(S, S.quick.other) as FigureStyle, measure);
  const palettes = MODES.flatMap((mode) => [
    ['the house colors', mode, C] as const,
    ['Other colors', mode, OTHER] as const,
  ]);
  it.each(palettes)('gives %s in %s ten colors that read apart', (name, mode, core) => {
    const L = core.look('parchment', mode);
    const colors = L.colors(Array.from({ length: 10 }, (_, k) => 'Group ' + (k + 1)));
    expect(new Set(colors).size, 'ten colors').toBe(10);
    expect(colors, 'none is the Other gray').not.toContain(L.other);
    const low: string[] = [];
    const list = [...colors, L.other];
    for (const vision of VISIONS) {
      const seen = (c: string) => (vision === 'normal' ? c : simulateCvd(c, vision));
      const least = vision === 'normal' ? FLOOR.normal : FLOOR.colorBlind;
      // A color past the sixth against every other color and the gray; the first six are held above.
      for (let i = 6; i < 10; i++)
        for (let j = 0; j < list.length; j++)
          if (j !== i && !(j > i && j < 10)) {
            const d = deltaE00(seen(list[i]), seen(list[j]));
            if (!(d >= least)) low.push(`${vision}: ${i + 1} and ${j + 1}: ${d.toFixed(2)}`);
          }
    }
    // The house's later colors sit in the lightness of its blue and terracotta, not darker.
    if (core === C) {
      const [blue, terracotta] = L.series.map((c) => LL.lch(c)[0]);
      const band = [
        Math.min(blue, terracotta) - FLOOR.band,
        Math.max(blue, terracotta) + FLOOR.band,
      ];
      for (const c of L.series.slice(6)) {
        const lightness = LL.lch(c)[0];
        if (lightness < band[0] || lightness > band[1])
          low.push(
            `${c} lightness ${lightness.toFixed(3)} outside ${band.map((b) => b.toFixed(3))}`
          );
      }
    }
    expect(low, name).toEqual([]);
  });

  it('draws lines past the third with a dash of their own, which round caps leave open', () => {
    expect(S.dash.slice(0, 3)).toEqual(['', '', '']);
    const dashes = S.dash.slice(3);
    expect(new Set(dashes).size).toBe(dashes.length);
    for (const dash of dashes) {
      const parts = dash.split(' ').map(Number);
      expect(parts.length % 2, dash).toBe(0);
      // A round cap adds the line's width to each dash, so a gap needs a pixel more than that.
      for (const gap of parts.filter((_, i) => i % 2))
        expect(gap - S.marks.line, dash).toBeGreaterThanOrEqual(1);
    }
  });

  it('gives the gray lines past the tenth dashes their neighbors do not have', () => {
    const dashes = C.dashes(24);
    expect(dashes.slice(0, S.dash.length)).toEqual(S.dash);
    for (let k = S.dash.length; k < dashes.length; k++) {
      expect(dashes[k], `line ${k + 1}`).not.toBe('');
      expect(dashes[k], `line ${k + 1}`).not.toBe(dashes[k - 1]);
    }
    expect(C.dashes(3)).toEqual(S.dash.slice(0, 3));
  });

  // A color word takes the palette's own color when one is near ("blue" is the house blue). The
  // later colors are muted or sit apart in hue, so no word moves onto one of them.
  const first6 = (style: FigureStyle): FigureStyle => {
    const cut = (m: { series: string[]; lines: string[] }) => ({
      series: m.series.slice(0, 6),
      lines: m.lines.slice(0, 6),
    });
    return merge(style, {
      modes: { light: cut(style.modes.light), dark: cut(style.modes.dark) },
      quick: {
        other: {
          modes: { light: cut(S.quick.other.modes.light), dark: cut(S.quick.other.modes.dark) },
        },
      },
    }) as FigureStyle;
  };
  const words = Object.keys((W as { hues: Record<string, number> }).hues);
  const styles = MODES.flatMap((mode) => [
    ['the house colors', mode, S] as const,
    ['Other colors', mode, merge(S, S.quick.other) as FigureStyle] as const,
  ]);
  it.each(styles)('keeps every color word where it was with %s in %s', (_name, mode, style) => {
    const topColor = (s: FigureStyle, word: string) => {
      const layer = lookLayer(W, s, A);
      const L = figureCore(s, () => 0).look('parchment', mode);
      const b = layer.bind(
        layer.normalize({ rules: [{ marks: { top: 1 }, color: word }] }).look,
        'chart.bar',
        T.payloads.bar,
        { mode, colors: { ...L, defaultColors: L.colors } }
      );
      const colors = b.colors(b.groups);
      const key = b.key(
        b.groups.map((name, i) => ({ name, group: name, color: colors[i], mark: 'bar' }))
      );
      return key.find((k) => k.name === 'Top 1')?.color;
    };
    const moved = words.filter((word) => topColor(style, word) !== topColor(first6(style), word));
    expect(moved).toEqual([]);
  });
});

describe('look layer', () => {
  const envs = [env('light'), env('dark')];
  it.each(T.cases.map((c) => [c.name, c] as const))('%s', (_name, c) => {
    const payload = T.payloads[c.payload];
    const r = LL.check(c.look, c.kind, payload, envs);
    expect(r.canonical ?? null, 'canonical').toEqual(c.canonical);
    expect(r.say, 'receipt').toBe(c.say);
    if (c.labels != null) {
      const b = LL.bind(LL.normalize(c.look).look, c.kind, payload, env('light'));
      expect(b.labels, 'labels').toEqual(c.labels);
      expect(
        { text: b.text(14), width: b.width(808), height: b.height(808, 420), gap: b.gap(0.8) },
        'frame'
      ).toEqual(c.frame);
      expect(b.colors(b.groups), 'colors').toEqual(c.colors);
    }
    for (const s of c.styles) {
      const b = LL.bind(LL.normalize(c.look).look, c.kind, payload, env(s.mode));
      b.colors(b.groups);
      expect(b.style(s.type, s.i, s.base), `style ${s.type}[${s.i}] ${s.mode}`).toEqual(s.out);
    }
  });

  // On a dark page "navy" is tuned to the blue the first group already has.
  it.each(MODES)('a highlight takes no color a group already has, on a %s page', (mode) => {
    const draw = (kind: string, payload: unknown, rules: Json[]) => {
      const b = LL.bind(LL.normalize({ rules }).look, kind, payload, env(mode));
      const colors = b.colors(b.groups);
      const mark = kind === 'chart.bar' ? 'bar' : 'point';
      const key = b.key(b.groups.map((name, i) => ({ name, group: name, color: colors[i], mark })));
      return { b, key: new Map(key.map((k) => [k.name, k.color])) };
    };
    const ground = C.look('parchment', mode).ground;
    for (const word of ['navy', 'blue', 'light blue', 'orange', 'red', 'teal']) {
      const { b, key } = draw('chart.bar', T.payloads.bar, [{ marks: { top: 1 }, color: word }]);
      expect([...key.keys()], word).toEqual(['Baseline', 'Two years', 'Top 1']);
      const mine = key.get('Top 1')!;
      for (const name of ['Baseline', 'Two years'])
        expect(deltaE00(mine, key.get(name)!), `${word} and ${name}`).toBeGreaterThan(5);
      expect(contrast(mine, ground), word).toBeGreaterThanOrEqual(3);
      expect(b.style('bar', 4, { color: key.get('Two years')! }).color, word).toBe(mine);
    }
    // Two words that read as one color here are two highlights still.
    const two = draw('volcano', T.payloads.volcano, [
      { marks: 'MYC', color: 'navy' },
      { marks: 'TP53', color: 'blue' },
    ]).key;
    expect(new Set(two.values()).size).toBe(5);
    // What was asked for twice, or given exactly, is drawn as it was asked.
    const same = draw('volcano', T.payloads.volcano, [
      { marks: 'Up', color: 'navy' },
      { marks: 'TP53', color: 'navy' },
    ]).key;
    expect([...same.keys()]).toContain('TP53 and Up');
    const blue = C.look('parchment', mode).series[0];
    expect(
      draw('chart.bar', T.payloads.bar, [{ marks: { top: 1 }, color: blue }]).key.get(
        'Top 1 and Baseline'
      )
    ).toBe(blue);
  });

  // The owner's own color words are colors: terracotta and clay are the style's own terracotta.
  it('reads terracotta, clay and the muted names as colors', () => {
    for (const mode of MODES) {
      const look = LL.normalize({ palette: ['terracotta', 'clay'] }).look;
      const b = LL.bind(look, 'chart.bar', T.payloads.bar, env(mode));
      const own = S.modes[mode].series[1];
      expect(b.colors(b.groups), mode).toEqual([own, own]);
    }
    const muted = ['terra cotta', 'rust', 'brick', 'copper', 'mustard', 'sage', 'moss', 'slate'];
    for (const word of [...muted, 'denim', 'mauve', 'burgundy', 'sand'])
      expect(LL.normalize({ palette: [word] }).issues, word).toEqual([]);
  });

  it('calls the marks a rule turned gray, or left out, Others in the key', () => {
    const named = (color: string) => {
      const rules = [{ marks: { not: { top: 1 } }, color }];
      const b = LL.bind(LL.normalize({ rules }).look, 'chart.bar', T.payloads.bar, env('light'));
      const colors = b.colors(b.groups);
      return b
        .key(b.groups.map((name, i) => ({ name, group: name, color: colors[i], mark: 'bar' })))
        .map((k) => k.name);
    };
    for (const color of ['grey', '#999999', 'green'])
      expect(named(color)).toEqual(['Two years', 'Others']);
  });

  // Larger text, Fewer labels and Other colors are offered where each changes something.
  it('offers the quick looks a kind of figure can follow', () => {
    const all = ['larger', 'fewer', 'other'];
    for (const kind of ['volcano', 'chart.line', 'chart.scatter', 'custom', 'a kind made later'])
      expect(LL.offers(kind, {}), kind).toEqual(all);
    expect(LL.offers('chart.bar', {})).toEqual(['larger', 'other']);
    expect(LL.offers('map', {})).toEqual(['larger', 'fewer']);
    // A heatmap, a forest plot and a gantt chart show every name or none, so Fewer would change nothing.
    expect(LL.offers('heatmap', {})).toEqual(['larger']);
    expect(LL.offers('Heatmap', {})).toEqual(['larger']);
    expect(LL.offers('forest', {})).toEqual(['larger', 'other']);
    expect(LL.offers('gantt', {})).toEqual(['larger', 'other']);
    expect(LL.offers('Histogram', {})).toEqual(['larger', 'other']);
    expect(LL.offers('flowchart', {})).toEqual(['larger']);
    expect(LL.offers('mermaid', { code: 'flowchart LR' })).toEqual(['larger']);
    expect(LL.offers('mermaid', { code: 'pie' })).toEqual(['larger', 'other']);
  });

  // The place of a mark whose name a rule singled out, so that the drawing prints it first.
  it('says which names a rule singled out', () => {
    const { volcano } = T.payloads as Record<string, { points: { negLog10P: number }[] }>;
    const p = volcano.points.map((m) => m.negLog10P);
    const b = (rules: Json[]) =>
      LL.bind(LL.normalize({ rules }).look, 'volcano', volcano, env('light'));
    const first = b([{ marks: { mark: 'name', top: 1 }, color: 'navy' }]).singled('name');
    expect([...first]).toEqual([p.indexOf(Math.max(...p))]);
    expect(b([{ marks: 'names', color: 'navy' }]).singled('name').size).toBe(0);
    expect(b([]).singled('name').size).toBe(0);
  });

  it.each(T.merges.map((m) => [m.name, m] as const))('merges: %s', (_name, m) => {
    const issues: { say: string }[] = [];
    const merged = LL.merge(LL.normalize(m.stored).look, LL.normalize(m.next).look, issues);
    expect(LL.canonical(merged) ?? null).toEqual(m.merged);
    if (m.say) expect(issues.map((issue) => issue.say)).toEqual(m.say);
  });

  it('gives a stored look back unchanged when it is read again', () => {
    for (const c of T.cases)
      if (c.canonical)
        expect(LL.canonical(LL.normalize(c.canonical).look), c.name).toEqual(c.canonical);
  });

  it("takes the Other colors palette from the style's quick look, by name", () => {
    const e = env('light');
    const bars = LL.bind(LL.normalize({ palette: 'other' }).look, 'chart.bar', T.payloads.bar, e);
    expect(bars.colors(['Baseline', 'Two years'])).toEqual(
      S.quick.other.modes.light.series.slice(0, 2)
    );
    const volcano = LL.bind(
      LL.normalize({ palette: 'other' }).look,
      'volcano',
      T.payloads.volcano,
      e
    );
    expect(
      volcano.colors(['Up', 'Down', 'Not significant'], ['up', 'down', 'other']).slice(0, 2)
    ).toEqual([S.quick.other.modes.light.up, S.quick.other.modes.light.down]);
  });

  it("steps the model's field aside for a quick look the person chose", () => {
    expect(
      LL.canonical(
        LL.uncover(LL.normalize({ palette: 'okabe-ito', text: 'x1.5', grid: false }).look, [
          'other',
          'larger',
        ])
      )
    ).toEqual({ grid: false });
    expect(LL.uncover(LL.normalize({ palette: 'grey' }).look, ['other'])).toBeNull();
  });

  it('refuses a cycle, a throwing getter and deep nesting, and throws nothing', () => {
    const cycle: { rules: unknown[] } = { rules: [] };
    cycle.rules.push(cycle);
    const getter = {
      get text(): string {
        throw new Error('no');
      },
    };
    let deep: unknown = { color: 'red' };
    for (let i = 0; i < 40; i += 1) deep = { rules: [deep] };
    for (const look of [cycle, getter, deep]) {
      const r = LL.normalize(look);
      expect(r.look).toBeNull();
      expect(r.issues[0].say).toMatch(/not usable/);
    }
  });

  it('keeps the words every page carries under 16 KiB', () => {
    expect(JSON.stringify(W).length).toBeLessThan(16384);
  });

  it('draws the default when there is no look', () => {
    for (const look of [undefined, null, {}, '']) expect(LL.normalize(look).look).toBeNull();
    expect(LL.uncover(null, ['other'])).toBeNull();
  });
});
