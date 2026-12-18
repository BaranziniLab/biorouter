import { createElement, type ReactNode } from 'react';
import type {
  Axis,
  AxisLayout,
  FigureCore,
  Mark,
  Placed,
  Plot,
  Segment,
} from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import type { Component } from '../protocol';
import type { Figure } from './figureStyle';
import type { BoundLook, MarkStyle } from './useLook';

export type ChartKind = 'Line chart' | 'Bar chart' | 'Scatter plot' | 'Histogram';
export type Point = {
  x: number;
  y: number;
  series?: string;
  label?: string;
  /** Its place in a histogram. Whole numbers one apart each have a bin of their own, `only`. */
  bin?: { lower: number; upper: number; inclusive: boolean; only?: number };
};

type Domain = { min: number; max: number };

/** Lowest and highest, for lists of any length. */
export function extent(values: Iterable<number>): Domain {
  const out = { min: Infinity, max: -Infinity };
  for (const v of values) {
    if (v < out.min) out.min = v;
    if (v > out.max) out.max = v;
  }
  return out;
}

// Subtracting finite values of opposite signs can overflow at the JSON number limits.
function interpolate({ min, max }: Domain, t: number) {
  if (t === 0) return min;
  if (t === 1) return max;
  const span = max - min;
  return Number.isFinite(span) ? min + t * span : min * (1 - t) + max * t;
}

/** Exactly `bins` bins of one width, from the lowest value to the highest. */
function evenEdges(domain: Domain, bins: number) {
  // Only keep representable boundaries. A constant sample still has one selectable bin.
  const edges = [domain.min];
  for (let i = 1; i < bins; i++) {
    const raw = interpolate(domain, i / bins);
    // A decimal boundary like 0.3 can land one ULP high. Snap only when
    // the change is negligible compared with the width of a bin.
    const decimal = Number(raw.toPrecision(15));
    const delta = Math.abs(decimal - raw);
    const edge =
      delta <= Math.abs(raw) * Number.EPSILON * 2 &&
      delta < ((domain.max - domain.min) / bins) * 1e-10
        ? decimal
        : raw;
    if (edge > edges[edges.length - 1] && edge < domain.max) edges.push(edge);
  }
  edges.push(domain.max);
  return edges;
}

/**
 * Bins with round edges, in the number nearest to `want`. Whole numbers one apart each stand in the
 * middle of a bin. The HTML histogram chooses the same way.
 */
function roundEdges({ min, max }: Domain, want: number, whole: boolean) {
  const ten = Math.floor(Math.log10((max - min) / want));
  const cuts = [-1, 0, 1, 2]
    .flatMap((e) => [1, 2, 2.5, 5].map((m) => Number((m * 10 ** (ten + e)).toPrecision(3))))
    .filter((w) => w > 0 && Number.isFinite(w) && (!whole || Number.isInteger(w)))
    .map((w) => {
      const own = whole && w === 1;
      const first = Math.floor(min / w + 1e-9);
      return {
        w,
        own,
        from: own ? min - 0.5 : first * w,
        count: own ? max - min + 1 : Math.max(1, Math.ceil(max / w - 1e-9) - first),
      };
    });
  const off = (count: number) => Math.abs(Math.log(count / want));
  const best = cuts.reduce<(typeof cuts)[number] | null>(
    (a, b) => (a && off(a.count) <= off(b.count) ? a : b),
    null
  );
  if (!best || !(best.count <= 1024)) return null;
  const edges = Array.from({ length: best.count + 1 }, (_, i) =>
    Number((best.from + i * best.w).toPrecision(12))
  );
  // At the edge of a number's precision neighbours can round together: the caller then bins evenly.
  const rising = edges.every((v, i) => !i || v > edges[i - 1]);
  return rising && edges[0] <= min && edges[edges.length - 1] >= max
    ? { edges, own: best.own }
    : null;
}

function histogram(values: number[], bins?: number): Point[] {
  const domain = extent(values);
  const want = bins ?? Math.ceil(Math.log2(values.length) + 1);
  const span = domain.max - domain.min;
  const round =
    span > 0 && Number.isFinite(span)
      ? roundEdges(domain, want, values.every(Number.isInteger))
      : null;
  // A number of bins that was asked for is kept, whatever edges that takes.
  const exact = round && (bins === undefined || round.edges.length === bins + 1) ? round : null;
  const edges = exact?.edges ?? evenEdges(domain, want);
  const points = edges.slice(1).map((upper, i) => ({
    x: interpolate({ min: edges[i], max: upper }, 0.5),
    y: 0,
    bin: {
      lower: edges[i],
      upper,
      inclusive: i === edges.length - 2,
      ...(exact?.own && { only: edges[i] + 0.5 }),
    },
  }));
  for (const value of values) {
    // The same displayed edges govern counting. Only the final bin includes its upper end.
    let lo = 0;
    let hi = points.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (value < points[mid].bin.upper) hi = mid;
      else lo = mid + 1;
    }
    points[lo].y++;
  }
  return points;
}

export function chartData(kind: ChartKind, component: Component): Point[] {
  const { points, values, bins } = component;
  if (kind === 'Histogram') {
    if (
      !Array.isArray(values) ||
      !values.length ||
      values.length > 10000 ||
      !values.every(Number.isFinite)
    )
      return [];
    if (
      bins !== undefined &&
      (typeof bins !== 'number' || !Number.isInteger(bins) || bins < 1 || bins > 256)
    )
      return [];
    return histogram(values, bins);
  }
  if (!Array.isArray(points) || !points.length || points.length > 10000) return [];
  if (
    !points.every(
      (point) =>
        point &&
        Number.isFinite(point.x) &&
        Number.isFinite(point.y) &&
        (point.label === undefined || typeof point.label === 'string') &&
        (point.series === undefined || typeof point.series === 'string')
    )
  )
    return [];
  return points.map(({ x, y, label, series }) => ({ x, y, label, series }));
}

/**
 * The range an axis shows, or null when the numbers are too far apart for one. Values that differ
 * only past the tenth digit are drawn as one value: no axis can print ticks between them.
 */
export function domainOf(
  core: FigureCore,
  values: Iterable<number>,
  zero = false
): [number, number] | null {
  const { min, max } = extent(values);
  const low = zero ? Math.min(0, min) : min;
  const high = zero ? Math.max(0, max) : max;
  const [from, to] =
    high - low <= Math.max(Math.abs(low), Math.abs(high)) * 1e-10
      ? core.domain([low], zero)
      : core.domain([low, high], zero);
  return Number.isFinite(to - from) && to > from ? [from, to] : null;
}

/** A number in a reading: whole numbers whole, others to three digits, very small ones as a power of ten. */
export function number(core: FigureCore, v: number) {
  const size = Math.abs(v);
  if (v && (size < 1e-3 || size >= 1e12)) {
    const [digits, power] = v.toExponential(2).split('e');
    return `${core.format(Number(digits))} × 10^{${power.replace('+', '').replace('-', '−')}}`;
  }
  return core.format(v, Number.isInteger(v) ? 1 : size >= 100 ? 0.1 : 0);
}

/** The unit an axis title ends in, as it reads after a number: "Time (Hours)" gives "hours". */
export function unitOf(title = '') {
  const unit =
    /\(([^()=]{1,14})\)\s*$/.exec(title)?.[1] ??
    /^(?:%|[^\s\d]+\/\S+|(?:years|months|weeks|days|hours|minutes|seconds)\b)/i.exec(title)?.[0] ??
    '';
  if (/^(n|count|vs .*)$/i.test(unit)) return '';
  return unit.replace(/^[A-Z][a-z]{3,}$/, (word) => word.toLowerCase());
}
/** An axis title without its unit. */
export const headOf = (title = '') => title.replace(/\s*\([^()]*\)\s*$/, '');
/** Whole numbers that read as years are printed plain and never halved. */
export const areYears = (values: number[]) =>
  values.every((v) => Number.isInteger(v) && v >= 1500 && v <= 2200);
export const withUnit = (text: string, unit: string) =>
  !unit ? text : unit === '%' ? text + '%' : `${text} ${unit}`;
/** Words without the marks for raised and lowered text, for a screen reader or a question. */
export const plainText = (text: string) => text.replace(/[_^]\{([^}]*)\}/g, '$1');

/** A mark the pointer and the keys reach, and how it was drawn. */
export interface PlotMark extends Mark {
  /** Its place in the data the view was given. */
  i: number;
  /** Its element on the plot, by `data-m`. */
  id?: number;
  color?: string;
  look?: MarkStyle;
  italic?: boolean;
  /** Text drawn for it beside the plot, such as a gene's name. */
  word?: string;
  /** Its `value` stands on the plot in full, so a readout gives only the rest. */
  printed?: boolean;
}
export type Placement = AxisLayout & {
  clip?: string;
  /** One axis holds names, so there is no closer look at a range. */
  names: boolean;
  /** A look set a log or a reversed axis. */
  warped: boolean;
  xd?: [number, number];
  yd?: [number, number];
};
export type View = { x: [number, number]; y?: [number, number] } | null;
export interface EndName {
  s: number;
  name: string;
  x: number;
  y: number;
  width: number;
  rows?: number;
}
type Attrs = Record<string, string | number | null | undefined>;
type Axes = { x: Axis; y: Axis; right?: number; zero?: boolean };

const f = (n: number) => Math.round(n * 100) / 100;
/** Shapes keep the area of the circle they replace, so a triangle is not a smaller mark than a dot. */
export function shapePath(shape: string | undefined, x: number, y: number, r: number) {
  if (shape === 'square') {
    const h = r * 0.886;
    return `M${f(x - h)} ${f(y - h)}h${f(2 * h)}v${f(2 * h)}h${f(-2 * h)}Z`;
  }
  if (shape === 'diamond') {
    const h = r * 1.253;
    return `M${f(x)} ${f(y - h)}L${f(x + h)} ${f(y)}L${f(x)} ${f(y + h)}L${f(x - h)} ${f(y)}Z`;
  }
  if (shape === 'triangle' || shape === 'triangle-down') {
    const a = r * 2.694;
    const t = a * 0.866;
    const d = shape === 'triangle' ? 1 : -1;
    return `M${f(x)} ${f(y - (d * 2 * t) / 3)}L${f(x + a / 2)} ${f(y + (d * t) / 3)}L${f(x - a / 2)} ${f(y + (d * t) / 3)}Z`;
  }
  if (shape === 'cross') {
    const k = r * 1.2;
    return `M${f(x - k)} ${f(y - k)}L${f(x + k)} ${f(y + k)}M${f(x - k)} ${f(y + k)}L${f(x + k)} ${f(y - k)}`;
  }
  if (shape === 'plus') {
    const k = r * 1.4;
    return `M${f(x - k)} ${f(y)}H${f(x + k)}M${f(x)} ${f(y - k)}V${f(y + k)}`;
  }
  if (shape === 'star') {
    let d = '';
    for (let i = 0; i < 10; i++) {
      const R = i % 2 ? r * 0.62 : r * 1.4;
      const t = (Math.PI * i) / 5 - Math.PI / 2;
      d += (i ? 'L' : 'M') + f(x + R * Math.cos(t)) + ' ' + f(y + R * Math.sin(t));
    }
    return d + 'Z';
  }
  return null;
}

/** How one point is painted: a dot, a shape, hollow, a stroke-only cross, with an edge of its own. */
export function dotAttrs(
  { look }: Figure,
  mark: { color: string; r: number; look?: MarkStyle },
  edge: number
) {
  const st = mark.look ?? {};
  const strokeOnly = st.shape === 'cross' || st.shape === 'plus';
  const out: Attrs =
    st.hollow || strokeOnly
      ? {
          fill: 'none',
          stroke: look.lineOf(mark.color),
          strokeWidth: strokeOnly ? Math.max(2.25, mark.r / 2) : Math.max(1.5, mark.r / 3.6),
          ...(strokeOnly && { strokeLinecap: 'round' }),
        }
      : { ...look.dot(mark.color), strokeWidth: edge };
  if (st.edge) out.stroke = st.edge;
  if (st.opacity != null) out.opacity = st.opacity;
  return out;
}

export const joined = (points: (readonly [number, number])[]) =>
  'M' + points.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join('L');

/** A large or a tiny range is printed in thousands, millions and so on, and the axis title says so. */
function powerOf([from, to]: [number, number]) {
  const most = Math.max(Math.abs(from), Math.abs(to));
  return most >= 1e7 || most < 1e-3 ? Math.floor(Math.log10(most) / 3 + 1e-9) * 3 : 0;
}
const inPower = (title: string | undefined, power: number) => {
  const said = `×10^{${String(power).replace('-', '−')}}`;
  return !title
    ? said
    : title.endsWith(')')
      ? `${title.slice(0, -1)}, ${said})`
      : `${title} (${said})`;
};
const inView = (axis: Axis, range?: [number, number]): Axis =>
  !range || axis.names
    ? axis
    : {
        ...axis,
        domain: range,
        values: axis.values?.filter((v) => v >= range[0] && v <= range[1]),
      };

/**
 * One drawing of a chart, on the rules every figure shares: two axis lines, one text size, marks with
 * a thin edge of their own color, names beside marks and at the ends of lines. It collects React
 * elements; the plot around it adds what a person can do.
 */
export class Pen {
  height: number;
  /** Wider than its place only where words would be too small to read: the plot then scrolls sideways. */
  wide: number;
  nodes: ReactNode[] = [];
  ends: EndName[] = [];
  /** Marks for the canvas, past the number the plot draws one by one. */
  crowd: PlotMark[] | null = null;
  axis: Placement | null = null;
  needs = 0;
  /** What the drawing could not show at this width, in a sentence the plot says under itself and in its description. */
  note = '';
  readonly core: FigureCore;
  readonly style: Figure['style'];
  readonly colors: Figure['look'];
  private last: ReactNode[] = [];
  private ids = 0;

  constructor(
    readonly figure: Figure,
    readonly look: BoundLook,
    readonly id: string,
    readonly width: number,
    height: number,
    readonly size: number,
    readonly view: View,
    /** Names at the ends of lines give way to a key when the look asks for one. */
    readonly namesAtEnds = true
  ) {
    this.height = height;
    this.wide = width;
    this.core = figure.core;
    this.style = figure.style;
    this.colors = figure.look;
  }

  /** Axes that lie over the bars are kept aside until the end. */
  drawn() {
    return [...this.nodes, ...this.last];
  }

  private make(name: string, attrs: Attrs, key: number, ...children: ReactNode[]) {
    return createElement(name, { key, ...attrs }, ...children);
  }
  add(name: string, attrs: Attrs, into: ReactNode[] = this.nodes) {
    into.push(this.make(name, attrs, into.length));
  }
  group(children: ReactNode[], attrs: Attrs = {}) {
    this.nodes.push(createElement('g', { key: this.nodes.length, ...attrs }, children));
  }

  /** Words on the plot, with `_{2}` lowered and `^{2}` raised. */
  /** Adds a sentence to what the plot says it could not show. */
  say(text: string) {
    if (text && !this.note.includes(text)) this.note = [this.note, text].filter(Boolean).join(' ');
  }

  write(text: string, attrs: Attrs, into: ReactNode[] = this.nodes) {
    const size = Number(attrs.fontSize ?? this.size);
    let drop = 0;
    const parts = this.core.parts(text).map((part, k) => {
      const want = part.sub ? part.sub * size * (part.sub > 0 ? 0.22 : 0.36) : 0;
      const move = want - drop;
      drop = want;
      return this.make(
        'tspan',
        { dy: move || undefined, fontSize: part.sub ? size * 0.72 : undefined },
        k,
        part.text
      );
    });
    into.push(
      createElement(
        'text',
        { key: into.length, fill: this.colors.ink, ...attrs, fontSize: size },
        parts
      )
    );
  }

  private lookAxes(spec: Axes) {
    const { look, style } = this;
    const out = { ...spec };
    const log = { x: false, y: false };
    const back = { x: false, y: false };
    for (const k of ['x', 'y'] as const) {
      const ask = look.axis(k);
      if (!ask) continue;
      const axis: Axis = { ...spec[k] };
      if (ask.title !== undefined) axis.title = ask.title || undefined;
      if (axis.domain) {
        const raw = look.range(k);
        const from = ask.min ?? axis.domain[0];
        const to = ask.max ?? axis.domain[1];
        if (ask.log && raw && raw[0] > 0) {
          const lo = Math.log10(ask.min ?? raw[0]);
          const hi = Math.log10(ask.max ?? raw[1]);
          const pad = (hi - lo || 1) * style.axis.pad;
          const [a, b] = [lo - pad, hi + pad];
          // Ticks at 1, 2 and 5 of each power of ten, printed as the values; only the powers when crowded.
          const nice: number[] = [];
          for (let e = Math.floor(a); e <= Math.ceil(b); e++)
            for (const m of [1, 2, 5]) {
              const at = Math.log10(m * 10 ** e);
              if (at >= a - 1e-9 && at <= b + 1e-9) nice.push(at);
            }
          axis.domain = [a, b];
          axis.values =
            nice.length > 7 ? nice.filter((v) => Math.abs(v - Math.round(v)) < 1e-9) : nice;
          log[k] = true;
        } else if (Number.isFinite(to - from) && to - from > Math.abs(to) * 1e-10) {
          axis.domain = [from, to];
          if (ask.min != null || ask.max != null) delete axis.values;
          if (ask.ticks) axis.values = ask.ticks;
        }
      }
      if (ask.reverse) back[k] = true;
      out[k] = axis;
    }
    return { out, log, back };
  }

  /** Two axis lines with ticks, every number and name in the plot's one size, both titles centred. No grid. */
  axes(given: Axes, over = false): Placement {
    const { core, style, colors, look, size, width, height } = this;
    const A = style.axis;
    let spec = given;
    let log = { x: false, y: false };
    let back = { x: false, y: false };
    let tick: MarkStyle | null = null;
    let head: MarkStyle | null = null;
    if (look.on) {
      ({ out: spec, log, back } = this.lookAxes(given));
      tick = look.style('tick', null, { size, color: colors.ink });
      head = look.style('axis', null, { size, color: colors.ink });
      if (head.hidden)
        spec = { ...spec, x: { ...spec.x, title: undefined }, y: { ...spec.y, title: undefined } };
    }
    const warped = log.x || log.y || back.x || back.y;
    if (this.view && !warped)
      spec = { ...spec, x: inView(spec.x, this.view.x), y: inView(spec.y, this.view.y) };
    // Ticks of a large or tiny range are read in its power of ten; positions stay in the data's own numbers.
    const power = { x: 0, y: 0 };
    const shown = { ...spec };
    for (const k of ['x', 'y'] as const) {
      const axis = spec[k];
      if (!axis.domain || log[k] || axis.values?.length === 0) continue;
      const p = (power[k] = powerOf(axis.domain));
      if (p)
        shown[k] = {
          domain: [axis.domain[0] / 10 ** p, axis.domain[1] / 10 ** p],
          title: inPower(axis.title, p),
          values: axis.values?.map((v) => v / 10 ** p),
        };
    }
    const a = core.layout({
      ...shown,
      width,
      height,
      size: look.on ? Math.max(tick!.size!, head!.size!) : size,
    });
    const { plot, line, xTicks, yTicks } = a;
    // Turned names take more room than a row of names; the page grows by it, so the plot keeps its height.
    this.needs = Math.max(this.needs, a.needs, a.grow ? Math.ceil(this.height + a.grow) : 0);
    if (xTicks.note) this.say(xTicks.note);
    const flip = (k: 'x' | 'y', p: number) =>
      back[k] ? (k === 'x' ? plot.left + plot.right : plot.top + plot.bottom) - p : p;
    // `at` places a tick, which is in the axis's own numbers; `x` and `y` place the data's.
    const at = { x: (v: number) => flip('x', a.x(v)), y: (v: number) => flip('y', a.y(v)) };
    const place = (k: 'x' | 'y') => (v: number) =>
      at[k](log[k] ? Math.log10(Math.max(v, 1e-300)) : v / 10 ** power[k]);
    for (const k of ['x', 'y'] as const) {
      const ticks = k === 'x' ? xTicks : yTicks;
      if (log[k])
        ticks.text = ticks.values.map((q) => {
          const v = 10 ** q;
          return core.format(v, 10 ** Math.floor(Math.log10(v) + 1e-9));
        });
    }
    const ink = { stroke: colors.ink, strokeWidth: A.line };
    const nodes: ReactNode[] = [];
    const tickSize = tick?.size ?? size;
    const headSize = head?.size ?? size;
    const tickInk = tick?.color ?? colors.ink;
    const headInk = head?.color ?? colors.ink;
    const pale = { stroke: colors.hairline, strokeWidth: A.zero || 1 };
    if (look.grid === true) {
      if (!spec.y.names)
        for (const q of yTicks.values)
          this.add(
            'line',
            { x1: plot.left, x2: plot.right, y1: at.y(q), y2: at.y(q), ...pale },
            nodes
          );
      if (!spec.x.names)
        for (const q of xTicks.values)
          this.add(
            'line',
            { x1: at.x(q), x2: at.x(q), y1: plot.top, y2: plot.bottom, ...pale },
            nodes
          );
    }
    const x = spec.x.names ? at.x : place('x');
    const y = spec.y.names ? at.y : place('y');
    if (spec.zero && A.zero) {
      const zero = { stroke: colors.ink, strokeOpacity: 0.28, strokeWidth: A.zero };
      if (spec.y.domain && spec.y.domain[0] < 0 && spec.y.domain[1] > 0)
        this.add('line', { x1: plot.left, x2: plot.right, y1: y(0), y2: y(0), ...zero }, nodes);
      if (spec.x.domain && spec.x.domain[0] < 0 && spec.x.domain[1] > 0)
        this.add('line', { x1: x(0), x2: x(0), y1: plot.top, y2: plot.bottom, ...zero }, nodes);
    }
    this.add(
      'path',
      {
        d: `M${plot.left} ${plot.top}V${plot.bottom}H${plot.right}`,
        fill: 'none',
        strokeLinecap: 'square',
        ...ink,
      },
      nodes
    );
    yTicks.values.forEach((v, i) => {
      const to = at.y(v);
      const lines = [yTicks.text[i]].flat();
      this.add('line', { x1: plot.left - A.tick, x2: plot.left, y1: to, y2: to, ...ink }, nodes);
      if (!tick?.hidden)
        lines.forEach((t, k) =>
          this.write(
            t,
            {
              x: plot.left - A.tick - A.tickGap,
              y: to + size * 0.35 + (k - (lines.length - 1) / 2) * line,
              textAnchor: 'end',
              fontSize: tickSize,
              fill: tickInk,
            },
            nodes
          )
        );
    });
    // A turned name ends under its tick: its middle line, not its baseline, meets the tick's line.
    const r = ((xTicks.turn ?? 0) * Math.PI) / 180;
    xTicks.values.forEach((v, i) => {
      const to = at.x(v);
      this.add(
        'line',
        { x1: to, x2: to, y1: plot.bottom, y2: plot.bottom + A.tick, ...ink },
        nodes
      );
      if (!tick?.hidden && xTicks.turn) {
        const tx = f(to + size * 0.35 * Math.sin(r));
        const ty = f(plot.bottom + A.tick + A.tickGap + size * (0.2 + 0.35 * Math.cos(r)));
        const text = [xTicks.text[i]].flat().join(' ');
        if (text)
          this.write(
            text,
            {
              'data-tick': 'x',
              x: tx,
              y: ty,
              textAnchor: 'end',
              transform: `rotate(${-xTicks.turn} ${tx} ${ty})`,
              fontSize: tickSize,
              fill: tickInk,
            },
            nodes
          );
      } else if (!tick?.hidden)
        [xTicks.text[i]].flat().forEach((t, k) =>
          this.write(
            t,
            {
              'data-tick': 'x',
              x: (warped ? undefined : xTicks.at?.[i]) ?? to,
              y:
                plot.bottom +
                A.tick +
                A.tickGap +
                size * 0.78 +
                (k + (xTicks.dodge?.[i] ?? 0)) * line,
              textAnchor: 'middle',
              fontSize: tickSize,
              fill: tickInk,
            },
            nodes
          )
        );
    });
    // A title sits in the middle of its axis, or as near to it as its length allows.
    const middle = (text: string, from: number, to: number, room: number) => {
      const half = core.widthOf(text, size) / 2;
      return Math.max(half, Math.min(room - half, (from + to) / 2));
    };
    a.xTitle.forEach((t, k) =>
      this.write(
        t,
        {
          x: middle(t, plot.left, plot.right, width),
          y: height - size * 0.28 - (a.xTitle.length - 1 - k) * line,
          textAnchor: 'middle',
          fontSize: headSize,
          fill: headInk,
        },
        nodes
      )
    );
    a.yTitle.forEach((t, k) =>
      this.write(
        t,
        {
          // By its numbers, where turned names push the plot in (`inset`), as the HTML figure puts it.
          transform: `translate(${a.inset + size * 0.82 + k * line} ${middle(t, plot.top, plot.bottom, height)}) rotate(-90)`,
          textAnchor: 'middle',
          fontSize: headSize,
          fill: headInk,
        },
        nodes
      )
    );
    let clip: string | undefined;
    if (this.view) {
      const id = this.id + '-in';
      clip = `url(#${id})`;
      this.nodes.push(
        createElement(
          'clipPath',
          { key: 'clip', id },
          createElement('rect', {
            x: plot.left,
            y: plot.top - 4,
            width: plot.right - plot.left + 4,
            height: plot.bottom - plot.top + 4,
          })
        )
      );
    }
    (over ? this.last : this.nodes).push(
      createElement('g', { key: 'axes', 'aria-hidden': true }, nodes)
    );
    this.axis = {
      ...a,
      x,
      y,
      clip,
      warped,
      names: !!(spec.x.names || spec.y.names),
      xd: spec.x.domain,
      yd: spec.y.domain,
    };
    return this.axis;
  }

  /**
   * Ticks with names of their own (years, chromosomes, the values under bars) on one line, every nth
   * where they would touch. `n` is a place in a run, so the ones kept start at round numbers.
   */
  tickNames(items: { x: number; text: string; n?: number }[], thin: 'even' | 'free' = 'even') {
    const { core, size, width, style, colors, look, axis } = this;
    if (!axis) return;
    const { plot } = axis;
    const A = style.axis;
    const st = look.style('tick', null, { size, color: colors.ink });
    const all = items
      .filter((t) => t.x >= plot.left - 1 && t.x <= plot.right + 1)
      .map((t) => {
        const w = core.widthOf(t.text, st.size);
        return { ...t, w, at: Math.max(w / 2, Math.min(width - w / 2, t.x)) };
      });
    type Tick = (typeof all)[number];
    const clear = (t: Tick, was: Tick | undefined, gap: number) =>
      !was || t.at - was.at >= (t.w + was.w) / 2 + size * gap;
    let kept: Tick[] = [];
    if (thin === 'free') {
      for (const t of all) if (clear(t, kept[kept.length - 1], 0.4)) kept.push(t);
    } else
      for (const step of [1, 2, 3, 4, 5, 10, 20, 25, 50, 100, 200, 500, 1000, 2000, 5000, 10000]) {
        const first = Math.max(
          0,
          all.slice(0, step).findIndex((t, j) => (t.n ?? j) % step === 0)
        );
        kept = all.filter((_, j) => j % step === first);
        if (kept.every((t, j) => clear(t, kept[j - 1], 0.6))) break;
      }
    for (const t of kept) {
      this.add('line', {
        x1: t.x,
        x2: t.x,
        y1: plot.bottom,
        y2: plot.bottom + A.tick,
        stroke: colors.ink,
        strokeWidth: A.line,
      });
      if (!st.hidden)
        this.write(t.text, {
          'data-tick': 'x',
          'aria-hidden': 'true',
          x: t.at,
          y: plot.bottom + A.tick + A.tickGap + size * 0.78,
          textAnchor: 'middle',
          fontSize: st.size,
          fill: st.color,
        });
    }
  }

  /** Every mark at once. Past `observationsUpTo` they go to one canvas, so 10,000 stay quick. */
  points(
    given: PlotMark[],
    diameter = this.core.diameter(given.length, this.width),
    type = 'point'
  ) {
    const { look, style } = this;
    let marks = given;
    if (this.view && this.axis) {
      const p = this.axis.plot;
      marks = marks.filter(
        (m) => m.x >= p.left && m.x <= p.right && m.y >= p.top && m.y <= p.bottom
      );
    }
    if (look.on) {
      const rank = (m: PlotMark) =>
        m.look!.order === 'back'
          ? 0
          : m.look!.order === 'front'
            ? 3
            : m.look!.lift || m.look!.ring || m.look!.label
              ? 2
              : 1;
      marks = marks
        .flatMap((m) => {
          const st = look.style(type, m.i, { color: m.color, size: m.r ? m.r * 2 : diameter });
          return st.hidden
            ? []
            : [{ ...m, color: st.color, r: st.size / 2, look: st as MarkStyle }];
        })
        .sort((a, b) => rank(a) - rank(b));
    }
    for (const m of marks) {
      m.r ??= diameter / 2;
      m.id = this.ids++;
    }
    if (marks.length > style.marks.observationsUpTo) {
      this.crowd = marks;
      return marks;
    }
    const edge = style.marks.pointEdge;
    this.group(
      marks.flatMap((m) => {
        const base = { 'data-s': m.s, 'data-m': m.id, key: m.id };
        const r = m.r!;
        const d = shapePath(m.look?.shape, m.x, m.y, r);
        const attrs = dotAttrs(this.figure, { color: m.color!, r, look: m.look }, edge);
        const out = [
          d
            ? createElement('path', { ...base, d, ...attrs })
            : createElement('circle', { ...base, cx: m.x, cy: m.y, r, ...attrs }),
        ];
        // A mark singled out stands clear of its crowd.
        if (m.look?.lift && !m.look.hollow)
          out.unshift(
            createElement('circle', {
              'data-s': m.s,
              key: m.id + 'h',
              cx: m.x,
              cy: m.y,
              r: r + 1.5,
              fill: this.colors.ground,
            })
          );
        if (m.look?.ring)
          out.push(
            createElement('circle', {
              'data-s': m.s,
              key: m.id + 'r',
              cx: m.x,
              cy: m.y,
              r: r + 3.5,
              fill: 'none',
              stroke: m.look.ring,
              strokeWidth: style.marks.ring,
            })
          );
        return out;
      })
    );
    return marks;
  }

  /** A bar between two corners. Its edge is drawn inside it, so its outer side is the value. */
  bar([x0, y0, x1, y1]: number[], color: string, mark: PlotMark) {
    const st = mark.look;
    const e = this.style.marks.areaEdge / 2;
    const [l, r] = [Math.min(x0, x1), Math.max(x0, x1)];
    const [t, b] = [Math.min(y0, y1), Math.max(y0, y1)];
    const body = this.colors.body(st?.color ?? color);
    mark.id = this.ids++;
    this.add('rect', {
      x: f(l + e),
      y: f(t + e),
      width: f(Math.max(0, r - l - 2 * e)),
      height: f(Math.max(0, b - t - 2 * e)),
      fill: st?.hollow ? 'none' : body.fill,
      stroke: st?.edge ?? body.stroke,
      strokeWidth: st?.hollow ? 1.5 : body['stroke-width'],
      opacity: st?.opacity,
      'data-s': mark.s,
      'data-m': mark.id,
    });
    if (st?.ring)
      this.add('rect', {
        x: f(l + 1),
        y: f(t + 1),
        width: f(Math.max(0, r - l - 2)),
        height: f(Math.max(0, b - t - 2)),
        fill: 'none',
        stroke: st.ring,
        strokeWidth: this.style.marks.ring,
        'data-s': mark.s,
      });
  }

  /** A number for an element of the drawing's own, so a reading can find it. */
  nextId() {
    return this.ids++;
  }

  /** A dashed line at a threshold. */
  rule(x1: number, y1: number, x2: number, y2: number): Segment {
    const { rule, ruleDash } = this.style.marks;
    const base = { color: this.colors.ink, width: rule, dash: ruleDash };
    const st = this.look.style('rule', null, base);
    if (!st.hidden)
      this.add('line', {
        x1,
        y1,
        x2,
        y2,
        stroke: st.color,
        strokeWidth: st.width,
        strokeDasharray: st.dash,
        opacity: st.opacity,
      });
    return [
      { x: x1, y: y1 },
      { x: x2, y: y2 },
    ];
  }

  /** The names of lines at their right ends, kept apart. Each is also a button the plot lays over it. */
  endLabels(items: { name: string; s: number; x?: number; y: number; color: string }[]) {
    const { core, look, size, colors, axis } = this;
    if (!this.namesAtEnds || !axis) return;
    const named = items
      .map((item) => ({ ...item, st: look.style('name', item.s, { size, color: colors.ink }) }))
      .filter((item) => item.name && !item.st.hidden);
    const tall = Math.max(size, ...named.map((it) => it.st.size)) * 1.3;
    for (const it of core.spread(named, tall, axis.plot.bottom)) {
      // A name moved off its line's end is led to from that end, wherever the line stops short.
      const moved = Math.abs(it.at - it.y) > 3;
      const from = axis.plot.right;
      const end = Math.min(it.x ?? from, from);
      if (moved)
        this.add('path', {
          'data-s': it.s,
          'data-leader': '',
          d: `M${f(end + 3)} ${f(it.y)}L${from + 13} ${f(it.at)}`,
          stroke: colors.lineOf(it.color),
          strokeWidth: 1.25,
          fill: 'none',
        });
      const x = from + (moved ? 16 : 8);
      this.write(it.name, {
        x,
        y: it.at + size * 0.35,
        fontSize: it.st.size,
        fill: it.st.color,
        'data-s': it.s,
      });
      const width = core.widthOf(it.name, it.st.size);
      this.ends.push({ s: it.s, name: it.name, x, y: it.at, width });
    }
  }

  /**
   * The names for the ends of lines, each cut to its share of the width at its own size, and the room they
   * take beside the plot. A drawing that does not name its lines there (`on`) keeps them whole.
   */
  endNames(names: string[], on: boolean) {
    const { core, look, size, colors, width } = this;
    if (!on) return { printed: names, right: 0 };
    let wide = 0;
    const printed = names.map((name, s) => {
      const st: MarkStyle & { size: number } = look.style('name', s, { size, color: colors.ink });
      if (st.hidden || st.label === false || look.labels === 'none') return '';
      const text = typeof st.label === 'string' ? st.label : name;
      let t = text;
      while (t && core.widthOf(t === text ? t : t + '…', st.size) > width * 0.4) t = t.slice(0, -1);
      if (t !== text) t = t.trimEnd() + '…';
      wide = Math.max(wide, core.widthOf(t, st.size));
      return t;
    });
    return { printed, right: 16 + wide };
  }

  /** A line that stops early is named where it stops, beside any other line; the rest at the right edge. */
  nameEnds(
    last: { name: string; s: number; x: number; y: number; color: string }[],
    lines: (readonly [number, number])[][],
    dots: PlotMark[] = []
  ) {
    const { axis } = this;
    if (!this.namesAtEnds || !axis || !last.length) return;
    const { plot } = axis;
    const far = Math.max(...last.map((m) => m.x));
    const early = last.filter((m) => m.x < far - 24 && m.x >= plot.left && m.x <= plot.right);
    const near = new Set<number | undefined>();
    if (early.length) {
      const rules = lines.flatMap((line) =>
        line.slice(1).map(
          ([x, y], j): Segment => [
            { x: line[j][0], y: line[j][1] },
            { x, y },
          ]
        )
      );
      const picks = early.map((m): PlotMark => ({ ...m, r: 4, i: m.s, word: m.name }));
      for (const { mark, box, lines: text } of this.nameMarks(picks, dots, {
        plot,
        rules,
        of: 's',
      })) {
        const { s = 0, word } = mark as PlotMark;
        near.add(s);
        const tall = this.size * this.style.type.lineHeight;
        const y = box[1] + tall / 2;
        this.ends.push({ s, name: word!, x: box[0], y, width: box[2] - box[0], rows: text.length });
      }
    }
    this.endLabels(last.filter((m) => !near.has(m.s)));
  }

  /**
   * Names beside a few marks, never on another mark, a threshold, a link or each other. With a look each
   * name has its own size and color, so each is placed at its own size. `of` is where a mark keeps the
   * place of its name in the data: its own (`i`), or its line's (`s`).
   */
  nameMarks(
    given: PlotMark[],
    marks: PlotMark[],
    {
      italic,
      rules = [],
      plot,
      of = 'i',
    }: { italic?: boolean; rules?: Segment[]; plot: Plot; of?: 'i' | 's' }
  ): Placed[] {
    const { core, look, colors, width } = this;
    type Named = PlotMark & { name: string };
    type Told = MarkStyle & { size: number; color: string };
    // One object per mark, in the names asked for and in what they keep clear of, so a mark is never its own obstacle.
    const twins = new Map<PlotMark, Named>();
    const named = (m: PlotMark, name = m.word ?? m.value ?? '') => {
      if (!twins.has(m)) twins.set(m, { ...m, name });
      return twins.get(m)!;
    };
    const own: Named[] = [];
    let picks = given;
    const n = look.labels;
    const base = this.style.marks.namesUpTo;
    const counts: Record<string, number> = {
      none: 0,
      fewer: Math.ceil(base / 2),
      more: base * 2,
      all: 200,
    };
    const most = look.on ? (typeof n === 'number' ? n : (counts[n] ?? base)) : base;
    const told = new Map<Named, Told>();
    const styleOf = (m: Named) => {
      if (!told.has(m))
        told.set(m, look.style('name', m[of] ?? null, { size: this.size, color: colors.ink }));
      return told.get(m)!;
    };
    if (look.on) {
      const says = (m: PlotMark) => m.look?.label === true || typeof m.look?.label === 'string';
      for (const m of marks.filter(says))
        own.push(named(m, typeof m.look!.label === 'string' ? m.look!.label : undefined));
      picks = given.filter((m) => m.look?.label !== false && !says(m));
    }
    const free = picks.map((m) => named(m)).filter((m) => m.name && !styleOf(m).hidden);
    const others = marks.map((m) => twins.get(m) ?? m);
    const put = (p: Placed, { size, color }: Told, halo: boolean) => {
      const m = p.mark as Named;
      p.lines.forEach((line, k) =>
        this.write(line, {
          'data-s': m.s,
          'data-m': m.id,
          x: f(p.x),
          y: f(p.y + k * size * this.style.type.lineHeight),
          textAnchor: p.anchor,
          fontSize: size,
          fontStyle: italic ? 'italic' : undefined,
          fill: color,
          ...(halo && {
            stroke: colors.ground,
            strokeWidth: 3,
            strokeLinejoin: 'round',
            paintOrder: 'stroke',
          }),
        })
      );
    };
    const boxes: Placed['box'][] = [];
    const out: Placed[] = [];
    const place = (m: Named, halo = false) => {
      const st = styleOf(m);
      const clear = halo ? [] : others;
      const avoid = { ...(!halo && { lines: rules }), width, boxes, most: 1 };
      const [at] = core.placeNames([m], clear, st.size, plot, avoid);
      if (!at) return false;
      boxes.push(at.box);
      out.push(at);
      put(at, st, halo);
      return true;
    };
    for (const m of own) if (!place(m)) place(m, true);
    // The few names a rule singled out come first, so that the change is seen.
    const few = look.on ? look.singled?.('name') : undefined;
    const rank = (m: Named) => (few?.has(m[of] ?? -1) ? 0 : 1);
    let left = most;
    for (const m of free.sort((p, q) => rank(p) - rank(q))) {
      if (left <= 0) break;
      if (place(m)) left--;
    }
    return out;
  }
}
