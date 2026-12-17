// @vitest-environment node
/**
 * The plot kit on its own, with no DOM.
 *
 * `plot.mjs` reads a plot's tables and script, lays the figure out at a width and says what it drew
 * and what is wrong with it. Before the answer goes back, a dry run draws every plot at 760 and 360
 * px and gives the model the receipt ("Drawn: 6 bars, 6 error bars ..."). `plot-cases.json` holds
 * every case with the receipt it must give; the page test and the worker's Rust test read the same
 * file, so the three cannot drift apart.
 *
 * Words are measured as the page draws them: with `font-widths.json`, the advance widths of the
 * bundled font, at the text size the page uses at each width (18 px at 760, 15 px at 360).
 */
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import { FIGURE_COPY, FIGURE_NAMES } from '../components/toolCallCopy';
import {
  figureCore,
  type FigureStyle,
  type Look,
} from '../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../../..');
const FIGURE = resolve(ROOT, 'crates/biorouter-mcp/src/autovisualiser/figure');
const read = <T>(path: string): T => JSON.parse(readFileSync(resolve(ROOT, path), 'utf8')) as T;

type Box = [number, number, number, number];
interface Word {
  text: string[];
  role: string;
  size: number;
  turned?: boolean;
  box: Box;
}
interface Scene {
  width: number;
  height: number;
  words: Word[];
  key: { name: string }[];
  ends: boolean;
  /** What the pointer and the keys reach: a point has a radius, a bar or cell a box. */
  marks: { type: string; r?: number; box?: Box }[];
  /** What the page paints; an axis line or tick mark carries `axis`. */
  ops: { op: string; axis?: number; d?: string }[];
}
type Marks = Record<
  string,
  { name: string; group?: string; rank: number; v: Record<string, unknown> }[]
>;
interface Dry {
  drawn: boolean;
  receipt: string;
  problems: string[];
  main: string;
  marks: Marks;
  counts: Record<string, string>;
  widths: { width: number; size: number; height: number; text: string; said: string[] }[];
}
interface Figure {
  ends?: boolean;
}
type Run = (script: string, names: string[], values: unknown[]) => void;
interface Kit {
  dry(data: unknown, run: Run, options?: { L?: Look; size?: (width: number) => number }): Dry;
  settled(data: unknown, run: Run): { fig: Figure };
  scene(fig: Figure, at: { width: number; size: number; L: Look }): Scene;
  check(fig: Figure, scene: Scene): { empty?: boolean; said: string[] };
}
interface Case {
  name: string;
  data: { script?: string };
  receipt: string;
}

// The page runs plot.mjs as a plain script; here it is the module it is written as. It has no type
// declarations of its own, so it is imported by address and typed by what this file uses.
const { plotKit } = (await import(
  /* @vite-ignore */ pathToFileURL(resolve(FIGURE, 'plot.mjs')).href
)) as { plotKit: (C: unknown, S: FigureStyle, LW: unknown) => Kit };

const S = read<FigureStyle>('crates/biorouter-mcp/src/autovisualiser/figure/figure-style.json');
const LW = read<unknown>('crates/biorouter-mcp/src/autovisualiser/figure/look-words.json');
const FW = read<{ unitsPerEm: number; missing: number; widths: Record<string, number> }>(
  'crates/biorouter-mcp/src/autovisualiser/figure/font-widths.json'
);
const CASES = read<Case[]>('crates/biorouter-mcp/src/autovisualiser/figure/plot-cases.json');

/** What the worker measures with: the font's advance widths, without kerning. */
const measure = (text: string, size: number) =>
  ([...String(text)].reduce((sum, c) => sum + (FW.widths[c] ?? FW.missing), 0) * size) /
  FW.unitsPerEm;
const C = figureCore(S, measure);
const kit = plotKit(C, S, LW);
const L = C.look('parchment', 'light');

/**
 * A script runs as the page runs it: strict, as its own script named `figure-script.js`, with the
 * names a figure has no business reaching shadowed. (The page also forbids the network by policy.)
 */
const SHADOW = ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource', 'importScripts'];
const run: Run = (script, names, values) => {
  const code = `(function(${SHADOW.join(',')}){return function(${names.join(',')}){"use strict";\n${script}\n}})()`;
  const body = new vm.Script(code, { filename: 'figure-script.js' }).runInThisContext() as (
    ...args: unknown[]
  ) => void;
  body(...values);
};

const dry = (name: string, size?: (width: number) => number) =>
  kit.dry(caseOf(name).data, run, { L, size });
const caseOf = (name: string) => {
  const found = CASES.find((c) => c.name === name);
  if (!found) throw new Error(`no case named ${name}`);
  return found;
};
/** One case's figure, laid out at a width and the text size the page uses there. */
const sceneOf = (name: string, width: number) => {
  const { fig } = kit.settled(caseOf(name).data, run);
  const sc = kit.scene(fig, { width, size: C.textSize(width), L });
  return { fig, sc };
};
const refusal = (name: string) => {
  try {
    kit.settled(caseOf(name).data, run);
  } catch (error) {
    return (error as Error).message;
  }
  return 'drawn';
};

describe('plot cases', () => {
  it('cover the pictures the design was settled on, its two attacks and every new rule', () => {
    const names = CASES.map(({ name }) => name);
    expect(new Set(names).size).toBe(names.length);
    // The ten from the proposal, the layers spelling, the judges' six and the forest follow-up.
    expect(names.filter((name) => /^(\d\d-|C\d)/.test(name))).toHaveLength(18);
    expect(names.filter((name) => name.startsWith('mistake-'))).toHaveLength(20 + 17);
    expect(names.filter((name) => /^R\d/.test(name))).toHaveLength(13 + 25);
    // Other libraries' words that mean ours, each beside the plain call it draws as.
    expect(names.filter((name) => name.startsWith('alias-')).sort()).toEqual(
      Object.keys(PLAIN).sort()
    );
  });

  it.each(CASES.map((c) => [c.name, c] as const))('%s gives its receipt', (_name, c) => {
    expect(kit.dry(c.data, run, { L }).receipt).toBe(c.receipt);
  });

  it('count the same marks at every width, words aside', () => {
    // A word with no room at one width is left out there, and the receipt says which.
    const marks = (said: string) => said.replace(/, \d+ words?|\d+ words?, /, '');
    for (const c of CASES) {
      const { drawn, counts } = kit.dry(c.data, run, { L });
      if (drawn) expect(marks(counts['360']), c.name).toBe(marks(counts['760']));
    }
  });
});

describe('the marks a look picks from', () => {
  // generic-plot.md 6.1: what look/tests.rs counts, written once from the kit.
  it.each(['01', '02'])('are the marks of plot-marks-%s.json', (n) => {
    const fixture = read<{ case: string; main: string; marks: Marks }>(
      `crates/biorouter-mcp/tests/fixtures/figure-marks/plot-marks-${n}.json`
    );
    const { main, marks } = dry(fixture.case);
    expect({ main, marks }).toEqual({ main: fixture.main, marks: fixture.marks });
  });

  it('carry the value a mark shows, not the value of its first row', () => {
    const bars = dry('01-bars-sem').marks.bar;
    expect(bars.every(({ v }) => v.weight === v.value)).toBe(true);
    // The tallest bar ranks 1, as a look's "top 3" reads it.
    const byRank = [...bars].sort((a, b) => a.rank - b.rank).map(({ v }) => v.value as number);
    expect(byRank).toEqual([...byRank].sort((a, b) => b - a));
  });
});

describe('the receipt at the page text sizes', () => {
  // Counts never depend on the size; placement problems may (generic-plot.md 9.3). This records which do.
  const sentences = (name: string, size: number) => dry(name, () => size).problems;
  it.each([
    ['01-bars-sem', [], []],
    // Where the forest's numbers find a clear place at 360 depends on the size: five find none at 15 px, one at 20 px.
    ['C2a', ['"0.61 (0.46 to 0.80)"'], ['"0.74 (0.63 to 0.87)"']],
    // Names on points are placed at the scene's size: at 20 px two more of the volcano's have no room at 360.
    ['09-volcano-slider', ['"163 up"', 'ISG15, CXCL10, CCNB1'], ['At 360px 1 name']],
  ] as const)('%s', (name, onlyAt20, goneAbove15) => {
    const at = Object.fromEntries([15, 18, 20].map((size) => [size, sentences(name, size)]));
    const counts = [15, 18, 20].map((size) => dry(name, () => size).counts);
    expect(new Set(counts.map((c) => JSON.stringify(c))).size).toBe(1);
    const added = (size: number) => at[size].filter((said) => !at[15].includes(said)).join(' ');
    const gone = (size: number) => at[15].filter((said) => !at[size].includes(said)).join(' ');
    for (const word of onlyAt20) expect(added(20)).toContain(word);
    for (const word of goneAbove15) expect(gone(20)).toContain(word);
    if (!onlyAt20.length) expect(added(20)).toBe('');
    if (!goneAbove15.length) expect(gone(20)).toBe('');
  });

  it('places the names on marks at the size the scene was drawn at, as the page does', () => {
    // C6a's names fit at 15 px and not at 18: at 760 px the page draws 18 px, so one reads on hover.
    const { fig, sc } = sceneOf('C6a', 760);
    expect(sc).toMatchObject({ size: 18 });
    expect(kit.check(fig, sc).said).toEqual([
      'At 760px 1 name had no free place and reads on hover: Scan: stable.',
    ]);
    expect(dry('C6a', () => 15).problems.join(' ')).not.toContain('At 760px');
  });
});

/**
 * Each alias case written with the kit's own words. An alias draws exactly what its plain call draws: Observable
 * Plot's ruleX(0.24) is .rule({x: 0.24}), ggplot2's xlim(0, 12) is .x({domain: [0, 12]}).
 */
const PLAIN: Record<string, string> = {
  'alias-rulex-at-a-value': 'plot({x: "effect", y: "se"}).points().rule({x: 0.24})',
  'alias-rulex-at-values': 'plot({x: "effect", y: "se"}).points().rule({x: 0}).rule({x: 0.24})',
  'alias-rulex-at-a-column': 'plot({x: "effect", y: "se"}).points().rule({x: "pooled"})',
  'alias-rulex-own-table':
    'plot({x: "effect", y: "se"}).points().rule([{at: 0.24}], {x: "at", name: "Pooled"})',
  'alias-ruley-at-a-value':
    'plot({x: "patient", y: "change", color: "category"}).bars().rule({y: 20})',
  'alias-vline-xintercept': 'plot({x: "effect", y: "se"}).points().rule({x: 0.24})',
  'alias-hline-yintercept': 'plot({x: "effect", y: "se"}).points().rule({y: 0.1})',
  'alias-bary': 'plot({x: "name", y: "value"}).bars()',
  'alias-liney': 'plot({x: "day", y: "count"}).line()',
  'alias-areay': 'plot({x: "day", y: "count"}).area()',
  'alias-texty':
    'plot({x: "name", y: "value"}).bars().text({text: "value", dy: -14}).y({domain: [0, 6]})',
  'alias-axis-x-and-y':
    'plot({x: "patient", y: "change", color: "category"}).bars().y({title: "Best change (%)"}).x({title: "Patient"})',
  'alias-scale-x-and-y':
    'plot({x: "effect", y: "se"}).points().y({title: "Standard error", reverse: true, domain: [0, 0.3]}).x({title: "Effect"})',
  'alias-scale-type-log':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().x({log: true})',
  'alias-xlim-and-ylim':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().x({domain: [0, 12]}).y({domain: [0, 120]})',
  'alias-labs':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().x({title: "Dose (nM)"}).y({title: "Viability (%)"}).title("Two drugs")',
  'alias-scale-reverse': 'plot({x: "effect", y: "se"}).points().y({reverse: true})',
  'alias-scale-log10':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().x({log: true})',
  'alias-legend-false':
    'plot({x: "dose", y: "viability", color: "drug", legend: false}).points().line()',
  'alias-stroke-dasharray': 'plot({x: "day", y: "count"}).line({dash: "6 4"})',
  'alias-stroke-dash': 'plot({x: "day", y: "count"}).line({dash: [2, 2]})',
  'alias-linetype-number': 'plot({x: "day", y: "count"}).line({dash: "dotted"})',
  'alias-lty-word': 'plot({x: "day", y: "count"}).line({dash: "long"})',
  'alias-rule-label':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().rule({y: 50, name: "Half"})',
  'alias-band-text':
    'plot({x: "dose", y: "viability", color: "drug"}).points().line().band({x: [0.3, 3], name: "Window"})',
  'alias-bars-baseline-zero': 'plot({x: "patient", y: "change", color: "category"}).bars()',
  'alias-bars-base-zero': 'plot({x: "patient", y: "change", color: "category"}).bars()',
  'alias-bars-y0-zero': 'plot({x: "patient", y: "change", color: "category"}).bars()',
  'alias-waterfall-of-round-1':
    'plot({x: "patient", y: "change", color: "category"})\n  .bars()\n  .rule({y: 20, dash: "6 4", name: "+20%"})\n  .rule({y: -30, dash: "6 4", name: "−30%"})\n  .y({title: "Best change from baseline (%)"})\n  .x({title: "Patient"})',
  'alias-funnel-of-round-1':
    'plot({x: "effect", y: "se", legend: false}).points({label: "study"}).rule({x: "pooled"}).y({reverse: true, title: "Standard error"}).x({title: "Effect size"})',
};

describe('words other libraries use', () => {
  it.each(Object.entries(PLAIN))('%s draws what its plain call draws', (name, plain) => {
    const data = caseOf(name).data;
    expect(data.script).not.toBe(plain);
    const twin = { ...data, script: plain };
    expect(kit.dry(twin, run, { L }).receipt).toBe(caseOf(name).receipt);
    // Compared as text: drawnBy, the count each layer drew, is keyed by the layers themselves, which hold their plot.
    for (const width of [760, 360]) {
      const at = { width, size: C.textSize(width), L };
      const drawn = (d: unknown) => {
        const sc = kit.scene(kit.settled(d, run).fig, at) as Scene & {
          drawnBy: Map<unknown, number>;
        };
        return JSON.stringify({ ...sc, drawnBy: [...sc.drawnBy.values()] });
      };
      expect(drawn(data), `${width}px`).toBe(drawn(twin));
    }
  });

  it('take a rule and a band only where they mean one', () => {
    // label is a rule's name, and a point's or a bar's own label; xintercept means nothing off a rule.
    const said = (script: string) =>
      kit.dry({ table: 'x,y\n1,2\n2,3', script }, run, { L }).receipt;
    expect(said('plot({x: "x", y: "y"}).points({label: "y"})')).toMatch(/^Drawn: 2 points/);
    expect(said('plot({x: "x", y: "y"}).points({xintercept: 1})')).toMatch(
      /points has no option "xintercept"/
    );
    expect(said('plot({x: "x", y: "y"}).points({linetype: 2})')).toMatch(
      /points has no option "linetype"/
    );
  });

  it('refuse a dash that names a column with the call that dashes one group', () => {
    // ggplot2's linetype = drug gives each drug its own dash. Here a dash is one for the layer, so the column is refused
    // with the call that draws it, and that call is a case of its own.
    const refused = kit.dry(caseOf('mistake-linetype-names-a-column').data, run, { L }).receipt;
    const call = /, as (\.line\(.*\))\. Line 1:/.exec(refused)?.[1];
    expect(call).toBe(
      '.line(TABLE.filter((r) => r["drug"] === "A"), {linetype: "dashed"}).line(TABLE.filter((r) => r["drug"] !== "A"))'
    );
    const drawn = caseOf('dash-each-group-as-its-own-layer');
    expect(drawn.data.script).toBe(`plot({x: "dose", y: "viability", color: "drug"})${call}`);
    expect(drawn.receipt).toBe('Drawn: 2 lines.');
    const lines = sceneOf('dash-each-group-as-its-own-layer', 760).sc.ops.filter(
      (o): o is { op: string; stroke: string; dash?: string } => o.op === 'line' && !o.axis
    );
    expect(lines.map((o) => o.dash ?? null)).toEqual(['6 4', null]);
    expect(new Set(lines.map((o) => o.stroke)).size).toBe(2);
    expect(caseOf('mistake-dash-is-a-function').receipt).toMatch(
      /line: dash is one dash for the whole layer, not a function\. Give it a word, as dash: "dashed"\./
    );
  });

  it('cut a long value they repeat at 40 characters', () => {
    const said = (script: string) =>
      kit.dry({ table: 'x,y\n1,2\n2,3', script }, run, { L }).receipt;
    const long = 'w'.repeat(300);
    for (const script of [
      `plot({x: "x", y: "y"}).points().scaleY({type: "${long}"})`,
      `plot({x: "x", y: "y"}).line({lty: "${'4'.repeat(300)}"})`,
      `plot({x: "x", y: "y"}).points().ruleX({y: "${long}"})`,
      `plot({x: "x", y: "y"}).points().rule({y: 1, dash: "${long}"})`,
      `plot({x: "x", y: "y"}).points().labs({${long}: 1})`,
    ]) {
      const receipt = said(script).replace(/ Line 1: .*$/, '');
      expect(receipt, script).toMatch(/^This figure could not be drawn\./);
      expect(receipt, script).toContain('…');
      expect(receipt.length, script).toBeLessThan(260);
    }
  });

  it('reads group on a line as one line per value', () => {
    expect(caseOf('group-is-series-on-line').receipt).toBe('Drawn: 8 lines.');
    expect(sceneOf('group-is-series-on-line', 760).sc.key.map(({ name }) => name)).toEqual([
      'Vehicle',
      'Drug',
    ]);
  });

  it('reads group on an area as one area per value, colored by its own color column', () => {
    expect(caseOf('group-is-series-on-area').receipt).toBe('Drawn: 4 areas.');
    expect(sceneOf('group-is-series-on-area', 760).sc.key.map(({ name }) => name)).toEqual([
      'Light',
      'Dark',
    ]);
  });

  it('refuses group where it means nothing, and names the word that does', () => {
    expect(refusal('group-on-points-refused')).toMatch(
      /^points has no option "group"\. Did you mean color\? It takes x, y, color/
    );
  });

  it('reads radius as the radius in pixels', () => {
    const points = sceneOf('radius-is-half-the-size', 760).sc.marks.filter(
      ({ type }) => type === 'point'
    );
    expect(points).toHaveLength(8);
    expect(points.every(({ r }) => r === 4)).toBe(true);
  });
});

describe('names at the ends of lines', () => {
  it('stay at the ends while each fits in 35% of the width, and go to the key past it', () => {
    const wide = sceneOf('end-names-wide', 760);
    expect(wide.fig.ends).toBe(true);
    expect(wide.sc.ends).toBe(true);
    expect(wide.sc.words.filter(({ role }) => role === 'end')).toHaveLength(2);
    const narrow = sceneOf('end-names-wide', 360).sc;
    expect(narrow.ends).toBe(false);
    expect(narrow.key.map(({ name }) => name)).toEqual([
      'Weekly dose, then monthly',
      'Biweekly dose, then monthly',
    ]);
    expect(narrow.words.filter(({ role }) => role === 'end')).toEqual([]);
  });

  it('go to the key when one would sit on points or another line', () => {
    for (const width of [760, 360]) {
      const { fig, sc } = sceneOf('end-name-on-points', width);
      expect(fig.ends).toBe(true);
      expect(sc.ends, `${width}px`).toBe(false);
      expect(sc.key.map(({ name }) => name)).toEqual(['Treated', 'Control']);
    }
  });
});

describe('words that sit on marks', () => {
  it('says when the name of a rule sits on points', () => {
    for (const width of [760, 360]) {
      const { fig, sc } = sceneOf('rule-on-points', width);
      expect(kit.check(fig, sc).said.join(' ')).toContain(
        `At ${width}px "Score of zero" sits on points. Give the rule no name and say it in the caption, or move it.`
      );
    }
  });

  it('keeps a row-less layer out of the key when it is given a color word', () => {
    const { sc } = sceneOf('R33-roc', 360);
    expect(sc.key.length).toBe(3);
    expect(sc.key.map(({ name }) => name)).not.toContain('model');
  });
});

describe('a side plot', () => {
  it('turns a wide y title that would take a quarter of the figure', () => {
    for (const width of [760, 360]) {
      const titles = sceneOf('R44-upset', width).sc.words.filter(({ role }) => role === 'axis');
      const turned = titles.filter(({ turned }) => turned);
      expect(turned.length, `${width}px`).toBe(2);
    }
  });
});

describe('a number written on a bar', () => {
  const counts = (name: string, width: number) =>
    sceneOf(name, width).sc.words.filter(({ role }) => role === 'name');

  it('is printed at the smallest text size before it is left out', () => {
    const shown = counts('bar-counts-smaller', 760);
    expect(shown).toHaveLength(16);
    expect(shown.every(({ size, turned }) => size === 15 && !turned)).toBe(true);
  });

  it('is turned when even the smallest size does not fit flat', () => {
    const shown = counts('bar-counts-smaller', 360);
    expect(shown).toHaveLength(16);
    expect(shown.filter(({ turned }) => turned).length).toBeGreaterThan(8);
  });

  it('is left out only when nothing fits, and the receipt names each one', () => {
    expect(counts('bar-counts-left-out', 760)).toHaveLength(48);
    expect(counts('bar-counts-left-out', 360).length).toBeLessThan(48);
    expect(caseOf('bar-counts-left-out').receipt).toContain(
      'text: at 360px 38 words had no room beside the others and are not printed: 903, 808, 723, 647, 580 and 33 more.'
    );
  });

  it('keeps every count of the upset plot at 360 px', () => {
    // R44: the counts were left out at 360 px while a smaller size or a turned word fit.
    expect(counts('R44-upset', 360)).toHaveLength(9);
    expect(caseOf('R44-upset').receipt).toBe('Drawn: 36 points, 9 bars, 9 words.');
  });

  it('rests above the x axis line on a bar that is almost nothing, flat at the page size', () => {
    expect(caseOf('counts-on-tiny-bars').receipt).toBe('Drawn: 5 bars, 5 words.');
    for (const width of [760, 360]) {
      // Bars stand on the x axis line, so the line is where their boxes end.
      const axis = Math.max(
        ...sceneOf('counts-on-tiny-bars', width).sc.marks.map(({ box }) => box![3])
      );
      const shown = counts('counts-on-tiny-bars', width);
      expect(shown).toHaveLength(5);
      for (const { box, size, turned } of shown) {
        expect(box[3]).toBeLessThan(axis - 1);
        // Without room kept above the line, a count on a bar of 0 touched it and every count was turned.
        expect([size, !!turned]).toEqual([C.textSize(width), false]);
      }
    }
  });

  it('is never written inside a bar it is wider than', () => {
    for (const width of [760, 360]) {
      const { sc } = sceneOf('label-wider-than-its-bar', width);
      const bars = sc.marks.filter(({ box }) => box).map(({ box }) => box!);
      const shown = counts('label-wider-than-its-bar', width);
      expect(shown).toHaveLength(3);
      for (const { box, text } of shown) {
        const middle = (box[0] + box[2]) / 2;
        const bar = bars.reduce((a, b) =>
          Math.abs((a[0] + a[2]) / 2 - middle) <= Math.abs((b[0] + b[2]) / 2 - middle) ? a : b
        );
        if ((box[1] + box[3]) / 2 > bar[1])
          expect([box[0] >= bar[0], box[2] <= bar[2]], `${width}px ${text}`).toEqual([true, true]);
      }
    }
  });
});

/** The y of the x axis line: where the tick marks under the names start. */
const axisLine = (sc: Scene) =>
  Number(
    /^M[\d.]+ ([\d.]+)V/.exec(
      sc.ops.find((o) => o.axis && /^M[\d.]+ [\d.]+V/.test(o.d ?? ''))!.d!
    )![1]
  );
/**
 * Where a count of a bar below zero stands: 4 px under the bar's end, or inside the bar 4 px short of it, and in either
 * case 4 px or more above the x axis line. A count over a bar above zero rests on its top (sharing that edge by the
 * line under the digits) and never runs into the bar.
 */
const placeOf = (sc: Scene, word: Word) => {
  const middle = (word.box[0] + word.box[2]) / 2;
  const bar = sc.marks.map(({ box }) => box).find((b) => b && b[0] <= middle && b[2] >= middle)!;
  const [, top, , bottom] = word.box;
  if (!/^[-−]/.test(String(word.text))) return bottom <= bar[1] + 1 ? 'over' : 'across';
  if (bottom > axisLine(sc) - 4 + 1e-9) return 'on the axis line';
  if (top >= bar[3] + 4 - 1e-9) return 'under';
  return top >= bar[1] && bottom <= bar[3] - 4 + 1e-9 ? 'inside' : 'across';
};

describe('a number written under a bar that falls below zero', () => {
  const places = (name: string, width: number) => {
    const { sc } = sceneOf(name, width);
    const shown = sc.words.filter(({ role }) => role === 'name');
    expect(shown, `${width}px`).toHaveLength(sc.marks.length);
    return shown.map((word) => [String(word.text), placeOf(sc, word), !!word.turned] as const);
  };

  it.each(['counts-under-negative-bars', 'counts-under-the-lowest-bar'])(
    '%s stands 4 px under the end of its bar, flat, with room kept under the lowest bar',
    (name) => {
      expect(caseOf(name).receipt).not.toMatch(/touches the x axis line/);
      for (const width of [760, 360])
        for (const [text, place, turned] of places(name, width))
          expect([place, turned], `${width}px ${text}`).toEqual([
            /^[-−]/.test(text) ? 'under' : 'over',
            false,
          ]);
    }
  );

  it('is turned under its end, or inside a long bar, when sixteen do not fit flat', () => {
    const narrow = places('counts-under-many-negative-bars', 360);
    expect(narrow.every(([, , turned]) => turned)).toBe(true);
    expect(new Set(narrow.map(([, place]) => place))).toEqual(new Set(['under', 'inside']));
    expect(
      places('counts-under-many-negative-bars', 760).every(([, place]) => place === 'under')
    ).toBe(true);
  });
});

describe('a number written under a bar on an axis the script fixed', () => {
  it('stands under the end, or inside it, and never across the end or near the x axis line', () => {
    // With the low end given, the axis cannot grow, so the room under the lowest bar runs out step by step.
    const seen = new Set<string>();
    for (let low = 3; low <= 4.5; low += 0.05)
      for (const width of [760, 360]) {
        const data = {
          table: [
            { g: 'a', v: -3 },
            { g: 'b', v: 5 },
            { g: 'c', v: -1 },
          ],
          script: `plot({x: 'g', y: 'v'}).bars().text({text: 'v'}).y({domain: [-${low.toFixed(2)}, 6]})`,
        };
        const { fig } = kit.settled(data, run);
        const sc = kit.scene(fig, { width, size: C.textSize(width), L });
        const at = `${width}px, low end -${low.toFixed(2)}`;
        expect(kit.check(fig, sc).said.join(' '), at).not.toMatch(/touches the x axis line/);
        for (const word of sc.words.filter(({ role }) => role === 'name')) {
          const place = placeOf(sc, word);
          expect(['under', 'inside', 'over'], `${at}: ${String(word.text)} is ${place}`).toContain(
            place
          );
          if (/3$/.test(String(word.text))) seen.add(place);
        }
      }
    // The steps reach both: room under the end, and then none.
    expect(seen).toEqual(new Set(['under', 'inside']));
  });
});

describe('a figure with too many marks', () => {
  it('is refused past 50,000 marks, and the refusal says how to join or bin them', () => {
    expect(refusal('too-many-marks')).toBe(
      'The plot would draw 50,001 marks; it draws 50,000 at most. Join rows with of, or bin them with .hist().'
    );
  });

  it('draws 50,000 marks, and counts a line, a box or a histogram bar as one', () => {
    const rows = (n: number) =>
      `Array.from({length: ${n}}, (_, i) => ({a: i % 997, b: (i * 7919) % 1000, g: 'g' + (i % 3)}))`;
    const settles = (script: string) => () => kit.settled({ table: [{ n: 1 }], script }, run);
    expect(settles(`plot(${rows(50000)}, {x: 'a', y: 'b'}).points()`)).not.toThrow();
    // 60,000 rows drawn as one line, three boxes or binned are a few marks.
    for (const layer of ['line()', 'hist()'])
      expect(
        settles(`plot(${rows(60000)}, {x: 'b'${layer === 'line()' ? ", y: 'a'" : ''}}).${layer}`)
      ).not.toThrow();
    expect(settles(`plot(${rows(60000)}, {x: 'g', y: 'b'}).box()`)).not.toThrow();
    // The cap counts every layer: 30,000 points and 30,000 words are 60,000 marks.
    expect(settles(`plot(${rows(30000)}, {x: 'a', y: 'b'}).points().text({text: 'g'})`)).toThrow(
      /^The plot would draw 60,000 marks;/
    );
  });

  // Live check, 2026-12-15: 400,000 points ran out of time before they were counted.
  it('counts the rows before it reads them, and leaves out a row with no place', () => {
    const settles = (script: string) => () => kit.settled({ table: [{ n: 1 }], script }, run);
    // A row the kit may count but never list: its columns are read only after the count.
    const unlisted = `const one = new Proxy({a: 1, b: 2}, {ownKeys() { throw new Error('listed'); }});
      plot(Array.from({length: 60001}, () => one), {x: 'a', y: 'b'}).points()`;
    expect(settles(unlisted)).toThrow(
      /^The plot would draw 60,001 marks; it draws 50,000 at most\. Join rows with of, or bin them with \.hist\(\)\.$/
    );
    // 60,000 rows, of which 15,000 have no y, are 45,000 points, and so are rows whose last 15,000 have none.
    const gaps = (test: string) =>
      `plot(Array.from({length: 60000}, (_, i) => ({a: i, b: ${test} ? i : null})), {x: 'a', y: 'b'}).points()`;
    for (const test of ['i % 4', 'i < 45000']) expect(settles(gaps(test)), test).not.toThrow();
  });
});

describe('a plot with more groups than colors', () => {
  const GREEK = [
    'Alpha',
    'Beta',
    'Gamma',
    'Delta',
    'Epsilon',
    'Zeta',
    'Eta',
    'Theta',
    'Iota',
    'Kappa',
  ];
  const said = (names: string[]) => {
    const rows = names.flatMap((g) => [0, 1, 2].map((t) => ({ t, v: t + g.length, g })));
    const script = "plot(TABLE, {x: 't', y: 'v', color: 'g'}).line()";
    return kit.dry({ table: rows, script }, run, { L }).receipt;
  };

  it('says which groups share the gray past the tenth, once', () => {
    const receipt = said([...GREEK, 'Lambda', 'Mu']);
    const sentence =
      'Groups past the tenth (Lambda, Mu) share the gray; group them or split the figure.';
    expect(receipt.split(sentence)).toHaveLength(2);
    expect(said([...GREEK, 'Lambda', 'Mu', 'Nu', 'Xi', 'Omicron'])).toContain(
      'Groups past the tenth (Lambda, Mu, Nu and 2 more) share the gray;'
    );
  });

  it('says nothing for ten groups, or for a quiet group that is gray by intent', () => {
    for (const names of [GREEK, [...GREEK, 'Other']])
      expect(said(names), names[names.length - 1]).not.toContain('past the tenth');
  });
});

describe('a table with nothing in it', () => {
  it('is said to have no rows, or no columns, not an empty list', () => {
    expect(refusal('empty-table')).toBe('points: no column "dose" for x. The table has no rows.');
    expect(() =>
      kit.settled({ table: [{}], script: "plot({x: 'a', y: 'b'}).points()" }, run)
    ).toThrow('points: no column "a" for x. The table has no columns.');
  });
});

describe('words written on a heatmap', () => {
  it('are said when they sit on cells they do not label', () => {
    // R41e writes its gene names from another table over the last sample's cells.
    for (const width of [760, 360])
      expect(dry('R41e-numeric').receipt).toContain(
        `At ${width}px 10 words of text sit on cells they do not label: "GENE1", "GENE2", "GENE3" and 7 more. Put them in a plot beside the cells, as .right(plot(table, {y}).text({...}), {size: 0.3}).`
      );
    // Each of these names fits inside the one cell it sits on, so no edge is crossed to see.
    const { sc } = sceneOf('names-on-cells-they-do-not-label', 360);
    const cells = sc.ops.filter((o) => o.op === 'tile') as unknown as { box: Box }[];
    const inside = (a: Box, b: Box) =>
      a[0] >= b[0] - 1 && a[2] <= b[2] + 1 && a[1] >= b[1] - 1 && a[3] <= b[3] + 1;
    const names = sc.words.filter((w) => ['TP53', 'MYC', 'EGFR'].includes(textOf(w)));
    expect(names.map((w) => cells.some((c) => inside(w.box, c.box)))).toEqual([true, true, true]);
    expect(dry('names-on-cells-they-do-not-label').problems).toEqual(
      [760, 360].map(
        (width) =>
          `At ${width}px 3 words of text sit on cells they do not label: "TP53", "MYC", "EGFR". Put them in a plot beside the cells, as .right(plot(table, {y}).text({...}), {size: 0.3}).`
      )
    );
  });

  it("are said when a cell's own word runs over its edge", () => {
    expect(dry('a-cells-own-word-over-its-edge').problems).toEqual([
      'At 360px 3 words of text run over the edge of a cell: "highest in EGFR", "highest in TP53", "highest in MYC". Keep each word inside one cell, or put them in a plot beside it, as .right(plot(table, {y}).text({...}), {size: 0.3}).',
    ]);
  });

  it('are not said when each sits inside its own cell', () => {
    expect(caseOf('numbers-in-cells').receipt).toBe('Drawn: 9 cells, 9 words.');
    expect(dry('numbers-in-cells').problems).toEqual([]);
  });

  it('are not said when they stand in a plot beside it, as the sentence says to do', () => {
    // R41e's names, moved to .right(...) with the same tables.
    expect(caseOf('names-beside-a-heatmap').data.script).toContain('.right(names, {size: 0.15})');
    expect(dry('names-beside-a-heatmap').receipt).toBe('Drawn: 80 cells, 27 links, 10 words.');
  });
});

// The gaps the lane reviews found, each with a case in plot-cases.json and a picture looked at.
type Op = Record<string, unknown> & { op: string };
const { lookLayer } = (await import(
  /* @vite-ignore */ pathToFileURL(resolve(FIGURE, 'look.mjs')).href
)) as {
  lookLayer: (
    words: unknown,
    style: FigureStyle,
    adapters: unknown
  ) => {
    normalize(raw: unknown): { look: unknown };
    bind(look: unknown, kind: string, payload: unknown, env: unknown): LookBound;
    check(raw: unknown, kind: string, payload: unknown, envs: unknown[]): { say: string };
  };
};
/** A scene whose ops are read for their own fields. */
type LookedScene = Omit<Scene, 'ops'> & { ops: Op[] };
interface LookBound {
  use(type: string, items: unknown): void;
}
const ADAPTERS = read<Record<string, unknown>>(
  'crates/biorouter-mcp/src/autovisualiser/figure/look-adapters.json'
);
const LL = lookLayer(LW, S, ADAPTERS);
const envOf = (mode: 'light' | 'dark') => {
  const Lm = C.look('parchment', mode);
  return { mode, family: 'parchment', colors: { ...Lm, defaultColors: Lm.colors } };
};
/** A case drawn with its own look, bound as the page binds it; with no look, as the page draws it plain. */
const lookedAt = (name: string, width: number, withLook = true) => {
  const c = caseOf(name) as Case & { data: { look?: unknown } };
  const { fig } = kit.settled(c.data, run) as {
    fig: Figure & { main?: string; types: Record<string, unknown> };
  };
  const look =
    withLook && c.data.look
      ? LL.bind(
          LL.normalize(c.data.look).look,
          `plot.${fig.main}`,
          { marks: fig.types },
          envOf('light')
        )
      : undefined;
  if (look) for (const [type, items] of Object.entries(fig.types)) look.use(type, items);
  const scene = kit.scene as (fig: Figure, at: Record<string, unknown>) => LookedScene;
  return scene(fig, { width, size: C.textSize(width), L, look });
};
const lookSays = (name: string, look: unknown) => {
  const { main, marks } = dry(name);
  return LL.check(look, `plot.${main}`, { marks }, [envOf('light'), envOf('dark')]).say;
};
const meetsBox = (a: Box, b: Box) => a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1];
const wordsOf = (sc: Scene, role: string) => sc.words.filter((w) => w.role === role);
const textOf = (w: Word) => [w.text].flat().join(' ');

describe('a fit kept out of the key', () => {
  it('is drawn, and the key shows the points alone', () => {
    expect(caseOf('fit-left-out-of-the-key').receipt).toMatch(/^Drawn: 10 points, /);
    for (const width of [760, 360]) {
      const { sc } = sceneOf('fit-left-out-of-the-key', width);
      expect(sc.key.map((k) => k.name)).toEqual(['A', 'B']);
      expect((sc.key as { mark?: string }[]).map((k) => k.mark)).toEqual([undefined, undefined]);
    }
  });
});

describe('a side plot that hides its axis', () => {
  it('leaves the main plot its names', () => {
    for (const width of [760, 360]) {
      const ticks = wordsOf(sceneOf('side-plot-hides-only-its-own-axis', width).sc, 'tick').map(
        textOf
      );
      for (const name of ['Overall', 'Age under 65', 'Age 65 or older', 'Female', 'Male'])
        expect(ticks, `${width}px`).toContain(name);
    }
  });

  it('leaves a heatmap its gene names beside a tree', () => {
    const cells = (caseOf('R41-heatmap-dendrogram').data as { table: { cells: string } }).table
      .cells;
    const genes = [
      ...new Set(
        cells
          .trim()
          .split('\n')
          .slice(1)
          .map((line) => line.split(',')[0])
      ),
    ];
    expect(genes).toHaveLength(10);
    const ticks = wordsOf(sceneOf('R41-heatmap-dendrogram', 760).sc, 'tick').map(textOf);
    for (const gene of genes) expect(ticks).toContain(gene);
  });
});

describe('panel letters beside a shared y title', () => {
  it.each([
    ['column-title-clear-of-letters', 760],
    ['column-title-clear-of-letters', 360],
    ['row-of-different-names-titled', 360],
  ] as const)('%s at %spx: no letter touches a title, and the letters line up', (name, width) => {
    const { sc } = sceneOf(name, width);
    const letters = wordsOf(sc, 'letter'),
      titles = wordsOf(sc, 'axis');
    expect(letters.map(textOf)).toEqual(['A', 'B']);
    for (const l of letters)
      for (const t of titles) expect(meetsBox(l.box, t.box), `${l.text} ${t.text}`).toBe(false);
    expect(new Set(letters.map((w) => Math.round(w.box[0]))).size).toBe(1);
  });
});

describe('panels that plot different columns', () => {
  it('give each its own x title', () => {
    for (const width of [760, 360]) {
      const titles = wordsOf(sceneOf('row-of-different-names-titled', width).sc, 'axis').map(
        textOf
      );
      expect(titles, `${width}px`).toEqual(expect.arrayContaining(['drug', 'dose', 'viability']));
    }
  });
});

describe('the marks a look reads', () => {
  it('carry where each is drawn, as x and y', () => {
    const bar = dry('01-bars-sem').marks.bar[0];
    expect([bar.v.x, bar.v.y]).toEqual(['WT', bar.v.value]);
    const point = dry('02-scatter-marginals').marks.point[0];
    expect(typeof point.v.x).toBe('number');
    expect(typeof point.v.y).toBe('number');
  });

  it('let a look see a log axis over zeros', () => {
    expect(lookSays('look-log-over-zeros', { y: { log: true } })).toContain(
      'y log scale was not used: 1 value is 0 or below'
    );
  });
});

describe('words a layer takes', () => {
  it('fade points, bars and fits by opacity', () => {
    const pts = sceneOf('opacity-on-a-crowd', 760).sc.ops as Op[];
    const marks = (pts.find((o) => o.op === 'points')!.marks as { opacity?: number }[]).map(
      (m) => m.opacity
    );
    expect(new Set(marks)).toEqual(new Set([0.45]));
    const bars = (sceneOf('opacity-and-weight', 760).sc.ops as Op[]).filter((o) => o.op === 'bar');
    expect(bars.map((o) => o.opacity)).toEqual(Array(6).fill(0.55));
  });

  it('draw error bars heavier by weight', () => {
    const lines = (sceneOf('opacity-and-weight', 760).sc.ops as Op[]).filter(
      (o) => o.op === 'line' && !o.axis
    );
    expect(lines.map((o) => o.width)).toEqual(Array(6).fill(S.marks.boxLine * 2));
  });

  it('keep a whole plot out of the key, its groups still colored apart', () => {
    for (const width of [760, 360]) {
      const { sc } = sceneOf('plot-without-a-key', width);
      expect(sc.key).toEqual([]);
      const colors = (sc.ops as Op[]).find((o) => o.op === 'points')!.marks as { color: string }[];
      expect(new Set(colors.map((m) => m.color)).size).toBe(2);
    }
  });

  it('say in one sentence what to use where they cannot be honored', () => {
    expect(caseOf('opacity-refused-on-text').receipt).toBe(
      'This figure could not be drawn. text takes no opacity, since its ink is chosen to read on what lies under it; ' +
        'for a quieter word, use color: "muted". Line 1: plot({x: "dose", y: "viability"}).points().text({text: "drug", opacity: 0.5})'
    );
    const table = 'x,y\n1,2\n2,3';
    const said = (script: string) => kit.dry({ title: 't', table, script }, run, { L }).receipt;
    expect(said('plot({x: "x", y: "y"}).points({opacity: 2})')).toMatch(
      /^This figure could not be drawn\. points: opacity is a number from 0 to 1, as 0\.5; it is 2\./
    );
    expect(said('plot({x: "x", y: "y"}).points().errors({y: ["y", "y"], weight: 5})')).toContain(
      'errors: weight is times the usual width, at most 3; 5 is drawn as 3.'
    );
    expect(said('plot({x: "x", y: "y", legend: "corner"}).points()')).toMatch(
      /^This figure could not be drawn\. plot: legend is true or false; it is "corner"\./
    );
  });
});

describe('a look on a plot', () => {
  it('takes the gap away between bars', () => {
    const width = (sc: LookedScene) =>
      sc.ops.filter((o) => o.op === 'bar').map((o) => (o.box as Box)[2] - (o.box as Box)[0]);
    const plain = width(lookedAt('look-gap-none-on-bars', 760, false)),
      none = width(lookedAt('look-gap-none-on-bars', 760));
    for (const [i, w] of none.entries()) expect(w).toBeGreaterThan(plain[i] * 1.5);
  });

  it('draws grid lines under the marks', () => {
    const grid = (sc: LookedScene) => sc.ops.filter((o) => o.op === 'line' && o.grid);
    expect(grid(lookedAt('look-grid-on-points', 760, false))).toEqual([]);
    const lines = grid(lookedAt('look-grid-on-points', 760));
    expect(lines.length).toBeGreaterThan(4);
    for (const o of lines) expect(o.axis).toBe(1);
  });

  it('takes the numbers off the bars with labels "none"', () => {
    expect(wordsOf(lookedAt('look-labels-none-on-bars', 760, false), 'value')).toHaveLength(6);
    expect(wordsOf(lookedAt('look-labels-none-on-bars', 760), 'value')).toEqual([]);
  });

  it('hides the color scale with legend "none", and puts it under the plot with "bottom"', () => {
    const ramps = (sc: LookedScene) => sc.ops.filter((o) => o.op === 'ramp');
    for (const width of [760, 360]) {
      const plain = lookedAt('look-legend-none-hides-the-scale', width, false);
      expect(ramps(plain)).toHaveLength(1);
      expect(ramps(lookedAt('look-legend-none-hides-the-scale', width))).toEqual([]);
      const under = lookedAt('look-legend-bottom-moves-the-scale', width),
        low = Math.max(...wordsOf(under, 'tick').map((w) => w.box[3]));
      expect(ramps(under)).toHaveLength(1);
      expect(ramps(under)[0].y as number).toBeGreaterThan(low);
      expect(under.height).toBeGreaterThan(plain.height);
    }
  });

  it('says a bar plot draws no shapes', () => {
    expect(lookSays('look-gap-none-on-bars', { shapes: true })).toContain(
      'shapes: this figure has no groups of points or lines'
    );
  });
});

describe('a tool row', () => {
  // The catalog that names every kind gains `plot` with the Rust side; the row's words come first.
  it('reads "Rendering plot" for a plot', () => {
    expect(FIGURE_COPY.render(FIGURE_NAMES.plot)).toBe('Rendering plot');
  });
});

describe('font-widths.json', () => {
  it('is what the bundled font gives', () => {
    const made = spawnSync(
      process.execPath,
      [resolve(ROOT, 'scripts/figures/make-font-widths.mjs'), '--check'],
      { encoding: 'utf8' }
    );
    expect(made.stderr).toBe('');
    expect(made.status).toBe(0);
  });
});

describe('the twenty requests of the plot preflight', () => {
  interface Axis {
    kind: string;
    domain?: [number, number];
    names?: string[];
  }
  interface Plotted {
    ax: { x: Axis; y: Axis };
    layers: { type: string; x?: unknown; name?: unknown }[];
  }
  interface Settled {
    fig: { all: Plotted[] };
    again: (values: Record<string, unknown>) => { all: Plotted[] };
  }
  const planOf = (name: string) => kit.settled(caseOf(name).data, run) as unknown as Settled;
  const ticksOf = (name: string, width: number) =>
    sceneOf(name, width)
      .sc.words.filter((w) => w.role === 'tick')
      .map((w) => [w.text].flat().join(' '));

  it('lays bars across a few numbers when their names are on y', () => {
    const [p] = planOf('bars-across-few-numbers').fig.all;
    expect([p.ax.x.kind, p.ax.y.kind]).toEqual(['number', 'names']);
    const bars = (
      sceneOf('bars-across-few-numbers', 760).sc.ops as { op: string; box?: Box }[]
    ).filter((o) => o.op === 'bar');
    const sizes = bars.map(({ box }) => [box![2] - box![0], box![3] - box![1]]);
    expect(new Set(sizes.map(([, h]) => Math.round(h))).size).toBe(1);
    expect(new Set(sizes.map(([w]) => Math.round(w))).size).toBe(5);
  });

  it('holds a bar race to one number axis while its names follow each frame', () => {
    const plan = planOf('frames-bars-reorder');
    const frames = [2000, 2001, 2002, 2003].map((year) => plan.again({ year }).all[0]);
    for (const p of frames) expect([p.ax.x.kind, p.ax.y.kind]).toEqual(['number', 'names']);
    expect(new Set(frames.map((p) => JSON.stringify(p.ax.x.domain))).size).toBe(1);
    expect(frames[0].ax.x.domain![1]).toBeGreaterThanOrEqual(940);
    expect(frames[0].ax.y.names).not.toEqual(frames[3].ax.y.names);
  });

  it('keeps each name of a bar race in its own color while the bars reorder and names come and go', () => {
    const plan = planOf('frames-bars-keep-colors');
    const colors = new Map<string, Set<string>>();
    const orders = [2000, 2001, 2002].map((year) => {
      const fig = plan.again({ year }) as unknown as Figure;
      const bars = (
        kit.scene(fig, { width: 760, size: C.textSize(760), L }).ops as {
          op: string;
          m?: { name: string; color: string };
        }[]
      ).filter((o) => o.op === 'bar');
      for (const { m } of bars)
        colors.set(m!.name, (colors.get(m!.name) ?? new Set()).add(m!.color));
      return bars.map(({ m }) => m!.name).join(' ');
    });
    // The bars do reorder, and a journal leaves the top three and comes back.
    expect(new Set(orders).size).toBe(3);
    expect([...colors.keys()].sort()).toEqual(['Cell', 'NEJM', 'Nature', 'Science']);
    for (const [name, seen] of colors) expect([...seen], name).toHaveLength(1);
    expect(new Set([...colors.values()].map((seen) => [...seen][0])).size).toBe(4);
  });

  it('prints years whole, under the slider and on the axis, held to the years drawn', () => {
    expect(caseOf('frames-over-years').receipt).toContain('year = 2004');
    for (const width of [760, 360]) {
      const ticks = ticksOf('frames-over-years', width).filter((t) => /^\d{4}$/.test(t));
      expect(ticks.length, `${width}px`).toBeGreaterThanOrEqual(3);
      expect(ticksOf('frames-over-years', width).some((t) => t.includes(','))).toBe(false);
    }
    const [p] = planOf('frames-over-years').fig.all;
    expect(p.ax.x.domain![0]).toBeGreaterThanOrEqual(1999);
    expect(p.ax.x.domain![1]).toBeLessThanOrEqual(2011);
  });

  it('names bars over years one year each', () => {
    const [p] = planOf('bars-over-years').fig.all;
    expect(p.ax.x.names).toEqual([
      '2001',
      '2002',
      '2003',
      '2004',
      '2005',
      '2006',
      '2007',
      '2008',
      '2009',
      '2010',
    ]);
  });

  it('holds a slider curve to one y axis that the tallest curve fits', () => {
    const plan = planOf('slider-curve-axes-hold');
    const [narrow, wide] = [0.5, 3].map((sd) => plan.again({ sd }).all[0].ax.y.domain!);
    expect(narrow).toEqual(wide);
    expect(narrow[1]).toBeGreaterThanOrEqual(1 / (0.5 * Math.sqrt(2 * Math.PI)));
  });

  it('prints every well of a 96 well plate at 760 px, and says so when none fit at 360', () => {
    const values = (width: number) =>
      sceneOf('plate-96-values', width).sc.words.filter((w) => w.role === 'value').length;
    expect(values(760)).toBe(96);
    expect(values(360)).toBe(0);
    expect(caseOf('plate-96-values').receipt).toContain('at 360px 96 labels of 96 had no room');
  });

  it("draws a rule or band at a column's name at that column's values", () => {
    const [funnel] = planOf('rule-at-a-column').fig.all;
    expect(funnel.ax.x.kind).toBe('number');
    expect(funnel.layers.filter((l) => l.type === 'rule').map((l) => l.x)).toEqual([0.24]);
    const [track] = planOf('rule-and-band-own-table').fig.all;
    expect(track.layers.filter((l) => l.type === 'rule').map((l) => l.x)).toEqual([2.8, 7.1]);
    expect(track.layers.filter((l) => l.type === 'band').map((l) => [l.x, l.name])).toEqual([
      [[2, 3.5], 'Exon 1'],
      [[6.5, 8], 'Exon 2'],
    ]);
    // A name on an axis of names is still a place there.
    const [mice] = planOf('rule-at-a-name').fig.all;
    expect(mice.ax.x.names).toEqual(['WT', 'KO']);
  });

  it("reads #444 as a color and one shape word as every point's shape, so neither is a group", () => {
    const { sc } = sceneOf('colors-of-three-hex-digits-and-one-shape', 760);
    expect(sc.key).toEqual([]);
    const marks = sc.marks as { type: string; color?: string; shape?: string }[];
    const points = marks.filter((m) => m.type === 'points' || m.shape !== undefined);
    expect(points.length).toBeGreaterThan(0);
    for (const m of points) expect([m.color, m.shape]).toEqual(['#444444', 'triangle-right']);
  });

  it("writes the numbers another library's axis format asks for", () => {
    const ticks = ticksOf('axis-format-of-another-library', 760);
    expect(ticks).toContain('40,000');
    expect(ticks).toContain('20%');
    expect(ticks.filter((t) => t.endsWith(',d') || t.endsWith('%%'))).toEqual([]);
  });
});

/**
 * Round 3 of the figure acceptance: what models wrote in round 2. Words a script places were set where
 * the model said, on curves, arrows and their own baselines; a band's name was written twice; and
 * words another library uses for the same thing were refused.
 */
describe('words a script places', () => {
  type Data = { table: unknown; script: string; controls?: unknown };
  const at = (data: Data, width: number, look: Look = L) => {
    const { fig } = kit.settled(data, run);
    const sc = kit.scene(fig, { width, size: C.textSize(width), L: look });
    return { sc, said: kit.check(fig, sc).said.join(' ') };
  };
  const both = (data: Data) => [760, 360].map((width) => ({ width, ...at(data, width) }));
  const textOf = (w: Word) => [w.text].flat().join(' ');

  it('stand clear of the curve they label', () => {
    const data = {
      table: 'dose,v\n1,97\n3,91\n10,75\n30,50\n100,23\n300,9\n1000,3',
      script:
        'plot({x: "dose", y: "v"}).line().points().x({log: true}).text([{dose: 30, v: 50, t: "IC50 = 30 nM"}], {x: "dose", y: "v", text: "t"})',
    };
    for (const { width, said } of both(data))
      expect(said, `${width}px`).not.toMatch(/sits? on points or lines/);
  });

  it("stand past an arrow's tip, not on the arrow", () => {
    const data = {
      table: {
        pts: 'pc1,pc2\n-0.4,0.3\n0.2,-0.5\n0.5,0.4\n-0.3,-0.2\n0.1,0.1',
        load: 'name,x,y\nIL6,0.8,0.6\nTNF,-0.7,0.7\nALB,-0.6,-0.6\nCRP,0.9,-0.2',
      },
      script:
        'plot(TABLE.pts, {x: "pc1", y: "pc2", aspect: 1}).points().links(TABLE.load.map((l) => ({x0: 0, y0: 0, x1: l.x, y1: l.y})), {x: ["x0", "x1"], y: ["y0", "y1"], arrow: true}).text(TABLE.load, {x: "x", y: "y", text: "name"})',
    };
    for (const { width, said } of both(data)) {
      expect(said, `${width}px`).not.toMatch(/sits? on points or lines/);
      expect(said, `${width}px`).not.toContain('axis line');
    }
  });

  it('keep a ridge name off its own baseline', () => {
    const data = {
      table:
        'g,x,y\nT cells,0,2\nT cells,2,2.9\nT cells,4,2.1\nT cells,6,2\nB cells,0,1\nB cells,2,1.2\nB cells,4,1.9\nB cells,6,1\nNK,0,0\nNK,2,0.7\nNK,4,0.2\nNK,6,0',
      script:
        'const names = [{g: "T cells", b: 2}, {g: "B cells", b: 1}, {g: "NK", b: 0}];\nplot({x: "x", y: "y", color: "g", legend: false}).area({series: "g"}).text(names, {x: () => 0, y: "b", text: "g", anchor: "start"}).y({hide: true})',
    };
    for (const { width, said, sc } of both(data)) {
      expect(said, `${width}px`).not.toMatch(/sits? on points or lines/);
      expect(said, `${width}px`).not.toContain('axis line');
      // Each name stands above its own ridge: the order down the page is the order of the baselines.
      const names = sc.words.filter((w) => w.role === 'name');
      expect(names.sort((a, b) => a.box[1] - b.box[1]).map(textOf)).toEqual([
        'T cells',
        'B cells',
        'NK',
      ]);
    }
  });

  it('write a band or rule name once when a text layer already prints it', () => {
    const dosing = {
      table: {
        conc: 'day,c\n0,10\n1,7\n2,5\n3,3.5\n4,2.5\n5,9.8\n6,7\n7,5\n8,3.5\n9,2.4',
        doses: 'start,end,label,lx,ly\n0,0.4,dose,0.2,11\n5,5.4,dose,5.2,11',
      },
      script:
        'plot(TABLE.conc, {x: "day", y: "c"}).band(TABLE.doses, {x: ["start", "end"], name: "dose"}).line().text(TABLE.doses, {x: "lx", y: "ly", text: "label"})',
    };
    const bias = {
      table: 'm,d\n80,2\n100,-3\n120,5\n150,1\n180,7\n200,-1\n230,3\n250,4',
      script:
        'plot({x: "m", y: "d"}).points().rule({y: 2.4, name: "Bias 2.4"}).text([{m: 250, d: 2.4, t: "Bias 2.4"}], {x: "m", y: "d", text: "t", anchor: "end", dy: -4})',
    };
    for (const width of [760, 360]) {
      const words = (data: Data, text: string) =>
        at(data, width).sc.words.filter((w) => textOf(w) === text).length;
      expect(words(dosing, 'dose'), `${width}px`).toBe(2);
      expect(words(bias, 'Bias 2.4'), `${width}px`).toBe(1);
    }
    // Bands of one name with no text of their own carry the name once, where it fits best.
    const named = {
      table: 'x,y\n0,1\n9,2',
      script:
        'plot({x: "x", y: "y"}).line().band({x: [1, 2], name: "dose"}).band({x: [5, 6], name: "dose"})',
    };
    expect(at(named, 760).sc.words.filter((w) => textOf(w) === 'dose').length).toBe(1);
  });

  it('read anchor "left" and "right" as start and end, and move a word off the axis line', () => {
    const data = (anchor: string) => ({
      table: 'day,c\n0,10\n5,2\n9,8',
      script: `plot({x: "day", y: "c"}).line().text([{day: 0, c: 6, t: "dose"}], {x: "day", y: "c", text: "t", anchor: "${anchor}"})`,
    });
    expect(kit.dry(data('left'), run, { L }).receipt).toBe(
      kit.dry(data('start'), run, { L }).receipt
    );
    expect(kit.dry(data('center'), run, { L }).receipt).toBe('Drawn: 1 line, 1 word.');
    expect(kit.dry(data('right'), run, { L }).receipt).toBe(
      kit.dry(data('end'), run, { L }).receipt
    );
    expect(kit.dry(data('top'), run, { L }).receipt).toMatch(
      /text: anchor is "start", "middle" or "end", not "top"/
    );
  });

  it('hold a dark word color to reading contrast on a dark ground', () => {
    const dark = C.look('parchment', 'dark');
    const data = {
      table: 'x,y\n1,2\n2,3\n3,1',
      script:
        'plot({x: "x", y: "y"}).points().text([{x: 2, y: 1.5, t: "Pooled"}], {x: "x", y: "y", text: "t", color: "#202733"})',
    };
    const word = at(data, 760, dark).sc.words.find((w) => textOf(w) === 'Pooled') as Word & {
      color: string;
    };
    expect(C.contrast(word.color, dark.ground)).toBeGreaterThanOrEqual(4.5);
  });
});

describe('a plot laid out from what a model asked', () => {
  const said = (table: string, script: string) => kit.dry({ table, script }, run, { L }).receipt;

  it('keeps a plot tall enough to read when its aspect would flatten it, and says so', () => {
    const table = 'm,d\n80,-6\n100,-3\n120,5\n150,1\n180,7\n200,-1\n230,3\n250,10';
    const receipt = said(table, 'plot({x: "m", y: "d", aspect: 1.4}).points()');
    expect(receipt).toContain('plot: aspect 1.4 would make the plot');
    expect(receipt).toContain('too short to read');
    expect(receipt).toContain("for the plot's height give height, as plot({height: 300}).");
  });

  it('turns a y title on the main plot that would eat a quarter of its width', () => {
    const { fig } = kit.settled(
      {
        table: 'm,d\n80,-6\n100,-3\n120,5\n150,1\n180,7\n200,-1\n230,3\n250,10',
        script:
          'plot({x: "m", y: "d", aspect: 1.4}).points().y("Difference, Meter B − Meter A (mg/dL)")',
      },
      run
    );
    for (const width of [760, 360]) {
      const sc = kit.scene(fig, { width, size: C.textSize(width), L });
      const title = sc.words.filter(
        (w) => w.role === 'axis' && [w.text].flat().join(' ').includes('Meter')
      );
      expect(title.length, `${width}px`).toBeGreaterThan(0);
      expect(
        title.every((w) => w.turned),
        `${width}px`
      ).toBe(true);
    }
  });

  it('says when a domain the script set cuts a line or an area', () => {
    const table = 'x,y\n0,1\n1,2\n2,3\n3,4\n4,5';
    expect(said(table, 'plot({x: "x", y: "y"}).line().x({domain: [0, 3]})')).toBe(
      'Drawn: 1 line. line: 1 point of 5 lies outside the x domain [0, 3], so the line is cut there. Widen the domain or leave it out.'
    );
    expect(said(table, 'plot({x: "x", y: "y"}).area().y({domain: [0, 3]})')).toContain(
      'area: 2 points of 5 lie outside the y domain [0, 3], so the area is cut there.'
    );
    expect(said(table, 'plot({x: "x", y: "y"}).line().x({domain: [0, 10]})')).toBe(
      'Drawn: 1 line.'
    );
  });

  it('reads any CSS color a script writes, and names one it cannot read', () => {
    const table = 'x,y,g\n1,2,A\n2,3,B\n3,1,A';
    const { fig } = kit.settled(
      {
        table,
        script:
          'plot({x: "x", y: "y", color: "g"}).points().line({color: "hsl(20, 60%, 50%)"}).colors({A: "rgb(59, 111, 182)", B: "var(--fig-series-2)"})',
      },
      run
    );
    const sc = kit.scene(fig, { width: 760, size: 18, L });
    // hsl() is a color, not a group named "hsl(20, 60%, 50%)" with a name at its end.
    expect(sc.words.filter((w) => w.role === 'end')).toEqual([]);
    expect(said(table, 'plot({x: "x", y: "y"}).points({color: "rgb(59 111 182 / 50%)"})')).toBe(
      'Drawn: 3 points.'
    );
    expect(said(table, 'plot({x: "x", y: "y"}).points().rule({y: 2.5, color: "blurple"})')).toBe(
      'Drawn: 3 points, 1 reference line. The color "blurple" is not a color here, so it is drawn in ink. Give a word, as "steelblue", a hex, as "#3b6fb6", or rgb(59, 111, 182).'
    );
  });
});

describe('words other libraries use for the same thing', () => {
  const TABLE = 'x,y,g,lo,hi\n1,2,A,1,3\n2,3,A,2,4\n3,1,B,0,2\n4,4,B,3,5\n5,2,C,1,3';
  const drawn = (script: string) => {
    const data = { table: TABLE, script };
    const { fig } = kit.settled(data, run);
    const sc = kit.scene(fig, { width: 760, size: 18, L }) as Scene & {
      drawnBy: Map<unknown, number>;
    };
    return JSON.stringify({ ...sc, drawnBy: [...sc.drawnBy.values()] });
  };
  it.each([
    ['plot({x: "x", y: "y"}).line({strokeWidth: 5.5})', 'plot({x: "x", y: "y"}).line({weight: 2})'],
    ['plot({x: "x", y: "y"}).line({linewidth: 5.5})', 'plot({x: "x", y: "y"}).line({weight: 2})'],
    ['plot({x: "x", y: "y"}).line({lwd: 5.5})', 'plot({x: "x", y: "y"}).line({weight: 2})'],
    ['plot({x: "x", y: "y"}).line({width: 5.5})', 'plot({x: "x", y: "y"}).line({weight: 2})'],
    ['plot({x: "x", y: "y"}).line({alpha: 0.5})', 'plot({x: "x", y: "y"}).line({opacity: 0.5})'],
    ['plot({x: "x", y: "y", group: "g"}).line()', 'plot({x: "x", y: "y"}).line({series: "g"})'],
    [
      'plot({x: "x", y: "y", hover: ["g"]}).points()',
      'plot({x: "x", y: "y"}).points({hover: ["g"]})',
    ],
    [
      'plot({x: "x", y: "y"}).points({filter: (r) => r.g === "A"})',
      'plot({x: "x", y: "y"}).points(TABLE.filter((r) => r.g === "A"))',
    ],
    [
      'plot({x: "x", y: "y"}).points({filter: {g: ["A", "B"]}})',
      'plot({x: "x", y: "y"}).points(TABLE.filter((r) => r.g !== "C"))',
    ],
    ['plot({x: "x", y: "y"}).points({jitter: 0.2})', 'plot({x: "x", y: "y"}).points()'],
    ['plot({x: "x", y: "y"}).line({curve: "linear"})', 'plot({x: "x", y: "y"}).line()'],
    [
      'plot({x: "x", y: "y"}).line({curve: "stepAfter"})',
      'plot({x: "x", y: "y"}).line({step: true})',
    ],
    ['plot({x: "g", y: "y"}).box({outliers: false})', 'plot({x: "g", y: "y"}).box()'],
    [
      'plot({x: "g", y: "y"}).bars({of: "mean", orientation: "vertical"})',
      'plot({x: "g", y: "y"}).bars({of: "mean"})',
    ],
    [
      'plot({x: "g", y: "y"}).bars({of: "mean", sort: false})',
      'plot({x: "g", y: "y"}).bars({of: "mean"})',
    ],
    ['plot({x: "x", y: "y"}).text({label: "g"})', 'plot({x: "x", y: "y"}).text({text: "g"})'],
    [
      'plot({x: "x", y: "y"}).points().scale({x: {type: "log"}})',
      'plot({x: "x", y: "y"}).points().x({log: true})',
    ],
    ['plot({x: "x", y: "y"}).points().xLog10()', 'plot({x: "x", y: "y"}).points().x({log: true})'],
    [
      'plot({x: "x", y: "y"}).points().x({tickFormat: ".1f"})',
      'plot({x: "x", y: "y"}).points().x({format: ".1f"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().layer("line", {dash: true})',
      'plot({x: "x", y: "y"}).points().line({dash: true})',
    ],
    [
      'plot({x: "x", y: "y", color: "g"}).points().scaleColor({domain: ["A", "B"], range: ["steelblue", "orange"]})',
      'plot({x: "x", y: "y", color: "g"}).points().colors({A: "steelblue", B: "orange"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().band([{start: 1, end: 2, label: "dose"}])',
      'plot({x: "x", y: "y"}).points().band({x: [1, 2], name: "dose"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().band({xmin: 1, xmax: 2, label: "dose"})',
      'plot({x: "x", y: "y"}).points().band({x: [1, 2], name: "dose"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().band({x1: 1, x2: 2})',
      'plot({x: "x", y: "y"}).points().band({x: [1, 2]})',
    ],
  ])('%s draws what %s draws', (theirs, ours) => {
    expect(drawn(theirs)).toBe(drawn(ours));
  });

  it.each([
    [
      'plot("points", {x: "x", y: "y"})',
      'plot takes the options first and the layers after, as plot({x: "x", y: "y"}).points().',
    ],
    [
      'plot({x: "x", y: "y", dash: true}).line()',
      'plot has no option "dash"; give it to a layer, as .line({dash: true}).',
    ],
    [
      'plot({x: "x", y: "y", frame: "g"}).points()',
      'plot has no option "frame". For one picture for each "g", give data a control',
    ],
    [
      'plot({x: "x", y: "y", panel: "g"}).points()',
      'plot has no option "panel". For one panel for each "g", use facet, as facet(TABLE, "g", (rows, name) =>',
    ],
    [
      'plot({x: "x", y: "y"}).points().facet("g")',
      'For one panel for each value, use facet in place of plot',
    ],
    [
      'plot({x: "x", y: "y"}).filter((r) => r.g === "A").points()',
      'Give the layer its rows, as .points(TABLE.filter((r) => r.group === "A"))',
    ],
    [
      'plot({x: "x", y: "y"}).points().rects([{x: 1, x2: 2}])',
      'For a shaded range across the plot use .band({x: [1, 2], name: "Dose"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().marginalX()',
      'A plot beside the main one goes on a side, as .above(plot({x: "x"}).hist(), {size: 0.25}).',
    ],
    ['plot({x: "x", y: "y"}).points().color("g")', 'Did you mean plot({color: "g"})?'],
    ['plot({x: "x", y: "y"}).points().color("red")', 'Did you mean .points({color: "red"})?'],
    [
      'row(plot({x: "x", y: "y"}).points(), plot({x: "x", y: "y"}).line()).title("Two")',
      'row() takes no .title(). The figure\'s title goes in data beside the script, as "title": "Two"',
    ],
    [
      'plot({x: "x", y: "y"}).line({curve: "monotone"})',
      'line: curve "monotone" bends the line between its points; a line here joins them straight, or in steps with step: true.',
    ],
    [
      'plot({x: "x", y: "y"}).line({arrow: true})',
      'line has no arrow; an arrow is a link from one place to another, as .links({',
    ],
    [
      'plot({x: "g", y: "y"}).bars({sort: "descending"})',
      "bars: names follow the rows' order, so sort the rows first, as .bars(TABLE.slice().sort((a, b) => b.value - a.value)).",
    ],
    [
      'plot({x: "g", y: "y"}).box({outliers: true})',
      'box draws no single points past its whiskers; to show every value add points, as .box().points().',
    ],
    [
      'plot({x: "g", y: "y"}).box({position: 0.02})',
      'box: position is "dodge" or "identity"; to move the marks off their place give shift, as shift: 0.02.',
    ],
    [
      'plot({x: "g", y: "y"}).bars({of: "mean", orientation: "horizontal"})',
      'bars: orientation "horizontal" puts the names on y, but they are on x. Give the names to the other axis, as .bars({x: "y", y: "g"}).',
    ],
    [
      'plot({x: "x", y: "y"}).points().band([{a: 1, b: 2}])',
      'band: give its rows a start and an end, as .band(rows, {x: ["start", "end"], name: "label"})',
    ],
    [
      'plot({x: "x", y: "y"}).points().axis({x: {labels: true}})',
      'axis: its labels are the values themselves',
    ],
  ])('%s is refused with the form that works', (script, form) => {
    expect(kit.dry({ table: TABLE, script }, run, { L }).receipt).toContain(form);
  });

  it("writes a text layer's numbers in the format it gives", () => {
    const { fig } = kit.settled(
      {
        table: 'x,y\n1,0.123\n2,0.456',
        script: 'plot({x: "x", y: "y"}).text({text: "y", format: ".1f", dy: -12})',
      },
      run
    );
    const sc = kit.scene(fig, { width: 760, size: 18, L });
    expect(sc.words.filter((w) => w.role === 'name').map((w) => [w.text].flat().join(' '))).toEqual(
      ['0.1', '0.5']
    );
  });
});
