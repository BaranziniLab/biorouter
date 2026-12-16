import { useCallback, useMemo } from 'react';
import type { FigureCore } from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import { record } from '../data';
import type { Component, ScientificProps } from '../protocol';
import { FigurePlot, useEndNames, useFirst, useSame, useWidth, type Sheet } from './Charts';
import {
  domainOf,
  extent,
  headOf,
  joined,
  number,
  unitOf,
  withUnit,
  type Pen,
  type PlotMark,
} from './chartGeometry';
import { useLook } from './useLook';

const LIMIT = 10_000;
const TOO_MANY = 'This plot supports up to 10,000 observations.';
const FOLD_AXIS = 'log2 fold change';
const P_AXIS = '-log10 P';

const finite = (n: unknown): n is number => typeof n === 'number' && Number.isFinite(n);
const probability = (p: unknown): p is number => finite(p) && p >= 0 && p <= 1;
const named = (s: unknown): s is string => typeof s === 'string' && !!s.trim();
const title = (value: unknown) => (typeof value === 'string' ? value.trim() : '');
const skipped = (count: number) =>
  count ? `${count} invalid ${count === 1 ? 'point was' : 'points were'} omitted.` : undefined;
const pText = (core: FigureCore, p: number) => `P = ${number(core, p)}`;

/** The values of a chart, or the sentence that says why there is no chart. */
type Made<T> = T | string;
/** What was left out is said under the chart: nobody should have to open the table to learn it. */
const Omitted = ({ children }: { children?: string }) =>
  children ? <p className="br-figure__note">{children}</p> : null;

/**
 * Probabilities as heights. A reported zero has no logarithm: it gets a level of its own, marked ∞,
 * above the highest one that has.
 */
function heights(points: { pValue: number }[], threshold: number) {
  const all = [threshold, ...points.map((p) => p.pValue)];
  const top = Math.max(1, extent(all.map((p) => (p ? -Math.log10(p) : 0))).max);
  const never = all.includes(0) ? top * 1.15 : null;
  const y = (p: number) => (p ? Math.max(0, -Math.log10(p)) : (never ?? Infinity));
  return {
    y,
    axis({ core, height, size, style }: Pen) {
      const levels = [never ?? y(threshold) * 1.1, ...points.map((p) => y(p.pValue))];
      const domain = domainOf(core, levels, true)!;
      const ticks = () => core.ticks(...domain, height - size * 4, style.axis.yEvery).values;
      return {
        domain,
        values: never ? ticks().filter((v) => v <= top * 1.02) : undefined,
        title: P_AXIS,
      };
    },
    /** The tick for a probability of zero. */
    mark(pen: Pen) {
      const { plot, y: at } = pen.axis!;
      const to = never === null ? -1 : at(never);
      if (to < plot.top || to > plot.bottom) return;
      const { tick, tickGap, line } = pen.style.axis;
      const ink = pen.colors.ink;
      pen.add('line', {
        x1: plot.left - tick,
        x2: plot.left,
        y1: to,
        y2: to,
        stroke: ink,
        strokeWidth: line,
      });
      pen.write('∞', { x: plot.left - tick - tickGap, y: to + pen.size * 0.35, textAnchor: 'end' });
    },
  };
}

type Gene = { i: number; label: string; log2FoldChange: number; pValue: number; side: number };
function volcano(c: Component): Made<{
  rows: Gene[];
  fold: number;
  threshold: number;
  omitted?: string;
}> {
  const { points, foldChangeThreshold: fold = 1, pThreshold: threshold = 0.05 } = c;
  if (!finite(fold) || fold < 0 || !probability(threshold))
    return 'Use a nonnegative fold change threshold and a p threshold between 0 and 1.';
  if (!Array.isArray(points) || !points.length) return 'No fold changes to plot.';
  if (points.length > LIMIT) return TOO_MANY;
  const rows = points.flatMap((p, i): Gene[] => {
    if (!record(p) || !named(p.label) || !finite(p.log2FoldChange) || !probability(p.pValue))
      return [];
    const { label, log2FoldChange, pValue } = p;
    const passes = pValue <= threshold && Math.abs(log2FoldChange) >= fold && log2FoldChange !== 0;
    const side = !passes ? 2 : log2FoldChange > 0 ? 0 : 1;
    return [{ i, label, log2FoldChange, pValue, side }];
  });
  if (!rows.length)
    return 'Each point needs a label, log₂ fold change and p-value between 0 and 1.';
  return { rows, fold, threshold, omitted: skipped(points.length - rows.length) };
}
const SIDES = [
  { name: 'Up', role: 'up' },
  { name: 'Down', role: 'down' },
  { name: 'Not significant', role: 'other' },
];

export function VolcanoPlot({ component: given, ask, readOnly, moves }: ScientificProps) {
  const component = useSame(given);
  const first = useFirst(component);
  const { figure, look } = useLook(component);
  const { core } = figure;
  // Only the groups that have a point are in the key. One that a control empties stays, with a count of
  // 0, so the key and the plot keep their places.
  const began = useMemo(() => {
    const data = volcano(first);
    return new Set(typeof data === 'string' ? [] : data.rows.map((r) => r.side));
  }, [first]);
  const made = useMemo(() => {
    const data = volcano(component);
    if (typeof data === 'string') return data;
    const groups = SIDES.map((g, side) => ({
      ...g,
      side,
      count: data.rows.filter((r) => r.side === side).length,
    })).filter(({ side, count }) => count || (moves && began.has(side)));
    const colors = look.colors(
      groups.map((g) => g.name),
      groups.map((g) => g.role)
    );
    return {
      ...data,
      colors,
      // How many pass is what a person moves the thresholds for. The rest need no number.
      keys: groups.map((g, k) => ({
        name: moves && g.side < 2 ? `${g.name}, ${core.format(g.count, 1)}` : g.name,
        group: g.name,
        color: colors[k],
      })),
      place: new Map(groups.map((g, k) => [g.side, k])),
      at: new Map(data.rows.map((r) => [r.i, r])),
    };
  }, [component, began, moves, look, core]);
  // Room for the thresholds it was first drawn with. Moved past the last gene, a line is past the plot.
  const { foldChangeThreshold: fold0 = 1, pThreshold: threshold0 = 0.05 } = first;
  const draw = useCallback(
    (pen: Pen) => {
      if (typeof made === 'string') return [];
      const { rows, fold, threshold, colors, place } = made;
      const scale = heights(rows, threshold0 as number);
      const far = extent(rows.map((r) => Math.abs(r.log2FoldChange))).max;
      // A range that a number can hold.
      const reach = Math.min(
        Math.max((fold0 as number) * 1.15, far) * 1.05 || 1,
        Number.MAX_VALUE / 4
      );
      const a = pen.axes({
        x: { domain: [-reach, reach], title: 'log2 Fold Change' },
        y: scale.axis(pen),
      });
      scale.mark(pen);
      const { plot } = a;
      const within = (v: number, lo: number, hi: number) => v > lo && v < hi;
      const cut = a.y(scale.y(threshold));
      const rules = [
        ...(fold ? [-fold, fold] : [0])
          .map(a.x)
          .filter((x) => within(x, plot.left, plot.right))
          .map((x) => pen.rule(x, plot.top, x, plot.bottom)),
        ...(within(cut, plot.top, plot.bottom) ? [pen.rule(plot.left, cut, plot.right, cut)] : []),
      ];
      const marks = pen.points(
        [...rows]
          .sort((p, q) => Number(q.side === 2) - Number(p.side === 2))
          .map((r): PlotMark => {
            const s = place.get(r.side)!;
            return {
              i: r.i,
              x: a.x(r.log2FoldChange),
              y: a.y(scale.y(r.pValue)),
              s,
              color: colors[s],
              italic: true,
              word: r.label,
              value: r.label,
              name: `log2 fold change ${number(core, r.log2FoldChange)}, ${pText(core, r.pValue)}`,
            };
          })
      );
      const hits = marks
        .filter((m) => made.at.get(m.i)!.side < 2)
        .sort((p, q) => p.y - q.y)
        .slice(0, 40);
      pen.nameMarks(hits, marks, { plot, italic: true, rules });
      return marks;
    },
    [made, core, fold0, threshold0]
  );
  const sheet = useCallback((): Sheet => {
    const { rows, fold, threshold } = made as Exclude<typeof made, string>;
    return {
      columns: ['Feature', FOLD_AXIS, 'P', 'Class'],
      rows: [...rows]
        .sort((p, q) => p.pValue - q.pValue)
        .map((r) => ({ i: r.i, cells: [r.label, r.log2FoldChange, r.pValue, SIDES[r.side].name] })),
      note: `Up and down: a ${FOLD_AXIS} of at least ${number(core, fold)} and P ≤ ${number(core, threshold)}.`,
    };
  }, [made, core]);
  const about = useCallback(
    (m: PlotMark) => {
      const r = (made as Exclude<typeof made, string>).at.get(m.i)!;
      return {
        Feature: r.label,
        [FOLD_AXIS]: r.log2FoldChange,
        P: r.pValue,
        Class: SIDES[r.side].name,
      };
    },
    [made]
  );
  if (typeof made === 'string') return <p>{made}</p>;
  return (
    <>
      <FigurePlot
        component={component}
        label={title(component.title) || 'Volcano plot'}
        figure={figure}
        look={look}
        draw={draw}
        sheet={sheet}
        about={about}
        keys={made.keys}
        select="xy"
        order={byHeight}
        ask={ask}
        readOnly={readOnly}
      />
      <Omitted>{made.omitted}</Omitted>
    </>
  );
}
/** The strongest first: that is what a person steps through with the arrow keys. */
const byHeight = (p: PlotMark, q: PlotMark) => p.y - q.y || p.x - q.x;

type Locus = { i: number; label: string; chromosome: string; position: number; pValue: number };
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

type Chromosome = { name: string; loci: Locus[]; from: number; wide: number; least: number };
function manhattan(c: Component): Made<{
  rows: Locus[];
  chromosomes: Chromosome[];
  /** Where a position lies, and how far the axis goes. */
  longest: number;
  total: number;
  threshold: number;
  omitted?: string;
}> {
  const { points, threshold = 5e-8 } = c;
  if (!probability(threshold)) return 'Use a p threshold between 0 and 1.';
  if (!Array.isArray(points) || !points.length) return 'No chromosome positions to plot.';
  if (points.length > LIMIT) return TOO_MANY;
  const rows = points.flatMap((p, i): Locus[] =>
    record(p) &&
    named(p.label) &&
    named(p.chromosome) &&
    finite(p.position) &&
    p.position >= 0 &&
    probability(p.pValue)
      ? [{ i, label: p.label, chromosome: p.chromosome, position: p.position, pValue: p.pValue }]
      : []
  );
  if (!rows.length)
    return 'Each point needs a feature, chromosome, nonnegative position and valid p-value.';
  const groups = new Map<string, Locus[]>();
  for (const row of rows) {
    const name = chromosomeName(row.chromosome);
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name)!.push(row);
  }
  const spans = [...groups]
    .sort(([a], [b]) => chromosomeOrder(a) - chromosomeOrder(b) || natural.compare(a, b))
    .map(([name, loci]) => {
      const { min, max } = extent(loci.map((l) => l.position));
      return { name, loci, least: min, span: max - min };
    });
  // Lengths are shares of the longest one, so even very large positions stay exact enough to add up.
  const longest = Math.max(...spans.map((s) => s.span)) || 1;
  const gap = 0.06;
  let from = gap / 2;
  const chromosomes = spans.map(({ name, loci, least, span }) => {
    const wide = Math.max(span / longest, 0.02);
    const here = { name, loci, least, from, wide };
    from += wide + gap;
    return here;
  });
  return {
    rows,
    chromosomes,
    longest,
    total: from - gap / 2,
    threshold,
    omitted: skipped(points.length - rows.length),
  };
}

export function ManhattanPlot({ component: given, ask, readOnly }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core } = figure;
  const made = useMemo(() => manhattan(component), [component]);
  const draw = useCallback(
    (pen: Pen) => {
      if (typeof made === 'string') return [];
      const { rows, chromosomes, longest, total, threshold } = made;
      const scale = heights(rows, threshold);
      const a = pen.axes({
        x: { domain: [0, total], values: [], title: 'Chromosome' },
        y: scale.axis(pen),
      });
      scale.mark(pen);
      pen.tickNames(
        chromosomes.map((c) => ({ x: a.x(c.from + c.wide / 2), text: c.name })),
        'free'
      );
      const { plot } = a;
      const cut = a.y(scale.y(threshold));
      const rules =
        cut > plot.top && cut < plot.bottom ? [pen.rule(plot.left, cut, plot.right, cut)] : [];
      // Neighbours take turns in two colors, so where one chromosome ends is seen.
      const names = chromosomes.map((c) => c.name);
      const colors = look.colors(
        names,
        names.map((_, k) => (k % 2 ? 'other' : 'series:0'))
      );
      const top: PlotMark[] = [];
      const marks = pen.points(
        chromosomes.flatMap((c, k) => {
          const own = c.loci.map(
            (l): PlotMark => ({
              i: l.i,
              x: a.x(c.from + (l.position - c.least) / longest),
              y: a.y(scale.y(l.pValue)),
              s: k,
              color: colors[k],
              word: l.label,
              value: l.label,
              name: `${c.name}:${core.format(l.position, 1)}, ${pText(core, l.pValue)}`,
            })
          );
          return own;
        })
      );
      // The strongest of every chromosome that passes the threshold is named.
      for (const m of [...marks].sort((p, q) => p.y - q.y))
        if (m.y <= cut && !top.some((t) => t.s === m.s)) top.push(m);
      pen.nameMarks(top, marks, { plot, rules });
      return marks;
    },
    [made, core, look]
  );
  const sheet = useCallback((): Sheet => {
    const { rows, threshold } = made as Exclude<typeof made, string>;
    return {
      columns: ['Feature', 'Chromosome', 'Position', 'P', 'Below the threshold'],
      rows: [...rows]
        .sort((p, q) => p.pValue - q.pValue)
        .map((r) => ({
          i: r.i,
          cells: [
            r.label,
            r.chromosome,
            r.position,
            r.pValue,
            r.pValue <= threshold ? 'Yes' : 'No',
          ],
        })),
      note: `Threshold: P ≤ ${number(core, threshold)}.`,
    };
  }, [made, core]);
  const about = useCallback(
    (m: PlotMark) => {
      const { rows, threshold } = made as Exclude<typeof made, string>;
      const r = rows.find((row) => row.i === m.i)!;
      return {
        Feature: r.label,
        Chromosome: r.chromosome,
        Position: r.position,
        P: r.pValue,
        'Below the threshold': r.pValue <= threshold ? 'Yes' : 'No',
      };
    },
    [made]
  );
  if (typeof made === 'string') return <p>{made}</p>;
  return (
    <>
      <FigurePlot
        component={component}
        label={title(component.title) || 'Manhattan plot'}
        figure={figure}
        look={look}
        draw={draw}
        sheet={sheet}
        about={about}
        select="x"
        order={byHeight}
        ask={ask}
        readOnly={readOnly}
      />
      <Omitted>{made.omitted}</Omitted>
    </>
  );
}

type Step = { time: number; survival: number; censored?: boolean; atRisk?: number };
type Arm = { name: string; i: number; steps: (Step & { i: number; censor?: number })[] };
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

function survival(c: Component): Made<{ arms: Arm[]; end: number; omitted?: string }> {
  if (!Array.isArray(c.series) || !c.series.length) return 'No survival estimates to plot.';
  if (c.series.length > 256) return 'This plot supports up to 256 series.';
  let total = 0;
  let end = 0;
  let censors = 0;
  const arms: Arm[] = [];
  for (const [i, group] of c.series.entries()) {
    const points: unknown[] = record(group) && Array.isArray(group.points) ? group.points : [];
    // The look layer counts every censored step it was given, also in a series left out here.
    const first = censors;
    censors += points.filter((p) => record(p) && p.censored).length;
    if (!record(group) || !named(group.label) || !points.length) continue;
    total += points.length;
    if (total > LIMIT) return TOO_MANY;
    // Never bridge an invalid observation with an invented survival interval.
    if (!points.every(validStep)) continue;
    if (
      points.some(
        (p, k) => k > 0 && (p.time < points[k - 1].time || p.survival > points[k - 1].survival)
      )
    )
      continue;
    let n = first;
    arms.push({
      name: group.label,
      i,
      steps: points.map((p, k) => ({ ...p, i: k, censor: p.censored ? n++ : undefined })),
    });
    end = Math.max(end, points[points.length - 1].time);
  }
  if (!arms.length)
    return 'Supply complete series with ordered, nonnegative times and nonincreasing survival probabilities between 0 and 1.';
  const missing = c.series.length - arms.length;
  return {
    arms,
    end: end || 1,
    omitted: missing
      ? `${missing} incomplete or invalid series omitted. Check time order and make sure survival never increases.`
      : undefined,
  };
}
/** Times at which a long follow-up is read: past this many, sixty even steps. */
const TIMES = 60;
const MONTHS = [6, 12, 24, 36, 60, 120];

export function KaplanMeierPlot({ component: given, ask, readOnly }: ScientificProps) {
  const component = useSame(given);
  const { figure, look } = useLook(component);
  const { core } = figure;
  const made = useMemo(() => {
    const data = survival(component);
    if (typeof data === 'string') return data;
    const names = data.arms.map((a) => a.name);
    const all = data.arms.flatMap((a) => a.steps.map((p) => p.time));
    const every = [...new Set([0, ...all])].sort((a, b) => a - b);
    const times =
      every.length <= TIMES
        ? every
        : [
            ...Array.from({ length: TIMES }, (_, k) =>
              Number(((data.end * k) / TIMES).toPrecision(3))
            ),
            data.end,
          ];
    return { ...data, names, colors: look.colors(names), times };
  }, [component, look]);
  const names = useMemo(() => (typeof made === 'string' ? [] : made.names), [made]);
  const [outer, ref] = useWidth();
  const direct = useEndNames(figure, names, outer, look);
  const many = names.length > 1;
  // Past the tenth the lines are gray, and each takes a dash its neighbors do not.
  const dash = useMemo(
    () => (direct ? undefined : figure.core.dashes(names.length)),
    [direct, figure.core, names.length]
  );
  const xTitle = title(component.xTitle) || 'Time';
  const unit = unitOf(xTitle);
  const percent = useCallback(
    (s: number) => {
      const v = s * 100;
      return core.format(v, Math.abs(v - Math.round(v)) < 0.05 ? 1 : 0.1) + '%';
    },
    [core]
  );
  const draw = useCallback(
    (pen: Pen) => {
      if (typeof made === 'string') return [];
      const { arms, end, colors, times } = made;
      const { width, size, style } = pen;
      const ends = direct && pen.namesAtEnds;
      const { printed, right } = pen.endNames(names, ends);
      // Months are counted in years and half years.
      const step =
        /month/i.test(unit || xTitle) && end >= 12
          ? MONTHS.find((s) => end / s <= Math.min(7, (width - right - size * 4) / (size * 3.4)))
          : undefined;
      const a = pen.axes({
        x: {
          domain: [0, end],
          values: step
            ? Array.from({ length: Math.floor(end / step) + 1 }, (_, k) => k * step)
            : undefined,
          title: xTitle,
        },
        y: { domain: [0, 102], values: [0, 20, 40, 60, 80, 100], title: 'Survival (%)' },
        right,
      });
      const marks: PlotMark[] = [];
      const last: Parameters<Pen['nameEnds']>[0] = [];
      const lines: (readonly [number, number])[][] = [];
      arms.forEach((arm, s) => {
        const st = look.style('line', arm.i, {
          color: colors[s],
          width: style.marks.line,
          dash: dash?.[s] || undefined,
        });
        if (st.hidden) return;
        // Every curve starts with everyone, and falls where an event is.
        const steps =
          arm.steps[0].time > 0 ? [{ time: 0, survival: 1, i: -1 }, ...arm.steps] : arm.steps;
        const path = steps.flatMap((p, k) => [
          ...(k ? [[a.x(p.time), a.y(steps[k - 1].survival * 100)] as const] : []),
          [a.x(p.time), a.y(p.survival * 100)] as const,
        ]);
        lines.push(path);
        const line = pen.colors.lineOf(st.color);
        pen.add('path', {
          'data-s': s,
          clipPath: a.clip,
          d: joined(path),
          fill: 'none',
          stroke: line,
          strokeWidth: st.width,
          strokeDasharray: st.dash,
          opacity: st.opacity,
          strokeLinejoin: 'miter',
        });
        for (const p of arm.steps) {
          if (p.censor === undefined) continue;
          const c = look.style('censor', p.censor, { color: line, width: 1.5, size: 11 });
          const x = a.x(p.time);
          if (c.hidden || x < a.plot.left - 1 || x > a.plot.right + 1) continue;
          pen.add('line', {
            'data-s': s,
            x1: x,
            x2: x,
            y1: a.y(p.survival * 100) - c.size / 2,
            y2: a.y(p.survival * 100) + c.size / 2,
            stroke: c.color,
            strokeWidth: c.width,
            opacity: c.opacity ?? st.opacity,
          });
        }
        const until = steps[steps.length - 1].time;
        let k = 0;
        for (const t of times) {
          const x = a.x(t);
          if (t > until || x < a.plot.left - 1 || x > a.plot.right + 1) continue;
          while (k + 1 < steps.length && steps[k + 1].time <= t) k++;
          const p = steps[k];
          if (p.time > t) continue;
          marks.push({
            i: arm.i * LIMIT + Math.max(0, p.i),
            x,
            y: a.y(p.survival * 100),
            r: 3,
            s,
            color: st.color,
            at: unit ? withUnit(number(core, t), unit) : `${headOf(xTitle)} ${number(core, t)}`,
            value: percent(p.survival),
            name: arm.name,
          });
        }
        const [x, y] = path[path.length - 1];
        last.push({ name: printed[s], s, x, y, color: st.color });
      });
      if (ends) pen.nameEnds(last, lines);
      return marks;
    },
    [made, core, look, direct, names, dash, xTitle, unit, percent]
  );
  const keys = useMemo(
    () =>
      typeof made === 'string' || !many
        ? undefined
        : names.map((name, k) => ({
            name,
            group: name,
            color: made.colors[k],
            mark: 'line' as const,
            dash: dash?.[k] || undefined,
          })),
    [made, many, names, dash]
  );
  const sheet = useCallback((): Sheet => {
    const { arms } = made as Exclude<typeof made, string>;
    const all = arms.flatMap((arm) => arm.steps.map((p) => ({ arm, p })));
    const [censored, risk] = [
      all.some(({ p }) => p.censored !== undefined),
      all.some(({ p }) => p.atRisk !== undefined),
    ];
    return {
      columns: [
        'Group',
        xTitle,
        'Survival (%)',
        ...(censored ? ['Censored'] : []),
        ...(risk ? ['At risk'] : []),
      ],
      rows: all.map(({ arm, p }) => ({
        i: arm.i * LIMIT + p.i,
        cells: [
          arm.name,
          p.time,
          Math.round(p.survival * 10_000) / 100,
          ...(censored ? [p.censored ? 'Yes' : ''] : []),
          ...(risk ? [p.atRisk ?? null] : []),
        ],
      })),
    };
  }, [made, xTitle]);
  const about = useCallback(
    (m: PlotMark) => {
      const { arms } = made as Exclude<typeof made, string>;
      const arm = arms.find((a) => a.i === Math.floor(m.i / LIMIT))!;
      const p = arm.steps[m.i % LIMIT];
      return {
        Group: arm.name,
        At: m.at,
        'Last step': p.time,
        Survival: p.survival,
        ...(p.censored !== undefined && { Censored: p.censored ? 'Yes' : 'No' }),
        ...(p.atRisk !== undefined && { 'At risk': p.atRisk }),
      };
    },
    [made]
  );
  if (typeof made === 'string') return <p>{made}</p>;
  return (
    <div ref={ref}>
      <FigurePlot
        component={component}
        label={title(component.title) || 'Kaplan–Meier plot'}
        figure={figure}
        look={look}
        draw={draw}
        sheet={sheet}
        about={about}
        keys={keys}
        direct={direct}
        select="x"
        cursor
        ask={ask}
        readOnly={readOnly}
      />
      <Omitted>{made.omitted}</Omitted>
    </div>
  );
}
