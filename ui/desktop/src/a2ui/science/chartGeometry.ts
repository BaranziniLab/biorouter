import type { Component } from '../protocol';

export type ChartKind = 'Line chart' | 'Bar chart' | 'Scatter plot' | 'Histogram';
export type Point = {
  x: number;
  y: number;
  series?: string;
  label?: string;
  bin?: { lower: number; upper: number; inclusive: boolean };
};
export const SERIES_PER_PAGE = 5;

type Domain = { min: number; max: number };

function extent(values: number[]): Domain {
  return { min: Math.min(...values), max: Math.max(...values) };
}

// Subtracting finite values of opposite signs can overflow at the JSON number limits.
function fraction(value: number, { min, max }: Domain): number {
  if (min === max) return 0.5;
  const span = max - min;
  return Number.isFinite(span) ? (value - min) / span : (value / 2 - min / 2) / (max / 2 - min / 2);
}

function interpolate({ min, max }: Domain, t: number) {
  if (t === 0) return min;
  if (t === 1) return max;
  const span = max - min;
  return Number.isFinite(span) ? min + t * span : min * (1 - t) + max * t;
}

function histogram(values: number[], bins: number): Point[] {
  const domain = extent(values);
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
  const points = edges.slice(1).map((upper, i) => ({
    x: interpolate({ min: edges[i], max: upper }, 0.5),
    y: 0,
    bin: { lower: edges[i], upper, inclusive: i === edges.length - 2 },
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
    return histogram(values, bins ?? Math.ceil(Math.sqrt(values.length)));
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

function tickText(n: number) {
  const rounded = Number(n.toPrecision(4));
  const s = String(rounded);
  return s.length <= 8 && Number.isFinite(rounded) ? s : n.toExponential(2);
}

function ticks(domain: Domain, count: number, integers = false) {
  const { min, max } = domain;
  const span = max - min;
  if (span === 0) return [min];
  const raw = span / count;
  const power = Math.pow(10, Math.floor(Math.log10(raw)));
  const multiple = [1, 2, 2.5, 5, 10].find((m) => m * power >= raw) ?? 10;
  const step = Math.max(integers ? 1 : 0, multiple * power);
  if (!Number.isFinite(step) || step === 0) return min < 0 && max > 0 ? [min, 0, max] : [min, max];
  const values: number[] = [];
  const start = Math.ceil(min / step - 1e-10);
  for (let i = 0; i <= count + 1; i++) {
    const tick = (start + i) * step;
    if (!Number.isFinite(tick) || tick > max + step * 1e-10) break;
    if (tick >= min - step * 1e-10 && tick !== values[values.length - 1]) values.push(tick);
  }
  return values.length > 1 ? values : [min, max];
}

function axis(domain: Domain, count: number, integers = false) {
  const values = ticks(domain, count, integers);
  const labels = values.map(tickText);
  // On a very narrow interval adjacent tick labels can round to the same value.
  // Keep one reference tick rather than implying that different positions are equal.
  return values.flatMap((value, i) =>
    labels.indexOf(labels[i]) === i ? [{ t: fraction(value, domain), label: labels[i], value }] : []
  );
}

export type Mark = {
  point: Point;
  color: number;
  cx: number;
  cy: number;
  width: number;
};

const r = (value: number) => Math.round(value * 100) / 100;

function symbol(x: number, y: number, color: number, size: number) {
  const d = size * 2;
  const left = r(x - size);
  const top = r(y - size);
  switch (color) {
    case 1:
      return `M${left},${top}h${d}v${d}h-${d}z`;
    case 2:
      return `M${x},${top}l${size},${size} -${size},${size} -${size},-${size}z`;
    case 3:
      return `M${x},${top}l${size},${d}h-${d}z`;
    case 4:
      return `M${x},${r(y + size)}l${size},-${d}h-${d}z`;
    default:
      return `M${left},${y}a${size},${size} 0 1 0 ${d},0a${size},${size} 0 1 0 -${d},0`;
  }
}

export function layoutChart(kind: ChartKind, points: Point[], series: string[], width: number) {
  const histogram = kind === 'Histogram';
  const bars = histogram || kind === 'Bar chart';
  const line = kind === 'Line chart';
  const height = Math.round(Math.max(210, Math.min(308, width * 0.5)));
  const x = extent(points.map((p) => p.x));
  const y = extent(points.map((p) => p.y));
  if (histogram) {
    x.min = points[0].bin!.lower;
    x.max = points[points.length - 1].bin!.upper;
  }
  if (bars) {
    y.min = Math.min(0, y.min);
    y.max = Math.max(0, y.max);
    if (y.min === y.max) y.max = 1;
  }
  const yTicks = axis(y, 5, histogram);
  const left = Math.max(32, 12 + 9 * Math.max(...yTicks.map((t) => t.label.length)));
  const right = width - 18;
  const top = histogram ? 30 : 18;
  const bottom = height - (histogram ? 53 : 33);
  const inner = right - left;
  const atX = (t: number) => left + inner * t;
  const atY = (t: number) => bottom - (bottom - top) * t;
  const baseline = atY(fraction(Math.max(y.min, Math.min(0, y.max)), y));
  const marks: Mark[] = points
    .map((point) => ({
      point,
      color: series.indexOf(point.series || ''),
      cx: 0,
      cy: r(atY(fraction(point.y, y))),
      width: 0,
    }))
    .sort((a, b) => a.point.x - b.point.x || a.color - b.color);
  const xTicks = axis(x, Math.max(1, Math.floor(inner / 100)));
  if (bars && !histogram) {
    const slots = new Map<number, number>();
    for (const { point } of marks) slots.set(point.x, (slots.get(point.x) ?? 0) + 1);
    xTicks.length = 0;
    const step = inner / slots.size;
    const stride = Math.max(1, Math.ceil(96 / step));
    let offset = 0;
    let group = 0;
    for (const [value, n] of slots) {
      const t = (group + 0.5) / slots.size;
      const slice = marks.slice(offset, offset + n);
      const label = slice[0].point.label;
      if (group % stride === 0) {
        const shared = label && label.length <= 8 && slice.every((m) => m.point.label === label);
        xTicks.push({ t, label: shared ? label : tickText(value), value });
      }
      const pitch = Math.min(52, (step * 0.78) / n);
      slice.forEach((m, i) => {
        m.cx = r(atX(t) + (i - (n - 1) / 2) * pitch);
        m.width = Math.max(0.01, r(pitch - Math.min(2, pitch * 0.1)));
      });
      offset += n;
      group++;
    }
  } else {
    for (const mark of marks) {
      const bin = mark.point.bin;
      if (bin) {
        const start = x.max === x.min ? 0.25 : fraction(bin.lower, x);
        const end = x.max === x.min ? 0.75 : fraction(bin.upper, x);
        mark.cx = r(atX((start + end) / 2));
        const w = (end - start) * inner;
        mark.width = Math.max(0.01, r(w - Math.min(1, w * 0.1)));
      } else mark.cx = r(atX(fraction(mark.point.x, x)));
    }
  }

  // Keep tick marks on the observation, shifting their text only at the edges.
  // Allow for full-width labels on small screens at the large text setting.
  let previousEnd = 0;
  const labels = xTicks.flatMap((tick) => {
    const position = atX(tick.t);
    const halfWidth = Array.from(tick.label).reduce(
      (w, c) => w + (c.charCodeAt(0) > 127 ? 8 : 4.5),
      0
    );
    const labelX = Math.max(halfWidth + 2, Math.min(position, width - halfWidth - 2));
    if (labelX - halfWidth < previousEnd) return [];
    previousEnd = labelX + halfWidth + 6;
    return [{ ...tick, position, labelX }];
  });

  // Batch each series into paths, including for the 10,000-point upper bound.
  const paths = series.map((_, color) => {
    const data = marks.filter((m) => m.color === color);
    const size = data.length > 800 ? 2 : 3;
    const trace = line ? data.map(({ cx, cy }, i) => `${i ? 'L' : 'M'}${cx},${cy}`).join('') : '';
    const dots =
      line && data.length > inner / 7
        ? ''
        : data
            .map(({ cx, cy, width }) => {
              if (!bars) return symbol(cx, cy, color, size);
              const h = r(Math.abs(cy - baseline));
              if (!h) return '';
              return `M${r(cx - width / 2)},${r(Math.min(cy, baseline))}h${width}v${h}h-${width}z`;
            })
            .join('');
    return { trace, dots, size };
  });
  return {
    marks,
    paths,
    bars,
    width,
    height,
    left,
    right,
    top,
    bottom,
    baseline,
    xTicks: labels,
    yTicks: yTicks.map((t) => ({ ...t, position: atY(t.t) })),
  };
}

export type ChartLayout = ReturnType<typeof layoutChart>;

// Symbol coordinates normalized by its half-width and half-height, positive y down.
function insideSymbol(color: number, x: number, y: number) {
  switch (color) {
    case 1:
      return true;
    case 2:
      return x + Math.abs(y) <= 1;
    case 3:
      return x * 2 <= 1 + y;
    case 4:
      return x * 2 <= 1 - y;
    default:
      return x * x + y * y <= 1;
  }
}

/** Compare in screen pixels relative to the visible plot's origin, including after a pan. */
export function nearestMark(layout: ChartLayout, x: number, y: number, sx = 1, sy = 1) {
  let best = -1;
  let distance = Infinity;
  const baseline = layout.baseline * sy;
  for (let i = 0; i < layout.marks.length; i++) {
    const { cx, cy, width, color } = layout.marks[i];
    const dx = Math.abs(cx * sx - x);
    const dy = y - cy * sy;
    const d = layout.bars ? dx : dx * dx + dy * dy;
    // Test the drawn body (including signed bars) rather than its position
    // alone. Empty space belongs to the frame's menu, never to a nearby item.
    if (layout.bars) {
      if (
        dx > (width * sx) / 2 + 2 ||
        y < Math.min(cy * sy, baseline) - 4 ||
        y > Math.max(cy * sy, baseline) + 4
      )
        continue;
    } else if (d > 12 ** 2) {
      // At 300% the corners of a square or triangle can extend past the usual radius.
      const { size, dots } = layout.paths[color];
      if (!dots || dx > size * sx || Math.abs(dy) > size * sy) continue;
      if (!insideSymbol(color, dx / (size * sx), dy / (size * sy))) continue;
    }
    if (d < distance) {
      best = i;
      distance = d;
    }
  }
  return best;
}
