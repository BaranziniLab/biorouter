import {
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from 'react';
import { ChevronLeft, ChevronRight, Maximize2 } from '../../components/icons/app-icons';
import { Button } from '../../components/ui/button';
import type { Component, ScientificProps } from '../protocol';
import { inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import { PlotZoom } from './PlotZoom';
import './GraphPlots.css';

type Matrix = { rows: string[]; columns: string[]; values: (number | null)[][] };
type Vertex = { id: string; label: string; group?: string };
type Link = { source: string; target: string; label?: string; weight?: number };
type Graph = { nodes: Vertex[]; edges: Link[] };
type Point = { x: number; y: number };

const DRAFT_LIMIT = 1800;
const PREVIEW_LENGTH = 100;

// Some labels repeat across hundreds of cells or connection options. Keep
// those previews bounded and distinguish common prefixes by visible position.
// Only the original strings belong in copy and draft context.
function preview(text: string, index: number) {
  if (text.length <= PREVIEW_LENGTH) return text;
  const end = text.charCodeAt(PREVIEW_LENGTH - 2);
  const cut = PREVIEW_LENGTH - (end >= 0xd800 && end <= 0xdbff ? 2 : 1);
  return '#' + (index + 1) + ' · ' + text.slice(0, cut) + '…';
}

function Inspection({
  ask,
  readOnly,
  context,
  question,
  children,
}: Pick<ScientificProps, 'ask' | 'readOnly'> & {
  context?: Record<string, unknown>;
  question: string;
  children: ReactNode;
}) {
  const itemMenu = useItemMenu();
  const tooLong = context && new TextEncoder().encode(JSON.stringify(context)).length > DRAFT_LIMIT;
  return (
    <div className="br-a2ui-graph-inspection">
      <div
        aria-live="polite"
        aria-atomic="true"
        {...inspectOnPress(
          context
            ? (event) => itemMenu(event, event.currentTarget.textContent ?? '', context)
            : undefined
        )}
      >
        {children}
      </div>
      {context &&
        !readOnly &&
        (tooLong ? (
          <span>Selection too long to include in a draft.</span>
        ) : (
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => ask(question, context)}
          >
            Ask about selection
          </Button>
        ))}
    </div>
  );
}

function Pager({
  name,
  length,
  start,
  size,
  go,
}: {
  name: string;
  length: number;
  start: number;
  size: number;
  go: (start: number) => void;
}) {
  if (length <= size) return null;
  return (
    <div className="br-a2ui-graph-controls">
      <Button
        type="button"
        variant="ghost"
        size="sm"
        aria-label={'Previous ' + name}
        disabled={start === 0}
        onClick={() => go(start - size)}
      >
        <ChevronLeft aria-hidden />
      </Button>
      <span>
        {name} {start + 1}–{Math.min(start + size, length)} of {length}
      </span>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        aria-label={'Next ' + name}
        disabled={start + size >= length}
        onClick={() => go(start + size)}
      >
        <ChevronRight aria-hidden />
      </Button>
    </div>
  );
}

const ROWS = 32;
const COLS = 24;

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
  let min = Infinity,
    max = -Infinity,
    missing = 0;
  for (const row of values) {
    if (!Array.isArray(row) || row.length !== columns.length) return null;
    for (const value of row) {
      if (value === null) {
        missing++;
        continue;
      }
      if (!Number.isFinite(value)) return null;
      min = Math.min(min, value);
      max = Math.max(max, value);
    }
  }
  return { rows, columns, values, min, max, missing };
}

function compactNumber(value: number | null) {
  if (value === null) return '—';
  if (String(value).length <= 7) return String(value);
  return Math.abs(value) >= 1e5 || Math.abs(value) < 0.001
    ? value.toExponential(2)
    : String(Number(value.toPrecision(4)));
}

function tint(value: number, min: number, max: number) {
  const signed = min < 0 && max > 0;
  const intensity = signed
    ? Math.abs(value) / Math.max(-min, max)
    : min === max
      ? 0.55
      : max <= 0
        ? (max - value) / (max - min)
        : (value - min) / (max - min);
  const ink = value < 0 ? 'var(--text-warning)' : 'var(--text-info)';
  return (
    'color-mix(in oklab, ' + ink + ' ' + (6 + 44 * intensity) + '%, var(--background-default))'
  );
}

export function Heatmap(props: ScientificProps) {
  const data = useMemo(() => matrixData(props.component), [props.component]);
  if (!data) return <p className="br-a2ui-graph-empty">No rectangular matrix to display.</p>;
  return (
    <MatrixView
      {...props}
      key={JSON.stringify([props.component.id, data.rows, data.columns])}
      data={data}
    />
  );
}

// The stage uses CSS zoom. Measure the painted cell and sticky corner in
// screen coordinates, then move only the plot in its own scroll units.
function revealMatrixCell(cell: HTMLButtonElement) {
  const viewport = cell.closest<HTMLElement>('.br-plot-viewport');
  const corner = cell.closest('table')?.tHead?.rows[0]?.cells[0]?.getBoundingClientRect();
  if (!viewport || !corner || !viewport.clientWidth || !viewport.clientHeight) return;
  const frame = viewport.getBoundingClientRect();
  if (!frame.width || !frame.height) return;
  const rect = cell.getBoundingClientRect();
  const scaleX = frame.width / viewport.offsetWidth;
  const scaleY = frame.height / viewport.offsetHeight;
  const right = frame.left + (viewport.clientLeft + viewport.clientWidth) * scaleX;
  const bottom = frame.top + (viewport.clientTop + viewport.clientHeight) * scaleY;

  function shift(start: number, end: number, near: number, far: number, scale: number) {
    if (far <= near) return 0;
    const space = far - near - (end - start);
    // At high zoom the value can fit even when the whole button cannot.
    if (space < 0) return (start + end - near - far) / (2 * scale);
    const gap = Math.min(space / 2, 3 * scale);
    if (start < near + gap) return (start - near - gap) / scale;
    if (end > far - gap) return (end - far + gap) / scale;
    return 0;
  }

  viewport.scrollLeft += shift(rect.left, rect.right, corner.right, right, scaleX);
  viewport.scrollTop += shift(rect.top, rect.bottom, corner.bottom, bottom, scaleY);
}

function MatrixView({
  data,
  ask,
  readOnly,
}: ScientificProps & { data: NonNullable<ReturnType<typeof matrixData>> }) {
  const { rows, columns, values, min, max, missing } = data;
  const [cursor, setCursor] = useState({ x: 0, y: 0 });
  const [selection, select] = useState<Point>();
  const table = useRef<HTMLTableElement>(null);
  const moveFocus = useRef(false);
  const startRow = Math.floor(cursor.y / ROWS) * ROWS;
  const startCol = Math.floor(cursor.x / COLS) * COLS;
  const itemMenu = useItemMenu();
  useViewDetails({
    Rows:
      rows.length > ROWS
        ? startRow + 1 + '–' + Math.min(startRow + ROWS, rows.length) + ' of ' + rows.length
        : rows.length,
    Columns:
      columns.length > COLS
        ? startCol + 1 + '–' + Math.min(startCol + COLS, columns.length) + ' of ' + columns.length
        : columns.length,
    ...(missing ? { Missing: missing } : {}),
  });
  useLayoutEffect(() => {
    if (!moveFocus.current) return;
    const cell = table.current?.querySelector<HTMLButtonElement>('button[tabindex="0"]');
    if (cell) {
      cell.focus({ preventScroll: true });
      revealMatrixCell(cell);
    }
    moveFocus.current = false;
  }, [cursor]);

  function navigate(event: KeyboardEvent<HTMLButtonElement>, x: number, y: number) {
    switch (event.key) {
      case 'ArrowRight':
        x++;
        break;
      case 'ArrowLeft':
        x--;
        break;
      case 'ArrowUp':
        y--;
        break;
      case 'ArrowDown':
        y++;
        break;
      case 'Home':
        x = 0;
        if (event.ctrlKey) y = 0;
        break;
      case 'End':
        x = columns.length - 1;
        if (event.ctrlKey) y = rows.length - 1;
        break;
      case 'PageDown':
        y += ROWS;
        break;
      case 'PageUp':
        y -= ROWS;
        break;
      default:
        return;
    }
    event.preventDefault();
    event.stopPropagation();
    moveFocus.current = true;
    setCursor({
      x: Math.max(0, Math.min(x, columns.length - 1)),
      y: Math.max(0, Math.min(y, rows.length - 1)),
    });
  }
  const selected = selection && {
    row: rows[selection.y],
    column: columns[selection.x],
    value: values[selection.y][selection.x],
  };
  const low = min < 0 && max > 0 ? -Math.max(-min, max) : min;
  const high = min < 0 && max > 0 ? -low : max;
  const visibleColumns = columns.slice(startCol, startCol + COLS);
  return (
    <div className="br-a2ui-graph">
      <div className="br-a2ui-graph-bar">
        <span>
          {rows.length} × {columns.length}
        </span>
        {Number.isFinite(min) && (
          <div
            role="group"
            className="br-a2ui-graph-scale"
            aria-label={'Color scale from ' + low + ' to ' + high}
          >
            <span title={String(low)}>{compactNumber(low)}</span>
            <span
              className="br-a2ui-graph-gradient"
              style={{
                background:
                  'linear-gradient(to right, ' +
                  [
                    tint(low, min, max),
                    ...(low < 0 && high > 0 ? [tint(0, min, max)] : []),
                    tint(high, min, max),
                  ].join(', ') +
                  ')',
              }}
            />
            {low !== high && <span title={String(high)}>{compactNumber(high)}</span>}
          </div>
        )}
        {missing > 0 && (
          <span className="br-a2ui-graph-scale">
            <i className="br-a2ui-graph-missing" />
            {missing} missing
          </span>
        )}
      </div>
      <div className="br-a2ui-graph-bar">
        <Pager
          name="rows"
          length={rows.length}
          size={ROWS}
          start={startRow}
          go={(y) => setCursor({ ...cursor, y })}
        />
        <Pager
          name="columns"
          length={columns.length}
          size={COLS}
          start={startCol}
          go={(x) => setCursor({ ...cursor, x })}
        />
      </div>
      <PlotZoom>
        <table
          ref={table}
          aria-label="Heatmap"
          className="br-a2ui-graph-matrix"
          onFocus={({ target }) => {
            if (
              !moveFocus.current &&
              target instanceof HTMLButtonElement &&
              target.matches(':focus-visible')
            ) {
              revealMatrixCell(target);
            }
          }}
        >
          <thead>
            <tr>
              <th aria-label="Row labels" />
              {visibleColumns.map((c, i) => (
                <th
                  key={i}
                  scope="col"
                  aria-label={c}
                  {...inspectOnPress((event) => itemMenu(event, c, { column: c }))}
                >
                  <span title={c}>{preview(c, startCol + i)}</span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.slice(startRow, startRow + ROWS).map((row, i) => {
              const y = i + startRow;
              return (
                <tr key={y}>
                  <th
                    scope="row"
                    aria-label={row}
                    {...inspectOnPress((event) => itemMenu(event, row, { row }))}
                  >
                    <span title={row}>{preview(row, y)}</span>
                  </th>
                  {visibleColumns.map((col, j) => {
                    const x = j + startCol,
                      value = values[y][x];
                    const active = selection?.x === x && selection.y === y;
                    const label = [
                      row.length > DRAFT_LIMIT ? preview(row, y) : row,
                      col.length > DRAFT_LIMIT ? preview(col, x) : col,
                      value ?? 'No value',
                    ].join(' · ');
                    return (
                      <td key={x}>
                        <button
                          type="button"
                          aria-label={label}
                          title={label}
                          aria-pressed={active}
                          tabIndex={cursor.x === x && cursor.y === y ? 0 : -1}
                          className={value === null ? 'br-a2ui-graph-missing' : undefined}
                          style={
                            value === null ? undefined : { backgroundColor: tint(value, min, max) }
                          }
                          {...inspectOnPress((event) =>
                            itemMenu(event, [row, col, value ?? 'No value'].join(' · '), {
                              row,
                              column: col,
                              value,
                            })
                          )}
                          onKeyDown={(event) => navigate(event, x, y)}
                          onClick={() => {
                            setCursor({ x, y });
                            select(active ? undefined : { x, y });
                          }}
                        >
                          {compactNumber(value)}
                        </button>
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </PlotZoom>
      <Inspection
        ask={ask}
        readOnly={readOnly}
        question="What does this heatmap cell tell us?"
        context={selected}
      >
        {selected ? (
          <>
            <strong>{selected.row}</strong> · {selected.column} ·{' '}
            <strong>{selected.value ?? 'No value'}</strong>
          </>
        ) : (
          'Select a cell for its exact value. Use arrow keys to move.'
        )}
      </Inspection>
    </div>
  );
}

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
  return { nodes, edges, pairs };
}

type Model = NonNullable<ReturnType<typeof graphData>>;
const BOX = 132;
const TALL = 48;
const SIDE_GUTTER = 34;
const PIPELINE_GAP = 60;
const MAX_PIPELINE_BOX = 160;

// Collapse strongly connected components before assigning columns. Back edges
// stay visible in their column, without implying a false order inside a cycle.
function pipeline({ nodes, pairs }: Model, space: number) {
  const out = nodes.map(() => [] as number[]),
    incoming = nodes.map(() => [] as number[]);
  for (const [a, b] of pairs) {
    out[a].push(b);
    incoming[b].push(a);
  }
  const order: number[] = [],
    seen = new Set<number>();
  function visit(i: number) {
    if (seen.has(i)) return;
    seen.add(i);
    out[i].forEach(visit);
    order.push(i);
  }
  nodes.forEach((_, i) => visit(i));
  const groups = nodes.map(() => -1);
  function assign(i: number, id: number) {
    if (groups[i] >= 0) return;
    groups[i] = id;
    incoming[i].forEach((j) => assign(j, id));
  }
  order.reverse().forEach((i, id) => assign(i, id));
  const depth = nodes.map(() => 0);
  for (const i of order.sort((a, b) => groups[a] - groups[b]))
    for (const j of out[i]) {
      if (groups[j] !== groups[i])
        depth[groups[j]] = Math.max(depth[groups[j]], depth[groups[i]] + 1);
    }
  const columns = Array.from({ length: Math.max(...depth) + 1 }, () => [] as number[]);
  nodes.forEach((_, i) => columns[depth[groups[i]]].push(i));
  // Share spare space among columns. The compact layout keeps its old fit,
  // and the gap always has room for a link label and its arrowhead.
  const available = space - 2 * SIDE_GUTTER - (columns.length - 1) * PIPELINE_GAP;
  const nodeWidth = Math.max(
    BOX,
    Math.min(MAX_PIPELINE_BOX, Math.floor(available / columns.length))
  );
  const points: Point[] = [];
  const height = Math.max(...columns.map((c) => c.length));
  columns.forEach((col, x) =>
    col.forEach((i, y) => {
      points[i] = { x: x * (nodeWidth + PIPELINE_GAP), y: (y + (height - col.length) / 2) * 86 };
    })
  );
  return { points, nodeWidth };
}

// Degree selects the hub. Ring capacity follows the minimum distance needed
// for two labels, and neighboring vertices share the same angular ordering.
function network({ nodes, pairs }: Model): Point[] {
  const neighbors = nodes.map(() => new Set<number>());
  for (const [a, b] of pairs)
    if (a !== b) {
      neighbors[a].add(b);
      neighbors[b].add(a);
    }
  const byDegree = (a: number, b: number) => neighbors[b].size - neighbors[a].size || a - b;
  const order: number[] = [],
    seen = new Set<number>();
  function append(i: number) {
    if (!seen.has(i)) {
      seen.add(i);
      order.push(i);
    }
  }
  for (const seed of nodes.map((_, i) => i).sort(byDegree)) {
    if (seen.has(seed)) continue;
    const start = order.length;
    append(seed);
    for (let i = start; i < order.length; i++)
      [...neighbors[order[i]]].sort(byDegree).forEach(append);
  }
  const points: Point[] = [];
  points[order[0]] = { x: 0, y: 0 };
  let at = 1;
  for (let ring = 1; at < order.length; ring++) {
    const size = Math.min(ring * 6, order.length - at);
    for (let i = 0; i < size; i++) {
      const angle = (i * 2 * Math.PI) / size + (size === 2 || size % 2 ? 0 : Math.PI / size);
      points[order[at++]] = { x: Math.cos(angle) * ring * 164, y: Math.sin(angle) * ring * 104 };
    }
  }
  return points;
}

function layout(model: Model, directed: boolean, space: number) {
  const { points, nodeWidth } = directed
    ? pipeline(model, space)
    : { points: network(model), nodeWidth: BOX };
  const left = Math.min(...points.map((p) => p.x)),
    top = Math.min(...points.map((p) => p.y));
  for (const p of points) {
    p.x += nodeWidth / 2 + SIDE_GUTTER - left;
    p.y += 62 - top;
  }
  const width = Math.ceil(Math.max(...points.map((p) => p.x)) + nodeWidth / 2 + SIDE_GUTTER);
  const height = Math.ceil(Math.max(...points.map((p) => p.y)) + 66);
  return { points, width, height, nodeWidth };
}

function paths({ pairs }: Model, points: Point[], directed: boolean, nodeWidth: number) {
  const same = new Map<string, number[]>();
  pairs.forEach(([a, b], i) => {
    const key = Math.min(a, b) + '-' + Math.max(a, b);
    if (!same.has(key)) same.set(key, []);
    same.get(key)!.push(i);
  });
  const result: string[] = [];
  for (const links of same.values()) {
    links.forEach((index, i) => {
      const [a, b] = pairs[index];
      const { x, y } = points[a],
        end = points[b];
      const offset = (i - (links.length - 1) / 2) * Math.min(14, 42 / links.length);
      if (a === b) {
        const top = y - (directed ? TALL / 2 : 10),
          h = top - 32 - offset / 2;
        result[index] = `M${x - 9} ${top} C${x - 57} ${h} ${x + 57} ${h} ${x + 9} ${top}`;
      } else if (directed && x === end.x) {
        const side = y < end.y ? 1 : -1;
        const edge = x + (side * nodeWidth) / 2;
        const control = edge + side * (32 + offset / 2);
        result[index] = `M${edge} ${y} C${control} ${y} ${control} ${end.y} ${edge} ${end.y}`;
      } else if (directed) {
        const from = x + nodeWidth / 2,
          to = end.x - nodeWidth / 2;
        // Route a dependency skipping columns above them, outside the node boxes.
        result[index] =
          to - from > 100
            ? `M${from} ${y} h18 V${24 + offset} H${to - 18} V${end.y} H${to}`
            : `M${from} ${y + offset} C${from + 28} ${y + offset} ${to - 28} ${end.y + offset} ${to} ${end.y + offset}`;
      } else {
        const dx = end.x - x,
          dy = end.y - y;
        const bend = ((a < b ? 1 : -1) * offset * 1.7) / Math.hypot(dx, dy);
        const midX = (x + end.x) / 2 - dy * bend;
        const midY = (y + end.y) / 2 + dx * bend;
        result[index] = `M${x} ${y} Q${midX} ${midY} ${end.x} ${end.y}`;
      }
    });
  }
  return result;
}

// Long and intersecting labels remain in the connection inspector. Only
// place a label in the diagram when its link has an unambiguous midpoint.
function linkLabels(
  { pairs, edges }: Model,
  points: Point[],
  directed: boolean,
  nodeWidth: number
) {
  const placed: (Point & { text: string; index: number })[] = [];
  if (edges.length > 24) return placed;
  pairs.forEach(([a, b], index) => {
    const { label, weight } = edges[index];
    const text = label || (weight !== undefined ? compactNumber(weight) : '');
    if (!text || a === b || text.length > (directed ? 6 : 10)) return;
    const from = points[a],
      to = points[b];
    if (directed && to.x - from.x !== nodeWidth + PIPELINE_GAP) return;
    if (pairs.some(([c, d], i) => index !== i && ((a === c && b === d) || (a === d && b === c))))
      return;
    const x = (from.x + to.x) / 2,
      y = (from.y + to.y) / 2;
    if (placed.some((p) => Math.abs(p.x - x) < 90 && Math.abs(p.y - y) < 28)) return;
    if (!directed && points.some((p) => Math.abs(p.x - x) < 60 && Math.abs(p.y - y) < 48)) return;
    placed.push({ x, y, text, index });
  });
  return placed;
}

const colors = [
  'var(--text-info)',
  'var(--text-warning)',
  'var(--text-success)',
  'var(--text-accent)',
  'var(--text-muted)',
];
function GraphView({
  model,
  ask,
  readOnly,
  directed,
}: ScientificProps & { model: Model; directed: boolean }) {
  const { nodes, edges, pairs } = model;
  const viewport = useRef<HTMLDivElement>(null);
  const [space, setSpace] = useState(540);
  const pipelineSpace = directed ? space : 0;
  const { points, width, height, nodeWidth } = useMemo(
    () => layout(model, directed, pipelineSpace),
    [model, directed, pipelineSpace]
  );
  const curves = useMemo(
    () => paths(model, points, directed, nodeWidth),
    [model, points, directed, nodeWidth]
  );
  const labels = useMemo(
    () => linkLabels(model, points, directed, nodeWidth),
    [model, points, directed, nodeWidth]
  );
  const [zoom, setZoom] = useState<number>();
  const [focus, setFocus] = useState(0);
  const [node, setNode] = useState<number>();
  const [edge, setEdge] = useState<number>();
  const [hover, setHover] = useState<number>();
  const pan = useRef<Point | undefined>(undefined);
  const marker = useId().replace(/[^a-zA-Z0-9_-]/g, '') + '-direction';
  const fit = Math.min(space / width, 390 / height, 1);
  const scale = zoom ?? Math.max(0.82, fit);
  const stageWidth = Math.max(space, width * scale);
  const stageHeight = Math.max(172, Math.min(390, height * scale));
  const offsetX = (stageWidth - width * scale) / 2;
  const offsetY = Math.max(0, (stageHeight - height * scale) / 2);
  const selected = node === undefined ? undefined : nodes[node];
  const connection = edge === undefined ? undefined : edges[edge];
  const groups = Array.from(new Set(nodes.map((n) => n.group)));
  const groupMap = new Map(groups.map((g, i) => [g, i]));
  const hasGroup = groups.some((g) => g !== undefined);
  const groupInk = (group?: string) => colors[groupMap.get(group)! % colors.length];
  const arrow = directed ? ' → ' : ' — ';
  const linked = pairs.flatMap(([a, b], i) => (a === node || b === node ? [i] : []));
  const active = hover ?? node;
  const itemMenu = useItemMenu();
  const zoomLabel = Number((scale * 100).toPrecision(3)) + '%';
  useViewDetails({
    Zoom: zoomLabel,
    Nodes: nodes.length,
    [directed ? 'Directed links' : 'Links']: edges.length,
  });

  useLayoutEffect(() => {
    const box = viewport.current;
    if (!box || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry.contentRect.width) setSpace(entry.contentRect.width);
    });
    observer.observe(box);
    return () => observer.disconnect();
  }, []);
  const center = points[node ?? focus];
  const lastView = useRef<{ scale: number; space: number } | undefined>(undefined);
  useLayoutEffect(() => {
    const box = viewport.current;
    if (!box || (lastView.current?.scale === scale && lastView.current.space === space)) return;
    lastView.current = { scale, space };
    box.scrollLeft = offsetX + center.x * scale - space / 2;
    box.scrollTop = offsetY + center.y * scale - stageHeight / 2;
  }, [scale, space, center.x, center.y, offsetX, offsetY, stageHeight]);

  function choose(i: number) {
    setNode(i === node ? undefined : i);
    setFocus(i);
    setEdge(undefined);
  }

  function navigate(event: KeyboardEvent<HTMLButtonElement>, i: number) {
    const deltas: Record<string, number> = {
      ArrowRight: 1,
      ArrowDown: 1,
      ArrowUp: -1,
      ArrowLeft: -1,
      Home: -nodes.length,
      End: nodes.length,
    };
    if (!Object.prototype.hasOwnProperty.call(deltas, event.key)) return;
    event.preventDefault();
    const next = Math.max(0, Math.min(nodes.length - 1, i + deltas[event.key]));
    setFocus(next);
    viewport.current?.querySelectorAll<HTMLButtonElement>('.br-a2ui-graph-node')[next]?.focus();
  }
  const pair = edge === undefined ? undefined : pairs[edge];
  function nodeDetails(i: number) {
    const { label, group } = nodes[i];
    const connections =
      i === node ? linked.length : pairs.filter(([a, b]) => a === i || b === i).length;
    return {
      label,
      ...(group ? { group } : {}),
      connections,
    };
  }
  function linkDetails(i: number) {
    const [a, b] = pairs[i];
    const { label, weight } = edges[i];
    return {
      source: nodes[a].label,
      target: nodes[b].label,
      ...(label ? { label } : {}),
      ...(weight !== undefined ? { weight } : {}),
    };
  }
  function linkMenu(event: MouseEvent, i: number) {
    const detail = linkDetails(i);
    const text = [
      detail.source + arrow + detail.target,
      detail.label,
      detail.weight !== undefined ? 'Weight ' + detail.weight : undefined,
    ]
      .filter(Boolean)
      .join(' · ');
    itemMenu(event, text, detail);
  }
  const context =
    edge !== undefined ? linkDetails(edge) : node !== undefined ? nodeDetails(node) : undefined;
  return (
    <div className="br-a2ui-graph">
      <div className="br-a2ui-graph-bar">
        <span>
          {nodes.length} {nodes.length === 1 ? 'node' : 'nodes'} · {edges.length}{' '}
          {directed ? 'directed ' : ''}
          {edges.length === 1 ? 'link' : 'links'}
        </span>
        <div className="br-a2ui-graph-controls">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label="Zoom out"
            disabled={scale <= fit * 0.65}
            onClick={() => setZoom(Math.max(fit * 0.65, scale / 1.35))}
          >
            −
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            aria-label="Reset zoom"
            onClick={() => setZoom(undefined)}
          >
            {zoomLabel}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label="Zoom in"
            disabled={scale >= 2.5}
            onClick={() => setZoom(Math.min(2.5, scale * 1.35))}
          >
            +
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label="Fit graph"
            onClick={() => setZoom(fit)}
          >
            <Maximize2 aria-hidden />
          </Button>
        </div>
      </div>
      <div
        ref={viewport}
        className="br-a2ui-graph-scroll br-a2ui-graph-map"
        role="group"
        aria-label={directed ? 'Directed pipeline' : 'Network'}
        style={{ height: stageHeight }}
        onPointerDown={(event) => {
          if (
            event.pointerType !== 'mouse' ||
            event.ctrlKey ||
            event.button !== 0 ||
            (event.target as Element).closest('button')
          )
            return;
          const box = event.currentTarget;
          box.setPointerCapture(event.pointerId);
          pan.current = { x: box.scrollLeft + event.clientX, y: box.scrollTop + event.clientY };
        }}
        onPointerMove={(event) => {
          if (!pan.current || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
          event.currentTarget.scrollLeft = pan.current.x - event.clientX;
          event.currentTarget.scrollTop = pan.current.y - event.clientY;
        }}
        onLostPointerCapture={() => {
          pan.current = undefined;
        }}
      >
        <div
          style={{
            position: 'relative',
            width: stageWidth,
            height: Math.max(height * scale, stageHeight),
            overflow: 'hidden',
          }}
        >
          <div
            className="br-a2ui-graph-world"
            style={{
              width,
              height,
              transform: 'translate(' + offsetX + 'px, ' + offsetY + 'px) scale(' + scale + ')',
            }}
          >
            <svg aria-hidden="true" width={width} height={height} className="br-a2ui-graph-links">
              {directed && (
                <defs>
                  <marker
                    id={marker}
                    viewBox="0 0 10 10"
                    refX="10"
                    refY="5"
                    markerWidth="8"
                    markerHeight="8"
                    markerUnits="userSpaceOnUse"
                    orient="auto"
                  >
                    <path d="M0 0 L10 5 L0 10 Z" fill="var(--text-muted)" />
                  </marker>
                </defs>
              )}
              {curves.map((d, i) => {
                const [a, b] = pairs[i];
                const highlight = edge !== undefined ? edge === i : active === a || active === b;
                return (
                  <path
                    key={i}
                    d={d}
                    fill="none"
                    markerEnd={directed ? 'url(#' + marker + ')' : undefined}
                    className="br-a2ui-graph-link"
                    {...inspectOnPress((event) => linkMenu(event, i))}
                    data-state={highlight ? 'active' : active !== undefined ? 'muted' : 'rest'}
                  />
                );
              })}
            </svg>
            {labels.map(({ x, y, text, index }) => (
              <span
                key={index}
                aria-hidden="true"
                className="br-a2ui-graph-link-label"
                {...inspectOnPress((event) => linkMenu(event, index))}
                style={{ left: x, top: y, maxWidth: directed ? 44 : 72 }}
              >
                {text}
              </span>
            ))}
            {nodes.map((n, i) => {
              const group = groupMap.get(n.group)!;
              return (
                <button
                  key={n.id}
                  type="button"
                  className="br-a2ui-graph-node"
                  data-pipeline={directed}
                  aria-label={n.label + (n.group ? ' · ' + n.group : '')}
                  aria-pressed={node === i}
                  title={n.label}
                  tabIndex={i === focus ? 0 : -1}
                  style={
                    {
                      left: points[i].x,
                      top: points[i].y,
                      width: nodeWidth,
                      height: TALL,
                      '--node-ink': groupInk(n.group),
                    } as CSSProperties
                  }
                  {...inspectOnPress((event) => {
                    const detail = nodeDetails(i);
                    const text = [
                      detail.label,
                      detail.group,
                      detail.connections + (detail.connections === 1 ? ' link' : ' links'),
                    ]
                      .filter(Boolean)
                      .join(' · ');
                    itemMenu(event, text, detail);
                  })}
                  onMouseEnter={() => setHover(i)}
                  onMouseLeave={() => setHover(undefined)}
                  onFocus={() => setFocus(i)}
                  onKeyDown={(event) => navigate(event, i)}
                  onClick={() => choose(i)}
                >
                  <span aria-hidden="true" className="br-a2ui-graph-glyph">
                    {hasGroup ? group + 1 : ''}
                  </span>
                  <span className="br-a2ui-graph-name">{preview(n.label, i)}</span>
                </button>
              );
            })}
          </div>
        </div>
      </div>
      {hasGroup && (
        <div role="group" className="br-a2ui-graph-groups" aria-label="Node groups">
          {groups.map((g, i) => (
            <span key={i}>
              <b style={{ '--node-ink': groupInk(g) } as CSSProperties}>{i + 1}</b>
              {g ?? 'Ungrouped'}
            </span>
          ))}
        </div>
      )}
      {node !== undefined && linked.length > 0 && (
        <label className="br-a2ui-graph-picker">
          <span>Inspect</span>
          <select
            {...inspectOnPress(edge !== undefined ? (event) => linkMenu(event, edge) : undefined)}
            value={edge ?? ''}
            onChange={(event) =>
              setEdge(event.target.value === '' ? undefined : Number(event.target.value))
            }
          >
            <option value="">
              {preview(nodes[node].label, node)} · {linked.length}{' '}
              {linked.length === 1 ? 'link' : 'links'}
            </option>
            {linked.map((i) => {
              const [a, b] = pairs[i];
              const e = edges[i];
              const long =
                nodes[a].label.length + nodes[b].label.length + (e.label?.length ?? 0) >
                PREVIEW_LENGTH;
              return (
                <option key={i} value={i}>
                  {long ? 'Link ' + (i + 1) + ' · ' : ''}
                  {preview(nodes[a].label, a)}
                  {arrow}
                  {preview(nodes[b].label, b)}
                  {e.label ? ' · ' + preview(e.label, i) : ''}
                  {e.weight !== undefined ? ' · Weight ' + e.weight : ''}
                </option>
              );
            })}
          </select>
        </label>
      )}
      <Inspection
        context={context}
        question={
          connection ? 'How should I interpret this connection?' : 'What is the role of this node?'
        }
        ask={ask}
        readOnly={readOnly}
      >
        {connection && pair ? (
          <>
            <strong>
              {nodes[pair[0]].label}
              {arrow}
              {nodes[pair[1]].label}
            </strong>
            {connection.label ? ' · ' + connection.label : ''}
            {connection.weight !== undefined ? ' · Weight ' + connection.weight : ''}
          </>
        ) : selected ? (
          <>
            <strong>{selected.label}</strong>
            {selected.group ? ' · ' + selected.group : ''} · {linked.length}{' '}
            {linked.length === 1 ? 'link' : 'links'}
          </>
        ) : (
          'Select a node to inspect its links. Use arrow keys to move.'
        )}
      </Inspection>
    </div>
  );
}

function GraphPlot(props: ScientificProps & { directed: boolean }) {
  const model = useMemo(() => graphData(props.component), [props.component]);
  if (!model) return <p className="br-a2ui-graph-empty">No valid graph to display.</p>;
  return (
    <GraphView
      {...props}
      key={JSON.stringify([props.component.id, model.nodes.map((n) => n.id), model.pairs])}
      model={model}
    />
  );
}

export function NetworkGraph(props: ScientificProps) {
  return <GraphPlot {...props} directed={false} />;
}
export function PipelineGraph(props: ScientificProps) {
  return <GraphPlot {...props} directed />;
}
