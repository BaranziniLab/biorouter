// @vitest-environment node
/**
 * The plot guide names only words the plot kit takes, and every example in it draws.
 *
 * `figure/text/plot-guide.md` is what `describe_figure {"kind": "plot"}` answers with, and a model
 * writes its first plot from it alone. A word the guide names that the kit refuses costs a failed
 * call and a retry (about 200 tokens), and a word the kit accepts but the guide never names is a
 * word no model reaches for. So this file reads the guide as text and asks the kit itself: every
 * function, method and option written in it, every value it lists, and every example it gives.
 *
 * The kit says what a layer takes in its own refusal ("points has no option ... It takes x, y,
 * ..."), so the lists here are the kit's, never copies of them.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import {
  figureCore,
  type FigureStyle,
} from '../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../../..');
const FIGURE = resolve(ROOT, 'crates/biorouter-mcp/src/autovisualiser/figure');
const text = (path: string) => readFileSync(resolve(FIGURE, path), 'utf8');
const json = <T>(path: string): T => JSON.parse(text(path)) as T;

const GUIDE = text('text/plot-guide.md');
const RENDER_FIGURE = text('text/render-figure.md');

type Box = [number, number, number, number];
interface Scene {
  height: number;
  words: { text: string | string[]; role: string; box: Box }[];
  key: { name: string; color: string; shape?: string }[];
  marks: { type?: string; shape?: string; box?: Box }[];
  ops: { op: string; axis?: number; d?: string; dash?: string | null; box?: Box }[];
}
interface Dry {
  drawn: boolean;
  receipt: string;
  problems: string[];
}
type Fn = (...args: unknown[]) => unknown;
/** A plot as a script holds it: every method gives the plot back. */
type Chain = { [method: string]: (...args: unknown[]) => Chain };
interface Api {
  plot: (...args: unknown[]) => Chain;
  row: Fn;
  column: Fn;
  facet: Fn;
  stats: Record<string, Fn>;
}
type Run = (script: string, names: string[], values: unknown[]) => void;
interface Plan {
  fig: { all: { ax: { y: { domain: number[] } } }[] };
  again: (values: Record<string, unknown>) => Plan['fig'];
}
interface Kit {
  read(table: unknown): { api: Api };
  dry(data: unknown, run: Run, options: { L: unknown }): Dry;
  settled(data: unknown, run: Run): Plan & { fig: unknown };
  scene(fig: unknown, at: { width: number; size: number; L: unknown }): Scene;
  fields(list: unknown): { type: string }[];
}

const { plotKit } = (await import(
  /* @vite-ignore */ pathToFileURL(resolve(FIGURE, 'plot.mjs')).href
)) as { plotKit: (C: unknown, S: FigureStyle, LW: unknown) => Kit };
const S = json<FigureStyle>('figure-style.json');
const FW = json<{ unitsPerEm: number; missing: number; widths: Record<string, number> }>(
  'font-widths.json'
);
const measure = (word: string, size: number) =>
  ([...String(word)].reduce((sum, c) => sum + (FW.widths[c] ?? FW.missing), 0) * size) /
  FW.unitsPerEm;
const C = figureCore(S, measure);
const kit = plotKit(C, S, json('look-words.json'));
const L = C.look('parchment', 'light');

/** A script runs as the page runs it: strict, as its own script named `figure-script.js`. */
const run: Run = (script, names, values) => {
  const code = `(function(${names.join(',')}){"use strict";\n${script}\n})`;
  (new vm.Script(code, { filename: 'figure-script.js' }).runInThisContext() as Fn)(...values);
};
/** A "script" that is a function of the names a script has in scope, to look at what it is handed. */
const runWith =
  (body: (scope: Record<string, unknown>) => void): Run =>
  (_script, names, values) =>
    body(Object.fromEntries(names.map((name, i) => [name, values[i]])));

const draw = (table: unknown, script: string, more: object = {}) =>
  kit.dry({ title: 'A figure from the guide', table, script, ...more }, run, { L });
const sceneOf = (table: unknown, script: string) => {
  const { fig } = kit.settled({ title: 'A figure from the guide', table, script }, run);
  return kit.scene(fig, { width: 760, size: C.textSize(760), L });
};
const refusal = (act: () => unknown) => {
  try {
    act();
  } catch (error) {
    return (error as Error).message;
  }
  return null;
};

// Tables for the examples: the guide's own (genotype, treatment and weight), a dose response.
const WEIGHTS = json<{ name: string; data: { table: unknown } }[]>('plot-cases.json').find(
  ({ name }) => name === '01-bars-sem'
)!.data.table;
const DOSE =
  'drug,dose,viability\n' +
  ['A', 'B']
    .flatMap((drug, d) =>
      [0.1, 0.3, 1, 3, 10].map((dose, i) => `${drug},${dose},${100 - i * (d ? 12 : 18)}`)
    )
    .join('\n');
const aPlot = () => kit.read(WEIGHTS).api.plot({ x: 'genotype', y: 'weight' });

/** What a method takes, in the kit's words: the list it gives when it refuses a word it does not take. */
const takes = (method: string): string[] => {
  const said = refusal(() =>
    method === 'plot'
      ? kit.read(WEIGHTS).api.plot({ notAWord: 1 })
      : method === 'axis'
        ? aPlot().x({ notAWord: 1 })
        : aPlot()[method]({ notAWord: 1 })
  );
  const list = /It takes (.*)\.$/.exec(said ?? '')?.[1];
  if (!list) throw new Error(`${method} did not say what it takes: ${said}`);
  return list.split(', ');
};

// ── Reading the guide ───────────────────────────────────────────────────────────────────────────

/** The guide's line that starts with these words. */
const lineOf = (start: string) => {
  const found = GUIDE.split('\n').find((line) => line.startsWith(start));
  if (!found) throw new Error(`the guide has no line starting "${start}"`);
  return found;
};
/** The text from an opening bracket to the one that closes it, quoted text skipped. */
const inside = (source: string, from: number) => {
  let depth = 1,
    i = from;
  for (; i < source.length && depth; i++) {
    if (source[i] === '"') i = source.indexOf('"', i + 1);
    else depth += '([{'.includes(source[i]) ? 1 : ')]}'.includes(source[i]) ? -1 : 0;
  }
  return source.slice(from, i - 1);
};
interface Call {
  /** What the method is called on, when it is written: `pen`, `stats`, `a`. */
  on?: string;
  method: boolean;
  name: string;
  args: string;
}
/** Every call written in a text: `plot(...)`, `.bars(...)`, `pen.x(...)`, `stats.mean(...)`. */
const callsIn = (source: string): Call[] =>
  [...source.matchAll(/(?:(\w+)?(\.)|(?<![\w.]))([a-z]\w*)\(/g)].map((m) => ({
    on: m[1],
    method: !!m[2],
    name: m[3],
    args: inside(source, m.index + m[0].length),
  }));
/** The option objects a call is handed, not those of the calls inside it. */
const objectsIn = (args: string) => {
  const found: string[] = [];
  let depth = 0;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '"') i = args.indexOf('"', i + 1);
    else if (args[i] === '{' && depth === 0) {
      const body = inside(args, i + 1);
      found.push(body);
      i += body.length + 1;
    } else depth += '(['.includes(args[i]) ? 1 : ')]'.includes(args[i]) ? -1 : 0;
  }
  return found;
};
/** The words of an option object as the guide writes them: `{x|y|slope and intercept, name}`, `{of: "mean"}`. */
const keysOf = (body: string) =>
  body
    .replace(/"[^"]*"/g, '""')
    .replace(/\[[^\]]*\]/g, '[]')
    .split(',')
    .map((part) => part.split(':')[0].trim())
    .flatMap((words) => words.split(/\||\s+and\s+/))
    .map((word) => word.trim())
    .filter((word) => word && word !== '...');
/** The quoted words after `name: ` in a line: `of: "mean"|"median"` gives mean and median. */
const valuesOf = (line: string, name: string, until: string) => {
  const from = line.indexOf(`${name}: `);
  if (from < 0) throw new Error(`the guide gives no values of ${name}`);
  const clause = line.slice(from, line.indexOf(until, from));
  return [...clause.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
};
/** A list written as words: "sd, sem, median and ci" gives sd, sem, median, ci. */
const listOf = (words: string) => words.split(/,\s*|\s+and\s+/).map((word) => word.trim());

const CALLS = callsIn(GUIDE);
const LAYERS = callsIn(lineOf('Layers: ')).map(({ name }) => name);
/** Methods with a list of options, and the list each is checked against. */
const OPTIONS_OF: Record<string, string> = { x: 'axis', y: 'axis' };
for (const layer of LAYERS) if (layer !== 'bracket') OPTIONS_OF[layer] = layer;

// ── The kit's own words ─────────────────────────────────────────────────────────────────────────

const API = kit.read(WEIGHTS).api;
/** The plot's own methods, not the words of other libraries it answers to. */
const METHODS = Object.keys(aPlot()).filter((name) => name !== 'plot');
let PEN: string[] = [];
kit.dry(
  { title: 'The pen', table: WEIGHTS, script: '' },
  runWith(({ plot }) => {
    (plot as Api['plot'])({ x: 'genotype', y: 'weight' })
      .points()
      .draw((pen: object) => {
        PEN = Object.keys(pen);
      });
  }),
  { L }
);

describe('every word the plot guide names', () => {
  it('reads as the kit has it', () => {
    // The list is the kit's, read from its refusal, so this is the reading of the refusal.
    expect(takes('ellipse')).toEqual([
      'x',
      'y',
      'color',
      'hover',
      'as',
      'level',
      'dash',
      'legend',
      'opacity',
    ]);
    expect(LAYERS.slice(0, 3)).toEqual(['points', 'line', 'area']);
    expect(PEN).toContain('circle');
  });

  it('is a function the script has in scope', () => {
    const free = CALLS.filter(({ method }) => !method).map(({ name }) => name);
    expect(new Set(free)).toEqual(new Set(['plot', 'row', 'column', 'facet']));
    for (const name of free) expect(Object.keys(API), name).toContain(name);
    // The two names a script reads besides the kit's.
    expect(GUIDE).toContain('TABLE');
    expect(GUIDE).toContain('VALUE.name');
    const seen = draw(
      WEIGHTS,
      'if (!Array.isArray(TABLE) || typeof VALUE !== "object") throw new Error("no TABLE or VALUE"); plot({x: "genotype", y: "weight"}).points()'
    );
    expect(seen.receipt).toBe('Drawn: 36 points.');
  });

  it('is a method of a plot, a pen or stats, by its own name', () => {
    for (const { on, name } of CALLS.filter(({ method }) => method)) {
      const known = on === 'pen' ? PEN : on === 'stats' ? Object.keys(API.stats) : METHODS;
      expect(known, `${on ?? ''}.${name}`).toContain(name);
    }
    // Words named in a list rather than called.
    const pen = /with (pen\..*?)\.(?:\s|$)/.exec(GUIDE)![1].replace(/pen\.|\(v\)/g, '');
    expect(listOf(pen)).toEqual(['x', 'y', 'line', 'path', 'circle', 'bar', 'text']);
    for (const name of listOf(pen)) expect(PEN, `pen.${name}`).toContain(name);
    const stats = /stats\.mean\(values\), also ([^.]*)\./.exec(GUIDE)![1];
    for (const name of listOf(stats))
      expect(Object.keys(API.stats), `stats.${name}`).toContain(name);
  });

  it('is an option the method it is given to takes', () => {
    const plotOptions = CALLS.filter(({ method, name }) => !method && name === 'plot');
    for (const { args } of plotOptions)
      for (const body of objectsIn(args))
        for (const key of keysOf(body)) expect(takes('plot'), `plot({${key}})`).toContain(key);
    let checked = 0;
    for (const { on, name, args } of CALLS.filter(({ method }) => method)) {
      if (on === 'pen' || on === 'stats' || !OPTIONS_OF[name]) continue;
      for (const body of objectsIn(args))
        for (const key of keysOf(body)) {
          expect(takes(OPTIONS_OF[name]), `.${name}({${key}})`).toContain(key);
          checked++;
        }
    }
    expect(checked).toBeGreaterThan(30);
  });

  it('in plot() is all plot() takes, and the guide says so', () => {
    // Real models put a layer's words in plot() (x2 and y2 for a tree's segments): the guide says
    // plot() takes only the words it lists, so the list must be the kit's whole list.
    const script = lineOf('script: ');
    expect(script).toContain('}) takes only these and starts a plot;');
    const listed = CALLS.find(
      ({ method, name, args }) => !method && name === 'plot' && args.startsWith('table?')
    )!;
    expect(new Set(keysOf(objectsIn(listed.args)[0]))).toEqual(new Set(takes('plot')));
    for (const word of ['x2', 'y2'])
      expect(refusal(() => kit.read(WEIGHTS).api.plot({ [word]: 'weight' }))).toMatch(
        new RegExp(`^plot has no option "${word}"`)
      );
    // legend: false in plot() keeps every layer's groups out of the key.
    const keyed = (legend: string) =>
      sceneOf(WEIGHTS, `plot({x: "genotype", y: "weight", color: "treatment"${legend}}).points()`)
        .key.length;
    expect([keyed(''), keyed(', legend: false')]).toEqual([2, 0]);
  });

  it('in plot() says aspect is for number axes', () => {
    // A heatmap's axes of names with aspect: 1 are refused; the guide says where aspect goes.
    expect(lineOf('script: ')).toContain('aspect: 1 on number axes');
    expect(draw(DOSE, 'plot({x: "dose", y: "viability", aspect: 1}).points()').receipt).toMatch(
      /^Drawn: 10 points\./
    );
    const names = draw(WEIGHTS, 'plot({x: "genotype", y: "treatment", aspect: 1}).tiles()');
    expect([names.drawn, names.receipt]).toEqual([
      false,
      'This figure could not be drawn. plot: aspect needs number axes on both sides.',
    ]);
  });

  it('that every layer from .points to .ellipse takes is taken by each of them', () => {
    const said = /^Layers \.(\w+) to \.(\w+) take (.*?)(?: \(not \.(\w+)\))?\.(?: |$)/m.exec(GUIDE);
    expect(said, 'the guide says which words every layer takes').not.toBeNull();
    const [, first, last, list, without] = said!;
    const layers = LAYERS.slice(LAYERS.indexOf(first), LAYERS.indexOf(last) + 1);
    expect(layers).toHaveLength(13);
    const words = listOf(list).map((word) => word.split(':')[0]);
    for (const layer of layers)
      for (const [i, word] of words.entries()) {
        // "(not .fit)" is said of the word before it: that layer must not take it, or the guide should not say so.
        const excepted = without === layer && i === words.length - 1;
        expect(takes(layer).includes(word), `.${layer}({${word}})`).toBe(!excepted);
      }
  });

  it('that a span may be is taken by each layer the guide gives a span to', () => {
    const spans = lineOf('Spans: ');
    expect(spans).toMatch(/^Spans: x or y as \["start", "end"\] is one span per row: /);
    const tree = 'x,x2,y,y2\n0,1,0,0\n1,1,0,1\n0,1,1,1';
    expect(draw(tree, 'plot({x: ["x", "x2"], y: ["y", "y2"]}).line()').receipt).toBe(
      'Drawn: 3 segments.'
    );
    for (const layer of ['bars', 'line', 'errors', 'area']) {
      expect(spans).toContain(layer === 'bars' ? 'a bar from 0' : `.${layer}()`);
      expect(takes(layer), layer).toEqual(expect.arrayContaining(['x2', 'y2']));
    }
  });

  it('in the controls is a field the kit or the page reads', () => {
    const controls = lineOf('controls: ');
    const body = /up to 4 of \{(.*?)\}\./.exec(controls)![1];
    const source = text('plot.mjs') + text('plot-page.js');
    for (const key of keysOf(body))
      expect(new RegExp(`\\bf\\.${key}\\b`).test(source), `controls: ${key}`).toBe(true);
    const types = /type: ([\w|]+)/.exec(body)![1].split('|');
    expect(types).toEqual(['number', 'choice', 'boolean', 'frames']);
    const given = [
      { name: 'a', type: 'number', min: 0, max: 1 },
      { name: 'b', type: 'choice', options: ['x', 'y'] },
      { name: 'c', type: 'boolean' },
      { name: 'd', type: 'frames', values: [1, 2] },
    ];
    expect(kit.fields(given).map(({ type }) => type)).toEqual(types);
    expect(refusal(() => kit.fields([...given, { name: 'e', min: 0, max: 1 }]))).toBe(
      'controls: at most 4 fit under a figure, not 5.'
    );
  });
});

describe('every value the plot guide lists', () => {
  const RULE = lineOf('Layers .points to .ellipse');
  const groups = (layer: string) =>
    `plot({x: "genotype", y: "weight", color: "treatment"}).${layer}`;

  it.each(valuesOf(RULE, 'of', ' joins'))('of: "%s" joins rows in one place', (of) => {
    expect(draw(WEIGHTS, `${groups('bars')}({of: "${of}"})`).receipt).toBe('Drawn: 6 bars.');
  });

  it.each(valuesOf(RULE, 'by', ' or a column'))('by: "%s" is a spread', (by) => {
    expect(draw(WEIGHTS, `${groups('errors')}({by: "${by}"})`).receipt).toBe(
      'Drawn: 6 error bars.'
    );
  });

  it('by: a column is the half width', () => {
    const spread = 'group,value,half\nA,4,0.5\nB,6,1.2';
    const said = draw(spread, 'plot({x: "group", y: "value"}).bars().errors({by: "half"})');
    expect(said.receipt).toBe('Drawn: 2 bars, 2 error bars.');
  });

  it('stack: true or "share"', () => {
    expect(RULE).toContain('stack: true or "share"');
    for (const stack of ['true', '"share"'])
      expect(draw(WEIGHTS, `${groups('bars')}({of: "mean", stack: ${stack}})`).receipt).toBe(
        'Drawn: 6 bars.'
      );
  });

  it('dash: each word and numbers draw a dashed line, and false a solid rule', () => {
    const words = ['true', ...valuesOf(RULE, 'dash', '\n').map((v) => JSON.stringify(v))];
    expect(words).toEqual(['true', '"dotted"', '"dashdot"', '"long"', '"6 4"']);
    const dashed = (script: string) =>
      sceneOf(DOSE, script).ops.filter(({ op, dash }) => op === 'line' && dash).length;
    const line = 'plot({x: "dose", y: "viability", color: "drug"})';
    for (const dash of words) expect(dashed(`${line}.line({dash: ${dash}})`), dash).toBe(2);
    expect(dashed(`${line}.line()`)).toBe(0);
    expect(GUIDE).toContain('A rule is dashed; dash: false draws it solid.');
    expect(dashed(`${line}.points().rule({y: 50})`)).toBe(1);
    expect(dashed(`${line}.points().rule({y: 50, dash: false})`)).toBe(0);
  });

  it('dodge: true|false and shift place a layer', () => {
    expect(RULE).toContain('dodge: true|false, or shift: 0.2 places one by hand');
    for (const option of ['dodge: true', 'dodge: false', 'shift: 0.2'])
      expect(draw(WEIGHTS, `${groups('points')}({${option}})`).receipt, option).toBe(
        'Drawn: 36 points.'
      );
  });

  it('order: "given" keeps the table’s order, and a line otherwise joins points in x order', () => {
    expect(GUIDE).toContain(
      'A line joins points in x order; order: "given" keeps the table\'s order.'
    );
    const path = (options: string) =>
      sceneOf('x,y\n1,1\n3,2\n2,3', `plot({x: "x", y: "y"}).line(${options})`)
        .ops.filter(({ op, axis, d }) => op === 'line' && !axis && d)
        .map(({ d }) => d!.match(/[\d.]+ [\d.]+/g)!.map((p) => Number(p.split(' ')[0])));
    const [sorted] = path('');
    const [given] = path('{order: "given"}');
    expect(sorted).toEqual([...sorted].sort((a, b) => a - b));
    expect(given).not.toEqual(sorted);
  });

  it('numbers on an axis of names are places, 0 the first name', () => {
    expect(GUIDE).toContain('Numbers on an axis of names are places: 0 is the first name.');
    const sc = sceneOf(
      'g,v\nA,1\nB,2\nC,3',
      'plot({x: "g", y: "v"}).bars().text([{at: 0, v: 3.5, t: "here"}], {x: "at", y: "v", text: "t"})'
    );
    const middle = ([a, , c]: Box) => (a + c) / 2;
    const first = sc.ops.filter(({ op }) => op === 'bar').map(({ box }) => box!)[0];
    const word = sc.words.find(({ text }) => [text].flat().join('') === 'here')!;
    expect(middle(word.box)).toBeCloseTo(middle(first), 1);
  });

  it('a color is a column, a color word or #rrggbb, and .colors and .shapes name groups', () => {
    for (const color of ['"treatment"', '"terracotta"', '"#336699"'])
      expect(
        draw(WEIGHTS, `plot({x: "genotype", y: "weight", color: ${color}}).points()`).receipt
      ).toBe('Drawn: 36 points.');
    const call = (name: string) => CALLS.find((c) => c.name === name)!;
    const sc = sceneOf(
      'gene,change,kind\nA,2,Up\nB,-2,Down\nC,0,Other\nD,1,Response',
      `plot({x: "change", y: "change", color: "kind", shape: "kind"}).points().colors({${objectsIn(call('colors').args)[0]}}).shapes({${objectsIn(call('shapes').args)[0]}})`
    );
    const key = Object.fromEntries(sc.key.map(({ name, ...rest }) => [name, rest]));
    expect(new Set(['Up', 'Down', 'Other'].map((name) => key[name].color)).size).toBe(3);
    expect(key.Response.shape).toBe('triangle-right');
    expect(text('figure.js')).toContain("shape === 'triangle-right'");
    expect(
      draw(DOSE, 'plot({x: "dose", y: "dose", color: "viability"}).points().colors({log: true})')
        .drawn
    ).toBe(true);
  });

  it('each control type moves the figure, and the axes stay fixed', () => {
    expect(lineOf('controls: ')).toContain(
      'The script reads VALUE.name and runs again when one moves; axes stay fixed'
    );
    const plan = kit.settled(
      {
        title: 'A cutoff',
        table: DOSE,
        script: 'plot({x: "dose", y: "viability"}).points().rule({y: VALUE.cut})',
        controls: [
          { name: 'cut', label: 'Cutoff', type: 'number', value: 50, min: 0, max: 150, step: 5 },
        ],
      },
      run
    );
    const y = plan.fig.all[0].ax.y.domain;
    expect(plan.again({ cut: 150 }).all[0].ax.y.domain).toEqual(y);
    expect(plan.again({ cut: 0 }).all[0].ax.y.domain).toEqual(y);
    expect(y[1]).toBeGreaterThanOrEqual(150);
  });
});

describe('every claim the plot guide makes', () => {
  it('a column is named in quotes or given as a function of the row', () => {
    expect(GUIDE).toContain('Name a column in quotes or give a function of the row.');
    const named = draw(DOSE, 'plot({x: "dose", y: "viability"}).points()');
    const given = draw(DOSE, 'plot({x: (r) => r.dose * 2, y: (r) => r.viability}).points()');
    expect([named.receipt, given.receipt]).toEqual(['Drawn: 10 points.', 'Drawn: 10 points.']);
  });

  // Said in the guide until the lane 2 repair, which needed the room for side plots: the kit still
  // does it, and a model that writes .hist().density() or text on cells relies on it unsaid.
  it('a density over a hist is in counts', () => {
    const values = 'v\n' + [1, 2, 2, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 6, 6, 7].join('\n');
    const sc = sceneOf(values, 'plot({x: "v"}).hist({bins: 7}).density()');
    const bars = sc.ops.filter(({ op }) => op === 'bar').map(({ box }) => box!);
    const [top, base] = [Math.min(...bars.map((b) => b[1])), Math.max(...bars.map((b) => b[3]))];
    const curve = sc.ops.find(
      ({ op, axis, d }) => op === 'line' && !axis && (d ?? '').length > 60
    )!;
    const peak = Math.min(
      ...curve.d!.match(/-?[\d.]+ -?[\d.]+/g)!.map((p) => Number(p.split(' ')[1]))
    );
    // In densities (about 0.2 here) the curve would lie flat on the base under bars of 4.
    expect(base - peak).toBeGreaterThan((base - top) / 2);
  });

  it('text on a bar or cell takes the ink that reads there', () => {
    for (const [layer, script] of [
      ['bars', 'plot({x: "g", y: "v"}).bars({color: "#202a44"}).text({text: "w", y: 4})'],
      ['tiles', 'plot({x: "g", y: "h"}).tiles({color: "#202a44"}).text({text: "w"})'],
    ]) {
      const sc = sceneOf('g,h,v,w\nA,P,9,nine\nB,Q,8,eight', script);
      const written = sc.words.filter(({ role }) => role === 'name') as unknown as {
        color: string;
      }[];
      expect(written, layer).toHaveLength(2);
      for (const { color } of written)
        expect(C.contrast(color, '#202a44'), layer).toBeGreaterThanOrEqual(4.5);
    }
  });

  it('panels get letters, and frames add Play', () => {
    expect(GUIDE).toContain('panels share axes and get letters');
    const sc = sceneOf(
      'g,v\nA,9\nB,8',
      'row(plot({x: "g", y: "v"}).bars(), plot({x: "g", y: "v"}).points())'
    );
    expect(sc.words.filter(({ role }) => role === 'letter').map(({ text }) => text)).toEqual([
      'A',
      'B',
    ]);
    expect(lineOf('controls: ')).toContain('frames adds Play');
    expect(text('plot-page.js')).toContain("play.textContent = 'Play';");
  });
});

describe('every example the plot guide gives', () => {
  it('draws its last line exactly as the case it was made from', () => {
    const example = lineOf('Example: ').slice('Example: '.length);
    const { drawn, receipt, problems } = draw(WEIGHTS, example);
    expect(drawn).toBe(true);
    expect(receipt).toBe('Drawn: 6 bars, 6 error bars, 36 points, 1 bracket.');
    expect(problems).toEqual([]);
  });

  it('draws a function as a curve over its domain', () => {
    const fn = /(\.line\(\(x\) => .*?\}\))\./.exec(GUIDE)![1];
    const said = draw(
      DOSE,
      `const top = 100, ic50 = 2;\nplot({x: "dose", y: "viability", color: "drug"}).points()${fn}`
    );
    expect(said.receipt).toBe('Drawn: 10 points, 1 line.');
  });

  it('draws with the pen anything the layers do not', () => {
    expect(GUIDE).toContain(".draw((pen) => ...) draws anything else on the plot's scale");
    const said = draw(
      'x,y\n1,1\n2,2',
      `plot({x: "x", y: "y"}).points().draw((pen) => {
        pen.line([[pen.x(1), pen.y(1)], [pen.x(2), pen.y(1)]]);
        pen.path(\`M\${pen.x(1)} \${pen.y(2)}L\${pen.x(2)} \${pen.y(2)}\`);
        pen.circle(pen.x(1.5), pen.y(1.5), 6);
        pen.bar(pen.x(1.1), pen.y(1), pen.x(1.3), pen.y(1.4));
        pen.text("A word", pen.x(1.6), pen.y(1.2));
      })`
    );
    expect(said.receipt).toMatch(/^Drawn: 2 points, \d+ own drawings?/);
    expect(said.receipt).not.toContain('Nothing visible');
  });

  it('draws the axes it writes', () => {
    const axes = lineOf('Axes: ');
    // Models flipped a dendrogram's axis with a domain from high to low, which the kit refuses.
    expect(axes).toContain('domain: [low, high], reverse: true,');
    const flipped = draw(
      DOSE,
      'plot({x: "dose", y: "viability"}).points().x({domain: [20, 0.05]})'
    );
    expect(flipped.receipt).toMatch(/x domain must be \[low, high\]/);
    // A turned axis is written low to high with reverse: the refusal writes that call for the model.
    expect(flipped.receipt).toContain('Did you mean .x({domain: [0.05, 20], reverse: true})?');
    expect(
      draw(
        DOSE,
        'plot({x: "dose", y: "viability"}).points().x({domain: [0.05, 20], reverse: true})'
      ).receipt
    ).toBe('Drawn: 10 points.');
    const title = /\.x\("([^"]+)"\)/.exec(axes)![1];
    const sc = sceneOf(
      DOSE,
      `plot({x: "dose", y: "viability"}).points().x("${title}").y({title: "Viability (%)", log: false})`
    );
    expect(
      sc.words.filter(({ role }) => role === 'axis').map(({ text }) => [text].flat().join(' '))
    ).toEqual(expect.arrayContaining([title, 'Viability (%)']));
    expect(
      draw(
        DOSE,
        'plot({x: "dose", y: "viability"}).points().x({log: true, domain: [0.05, 20], reverse: true, format: ".1f"})'
      ).receipt
    ).toBe('Drawn: 10 points.');
  });

  it('arranges panels, side plots and insets', () => {
    const scatter = 'plot({x: "dose", y: "viability", color: "drug"}).points()';
    for (const [script, receipt] of [
      [`row(${scatter}, ${scatter})`, 'Drawn: 2 panels, 20 points.'],
      [`column(${scatter}, ${scatter})`, 'Drawn: 2 panels, 20 points.'],
      [
        'facet(TABLE, "drug", (rows, name) => plot(rows, {x: "dose", y: "viability"}).points())',
        'Drawn: 2 panels, 10 points.',
      ],
      [`${scatter}.right(plot({y: "viability"}).density())`, 'Drawn: 10 points, 1 density curve.'],
      [`${scatter}.inset(plot({x: "dose", y: "viability"}).line())`, 'Drawn: 10 points, 1 line.'],
    ])
      // What was drawn. A word that touches another is the kit's to place, and its own tests hold that.
      expect(draw(DOSE, script).receipt.split(' At ')[0], script).toBe(receipt);
    // A side plot's size is its share of the figure, and a zoom adds an inset of the same plot.
    const side = (size: number) => {
      const sc = sceneOf(
        DOSE,
        `${scatter}.above(plot({x: "dose"}).hist({bins: 5}), {size: ${size}})`
      );
      const bars = sc.ops.filter(({ op }) => op === 'bar').map(({ box }) => box!);
      return Math.max(...bars.map((b) => b[3])) - Math.min(...bars.map((b) => b[1]));
    };
    expect(side(0.3)).toBeGreaterThan(side(0.2));
    const marks = (script: string) => sceneOf(DOSE, script).marks.length;
    expect(marks(`${scatter}.zoom({x: [0, 4]})`)).toBeGreaterThan(marks(scatter));
  });

  it('puts side plots on the main plot, chained as it writes them', () => {
    // A model that read "a.above(b)" wrote a tree with a strip above it, beside a heatmap, and the
    // kit failed on the side of a side. The guide says every side goes on the main plot.
    const arrange = lineOf('Arrange: ');
    expect(arrange).toContain(
      'Side plots go on main: main.left(b, {size: 0.3}), .right, .above, .below, as '
    );
    const sides =
      /Side plots go on main: main\.(\w+)\(b, \{size: 0\.3\}\), \.(\w+), \.(\w+), \.(\w+), as /
        .exec(arrange)!
        .slice(1);
    expect(sides).toEqual(['left', 'right', 'above', 'below']);
    for (const side of sides) expect(METHODS, side).toContain(side);
    const chain = /, as (heat\.\w+\(tree\)\.\w+\(strip\))\./.exec(arrange)![1];
    const genes = ['G1', 'G2', 'G3'];
    const table = {
      cells: genes.flatMap((gene, g) =>
        ['S1', 'S2'].map((sample, s) => ({ gene, sample, z: g - s }))
      ),
      tree: [
        { x: 0, x2: 1, y: 0, y2: 0 },
        { x: 0, x2: 1, y: 1, y2: 1 },
        { x: 1, x2: 1, y: 0, y2: 1 },
        { x: 1, x2: 2, y: 0.5, y2: 0.5 },
        { x: 0, x2: 2, y: 2, y2: 2 },
        { x: 2, x2: 2, y: 0.5, y2: 2 },
      ],
      bar: [
        { sample: 'S1', group: 'Control', row: 'group' },
        { sample: 'S2', group: 'Case', row: 'group' },
      ],
    };
    const said = draw(
      table,
      [
        `const heat = plot(TABLE.cells, {x: "sample", y: "gene", color: "z"}).tiles().y({names: ${JSON.stringify(genes)}});`,
        'const tree = plot(TABLE.tree, {x: ["x", "x2"], y: ["y", "y2"]}).line().x({reverse: true, hide: true}).y({hide: true});',
        'const strip = plot(TABLE.bar, {x: "sample", y: "row", color: "group"}).tiles();',
        chain,
      ].join('\n')
    );
    expect(said.receipt).toBe('Drawn: 8 cells, 6 segments.');
  });

  it('writes a column of words beside a plot', () => {
    // Asked for a forest plot with its numbers in a column on the right, models gave the column
    // a made-up x, or drew the figure by hand in custom HTML. The guide writes the column out.
    const arrange = lineOf('Arrange: ');
    const words =
      /Words beside: (plot\(\{y: "label"\}\)\.text\(\{.*?\}\)\.x\(\{hide: true\}\))\./.exec(
        arrange
      )![1];
    const table =
      'label,hr,lo,hi,ci\nOverall,0.74,0.63,0.87,0.74 (0.63 to 0.87)\nAge <65,0.68,0.52,0.89,0.68 (0.52 to 0.89)';
    const forest =
      'plot({x: "hr", y: "label"}).line({x: ["lo", "hi"]}).points().x({log: true, title: "Hazard ratio"})';
    const said = draw(table, `${forest}.right(${words}, {size: 0.3})`);
    expect([said.receipt, said.problems]).toEqual(['Drawn: 2 segments, 2 points, 2 words.', []]);
    // The column has no axis of its own: the same ticks as the forest alone.
    const ticks = (script: string) =>
      sceneOf(table, script).words.filter(({ role }) => role === 'tick').length;
    expect(ticks(`${forest}.right(${words}, {size: 0.3})`)).toBe(ticks(forest));
  });

  it('draws the same with no script, as the guide spells it', () => {
    const spelled = lineOf('No script: ');
    const layers = JSON.parse(/"layers": (\[.*?\]),/.exec(spelled)![1]) as { mark: string }[];
    for (const { mark } of layers) expect(METHODS).toContain(mark);
    const plain = kit.dry(
      {
        title: 'No script',
        table: WEIGHTS,
        plot: { x: 'genotype', y: 'weight', color: 'treatment' },
        layers,
        x: 'Genotype',
        y: 'Body weight (g)',
      },
      run,
      { L }
    );
    const script = draw(
      WEIGHTS,
      'plot({x: "genotype", y: "weight", color: "treatment"}).bars({of: "mean"}).x("Genotype").y("Body weight (g)")'
    );
    expect(plain.receipt).toBe(script.receipt);
    expect(plain.receipt).toBe('Drawn: 6 bars.');
  });

  it('reads TABLE as rows, whatever the table is', () => {
    expect(GUIDE).toContain('TABLE is always rows (TABLE.a for one of several).');
    const rows =
      'if (!Array.isArray(TABLE)) throw new Error("not rows"); plot({x: "x", y: "y"}).points()';
    for (const table of ['x,y\n1,2\n2,3', [{ x: 1, y: 2 }], { x: [1, 2], y: [2, 3] }])
      expect(draw(table, rows).drawn, JSON.stringify(table)).toBe(true);
    const several = draw(
      { a: 'x,y\n1,2\n2,3', b: { x: [1, 2], y: [1, 1] } },
      'if (!Array.isArray(TABLE.a) || !Array.isArray(TABLE.b)) throw new Error("not rows"); plot(TABLE.a, {x: "x", y: "y"}).points().line(TABLE.b, {})'
    );
    expect(several.receipt).toBe('Drawn: 2 points, 1 line.');
  });
});

describe('interactive plot instructions', () => {
  it('defaults to inline Vega-Lite and keeps the interactive plot guide on demand', () => {
    const describeFigure = text('text/describe-figure.md');
    expect(RENDER_FIGURE).toMatch(/`vega-lite`[^.]*inline `data`/);
    expect(RENDER_FIGURE).toMatch(/`plot`[^.]*interactiv(e|ity)\b/);
    expect(RENDER_FIGURE).toContain('`describe_figure`');
    expect(describeFigure).toContain('`plot`');
    for (const description of [RENDER_FIGURE, describeFigure]) {
      expect(description).not.toMatch(/\bplot\s*\(|\{|\b(script|controls)\b/);
    }
  });

  it('names the plot data fields in the on-demand guide', () => {
    const fields = /^data: \{([^}]*)\}\.$/.exec(lineOf('data: '))![1].split(', ');
    expect(fields).toEqual(['title', 'subtitle', 'caption', 'table', 'script', 'controls']);
  });
});
