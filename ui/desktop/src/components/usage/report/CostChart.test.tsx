import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CostChart, niceTicks, tickLabel } from './CostChart';
import type { ChartBar } from './costReportData';

const bar = (key: string, value: number, extra: Partial<ChartBar> = {}): ChartBar => ({
  key,
  value,
  partial: false,
  tokens: value * 1000,
  cost: value,
  ...extra,
});

describe('niceTicks', () => {
  it('steps by 1, 2 or 5 from zero to just past the largest value', () => {
    expect(niceTicks(9.3, 4)).toEqual([0, 5, 10]);
    expect(niceTicks(0.42, 4)).toEqual([0, 0.2, 0.4, 0.6]);
    expect(niceTicks(1_234_567, 4)).toEqual([0, 500_000, 1_000_000, 1_500_000]);
  });

  it('draws one zero line when nothing was used', () => {
    expect(niceTicks(0, 4)).toEqual([0]);
  });
});

describe('tickLabel', () => {
  it('writes dollars to the precision of the step, and tokens compactly', () => {
    expect(tickLabel(0, true, 5)).toBe('$0');
    expect(tickLabel(10, true, 5)).toBe('$10');
    expect(tickLabel(0.2, true, 0.2)).toBe('$0.20');
    expect(tickLabel(1_500_000, false, 500_000)).toBe('1.5M');
  });
});

describe('CostChart', () => {
  const rect = Element.prototype.getBoundingClientRect;
  beforeEach(() => {
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (
      this: Element
    ) {
      return this.classList.contains('br-cost-chart')
        ? ({ width: 640, height: 168, top: 0, left: 0, right: 640, bottom: 168 } as DOMRect)
        : rect.call(this);
    });
  });
  afterEach(() => vi.restoreAllMocks());

  const bars = [
    bar('2026-12-01', 1),
    bar('2026-12-02', 0),
    bar('2026-12-03', 4, { partial: true }),
  ];

  it('draws a bar for each day with usage, and names what it shows', () => {
    render(<CostChart bars={bars} bucket="day" costs />);
    const chart = screen.getByTestId('cost-chart');
    expect(chart).toHaveAccessibleName(/cost by day/i);
    // A day with nothing draws no bar; the keys below still read it.
    expect(screen.getAllByTestId('cost-chart-bar')).toHaveLength(2);
  });

  it('reads a bar with the arrow keys and lets it go with Escape', () => {
    render(<CostChart bars={bars} bucket="day" costs />);
    const chart = screen.getByTestId('cost-chart');
    chart.focus();
    fireEvent.keyDown(chart, { key: 'End' });
    const readout = screen.getByTestId('cost-chart-readout');
    expect(readout).toHaveTextContent('at least $4.00');
    expect(chart).toHaveAttribute('aria-describedby', readout.id);
    fireEvent.keyDown(chart, { key: 'ArrowLeft' });
    expect(screen.getByTestId('cost-chart-readout')).toHaveTextContent('$0.00');
    fireEvent.keyDown(chart, { key: 'Escape' });
    expect(screen.queryByTestId('cost-chart-readout')).toBeNull();
  });

  it('draws tokens and no dollar while costs are hidden', () => {
    render(
      <CostChart bars={bars.map((b) => ({ ...b, value: b.tokens }))} bucket="day" costs={false} />
    );
    const chart = screen.getByTestId('cost-chart');
    expect(chart).toHaveAccessibleName(/tokens by day/i);
    expect(chart.textContent).not.toMatch(/\$/);
  });
});
