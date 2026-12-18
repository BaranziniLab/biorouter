import * as React from 'react';
import { formatUsd } from '../../../utils/formatUsd';
import { formatTokensCompact } from '../../../utils/usageStats';
import { costReportCopy as copy } from './copy';
import type { ChartBar } from './costReportData';
import { parseDay } from './costReportData';

/**
 * The report's one chart: a bar per day or month, from zero, in one blue.
 *
 * Drawn as SVG from the measured width so nothing is scaled or clipped: an L of two ink axes
 * with 5px ticks out, no grid (one axis is time, not a number), bars at 0.7 of their band, at
 * most 72px wide and 2px apart, no outline. The pointer or the arrow keys pick a bar, which takes
 * a 1.5px ink edge and is read in a box over its top (1px ink edge, radius 4, the page ground, no
 * shadow). The table under the chart holds every figure, so the chart is a picture plus a
 * readout, never the only place a number lives.
 */

const HEIGHT = 168;
const MARGIN = { top: 10, right: 4, bottom: 0, left: 0 };
const TICK = 5;
const TICK_GAP = 6;
const BAND_FILL = 0.7;
const MAX_BAR = 72;
const BAR_GAP = 2;
/** About one y value every this many pixels. */
const Y_TICK_SPACING = 44;
/** About one x label every this many pixels. */
const X_LABEL_SPACING = 72;

export interface CostChartProps {
  bars: readonly ChartBar[];
  bucket: 'day' | 'month';
  /** Dollars when true, tokens otherwise. */
  costs: boolean;
}

/** Steps of 1, 2 or 5 that put about `count` ticks between zero and `max`. */
export function niceTicks(max: number, count: number): number[] {
  if (!(max > 0)) return [0];
  const raw = max / Math.max(1, count);
  const power = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 5, 10].map((m) => m * power).find((s) => s >= raw) ?? 10 * power;
  const top = Math.ceil(max / step - 1e-9) * step;
  const ticks: number[] = [];
  for (let value = 0; value <= top + step / 2; value += step)
    ticks.push(Number(value.toPrecision(12)));
  return ticks;
}

/** A y value: "$0", "$12", "$0.50"; tokens as "40K". */
export function tickLabel(value: number, costs: boolean, step: number): string {
  if (!costs) return formatTokensCompact(value);
  if (value === 0) return '$0';
  if (step >= 1) return `$${Math.round(value).toLocaleString('en-US')}`;
  const decimals = Math.min(4, Math.max(2, Math.ceil(-Math.log10(step))));
  return `$${value.toFixed(decimals)}`;
}

function barLabel(key: string, bucket: 'day' | 'month'): string {
  if (bucket === 'month') {
    const [y, m] = key.split('-').map(Number);
    return new Date(y, m - 1, 1).toLocaleDateString('en-US', { month: 'long', year: 'numeric' });
  }
  const date = parseDay(key);
  return date
    ? date.toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric' })
    : key;
}

/** The x axis's words under one bar: `Dec 3`, or a month with its year at the first and in January. */
function xLabel(key: string, bucket: 'day' | 'month', first: boolean): [string, string | null] {
  if (bucket === 'month') {
    const [y, m] = key.split('-').map(Number);
    const month = new Date(y, m - 1, 1).toLocaleDateString('en-US', { month: 'short' });
    return [month, first || m === 1 ? String(y) : null];
  }
  const date = parseDay(key);
  if (!date) return [key, null];
  return [date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' }), null];
}

function readoutValue(bar: ChartBar, costs: boolean): string {
  const tokens = `${formatTokensCompact(bar.tokens)} tokens`;
  if (!costs) return tokens;
  if (bar.cost == null) return bar.tokens > 0 ? `${copy.unpricedCell}, ${tokens}` : formatUsd(0);
  const cost = bar.partial ? `${copy.lowerBound} ${formatUsd(bar.cost)}` : formatUsd(bar.cost);
  return `${cost}, ${tokens}`;
}

function useWidth(ref: React.RefObject<HTMLElement | null>): number {
  const [width, setWidth] = React.useState(0);
  React.useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    setWidth(node.getBoundingClientRect().width);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver((entries) => {
      const next = entries[0]?.contentRect.width;
      if (next != null) setWidth(next);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}

/** The width of the widest y label, measured once per label set in the chart's own font. */
function useLabelWidth(labels: readonly string[], probe: React.RefObject<SVGTextElement | null>) {
  const [width, setWidth] = React.useState(0);
  const key = labels.join('|');
  React.useLayoutEffect(() => {
    const node = probe.current;
    if (!node || typeof node.getComputedTextLength !== 'function') {
      setWidth(Math.max(0, ...labels.map((label) => label.length * 8)));
      return;
    }
    let widest = 0;
    for (const label of labels) {
      node.textContent = label;
      widest = Math.max(widest, node.getComputedTextLength());
    }
    node.textContent = '';
    setWidth(Math.ceil(widest));
    // `labels` is read through `key`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, probe]);
  return width;
}

export function CostChart({ bars, bucket, costs }: CostChartProps) {
  const boxRef = React.useRef<HTMLDivElement>(null);
  const probeRef = React.useRef<SVGTextElement>(null);
  const width = useWidth(boxRef);
  const [active, setActive] = React.useState<number | null>(null);
  const [keyboard, setKeyboard] = React.useState(false);
  const readoutId = React.useId();

  const max = Math.max(0, ...bars.map((bar) => bar.value));
  const plotHeightGuess = HEIGHT - MARGIN.top - 40;
  const ticks = niceTicks(max, Math.max(2, Math.round(plotHeightGuess / Y_TICK_SPACING)));
  const step = ticks.length > 1 ? ticks[1] - ticks[0] : 1;
  const yLabels = ticks.map((value) => tickLabel(value, costs, step));
  const labelWidth = useLabelWidth(yLabels, probeRef);

  const twoLineX = bucket === 'month';
  const xAxisHeight = TICK + TICK_GAP + (twoLineX ? 36 : 18);
  const left = MARGIN.left + labelWidth + TICK_GAP + TICK;
  const plotWidth = Math.max(0, width - left - MARGIN.right);
  const plotHeight = HEIGHT - MARGIN.top - xAxisHeight;
  const top = ticks[ticks.length - 1] || 1;
  const y = (value: number) => MARGIN.top + plotHeight - (value / top) * plotHeight;
  const band = bars.length > 0 ? plotWidth / bars.length : 0;
  const barWidth = Math.max(1, Math.min(MAX_BAR, band * BAND_FILL, band - BAR_GAP));
  const center = (index: number) => left + band * index + band / 2;

  // One x label every few bars, so labels keep about X_LABEL_SPACING apart.
  const every = Math.max(1, Math.ceil(X_LABEL_SPACING / Math.max(band, 1)));
  const shown = bars
    .map((bar, index) => ({ bar, index }))
    .filter(({ index }) => index % every === 0);

  const pick = (clientX: number) => {
    const node = boxRef.current;
    if (!node || band <= 0) return;
    const x = clientX - node.getBoundingClientRect().left - left;
    const index = Math.floor(x / band);
    setKeyboard(false);
    setActive(index >= 0 && index < bars.length ? index : null);
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (bars.length === 0) return;
    const last = bars.length - 1;
    const current = active ?? last;
    let next: number | null = null;
    if (event.key === 'ArrowRight') next = Math.min(last, current + 1);
    else if (event.key === 'ArrowLeft') next = Math.max(0, active == null ? last : current - 1);
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = last;
    else if (event.key === 'Escape' && active != null) {
      event.stopPropagation();
      setActive(null);
      return;
    }
    if (next == null) return;
    event.preventDefault();
    setKeyboard(true);
    setActive(next);
  };

  const activeBar = active != null ? bars[active] : null;
  const readoutX = active != null ? center(active) : 0;
  const readoutY = activeBar ? y(activeBar.value) : 0;
  const readoutValueText = activeBar ? readoutValue(activeBar, costs) : '';
  const readoutLabel = activeBar ? barLabel(activeBar.key, bucket) : '';

  return (
    <div
      ref={boxRef}
      className="br-cost-chart"
      role="group"
      tabIndex={0}
      aria-label={copy.chartLabel(bucket, costs)}
      aria-describedby={activeBar && keyboard ? readoutId : undefined}
      data-testid="cost-chart"
      onPointerMove={(event) => pick(event.clientX)}
      onPointerLeave={() => {
        if (!keyboard) setActive(null);
      }}
      onKeyDown={onKeyDown}
      onBlur={() => {
        if (keyboard) setActive(null);
      }}
    >
      <svg width={Math.max(0, width)} height={HEIGHT} aria-hidden="true" focusable="false">
        <text ref={probeRef} className="br-cost-chart__probe" x={-1000} y={-1000} />
        {width > 0 ? (
          <>
            {ticks.map((value, index) => (
              <g key={value} className="br-cost-chart__ytick">
                <line x1={left - TICK} x2={left} y1={y(value)} y2={y(value)} />
                <text x={left - TICK - TICK_GAP} y={y(value)} dy="0.35em" textAnchor="end">
                  {yLabels[index]}
                </text>
              </g>
            ))}
            {bars.map((bar, index) =>
              bar.value > 0 ? (
                <rect
                  key={bar.key}
                  className="br-cost-chart__bar"
                  data-active={index === active ? '' : undefined}
                  data-testid="cost-chart-bar"
                  x={center(index) - barWidth / 2}
                  width={barWidth}
                  y={y(bar.value)}
                  height={Math.max(1, MARGIN.top + plotHeight - y(bar.value))}
                />
              ) : null
            )}
            <line
              className="br-cost-chart__axis"
              x1={left}
              x2={left}
              y1={MARGIN.top}
              y2={MARGIN.top + plotHeight}
            />
            <line
              className="br-cost-chart__axis"
              x1={left}
              x2={left + plotWidth}
              y1={MARGIN.top + plotHeight}
              y2={MARGIN.top + plotHeight}
            />
            {shown.map(({ bar, index }) => {
              const [line1, line2] = xLabel(bar.key, bucket, index === 0);
              const x = center(index);
              const base = MARGIN.top + plotHeight;
              return (
                <g key={bar.key} className="br-cost-chart__xtick">
                  <line x1={x} x2={x} y1={base} y2={base + TICK} />
                  <text x={x} y={base + TICK + TICK_GAP} dy="0.8em" textAnchor="middle">
                    {line1}
                  </text>
                  {line2 ? (
                    <text
                      x={x}
                      y={base + TICK + TICK_GAP + 18}
                      dy="0.8em"
                      textAnchor="middle"
                      className="br-cost-chart__year"
                    >
                      {line2}
                    </text>
                  ) : null}
                </g>
              );
            })}
          </>
        ) : null}
      </svg>
      {activeBar ? (
        <div
          id={readoutId}
          className="br-cost-chart__readout"
          role="status"
          data-testid="cost-chart-readout"
          style={
            {
              '--readout-x': `${readoutX}px`,
              '--readout-y': `${readoutY}px`,
              '--readout-min': `${left}px`,
            } as React.CSSProperties
          }
          data-edge={readoutX < width * 0.2 ? 'start' : readoutX > width * 0.8 ? 'end' : undefined}
        >
          <span className="br-cost-chart__readout-value" aria-hidden="true">
            {readoutValueText}
          </span>
          <span className="br-cost-chart__readout-label" aria-hidden="true">
            {readoutLabel}
          </span>
          <span className="sr-only">{copy.barReadout(readoutLabel, readoutValueText)}</span>
        </div>
      ) : null}
    </div>
  );
}
