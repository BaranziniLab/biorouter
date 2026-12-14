import { fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { BarChart, Histogram, LineChart, ScatterPlot } from './Charts';
import { chartData, layoutChart, nearestMark } from './chartGeometry';

const interactions = vi.hoisted(() => ({ menu: vi.fn(), details: vi.fn() }));
vi.mock('../viewInteraction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../viewInteraction')>()),
  useItemMenu: () => interactions.menu,
  useViewDetails: interactions.details,
}));
beforeEach(() => {
  interactions.menu.mockClear();
  interactions.details.mockClear();
});

const sample = [
  { series: 'North', label: 'Second', x: 2, y: 15 },
  { series: 'South', label: 'First', x: 1, y: -8 },
  { series: 'North', label: 'First', x: 1, y: 10 },
];
const props = () => ({
  component: { id: 'plot', component: 'LineChart', points: sample },
  readOnly: false,
  ask: vi.fn(),
});

describe('chart exploration', () => {
  it('orders points without changing input and drafts only after an explicit request', () => {
    const input = props();
    render(<LineChart {...input} />);
    const slider = screen.getByRole('slider', { name: 'Line chart point' });
    expect(slider).toHaveAttribute('aria-valuetext', 'No point selected');
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
    fireEvent.keyDown(slider, { key: 'ArrowRight' });
    expect(slider).toHaveAttribute('aria-valuetext', '1 of 3, North · First · x 1 · y 10');
    fireEvent.keyDown(slider, { key: 'ArrowRight' });
    expect(slider).toHaveAttribute('aria-valuetext', '2 of 3, South · First · x 1 · y -8');
    expect(input.ask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Ask about point' }));
    expect(input.ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), sample[1]);
    expect(sample.map((p) => p.x)).toEqual([2, 1, 1]);
    fireEvent.keyDown(slider, { key: 'End' });
    expect(slider).toHaveAttribute('aria-valuenow', '3');
    fireEvent.keyDown(slider, { key: 'Escape' });
    expect(slider).toHaveAttribute('aria-valuenow', '0');
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
  });

  it('distinguishes pointer exploration from a committed selection', () => {
    const { ask } = props();
    const component = {
      id: 'plot',
      component: 'ScatterPlot',
      points: [
        { x: 0, y: 1 },
        { x: 2, y: 3 },
      ],
    };
    const { container } = render(<ScatterPlot component={component} ask={ask} readOnly={false} />);
    const slider = screen.getByRole('slider');
    fireEvent.pointerMove(slider, { clientX: 521, clientY: 17, pointerType: 'mouse' });
    expect(container.querySelector('.br-a2ui-chart-tooltip')).not.toBeNull();
    expect(slider).toHaveAttribute('aria-valuenow', '0');
    fireEvent.click(slider, { clientX: 521, clientY: 17 });
    expect(slider).toHaveAttribute('aria-valuenow', '2');
    expect(container.querySelector('.br-a2ui-chart-tooltip')).toBeNull();
    fireEvent.pointerMove(slider, { clientX: 30, clientY: 234, pointerType: 'mouse' });
    fireEvent.pointerLeave(slider);
    expect(slider).toHaveAttribute('aria-valuenow', '2');
    expect(ask).not.toHaveBeenCalled();
  });

  it('isolates a series and rejects a selection replaced by a later surface update', () => {
    const input = props();
    const { rerender } = render(<LineChart {...input} />);
    const north = screen.getByRole('button', { name: 'North' });
    fireEvent.click(north);
    expect(north).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('slider')).toHaveAttribute('aria-valuemax', '2');
    fireEvent.click(north);
    fireEvent.click(screen.getByRole('button', { name: 'Next point' }));
    expect(screen.getByRole('button', { name: 'Ask about point' })).toBeEnabled();
    const updated = sample.map((p) => ({ ...p, y: 42 }));
    rerender(<LineChart {...input} component={{ ...input.component, points: updated }} />);
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
    expect(input.ask).not.toHaveBeenCalled();
  });

  it('keeps the legend bounded and every series reachable on a read-only surface', () => {
    const points = Array.from({ length: 7 }, (_, i) => ({ x: i, y: 1, series: 'Run ' + i }));
    const input = props();
    render(
      <BarChart {...input} readOnly component={{ id: 'plot', component: 'BarChart', points }} />
    );
    const legend = screen.getByRole('group', { name: 'Isolate a series' });
    expect(within(legend).getAllByRole('button')).toHaveLength(5);
    fireEvent.click(screen.getByRole('button', { name: 'Next series' }));
    const slider = screen.getByRole('slider');
    fireEvent.keyDown(slider, { key: 'End' });
    expect(slider).toHaveAttribute('aria-valuetext', '2 of 2, Run 6 · x 6 · y 1');
    expect(screen.queryByRole('button', { name: /Ask/ })).toBeNull();
    expect(input.ask).not.toHaveBeenCalled();
  });

  it('shows histogram ranges with exact boundary ownership and asks about only that bin', () => {
    const { ask } = props();
    const component = { id: 'bins', component: 'Histogram', values: [0, 1, 1, 2, 3, 4], bins: 4 };
    render(<Histogram component={component} ask={ask} readOnly={false} />);
    const slider = screen.getByRole('slider', { name: 'Histogram bin' });
    fireEvent.keyDown(slider, { key: 'Home' });
    expect(slider).toHaveAttribute('aria-valuetext', '1 of 4, Range [0, 1) · Count 1');
    fireEvent.click(screen.getByRole('button', { name: 'Next bin' }));
    expect(slider).toHaveAttribute('aria-valuetext', '2 of 4, Range [1, 2) · Count 2');
    fireEvent.keyDown(slider, { key: 'End' });
    fireEvent.click(screen.getByRole('button', { name: 'Ask about bin' }));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), { range: '[3, 4]', count: 2 });
  });

  it('batches a full scatter plot while preserving every point for keyboard navigation', () => {
    const points = Array.from({ length: 10000 }, (_, x) => ({ x, y: Math.sin(x) }));
    const { container } = render(
      <ScatterPlot {...props()} component={{ id: 'dense', component: 'ScatterPlot', points }} />
    );
    const slider = screen.getByRole('slider');
    expect(container.querySelectorAll('.br-a2ui-chart-plot svg *').length).toBeLessThan(60);
    expect(slider).toHaveAttribute('aria-valuemax', '10000');
    fireEvent.keyDown(slider, { key: 'End' });
    fireEvent.keyDown(slider, { key: 'PageDown' });
    expect(slider).toHaveAttribute('aria-valuenow', '9990');
  });

  it('does not put truncated or hidden values in a draft', () => {
    const points = [{ x: 0, y: 1, label: 'a'.repeat(1900) }];
    render(
      <ScatterPlot {...props()} component={{ id: 'long', component: 'ScatterPlot', points }} />
    );
    fireEvent.keyDown(screen.getByRole('slider'), { key: 'Home' });
    expect(screen.getByText('Selection too long to include in a draft.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Ask/ })).toBeNull();
  });
});

describe('chart item actions', () => {
  it('preserves full labels and series through sorting, inspection and drafting', () => {
    const prefix = 'Long sample name '.repeat(9);
    const points = [
      { x: 2, y: 4, label: prefix + 'B', series: prefix + '2' },
      { x: 1, y: 7, label: prefix + 'A', series: prefix + '1' },
    ];
    const input = props();
    const component = { id: 'long', component: 'BarChart', points };
    const { rerender } = render(<BarChart {...input} component={component} />);
    const slider = screen.getByRole('slider');
    fireEvent.keyDown(slider, { key: 'Home' });
    const text = [points[1].series, points[1].label, 'x 1', 'y 7'].join(' · ');
    expect(slider).toHaveAttribute('aria-valuetext', '1 of 2, ' + text);
    fireEvent.contextMenu(screen.getByText(text));
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(expect.anything(), text, points[1]);
    expect(interactions.details).toHaveBeenCalledWith({ Series: 2, Points: 2 });
    fireEvent.click(screen.getByRole('button', { name: 'Ask about bar' }));
    expect(input.ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), points[1]);
    const changed = [points[0], { ...points[1], label: prefix + 'C' }];
    rerender(<BarChart {...input} component={{ ...component, points: changed }} />);
    expect(slider).toHaveAttribute('aria-valuetext', 'No bar selected');
  });

  it.each(['touch', 'pen'])('inspects a %s press without selecting on a pan', (pointerType) => {
    const input = props();
    render(<LineChart {...input} />);
    const slider = screen.getByRole('slider');
    const [north] = layoutChart('Line chart', sample, ['North', 'South'], 540).marks;
    fireEvent.keyDown(slider, { key: 'End' });
    fireEvent.pointerDown(slider, { pointerType, clientX: north.cx, clientY: north.cy });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'North · First · x 1 · y 10',
      sample[2]
    );
    fireEvent.pointerCancel(slider, { pointerType });
    expect(slider).toHaveAttribute('aria-valuenow', '3');
    const legend = screen.getByRole('button', { name: 'South' });
    fireEvent.pointerDown(legend, { pointerType });
    expect(interactions.menu).toHaveBeenLastCalledWith(expect.anything(), 'South', {
      series: 'South',
    });
    expect(legend).toHaveAttribute('aria-pressed', 'false');
    expect(input.ask).not.toHaveBeenCalled();
  });

  it('leaves empty space outside a 12px target unclaimed on a zoomed, scrolled plot', () => {
    const input = props();
    render(<LineChart {...input} />);
    const slider = screen.getByRole('slider');
    const [north] = layoutChart('Line chart', sample, ['North', 'South'], 540).marks;
    const bounds = vi
      .spyOn(slider, 'getBoundingClientRect')
      .mockReturnValue(new DOMRect(-50, -20, 540 * 3, 270 * 3));
    const clientX = north.cx * 3 - 50;
    const clientY = north.cy * 3 - 20;
    fireEvent.contextMenu(slider, { button: 2, clientX: clientX + 13, clientY });
    fireEvent.click(slider, { clientX, clientY: clientY + 13 });
    expect(interactions.menu).not.toHaveBeenCalled();
    expect(slider).toHaveAttribute('aria-valuenow', '0');
    fireEvent.contextMenu(slider, { button: 2, clientX: clientX + 11, clientY });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'North · First · x 1 · y 10',
      sample[2]
    );
    bounds.mockRestore();
  });

  it('uses the right-clicked observation rather than stale hover or a previous selection', () => {
    const input = props();
    render(<LineChart {...input} />);
    const slider = screen.getByRole('slider');
    const chart = layoutChart('Line chart', sample, ['North', 'South'], 540);
    const [north, south] = chart.marks;
    fireEvent.keyDown(slider, { key: 'End' });
    fireEvent.pointerMove(slider, { clientX: north.cx, clientY: north.cy });
    fireEvent.contextMenu(slider, { button: 2, clientX: south.cx, clientY: south.cy });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'South · First · x 1 · y -8',
      sample[1]
    );
    expect(slider).toHaveAttribute('aria-valuenow', '2');
    expect(input.ask).not.toHaveBeenCalled();
    fireEvent.contextMenu(slider, { button: 2, clientX: 250, clientY: 180 });
    expect(interactions.menu).toHaveBeenCalledTimes(1);
  });

  it('anchors keyboard context menus to the selected point and includes the displayed series', () => {
    const input = props();
    render(<ScatterPlot {...input} component={{ ...input.component, component: 'ScatterPlot' }} />);
    const slider = screen.getByRole('slider');
    fireEvent.keyDown(slider, { key: 'Home' });
    fireEvent.keyDown(slider, { key: 'F10', shiftKey: true });
    fireEvent.contextMenu(slider, { clientX: 260, clientY: 160 });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'North · First · x 1 · y 10',
      sample[2]
    );
    expect(interactions.details).toHaveBeenCalledWith({ Series: 'North, South', Points: 3 });
    const legend = screen.getByRole('button', { name: 'North' });
    fireEvent.contextMenu(legend);
    expect(interactions.menu).toHaveBeenLastCalledWith(expect.anything(), 'North', {
      series: 'North',
    });
    expect(legend).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(legend);
    expect(interactions.details).toHaveBeenCalledWith({ Series: 'North', Points: 2 });
    expect(input.ask).not.toHaveBeenCalled();
  });

  it('distinguishes a line segment from a reported measurement', () => {
    const input = props();
    const { container } = render(<LineChart {...input} />);
    const segment = container.querySelector('path[data-series-index="0"]')!;
    fireEvent.contextMenu(segment, { button: 2, clientX: 260, clientY: 42 });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(expect.anything(), 'North', {
      series: 'North',
    });
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
  });

  it('uses the scaled plot bounds for signed bars, even after scrolling', () => {
    const input = props();
    render(<BarChart {...input} component={{ ...input.component, component: 'BarChart' }} />);
    const slider = screen.getByRole('slider');
    const { marks, baseline } = layoutChart('Bar chart', sample, ['North', 'South'], 540);
    const south = marks[1];
    const zoomIn = screen.getByRole('button', { name: 'Zoom in' });
    fireEvent.click(zoomIn);
    fireEvent.click(zoomIn);
    expect(interactions.details).toHaveBeenCalledWith({ Zoom: '150%' });
    const bounds = vi
      .spyOn(slider, 'getBoundingClientRect')
      .mockReturnValue(new DOMRect(-95, 44, 540 * 1.5, 270 * 1.5));
    fireEvent.contextMenu(slider, {
      button: 2,
      clientX: -95 + south.cx * 1.5,
      clientY: 44 + ((south.cy + baseline) / 2) * 1.5,
    });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'South · First · x 1 · y -8',
      sample[1]
    );
    bounds.mockRestore();
    fireEvent.click(screen.getByRole('button', { name: 'Reset zoom' }));
    expect(slider).toHaveAttribute('aria-valuenow', '2');
    expect(input.ask).not.toHaveBeenCalled();
  });

  it('offers the visible bin range and count for copying without implicitly drafting', () => {
    const input = props();
    const component = { id: 'bins', component: 'Histogram', values: [0, 1, 2, 3, 4], bins: 4 };
    render(<Histogram {...input} readOnly component={component} />);
    const chart = layoutChart('Histogram', chartData('Histogram', component), [''], 540);
    const last = chart.marks[3];
    fireEvent.contextMenu(screen.getByRole('slider'), {
      button: 2,
      clientX: last.cx,
      clientY: (last.cy + chart.baseline) / 2,
    });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'Range [3, 4] · Count 2',
      { range: '[3, 4]', count: 2 }
    );
    expect(interactions.details).toHaveBeenCalledWith({ Values: 5, Bins: 4 });
    expect(input.ask).not.toHaveBeenCalled();
  });
});

describe('chart geometry', () => {
  it('includes the visible square corners but keeps bar padding fixed at 300%', () => {
    const layout = layoutChart('Scatter plot', sample, ['North', 'South'], 540);
    const [circle, square] = layout.marks;
    expect(nearestMark(layout, circle.cx * 3 + 8.9, circle.cy * 3 - 8.9, 3, 3)).toBe(-1);
    expect(nearestMark(layout, square.cx * 3 + 8.9, square.cy * 3 - 8.9, 3, 3)).toBe(1);
    expect(nearestMark(layout, square.cx * 3 + 10, square.cy * 3 - 10, 3, 3)).toBe(-1);
    const bars = layoutChart('Bar chart', sample, ['North', 'South'], 540);
    const bar = bars.marks[1];
    const right = (bar.cx + bar.width / 2) * 3;
    const bottom = bar.cy * 3;
    expect(nearestMark(bars, right - 1, bottom - 1, 3, 3)).toBe(1);
    expect(nearestMark(bars, right + 3, bottom, 3, 3)).toBe(-1);
    expect(nearestMark(bars, right, bottom + 5, 3, 3)).toBe(-1);
  });

  it('groups categories, preserves a zero baseline and hits the bar body by x', () => {
    const layout = layoutChart('Bar chart', sample, ['North', 'South'], 540);
    const [north, south, last] = layout.marks;
    expect(north.cx + north.width / 2).toBeLessThan(south.cx - south.width / 2);
    expect(south.cy).toBeGreaterThan(layout.baseline);
    expect(north.cy).toBeLessThan(layout.baseline);
    expect(south.cx).toBeLessThan(last.cx);
    expect(layout.xTicks.map((t) => t.label)).toEqual(['First', 'Second']);
    expect(nearestMark(layout, south.cx, layout.baseline)).toBe(1);
  });

  it('keeps constant samples and empty interior bins inspectable', () => {
    const data = (values: number[]) =>
      chartData('Histogram', { id: 'b', component: 'Histogram', values, bins: 4 });
    expect(data([2, 2, 2])).toEqual([{ x: 2, y: 3, bin: { lower: 2, upper: 2, inclusive: true } }]);
    expect(data([-2, 0, 2]).map((p) => p.y)).toEqual([1, 0, 1, 1]);
  });

  it('assigns decimal boundary observations to the bin beginning there', () => {
    const points = chartData('Histogram', {
      id: 'bins',
      component: 'Histogram',
      bins: 3,
      values: [0.1, 0.2, 0.3, 0.4],
    });
    expect(points.map((p) => p.y)).toEqual([1, 1, 2]);
    expect(points[2].bin?.lower).toBe(0.3);
  });

  it('keeps narrow tick labels visible without moving the data positions', () => {
    const chart = layoutChart(
      'Scatter plot',
      [
        { x: -1e20, y: 0 },
        { x: 1e20, y: 2 },
      ],
      [''],
      220
    );
    expect(chart.xTicks.length).toBeGreaterThan(1);
    for (const tick of chart.xTicks) {
      expect(tick.labelX).toBeGreaterThanOrEqual(tick.label.length * 4.5);
      expect(tick.labelX).toBeLessThanOrEqual(220 - tick.label.length * 4.5);
    }
    expect(chart.marks[0].cx).toBe(chart.left);
    expect(chart.marks[1].cx).toBe(chart.right);
  });

  it('draws finite geometry across extreme domains and responsive sizes', () => {
    const values = [-Number.MAX_VALUE, 0, Number.MAX_VALUE];
    for (const width of [220, 540, 1024]) {
      for (const kind of ['Line chart', 'Bar chart', 'Scatter plot', 'Histogram'] as const) {
        const points =
          kind === 'Histogram'
            ? chartData(kind, { component: 'Histogram', id: 'b', values, bins: 8 })
            : values.map((x) => ({ x, y: x }));
        const layout = layoutChart(kind, points, [''], width);
        for (const mark of layout.marks) {
          expect(mark.cx).toBeGreaterThanOrEqual(layout.left);
          expect(mark.cx).toBeLessThanOrEqual(layout.right);
          expect(mark.cy).toBeGreaterThanOrEqual(layout.top);
          expect(mark.cy).toBeLessThanOrEqual(layout.bottom);
        }
        for (const { trace, dots } of layout.paths)
          expect(trace + dots).not.toMatch(/NaN|Infinity/);
      }
    }
  });

  it('rejects oversized, empty and nonnumeric inputs before computing layout', () => {
    for (const points of [[], [{ x: 1, y: Infinity }], Array(10001).fill({ x: 0, y: 0 })]) {
      expect(chartData('Bar chart', { id: 'a', component: 'BarChart', points })).toEqual([]);
    }
    for (const bins of [0, 1.5, 257]) {
      expect(
        chartData('Histogram', { id: 'b', component: 'Histogram', values: [1], bins })
      ).toEqual([]);
    }
  });
});
