import { fireEvent, render, screen } from '@testing-library/react';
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

const plot = () => screen.getByRole('slider');
const press = (key: string) => fireEvent.keyDown(plot(), { key });
const said = () => plot().getAttribute('aria-valuetext');
const button = (name: string | RegExp) => screen.queryByRole('button', { name });
const askHeld = () => {
  press('Enter');
  fireEvent.click(button('Ask about this')!);
};
/** The words on the plot, with lowered and raised parts run together. */
const words = () => [...plot().querySelectorAll('text')].map((t) => t.textContent);
const names = () =>
  [...document.querySelectorAll('.br-figure__key button')].map((b) => b.textContent);
const rows = () => {
  fireEvent.click(button('Show data')!);
  return screen
    .getAllByRole('row')
    .map((row) => [...row.children].map((cell) => cell.textContent).join(' | '));
};

describe('volcano plot', () => {
  it('counts a gene on the thresholds as changed, and gives a reported zero its own level', () => {
    render(<VolcanoPlot component={changes} ask={vi.fn()} readOnly={false} />);
    expect(names()).toEqual(['Up', 'Down', 'Not significant']);
    // Both groups that pass are named beside their marks; the rest are read one at a time.
    expect(words()).toEqual(expect.arrayContaining(['∞', 'High', 'Low']));
    expect(words()).not.toContain('Center');
    expect(plot().querySelectorAll('[stroke-dasharray]')).toHaveLength(3);
  });

  it('reads the strongest first and asks with the values as given', () => {
    const ask = vi.fn();
    render(<VolcanoPlot component={changes} ask={ask} readOnly={false} />);
    press('Home');
    expect(said()).toBe('High, log2 fold change 2, P = 0');
    press('End');
    expect(said()).toBe('Low, log2 fold change −1, P = 0.05');
    expect(ask).not.toHaveBeenCalled();
    askHeld();
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('Low'), {
      Feature: 'Low',
      'log2 fold change': -1,
      P: 0.05,
      Class: 'Down',
    });
  });

  it('classifies again and lets go of what was held when a threshold changes', () => {
    const { rerender } = render(<VolcanoPlot component={changes} ask={vi.fn()} readOnly={false} />);
    press('End');
    press('Enter');
    expect(button('Ask about this')).toBeInTheDocument();
    rerender(
      <VolcanoPlot component={{ ...changes, pThreshold: 0 }} ask={vi.fn()} readOnly={false} />
    );
    expect(button('Ask about this')).toBeNull();
    expect(names()).toEqual(['Up', 'Not significant']);
  });

  it('counts, names and colors by the threshold a control moves, on axes that stand still', () => {
    const genes = {
      ...changes,
      points: [
        { label: 'ALB', log2FoldChange: 2.4, pValue: 1e-8 },
        { label: 'TTR', log2FoldChange: 1.2, pValue: 1e-6 },
        { label: 'EPO', log2FoldChange: -1.6, pValue: 1e-5 },
        { label: 'GCK', log2FoldChange: 0.2, pValue: 0.4 },
      ],
      foldChangeThreshold: 1,
      pThreshold: 0.05,
    };
    const at = (foldChangeThreshold: number) => (
      <VolcanoPlot
        component={{ ...genes, foldChangeThreshold }}
        ask={vi.fn()}
        readOnly={false}
        moves
      />
    );
    const ticks = () =>
      [...plot().querySelectorAll('[data-tick]')].map((t) => [t.textContent, t.getAttribute('x')]);
    const lines = () =>
      [...plot().querySelectorAll('line[stroke-dasharray]')].map((l) => l.getAttribute('x1'));
    const { rerender } = render(at(1));
    expect(names()).toEqual(['Up, 2', 'Down, 1', 'Not significant']);
    expect(words()).toEqual(expect.arrayContaining(['ALB', 'TTR', 'EPO']));
    const [axis, rules] = [ticks(), lines()];
    // A closer look and the open table survive a moved threshold: it is the same figure.
    fireEvent.click(button('Show data')!);
    rerender(at(1.5));
    expect(screen.getByRole('table')).toBeInTheDocument();
    fireEvent.click(button('Show plot')!);
    expect(names()).toEqual(['Up, 1', 'Down, 1', 'Not significant']);
    expect(words()).toEqual(expect.arrayContaining(['ALB', 'EPO']));
    expect(words()).not.toContain('TTR');
    expect(ticks()).toEqual(axis);
    expect(lines()).not.toEqual(rules);
    // Past the last gene nothing passes. The key keeps its place, and no line is drawn on the edge.
    rerender(at(9));
    expect(names()).toEqual(['Up, 0', 'Down, 0', 'Not significant']);
    expect(lines()).toHaveLength(1);
    expect(ticks()).toEqual(axis);
  });

  it('names eight genes at most, the strongest first, each clear of the lines and the others', () => {
    const points = Array.from({ length: 60 }, (_, i) => ({
      label: 'GENE' + i,
      log2FoldChange: (i % 2 ? 1 : -1) * (1.1 + (i % 13) / 4),
      pValue: 10 ** -(3 + i / 4),
    }));
    render(<VolcanoPlot component={{ ...changes, points }} ask={vi.fn()} readOnly={false} />);
    const named = [...plot().querySelectorAll('text[data-m]')];
    expect(named.length).toBeLessThanOrEqual(8);
    expect(named.length).toBeGreaterThan(3);
    expect(named[0]).toHaveTextContent('GENE59');
    for (const name of named) expect(name).toHaveAttribute('font-style', 'italic');
  });

  it('tells features apart by their whole name', () => {
    const prefix = 'x'.repeat(160);
    const points = ['B', 'A'].map((end, i) => ({ ...changes.points[i], label: prefix + end }));
    const ask = vi.fn();
    render(<VolcanoPlot component={{ ...changes, points }} ask={ask} readOnly={false} />);
    press('Home');
    askHeld();
    expect(ask).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ Feature: prefix + 'B' })
    );
  });

  it('lists the smallest P first, with the rule it was classed by', () => {
    render(<VolcanoPlot component={changes} ask={vi.fn()} readOnly />);
    expect(rows()).toEqual([
      'Feature | log2 fold change | P | Class',
      'High | 2.0 | 0.000 | Up',
      'Center | 0.5 | 0.001 | Not significant',
      'Low | −1.0 | 0.050 | Down',
    ]);
    expect(screen.getByRole('region')).toHaveTextContent(
      'Up and down: a log2 fold change of at least 1 and P ≤ 0.05.'
    );
  });

  it('explains what is missing or wrong, and says what it leaves out', () => {
    const show = (more: Record<string, unknown>) => (
      <VolcanoPlot component={{ ...changes, ...more }} ask={vi.fn()} readOnly />
    );
    const { container, rerender } = render(show({ points: [] }));
    expect(container).toHaveTextContent('No fold changes to plot.');
    rerender(show({ pThreshold: 2 }));
    expect(container).toHaveTextContent('a p threshold between 0 and 1');
    rerender(show({ points: [{ label: 'A', log2FoldChange: 1, pValue: 3 }] }));
    expect(container).toHaveTextContent('Each point needs a label');
    rerender(
      show({
        points: [...changes.points, null, { label: 'A', log2FoldChange: 1, pValue: -0.1 }],
      })
    );
    expect(container).toHaveTextContent('2 invalid points were omitted.');
    expect(container.innerHTML).not.toMatch(/NaN|Infinity/);
  });

  it('draws ten thousand genes in a few elements, and no more than that', () => {
    const points = Array.from({ length: 10_000 }, (_, i) => ({
      label: 'Row ' + i,
      log2FoldChange: i - 5000,
      pValue: 0.5,
    }));
    const { container, rerender } = render(
      <VolcanoPlot component={{ ...changes, points }} readOnly ask={vi.fn()} />
    );
    expect(container.querySelectorAll('.br-figure__plot *').length).toBeLessThan(100);
    expect(plot()).toHaveAttribute('aria-valuemax', '10000');
    rerender(
      <VolcanoPlot
        component={{ ...changes, points: [...points, points[0]] }}
        readOnly
        ask={vi.fn()}
      />
    );
    expect(screen.queryByRole('slider')).toBeNull();
    expect(container).toHaveTextContent('10,000');
  });
});

describe('manhattan plot', () => {
  it('orders chromosomes as a person would and names what passes the threshold', () => {
    render(<ManhattanPlot component={positions} ask={vi.fn()} readOnly={false} />);
    const order = words().filter((w) => ['2', '10', 'X'].includes(w!));
    expect(order.slice(-3)).toEqual(['2', '10', 'X']);
    expect(words()).toContain('First');
    expect(words()).not.toContain('Second');
  });

  it('asks with the chromosome and position as given', () => {
    const ask = vi.fn();
    render(<ManhattanPlot component={positions} ask={ask} readOnly={false} />);
    press('Home');
    expect(said()).toBe('First, 2:0, P = 5 × 10−8');
    press('ArrowRight');
    askHeld();
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      Feature: 'Second',
      Chromosome: 'chr2',
      Position: 25,
      P: 0.01,
      'Below the threshold': 'No',
    });
  });

  it('opens the menu on the mark under a right click, with what the view shows', async () => {
    const onAsk = vi.fn();
    render(
      <ViewInteraction onAsk={onAsk}>
        <ManhattanPlot component={positions} ask={vi.fn()} readOnly={false} />
      </ViewInteraction>
    );
    press('End');
    press('Enter');
    const mark = plot().querySelector('[data-m]')!;
    fireEvent.contextMenu(plot(), {
      button: 2,
      clientX: Number(mark.getAttribute('cx')),
      clientY: Number(mark.getAttribute('cy')),
    });
    expect(onAsk).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith(
      expect.any(String),
      expect.objectContaining({ Chromosome: 'chr2' }),
      { Selected: expect.stringContaining('Last') }
    );
  });
});

describe('survival plot', () => {
  it('steps down after each observation and marks who left', () => {
    const { container } = render(
      <KaplanMeierPlot component={curves} ask={vi.fn()} readOnly={false} />
    );
    const lines = container.querySelectorAll('path[data-s]');
    expect(lines).toHaveLength(2);
    // Across, then down: never a slope between two observations.
    const steps = lines[0]
      .getAttribute('d')!
      .match(/-?[\d.]+/g)!
      .map(Number);
    for (let i = 2; i < steps.length; i += 2)
      expect(steps[i] === steps[i - 2] || steps[i + 1] === steps[i - 1]).toBe(true);
    expect(container.querySelectorAll('line[data-s]')).toHaveLength(1);
    expect([...container.querySelectorAll('.br-figure__names button')].length).toBe(2);
  });

  it('reads every curve at one time, and asks with the step each is on', () => {
    const ask = vi.fn();
    const { container } = render(<KaplanMeierPlot component={curves} ask={ask} readOnly={false} />);
    press('Home');
    press('ArrowRight');
    press('ArrowRight');
    expect(said()).toBe('Time 3, A, 85%');
    const values = [...container.querySelectorAll('[data-value]')].map((v) => v.textContent);
    expect(values).toEqual(['85%', '100%']);
    askHeld();
    expect(ask).toHaveBeenCalledExactlyOnceWith('Tell me about Time 3: A 85%, B 100%.', {
      at: 'Time 3',
      points: [
        {
          Group: 'A',
          At: 'Time 3',
          'Last step': 3,
          Survival: 0.85,
          Censored: 'Yes',
          'At risk': 15,
        },
        { Group: 'B', At: 'Time 3', 'Last step': 0, Survival: 1 },
      ],
    });
  });

  it('leaves an invalid series out whole instead of inventing survival', () => {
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
    expect(container).toHaveTextContent('2 incomplete or invalid series omitted.');
    expect(container.querySelectorAll('path[data-s]')).toHaveLength(1);
    expect(rows()).toHaveLength(4);
  });
});
