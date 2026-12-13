import {
  memo,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
} from 'react';
import { ChevronLeft, ChevronRight } from '../../components/icons/app-icons';
import { Button } from '../../components/ui/button';
import type { ScientificProps } from '../protocol';
import { inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import { PlotZoom, revealPlotPoint } from './PlotZoom';
import {
  chartData,
  layoutChart,
  nearestMark,
  SERIES_PER_PAGE,
  type ChartKind,
  type ChartLayout,
  type Mark,
  type Point,
} from './chartGeometry';
import './Charts.css';

const dash = [undefined, '7 4', '3 3', '9 4 2 4', '1 4'];

function describePoint({ x, y, label, series, bin }: Point) {
  if (bin) {
    const range =
      bin.lower === bin.upper
        ? String(bin.lower)
        : `[${bin.lower}, ${bin.upper}${bin.inclusive ? ']' : ')'}`;
    return { text: `Range ${range} · Count ${y}`, context: { range, count: y } };
  }
  return {
    text: [series, label, `x ${x}`, `y ${y}`].filter(Boolean).join(' · '),
    context: { ...(series ? { series } : {}), ...(label ? { label } : {}), x, y },
  };
}

function SeriesLegend({
  series,
  selected,
  choose,
}: {
  series: string[];
  selected: string | undefined;
  choose: (name: string | undefined) => void;
}) {
  const itemMenu = useItemMenu();
  function seriesMenu(event: MouseEvent, name: string) {
    const series = name || 'Unlabeled';
    itemMenu(event, series, { series });
  }
  if (series.length === 1)
    return series[0] ? (
      <div
        className="br-a2ui-chart-key"
        {...inspectOnPress((event) => seriesMenu(event, series[0]))}
      >
        <span data-ink={0} />
        <bdi>{series[0]}</bdi>
      </div>
    ) : null;
  return (
    <div className="br-a2ui-chart-legend" role="group" aria-label="Isolate a series">
      {series.map((name, i) => (
        <Button
          type="button"
          variant="ghost"
          size="xs"
          key={name}
          className="br-a2ui-chart-key"
          aria-pressed={name === selected}
          title={
            selected === name ? 'Show all series' : 'Show only ' + (name || 'unlabeled series')
          }
          onClick={() => choose(name === selected ? undefined : name)}
          {...inspectOnPress((event) => seriesMenu(event, name))}
        >
          <span data-ink={i} />
          <bdi>{name || 'Unlabeled'}</bdi>
        </Button>
      ))}
    </div>
  );
}

const Marks = memo(function Marks({ layout, kind }: { layout: ChartLayout; kind: ChartKind }) {
  const { left, right, bottom, baseline, xTicks, yTicks, paths } = layout;
  return (
    <>
      {kind === 'Histogram' && (
        <>
          <text x={left} y={14}>
            Count
          </text>
          <text x={(left + right) / 2} y={bottom + 43} textAnchor="middle">
            Value
          </text>
        </>
      )}
      {yTicks.map(({ position, label }) => (
        <g key={label}>
          <line x1={left} x2={right} y1={position} y2={position} className="br-a2ui-chart-grid" />
          <text textAnchor="end" x={left - 10} y={position + 4}>
            {label}
          </text>
        </g>
      ))}
      {xTicks.map(({ position, label, labelX }, i) => (
        <g key={i}>
          <line
            x1={position}
            x2={position}
            y1={bottom}
            y2={bottom + 4}
            className="br-a2ui-chart-baseline"
          />
          <text textAnchor="middle" x={labelX} y={bottom + 22}>
            {label}
          </text>
        </g>
      ))}
      <line x1={left} x2={right} y1={bottom} y2={bottom} className="br-a2ui-chart-baseline" />
      {layout.bars && baseline !== bottom && (
        <line x1={left} x2={right} y1={baseline} y2={baseline} className="br-a2ui-chart-baseline" />
      )}
      {paths.map(({ trace, dots }, i) => (
        <g key={i} data-ink={i}>
          {trace && (
            <path
              d={trace}
              data-series-index={i}
              fill="none"
              stroke="currentColor"
              strokeWidth={2}
              strokeDasharray={dash[i]}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          )}
          {dots && (
            <path d={dots} fill="currentColor" fillOpacity={kind === 'Scatter plot' ? 0.88 : 1} />
          )}
        </g>
      ))}
    </>
  );
});

function Cursor({ mark, layout }: { mark: Mark; layout: ChartLayout }) {
  const { cx, cy, width, color } = mark;
  return (
    <g data-ink={color} className="br-a2ui-chart-cursor">
      {layout.bars ? (
        <rect
          x={cx - width / 2}
          y={Math.min(cy, layout.baseline)}
          width={Math.max(1, width)}
          height={Math.max(1, Math.abs(cy - layout.baseline))}
          stroke="var(--text-default)"
          fill="none"
          strokeWidth={2}
        />
      ) : (
        <path
          d={`M${layout.left} ${cy}H${cx}V${layout.bottom}`}
          stroke="currentColor"
          fill="none"
          strokeDasharray="3 3"
        />
      )}
      <circle
        cx={cx}
        cy={cy}
        r={5}
        fill="var(--background-default)"
        stroke="currentColor"
        strokeWidth={2.5}
      />
    </g>
  );
}

function SeriesPlot({
  kind,
  points,
  series,
  ask,
  readOnly,
}: {
  kind: ChartKind;
  points: Point[];
  series: string[];
} & Pick<ScientificProps, 'ask' | 'readOnly'>) {
  const itemMenu = useItemMenu();
  const keyboardMenu = useRef(false);
  const container = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(540);
  useLayoutEffect(() => {
    const node = container.current;
    if (!node || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry?.contentRect.width) setWidth(Math.max(220, Math.floor(entry.contentRect.width)));
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const layout = useMemo(
    () => layoutChart(kind, points, series, width),
    [kind, points, series, width]
  );
  const { marks, height } = layout;
  const [selection, setSelection] = useState<{ index: number; text: string }>();
  const [hover, setHover] = useState<Mark | null>(null);
  // A streamed replacement must not silently change the point the user chose.
  const previous = selection && marks[selection.index];
  const cursor =
    selection && previous && JSON.stringify(previous.point) === selection.text
      ? selection.index
      : -1;
  const selected = marks[cursor];
  const detail = selected ? describePoint(selected.point) : undefined;
  const preview = hover && marks.includes(hover) ? hover : undefined;
  const item = kind === 'Histogram' ? 'bin' : layout.bars ? 'bar' : 'point';
  const help = useId();
  const move = (next: number, reveal = true) => {
    const index = Math.max(0, Math.min(marks.length - 1, next));
    if (reveal) revealPlotPoint(container.current, marks[index].cx, marks[index].cy);
    setSelection({ index, text: JSON.stringify(marks[index].point) });
    setHover(null);
  };
  function keyDown(event: KeyboardEvent<HTMLDivElement>) {
    keyboardMenu.current = event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10');
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key === 'Escape' && (selection || hover !== null)) {
      setHover(null);
      setSelection(undefined);
      event.stopPropagation();
      event.preventDefault();
      return;
    }
    const keys = new Map([
      ['Enter', cursor],
      [' ', cursor],
      ['ArrowRight', cursor + 1],
      ['ArrowUp', cursor + 1],
      ['ArrowLeft', cursor - 1],
      ['ArrowDown', cursor - 1],
      ['Home', 0],
      ['End', marks.length - 1],
      ['PageUp', cursor + 10],
      ['PageDown', cursor - 10],
    ]);
    const next = keys.get(event.key);
    if (next === undefined) return;
    event.stopPropagation();
    event.preventDefault();
    move(next);
  }
  function nearest(event: MouseEvent<HTMLDivElement>) {
    const rect = event.currentTarget.getBoundingClientRect();
    return nearestMark(
      layout,
      event.clientX - rect.left,
      event.clientY - rect.top,
      rect.width / width || 1,
      rect.height / height || 1
    );
  }
  function openMenu(event: MouseEvent<HTMLDivElement>) {
    const menu = event.type === 'contextmenu';
    const keyboard =
      menu &&
      (keyboardMenu.current ||
        event.button === -1 ||
        (!event.clientX && !event.clientY && event.button === 0));
    keyboardMenu.current = false;
    const index = keyboard ? cursor : nearest(event);
    setHover(null);
    if (marks[index]) {
      const { text, context } = describePoint(marks[index].point);
      // A touch or pen press can still become a pan. Commit only on a menu or click.
      if (menu) move(index, false);
      itemMenu(event, text, context);
      return;
    }
    // A line segment between two observations does not itself report a value.
    const path = event.target instanceof Element && event.target.getAttribute('data-series-index');
    if (!keyboard && path && series[Number(path)]) {
      const name = series[Number(path)];
      itemMenu(event, name, { series: name });
    }
  }

  return (
    <>
      <PlotZoom>
        <div
          ref={container}
          className="br-a2ui-chart-plot"
          role="slider"
          tabIndex={0}
          aria-label={`${kind} ${item}`}
          aria-valuemin={0}
          aria-valuemax={marks.length}
          aria-valuenow={cursor + 1}
          aria-valuetext={
            detail ? `${cursor + 1} of ${marks.length}, ${detail.text}` : `No ${item} selected`
          }
          aria-describedby={help}
          onKeyDown={keyDown}
          onPointerMove={(event) => {
            if (event.pointerType !== 'touch') setHover(marks[nearest(event)] ?? null);
          }}
          onPointerLeave={() => setHover(null)}
          onPointerCancel={() => setHover(null)}
          {...inspectOnPress(openMenu, () => {
            keyboardMenu.current = false;
          })}
          onClick={(event) => {
            const index = nearest(event);
            if (index >= 0) move(index, false);
          }}
        >
          <svg
            aria-hidden="true"
            viewBox={`0 0 ${width} ${height}`}
            width="100%"
            height={height}
            preserveAspectRatio="none"
          >
            <Marks layout={layout} kind={kind} />
            {(preview || selected) && <Cursor mark={preview ?? selected} layout={layout} />}
          </svg>
          {preview && (
            <div
              className="br-a2ui-chart-tooltip"
              aria-hidden="true"
              style={{
                [preview.cx > width / 2 ? 'right' : 'left']:
                  `${(100 * (preview.cx > width / 2 ? width - preview.cx : preview.cx)) / width}%`,
                [preview.cy > height / 2 ? 'bottom' : 'top']:
                  preview.cy > height / 2 ? height - preview.cy : preview.cy,
              }}
            >
              <bdi>{describePoint(preview.point).text}</bdi>
            </div>
          )}
        </div>
      </PlotZoom>
      <span id={help} className="sr-only">
        Select a {item} with the arrow keys. Home and End move to the first and last. Page Up and
        Page Down move ten at a time. Open the context menu for actions. Escape clears the
        selection.
      </span>
      <div className="br-a2ui-chart-readout">
        <div className="br-a2ui-chart-stepper">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            shape="round"
            aria-label={'Previous ' + item}
            disabled={cursor <= 0}
            onClick={() => move(cursor - 1)}
          >
            <ChevronLeft aria-hidden />
          </Button>
          <span>
            {cursor + 1} / {marks.length}
          </span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            shape="round"
            aria-label={'Next ' + item}
            disabled={cursor === marks.length - 1}
            onClick={() => move(cursor + 1)}
          >
            <ChevronRight aria-hidden />
          </Button>
        </div>
        <div
          aria-live="polite"
          aria-atomic="true"
          className="br-a2ui-chart-value"
          {...inspectOnPress((event) => {
            if (detail) itemMenu(event, detail.text, detail.context);
          })}
        >
          {detail ? (
            <bdi>{detail.text}</bdi>
          ) : (
            <span>Select a {item} or use the arrow keys to inspect its values.</span>
          )}
        </div>
        {detail &&
          !readOnly &&
          (JSON.stringify(detail.context).length > 1800 ? (
            <span>Selection too long to include in a draft.</span>
          ) : (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => ask(`What does this ${item} tell us?`, detail.context)}
            >
              Ask about {item}
            </Button>
          ))}
      </div>
    </>
  );
}

function Chart({ kind, component, ask, readOnly }: ScientificProps & { kind: ChartKind }) {
  const data = useMemo(() => chartData(kind, component), [component, kind]);
  const names = useMemo(() => [...new Set(data.map((p) => p.series || ''))], [data]);
  const [page, setPage] = useState(0);
  const [focused, setFocused] = useState<string>();
  const offset =
    Math.max(0, Math.min(page, Math.ceil(names.length / SERIES_PER_PAGE) - 1)) * SERIES_PER_PAGE;
  const series = useMemo(() => names.slice(offset, offset + SERIES_PER_PAGE), [names, offset]);
  const isolate = focused !== undefined && series.includes(focused) ? focused : undefined;
  const points = useMemo(
    () =>
      data.filter((p) =>
        isolate !== undefined ? (p.series || '') === isolate : series.includes(p.series || '')
      ),
    [data, series, isolate]
  );
  const size =
    kind === 'Histogram' && Array.isArray(component.values)
      ? component.values.length
      : points.length;
  const visible = (isolate === undefined ? series : [isolate]).map((name) => name || 'Unlabeled');
  const seriesText = visible.join(', ');
  const pageText = `${offset + 1}–${offset + series.length} of ${names.length}`;
  useViewDetails(
    !points.length
      ? {}
      : kind === 'Histogram'
        ? { Values: size, Bins: points.length }
        : {
            Points: size,
            ...(series.length === 1 && !series[0]
              ? {}
              : { Series: seriesText.length <= 240 ? seriesText : visible.length }),
            ...(names.length > SERIES_PER_PAGE ? { 'Series page': pageText } : {}),
          }
  );
  if (!points.length) return <p>There are no valid values to plot.</p>;
  const go = (step: number) => {
    setPage(offset / SERIES_PER_PAGE + step);
    setFocused(undefined);
  };
  return (
    <div className="br-a2ui-chart">
      <div className="br-a2ui-chart-tools">
        <span>
          {kind === 'Histogram'
            ? `${size} ${size === 1 ? 'value' : 'values'} · ${points.length} ${points.length === 1 ? 'bin' : 'bins'}`
            : `${size} ${size === 1 ? 'point' : 'points'}`}
        </span>
        {names.length > SERIES_PER_PAGE && (
          <div className="br-a2ui-chart-stepper">
            <Button
              size="sm"
              shape="round"
              type="button"
              variant="ghost"
              aria-label="Previous series"
              disabled={offset === 0}
              onClick={() => go(-1)}
            >
              <ChevronLeft aria-hidden />
            </Button>
            <span>Series {pageText}</span>
            <Button
              size="sm"
              shape="round"
              type="button"
              variant="ghost"
              aria-label="Next series"
              disabled={offset + series.length >= names.length}
              onClick={() => go(1)}
            >
              <ChevronRight aria-hidden />
            </Button>
          </div>
        )}
        <SeriesLegend series={series} selected={isolate} choose={setFocused} />
      </div>
      <SeriesPlot
        key={component.id}
        points={points}
        kind={kind}
        series={series}
        ask={ask}
        readOnly={readOnly}
      />
    </div>
  );
}

export function LineChart(props: ScientificProps) {
  return <Chart {...props} kind="Line chart" />;
}
export function ScatterPlot(props: ScientificProps) {
  return <Chart {...props} kind="Scatter plot" />;
}
export function BarChart(props: ScientificProps) {
  return <Chart {...props} kind="Bar chart" />;
}
export function Histogram(props: ScientificProps) {
  return <Chart {...props} kind="Histogram" />;
}
