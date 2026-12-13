import { memo, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent } from 'react';
import { ArrowDown, ArrowUp, ChevronLeft, ChevronRight } from '../../components/icons/app-icons';
import { Button } from '../../components/ui/button';
import { record } from '../data';
import type { Component, ScientificProps } from '../protocol';
import { inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import { PlotZoom, revealPlotPoint } from './PlotZoom';
import './StatPlots.css';

const LIMIT = 10_000;
const PAGE = 12;
const P_AXIS = '−log₁₀(p)';
const FOLD_AXIS = 'log₂ fold change';
const TOO_MANY = 'This plot supports up to 10,000 observations.';
const DASH = [undefined, '7 4', '2 3', '8 3 2 3'];
const COLORS = [
  'var(--text-info)',
  'var(--text-accent)',
  'var(--text-success)',
  'var(--text-warning)',
  'var(--text-default)',
  'var(--text-subtle)',
];

type SymbolKind = 'circle' | 'diamond' | 'triangle' | 'line' | 'censor';
type Key = { label: string; color: number; shape: SymbolKind; first?: number; alternate?: number };
type Mark = Key & {
  x: number;
  y: number;
  values: string[];
  context: Record<string, number | string | boolean>;
};
type Tick = [number, string];
type Plot = {
  name: string;
  note: string;
  columns: string[];
  points: Mark[];
  legend: Key[];
  xTitle: string;
  yTitle: string;
  xticks: Tick[];
  yticks: Tick[];
  rules: { vertical?: number[]; horizontal?: number };
  omitted?: string;
};

const finite = (n: unknown): n is number => typeof n === 'number' && Number.isFinite(n);
const probability = (p: unknown): p is number => finite(p) && p >= 0 && p <= 1;
const named = (s: unknown): s is string => typeof s === 'string' && !!s.trim();
function compact(n: number) {
  const rounded = Number(n.toPrecision(4));
  if (!Number.isFinite(rounded)) return n.toExponential(3);
  return String(rounded).length > 8 ? n.toExponential(2) : String(rounded);
}
const short = (label: string) =>
  label.length > 160 ? label.slice(0, 160).replace(/[\ud800-\udbff]$/, '') + '…' : label;
const color = (i: number) => COLORS[i % COLORS.length];
const dash = (i: number) => DASH[i % DASH.length];

function ticks(max: number, symmetric = false): Tick[] {
  return Array.from({ length: 5 }, (_, i) => {
    const pos = i / 4;
    return [pos, compact(max * (symmetric ? pos * 2 - 1 : pos))];
  });
}

// A reported zero has no finite log transform. Give it its own labeled band
// above the highest finite scale value, including when the threshold is zero.
function probabilities(points: { pValue: number }[], threshold: number) {
  let max = 1;
  let zero = false;
  for (const p of [threshold, ...points.map((row) => row.pValue)]) {
    if (p === 0) zero = true;
    else max = Math.max(max, -Math.log10(p));
  }
  const step = Math.pow(10, Math.floor(Math.log10(max / 4)));
  const top = Math.ceil(max / (4 * step)) * 4 * step;
  const range = zero ? 0.8 : 1;
  const yticks: Tick[] = ticks(top).map(([pos, text]) => [pos * range, text]);
  if (zero) yticks.push([1, '∞']);
  const y = (p: number) => (p === 0 ? 1 : (-Math.log10(p) / top) * range);
  return {
    y,
    yticks,
    horizontal: y(threshold),
    note: zero ? ' Reported zeros are shown at ∞.' : '',
  };
}

const logP = (p: number) => (p === 0 ? '∞' : compact(-Math.log10(p)));
function skipped(count: number) {
  return count
    ? `${count} invalid ${count === 1 ? 'point was' : 'points were'} omitted.`
    : undefined;
}

function volcano(c: Component): Plot | string {
  const { points, foldChangeThreshold: fold = 1, pThreshold: threshold = 0.05 } = c;
  if (!finite(fold) || fold < 0 || !probability(threshold)) {
    return 'Use a nonnegative fold change threshold and a p threshold between 0 and 1.';
  }
  if (!Array.isArray(points) || !points.length) return 'No fold changes to plot.';
  if (points.length > LIMIT) return TOO_MANY;
  const rows = points
    .filter(
      (p): p is { label: string; log2FoldChange: number; pValue: number } =>
        record(p) && named(p.label) && finite(p.log2FoldChange) && probability(p.pValue)
    )
    .sort((a, b) => a.log2FoldChange - b.log2FoldChange);
  if (!rows.length)
    return 'Each point needs a label, log₂ fold change and p-value between 0 and 1.';
  const extent = rows.reduce((n, row) => Math.max(n, Math.abs(row.log2FoldChange)), fold) || 1;
  const x = (n: number) => (n / extent + 1) / 2;
  const scale = probabilities(rows, threshold);
  const keys: Key[] = [
    { label: 'Negative', color: 0, shape: 'diamond' },
    { label: 'Other', color: 5, shape: 'circle' },
    { label: 'Positive', color: 1, shape: 'triangle' },
  ];
  const counts = [0, 0, 0];
  const marks = rows.map(({ label, log2FoldChange, pValue }) => {
    const passes = pValue <= threshold && Math.abs(log2FoldChange) >= fold;
    const group = passes ? Math.sign(log2FoldChange) + 1 : 1;
    const key = keys[group];
    counts[group]++;
    return {
      ...key,
      x: x(log2FoldChange),
      y: scale.y(pValue),
      label,
      values: [String(log2FoldChange), String(pValue), logP(pValue), key.label],
      context: {
        Feature: label,
        [FOLD_AXIS]: log2FoldChange,
        'p-value': pValue,
        [P_AXIS]: logP(pValue),
        Class: key.label,
      },
    };
  });
  return {
    name: 'Volcano plot',
    xTitle: FOLD_AXIS,
    yTitle: P_AXIS,
    note: `|log₂ fold change| ≥ ${fold} and p ≤ ${threshold}.${scale.note}`,
    columns: ['Feature', FOLD_AXIS, 'p-value', P_AXIS, 'Class'],
    xticks: ticks(extent, true),
    yticks: scale.yticks,
    rules: { vertical: fold ? [x(-fold), x(fold)] : [0.5], horizontal: scale.horizontal },
    legend: keys.map((key, i) => ({ ...key, label: `${key.label} · ${counts[i]}` })),
    points: marks,
    omitted: skipped(points.length - rows.length),
  };
}

type Locus = { label: string; chromosome: string; position: number; pValue: number };
const natural = new Intl.Collator('en', { numeric: true });
function chromosomeName(value: string) {
  const name = value.trim().replace(/^chr/i, '') || value.trim();
  return /^(x|y|mt|m)$/i.test(name) ? name.toUpperCase() : name;
}
function chromosomeOrder(name: string) {
  if (/^[0-9]+$/.test(name)) return 0;
  if (name === 'X') return 1;
  if (name === 'Y') return 2;
  return name === 'M' || name === 'MT' ? 3 : 4;
}

function manhattan(c: Component): Plot | string {
  const { points, threshold = 5e-8 } = c;
  if (!probability(threshold)) return 'Use a p threshold between 0 and 1.';
  if (!Array.isArray(points) || !points.length) return 'No chromosome positions to plot.';
  if (points.length > LIMIT) return TOO_MANY;
  const rows = points.filter(
    (p): p is Locus =>
      record(p) &&
      named(p.label) &&
      named(p.chromosome) &&
      finite(p.position) &&
      p.position >= 0 &&
      probability(p.pValue)
  );
  if (!rows.length)
    return 'Each point needs a feature, chromosome, nonnegative position and valid p-value.';
  const groups = new Map<string, Locus[]>();
  for (const row of rows) {
    const name = chromosomeName(row.chromosome);
    const group = groups.get(name) ?? [];
    group.push(row);
    groups.set(name, group);
  }
  const spans = [...groups]
    .sort(([a], [b]) => chromosomeOrder(a) - chromosomeOrder(b) || natural.compare(a, b))
    .map(([name, loci]) => {
      loci.sort((a, b) => a.position - b.position);
      const min = loci[0].position;
      return { name, loci, min, span: loci[loci.length - 1].position - min };
    });
  // Normalize before adding offsets so even very large coordinates remain finite.
  const longest = spans.reduce((n, group) => Math.max(n, group.span), 0) || 1;
  const gap = 0.08;
  const total = spans.reduce((n, group) => n + group.span / longest + gap, 0);
  const scale = probabilities(rows, threshold);
  const xticks: Tick[] = [];
  const marks: Mark[] = [];
  let offset = gap / 2;
  let hits = 0;
  spans.forEach(({ name, min, span, loci }, i) => {
    xticks.push([(offset + span / longest / 2) / total, name]);
    for (const { position, chromosome, label, pValue } of loci) {
      const pass = pValue <= threshold;
      if (pass) hits++;
      marks.push({
        x: (offset + (position - min) / longest) / total,
        y: scale.y(pValue),
        label,
        color: pass ? 1 : i % 2 ? 2 : 0,
        shape: pass ? 'diamond' : 'circle',
        values: [chromosome, String(position), String(pValue), logP(pValue), pass ? 'Yes' : 'No'],
        context: {
          Feature: label,
          Chromosome: chromosome,
          Position: position,
          'p-value': pValue,
          [P_AXIS]: logP(pValue),
          'Meets cutoff': pass ? 'Yes' : 'No',
        },
      });
    }
    offset += span / longest + gap;
  });
  return {
    name: 'Manhattan plot',
    xTitle: 'Chromosome',
    yTitle: P_AXIS,
    note: `p ≤ ${threshold}. Chromosomes span their observed positions.${scale.note}`,
    columns: ['Feature', 'Chromosome', 'Position', 'p-value', P_AXIS, 'Meets cutoff'],
    xticks,
    yticks: scale.yticks,
    rules: { horizontal: scale.horizontal },
    legend: [
      { label: `Meets cutoff · ${hits}`, color: 1, shape: 'diamond' },
      { label: `Above cutoff · ${marks.length - hits}`, color: 0, alternate: 2, shape: 'circle' },
    ],
    points: marks,
    omitted: skipped(points.length - rows.length),
  };
}

type Step = { time: number; survival: number; censored?: boolean; atRisk?: number };
function validStep(p: unknown): p is Step {
  return (
    record(p) &&
    finite(p.time) &&
    p.time >= 0 &&
    probability(p.survival) &&
    (p.censored === undefined || typeof p.censored === 'boolean') &&
    (p.atRisk === undefined ||
      (finite(p.atRisk) && Number.isSafeInteger(p.atRisk) && p.atRisk >= 0))
  );
}

function survival(c: Component): Plot | string {
  if (!Array.isArray(c.series) || !c.series.length) return 'No survival estimates to plot.';
  if (c.series.length > 256) return 'This plot supports up to 256 series.';
  let total = 0;
  let end = 0;
  const points: Mark[] = [];
  const legend: Key[] = [];
  for (const group of c.series) {
    if (
      !record(group) ||
      !named(group.label) ||
      !Array.isArray(group.points) ||
      !group.points.length
    )
      continue;
    total += group.points.length;
    if (total > LIMIT) return TOO_MANY;
    // Never bridge an invalid observation with an invented survival interval.
    if (!group.points.every(validStep)) continue;
    const steps: Step[] = group.points;
    if (
      steps.some(
        (p, i) => i > 0 && (p.time < steps[i - 1].time || p.survival > steps[i - 1].survival)
      )
    )
      continue;
    const label = group.label;
    const color = legend.length;
    legend.push({ label, color, shape: 'line', first: points.length });
    for (const { time, survival, censored, atRisk } of steps) {
      end = Math.max(end, time);
      points.push({
        x: time,
        y: survival,
        label,
        color,
        shape: censored ? 'censor' : 'circle',
        values: [
          String(time),
          String(survival),
          censored === undefined ? '—' : censored ? 'Yes' : 'No',
          String(atRisk ?? '—'),
        ],
        context: {
          Series: label,
          Time: time,
          Survival: survival,
          ...(censored !== undefined && { Censored: censored ? 'Yes' : 'No' }),
          ...(atRisk !== undefined && { 'At risk': atRisk }),
        },
      });
    }
  }
  if (!points.length)
    return 'Supply complete series with ordered, nonnegative times and nonincreasing survival probabilities between 0 and 1.';
  const missing = c.series.length - legend.length;
  for (const p of points) p.x /= end || 1;
  if (points.some((p) => p.shape === 'censor'))
    legend.push({ label: 'Censored', color: 4, shape: 'censor' });
  return {
    name: 'Kaplan–Meier plot',
    xTitle: 'Time',
    yTitle: 'Survival probability',
    note: 'Steps follow the supplied estimates. A dash means the value was not reported.',
    columns: ['Series', 'Time', 'Survival', 'Censored', 'At risk'],
    xticks: ticks(end || 1),
    yticks: ticks(1).map(([pos]) => [pos, pos * 100 + '%']),
    rules: {},
    points,
    legend,
    omitted: missing
      ? `${missing} incomplete or invalid series omitted. Check time order and make sure survival never increases.`
      : undefined,
  };
}

function symbol(shape: SymbolKind, r: number) {
  switch (shape) {
    case 'triangle':
      return `m0,-${r}l${r},${r * 2}h-${r * 2}Z`;
    case 'diamond':
      return `m0,-${r}l${r},${r}l-${r},${r}l-${r},-${r}Z`;
    case 'censor':
      return 'm-4,0h8m-4,-5v10';
    case 'line':
      return 'm-10,0h20';
    case 'circle':
      return `m-${r},0a${r},${r} 0 1,0 ${2 * r},0a${r},${r} 0 1,0 -${2 * r},0`;
  }
}

function KeyMark({ item }: { item: Key }) {
  const stroke = item.shape === 'line' || item.shape === 'censor';
  const width = item.shape === 'line' ? 22 : 12;
  return (
    <svg width={width} height="12" aria-hidden="true">
      <path
        d={`M${width / 2},6` + symbol(item.shape, 4)}
        fill={stroke ? 'none' : color(item.color)}
        stroke={stroke ? color(item.color) : 'none'}
        strokeWidth="2"
        strokeDasharray={item.shape === 'line' ? dash(item.color) : undefined}
      />
    </svg>
  );
}

function layout(width: number, plot: Plot) {
  const height = Math.round(Math.min(340, Math.max(246, width * 0.52)));
  const left = 52;
  const right = width - 28;
  const bottom = height - 48;
  const x = (v: number) => Math.round((left + v * (right - left)) * 100) / 100;
  const y = (v: number) => Math.round((bottom - v * (bottom - 16)) * 100) / 100;
  const coords = plot.points.map((p) => [x(p.x), y(p.y)]);
  const labels: Tick[] = [];
  let previous = 0;
  for (const [pos, text] of plot.xticks) {
    const value = plot.xTitle === 'Chromosome' && text.length > 8 ? text.slice(0, 6) + '…' : text;
    const half = value.length * 4.5;
    const center = Math.min(width - half - 2, Math.max(half + 2, x(pos)));
    if (center - half < previous) continue;
    labels.push([center, value]);
    previous = center + half + 10;
  }
  return { height, width, left, right, bottom, x, y, coords, labels };
}

type Layout = ReturnType<typeof layout>;

// One path per symbol and ink, rather than a DOM node per observation. Hit
// testing and the accessible table retain the original, unrounded values.
const Drawing = memo(function Drawing({
  plot,
  box,
  series,
}: {
  plot: Plot;
  box: Layout;
  series?: number;
}) {
  const { left, right, bottom, x, y, coords, labels } = box;
  const curves = plot.legend.filter((entry) => entry.shape === 'line');
  const paths = new Map<string, { shape: SymbolKind; color: number; parts: string[] }>();
  const radius = plot.points.length > 1500 ? 2 : plot.points.length > 300 ? 3 : 4;
  for (let i = 0; i < plot.points.length; i++) {
    const p = plot.points[i];
    const key = p.shape + p.color;
    if (!paths.has(key)) paths.set(key, { shape: p.shape, color: p.color, parts: [] });
    const r = curves.length ? 2 : p.shape === 'circle' ? radius : radius + 1;
    paths.get(key)!.parts.push('M' + coords[i].join(',') + symbol(p.shape, r));
  }
  return (
    <>
      {plot.yticks.map(([v, text]) => (
        <g key={v}>
          <line className="br-stat-grid" x1={left} x2={right} y1={y(v)} y2={y(v)} />
          <text x={left - 8} y={y(v) + 4} textAnchor="end">
            {text}
          </text>
        </g>
      ))}
      {labels.map(([pos, text]) => (
        <g key={pos}>
          <line className="br-stat-baseline" x1={pos} x2={pos} y1={bottom} y2={bottom + 4} />
          <text x={pos} y={bottom + 20} textAnchor="middle">
            {text}
          </text>
        </g>
      ))}
      <line className="br-stat-baseline" x1={left} x2={right} y1={bottom} y2={bottom} />
      <text className="br-stat-title" x={(left + right) / 2} y={bottom + 41} textAnchor="middle">
        {plot.xTitle}
      </text>
      {plot.rules.vertical?.map((v, i) => (
        <line key={i} className="br-stat-rule" x1={x(v)} x2={x(v)} y1={16} y2={bottom} />
      ))}
      {plot.rules.horizontal !== undefined && (
        <line
          className="br-stat-rule"
          x1={left}
          x2={right}
          y1={y(plot.rules.horizontal)}
          y2={y(plot.rules.horizontal)}
        />
      )}
      {curves.map(({ color: ink, first = 0 }, i) => {
        const end = curves[i + 1]?.first ?? coords.length;
        const steps = ['M' + coords[first].join(',')];
        for (let j = first + 1; j < end; j++) steps.push('H' + coords[j][0] + 'V' + coords[j][1]);
        return (
          <path
            key={i}
            className="br-stat-curve"
            fill="none"
            stroke={color(ink)}
            strokeWidth={series === ink ? 3 : 2.25}
            opacity={series === undefined || series === ink ? 1 : 0.4}
            strokeDasharray={dash(ink)}
            d={steps.join('')}
          />
        );
      })}
      {[...paths.entries()]
        .sort(([, a], [, b]) => Number(b.shape === 'circle') - Number(a.shape === 'circle'))
        .map(([key, item]) => (
          <path
            key={key}
            className={'br-stat-' + item.shape}
            d={item.parts.join('')}
            opacity={series === undefined || series === item.color ? 1 : 0.4}
            fill={item.shape === 'censor' ? 'none' : color(item.color)}
            stroke={item.shape === 'censor' ? color(item.color) : 'none'}
            strokeWidth="1.75"
          />
        ))}
    </>
  );
});

function nearest(e: MouseEvent<HTMLElement>, box: Layout) {
  const bounds = e.currentTarget.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return -1;
  // Compare in screen pixels so the target area does not triple at 300% zoom.
  const x = e.clientX - bounds.left;
  const y = e.clientY - bounds.top;
  const sx = bounds.width / box.width;
  const sy = bounds.height / box.height;
  let best = 22 * 22;
  let hit = -1;
  for (let i = 0; i < box.coords.length; i++) {
    const [px, py] = box.coords[i];
    const dist = (x - px * sx) ** 2 + (y - py * sy) ** 2;
    if (dist < best) {
      best = dist;
      hit = i;
    }
  }
  return hit;
}

function describePoint(plot: Plot, point: Mark) {
  return [point.label, ...point.values.map((v, i) => plot.columns[i + 1] + ' ' + v)].join(', ');
}

type Sort = { column: string; direction: 'ascending' | 'descending' };

function comparePoints(a: Mark, b: Mark, { column, direction }: Sort) {
  const left = a.context[column];
  const right = b.context[column];
  if (left === undefined || right === undefined)
    return Number(left === undefined) - Number(right === undefined);
  const order = direction === 'ascending' ? 1 : -1;
  // The displayed log is rounded. Sort on raw probability in reverse order.
  if (column === P_AXIS)
    return order * (Number(b.context['p-value']) - Number(a.context['p-value']));
  if (column === 'Chromosome') {
    const x = chromosomeName(String(left));
    const y = chromosomeName(String(right));
    return order * (chromosomeOrder(x) - chromosomeOrder(y) || natural.compare(x, y));
  }
  if (typeof left === 'number' && typeof right === 'number') return order * (left - right);
  return order * natural.compare(String(left), String(right));
}

function FigureData({
  plot,
  selected,
  pick,
}: {
  plot: Plot;
  selected: number;
  pick: (index: number) => void;
}) {
  const itemMenu = useItemMenu();
  const disclosure = useRef<HTMLDetailsElement>(null);
  const [sort, setSort] = useState<Sort>();
  const [start, setStart] = useState(0);
  const [filter, setFilter] = useState('');
  const indices = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const matches = new Map<string, boolean>();
    const rows = plot.points.flatMap((p, i) => {
      if (!matches.has(p.label)) matches.set(p.label, !q || p.label.toLowerCase().includes(q));
      return matches.get(p.label) ? [i] : [];
    });
    return sort ? rows.sort((a, b) => comparePoints(plot.points[a], plot.points[b], sort)) : rows;
  }, [filter, plot, sort]);
  const offset = start >= indices.length ? 0 : start;
  const page = indices.slice(offset, offset + PAGE);
  const range = indices.length
    ? `${offset + 1}–${offset + page.length} of ${indices.length}`
    : 'No matches';
  // The browser queues toggle events. Read the live disclosure state when
  // the user asks, including in the same task as opening or closing the table.
  useViewDetails(() =>
    disclosure.current?.open
      ? {
          'Figure data': range,
          ...(filter.trim() && { 'Filtered by': 'Label' }),
          ...(sort && { 'Sorted by': `${sort.column} (${sort.direction})` }),
        }
      : {}
  );
  return (
    <details className="br-stat-data" ref={disclosure}>
      <summary>View figure data ({plot.points.length})</summary>
      <div className="br-stat-tools">
        <input
          type="search"
          aria-label="Find a label"
          placeholder="Find a label"
          value={filter}
          onChange={(e) => {
            setFilter(e.currentTarget.value);
            setStart(0);
          }}
        />
        <div className="br-stat-pages">
          <Button
            type="button"
            size="sm"
            shape="round"
            variant="ghost"
            aria-label="Previous page"
            disabled={!offset}
            onClick={() => setStart(offset - PAGE)}
          >
            <ChevronLeft />
          </Button>
          <span aria-live="polite">{range}</span>
          <Button
            type="button"
            size="sm"
            shape="round"
            variant="ghost"
            aria-label="Next page"
            disabled={offset + PAGE >= indices.length}
            onClick={() => setStart(offset + PAGE)}
          >
            <ChevronRight />
          </Button>
        </div>
      </div>
      {page.length > 0 && (
        <div className="br-stat-table" role="region" tabIndex={0} aria-label="Figure data">
          <table aria-label={plot.name + ' values'}>
            <thead>
              <tr>
                {plot.columns.map((h) => (
                  <th
                    key={h}
                    scope="col"
                    aria-sort={sort?.column === h ? sort.direction : undefined}
                  >
                    <button
                      type="button"
                      title={'Sort by ' + h}
                      onClick={() => {
                        setStart(0);
                        if (sort?.column !== h) setSort({ column: h, direction: 'ascending' });
                        else if (sort.direction === 'ascending')
                          setSort({ column: h, direction: 'descending' });
                        else setSort(undefined);
                      }}
                    >
                      {h}
                      {sort?.column === h &&
                        (sort.direction === 'ascending' ? (
                          <ArrowUp aria-hidden size={14} />
                        ) : (
                          <ArrowDown aria-hidden size={14} />
                        ))}
                    </button>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {page.map((i) => {
                const p = plot.points[i];
                return (
                  <tr
                    key={i}
                    aria-selected={i === selected}
                    {...inspectOnPress((e) => itemMenu(e, describePoint(plot, p), p.context))}
                  >
                    <th scope="row">
                      <button type="button" aria-pressed={i === selected} onClick={() => pick(i)}>
                        {p.label}
                      </button>
                    </th>
                    {p.values.map((value, j) => (
                      <td key={j}>{value}</td>
                    ))}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </details>
  );
}

function InteractivePlot({
  plot,
  ask,
  readOnly,
}: Pick<ScientificProps, 'ask' | 'readOnly'> & { plot: Plot }) {
  const root = useRef<HTMLDivElement>(null);
  const slider = useRef<HTMLDivElement>(null);
  const itemMenu = useItemMenu();
  const help = useId();
  const note = useId();
  const [width, setWidth] = useState(580);
  useLayoutEffect(() => {
    const node = root.current;
    if (!node || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry?.contentRect.width) setWidth(Math.max(230, Math.floor(entry.contentRect.width)));
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const box = useMemo(() => layout(width, plot), [plot, width]);
  const [choice, setChoice] = useState<{ index: number; data: string }>();
  const [hover, setHover] = useState(-1);
  const { points, columns } = plot;
  // A streamed update can replace the observation at the same sorted index.
  const signature = (index: number) => JSON.stringify([plot.note, points[index]?.context]);
  const selected = choice && signature(choice.index) === choice.data ? choice.index : -1;
  const current = points[selected];
  const series =
    current && plot.legend[current.color]?.shape === 'line' ? current.color : undefined;
  useViewDetails({
    Points: points.length,
    ...(plot.rules.horizontal !== undefined && { Cutoffs: plot.note }),
    ...(series !== undefined && { 'Highlighted series': current.label }),
    ...(plot.omitted && { Omitted: plot.omitted }),
  });
  const cursor = points[hover] ? hover : selected;
  const active = points[cursor];
  const pick = (index: number, pan = true) => {
    if (pan) revealPlotPoint(slider.current, box.coords[index][0], box.coords[index][1]);
    setHover(-1);
    setChoice({ index, data: signature(index) });
  };
  function navigate(e: KeyboardEvent<HTMLDivElement>) {
    let index = selected;
    switch (e.key) {
      case 'ArrowRight':
      case 'ArrowUp':
        index++;
        break;
      case 'ArrowLeft':
      case 'ArrowDown':
        index--;
        break;
      case 'PageUp':
        index += PAGE;
        break;
      case 'PageDown':
        index -= PAGE;
        break;
      case 'Home':
        index = 0;
        break;
      case 'End':
        index = points.length - 1;
        break;
      case 'Enter':
      case ' ':
        break;
      case 'Escape':
        if (selected === -1) return;
        setChoice(undefined);
        setHover(-1);
        e.preventDefault();
        e.stopPropagation();
        return;
      default:
        return;
    }
    e.preventDefault();
    e.stopPropagation();
    pick(Math.max(0, Math.min(index, points.length - 1)));
  }
  return (
    <div className="br-stat" ref={root}>
      {plot.omitted && <p role="status">{plot.omitted}</p>}
      <div className="br-stat-legend" aria-label="Legend" role="group">
        {plot.legend.map((key, i) =>
          key.first === undefined ? (
            <span key={i} {...inspectOnPress((e) => itemMenu(e, key.label, { Legend: key.label }))}>
              <KeyMark item={key} />
              {key.alternate !== undefined && <KeyMark item={{ ...key, color: key.alternate }} />}
              {key.label}
            </span>
          ) : (
            <button
              key={i}
              type="button"
              onClick={() =>
                current?.color === key.color ? setChoice(undefined) : pick(key.first!)
              }
              {...inspectOnPress((e) => itemMenu(e, 'Series ' + key.label, { Series: key.label }))}
              aria-pressed={current?.color === key.color}
            >
              <KeyMark item={key} />
              <bdi>{key.label}</bdi>
            </button>
          )
        )}
      </div>
      <div
        className="br-stat-axis"
        {...inspectOnPress((e) => itemMenu(e, plot.yTitle, { 'Vertical axis': plot.yTitle }))}
      >
        {plot.yTitle}
      </div>
      <PlotZoom>
        <div
          className="br-stat-wrap"
          ref={slider}
          style={{ width, height: box.height }}
          role="slider"
          tabIndex={0}
          aria-label={plot.name + ' point'}
          aria-describedby={help + ' ' + note}
          aria-valuemin={0}
          aria-valuemax={points.length}
          aria-valuenow={selected + 1}
          aria-valuetext={
            current
              ? `${selected + 1} of ${points.length}, ${describePoint(plot, current)}`
              : 'No point selected'
          }
          onKeyDown={navigate}
          onClick={(e) => {
            const i = nearest(e, box);
            if (i >= 0) pick(i, false);
          }}
          {...inspectOnPress<HTMLDivElement>((e) => {
            const keyboard =
              e.type === 'contextmenu' &&
              (e.button === -1 || (e.button !== 2 && e.clientX === 0 && e.clientY === 0));
            const point = keyboard ? current : points[nearest(e, box)];
            if (point) itemMenu(e, describePoint(plot, point), point.context);
          })}
          onPointerMove={(e) => {
            if (e.pointerType !== 'touch') setHover(nearest(e, box));
          }}
          onPointerLeave={() => setHover(-1)}
        >
          <svg
            width={width}
            height={box.height}
            viewBox={`0 0 ${width} ${box.height}`}
            aria-hidden="true"
          >
            <Drawing plot={plot} box={box} series={series} />
            {active && (
              <g>
                <path
                  d={`M${box.left},${box.coords[cursor][1]}H${box.coords[cursor][0]}V${box.bottom}`}
                  stroke={color(active.color)}
                  strokeDasharray="3 3"
                  fill="none"
                />
                <circle
                  className="br-stat-ring"
                  cx={box.coords[cursor][0]}
                  cy={box.coords[cursor][1]}
                  r={8}
                />
              </g>
            )}
          </svg>
          {hover >= 0 && active && (
            <div
              className="br-stat-tip"
              aria-hidden="true"
              style={{
                left: Math.max(4, Math.min(width - 192, box.coords[cursor][0] - 90)),
                top:
                  box.coords[cursor][1] > box.height / 2
                    ? undefined
                    : Math.min(box.height - 130, box.coords[cursor][1] + 14),
                bottom:
                  box.coords[cursor][1] > box.height / 2
                    ? Math.min(box.height - 130, box.height - box.coords[cursor][1] + 14)
                    : undefined,
              }}
            >
              <strong>{short(active.label)}</strong>
              {active.values.map((v, i) => (
                <div key={i}>
                  {columns[i + 1]} <bdi>{short(v)}</bdi>
                </div>
              ))}
            </div>
          )}
        </div>
      </PlotZoom>
      <div id={note} className="br-stat-note" {...inspectOnPress((e) => itemMenu(e, plot.note))}>
        {plot.rules.horizontal !== undefined && (
          <span className="br-stat-dash" aria-hidden="true" />
        )}
        {plot.note}
      </div>
      <div className="br-stat-selection">
        <div
          className="br-stat-content"
          aria-live="polite"
          aria-atomic="true"
          {...inspectOnPress((e) => {
            if (current) itemMenu(e, describePoint(plot, current), current.context);
          })}
        >
          {current ? (
            <>
              <strong>
                <KeyMark item={current} />
                <bdi>{current.label}</bdi>
              </strong>
              <div className="br-stat-values">
                {current.values.map((v, i) => (
                  <span key={i}>
                    {columns[i + 1]} <bdi>{v}</bdi>
                  </span>
                ))}
              </div>
            </>
          ) : (
            <span>Select a point or use the arrow keys to inspect its values.</span>
          )}
        </div>
        <div className="br-stat-pages">
          {current && !readOnly && (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => ask(`What does this point in the ${plot.name} show?`, current.context)}
            >
              Ask about point
            </Button>
          )}
          <Button
            type="button"
            size="sm"
            variant="ghost"
            shape="round"
            aria-label="Previous point"
            disabled={selected <= 0}
            onClick={() => pick(selected - 1)}
          >
            <ChevronLeft />
          </Button>
          <span>
            {selected + 1} / {points.length}
          </span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            shape="round"
            aria-label="Next point"
            disabled={selected >= points.length - 1}
            onClick={() => pick(selected + 1)}
          >
            <ChevronRight />
          </Button>
        </div>
      </div>
      <span id={help} className="sr-only">
        {plot.yTitle} by {plot.xTitle}. Use arrow keys to select a point. Home and End select the
        first and last. Escape clears the selection.
      </span>
      <FigureData plot={plot} selected={selected} pick={pick} />
    </div>
  );
}

function StatPlot({
  component,
  ask,
  readOnly,
  model,
}: ScientificProps & { model: (c: Component) => Plot | string }) {
  const plot = useMemo(() => model(component), [component, model]);
  if (typeof plot === 'string')
    return (
      <p className="br-stat" role="status">
        {plot}
      </p>
    );
  return <InteractivePlot key={component.id} plot={plot} ask={ask} readOnly={readOnly} />;
}

export function VolcanoPlot(props: ScientificProps) {
  return <StatPlot {...props} model={volcano} />;
}
export function ManhattanPlot(props: ScientificProps) {
  return <StatPlot {...props} model={manhattan} />;
}
export function KaplanMeierPlot(props: ScientificProps) {
  return <StatPlot {...props} model={survival} />;
}
