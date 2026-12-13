import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ViewInteraction } from '../viewInteraction';
import { KaplanMeierPlot, ManhattanPlot, VolcanoPlot } from './StatPlots';

const changes = {
  id: 'root',
  component: 'VolcanoPlot',
  points: [
    { label: 'Center', log2FoldChange: 0.5, pValue: 0.001 },
    { label: 'Low', log2FoldChange: -1, pValue: 0.05 },
    { label: 'High', log2FoldChange: 2, pValue: 0 },
  ],
};

const positions = {
  id: 'root',
  component: 'ManhattanPlot',
  points: [
    { label: 'Last', chromosome: 'X', position: 3, pValue: 1 },
    { label: 'Third', chromosome: '10', position: 12, pValue: 0.1 },
    { label: 'Second', chromosome: 'chr2', position: 25, pValue: 0.01 },
    { label: 'First', chromosome: '2', position: 0, pValue: 5e-8 },
  ],
};

const curves = {
  id: 'root',
  component: 'KaplanMeierPlot',
  series: [
    {
      label: 'A',
      points: [
        { time: 0, survival: 1, atRisk: 20 },
        { time: 1, survival: 0.85, atRisk: 17 },
        { time: 3, survival: 0.85, atRisk: 15, censored: true },
      ],
    },
    {
      label: 'B',
      points: [
        { time: 0, survival: 1 },
        { time: 4, survival: 0.75 },
      ],
    },
  ],
};

const askButton = () => screen.getByRole('button', { name: 'Ask about point' });

describe('Statistical plots', () => {
  it('sorts complete feature identifiers and clears a selection when only its suffix changes', () => {
    const prefix = 'x'.repeat(160);
    const points = [
      { ...changes.points[1], label: prefix + 'B' },
      { ...changes.points[0], label: prefix + 'A' },
    ];
    const ask = vi.fn();
    const { rerender } = render(
      <VolcanoPlot component={{ ...changes, points }} ask={ask} readOnly={false} />
    );
    fireEvent.click(screen.getByText('View figure data (2)'));
    const table = within(screen.getByRole('table'));
    fireEvent.click(table.getByRole('button', { name: 'Feature' }));
    const labels = table.getAllByRole('rowheader');
    expect(labels.map((row) => row.textContent)).toEqual([prefix + 'A', prefix + 'B']);
    fireEvent.click(within(labels[0]).getByRole('button'));
    fireEvent.click(askButton());
    expect(ask).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ Feature: prefix + 'A' })
    );
    rerender(
      <VolcanoPlot
        component={{ ...changes, points: [points[0], { ...points[1], label: prefix + 'C' }] }}
        ask={ask}
        readOnly={false}
      />
    );
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
  });

  it('retains exact chromosome and feature names when sorting and inspecting a row', async () => {
    const prefix = 'x'.repeat(200);
    const points = ['A', 'B'].map((suffix) => ({
      ...positions.points[0],
      label: prefix + suffix,
      chromosome: 'chr' + prefix + suffix,
    }));
    const onAsk = vi.fn();
    render(
      <ViewInteraction onAsk={onAsk}>
        <ManhattanPlot component={{ ...positions, points }} ask={vi.fn()} readOnly={false} />
      </ViewInteraction>
    );
    fireEvent.click(screen.getByText('View figure data (2)'));
    const table = within(screen.getByRole('table'));
    const sort = table.getByRole('button', { name: 'Chromosome' });
    fireEvent.click(sort);
    fireEvent.click(sort);
    const first = table.getAllByRole('rowheader')[0];
    expect(first.textContent).toBe(points[1].label);
    fireEvent.contextMenu(first);
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith(
      expect.stringContaining(points[1].chromosome),
      expect.objectContaining({ Feature: points[1].label, Chromosome: points[1].chromosome }),
      expect.objectContaining({ 'Sorted by': 'Chromosome (descending)' })
    );

    fireEvent.click(screen.getByText('View figure data (2)'));
    fireEvent.contextMenu(document.querySelector('.br-stat-note')!);
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(onAsk).toHaveBeenCalledTimes(2);
    expect(onAsk.mock.calls[1][2]).not.toHaveProperty('Sorted by');
    expect(onAsk.mock.calls[1][2]).not.toHaveProperty('Figure data');
  });

  it('carries a visible figure filter into Ask without leaking a hidden or oversized search', async () => {
    const onAsk = vi.fn();
    const points = ['sample A', 'sample B'].map((label) => ({ ...positions.points[0], label }));
    render(
      <ViewInteraction onAsk={onAsk}>
        <ManhattanPlot component={{ ...positions, points }} ask={vi.fn()} readOnly={false} />
      </ViewInteraction>
    );
    const toggle = screen.getByText('View figure data (2)');
    fireEvent.click(toggle);
    const search = screen.getByRole('searchbox', { name: 'Find a label' });
    const inspect = async () => {
      fireEvent.contextMenu(document.querySelector('.br-stat-note')!);
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      return onAsk.mock.lastCall![2];
    };
    fireEvent.change(search, { target: { value: ' sample A ' } });
    expect(await inspect()).toMatchObject({ 'Figure data': '1–1 of 1', Filter: 'sample A' });
    fireEvent.change(search, { target: { value: 'a'.repeat(257) } });
    expect(await inspect()).toMatchObject({
      'Figure data': 'No matches',
      Filter: 'Long filter applied',
    });
    fireEvent.click(toggle);
    expect(await inspect()).not.toHaveProperty('Filter');
  });

  it('uses the actual long-pressed location even when a different series is selected', async () => {
    const prefix = 'series'.repeat(30);
    const series = [
      { label: prefix + 'B', points: [{ time: 0, survival: 1 }] },
      { label: prefix + 'A', points: [{ time: 1, survival: 0 }] },
    ];
    const onAsk = vi.fn();
    const ask = vi.fn();
    render(
      <ViewInteraction onAsk={onAsk}>
        <KaplanMeierPlot component={{ ...curves, series }} ask={ask} readOnly={false} />
      </ViewInteraction>
    );
    fireEvent.click(screen.getByText('View figure data (2)'));
    const table = within(screen.getByRole('table'));
    fireEvent.click(table.getByRole('button', { name: 'Series' }));
    expect(table.getAllByRole('rowheader')[0].textContent).toBe(series[1].label);
    const plot = screen.getByRole('slider');
    fireEvent.keyDown(plot, { key: 'Home' });
    fireEvent.click(askButton());
    expect(ask).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ Series: series[0].label })
    );
    const width = Number.parseFloat(plot.style.width);
    const height = Number.parseFloat(plot.style.height);
    vi.spyOn(plot, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, width, height));
    const press = new MouseEvent('pointerdown', {
      bubbles: true,
      clientX: width - 28,
      clientY: height - 48,
    });
    Object.defineProperty(press, 'pointerType', { value: 'touch' });
    fireEvent(plot, press);
    const action = await screen.findByRole('menuitem', { name: 'Ask about it' }, { timeout: 2500 });
    expect(onAsk).not.toHaveBeenCalled();
    fireEvent.click(action);
    expect(onAsk).toHaveBeenCalledExactlyOnceWith(
      expect.stringContaining(series[1].label),
      { Series: series[1].label, Time: 1, Survival: 0 },
      expect.objectContaining({ 'Highlighted series': series[0].label })
    );
  });

  it('classifies raw p-values inclusively, separates zeros and asks only after an explicit click', () => {
    const ask = vi.fn();
    const { container } = render(<VolcanoPlot component={changes} ask={ask} readOnly={false} />);
    expect(screen.getByText('Negative · 1')).toBeInTheDocument();
    expect(screen.getByText('Positive · 1')).toBeInTheDocument();
    expect(screen.getByText('Other · 1')).toBeInTheDocument();
    expect(screen.getByText(/Reported zeros/)).toBeInTheDocument();
    expect(container.querySelectorAll('.br-stat-rule')).toHaveLength(3);
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();

    const plot = screen.getByRole('slider', { name: 'Volcano plot point' });
    fireEvent.keyDown(plot, { key: 'End' });
    expect(plot).toHaveAttribute(
      'aria-valuetext',
      expect.stringContaining('High, log₂ fold change 2, p-value 0, −log₁₀(p) ∞')
    );
    fireEvent.keyDown(plot, { key: 'Home' });
    expect(plot).toHaveAttribute(
      'aria-valuetext',
      expect.stringContaining('Low, log₂ fold change -1, p-value 0.05')
    );
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(askButton());
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('Volcano plot'), {
      Feature: 'Low',
      'log₂ fold change': -1,
      'p-value': 0.05,
      '−log₁₀(p)': '1.301',
      Class: 'Negative',
    });
    fireEvent.keyDown(plot, { key: 'Escape' });
    expect(plot).toHaveAttribute('aria-valuenow', '0');
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
  });

  it('updates thresholds and clears a stale point before another ask', () => {
    const ask = vi.fn();
    const { rerender } = render(<VolcanoPlot component={changes} ask={ask} readOnly={false} />);
    fireEvent.click(screen.getByRole('button', { name: 'Next point' }));
    expect(askButton()).toBeInTheDocument();
    rerender(<VolcanoPlot component={{ ...changes, pThreshold: 0 }} ask={ask} readOnly={false} />);
    expect(screen.getByText('Negative · 0')).toBeInTheDocument();
    expect(screen.getByText('Positive · 1')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });

  it('sorts chromosomes and positions naturally, preserving exact labels and raw values in context', () => {
    const ask = vi.fn();
    render(<ManhattanPlot component={positions} ask={ask} readOnly={false} />);
    expect(screen.getByText('Meets cutoff · 1')).toBeInTheDocument();
    const plot = screen.getByRole('slider');
    fireEvent.keyDown(plot, { key: 'ArrowRight' });
    expect(plot).toHaveAttribute(
      'aria-valuetext',
      expect.stringContaining('First, Chromosome 2, Position 0')
    );
    fireEvent.keyDown(plot, { key: 'ArrowRight' });
    fireEvent.click(askButton());
    expect(ask).toHaveBeenCalledWith(expect.any(String), {
      Feature: 'Second',
      Chromosome: 'chr2',
      Position: 25,
      'p-value': 0.01,
      '−log₁₀(p)': '2',
      'Meets cutoff': 'No',
    });
    fireEvent.click(screen.getByText('View figure data (4)'));
    const table = screen.getByRole('table');
    expect(
      within(table)
        .getAllByRole('rowheader')
        .map((el) => el.textContent)
    ).toEqual(['First', 'Second', 'Third', 'Last']);
    fireEvent.click(within(table).getByRole('button', { name: 'Last' }));
    expect(plot).toHaveAttribute('aria-valuenow', '4');
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it('picks the nearest plotted value with the pointer and keeps read-only inspection available', () => {
    const ask = vi.fn();
    const component = { ...positions, points: [positions.points[0]] };
    render(<ManhattanPlot component={component} ask={ask} readOnly />);
    const plot = screen.getByRole('slider');
    const width = Number.parseFloat(plot.style.width);
    const height = Number.parseFloat(plot.style.height);
    vi.spyOn(plot, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, width, height));
    const pointer = { clientX: width / 2 + 12, clientY: height - 48 };
    fireEvent.pointerMove(plot, { ...pointer, pointerType: 'mouse' });
    expect(plot).toHaveAttribute('aria-valuenow', '0');
    fireEvent.click(plot, pointer);
    expect(plot).toHaveAttribute(
      'aria-valuetext',
      expect.stringContaining('Last, Chromosome X, Position 3')
    );
    expect(screen.queryByRole('button', { name: 'Ask about point' })).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });

  it('preserves chart navigation while sorting and filtering exact values in the data table', () => {
    const ask = vi.fn();
    const component = {
      ...changes,
      points: [...changes.points, { label: 'Fourth', log2FoldChange: 3, pValue: 0.00100001 }],
    };
    render(<VolcanoPlot component={component} ask={ask} readOnly />);
    fireEvent.click(screen.getByText('View figure data (4)'));
    const table = within(screen.getByRole('table'));
    const labels = () => table.getAllByRole('rowheader').map((h) => h.textContent);
    const sort = table.getByRole('button', { name: '−log₁₀(p)' });
    fireEvent.click(sort);
    expect(labels()).toEqual(['Low', 'Fourth', 'Center', 'High']);
    expect(sort.closest('th')).toHaveAttribute('aria-sort', 'ascending');
    fireEvent.click(sort);
    expect(labels()).toEqual(['High', 'Center', 'Fourth', 'Low']);
    expect(sort.closest('th')).toHaveAttribute('aria-sort', 'descending');
    fireEvent.click(table.getByRole('button', { name: 'High' }));
    expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '3');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'four' } });
    expect(labels()).toEqual(['Fourth']);
    fireEvent.click(sort);
    expect(sort.closest('th')).not.toHaveAttribute('aria-sort');
    expect(ask).not.toHaveBeenCalled();
  });

  it('zooms the plot and reports the right-clicked point at its transformed position, ignoring hover', async () => {
    const onAsk = vi.fn();
    const ask = vi.fn();
    render(
      <ViewInteraction onAsk={onAsk}>
        <VolcanoPlot component={changes} ask={ask} readOnly={false} />
      </ViewInteraction>
    );
    const plot = screen.getByRole('slider');
    fireEvent.keyDown(plot, { key: 'Home' });
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }));
    const width = Number.parseFloat(plot.style.width);
    const height = Number.parseFloat(plot.style.height);
    const rect = new DOMRect(-62, 45, width * 1.25, height * 1.25);
    vi.spyOn(plot, 'getBoundingClientRect').mockReturnValue(rect);
    const pointer = { clientX: rect.right - 28 * 1.25, clientY: rect.top + 16 * 1.25 };
    fireEvent.pointerMove(plot, {
      pointerType: 'mouse',
      clientX: rect.left + (52 + (width - 80) * 0.625) * 1.25,
      clientY: rect.top + (height - 48 - 0.75 * (height - 64)) * 1.25,
    });
    fireEvent.contextMenu(plot, { ...pointer, button: 2 });
    expect(onAsk).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith(
      expect.stringContaining('High'),
      expect.objectContaining({
        Feature: 'High',
        'log₂ fold change': 2,
        'p-value': 0,
        Class: 'Positive',
      }),
      expect.objectContaining({ Zoom: '125%', Points: 3 })
    );
    expect(plot).toHaveAttribute('aria-valuenow', '1');
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: 'Reset zoom' }));
    expect(screen.getByRole('button', { name: 'Zoom out' })).toBeDisabled();
  });

  it('opens the focused series point from the keyboard with only its supplied values', async () => {
    const onAsk = vi.fn();
    render(
      <ViewInteraction onAsk={onAsk}>
        <KaplanMeierPlot component={curves} ask={vi.fn()} readOnly={false} />
      </ViewInteraction>
    );
    const plot = screen.getByRole('slider');
    plot.focus();
    fireEvent.keyDown(plot, { key: 'End' });
    fireEvent.contextMenu(plot, { button: 0, clientX: 0, clientY: 0 });
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith(
      expect.stringContaining('B, Time 4'),
      { Series: 'B', Time: 4, Survival: 0.75 },
      expect.objectContaining({ 'Highlighted series': 'B' })
    );
  });

  it('draws steps after observations, preserves censor marks and displays reported counts at risk', () => {
    const ask = vi.fn();
    const { container } = render(<KaplanMeierPlot component={curves} ask={ask} readOnly={false} />);
    const paths = container.querySelectorAll('.br-stat-curve');
    expect(paths).toHaveLength(2);
    expect(paths[0].getAttribute('d')).toMatch(/^M[\d.]+,16H[\d.]+V([\d.]+)H[\d.]+V\1$/);
    expect(paths[1]).toHaveAttribute('stroke-dasharray', '7 4');
    expect(container.querySelectorAll('.br-stat-censor')).toHaveLength(1);
    fireEvent.click(
      within(screen.getByRole('group', { name: 'Legend' })).getByRole('button', { name: 'B' })
    );
    expect(paths[1]).toHaveAttribute('stroke-width', '3');
    fireEvent.keyDown(screen.getByRole('slider'), { key: 'ArrowLeft' });
    expect(screen.getByRole('slider')).toHaveAttribute(
      'aria-valuetext',
      '3 of 5, A, Time 3, Survival 0.85, Censored Yes, At risk 15'
    );
    fireEvent.click(askButton());
    expect(ask).toHaveBeenCalledWith(expect.any(String), {
      Series: 'A',
      Time: 3,
      Survival: 0.85,
      Censored: 'Yes',
      'At risk': 15,
    });
  });

  it('skips an invalid series in full instead of bridging a gap or inventing survival', () => {
    const component = {
      ...curves,
      series: [
        curves.series[0],
        {
          label: 'Increasing',
          points: [
            { time: 1, survival: 0.5 },
            { time: 2, survival: 0.8 },
          ],
        },
        {
          label: 'Invalid',
          points: [
            { time: 1, survival: 0.5 },
            { time: 2, survival: null },
          ],
        },
      ],
    };
    const { container } = render(<KaplanMeierPlot component={component} ask={vi.fn()} readOnly />);
    expect(screen.getByRole('status')).toHaveTextContent('2 incomplete or invalid series omitted');
    expect(container.querySelectorAll('.br-stat-curve')).toHaveLength(1);
    expect(screen.getByRole('slider')).toHaveAttribute('aria-valuemax', '3');
  });

  it('explains missing, invalid and partially displayable inputs without emitting bad geometry', () => {
    const ask = vi.fn();
    const { rerender, container } = render(
      <VolcanoPlot component={{ ...changes, points: [] }} ask={ask} readOnly />
    );
    expect(screen.getByRole('status')).toHaveTextContent('No fold changes');
    rerender(<VolcanoPlot component={{ ...changes, pThreshold: Number.NaN }} ask={ask} readOnly />);
    expect(screen.getByRole('status')).toHaveTextContent('threshold');
    rerender(
      <VolcanoPlot
        component={{
          ...changes,
          points: [...changes.points, null, { label: 'A', log2FoldChange: 1, pValue: -0.1 }],
        }}
        ask={ask}
        readOnly
      />
    );
    expect(screen.getByRole('status')).toHaveTextContent('2 invalid points');
    expect(container.querySelector('.br-stat-wrap')?.innerHTML).not.toMatch(/NaN|Infinity/);
    expect(ask).not.toHaveBeenCalled();
  });

  it('keeps every observation selectable while bounding the number of rendered elements', () => {
    const points = Array.from({ length: 10_000 }, (_, i) => ({
      label: 'Row ' + i,
      log2FoldChange: i - 5000,
      pValue: 0.5,
    }));
    const component = { ...changes, points };
    const { container, rerender } = render(
      <VolcanoPlot component={component} readOnly ask={vi.fn()} />
    );
    expect(container.querySelectorAll('.br-stat-wrap svg *').length).toBeLessThan(80);
    fireEvent.click(screen.getByText('View figure data (10000)'));
    expect(screen.getAllByRole('rowheader')).toHaveLength(12);
    fireEvent.click(screen.getByRole('button', { name: 'Next page' }));
    expect(screen.getByRole('button', { name: 'Row 12' })).toBeInTheDocument();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'Row 9999' } });
    fireEvent.click(screen.getByRole('button', { name: 'Row 9999' }));
    expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '10000');
    rerender(
      <VolcanoPlot
        component={{ ...component, points: [...points, points[0]] }}
        readOnly
        ask={vi.fn()}
      />
    );
    expect(screen.getByRole('status')).toHaveTextContent('10,000');
  });
});
