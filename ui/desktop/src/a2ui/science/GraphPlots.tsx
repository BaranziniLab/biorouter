import { useCallback, useMemo, type ReactNode } from 'react';
import { forceCollide, forceLink, forceManyBody, forceSimulation, forceX, forceY } from 'd3-force';
import type {
  Box,
  FigureCore,
  Segment,
} from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import type { Component, ScientificProps } from '../protocol';
import { FigurePlot, useSame, type Sheet } from './Charts';
import { extent, number, type Pen, type PlotMark } from './chartGeometry';
import type { Figure } from './figureStyle';
import { PlotZoom } from './PlotZoom';
import { useLook, type BoundLook, type MarkStyle } from './useLook';

/** The part of d3-force a network is settled with; `types/d3-force.d.ts` has only what the knowledge graph uses. */
interface Settled {
  x: number;
  y: number;
}
declare module 'd3-force' {
  interface Simulation {
    force(name: string, force: unknown): Simulation;
    stop(): Simulation;
    tick(turns: number): Simulation;
  }
  export function forceSimulation(nodes: Settled[]): Simulation;
  export function forceCollide(radius: number): unknown;
  export function forceManyBody(): { strength(n: number): unknown };
  export function forceLink(links: { source: number; target: number }[]): {
    distance(n: number): unknown;
  };
}

const title = (value: unknown) => (typeof value === 'string' ? value.trim() : '');
const f = (n: number) => Math.round(n * 100) / 100;

/** A name printed on a drawing, as a look has it: hidden, reworded, recolored or resized. */
function printed(look: BoundLook, i: number, text: string, base: { size: number; color: string }) {
  const st = look.style('name', i, base);
  return st.hidden || st.label === false || look.labels === 'none'
    ? null
    : { ...st, text: typeof st.label === 'string' ? st.label : text };
}

/* Heatmap */

type Matrix = { rows: string[]; columns: string[]; values: (number | null)[][] };
/** Past this many cells the rest of the rows are read in the table; past `SINGLE` one path paints a color. */
const CELLS = 40_000;
const ROWS = 600;
const SINGLE = 2_500;

function matrixData(component: Component) {
  const { rows, columns, values } = component as Component & Matrix;
  if (
    !Array.isArray(rows) ||
    !Array.isArray(columns) ||
    !Array.isArray(values) ||
    !rows.length ||
    !columns.length ||
    rows.length > 10000 ||
    columns.length > 256 ||
    !rows.every((r) => typeof r === 'string') ||
    !columns.every((c) => typeof c === 'string') ||
    values.length !== rows.length
  )
    return null;
  const all: number[] = [];
  for (const row of values) {
    if (!Array.isArray(row) || row.length !== columns.length) return null;
    for (const value of row) {
      if (value === null) continue;
      if (!Number.isFinite(value)) return null;
      all.push(value);
    }
  }
  return { rows, columns, values, all };
}

/** How the values of a matrix are colored and printed. */
function scaleOf(all: number[], core: FigureCore, look: BoundLook, style: Figure['look']) {
  const { min, max } = all.length ? extent(all) : { min: 0, max: 1 };
  const signed = min < 0 && max > 0;
  const far = Math.max(-min, max);
  // Values on both sides of zero take two colors around it; otherwise one ramp, from zero when zero is near.
  const low = signed ? -far : min > 0 && min < max * 0.4 ? 0 : min;
  const high = signed ? far : max > min ? max : min + (Math.abs(min) || 1);
  // Halves first, so the range itself cannot overflow.
  const span = high / 2 - low / 2 || 1;
  const most = Math.max(Math.abs(low), Math.abs(high));
  const plain = most < 1e7 && most >= 1e-2;
  const step = all.every(Number.isInteger) ? 1 : 2 * span >= 200 ? 1 : 2 * span < 1 ? 0.01 : 0.1;
  const say = (v: number) => {
    if (!plain) return number(core, v);
    const r = Math.round(v / step) * step; // a value that rounds to zero has no sign
    return (signed && r > 0 ? '+' : '') + core.format(r, step);
  };
  const ramp = look.ramp((t) => style.ramp(t));
  const diverge = look.diverge((t) => style.diverge(t));
  const paint = (v: number | null) =>
    v === null ? style.fill : signed ? diverge(v / far) : ramp((v / 2 - low / 2) / span);
  return { low, high, say, paint, any: all.length > 0 };
}

export function Heatmap({ component: given, ask, readOnly }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core } = figure;
  const data = useMemo(() => {
    const matrix = matrixData(component);
    if (!matrix) return null;
    const shown = Math.min(matrix.rows.length, ROWS, Math.ceil(CELLS / matrix.columns.length));
    return {
      ...matrix,
      some: matrix.rows.slice(0, shown),
      scale: scaleOf(matrix.all, core, look, figure.look),
    };
  }, [component, core, look, figure]);
  const xTitle = title(component.xTitle);
  const yTitle = title(component.yTitle);

  // Row names take about a third of the width at most and wrap inside it, and the rows grow to hold
  // them. Column names stand in a row when they fit, else over two or three rows, else turned; only
  // where even upright names would touch is every nth printed, and the figure says so.
  const shape = useCallback(
    (width: number, size: number) => {
      if (!data) return null;
      const { some, columns, scale } = data;
      const line = size * 1.25;
      const crowd = some.length > 40;
      const widest = (names: string[]) => Math.max(...names.map((t) => core.widthOf(t, size)));
      const word = widest(some.flatMap((r) => r.split(' ')));
      const side = yTitle ? line + 4 : 0;
      const room = Math.min(widest(some), Math.max(width * 0.36, Math.min(word, width * 0.5)));
      const names = some.map((r) => {
        const lines = crowd ? [r] : core.wrap(r, room, size, 9).lines;
        return lines.map((t) => cut(core, t, room, size));
      });
      const left = side + room + 12;
      const cell = Math.max(0.5, (width - left) / columns.length);
      const fits = core.namesFit(columns, cell + 2, size);
      const deep = Math.max(...names.map((l) => l.length)) * line;
      const many = some.length > 14;
      const rh = crowd
        ? Math.max(2, 860 / some.length)
        : Math.max(Math.min(46, Math.max(many ? line : 34, cell * 0.62)), deep + (many ? 0 : 6));
      // Each column name takes the first of three rows where it is clear of the one before it; the
      // first and last end at the edge. When three rows are not enough the names are turned, each
      // ending under its column.
      let heads: { text: string; x: number; level: number }[] = [];
      let turn = 0;
      let nth = 1;
      if (!fits) {
        const most = Math.min(width, Math.max(180, 3 * cell - 14));
        const said = columns.map((c) => {
          const text = cut(core, c, most, size);
          return { text, half: core.widthOf(text, size) / 2 };
        });
        const ends = [0, 0, 0];
        for (let j = 0; j < columns.length; j++) {
          const { text, half } = said[j];
          const x = Math.max(half, Math.min(width - half - 1, left + (j + 0.5) * cell));
          const level = ends.findIndex((end) => x - half >= end);
          if (level < 0) break;
          ends[level] = x + half + 12;
          heads.push({ text, x, level });
        }
        if (heads.length < columns.length) {
          const angle = core.turnOf(cell, size);
          turn = angle ?? 90;
          nth = angle == null ? Math.ceil((figure.style.axis.turnClear * size) / cell) : 1;
          heads = said
            .map(({ text }, j) => ({ text, x: left + (j + 0.5) * cell, level: 0 }))
            .filter((_, j) => j % nth === 0);
        }
      }
      const r = (turn * Math.PI) / 180;
      const under = fits
        ? Math.max(...columns.map((c) => core.wrap(c, cell - 2, size).lines.length)) * line
        : turn
          ? Math.ceil(
              Math.max(...heads.map((h) => core.widthOf(h.text, size))) * Math.sin(r) +
                size * (0.8 * Math.cos(r) + 0.3)
            ) + 6
          : (1 + Math.max(...heads.map((h) => h.level))) * line + 6;
      const keyed = scale.any && look.legend !== 'none';
      const top = keyed ? size * 2.45 : 4;
      const foot = top + some.length * rh;
      const tall = Math.ceil(foot + under + size * 0.6 + (xTitle ? line : 0));
      return {
        line,
        names,
        left,
        cell,
        fits,
        rh,
        every: Math.ceil(line / rh),
        heads,
        turn,
        nth,
        top,
        foot,
        tall,
        keyed,
      };
    },
    [data, core, figure, look, xTitle, yTitle]
  );
  const height = useCallback(
    (width: number, size: number) => shape(width, size)?.tall ?? 0,
    [shape]
  );
  const draw = useCallback(
    (pen: Pen) => {
      const { width, size, colors } = pen;
      const at = shape(width, size);
      if (!data || !at) return [];
      pen.height = at.tall;
      const { some, columns, values, scale } = data;
      const { line, names, left, cell, fits, rh, every, heads, turn, nth, top, foot, keyed } = at;
      if (every > 1) pen.say(core.printedEvery(every, 'row name'));
      if (nth > 1) pen.say(core.printedEvery(nth, 'column name'));
      const { say, paint, low, high } = scale;
      if (keyed) {
        // The low end, the ramp and the high end, from the left like any key.
        const ramp = Math.min(160, width * 0.28);
        const x = core.widthOf(say(low), size) + 8;
        const steps = 40;
        pen.write(say(low), { x: 0, y: size * 0.95 });
        pen.group(
          Array.from({ length: steps }, (_, k) => (
            <rect
              key={k}
              x={f(x + (ramp * k) / steps)}
              y={f(size * 0.3)}
              width={f(ramp / steps + (k < steps - 1 ? 0.5 : 0))}
              height={f(size * 0.7)}
              fill={paint(low * (1 - k / (steps - 1)) + high * (k / (steps - 1)))}
            />
          ))
        );
        pen.write(say(high), { x: x + ramp + 8, y: size * 0.95 });
      }
      const gap = Math.min(cell, rh) < 8 ? 0 : 1;
      const valued =
        rh >= size * 1.3 &&
        values.every((row) => row.every((v) => core.widthOf(say(v ?? 0), size) < cell - 10));
      const single = some.length * columns.length <= SINGLE;
      const marks: PlotMark[] = [];
      const rings: PlotMark[] = [];
      // One path for every color of a large grid: a path per cell would be tens of thousands.
      const painted = new Map<string, string[]>();
      some.forEach((row, i) => {
        const y = top + i * rh;
        if (i % every === 0)
          names[i].forEach((text, k) =>
            pen.write(text, {
              x: left - 12,
              y: y + rh / 2 + size * 0.35 + (k - (names[i].length - 1) / 2) * line,
              textAnchor: 'end',
              'data-head': '',
            })
          );
        columns.forEach((column, j) => {
          const v = values[i][j];
          const index = i * columns.length + j;
          const x = left + j * cell;
          const st: MarkStyle & { color: string } = look.style('cell', index, {
            color: single ? paint(v) : paint(v === null ? v : quantized(v, low, high)),
          });
          if (st.hidden) return;
          const box: Box = [x, y, x + Math.max(0.5, cell - gap), y + Math.max(0.5, rh - gap)];
          const mark: PlotMark = {
            i: index,
            x: x + cell / 2,
            y,
            box,
            look: st,
            value: v === null ? 'No value' : say(v),
            name: `${row}, ${column}`,
          };
          marks.push(mark);
          if (st.ring) rings.push(mark);
          if (!single) {
            const key = `${st.color} ${st.opacity ?? 1}`;
            if (!painted.has(key)) painted.set(key, []);
            painted
              .get(key)!
              .push(`M${f(x)} ${f(y)}h${f(box[2] - x)}v${f(box[3] - y)}h${f(x - box[2])}Z`);
            return;
          }
          mark.id = pen.nextId();
          pen.add('rect', {
            x: f(x),
            y: f(y),
            width: f(box[2] - x),
            height: f(box[3] - y),
            fill: st.color,
            opacity: st.opacity,
            shapeRendering: gap ? undefined : 'crispEdges',
            'data-m': mark.id,
          });
          const n = printed(look, index, v === null ? '' : say(v), {
            size,
            color: colors.inkOn(st.color),
          });
          const own = typeof st.label === 'string' ? st.label : undefined;
          if (n?.text && (valued || own) && st.label !== false)
            pen.write(own ?? n.text, {
              x: f((box[0] + box[2]) / 2),
              y: f((box[1] + box[3]) / 2 + size * 0.35),
              textAnchor: 'middle',
              fontSize: n.size,
              fill: n.color,
            });
        });
      });
      for (const [key, d] of painted) {
        const [fill, opacity] = key.split(' ');
        pen.add('path', {
          d: d.join(''),
          fill,
          opacity: Number(opacity),
          shapeRendering: 'crispEdges',
        });
      }
      for (const { box, look: st } of rings)
        pen.add('rect', {
          x: f(box![0] + 1.5),
          y: f(box![1] + 1.5),
          width: f(Math.max(1, cell - 4)),
          height: f(Math.max(1, rh - 4)),
          fill: 'none',
          stroke: st!.ring,
          strokeWidth: 2.5,
        });
      if (fits)
        columns.forEach((column, j) =>
          core.wrap(column, cell - 2, size).lines.forEach((text, k) =>
            pen.write(text, {
              x: f(left + (j + 0.5) * cell),
              y: f(foot + size * 1.05 + k * line),
              textAnchor: 'middle',
              'data-head': '',
            })
          )
        );
      // A turned name ends under its column: its middle line, not its baseline, meets the column's middle.
      const r = (turn * Math.PI) / 180;
      for (const { text, x, level } of heads)
        if (turn) {
          const tx = f(x + size * 0.35 * Math.sin(r));
          const ty = f(foot + size * (0.5 + 0.35 * Math.cos(r)));
          pen.write(text, {
            x: tx,
            y: ty,
            textAnchor: 'end',
            transform: `rotate(${-turn} ${tx} ${ty})`,
            'data-head': '',
          });
        } else
          pen.write(text, {
            x: f(x),
            y: f(foot + size * 1.05 + level * line),
            textAnchor: 'middle',
            'data-head': '',
          });
      if (xTitle)
        pen.write(xTitle, {
          x: f((left + width) / 2),
          y: pen.height - size * 0.28,
          textAnchor: 'middle',
        });
      if (yTitle)
        pen.write(yTitle, {
          transform: `translate(${f(size * 0.82)} ${f((top + foot) / 2)}) rotate(-90)`,
          textAnchor: 'middle',
        });
      return marks;
    },
    [data, shape, core, look, xTitle, yTitle]
  );
  const sheet = useCallback((): Sheet => {
    const { rows, columns, values } = data!;
    return {
      columns: [yTitle, ...columns],
      rows: rows.map((r, i) => ({
        i: i < data!.some.length ? i * columns.length : undefined,
        cells: [r, ...values[i]],
      })),
    };
  }, [data, yTitle]);
  const about = useCallback(
    (m: PlotMark) => {
      const { rows, columns, values } = data!;
      const [y, x] = [Math.floor(m.i / columns.length), m.i % columns.length];
      return { row: rows[y], column: columns[x], value: values[y][x] };
    },
    [data]
  );
  if (!data) return <p>No rectangular matrix to display.</p>;
  const { rows, some } = data;
  return (
    <>
      <FigurePlot
        component={component}
        label={title(component.title) || 'Heatmap'}
        figure={figure}
        look={look}
        draw={draw}
        height={height}
        sheet={sheet}
        about={about}
        columns={data.columns.length}
        ask={ask}
        readOnly={readOnly}
      />
      {some.length < rows.length && (
        <p className="br-figure__note">
          First {some.length} of {core.format(rows.length, 1)} rows.
        </p>
      )}
    </>
  );
}
/** One of 64 steps between the ends, so a large grid is painted in a few paths. */
const quantized = (v: number, low: number, high: number) => {
  const t = Math.round(((v / 2 - low / 2) / (high / 2 - low / 2 || 1)) * 64) / 64;
  return low * (1 - t) + high * t;
};
function cut(core: FigureCore, text: string, room: number, size: number) {
  if (core.widthOf(text, size) <= room + 0.5) return text;
  let t = text.slice(0, 400);
  while (t && core.widthOf(t + '…', size) > room) t = t.slice(0, -1);
  return t.trimEnd() + '…';
}

/* Networks and pipelines */

type Vertex = { id: string; label: string; group?: string };
type Link = { source: string; target: string; label?: string; weight?: number };
type Graph = { nodes: Vertex[]; edges: Link[] };

function graphData(component: Component) {
  const { nodes, edges } = component as Component & Graph;
  if (
    !Array.isArray(nodes) ||
    !Array.isArray(edges) ||
    !nodes.length ||
    nodes.length > 512 ||
    edges.length > 2048
  )
    return null;
  const index = new Map<string, number>();
  for (const [i, n] of nodes.entries()) {
    if (
      !n ||
      typeof n.id !== 'string' ||
      typeof n.label !== 'string' ||
      index.has(n.id) ||
      (n.group !== undefined && typeof n.group !== 'string')
    )
      return null;
    index.set(n.id, i);
  }
  if (
    edges.some(
      (edge) =>
        !edge ||
        !index.has(edge.source) ||
        !index.has(edge.target) ||
        (edge.label !== undefined && typeof edge.label !== 'string') ||
        (edge.weight !== undefined && !Number.isFinite(edge.weight))
    )
  )
    return null;
  const pairs = edges.map((e) => [index.get(e.source)!, index.get(e.target)!] as const);
  const degree = nodes.map(() => 0);
  for (const [a, b] of pairs) {
    degree[a]++;
    if (a !== b) degree[b]++;
  }
  return { nodes, edges, pairs, degree };
}
type Model = NonNullable<ReturnType<typeof graphData>>;

const called = (n: Vertex) => n.label || n.id;
const isGene = (n: Vertex) => /^genes?$/i.test(n.group ?? '');
const linked = (n: number) => `${n} ${n === 1 ? 'link' : 'links'}`;

/** One color a group. Groups past the palette share one gray and one entry in the key. */
function groupsOf({ nodes }: Model, look: BoundLook, { look: style }: Figure) {
  const grouped = nodes.some((n) => n.group);
  const of = (n: Vertex) => n.group || (grouped ? 'Other' : 'Nodes');
  const names = [...new Set(nodes.map(of))];
  const color = look.colors(names);
  const past = (i: number) => i >= style.series.length && color[i] === style.other;
  const rest = names.findIndex((_, i) => past(i));
  const series = names.map((_, i) => (past(i) ? rest : i));
  const keys = names
    .map((name, i) => ({
      name: series.filter((s) => s === i).length > 1 ? 'Other' : name,
      group: name,
      color: color[i],
    }))
    .filter((_, i) => series[i] === i);
  return { side: nodes.map((n) => names.indexOf(of(n))), color, series, keys };
}

const linkSheet = ({ nodes, edges, pairs, degree }: Model): Sheet => {
  const named = edges.some((e) => e.label);
  const weighed = edges.some((e) => e.weight !== undefined);
  return {
    columns: ['From', 'To', ...(named ? ['Link'] : []), ...(weighed ? ['Weight'] : [])],
    rows: [
      ...edges.map((e, k) => ({
        i: pairs[k][0],
        cells: [
          called(nodes[pairs[k][0]]),
          called(nodes[pairs[k][1]]),
          ...(named ? [e.label ?? ''] : []),
          ...(weighed ? [e.weight ?? null] : []),
        ],
      })),
      ...nodes.flatMap((n, i) =>
        degree[i]
          ? []
          : [{ i, cells: [called(n), '', ...(named ? [''] : []), ...(weighed ? [null] : [])] }]
      ),
    ],
  };
};
const nodeDetails =
  ({ nodes, pairs, degree }: Model, directed: boolean) =>
  (m: PlotMark) => {
    const near = new Set(pairs.flatMap(([a, b]) => (a === m.i ? [b] : b === m.i ? [a] : [])));
    const name = (i: number) => called(nodes[i]);
    const ways = directed
      ? {
          from: pairs.filter(([, b]) => b === m.i).map(([a]) => name(a)),
          to: pairs.filter(([a]) => a === m.i).map(([, b]) => name(b)),
        }
      : { 'linked to': [...near].slice(0, 40).map(name) };
    const { label, group } = nodes[m.i];
    return { label, ...(group ? { group } : {}), connections: degree[m.i], ...ways };
  };

/** A graph settled from a given start: each node's place in a box from 0 to 1. The same graph every time. */
function settle({ nodes, pairs }: Model, narrow: boolean, start: number) {
  const at: Settled[] = nodes.map((_, i) => {
    const k = (i + start) % nodes.length;
    const r = 10 * Math.sqrt(0.5 + k);
    const t = k * Math.PI * (3 - Math.sqrt(5));
    return { x: r * Math.cos(t), y: r * Math.sin(t) };
  });
  const links = pairs.filter(([a, b]) => a !== b).map(([source, target]) => ({ source, target }));
  forceSimulation(at)
    .force('link', forceLink(links).distance(70))
    .force('charge', forceManyBody().strength(-320))
    .force('collide', forceCollide(22))
    .force('x', forceX().strength(narrow ? 0.1 : 0.06))
    .force('y', forceY().strength(narrow ? 0.1 : 0.16))
    .stop()
    .tick(Math.max(40, Math.min(300, Math.round(240_000 / nodes.length))));
  const unit = (k: 'x' | 'y') => {
    const { min, max } = extent(at.map((d) => d[k]));
    return (d: Settled) => (max > min ? (d[k] - min) / (max - min) : 0.5);
  };
  const [x, y] = [unit('x'), unit('y')];
  return at.map((d): [number, number] => [x(d), y(d)]);
}
type Spot = { i: number; st: MarkStyle & { size: number }; r: number; x: number; y: number };
type NodeName = { bad: number; across: number; b: Box; end: 0 | 1 | 2; lines: string[]; m: Spot };
const best = <T,>(items: T[], score: (item: T) => number) => {
  let [top, high] = [items[0], -Infinity];
  for (const item of items) {
    const s = score(item);
    if (s > high) [top, high] = [item, s];
  }
  return top;
};

export function NetworkGraph({ component: given, ask, readOnly }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core } = figure;
  const model = useMemo(() => {
    const graph = graphData(component);
    if (!graph) return null;
    const { nodes, degree, edges } = graph;
    // A node grows with its links; a link is as wide as its weight, the widest three times the thinnest.
    const small = Math.max(0.35, Math.min(1, Math.sqrt(60 / nodes.length)));
    const weights = edges.map((e) => Math.abs(e.weight ?? 0));
    const { max: top } = extent([0, ...weights]);
    const even = weights.every((w) => w === top);
    const { link } = figure.style.marks;
    return {
      ...graph,
      ...groupsOf(graph, look, figure),
      small,
      radius: degree.map((d) => small * (7 + 1.8 * Math.sqrt(d))),
      wide: weights.map(
        (w) => link * (even ? 1 : Math.max(0.8, 3 * (w / top))) * Math.max(0.5, small)
      ),
      /** The settled places, one for each shape of plot, so every width shows the same graph. */
      kept: {} as Record<string, [number, number][]>,
    };
  }, [component, look, figure]);
  const height = useCallback(
    (width: number) => {
      const n = model?.nodes.length ?? 0;
      const tall = Math.max(240, Math.min(width < 480 ? 440 : 430, 180 + n * 22));
      return Math.min(580, tall + Math.max(0, n - 24) * 4);
    },
    [model]
  );
  const draw = useCallback(
    (pen: Pen) => {
      if (!model) return [];
      const { nodes, edges, pairs, degree, small, radius, wide, side, color, series, kept } = model;
      const { width, height, colors } = pen;
      const told = nodes.map((_, i) =>
        look.style('name', i, { size: pen.size, color: colors.ink })
      );
      const size = Math.max(pen.size, ...told.map((st) => st.size));
      const own = nodes.map((_, i) =>
        look.style('node', i, { color: color[side[i]], size: radius[i] * 2 })
      );
      const edge = extent(own.map((o) => o.size)).max / 2 + 3;
      const narrow = width < 480;
      const straight = pairs.filter(([a, b]) => a !== b);
      const count =
        ({ none: 0, fewer: 12, more: 80, all: nodes.length } as Record<string, number>)[
          look.labels
        ] ?? (typeof look.labels === 'number' ? look.labels : small < 1 ? 8 : 40);

      // Each name takes the place round its node that touches no node, no other name and no link. A hub
      // with links on every side may lie across one link, on a sliver of ground. The rest are read on hover.
      const naming = (at: Spot[], lines: Segment[]) => {
        const asked = (m: Spot) => m.st.label === true || typeof m.st.label === 'string';
        const first = at
          .filter((m) => !m.st.hidden && m.st.label !== false && !told[m.i].hidden)
          .sort(
            (p, q) =>
              Number(asked(q)) - Number(asked(p)) ||
              Number(!!told[q.i].lift) - Number(!!told[p.i].lift) ||
              degree[q.i] - degree[p.i]
          );
        const names: NodeName[] = [];
        for (const m of first.slice(0, Math.max(count, at.filter(asked).length))) {
          let found: NodeName | undefined;
          const { size } = told[m.i];
          for (const room of narrow ? [110, 80] : [200, 120]) {
            const text = typeof m.st.label === 'string' ? m.st.label : called(nodes[m.i]);
            const rows = core
              .wrap(text, room, size)
              .lines.map((t) => cut(core, t, narrow ? 160 : 240, size));
            if (rows.length > 3) rows.splice(3, rows.length, '…');
            const w = Math.max(...rows.map((t) => core.widthOf(t, size)));
            const tall = rows.length * size * 1.2;
            // Sixteen directions at two distances; below and to the right first.
            for (let d = 0; d < 32; d++) {
              const k = d % 16;
              const away = d >= 16;
              const t = (k / 16) * 2 * Math.PI + Math.PI / 2;
              const [dx, dy] = [Math.cos(t), Math.sin(t)];
              const gap = m.r + (away ? 12 : 5);
              const left = m.x + dx * gap - (dx < -0.35 ? w : dx > 0.35 ? 0 : w / 2);
              const x0 = Math.abs(dx) > 0.35 ? left : Math.max(0, Math.min(width - w, left));
              const y0 = m.y + dy * gap - (dy < -0.35 ? tall : dy > 0.35 ? 0 : tall / 2);
              const b: Box = [x0, y0, x0 + w, y0 + tall];
              const blocked =
                x0 < 0 ||
                b[2] > width ||
                y0 < 0 ||
                b[3] > height ||
                names.some(
                  ({ b: o }) =>
                    b[0] < o[2] + 4 && b[2] > o[0] - 4 && b[1] < o[3] + 2 && b[3] > o[1] - 2
                ) ||
                at.some(
                  (o) =>
                    o !== m &&
                    b[0] < o.x + o.r + 3 &&
                    b[2] > o.x - o.r - 3 &&
                    b[1] < o.y + o.r + 3 &&
                    b[3] > o.y - o.r - 3
                );
              const base =
                (blocked ? 100 : 0) +
                (away ? 0.25 : 0) +
                Math.min(k, 16 - k) * 0.02 +
                (rows.length - 1) * 0.15;
              if (found && base >= found.bad) continue;
              const across = lines.filter((g) => core.crosses(b, g, 2)).length;
              if (!found || base + across < found.bad)
                found = {
                  bad: base + across,
                  across,
                  b,
                  end: dx < -0.35 ? 2 : dx > 0.35 ? 0 : 1,
                  lines: rows,
                  m,
                };
            }
          }
          const clear =
            found!.bad < 100 && (small < 1 || found!.across <= (degree[m.i] >= 4 ? 1 : 0));
          if (asked(m) || clear) names.push(found!);
        }
        return names;
      };
      const lay = (unit: [number, number][], step: number) => {
        const from = edge + step * width;
        const at = unit.map(
          ([x, y], i): Spot => ({
            i,
            st: own[i],
            r: own[i].size / 2,
            x: from + x * (width - 2 * from),
            y: edge + y * (height - 2 * edge - size),
          })
        );
        const lines = straight.map(([a, b]): Segment => [at[a], at[b]]);
        return { at, lines, names: naming(at, lines) };
      };
      // The start that names the most nodes and crosses the fewest links is kept; a small graph also
      // steps in from the sides when that lets more of its names in.
      const few = nodes.length <= 40 && straight.length <= 80;
      type End = Segment[0];
      const turn = (p: End, q: End, r: End) =>
        (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
      const cross = ([a, b]: Segment, [c, d]: Segment) =>
        a !== c &&
        a !== d &&
        b !== c &&
        b !== d &&
        turn(a, b, c) * turn(a, b, d) < 0 &&
        turn(c, d, a) * turn(c, d, b) < 0;
      const score = ({ names, lines }: ReturnType<typeof lay>) =>
        names.length -
        0.4 *
          lines.reduce((n, s, i) => n + lines.slice(i + 1).filter((t) => cross(s, t)).length, 0);
      const shape = narrow ? 'narrow' : 'wide';
      kept[shape] ??= few
        ? best(
            Array.from({ length: Math.min(8, nodes.length) }, (_, k) =>
              settle(model, narrow, Math.round((k * nodes.length) / 8))
            ),
            (unit) => score(lay(unit, 0.07))
          )
        : settle(model, narrow, 0);
      const { at, names } = best(
        (few ? [0, 0.07, 0.14] : [0]).map((step) => lay(kept[shape], step)),
        (q) => q.names.length
      );
      edges.forEach((_, k) => {
        const [a, b] = pairs[k];
        const [p, q] = [at[a], at[b]];
        const e = look.style('edge', k, { color: colors.link, width: wide[k] } as MarkStyle & {
          color: string;
          width: number;
        });
        if (e.hidden || p.st.hidden || q.st.hidden) return;
        const line = {
          stroke: e.color,
          strokeWidth: e.width,
          strokeDasharray: e.dash,
          opacity: e.opacity,
          strokeLinecap: 'round',
        };
        if (a === b)
          pen.add('circle', {
            cx: f(p.x),
            cy: f(p.y - p.r * 1.2),
            r: f(p.r * 0.8),
            fill: 'none',
            ...line,
          });
        else pen.add('line', { x1: f(p.x), y1: f(p.y), x2: f(q.x), y2: f(q.y), ...line });
      });
      const marks = pen.points(
        nodes.map(
          (n, i): PlotMark => ({
            i,
            x: at[i].x,
            y: at[i].y,
            r: radius[i],
            s: series[side[i]],
            color: color[side[i]],
            italic: isGene(n),
            value: called(n),
            name: [n.group, linked(degree[i])].filter(Boolean).join(', '),
          })
        ),
        undefined,
        'node'
      );
      for (const { b, end, lines, m, across, bad } of names) {
        const { size, color: fill } = told[m.i];
        lines.forEach((t, j) =>
          pen.write(t, {
            'data-s': series[side[m.i]],
            x: f([b[0], (b[0] + b[2]) / 2, b[2]][end]),
            y: f(b[1] + size * 0.92 + j * size * 1.2),
            fill,
            textAnchor: ['start', 'middle', 'end'][end],
            fontSize: size,
            fontStyle: isGene(nodes[m.i]) ? 'italic' : undefined,
            ...((across || bad >= 100) && halo(colors.ground)),
          })
        );
      }
      return marks;
    },
    [model, core, look]
  );
  const sheet = useCallback(() => linkSheet(model!), [model]);
  const about = useMemo(() => (model ? nodeDetails(model, false) : () => ({})), [model]);
  if (!model) return <p>No valid graph to display.</p>;
  return (
    <FigurePlot
      component={component}
      label={title(component.title) || 'Network'}
      figure={figure}
      look={look}
      draw={draw}
      height={height}
      sheet={sheet}
      about={about}
      keys={model.keys.length > 1 ? model.keys : undefined}
      soften={false}
      wrap={zoomable}
      ask={ask}
      readOnly={readOnly}
    />
  );
}
const halo = (ground: string) => ({
  paintOrder: 'stroke',
  stroke: ground,
  strokeWidth: 5,
  strokeLinejoin: 'round' as const,
});
const zoomable = (plot: ReactNode) => <PlotZoom>{plot}</PlotZoom>;

/**
 * Which step of a pipeline each node is in: one past the last step it waits for. A link that closes a
 * loop is drawn backwards and does not push anything on.
 */
function stepsOf({ nodes, pairs }: Model) {
  const out = nodes.map((): number[] => []);
  const into = nodes.map(() => 0);
  pairs.forEach(([a, b], k) => {
    if (a === b) return;
    out[a].push(k);
    into[b]++;
  });
  const back = new Set<number>();
  const state = nodes.map(() => 0);
  const order: number[] = [];
  const starts = nodes.map((_, i) => i).sort((a, b) => Number(into[a] > 0) - Number(into[b] > 0));
  for (const start of starts) {
    if (state[start]) continue;
    const path = [{ i: start, k: 0 }];
    state[start] = 1;
    while (path.length) {
      const here = path[path.length - 1];
      const link = out[here.i][here.k++];
      if (link === undefined) {
        state[here.i] = 2;
        order.push(here.i);
        path.pop();
        continue;
      }
      const to = pairs[link][1];
      if (state[to] === 1) back.add(link);
      else if (!state[to]) {
        state[to] = 1;
        path.push({ i: to, k: 0 });
      }
    }
  }
  const step = nodes.map(() => 0);
  for (const i of order.reverse())
    for (const k of out[i])
      if (!back.has(k)) step[pairs[k][1]] = Math.max(step[pairs[k][1]], step[i] + 1);
  return { step, back };
}

/** A box of a pipeline, or the lane a long link keeps free through a step it only passes. */
type Lane = {
  node: number;
  w: number;
  h: number;
  lines: string[];
  at: number;
  near: number[];
  step: number;
};
/** One drawn link: the links it stands for, the lanes it runs through and whether it closes a loop. */
type Course = { k: number; lanes: number[]; back: boolean; text: string };

/**
 * The order of the boxes in every step with the fewest links that cross, found by putting each box at
 * the mean place of the boxes it is linked to, forwards and backwards. A small graph is tried from
 * several orders, always the same ones.
 */
function untangle(lanes: Lane[], columns: number[][]) {
  const rank = lanes.map(() => 0);
  const number = (column: number[]) => column.forEach((i, j) => (rank[i] = j / column.length));
  const crossings = (order: number[][]) =>
    order.reduce((all, column) => {
      const ends = column.flatMap((i) =>
        lanes[i].near
          .filter((j) => lanes[j].step > lanes[i].step)
          .map((j) => rank[j])
          .sort((a, b) => a - b)
      );
      return all + ends.reduce((n, e, i) => n + ends.slice(i + 1).filter((o) => o < e).length, 0);
    }, 0);
  const small = lanes.length <= 200;
  let kept = columns.map((c) => [...c]);
  let fewest = Infinity;
  let seed = 7;
  const mixed = (column: number[]) =>
    column
      .map((i) => [(seed = (seed * 16807) % 2147483647), i])
      .sort((a, b) => a[0] - b[0])
      .map(([, i]) => i);
  for (let start = 0; start < (small ? 12 : 1) && fewest; start++) {
    const order = columns.map((c) => (start ? mixed(c) : [...c]));
    order.forEach(number);
    for (let turn = 0; turn < 12 && fewest; turn++) {
      const side = turn % 2 ? 1 : -1;
      for (const column of side < 0 ? order : [...order].reverse()) {
        const mean = new Map(
          column.map((i) => {
            const near = lanes[i].near.filter((j) => side * (lanes[j].step - lanes[i].step) > 0);
            return [i, near.length ? near.reduce((n, j) => n + rank[j], 0) / near.length : rank[i]];
          })
        );
        column.sort((a, b) => mean.get(a)! - mean.get(b)!);
        number(column);
      }
      const crossed = small ? crossings(order) : turn < 11 ? Infinity : 0;
      if (crossed < fewest) [fewest, kept] = [crossed, order.map((c) => [...c])];
    }
  }
  return kept;
}

/** A pipeline at one text size, its steps following one another across the page or down it. */
function arrange(
  model: Model & ReturnType<typeof stepsOf>,
  core: FigureCore,
  { size, room, across, width }: { size: number; room: number; across: boolean; width: number }
) {
  const { nodes, edges, pairs, step, back } = model;
  const line = size * 1.3;
  const pad = size * 0.75;
  const lanes: Lane[] = nodes.map((n, i) => {
    const most = Math.max(room, size * 14); // a long word keeps its letters
    const lines = core.wrap(called(n), room, size).lines.map((t) => cut(core, t, most, size));
    if (lines.length > 6) lines.splice(5, lines.length, '…');
    const w = Math.max(size * 2, ...lines.map((t) => core.widthOf(t, size))) + pad * 2;
    const h = lines.length * line + pad * 1.1;
    return { node: i, w, h, lines, at: 0, near: [], step: step[i] };
  });
  // A link past one step or more keeps a lane of its own there, so it does not run under a box. Links
  // between the same two boxes are one line with all their words.
  const courses = new Map<string, Course>();
  pairs.forEach(([a, b], k) => {
    if (a === b) return;
    const { label, weight } = edges[k];
    const text = label || (weight === undefined ? '' : number(core, weight));
    const drawn = courses.get(`${a} ${b}`);
    if (drawn) {
      if (text && !drawn.text.split(', ').includes(text))
        drawn.text += (drawn.text ? ', ' : '') + text;
      return;
    }
    const [from, to] = step[a] < step[b] ? [a, b] : [b, a];
    const way = [from];
    if (lanes.length < 4000)
      for (let s = step[from] + 1; s < step[to]; s++) {
        lanes.push({ node: -1, w: 14, h: 14, lines: [], at: 0, near: [], step: s });
        way.push(lanes.length - 1);
      }
    way.push(to);
    for (let j = 1; j < way.length; j++) {
      lanes[way[j]].near.push(way[j - 1]);
      lanes[way[j - 1]].near.push(way[j]);
    }
    courses.set(`${a} ${b}`, { k, lanes: way, back: back.has(k), text });
  });
  const rows: number[][] = [];
  lanes.forEach((lane, i) => (rows[lane.step] ??= []).push(i));
  const columns = untangle(lanes, rows);
  const deep = (i: number) => (across ? lanes[i].w : lanes[i].h);
  const tall = (i: number) => (across ? lanes[i].h : lanes[i].w);
  const gap = size * 0.9;
  const sum = (column: number[]) => column.reduce((n, i) => n + tall(i) + gap, -gap);
  const limit = Math.max(...columns.map(sum), across ? 0 : width - 4);

  // Every box goes as near to the place it wants as its neighbours let it. A link on its way past gives
  // way to the boxes, so steps that follow one another stand in line.
  const isBox = (i: number) => lanes[i].node >= 0;
  const place = (column: number[], want: number[]) => {
    const most = limit - sum(column);
    const blocks: { sum: number; weight: number; from: number }[] = [];
    let before = 0;
    const packed = column.map((i) => {
      const middle = before + tall(i) / 2;
      before += tall(i) + gap;
      return middle;
    });
    packed.forEach((middle, from) => {
      const weight = isBox(column[from]) ? 1 : 0.01;
      let block = { sum: (want[from] - middle) * weight, weight, from };
      for (let last = blocks.pop(); last; last = blocks.pop()) {
        if (last.sum / last.weight <= block.sum / block.weight) {
          blocks.push(last);
          break;
        }
        block = {
          sum: last.sum + block.sum,
          weight: last.weight + block.weight,
          from: last.from,
        };
      }
      blocks.push(block);
    });
    blocks.forEach((block, k) => {
      const shift = Math.min(most, Math.max(0, block.sum / block.weight));
      for (let j = block.from; j < (blocks[k + 1]?.from ?? column.length); j++)
        lanes[column[j]].at = packed[j] + shift;
    });
  };
  for (const column of columns) place(column, Array(column.length).fill(limit / 2));
  for (let turn = 0; turn < 14; turn++) {
    const side = turn < 6 ? (turn % 2 ? 1 : -1) : 0; // at last by the boxes on both sides
    for (const column of turn % 2 ? [...columns].reverse() : columns)
      place(
        column,
        column.map((i) => {
          let [all, weight] = [0, 0];
          for (const j of lanes[i].near) {
            if (side && side * (lanes[j].step - lanes[i].step) < 0) continue;
            const w = isBox(i) && !isBox(j) ? 0.1 : 1;
            all += lanes[j].at * w;
            weight += w;
          }
          return weight ? all / weight : lanes[i].at;
        })
      );
  }
  // A step that only follows one other stands straight after it.
  const boxesBeside = (i: number, side: number) =>
    lanes[i].near.filter((j) => isBox(j) && side * (lanes[j].step - lanes[i].step) > 0);
  for (const column of columns)
    place(
      column,
      column.map((i) => {
        const [from, ...more] = isBox(i) ? boxesBeside(i, -1) : [];
        const alone = from !== undefined && !more.length && boxesBeside(from, 1).length === 1;
        return lanes[alone ? from : i].at;
      })
    );
  // A link past other steps runs straight where the boxes on both sides leave it room.
  const beside = lanes.map(() => [0, limit]);
  for (let turn = 0; turn < 2; turn++)
    for (const { lanes: way } of courses.values()) {
      if (way.length < 3) continue;
      const inner = way.slice(1, -1);
      for (const i of inner) {
        const column = columns[lanes[i].step];
        const j = column.indexOf(i);
        const [up, down] = [column[j - 1], column[j + 1]];
        beside[i] = [
          up === undefined ? 7 : lanes[up].at + tall(up) / 2 + gap + 7,
          down === undefined ? limit - 7 : lanes[down].at - tall(down) / 2 - gap - 7,
        ];
      }
      const low = Math.max(...inner.map((i) => beside[i][0]));
      const high = Math.min(...inner.map((i) => beside[i][1]));
      const end = lanes[way[way.length - 1]].at;
      const want = (lanes[way[0]].at + end) / 2;
      if (low <= high) for (const i of inner) lanes[i].at = Math.max(low, Math.min(high, want));
    }
  // There and back again: the words of the two lines stand outside them, past the boxes of a single row.
  const outside = [...courses.values()].flatMap(({ k, lanes: way, back: second, text }) => {
    const [a, b] = pairs[k];
    if (!text || !courses.has(`${b} ${a}`)) return [];
    const far = across ? size * 1.85 : size * 0.4 + Math.min(180, core.widthOf(text, size)) + 9;
    return [(lanes[way[0]].at + lanes[way[way.length - 1]].at) / 2 + (second ? far : -far)];
  });
  const first = Math.min(...outside, ...lanes.map((l, i) => l.at - tall(i) / 2));
  const breadth = Math.max(...outside, ...lanes.map((l, i) => l.at + tall(i) / 2)) - first;
  for (const lane of lanes) lane.at -= first;

  // The steps stand apart by what is written on the links between them.
  const links = [...courses.values()];
  let from = 0;
  const steps = columns.map((column, s) => {
    const here = { from, deep: Math.max(...column.map(deep)) };
    const said = links
      .filter((c) => c.text && lanes[c.lanes[0]].step === s)
      .map((c) => (across ? Math.min(120, core.widthOf(c.text, size)) + size * 2.2 : size * 2.7));
    from += here.deep + Math.max(size * 2.4, ...said);
    return here;
  });
  const { from: end, deep: last } = steps[steps.length - 1];
  const [wide, high] = across ? [end + last, breadth] : [breadth, end + last];
  return { lanes, courses, links, steps, size, line, across, wide, tall: high };
}

export function PipelineGraph({ component: given, ask, readOnly }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core, scale } = figure;
  const model = useMemo(() => {
    const graph = graphData(component);
    return graph && { ...graph, ...stepsOf(graph), ...groupsOf(graph, look, figure) };
  }, [component, look, figure]);
  // The height is asked for before the drawing is made: one arrangement serves both.
  const at = useMemo(() => {
    const fit = (width: number, size: number) => {
      if (!model) return null;
      // From the left when every step fits beside the next, else from the top. The words get smaller
      // before anything scrolls, but never too small to read.
      const least = Math.min(size, 13 * scale);
      const tries = [...new Set([size, (size + least) / 2, least])];
      const tall = Math.max(480, width);
      for (const s of tries)
        for (const [across, most] of [
          [true, tall],
          [false, Infinity],
          // Many steps side by side: a long page before small words, and before a sideways scroll.
          [true, s === least ? Infinity : tall * 1.5],
        ] as const)
          for (const room of [s * 11, s * 8, s * 6]) {
            const made = arrange(model, core, { size: s, room, across, width });
            if (made.wide <= width - 4 && made.tall <= most) return made;
          }
      return arrange(model, core, { size: least, room: least * 9, across: true, width });
    };
    let last = { width: 0, size: 0, made: null as ReturnType<typeof fit> };
    return (width: number, size: number) => {
      if (last.width !== width || last.size !== size)
        last = { width, size, made: fit(width, size) };
      return last.made;
    };
  }, [model, core, scale]);
  const height = useCallback(
    (width: number, size: number) => Math.ceil((at(width, size)?.tall ?? 0) + 4),
    [at]
  );
  const draw = useCallback(
    (pen: Pen) => {
      const { width, colors } = pen;
      const made = at(width, pen.size);
      if (!model || !made) return [];
      const { nodes, pairs, degree, side, color, series, keys } = model;
      const { lanes, courses, links, steps, size, line, across, wide } = made;
      pen.height = Math.max(pen.height, Math.ceil(made.tall + 4));
      pen.wide = Math.max(width, Math.ceil(wide + 4));
      const grouped = keys.length > 1;
      const left = (pen.wide - wide) / 2;
      const own = nodes.map((_, i) => look.style('node', i, { color: color[side[i]] }));
      /** A point by how far along the pipeline it is and where across it. */
      const spot = (along: number, aside: number): [number, number] =>
        across ? [left + along, 2 + aside] : [left + aside, 2 + along];
      const boxes = nodes.map((_, i): Box => {
        const { step, at: middle, w, h } = lanes[i];
        const [x, y] = spot(steps[step].from + steps[step].deep / 2, middle);
        return [x - w / 2, y - h / 2, x + w / 2, y + h / 2];
      });
      const said: Box[] = [];
      const words: (() => void)[] = [];
      const labels: { text: string; twin: number; curves: [number, number][][] }[] = [];
      for (const { k, lanes: way, back, text } of links) {
        const [a, b] = pairs[k];
        const e = look.style('edge', k, { color: colors.ink, width: 1.25 } as MarkStyle & {
          color: string;
          width: number;
        });
        if (e.hidden || own[a].hidden || own[b].hidden) continue;
        // There and back again are two lines side by side, each with its words on its own side.
        const twin = courses.has(`${b} ${a}`) ? (back ? 1 : -1) : 0;
        const head = 5 + e.width * 1.8;
        const points = way.flatMap((i, j): [number, number][] => {
          const { step, at: middle, w, h } = lanes[i];
          const { from, deep } = steps[step];
          const c = middle + twin * size * 0.4;
          const mid = from + deep / 2;
          const half = (across ? w : h) / 2;
          if (!j) return [[mid + half + (back ? head : 0), c]];
          if (j === way.length - 1) return [[mid - half - (back ? 0 : head), c]];
          return deep > size * 4
            ? [
                [from, c],
                [from + deep, c],
              ]
            : [[mid, c]];
        });
        // A smooth line that never swings past a lane it goes through.
        const slope = points.map((_, j) => {
          if (!j || j === points.length - 1) return 0;
          const [p, q, r] = points.slice(j - 1, j + 2);
          const [into, out] = [(q[1] - p[1]) / (q[0] - p[0]), (r[1] - q[1]) / (r[0] - q[0])];
          return into * out > 0 ? Math.sign(into) * Math.min(Math.abs(into), Math.abs(out)) : 0;
        });
        const curves = points.slice(1).map((q, j) => {
          const p = points[j];
          const run = (q[0] - p[0]) * 0.45;
          return [
            p,
            [p[0] + run, p[1] + slope[j] * run],
            [q[0] - run, q[1] - slope[j + 1] * run],
            q,
          ].map(([s, c]) => spot(s, c));
        });
        const pt = ([x, y]: [number, number]) => `${f(x)} ${f(y)}`;
        pen.add('path', {
          d: `M${pt(curves[0][0])}${curves.map((c) => 'C' + c.slice(1).map(pt).join(' ')).join('')}`,
          fill: 'none',
          stroke: e.color,
          strokeWidth: e.width,
          strokeDasharray: e.dash,
          opacity: e.opacity,
        });
        const [s, c] = back ? points[0] : points[points.length - 1];
        const tip = back ? s - head : s + head;
        pen.add('path', {
          d: `M${pt(spot(tip, c))}L${pt(spot(s, c - head * 0.45))}L${pt(spot(s, c + head * 0.45))}Z`,
          fill: e.color,
          opacity: e.opacity,
        });
        const label = e.label === false ? '' : typeof e.label === 'string' ? e.label : text;
        labels.push({ text: label && cut(core, label, across ? 120 : 180, size), twin, curves });
      }
      const onCurve = (c: [number, number][], t: number) =>
        [0, 1].map(
          (n) =>
            (1 - t) ** 3 * c[0][n] +
            3 * (1 - t) ** 2 * t * c[1][n] +
            3 * (1 - t) * t * t * c[2][n] +
            t ** 3 * c[3][n]
        );
      const trails = labels.some((l) => l.text)
        ? labels.map(({ curves }) =>
            curves.flatMap((c) => [0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9].map((t) => onCurve(c, t)))
          )
        : [];
      labels.forEach(({ text, twin, curves }, own) => {
        if (!text) return;
        const w = core.widthOf(text, size);
        const places = curves.flatMap((c) =>
          [0.5, 0.35, 0.65, 0.25, 0.75].map((t): Box => {
            const [x, y] = onCurve(c, t);
            const cx = x + (across ? 0 : twin * (w / 2 + 6));
            const cy = y + (across ? twin * size * 0.8 : 0);
            return [cx - w / 2 - 3, cy - size * 0.6, cx + w / 2 + 3, cy + size * 0.6];
          })
        );
        // On its line, where no other words, boxes or lines are; else at least off the words and boxes.
        const free = places.filter(
          (box) =>
            box[0] >= 0 &&
            box[2] <= pen.wide &&
            ![...said, ...boxes].some(
              (o) => box[0] < o[2] && box[2] > o[0] && box[1] < o[3] && box[3] > o[1]
            )
        );
        const apart = free.find((box) =>
          trails.every(
            (trail, k) =>
              k === own ||
              !trail.some(([x, y]) => x > box[0] && x < box[2] && y > box[1] && y < box[3])
          )
        );
        const box = apart ?? free[0] ?? places[0];
        said.push(box);
        words.push(() => {
          if (!twin)
            pen.add('rect', {
              x: f(box[0]),
              y: f(box[1]),
              width: f(box[2] - box[0]),
              height: f(box[3] - box[1]),
              fill: colors.ground,
            });
          pen.write(text, {
            x: f((box[0] + box[2]) / 2),
            y: f((box[1] + box[3]) / 2 + size * 0.35),
            textAnchor: 'middle',
            fontSize: size,
          });
        });
      });
      // A step that waits for itself.
      for (const i of new Set(pairs.flatMap(([a, b]) => (a === b && !own[a].hidden ? [a] : []))))
        pen.add('circle', {
          cx: f(boxes[i][2] - size * 1.2),
          cy: f(boxes[i][1]),
          r: f(size * 0.5),
          fill: 'none',
          stroke: colors.ink,
          strokeWidth: 1.25,
        });
      words.forEach((write) => write());
      return nodes.flatMap((n, i): PlotMark[] => {
        const st = own[i];
        if (st.hidden) return [];
        const { w, h, lines } = lanes[i];
        const box = boxes[i];
        // Plain boxes are a quiet fill. With groups, the edge carries the group's color.
        const tinted = grouped || st.color !== color[side[i]];
        const mark: PlotMark = {
          i,
          x: (box[0] + box[2]) / 2,
          y: (box[1] + box[3]) / 2,
          box,
          id: pen.nextId(),
          s: grouped ? series[side[i]] : undefined,
          look: st,
          value: called(n),
          name: [n.group, linked(degree[i])].filter(Boolean).join(', '),
          printed:
            st.label === undefined &&
            lines.join('').replace(/\s/g, '') === called(n).replace(/\s/g, ''),
        };
        pen.add('rect', {
          x: f(box[0] + 0.75),
          y: f(box[1] + 0.75),
          width: f(w - 1.5),
          height: f(h - 1.5),
          rx: 4,
          fill: tinted ? colors.ground : colors.fill,
          stroke: st.ring ?? st.edge ?? (tinted ? colors.lineOf(st.color) : colors.fill),
          strokeWidth: st.ring ? 2.5 : 1.5,
          strokeDasharray: st.dash,
          opacity: st.opacity,
          'data-s': mark.s,
          'data-m': mark.id,
        });
        const text = typeof st.label === 'string' ? [st.label] : lines;
        const top = (box[1] + box[3]) / 2 - ((text.length - 1) * line) / 2 + size * 0.35;
        text.forEach((t, j) =>
          pen.write(t, {
            x: f(mark.x),
            y: f(top + j * line),
            textAnchor: 'middle',
            fontSize: size,
            'data-s': mark.s,
            'data-m': mark.id,
          })
        );
        return [mark];
      });
    },
    [model, at, core, look]
  );
  const sheet = useCallback(() => linkSheet(model!), [model]);
  const about = useMemo(() => (model ? nodeDetails(model, true) : () => ({})), [model]);
  const keys = useMemo(
    () =>
      model && model.keys.length > 1
        ? model.keys.map((k) => ({ ...k, mark: 'bar' as const, hollow: true }))
        : undefined,
    [model]
  );
  if (!model) return <p>No valid graph to display.</p>;
  return (
    <FigurePlot
      component={component}
      label={title(component.title) || 'Pipeline'}
      figure={figure}
      look={look}
      draw={draw}
      height={height}
      sheet={sheet}
      about={about}
      keys={keys}
      soften={false}
      wrap={zoomable}
      ask={ask}
      readOnly={readOnly}
    />
  );
}
