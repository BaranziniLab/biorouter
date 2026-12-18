import {
  Fragment,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type MouseEvent,
  type ReactNode,
} from 'react';
import type {
  Box,
  FigureCore,
} from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import type { Component, ScientificProps } from '../protocol';
import { FigureHostContext, inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import type { Figure } from './figureStyle';
import { colorName, useLook, type BoundLook, type KeyEntry, type MarkStyle } from './useLook';
import {
  areYears,
  chartData,
  domainOf,
  dotAttrs,
  extent,
  headOf,
  joined,
  number,
  Pen,
  plainText,
  shapePath,
  unitOf,
  withUnit,
  type ChartKind,
  type PlotMark,
  type Point,
  type View,
} from './chartGeometry';
import { revealPlotPoint } from './PlotZoom';
import './Charts.css';

/**
 * The component as it was when its content last changed: a streamed answer hands over a new object each
 * time. A property that is as it was stays the same value, so a threshold that moves moves no points.
 */
export function useSame(given: Component): Component {
  const [last, setLast] = useState({ given, same: given });
  if (last.given === given) return last.same;
  const alike = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);
  const names = Object.keys(given);
  const kept = names.filter((name) => alike(last.same[name], given[name]));
  const same =
    kept.length === names.length && names.length === Object.keys(last.same).length
      ? last.same
      : { ...given, ...Object.fromEntries(kept.map((name) => [name, last.same[name]])) };
  setLast({ given, same });
  return same;
}

/** What a control beside a figure moves. Everything else makes it another figure. */
const MOVED = new Set([
  'foldChangeThreshold',
  'pThreshold',
  'threshold',
  'bins',
  'top',
  'highlight',
]);
const isSameFigure = (a: Component, b: Component) =>
  a === b ||
  [...new Set([...Object.keys(a), ...Object.keys(b)])].every(
    (name) => MOVED.has(name) || a[name] === b[name]
  );

/** The figure as it was first drawn: its axes stand still while a control moves what is on them. */
export function useFirst(component: Component): Component {
  const [first, setFirst] = useState(component);
  if (isSameFigure(first, component)) return first;
  setFirst(component);
  return component;
}

/** `_{2}` as lowered text and `^{2}` as raised text. */
export function Rich({ core, children }: { core: FigureCore; children: string }) {
  return core
    .parts(children)
    .map(({ text, sub }, k) =>
      sub === 1 ? (
        <sub key={k}>{text}</sub>
      ) : sub === -1 ? (
        <sup key={k}>{text}</sup>
      ) : (
        <Fragment key={k}>{text}</Fragment>
      )
    );
}

type Cell = string | number | null;
export interface Sheet {
  columns: string[];
  /** `i` is the mark a row belongs to; its name then shows it on the plot. */
  rows: { i?: number; cells: Cell[] }[];
  /** Said above the rows, such as what was left out. */
  note?: string;
  /** Which column holds the names. */
  named?: number;
}
const SHOWN_ROWS = 500;
const byCell = (a: Cell, b: Cell) =>
  typeof a === 'number' && typeof b === 'number'
    ? a - b
    : a === null || b === null
      ? Number(a === null) - Number(b === null)
      : String(a).localeCompare(String(b), undefined, { numeric: true });

function DataSheet({
  sheet,
  core,
  label,
  height,
  pick,
  close,
}: {
  sheet: Sheet;
  core: FigureCore;
  label: string;
  height: number;
  pick: (i: number) => void;
  close: () => void;
}) {
  const [find, setFind] = useState('');
  const [sort, setSort] = useState<{ column: number; down: boolean } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState(false);
  const { columns, rows, named = 0, note } = sheet;
  useEffect(() => box.current?.focus({ preventScroll: true }), []);
  const found = useMemo(() => {
    const word = find.trim().toLowerCase();
    const kept = word
      ? rows.filter((r) =>
          r.cells.some((c) => typeof c === 'string' && c.toLowerCase().includes(word))
        )
      : rows;
    if (!sort) return kept;
    const { column, down } = sort;
    return [...kept].sort((a, b) => byCell(a.cells[column], b.cells[column]) * (down ? -1 : 1));
  }, [rows, find, sort]);
  const shown = found.slice(0, SHOWN_ROWS);
  // One number of decimals for a column, so its points line up. Very small numbers are written as powers.
  const digits = useMemo(
    () =>
      columns.map((_, c) => {
        const values = rows.map((r) => r.cells[c]);
        if (!values.every((v) => v === null || typeof v === 'number')) return null;
        const tiny = values.some((v) => v && Math.abs(v as number) < 1e-3);
        return tiny ? -1 : core.places((values as (number | null)[]).slice(0, SHOWN_ROWS));
      }),
    [columns, rows, core]
  );
  const print = (v: Cell, c: number) =>
    typeof v !== 'number'
      ? (v ?? '')
      : digits[c] === null || digits[c]! < 0
        ? number(core, v)
        : core.format(v, 10 ** -digits[c]!);
  const measure = useCallback(() => {
    const at = box.current;
    if (at) setMore(at.scrollTop + at.clientHeight < at.scrollHeight - 2);
  }, []);
  useLayoutEffect(measure, [measure, shown]);
  return (
    <div
      ref={box}
      className="br-figure__sheet"
      role="region"
      aria-label={'Data of ' + label}
      tabIndex={0}
      data-more={more || undefined}
      style={{ height }}
      onScroll={measure}
      onKeyDown={(event) => {
        if (event.key !== 'Escape') return;
        event.preventDefault();
        event.stopPropagation();
        close();
      }}
    >
      {rows.length > 20 && (
        <input
          type="search"
          className="br-figure__find"
          value={find}
          placeholder="Find a label"
          aria-label="Find a label"
          onChange={(event) => setFind(event.target.value)}
        />
      )}
      {note && (
        <p>
          <Rich core={core}>{note}</Rich>
        </p>
      )}
      <table>
        <thead>
          <tr>
            {columns.map((name, c) => {
              const on = sort?.column === c;
              return (
                <th
                  key={c}
                  scope="col"
                  data-number={digits[c] !== null || undefined}
                  data-short={name.length < 15 || undefined}
                  aria-sort={on ? (sort.down ? 'descending' : 'ascending') : undefined}
                >
                  {name && (
                    <button
                      type="button"
                      onClick={() =>
                        setSort({ column: c, down: on ? !sort.down : digits[c] !== null })
                      }
                    >
                      <Rich core={core}>{name}</Rich>
                      {on && <span aria-hidden="true">{sort.down ? ' ↓' : ' ↑'}</span>}
                    </button>
                  )}
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody>
          {shown.map(({ i, cells }, r) => (
            <tr key={r}>
              {cells.map((v, c) => {
                const text = <Rich core={core}>{print(v, c)}</Rich>;
                return (
                  <td key={c} data-number={digits[c] !== null || undefined}>
                    {c === named && i !== undefined && v !== '' && v !== null ? (
                      <button type="button" onClick={() => pick(i)} title="Show on the plot">
                        {text}
                      </button>
                    ) : (
                      text
                    )}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
      {!found.length && <p>Nothing matches “{find.trim()}”.</p>}
      {found.length > SHOWN_ROWS && (
        <p>
          First {SHOWN_ROWS} of {core.format(found.length, 1)} rows.
        </p>
      )}
    </div>
  );
}

const tabbed = ({ columns, rows }: Sheet) =>
  [columns, ...rows.map((r) => r.cells)]
    .map((row) => row.map((v) => plainText(String(v ?? '')).replace(/[\t\n]/g, ' ')).join('\t'))
    .join('\n');

function KeyMark({ entry, figure }: { entry: KeyEntry; figure: Figure }) {
  const { look, style } = figure;
  const { color, mark, dash, opacity, shape, hollow } = entry;
  const line = { stroke: look.lineOf(color), opacity };
  const d = shapePath(shape, 7, 7, 5);
  const dot = dotAttrs(figure, { color, r: 5, look: entry as MarkStyle }, style.marks.pointEdge);
  const body = look.body(color);
  return (
    <svg width={14} height={14} aria-hidden="true">
      {mark === 'bar' ? (
        <rect
          x={0.5}
          y={0.5}
          width={13}
          height={13}
          fill={hollow ? 'none' : body.fill}
          stroke={hollow ? line.stroke : body.stroke}
          strokeWidth={hollow ? 1.5 : body['stroke-width']}
          opacity={opacity}
        />
      ) : mark === 'line' ? (
        <line x2={14} y1={7} y2={7} {...line} strokeWidth={2.75} strokeDasharray={dash} />
      ) : d ? (
        <path d={d} {...dot} />
      ) : (
        <circle cx={7} cy={7} r={5} {...dot} />
      )}
    </svg>
  );
}

/** At most this many characters go along with a question. */
const DRAFT_LIMIT = 1800;

export interface PlotProps {
  /** The view this plot draws; a new one starts afresh. */
  component: Component;
  label: string;
  figure: Figure;
  look: BoundLook;
  draw: (pen: Pen) => PlotMark[];
  /** What a question about one mark carries. */
  about: (mark: PlotMark) => Record<string, unknown>;
  sheet: () => Sheet;
  keys?: KeyEntry[];
  /** The drawing names its series at the ends of its lines; `keys` is for a look that asks for a key. */
  direct?: boolean;
  /** Dragging picks a stretch (`x`) or a patch (`xy`). */
  select?: 'x' | 'xy';
  /** Every series is read at the time under the pointer. */
  cursor?: boolean;
  /** Pointing at a mark quiets the other series. */
  soften?: boolean;
  order?: (a: PlotMark, b: PlotMark) => number;
  /** Cells in a row, for a grid where the up and down arrows move by one. */
  columns?: number;
  height?: (width: number, size: number) => number;
  /** A plot looked at closer by its frame (the panel's zoom) instead of by its axes. */
  wrap?: (plot: ReactNode) => ReactNode;
  readOnly: boolean;
  ask: ScientificProps['ask'];
}

interface Range {
  marks: PlotMark[];
  box: Box;
  inside: PlotMark[];
  done: boolean;
  anchor?: number;
  edge?: number;
}
const NONE: ReadonlySet<number> = new Set();
const NO_MARKS: PlotMark[] = [];
/** Words a readout may not cut: names beside marks, and the heads of a grid. */
const PRINTED = 'text[data-s], text[data-head]';
const key = (m: PlotMark) => (m.s == null ? null : m.s);
const boxOf = (node: Element) =>
  'getBBox' in node ? (node as SVGGraphicsElement).getBBox() : { x: 0, y: 0, width: 0, height: 0 };

/**
 * A chart and what a person can do with it: point to read a mark, click to hold it, Escape to let go,
 * drag to pick a range, press a name to bring its series forward. Nothing here takes room on the
 * page, so nothing moves when it appears. The HTML figures follow the same rules (figure.js).
 */
export function FigurePlot(props: PlotProps) {
  const { component, label, figure, look, draw, about, sheet, direct, select, cursor } = props;
  const { soften = true, order, columns, height, readOnly, ask, wrap } = props;
  const { core, style, look: L, scale } = figure;
  const D = style.dim;
  const hit = style.marks.hit / 2 + 2;
  const id = useId();
  const host = useContext(FigureHostContext);
  const itemMenu = useItemMenu();

  const root = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const svg = useRef<SVGSVGElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const read = useRef<HTMLDivElement>(null);
  const foot = useRef<HTMLDivElement>(null);
  const names = useRef(new Map<number, HTMLButtonElement>());
  const from = useRef<{ at: [number, number]; moved?: boolean } | null>(null);
  const rest = useRef<ReturnType<typeof setTimeout>>(undefined);

  const [room, setRoom] = useState({ outer: 0, width: 0 });
  const [view, setView] = useState<View>(null);
  const [kept, setKept] = useState(NONE);
  const [over, setOver] = useState<number | null>(null);
  /** The series beside the pointer; it belongs to the drawing it was read on. */
  const [beside, setNear] = useState<{ s: number; soft: boolean; marks: PlotMark[] } | null>(null);
  const [reading, setReading] = useState<{ marks: PlotMark[]; at: number; held: boolean } | null>(
    null
  );
  const [picked, setPicked] = useState<Range | null>(null);
  const [tabStop, setTabStop] = useState(0);
  const [table, setTable] = useState<{ height: number } | null>(null);
  /** The mark a row of the table asked for, held once the plot is back. */
  const [wanted, setWanted] = useState<number | null>(null);
  const [long, setLong] = useState(false);
  const [told, setTold] = useState('');

  // Other data: nothing held, chosen or zoomed in the old view applies to it. A control that moves
  // the figure leaves the closer look and the table, and the series while they are the same ones.
  const groups = props.keys?.map((entry) => entry.group ?? entry.name).join('\0');
  const [shown, setShown] = useState({ component, groups });
  if (shown.component !== component || shown.groups !== groups) {
    setShown({ component, groups });
    if (shown.groups !== groups) {
      setKept(NONE);
      setOver(null);
      setTabStop(0);
    }
  }
  if (!isSameFigure(shown.component, component)) {
    setView(null);
    setKept(NONE);
    setOver(null);
    setNear(null);
    setReading(null);
    setPicked(null);
    setTable(null);
    setTabStop(0);
    setTold('');
  }

  useLayoutEffect(() => {
    const measure = () => {
      // Hidden behind the table, the plot keeps the width it had. A test page without layout gets a usual one.
      const outer = root.current?.clientWidth || 640;
      const width = Math.floor(box.current?.clientWidth || 0);
      setRoom((was) => {
        const next = { outer, width: width || was.width || 640 };
        return next.outer === was.outer && next.width === was.width ? was : next;
      });
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    if (root.current) observer.observe(root.current);
    if (box.current) observer.observe(box.current);
    return () => observer.disconnect();
  }, [table, look]);

  // The key, and where the look wants the names of the series.
  const spot = look.on ? look.legend : 'auto';
  const asksKey = ['top', 'bottom', 'right'].includes(spot);
  const ended = !direct || (!asksKey && spot !== 'none');
  const keys = useMemo(() => {
    const all = props.keys ?? [];
    if (spot === 'none' || (direct && !asksKey)) return [];
    return (look.on ? look.key(all) : all) ?? [];
  }, [props.keys, spot, direct, asksKey, look]);
  const keyless = look.on && !keys.length && !!props.keys?.length;

  const { width } = room;
  const drawing = useMemo(() => {
    if (!width) return null;
    const round = (n: number) => Math.round(n * 100) / 100;
    const plain = round(core.textSize(width) * scale);
    const size = look.on ? round(look.text(plain)) : plain;
    const own = Math.round(height ? height(width, size) : core.height(width));
    const natural = look.on ? Math.round(look.height(width, own)) : own;
    const fill = (tall: number) => {
      const pen = new Pen(figure, look, id, width, tall, size, view, ended);
      return { pen, marks: draw(pen) };
    };
    let made = fill(natural);
    // Names down the side need their own height each.
    const { needs } = made.pen;
    if (needs > made.pen.height) made = fill(look.on ? Math.min(needs, 2400) : needs);
    const { pen, marks } = made;
    const ranked = marks.map((_, i) => i);
    if (pen.axis && !pen.axis.names) {
      const by = order ?? ((a: PlotMark, b: PlotMark) => a.x - b.x);
      ranked.sort((i, j) => by(marks[i], marks[j]));
    }
    return { pen, marks, ranked, size, height: pen.height, axis: pen.axis, nodes: pen.drawn() };
  }, [width, core, scale, height, look, figure, id, view, ended, draw, order]);

  // Nearly always the width there is. Only a diagram whose words would be too small is wider, and scrolls.
  const wide = drawing?.pen.wide ?? width;
  const marks = drawing?.marks ?? NO_MARKS;
  const at = reading?.marks === marks ? reading.at : -1;
  const held = at >= 0 && !!reading?.held;
  const mark = marks[at];
  const near = beside?.marks === marks ? beside : null;
  const range = picked?.marks === marks ? picked : null;
  const plot = useMemo(
    () => drawing?.axis?.plot ?? { left: 0, top: 0, right: wide, bottom: drawing?.height ?? 0 },
    [drawing, wide]
  );
  const ends = useMemo(
    () =>
      drawing && drawing.pen.ends.length > 1 ? [...drawing.pen.ends].sort((a, b) => a.y - b.y) : [],
    [drawing]
  );
  const series = keys.length > 1 ? keys.map((_, i) => i) : ends.map((e) => e.s);
  const free = useCallback((m: PlotMark) => !kept.size || m.s == null || kept.has(m.s), [kept]);
  const can = !!(select && drawing?.axis && !drawing.axis.names);

  // Which series stay in full ink. What is held stays; what is pointed at joins it while it is pointed at.
  const lit = useMemo(() => {
    const s = new Set(kept);
    if (over !== null) s.add(over);
    if (near && !s.size) s.add(near.s);
    return s;
  }, [kept, over, near]);
  const chosen = range && !cursor ? range.inside : null;
  const dimmed = !!chosen || lit.size > 0;
  const soft = !!near?.soft && dimmed && !chosen && over === null && !kept.size;

  useLayoutEffect(() => {
    const at = svg.current;
    if (!at) return;
    const ids = chosen && new Set(chosen.map((m) => String(m.id)));
    for (const node of at.querySelectorAll<SVGElement>('[data-s]'))
      node.toggleAttribute(
        'data-on',
        ids ? ids.has(node.dataset.m ?? '') : lit.has(Number(node.dataset.s))
      );
  }, [drawing, lit, chosen]);

  // A crowd is painted at once; faded marks are drawn in full and then thinned as one layer.
  useLayoutEffect(() => {
    const crowd = drawing?.pen.crowd;
    const k = canvas.current?.getContext?.('2d');
    if (!crowd || !k || !drawing) return;
    const ratio = Math.min(3, window.devicePixelRatio || 1);
    const [w, h] = [width, drawing.height];
    k.canvas.width = w * ratio;
    k.canvas.height = h * ratio;
    k.setTransform(ratio, 0, 0, ratio, 0, 0);
    const edge = style.marks.pointEdge;
    const paint = (m: PlotMark) => {
      const r = m.r!;
      const a = dotAttrs(figure, { color: m.color!, r, look: m.look }, edge);
      const d = shapePath(m.look?.shape, m.x, m.y, r);
      const path = d ? new Path2D(d) : new Path2D();
      if (!d) path.arc(m.x, m.y, r, 0, 7);
      const alpha = k.globalAlpha;
      k.globalAlpha = alpha * Number(a.opacity ?? 1);
      k.lineWidth = Number(a.strokeWidth);
      if (a.fill !== 'none') {
        k.fillStyle = String(a.fill);
        k.fill(path);
      }
      k.strokeStyle = String(a.stroke);
      k.stroke(path);
      if (m.look?.ring) {
        k.beginPath();
        k.arc(m.x, m.y, r + 3.5, 0, 7);
        k.lineWidth = style.marks.ring;
        k.strokeStyle = m.look.ring;
        k.stroke();
      }
      k.globalAlpha = alpha;
    };
    const inside = chosen && new Set(chosen);
    const keep = (m: PlotMark) => !dimmed || (inside ? inside.has(m) : m.s != null && lit.has(m.s));
    if (dimmed) {
      for (const m of crowd) if (!keep(m)) paint(m);
      k.globalCompositeOperation = 'destination-in';
      k.globalAlpha = soft ? D.soft : D.fade;
      k.fillRect(0, 0, w, h);
      k.globalCompositeOperation = 'source-over';
      k.globalAlpha = 1;
    }
    for (const m of crowd) if (keep(m)) paint(m);
  }, [drawing, width, figure, style, chosen, dimmed, lit, soft, D]);

  // What a label standing there would hide: other marks, the lines between them, names printed on the plot.
  const words = useMemo(() => ({ of: drawing, boxes: null as null | DOMRect[] }), [drawing]);
  const hides = (own?: PlotMark) => {
    words.boxes ??= svg.current
      ? [...svg.current.querySelectorAll(PRINTED)].map((t) => boxOf(t) as DOMRect)
      : [];
    const printed = words.boxes;
    return (x: number, y: number, w: number, h: number) => {
      const touches = (a: number, b: number, r: number) =>
        a > x - r && a < x + w + r && b > y - r && b < y + h + r;
      let n = 0;
      marks.forEach((m, i) => {
        if (m !== own && !m.box && touches(m.x, m.y, (m.r ?? 2) + 3)) n++;
        const next = cursor && marks[i + 1];
        if (next && next.s === m.s)
          for (let k = 1; k < 8; k++)
            if (touches(m.x + ((next.x - m.x) * k) / 8, m.y + ((next.y - m.y) * k) / 8, 2))
              n += 0.5;
        if (m.box && m !== own)
          n +=
            (Math.max(0, Math.min(x + w, m.box[2]) - Math.max(x, m.box[0])) *
              Math.max(0, Math.min(y + h, m.box[3]) - Math.max(y, m.box[1]))) /
            120;
      });
      for (const t of printed)
        if (t.x < x + w && t.x + t.width > x && t.y < y + h && t.y + t.height > y) n += 2;
      return n;
    };
  };
  const put = (
    node: HTMLElement,
    b: Box,
    own?: PlotMark,
    kind?: 'up' | 'along' | 'cell',
    inside?: boolean
  ) => {
    const spot = core.placeLabel(node.offsetWidth, node.offsetHeight, b, {
      plot,
      width: wide,
      size: drawing!.size,
      hides: hides(own),
      kind,
      inside,
    });
    node.style.left = spot[0] + 'px';
    node.style.top = spot[1] + 'px';
    return spot;
  };

  // Every series' value at the time being read, beside its own line.
  const here = useMemo(
    () =>
      cursor && mark
        ? marks.filter((m) => Math.abs(m.x - mark.x) < 0.5 && free(m))
        : ([] as PlotMark[]),
    [cursor, mark, marks, free]
  );

  useLayoutEffect(() => {
    const page = svg.current;
    if (!page || !drawing) return;
    const covered = page.querySelectorAll('[data-under], [data-read]');
    covered.forEach((n) => {
      n.removeAttribute('data-under');
      n.removeAttribute('data-read');
    });
    const label = read.current;
    if (label) {
      label.style.color = '';
      label.removeAttribute('data-inbar');
    }
    const { axis, size } = drawing;
    // A printed name the label would cut is hidden whole while it shows.
    const clear = (node: HTMLElement) => {
      const [l, t] = [node.offsetLeft - 4, node.offsetTop - 4];
      const [r, u] = [l + node.offsetWidth + 8, t + node.offsetHeight + 8];
      for (const n of page.querySelectorAll(PRINTED)) {
        const q = boxOf(n);
        if (q.x < r && q.x + q.width > l && q.y < u && q.y + q.height > t)
          n.setAttribute('data-under', '');
      }
    };
    if (range) {
      if (!range.done || !label) return;
      put(label, range.box, undefined, undefined, select === 'x');
      return clear(label);
    }
    if (!mark) return;
    if (cursor && axis) {
      const left = mark.x > axis.plot.left + (axis.plot.right - axis.plot.left) * 0.8;
      const low = foot.current;
      if (low) {
        const x = Math.min(width - low.offsetWidth, Math.max(0, mark.x - low.offsetWidth / 2));
        low.style.left = x + 'px';
        // A tick the foot would half hide is hidden whole.
        for (const t of page.querySelectorAll('text[data-tick="x"]')) {
          const b = boxOf(t);
          t.toggleAttribute('data-under', b.x < x + low.offsetWidth + 4 && b.x + b.width > x - 4);
        }
      }
      const values = [...(box.current?.querySelectorAll<HTMLElement>('[data-value]') ?? [])];
      const spread = core.spread(
        here.map((m, k) => ({ y: m.y, node: values[k], x: m.x })),
        size * 1.28,
        axis.plot.bottom - size * 0.6
      );
      const taken: Box[] = [];
      for (const { at: y, node, x } of spread) {
        if (!node) continue;
        const [w, h] = [node.offsetWidth, node.offsetHeight];
        const l = left ? x - 10 - w : x + 10;
        node.style.left = l + 'px';
        node.style.top = y - h / 2 + 'px';
        taken.push([l, y - h / 2, l + w, y + h / 2]);
      }
      // A name at a line's end that a value would half cover is hidden whole while the values show.
      for (const t of page.querySelectorAll('text[data-s]')) {
        const b = boxOf(t);
        if (
          taken.some(
            (r) => r[0] < b.x + b.width + 3 && r[2] > b.x - 3 && r[1] < b.y + b.height && r[3] > b.y
          )
        )
          t.setAttribute('data-under', '');
      }
      if (label) {
        label.style.left = (left ? mark.x - 12 - label.offsetWidth : mark.x + 12) + 'px';
        label.style.top = axis.plot.bottom - label.offsetHeight - 6 + 'px';
      }
      return;
    }
    if (!label) return;
    const own = mark.id == null ? null : page.querySelector(`[data-m="${mark.id}"]`);
    if (mark.box) own?.setAttribute('data-read', '');
    const b = mark.box;
    const e = (mark.r ?? 0) + 5;
    // A bar is read above or beside its end; a cell just above or below it.
    const kind = !b
      ? undefined
      : !axis
        ? 'cell'
        : axis.yTicks.text.some(Array.isArray)
          ? 'along'
          : 'up';
    const around: Box = b ?? [mark.x - e, mark.y - e, mark.x + e, mark.y + e];
    const spot = put(label, around, mark, kind);
    // A bar with no free place beside it shows its value inside its own end, in the ink that reads on its fill.
    if (b && (kind === 'up' || kind === 'along') && (spot.far || spot.hidden > 0.5) && !held) {
      label.setAttribute('data-inbar', '');
      const [w, h] = [label.offsetWidth, label.offsetHeight];
      const fits =
        kind === 'along'
          ? b[2] - b[0] >= w + 10 && b[3] - b[1] >= h - 3
          : b[3] - b[1] >= h + 10 && b[2] - b[0] >= w + 4;
      if (fits) {
        label.style.color = L.inkOn(own?.getAttribute('fill') ?? L.series[0]);
        label.style.left =
          Math.round(kind === 'along' ? b[2] - w - 5 : (b[0] + b[2] - w) / 2) + 'px';
        label.style.top = Math.round(kind === 'along' ? (b[1] + b[3] - h) / 2 : b[1] + 5) + 'px';
      } else {
        label.removeAttribute('data-inbar');
        put(label, b, mark, kind);
      }
    }
    clear(label);
  });

  useEffect(() => () => clearTimeout(rest.current), []);

  const show = (i: number, { hold = false, still = false } = {}) => {
    setLong(false);
    setReading(i < 0 ? null : { marks, at: i, held: hold });
    if (!still) {
      clearTimeout(rest.current);
      if (i < 0 || !cursor) setNear(null);
    }
  };
  const drop = () => {
    setPicked(null);
    setTold('');
    setLong(false);
  };
  const reset = useCallback(() => setView(null), []);

  const rangeName = (inside: PlotMark[]) => {
    if (!cursor) return core.rangeWords(inside, false);
    const times = [...inside].sort((a, b) => a.x - b.x);
    const [first, last] = [times[0].at!, times[times.length - 1].at!];
    // "8 hours to 24 hours" says the unit once.
    const numbers = first.match(/^([−\d.,]+)( .+|%)$/);
    return first === last
      ? first
      : numbers && last.endsWith(numbers[2])
        ? `${numbers[1]} to ${last}`
        : `${first} to ${last.replace(/^Year /, '')}`;
  };
  const span = (
    b: number[],
    done: boolean,
    speak = false,
    grow?: { anchor: number; edge: number }
  ) => {
    const x0 = Math.max(plot.left, Math.min(b[0], b[2]));
    const x1 = Math.min(plot.right, Math.max(b[0], b[2]));
    const y0 = select === 'x' ? plot.top : Math.max(plot.top, Math.min(b[1], b[3]));
    const y1 = select === 'x' ? plot.bottom : Math.min(plot.bottom, Math.max(b[1], b[3]));
    const inside = core.within(
      marks,
      [x0, y0, x1, y1],
      free as (m: object) => boolean
    ) as PlotMark[];
    setReading(null);
    setNear(null);
    setLong(false);
    if (done && !inside.length) return drop();
    setPicked({ marks, box: [x0, y0, x1, y1], inside, done, ...grow });
    if (speak) setTold(rangeName(inside));
  };
  const inAxes = (b: Box) => {
    const { xd, yd } = drawing!.axis!;
    const back = (v: number, [lo, hi]: [number, number], a: number, z: number) =>
      lo + ((v - a) / (z - a)) * (hi - lo);
    const x: [number, number] = [
      back(b[0], xd!, plot.left, plot.right),
      back(b[2], xd!, plot.left, plot.right),
    ];
    const y: [number, number] | undefined =
      select === 'x'
        ? undefined
        : [back(b[3], yd!, plot.bottom, plot.top), back(b[1], yd!, plot.bottom, plot.top)];
    return { x, y };
  };
  // A closer look stops where the axis could no longer tell its numbers apart.
  const zoomTo = (next: NonNullable<View>) => {
    const ok = [next.x, next.y].every(
      (d) => !d || d[1] - d[0] > Math.max(Math.abs(d[0]), Math.abs(d[1])) * 1e-9
    );
    if (ok) setView(next);
  };
  const send = (question: string, context: Record<string, unknown>) => {
    if (JSON.stringify(context).length > DRAFT_LIMIT) setLong(true);
    else ask(plainText(question).slice(0, 1900), context);
  };

  const where = (event: { clientX: number; clientY: number }): [number, number] => {
    const r = svg.current!.getBoundingClientRect();
    const k = r.width ? wide / r.width : 1;
    return [(event.clientX - r.left) * k, (event.clientY - r.top) * k];
  };
  const nearest = ([x, y]: [number, number]) => {
    if (!cursor) return core.nearest(marks, x, y, hit, free as (m: object) => boolean);
    if (x < plot.left - 6 || x > plot.right + 6 || y < plot.top - 6 || y > plot.bottom + 6)
      return -1;
    let best = -1;
    let d = Infinity;
    marks.forEach((m, i) => {
      if (!free(m)) return;
      const q = Math.abs(m.x - x) * 1000 + Math.abs(m.y - y);
      if (q < d) {
        d = q;
        best = i;
      }
    });
    return best;
  };
  function move(event: PointerEvent<SVGSVGElement>) {
    const q = where(event);
    const start = from.current;
    if (start) {
      start.moved ||= can && Math.hypot(q[0] - start.at[0], q[1] - start.at[1]) > 4;
      if (start.moved) span([...start.at, ...q], false);
      return;
    }
    event.currentTarget.toggleAttribute(
      'data-cross',
      can && q[0] >= plot.left && q[0] <= plot.right && q[1] >= plot.top && q[1] <= plot.bottom
    );
    if (held || range || event.pointerType === 'touch') return;
    const i = nearest(q);
    if (i !== at) {
      show(i, { still: true });
      const [s, was] = [marks[i] ? key(marks[i]) : null, mark ? key(mark) : null];
      if (!cursor && soften && series.length > 1 && s !== was) {
        clearTimeout(rest.current);
        rest.current = setTimeout(
          () => setNear(s === null ? null : { s, soft: true, marks }),
          D.after
        );
      }
    }
    if (cursor) {
      const m = marks[i];
      const s = m && Math.abs(m.y - q[1]) < 14 && Math.abs(m.x - q[0]) < 40 ? key(m) : null;
      if ((near?.s ?? null) !== s) setNear(s === null ? null : { s, soft: true, marks });
    }
  }
  function press(event: PointerEvent<SVGSVGElement>) {
    const q = where(event);
    // The words on the axes stay selectable.
    if (event.button || (drawing?.axis && (q[0] < plot.left || q[1] > plot.bottom))) return;
    event.preventDefault();
    if (range) drop();
    from.current = { at: q };
    if (event.pointerType !== 'touch') event.currentTarget.setPointerCapture?.(event.pointerId);
  }
  function release(event: PointerEvent<SVGSVGElement>) {
    const start = from.current;
    if (!start) return;
    from.current = null;
    const q = where(event);
    if (start.moved) {
      span([...start.at, ...q], true);
      svg.current?.focus({ preventScroll: true });
      return;
    }
    const i = nearest(q);
    if (i < 0 || (held && i === at)) {
      show(held ? -1 : i);
      if (i < 0) svg.current?.blur();
    } else {
      show(i, { hold: true });
      svg.current?.focus({ preventScroll: true });
    }
  }
  function navigate(event: KeyboardEvent<SVGSVGElement>) {
    if (event.metaKey || event.ctrlKey || event.altKey || !drawing) return;
    const { ranked, axis } = drawing;
    const clamp = (list: number[], i: number) => list[Math.min(list.length - 1, Math.max(0, i))];
    const step = (by: number) => {
      const i = ranked.indexOf(at);
      return clamp(ranked, i < 0 ? (by > 0 ? 0 : ranked.length - 1) : i + by);
    };
    const up = (by: number) => {
      const column = ranked
        .filter((i) => Math.abs(marks[i].x - mark.x) < 0.5 && free(marks[i]))
        .sort((a, b) => marks[a].y - marks[b].y);
      return clamp(column, column.indexOf(at) + by);
    };
    const side = (by: number) => {
      const own = ranked.filter((i) => marks[i].s === mark.s);
      return clamp(own, own.indexOf(at) + by);
    };
    const arrow: Record<string, number> = {
      ArrowRight: 1,
      ArrowDown: 1,
      ArrowLeft: -1,
      ArrowUp: -1,
      PageDown: 10,
      PageUp: -10,
    };
    const d = arrow[event.key];
    const { key: pressed } = event;
    const done = () => {
      event.preventDefault();
      event.stopPropagation();
    };
    const sideways = pressed === 'ArrowRight' || pressed === 'ArrowLeft';
    if (event.shiftKey && sideways && can && (mark || range)) {
      // Grow a stretch from the mark being read.
      done();
      const xs = [...new Set(marks.filter(free).map((m) => Math.round(m.x * 10) / 10))].sort(
        (a, b) => a - b
      );
      const anchor = range?.anchor ?? mark?.x ?? plot.left;
      const edge = range?.edge ?? anchor;
      const k = xs.findIndex((x) => x >= edge - 0.1);
      const to = clamp(xs, k + d);
      span(
        [Math.min(anchor, to) - 5, plot.top, Math.max(anchor, to) + 5, plot.bottom],
        true,
        true,
        {
          anchor,
          edge: to,
        }
      );
      return;
    }
    if (pressed === 'Escape') {
      if (range) drop();
      else if (mark) show(-1);
      else if (kept.size) setKept(NONE);
      else if (view) reset();
      else return;
      return done();
    }
    if (pressed === 'Enter' || pressed === ' ') {
      if (!mark) return;
      done();
      return show(at, { hold: !held });
    }
    if (pressed === '0' && view) {
      done();
      return reset();
    }
    if (pressed === '+' || pressed === '=' || pressed === '-') {
      if (!can || !axis || axis.warped) return;
      done();
      const by = pressed === '-' ? 1.25 : 0.8;
      const grown = ([lo, hi]: [number, number]): [number, number] => {
        const [c, h] = [(lo + hi) / 2, ((hi - lo) / 2) * by];
        return [c - h, c + h];
      };
      return zoomTo({ x: grown(axis.xd!), y: select === 'x' ? undefined : grown(axis.yd!) });
    }
    const vertical = /^Arrow(Up|Down)$/.test(pressed);
    const go =
      pressed === 'Home'
        ? ranked[0]
        : pressed === 'End'
          ? ranked[ranked.length - 1]
          : !d
            ? undefined
            : columns && mark && vertical
              ? clamp(ranked, marks[at + d * columns] ? at + d * columns : at)
              : cursor && mark
                ? vertical
                  ? up(d)
                  : side(d)
                : step(d);
    if (go === undefined || !ranked.length) return;
    done();
    if (range) drop();
    show(go);
    revealPlotPoint(svg.current, marks[go].x, marks[go].y, wide);
    if (cursor) {
      const s = key(marks[go]);
      setNear(s === null ? null : { s, soft: false, marks });
    }
  }

  // The names of the series: the key above the plot, or the names at the ends of the lines. One Tab stop.
  const nameButton = (s: number, position: number) => ({
    type: 'button' as const,
    ref: (node: HTMLButtonElement | null) => {
      if (node) names.current.set(s, node);
      else names.current.delete(s);
    },
    tabIndex: position === Math.min(tabStop, series.length - 1) ? 0 : -1,
    'aria-pressed': kept.has(s),
    'data-on': !dimmed || !!chosen || lit.has(s) || undefined,
    onPointerEnter: (event: PointerEvent) => event.pointerType !== 'touch' && setOver(s),
    onPointerLeave: () => setOver(null),
    onFocus: (event: React.FocusEvent<HTMLButtonElement>) =>
      event.currentTarget.matches(':focus-visible') && setOver(s),
    onBlur: () => setOver(null),
    onClick: () => {
      setOver(null);
      setReading(null);
      setKept((was) => {
        const next = new Set(was);
        if (!next.delete(s)) next.add(s);
        return next.size === series.length ? NONE : next;
      });
    },
    onKeyDown: (event: KeyboardEvent) => {
      const goes: Record<string, number> = {
        ArrowRight: position + 1,
        ArrowDown: position + 1,
        ArrowLeft: position - 1,
        ArrowUp: position - 1,
        Home: 0,
        End: series.length - 1,
      };
      const to = goes[event.key];
      if (event.key === 'Escape' && kept.size) {
        event.preventDefault();
        event.stopPropagation();
        setKept(NONE);
      } else if (series[to] !== undefined) {
        event.preventDefault();
        setTabStop(to);
        names.current.get(series[to])?.focus();
      }
    },
  });

  const flip = useCallback((on: boolean) => {
    setReading(null);
    setPicked(null);
    setTable(on ? { height: body.current?.offsetHeight || 320 } : null);
  }, []);
  // Back from the table: the mark a row named is held, or the plot takes the focus it gave up.
  const back = useRef(false);
  useLayoutEffect(() => {
    if (table || !back.current || !drawing) return;
    back.current = false;
    const i = wanted === null ? -1 : drawing.marks.findIndex((m) => m.i === wanted);
    setWanted(null);
    if (i >= 0) setReading({ marks: drawing.marks, at: i, held: true });
    svg.current?.focus({ preventScroll: true });
  }, [table, drawing, wanted]);
  const close = (i: number | null = null) => {
    back.current = true;
    setWanted(i);
    if (i !== null) setView(null);
    setKept(NONE);
    flip(false);
  };

  const handle = useMemo(
    () => ({
      shows: table ? ('table' as const) : ('plot' as const),
      zoomed: !!view,
      do: (what: 'table' | 'plot' | 'reset') =>
        what === 'reset' ? reset() : flip(what === 'table'),
      data: () => tabbed(sheet()),
    }),
    [table, view, reset, flip, sheet]
  );
  useEffect(() => host?.(handle), [host, handle]);
  useEffect(() => () => host?.(null), [host]);

  const names0 = props.keys;
  useViewDetails(
    useCallback(
      () => ({
        ...(kept.size && names0
          ? { 'Series in focus': [...kept].map((s) => names0[s]?.group ?? names0[s]?.name) }
          : {}),
        ...(view ? { 'Shown range': { x: view.x, ...(view.y && { y: view.y }) } } : {}),
        ...(held && mark ? { Selected: plainText(core.told(mark)) } : {}),
        ...(table ? { Shown: 'Data table' } : {}),
      }),
      [kept, names0, view, held, mark, core, table]
    )
  );

  const inspect = (event: MouseEvent<SVGSVGElement>) => {
    const m = marks[nearest(where(event))];
    if (m) itemMenu(event, plainText(core.told(m)), about(m));
  };

  const base = drawing?.size ?? style.type.caption;
  const keySize = look.on ? look.style('key', null, { size: base }).size : base;
  const vars = {
    '--fig-text': base + 'px',
    '--fig-key': keySize + 'px',
    '--fig-caption': style.type.caption * scale + 'px',
    '--fig-ground': L.ground,
    '--fig-ink': L.ink,
    '--fig-muted': L.muted,
    '--fig-hairline': L.hairline,
    '--fig-focus': L.focus,
    '--fig-ring': style.marks.ring + 'px',
    fontFamily: figure.font,
    ...(look.on && look.look?.width != null && room.outer
      ? { maxWidth: Math.floor(look.width(room.outer)) + 'px' }
      : {}),
  } as CSSProperties;
  const label1 = keyless
    ? `${label}. ${props.keys!.map((k) => `${k.name}, ${colorName(k.color, figure)}`).join('; ')}.`
    : label;
  const asks = !readOnly;
  const note = drawing?.pen.note ?? '';
  const help =
    (note ? note + ' ' : '') +
    'Arrow keys read the marks. Enter keeps one.' +
    (can ? ' Shift and an arrow selects a range. Plus and minus zoom, zero goes back.' : '');
  const told1 = mark
    ? plainText(
        cursor ? [mark.at, mark.name, mark.value].filter(Boolean).join(', ') : core.told(mark)
      )
    : 'No mark chosen';

  const list = keys.length > 0 && (
    <div
      className="br-figure__key"
      data-at={spot === 'bottom' ? 'bottom' : undefined}
      {...(keys.length > 1 && {
        role: 'group',
        'aria-label': 'Series. Press one to bring it forward',
      })}
    >
      {keys.map((entry, s) => {
        const inner = (
          <>
            <KeyMark entry={entry} figure={figure} />
            <span>
              <Rich core={core}>{entry.name}</Rich>
            </span>
          </>
        );
        return keys.length > 1 ? (
          <button key={s} {...nameButton(s, s)}>
            {inner}
          </button>
        ) : (
          <span key={s}>{inner}</span>
        );
      })}
    </div>
  );

  const long1 = long && <span role="status">Selection too long to include in a draft.</span>;
  const picture = (
    <div className="br-figure__plot" ref={box} data-scrolls={wide > width || undefined}>
      {drawing && (
        <>
          <svg
            ref={svg}
            width={wide}
            height={drawing.height}
            viewBox={`0 0 ${wide} ${drawing.height}`}
            data-dim={dimmed || undefined}
            data-soft={soft || undefined}
            data-reading={mark || range ? '' : undefined}
            aria-label={label1}
            {...(marks.length
              ? {
                  role: 'slider',
                  tabIndex: 0,
                  'aria-valuemin': 1,
                  'aria-valuemax': marks.length,
                  'aria-valuenow': mark ? drawing.ranked.indexOf(at) + 1 : 1,
                  'aria-valuetext': told1,
                  'aria-description': help,
                }
              : { role: 'img' })}
            onPointerMove={move}
            onPointerLeave={() => {
              if (!held && !range && !from.current) show(-1);
            }}
            {...inspectOnPress<SVGSVGElement>(inspect, press)}
            onPointerUp={release}
            onPointerCancel={() => {
              from.current = null;
              if (range) drop();
            }}
            onDoubleClick={() => view && reset()}
            onKeyDown={navigate}
          >
            {drawing.nodes}
          </svg>
          {drawing.pen.crowd && (
            <canvas
              ref={canvas}
              className="br-figure__points"
              style={{ width, height: drawing.height }}
              aria-hidden="true"
            />
          )}
          {range && (
            <div
              className="br-figure__range"
              data-way={select}
              style={{
                left: range.box[0],
                top: range.box[1],
                width: range.box[2] - range.box[0],
                height: range.box[3] - range.box[1],
              }}
            />
          )}
          {mark && cursor && drawing.axis && (
            <>
              <div
                className="br-figure__cursor"
                style={{ left: mark.x, top: plot.top, height: plot.bottom - plot.top }}
              />
              {here.map((m, k) => (
                <Fragment key={k}>
                  <i
                    className="br-figure__dot"
                    style={{ left: m.x, top: m.y, background: L.lineOf(m.color!) }}
                  />
                  <span className="br-figure__at" data-value="" data-near={m === mark || undefined}>
                    <Rich core={core}>{m.value!}</Rich>
                  </span>
                </Fragment>
              ))}
              <div
                className="br-figure__at br-figure__foot"
                ref={foot}
                style={{ top: plot.bottom + style.axis.tick + 1 }}
              >
                <Rich core={core}>{mark.at!}</Rich>
              </div>
              {held && asks && (
                <div className="br-figure__read" ref={read} data-held="">
                  <button
                    type="button"
                    className="br-figure__act"
                    onClick={() =>
                      send(
                        `Tell me about ${mark.at}: ${here.map((m) => `${m.name} ${m.value}`).join(', ')}.`,
                        here.length > 1 ? { at: mark.at, points: here.map(about) } : about(mark)
                      )
                    }
                  >
                    Ask about this
                  </button>
                  {long1}
                </div>
              )}
            </>
          )}
          {mark && !cursor && (
            <>
              {mark.box && mark.id == null && (
                <div
                  className="br-figure__cell"
                  style={{
                    left: mark.box[0],
                    top: mark.box[1],
                    width: mark.box[2] - mark.box[0],
                    height: mark.box[3] - mark.box[1],
                  }}
                />
              )}
              {!mark.box && (
                <div
                  className="br-figure__ring"
                  style={{
                    left: mark.x,
                    top: mark.y,
                    width: (mark.r ?? 0) * 2 + 7,
                    height: (mark.r ?? 0) * 2 + 7,
                  }}
                />
              )}
              <div
                className="br-figure__read"
                ref={read}
                data-held={held && asks ? '' : undefined}
                data-bar={mark.box ? '' : undefined}
              >
                {mark.value && !mark.printed && (
                  <b data-italic={mark.italic || undefined}>
                    <Rich core={core}>{mark.value}</Rich>
                  </b>
                )}
                {mark.name && (
                  <span>
                    <Rich core={core}>{mark.name}</Rich>
                  </span>
                )}
                {held && asks && (
                  <button
                    type="button"
                    className="br-figure__act"
                    onClick={() =>
                      send(`Tell me about this point: ${core.told(mark)}.`, about(mark))
                    }
                  >
                    Ask about this
                  </button>
                )}
                {long1}
              </div>
            </>
          )}
          {range?.done && (
            <div className="br-figure__read" ref={read} data-held="">
              {asks ? (
                <button
                  type="button"
                  className="br-figure__act"
                  onClick={() => {
                    const { x, y } = inAxes(range.box);
                    const short = (d: number[]) => d.map((v) => Number(v.toPrecision(4)));
                    send(core.question(rangeName(range.inside), range.inside), {
                      marks: range.inside.length,
                      x: short(x),
                      ...(y && { y: short(y) }),
                    });
                  }}
                >
                  Ask about {rangeName(range.inside)}
                </button>
              ) : (
                <b>{rangeName(range.inside).replace(/^these /, '')}</b>
              )}
              {can && !drawing.axis?.warped && (
                <button
                  type="button"
                  className="br-figure__act"
                  onClick={() => {
                    zoomTo(inAxes(range.box));
                    drop();
                    svg.current?.focus({ preventScroll: true });
                  }}
                >
                  Zoom in
                </button>
              )}
            </div>
          )}
          {ends.length > 0 && (
            <div
              className="br-figure__names"
              role="group"
              aria-label="Series. Press one to bring it forward"
            >
              {ends.map((e, k) => (
                <button
                  key={e.s}
                  {...nameButton(e.s, k)}
                  aria-label={plainText(e.name)}
                  style={{
                    left: e.x - 6,
                    top: e.y - base * 0.65,
                    width: e.width + 12,
                    height: base * 1.3 * (e.rows ?? 1),
                  }}
                />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );

  return (
    <div
      className="br-figure"
      ref={root}
      style={vars}
      onBlur={(event) => {
        // Leaving the figure lets go of what was held. A held series and a closer look stay.
        if (event.currentTarget.contains(event.relatedTarget)) return;
        if (range) drop();
        if (reading) show(-1);
      }}
      onKeyDown={(event) => {
        // From a button on the readout, Escape lets go and gives the plot its focus back.
        if (event.key !== 'Escape' || !read.current?.contains(event.target as Node)) return;
        event.preventDefault();
        event.stopPropagation();
        svg.current?.focus({ preventScroll: true });
        if (range) drop();
        else show(-1);
      }}
    >
      {table ? (
        <DataSheet
          sheet={sheet()}
          core={core}
          label={label}
          height={table.height}
          pick={(i) => close(i)}
          close={() => close()}
        />
      ) : (
        <div
          className="br-figure__body"
          ref={body}
          data-dim={(dimmed && !chosen) || undefined}
          data-key={list && spot === 'right' ? 'right' : undefined}
        >
          {spot !== 'bottom' && spot !== 'right' && list}
          {wrap ? wrap(picture) : picture}
          {(spot === 'bottom' || spot === 'right') && list}
        </div>
      )}
      {note && (
        <p className="br-figure__note" data-left-out="">
          {note}
        </p>
      )}
      {look.notes.length > 0 && <p className="br-figure__note">{look.notes.join(' ')}</p>}
      {!host && (
        <div className="br-figure__row" data-open={table || view ? '' : undefined}>
          {view && !table && (
            <button type="button" className="br-figure__act" onClick={reset}>
              Reset zoom
            </button>
          )}
          <button
            type="button"
            className="br-figure__act"
            onClick={() => (table ? close() : flip(true))}
          >
            {table ? 'Show plot' : 'Show data'}
          </button>
        </div>
      )}
      <span className="sr-only" aria-live="polite">
        {told}
      </span>
    </div>
  );
}

/** Points grouped by their series, in the order the series first appear. */
export function seriesOf<T extends { series?: string }>(points: T[]) {
  const all = new Map<string, (T & { i: number })[]>();
  points.forEach((p, i) => {
    const name = p.series || '';
    if (!all.has(name)) all.set(name, []);
    all.get(name)!.push({ ...p, i });
  });
  const many = all.size > 1;
  return [...all].map(([name, items]) => ({ name: name || (many ? 'Unlabeled' : ''), items }));
}

const aboutPoint = ({ x, y, label, series, bin }: Point) =>
  bin
    ? {
        range:
          bin.only !== undefined || bin.lower === bin.upper
            ? String(bin.only ?? bin.lower)
            : `[${bin.lower}, ${bin.upper}${bin.inclusive ? ']' : ')'}`,
        count: y,
      }
    : { ...(series ? { series } : {}), ...(label ? { label } : {}), x, y };

const title = (value: unknown) => (typeof value === 'string' ? value.trim() : '');
const keyOf = (names: string[], colors: string[], mark?: KeyEntry['mark'], dash: string[] = []) =>
  names.map((name, k) => ({
    name,
    group: name,
    color: colors[k],
    mark,
    dash: dash[k] || undefined,
  }));

/** One row for each place on the x axis and one column for each series, when the points fill such a table. */
function sheetOf(
  points: Point[],
  series: ReturnType<typeof seriesOf<Point>>,
  x: string,
  y: string
): Sheet {
  const [xs, names] = [new Map<number, Map<number, number>>(), series.map((s) => s.name)];
  const labels = new Map<number, string | undefined>();
  let single = true;
  series.forEach(({ items }, k) =>
    items.forEach((p) => {
      if (!xs.has(p.x)) xs.set(p.x, new Map());
      const row = xs.get(p.x)!;
      if (row.has(k)) single = false;
      row.set(k, p.i);
      labels.set(p.x, labels.has(p.x) && labels.get(p.x) !== p.label ? undefined : p.label);
    })
  );
  const named = [...labels.values()].every(Boolean);
  const labeled = points.some((p) => p.label);
  if (
    single &&
    (named || !labeled) &&
    names.length <= 12 &&
    xs.size * names.length <= points.length * 2
  )
    return {
      columns: [
        x || (named ? 'Name' : 'x'),
        ...(names.length > 1 ? names : [y || names[0] || 'y']),
      ],
      rows: [...xs]
        .sort((a, b) => a[0] - b[0])
        .map(([at, row]) => ({
          i: [...row.values()][0],
          cells: [
            named ? labels.get(at)! : at,
            ...names.map((_, k) => points[row.get(k)!]?.y ?? null),
          ],
        })),
    };
  const many = names.length > 1 || !!names[0];
  return {
    columns: [...(labeled ? ['Label'] : []), ...(many ? ['Series'] : []), x || 'x', y || 'y'],
    rows: points.map((p, i) => ({
      i,
      cells: [...(labeled ? [p.label ?? ''] : []), ...(many ? [p.series ?? ''] : []), p.x, p.y],
    })),
  };
}

const NOTHING = 'There are no valid values to plot.';
const APART = 'These values are too far apart to plot on one axis.';

/** What the four charts share: their checked points, axis titles and how a number reads. */
function useChart(kind: ChartKind, { component: given }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core } = figure;
  return useMemo(() => {
    const points = chartData(kind, component);
    const series = seriesOf(points);
    const [xTitle, yTitle] = [title(component.xTitle), title(component.yTitle)];
    const fits =
      domainOf(
        core,
        points.map((p) => p.x)
      ) &&
      domainOf(
        core,
        points.map((p) => p.y),
        true
      );
    const names = series.map((s) => s.name);
    const colors = look.colors(names);
    const highlight = title(component.highlight);
    const lit = names.includes(highlight);
    return {
      component,
      figure,
      look,
      points,
      series,
      names,
      // A highlighted series keeps its color and the others step back.
      colors: lit ? colors.map((c, s) => (names[s] === highlight ? c : figure.look.other)) : colors,
      highlight,
      xTitle,
      yTitle,
      xText: (v: number) => withUnit(number(core, v), unitOf(xTitle)),
      yText: (v: number) => withUnit(number(core, v), unitOf(yTitle)),
      label: title(component.title) || kind,
      problem: !points.length ? NOTHING : fits ? '' : APART,
    };
  }, [kind, component, figure, look, core]);
}
type Chart = ReturnType<typeof useChart>;

const plotProps = (
  { component, figure, look, label, points }: Chart,
  { ask, readOnly }: ScientificProps
) => ({
  component,
  figure,
  look,
  label,
  ask,
  readOnly,
  about: (m: PlotMark) => aboutPoint(points[m.i]),
});

const NO_DASH: string[] = [];

/**
 * Up to five lines are named at their ends, while the names leave the plot its room. A reversed x axis
 * starts the lines at the right, where their names would be, so the key names them.
 */
export function useEndNames(figure: Figure, names: string[], outer: number, look?: BoundLook) {
  const backwards = !!look?.on && !!look.axis('x')?.reverse;
  return useMemo(() => {
    const { core, scale, style } = figure;
    const width = outer || 640;
    const size = core.textSize(width) * scale;
    return (
      !backwards &&
      names.length > 1 &&
      names.length <= style.marks.endLabelsUpTo &&
      Math.max(...names.map((n) => core.widthOf(n, size))) <= width * 0.34
    );
  }, [figure, names, outer, backwards]);
}

/** The width a figure has, for choices made before it is drawn. */
export function useWidth() {
  const [width, setWidth] = useState(0);
  const ref = useCallback((node: HTMLElement | null) => {
    if (!node) return;
    const measure = () => node.clientWidth && setWidth(Math.round(node.clientWidth / 20) * 20);
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  return [width, ref] as const;
}

export function LineChart(props: ScientificProps) {
  const chart = useChart('Line chart', props);
  const { figure, look, points, series, names, colors, highlight } = chart;
  const { xTitle, yTitle, xText, yText, problem } = chart;
  const [outer, ref] = useWidth();
  const direct = useEndNames(figure, names, outer, look);
  const many = names.length > 1;
  // Past the tenth the lines are gray, and each takes a dash its neighbors do not.
  const dash = useMemo(
    () => (direct ? NO_DASH : figure.core.dashes(names.length)),
    [direct, figure.core, names.length]
  );
  const draw = useCallback(
    (pen: Pen) => {
      const { core, width, size, style } = pen;
      const lines = series.map((s) => [...s.items].sort((a, b) => a.x - b.x));
      const xs = [...new Set(points.map((p) => p.x))].sort((a, b) => a - b);
      const { min, max } = extent(points.map((p) => p.y));
      const years = areYears(xs);
      const ends = direct && pen.namesAtEnds;
      const { printed, right } = pen.endNames(names, ends);
      // Few values are their own ticks, where each prints exactly and has room beside the next.
      const px = (width - right - size * 4) / (xs[xs.length - 1] - xs[0]);
      const wide = (v: number) => core.widthOf(core.format(v), size);
      const own =
        xs.length > 2 &&
        xs.every(
          (v, j) =>
            Number(v.toPrecision(3)) === v &&
            (!j || (v - xs[j - 1]) * px > (wide(v) + wide(xs[j - 1])) / 2 + size * 0.6)
        );
      const [from, to] = domainOf(core, xs)!;
      const wholly = xs.length > 1 && xs[xs.length - 1] - xs[0] > (to - from) * 0.5;
      const a = pen.axes({
        x: {
          domain: wholly ? [xs[0], xs[xs.length - 1]] : [from, to],
          values: years ? [] : own ? xs : undefined,
          title: xTitle || undefined,
        },
        y: {
          domain: domainOf(core, [min, max], min >= 0 && min < max * 0.4)!,
          title: yTitle || (many ? undefined : names[0]) || undefined,
        },
        right,
      });
      if (years) pen.tickNames(yearsOf(a.x, xs[0], xs[xs.length - 1]));
      const shared = new Map<number, string | undefined>();
      for (const p of points)
        shared.set(p.x, shared.has(p.x) && shared.get(p.x) !== p.label ? undefined : p.label);
      const where = (x: number) =>
        shared.get(x) ||
        (years
          ? String(x)
          : unitOf(xTitle)
            ? xText(x)
            : `${headOf(xTitle) || 'x ='} ${number(core, x)}`);
      const marks: PlotMark[] = [];
      const dots: PlotMark[] = [];
      const last: Parameters<Pen['nameEnds']>[0] = [];
      const paths: (readonly [number, number])[][] = [];
      const drawLine = (line: (typeof lines)[number], s: number) => {
        const st = look.style('line', series[s].items[0].i, {
          color: colors[s],
          width: style.marks.line,
          dash: dash[s] || undefined,
        } as MarkStyle & { color: string; width: number });
        if (st.hidden) return;
        const path = line.map((p) => [a.x(p.x), a.y(p.y)] as const);
        paths.push(path);
        if (line.length > 1)
          pen.add('path', {
            'data-s': s,
            clipPath: a.clip,
            d: joined(path),
            fill: 'none',
            stroke: pen.colors.lineOf(st.color),
            strokeWidth: st.width,
            strokeDasharray: st.dash,
            opacity: st.opacity,
            strokeLinejoin: 'round',
            strokeLinecap: 'round',
          });
        line.forEach((p, j) => {
          const [x, y] = path[j];
          if (x < a.plot.left - 1 || x > a.plot.right + 1) return;
          const base = { i: p.i, x, y, s, color: st.color };
          // A line has no points of its own, until a look gives some a shape, a ring, a size, a color or a name.
          const own = look.style('point', p.i, { color: colors[s], size: 7 } as MarkStyle);
          const asked =
            look.on &&
            !own.hidden &&
            (look.shapes ||
              own.shape ||
              own.ring ||
              own.hollow ||
              own.label ||
              own.size !== 7 ||
              own.color !== colors[s]);
          if (line.length === 1 || asked)
            dots.push({
              ...base,
              color: colors[s],
              r: line.length === 1 ? undefined : 3.5,
              word: p.label || yText(p.y),
            });
          marks.push({ ...base, r: 3, at: where(p.x), value: yText(p.y), name: names[s] });
        });
        const [x, y] = path[path.length - 1];
        last.push({
          name: printed[s],
          s,
          x,
          y: Math.max(a.plot.top, Math.min(a.plot.bottom, y)),
          color: st.color,
        });
      };
      // The highlighted line lies over the others.
      const top = names.indexOf(highlight);
      lines.forEach((line, s) => s !== top && drawLine(line, s));
      if (top >= 0) drawLine(lines[top], top);
      const drawn = dots.length ? pen.points(dots) : [];
      if (ends) pen.nameEnds(last, paths, drawn);
      if (look.on) pen.nameMarks([], drawn, { plot: a.plot, of: 's' });
      return marks;
    },
    [
      points,
      series,
      names,
      colors,
      highlight,
      xTitle,
      yTitle,
      xText,
      yText,
      look,
      direct,
      dash,
      many,
    ]
  );
  const keys = useMemo(
    () => (many ? keyOf(names, colors, 'line', dash) : undefined),
    [many, names, colors, dash]
  );
  const sheet = useCallback(
    () => sheetOf(points, series, xTitle, yTitle),
    [points, series, xTitle, yTitle]
  );
  if (problem) return <p>{problem}</p>;
  return (
    <div ref={ref}>
      <FigurePlot
        {...plotProps(chart, props)}
        draw={draw}
        sheet={sheet}
        keys={keys}
        direct={direct}
        select="x"
        cursor
      />
    </div>
  );
}

/** Every year between two, as names for ticks: some are left out where they would touch. */
const yearsOf = (x: (v: number) => number, from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, k) => ({
    x: x(from + k),
    text: String(from + k),
    n: from + k,
  }));

export function ScatterPlot(props: ScientificProps) {
  const chart = useChart('Scatter plot', props);
  const { figure, look, points, series, names, colors, xTitle, yTitle, xText, yText, problem } =
    chart;
  const many = names.length > 1;
  const draw = useCallback(
    (pen: Pen) => {
      const { core } = pen;
      const xs = points.map((p) => p.x);
      const years = areYears(xs);
      const a = pen.axes({
        x: {
          domain: domainOf(core, xs)!,
          values: years ? [] : undefined,
          title: xTitle || undefined,
        },
        y: {
          domain: domainOf(
            core,
            points.map((p) => p.y)
          )!,
          title: yTitle || undefined,
        },
      });
      const { min, max } = extent(xs);
      if (years) pen.tickNames(yearsOf(a.x, min, max));
      // The quiet group lies under the others.
      const order = series
        .map((s, k) => ({ ...s, k }))
        .sort(
          (p, q) =>
            Number(colors[q.k] === figure.look.other) - Number(colors[p.k] === figure.look.other)
        );
      const marks = pen.points(
        order.flatMap(({ items, k, name }) =>
          items.map((p): PlotMark => {
            const value = `${years ? p.x : xText(p.x)}, ${yText(p.y)}`;
            const group = name && many ? name : '';
            return {
              i: p.i,
              x: a.x(p.x),
              y: a.y(p.y),
              s: k,
              color: colors[k],
              value: p.label || value,
              name: [p.label && value, group].filter(Boolean).join(', '),
              word: p.label,
            };
          })
        )
      );
      // A handful of named points print their names; many are read one at a time.
      const named = marks.filter((m) => m.word);
      const few = named.length <= figure.style.marks.namesUpTo;
      if (look.on || few)
        pen.nameMarks(few || look.labels !== 'auto' ? named : [], marks, { plot: a.plot });
      return marks;
    },
    [points, series, colors, xTitle, yTitle, xText, yText, many, look, figure]
  );
  const keys = useMemo(() => (many ? keyOf(names, colors) : undefined), [many, names, colors]);
  const sheet = useCallback((): Sheet => {
    const labeled = points.some((p) => p.label);
    return {
      columns: [
        ...(labeled ? ['Label'] : []),
        ...(many ? ['Series'] : []),
        xTitle || 'x',
        yTitle || 'y',
      ],
      rows: points.map((p, i) => ({
        i,
        cells: [
          ...(labeled ? [p.label ?? ''] : []),
          ...(many ? [p.series || 'Unlabeled'] : []),
          p.x,
          p.y,
        ],
      })),
    };
  }, [points, many, xTitle, yTitle]);
  if (problem) return <p>{problem}</p>;
  return (
    <FigurePlot {...plotProps(chart, props)} draw={draw} sheet={sheet} keys={keys} select="xy" />
  );
}

/** How many of its bars a chart shows, when it shows the largest alone. */
export function barsShown(component: Component): string | undefined {
  const { points, top } = component;
  if (component.component !== 'BarChart' || !Array.isArray(points) || typeof top !== 'number')
    return undefined;
  const all = new Set(points.map((p) => p?.x)).size;
  return top < all ? `${top} of ${all}` : undefined;
}

/** Which way a chart's own `bars` says its bars run, in the words the look reads them by. */
const barWay = (bars: unknown) =>
  bars === 'upright' || bars === 'vertical'
    ? 'upright'
    : bars === 'sideways' || bars === 'horizontal'
      ? 'sideways'
      : undefined;

export function BarChart(props: ScientificProps) {
  const chart = useChart('Bar chart', props);
  const { figure, look, points, series, names, colors, highlight } = chart;
  const { xTitle, yTitle, yText, problem } = chart;
  const { top } = chart.component;
  // Which way the bars run, when the look or the chart says so; else the names decide.
  const way = look.bars ?? barWay(chart.component.bars);
  const many = names.length > 1;
  const groups = useMemo(() => {
    const at = new Map<number, { s: number; p: Point & { i: number } }[]>();
    series.forEach(({ items }, s) =>
      items.forEach((p) => at.set(p.x, [...(at.get(p.x) ?? []), { s, p }]))
    );
    const all = [...at].sort((a, b) => a[0] - b[0]);
    const size = (bars: { p: Point }[]) => Math.max(...bars.map(({ p }) => Math.abs(p.y)));
    const largest = new Set(
      [...all]
        .sort((a, b) => size(b[1]) - size(a[1]))
        .slice(0, typeof top === 'number' ? top : undefined)
        .map(([x]) => x)
    );
    const shown = all.filter(([x]) => largest.has(x));
    // A place is named by the label its bars share, else by its number.
    const list = shown.map(([x, bars]) => {
      const label = bars[0].p.label;
      const shared = label && bars.every(({ p }) => p.label === label) ? label : undefined;
      return { x, bars, name: shared };
    });
    const most = Math.max(...list.map((g) => g.bars.length), 0);
    const twice = list.some((g) => new Set(g.bars.map((b) => b.s)).size < g.bars.length);
    return {
      list,
      named: list.some((g) => g.name),
      // One bar to a place stands in its middle. Otherwise each series keeps its own side of the place.
      slots: most === 1 ? 1 : twice ? most : names.length,
      slot: (bar: { s: number }, k: number) => (most === 1 ? 0 : twice ? k : bar.s),
    };
  }, [series, names, top]);
  const draw = useCallback(
    (pen: Pen) => {
      const { core, width, size, style } = pen;
      const M = style.marks;
      const lit = !!highlight && points.some((p) => p.label === highlight);
      const { list, named, slots, slot } = groups;
      const years = !named && areYears(list.map((g) => g.x));
      const text = list.map((g) => g.name ?? (years ? String(g.x) : number(core, g.x)));
      const value = {
        domain: domainOf(
          core,
          points.map((p) => p.y),
          true
        )!,
        title: yTitle || undefined,
      };
      const n = list.length;
      const fits = core.namesFit(text, (width - size * 3.6) / n, size);
      // Names stand under the bars, wrapped or turned; longer ones lay the bars on their side. Numbers stay upright
      // and print every nth one. Bars asked upright stand, and their long names turn; bars asked sideways lie down.
      const sideways = Math.ceil(n * (slots * size * 1.3 + size) + size * 5);
      const up =
        way === 'upright' ||
        (way !== 'sideways' &&
          (fits ||
            !named ||
            core.namesStand(text, (width - size * 3.6) / n, size) ||
            sideways > 1600));
      const thin = up && !fits && !named;
      if (!up) pen.height = Math.max(pen.height, sideways);
      const a = pen.axes(
        {
          x: thin
            ? { domain: [0.5, n + 0.5], values: [], title: xTitle || undefined }
            : up
              ? { names: text, title: named ? undefined : xTitle || undefined }
              : value,
          y: up ? value : { names: text },
          zero: true,
        },
        true
      );
      const band = thin ? a.x(2) - a.x(1) : a.band;
      const middle = (j: number) => (up ? a.x(thin ? j + 1 : j) : a.y(j));
      if (thin)
        pen.tickNames(text.map((t, j) => ({ x: middle(j), text: t, n: years ? list[j].x : j })));
      const w = Math.min(
        up ? M.barMax : size * 1.6,
        Math.max(0.5, (band * look.gap(M.bar) - M.barGap * (slots - 1)) / slots)
      );
      const all = w * slots + M.barGap * (slots - 1);
      // Within the plot, also on an axis a look has cut, turned or made logarithmic.
      const [low, high] = up
        ? [a.plot.top, a.plot.bottom - M.areaEdge / 2]
        : [a.plot.left + M.areaEdge / 2, a.plot.right];
      const to = (v: number) => Math.max(low, Math.min(high, up ? a.y(v) : a.x(v)));
      const marks: PlotMark[] = [];
      list.forEach((group, j) =>
        group.bars.forEach((bar, k) => {
          const { s, p } = bar;
          const color = !lit || p.label === highlight ? colors[s] : figure.look.other;
          const st = look.style('bar', p.i, { color });
          if (st.hidden) return;
          const start = middle(j) - all / 2 + slot(bar, k) * (w + M.barGap);
          const [from, until] = [to(0), to(p.y)].sort((q, r) => q - r);
          const box: Box = up ? [start, from, start + w, until] : [from, start, until, start + w];
          const label = group.name ?? p.label ?? text[j];
          const mark: PlotMark = {
            i: p.i,
            x: (box[0] + box[2]) / 2,
            y: box[1],
            box,
            s: many ? s : undefined,
            look: st,
            value: yText(p.y),
            name: many ? `${label}, ${names[s]}` : label,
          };
          pen.bar(box, color, mark);
          marks.push(mark);
          if (st.label)
            pen.write(typeof st.label === 'string' ? st.label : yText(p.y), {
              x: up ? mark.x : box[2] + 6,
              y: up ? box[1] - 6 : (box[1] + box[3]) / 2 + size * 0.35,
              textAnchor: up ? 'middle' : 'start',
              'data-s': mark.s,
            });
        })
      );
      return marks;
    },
    [groups, points, names, colors, highlight, xTitle, yTitle, yText, many, look, figure, way]
  );
  const keys = useMemo(
    () => (many ? keyOf(names, colors, 'bar') : undefined),
    [many, names, colors]
  );
  const sheet = useCallback(
    () => sheetOf(points, series, xTitle, yTitle),
    [points, series, xTitle, yTitle]
  );
  if (problem) return <p>{problem}</p>;
  return <FigurePlot {...plotProps(chart, props)} draw={draw} sheet={sheet} keys={keys} />;
}

export function Histogram(props: ScientificProps) {
  const chart = useChart('Histogram', props);
  const { figure, look, points, colors, xTitle, yTitle, problem } = chart;
  const { core } = figure;
  const { threshold } = chart.component;
  const first = useFirst(chart.component);
  // The stretch it was first drawn over, with the threshold in it, whatever the number of bins now.
  const stretch = useMemo(() => {
    const at = chartData('Histogram', first).flatMap(({ bin }) => [bin!.lower, bin!.upper]);
    return extent(typeof first.threshold === 'number' ? [...at, first.threshold] : at);
  }, [first]);
  const total = Array.isArray(chart.component.values) ? chart.component.values.length : 0;
  const unit = unitOf(xTitle);
  // Each bar stands for one value.
  const single = points.every((p) => p.bin?.only !== undefined || p.bin?.lower === p.bin?.upper);
  const years = !problem && areYears(chart.component.values as number[]);
  // Edges are printed to the width of a bin: 3.00 to 3.25, never 3 to 3.25.
  const edge = useMemo(() => {
    const bins = points.flatMap((p) => (p.bin ? [p.bin] : []));
    if (years) return (v: number) => String(Math.round(v));
    const edges = bins.flatMap((b) => [b.lower, b.upper]);
    const width = bins.length ? bins[0].upper - bins[0].lower : 0;
    const most = Math.max(...edges.map(Math.abs));
    if (single) return (v: number) => number(core, v);
    const digit = Number((width / 10 ** Math.floor(Math.log10(width))).toPrecision(3));
    const step = Number.isInteger(digit) ? width : width / 10;
    return (v: number) => (step >= 1e-6 && most < 1e12 ? core.format(v, step) : number(core, v));
  }, [core, points, years, single]);
  const rangeText = useCallback(
    ({ bin }: Point) =>
      bin!.only !== undefined || bin!.lower === bin!.upper
        ? withUnit(edge(bin!.only ?? bin!.lower), unit)
        : `${edge(bin!.lower)} to ${withUnit(edge(bin!.upper), unit)}`,
    [edge, unit]
  );
  const draw = useCallback(
    (pen: Pen) => {
      const M = pen.style.marks;
      const { lower } = points[0].bin!;
      const { upper } = points[points.length - 1].bin!;
      // One value has one bar in the middle of the plot.
      const one = lower === upper;
      const width = one
        ? Number.isInteger(lower)
          ? 1
          : 10 ** Math.floor(Math.log10(Math.abs(lower) || 1))
        : (upper - lower) / points.length;
      const pad = one ? width * 2.5 : Math.min(width / 2, (width * points.length) / 40);
      const { max } = extent(points.map((p) => p.y));
      const a = pen.axes(
        {
          x: {
            domain: [Math.min(lower, stretch.min) - pad, Math.max(upper, stretch.max) + pad],
            values: years ? [] : one ? [lower] : undefined,
            title: xTitle || 'Value',
          },
          y: {
            domain: domainOf(
              core,
              points.map((p) => p.y),
              true
            )!,
            // There is no half of a count.
            values: max <= 5 ? Array.from({ length: max + 1 }, (_, k) => k) : undefined,
            title: yTitle || 'Count',
          },
        },
        true
      );
      if (years) pen.tickNames(yearsOf(a.x, Math.ceil(lower), Math.floor(upper)));
      look.use?.(
        'bar',
        points.map((p) => ({ name: rangeText(p), v: { x: p.x, count: p.y } }))
      );
      // Neighbours touch across a hair of ground; a look's gap spreads them.
      const gap = look.gap(1);
      const marks: PlotMark[] = [];
      points.forEach((p, i) => {
        const st = look.style('bar', i, { color: colors[0] });
        if (st.hidden) return;
        const l = one ? lower - width / 2 : p.bin!.lower;
        const r = one ? lower + width / 2 : p.bin!.upper;
        const [x0, x1] = [a.x(l), a.x(r)].sort((q, s) => q - s);
        const spare = Math.min(1, (x1 - x0) * 0.2) + (x1 - x0) * Math.max(0, 1 - gap);
        const box: Box = [x0 + spare / 2, a.y(p.y), x1 - spare / 2, a.plot.bottom - M.areaEdge / 2];
        const mark: PlotMark = {
          i,
          x: (x0 + x1) / 2,
          y: box[1],
          box,
          look: st,
          value: 'n = ' + core.format(p.y, 1),
          name: rangeText(p),
        };
        if (p.y) pen.bar(box, colors[0], mark);
        marks.push(mark);
      });
      const cut = typeof threshold === 'number' ? a.x(threshold) : NaN;
      if (cut >= a.plot.left && cut <= a.plot.right) pen.rule(cut, a.plot.top, cut, a.plot.bottom);
      return marks;
    },
    [points, colors, core, xTitle, yTitle, look, rangeText, years, stretch, threshold]
  );
  const sheet = useCallback(
    (): Sheet => ({
      columns: [...(single ? [headOf(xTitle) || 'Value'] : ['From', 'To']), 'Count'],
      rows: points.map(({ bin, y }, i) => ({
        i,
        cells: [...(single ? [bin!.only ?? bin!.lower] : [bin!.lower, bin!.upper]), y],
      })),
      note: `${core.format(total, 1)} ${total === 1 ? 'value' : 'values'} in ${points.length} ${points.length === 1 ? 'bin' : 'bins'}.`,
    }),
    [points, core, total, single, xTitle]
  );
  if (problem) return <p>{problem}</p>;
  return <FigurePlot {...plotProps(chart, props)} draw={draw} sheet={sheet} />;
}
