/**
 * The native charts' data, reading, keyboard and questions, without layout: jsdom gives every plot
 * 640 px and an average letter width. What they look like is `nativeFigures.browser.test.tsx`'s.
 */
import { createElement, type ComponentType } from 'react';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { figureCore } from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import type { Component, ScientificProps } from '../protocol';
import { FigureHostContext, type FigureHandle } from '../viewInteraction';
import { BarChart, Histogram, LineChart, ScatterPlot } from './Charts';
import { chartData } from './chartGeometry';
import { FigureLookContext, STYLE } from './figureStyle';
import { toneColor, usePartStyle } from './useLook';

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
const VIEWS = { LineChart, BarChart, ScatterPlot, Histogram } as const;
type Kind = keyof typeof VIEWS;

const view = (kind: Kind, data: Record<string, unknown>, props: Partial<ScientificProps> = {}) =>
  createElement(VIEWS[kind] as ComponentType<ScientificProps>, {
    component: { id: 'plot', component: kind, ...data },
    readOnly: false,
    ask: vi.fn(),
    ...props,
  });
const plot = () => screen.getByRole('slider');
const press = (key: string, shiftKey = false) => fireEvent.keyDown(plot(), { key, shiftKey });
const said = () => plot().getAttribute('aria-valuetext');
const button = (name: string | RegExp) => screen.queryByRole('button', { name });
/** The middle of the `i`th mark as drawn (series by series), in the plot's own px (jsdom has no layout). */
const at = (i: number) => {
  const mark = document.querySelectorAll('[data-m]')[i];
  const n = (name: string) => Number(mark.getAttribute(name));
  return mark.hasAttribute('cx')
    ? { clientX: n('cx'), clientY: n('cy') }
    : mark.hasAttribute('width')
      ? { clientX: n('x') + n('width') / 2, clientY: n('y') + n('height') / 2 }
      : middleOf(mark.getAttribute('d')!);
};
/** The middle of a bar with round corners. */
function middleOf(d: string) {
  const box = { x: [Infinity, -Infinity], y: [Infinity, -Infinity] };
  const grow = (k: 'x' | 'y', v: number) => {
    box[k] = [Math.min(box[k][0], v), Math.max(box[k][1], v)];
  };
  let [x, y] = [0, 0];
  for (const [, name, rest] of d.matchAll(/([MmLlHhVvAaQqZz])([^A-Za-z]*)/g)) {
    const v = (rest.match(/-?[\d.]+/g) ?? []).map(Number);
    const own = name === name.toLowerCase();
    if (/h/i.test(name)) x = own ? x + v[0] : v[0];
    else if (/v/i.test(name)) y = own ? y + v[0] : v[0];
    else if (v.length) {
      const [dx, dy] = v.slice(-2);
      [x, y] = own ? [x + dx, y + dy] : [dx, dy];
    }
    grow('x', x);
    grow('y', y);
  }
  return { clientX: (box.x[0] + box.x[1]) / 2, clientY: (box.y[0] + box.y[1]) / 2 };
}

describe('reading a chart', () => {
  it('steps through the marks with the arrow keys and asks only when told to', () => {
    const ask = vi.fn();
    render(view('LineChart', { points: sample, title: 'Two stations' }, { ask }));
    const slider = screen.getByRole('slider', { name: 'Two stations' });
    expect(slider).toHaveAttribute('aria-valuetext', 'No mark chosen');
    expect(slider).toHaveAttribute('aria-valuemax', '3');
    press('ArrowRight');
    expect(said()).toBe('First, North, 10');
    press('ArrowDown');
    expect(said()).toBe('First, South, −8');
    press('End');
    expect(said()).toBe('Second, North, 15');
    expect(button('Ask about this')).toBeNull();
    press('Enter');
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(button('Ask about this')!);
    expect(ask).toHaveBeenCalledExactlyOnceWith('Tell me about Second: North 15.', sample[0]);
    press('Escape');
    expect(said()).toBe('No mark chosen');
    expect(button('Ask about this')).toBeNull();
  });

  it('asks about every series at the time a line chart is held at', () => {
    const ask = vi.fn();
    render(view('LineChart', { points: sample }, { ask }));
    press('Home');
    press('Enter');
    fireEvent.click(button('Ask about this')!);
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('North 10, South −8'), {
      at: 'First',
      points: [sample[2], sample[1]],
    });
  });

  it('reads under the pointer, keeps what is clicked and lets go on a second click', () => {
    render(view('ScatterPlot', { points: sample }));
    const slider = plot();
    fireEvent.pointerMove(slider, { ...at(0), pointerType: 'mouse' });
    expect(said()).toBe('Second, 2, 15, North');
    fireEvent.pointerLeave(slider);
    expect(said()).toBe('No mark chosen');
    const click = (i: number) => {
      fireEvent.pointerDown(slider, { ...at(i), button: 0 });
      fireEvent.pointerUp(slider, at(i));
    };
    click(0);
    fireEvent.pointerMove(slider, { ...at(1), pointerType: 'mouse' });
    fireEvent.pointerLeave(slider);
    expect(said()).toBe('Second, 2, 15, North');
    expect(button('Ask about this')).toBeInTheDocument();
    click(0);
    expect(said()).toBe('No mark chosen');
  });

  it('keeps what is held while the same data streams in again, and lets go of other data', () => {
    const { rerender } = render(view('LineChart', { points: sample }));
    press('End');
    press('Enter');
    rerender(view('LineChart', { points: sample.map((p) => ({ ...p })) }));
    expect(button('Ask about this')).toBeInTheDocument();
    rerender(view('LineChart', { points: sample.map((p) => ({ ...p, y: 42 })) }));
    expect(button('Ask about this')).toBeNull();
    expect(said()).toBe('No mark chosen');
  });

  it('reads without a way to ask where the conversation is over', () => {
    render(view('BarChart', { points: sample }, { readOnly: true }));
    press('End');
    press('Enter');
    expect(said()).toBe('15, Second, North');
    expect(screen.getByText('Second, North')).toBeInTheDocument();
    expect(button(/^Ask/)).toBeNull();
    expect(button('Show data')).toBeInTheDocument();
  });

  it('says so when a label is too long for a question, and sends nothing cut short', () => {
    const ask = vi.fn();
    const points = [{ x: 0, y: 1, label: 'a'.repeat(1900) }];
    render(view('ScatterPlot', { points }, { ask }));
    press('Home');
    press('Enter');
    fireEvent.click(button('Ask about this')!);
    expect(screen.getByRole('status')).toHaveTextContent(
      'Selection too long to include in a draft.'
    );
    expect(ask).not.toHaveBeenCalled();
  });

  it('draws ten thousand points in a few elements and reads every one', () => {
    const points = Array.from({ length: 10000 }, (_, x) => ({ x, y: Math.sin(x) }));
    const { container } = render(view('ScatterPlot', { points }));
    expect(container.querySelectorAll('.br-figure__plot *').length).toBeLessThan(80);
    expect(container.querySelector('canvas.br-figure__points')).not.toBeNull();
    expect(plot()).toHaveAttribute('aria-valuemax', '10000');
    press('End');
    press('PageUp');
    expect(plot()).toHaveAttribute('aria-valuenow', '9990');
  });
});

describe('series', () => {
  it('brings a series forward by its name, one Tab stop for all the names', () => {
    render(view('BarChart', { points: sample }));
    const names = within(screen.getByRole('group', { name: /^Series/ })).getAllByRole('button');
    expect(names.map((n) => n.textContent)).toEqual(['North', 'South']);
    expect(names.map((n) => n.tabIndex)).toEqual([0, -1]);
    names[0].focus();
    fireEvent.keyDown(names[0], { key: 'ArrowRight' });
    expect(names[1]).toHaveFocus();
    expect(names.map((n) => n.tabIndex)).toEqual([-1, 0]);
    fireEvent.click(names[1]);
    expect(names[1]).toHaveAttribute('aria-pressed', 'true');
    expect(plot()).toHaveAttribute('data-dim');
    const details = interactions.details.mock.lastCall![0] as () => Record<string, unknown>;
    expect(details()).toEqual({ 'Series in focus': ['South'] });
    fireEvent.keyDown(names[1], { key: 'Escape' });
    expect(names[1]).toHaveAttribute('aria-pressed', 'false');
    expect(plot()).not.toHaveAttribute('data-dim');
  });

  it('names up to five lines at their ends, and more of them in a key', () => {
    const lines = (count: number) =>
      Array.from({ length: count * 2 }, (_, i) => ({
        x: i % 2,
        y: i,
        series: 'Run ' + (Math.floor(i / 2) + 1),
      }));
    const { container, rerender } = render(view('LineChart', { points: lines(5) }));
    const at = (name: string) => container.querySelectorAll(`.br-figure__${name} button`).length;
    expect([at('names'), at('key')]).toEqual([5, 0]);
    rerender(view('LineChart', { points: lines(8) }));
    expect([at('names'), at('key')]).toEqual([0, 8]);
  });

  it('gives one series no key', () => {
    const { container } = render(view('BarChart', { points: [{ x: 1, y: 2, series: 'Only' }] }));
    expect(container.querySelector('.br-figure__key')).toBeNull();
  });
});

describe('a question about one mark', () => {
  it('opens the menu on the mark that was right-clicked, whatever is held or hovered', () => {
    const ask = vi.fn();
    render(view('ScatterPlot', { points: sample }, { ask }));
    press('End');
    press('Enter');
    fireEvent.contextMenu(plot(), { button: 2, ...at(2) });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'First, 1, −8, South',
      sample[1]
    );
    expect(said()).toBe('Second, 2, 15, North');
    expect(ask).not.toHaveBeenCalled();
  });

  it.each(['touch', 'pen'])('opens the menu on a long %s press', (pointerType) => {
    render(view('ScatterPlot', { points: sample }));
    fireEvent.pointerDown(plot(), { pointerType, ...at(1) });
    expect(interactions.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'First, 1, 10, North',
      sample[2]
    );
    fireEvent.pointerCancel(plot(), { pointerType });
    expect(said()).toBe('No mark chosen');
  });

  it('claims nothing in empty space past the target around a mark', () => {
    render(view('ScatterPlot', { points: sample }));
    const { clientX, clientY } = at(1);
    fireEvent.contextMenu(plot(), { button: 2, clientX: clientX + 16, clientY });
    fireEvent.contextMenu(plot(), { button: 2, clientX, clientY: clientY - 16 });
    expect(interactions.menu).not.toHaveBeenCalled();
    fireEvent.contextMenu(plot(), { button: 2, clientX: clientX + 11, clientY });
    expect(interactions.menu).toHaveBeenCalledTimes(1);
  });

  it('takes a bar anywhere on its body, below zero too', () => {
    render(view('BarChart', { points: sample }));
    const bars = [0, 1, 2].map(at);
    // North of the first place, South of the first place, North of the second.
    fireEvent.contextMenu(plot(), { button: 2, ...bars[1] });
    expect(interactions.menu).toHaveBeenLastCalledWith(
      expect.anything(),
      '−8, First, South',
      sample[1]
    );
    expect(bars[1].clientX).toBeGreaterThan(bars[0].clientX);
    expect(bars[1].clientY).toBeGreaterThan(bars[0].clientY);
  });

  it('keeps full labels in the question when the plot has no room to print them', () => {
    const ask = vi.fn();
    const prefix = 'Long sample name '.repeat(9);
    const points = ['B', 'A'].map((end, i) => ({ x: i, y: i + 1, label: prefix + end }));
    render(view('BarChart', { points }, { ask }));
    press('End');
    press('Enter');
    fireEvent.click(button('Ask about this')!);
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), points[1]);
  });
});

describe('a range', () => {
  const line = [4, 8, 12].map((x, i) => ({ x, y: i * 2 }));

  it('grows from the mark being read, and says what it holds', () => {
    const ask = vi.fn();
    render(view('LineChart', { points: line, xTitle: 'Time (hours)' }, { ask }));
    press('Home');
    press('ArrowRight', true);
    const question = button(/^Ask about 4 to 8 hours/)!;
    expect(question).toBeInTheDocument();
    fireEvent.click(question);
    expect(ask).toHaveBeenCalledExactlyOnceWith(
      expect.stringContaining('4 to 8 hours'),
      expect.objectContaining({ marks: 2, x: [expect.any(Number), expect.any(Number)] })
    );
    press('Escape');
    expect(button(/^Ask about 4/)).toBeNull();
  });

  it('is dragged across the plot, zooms the axes and comes back', () => {
    render(view('ScatterPlot', { points: [...line, { x: 40, y: 60 }] }));
    const slider = plot();
    const drag = (event: 'pointerDown' | 'pointerMove' | 'pointerUp', dx: number, i: number) => {
      const { clientX, clientY } = at(i);
      fireEvent[event](slider, { clientX: clientX + dx, clientY: clientY - dx, button: 0 });
    };
    const ticks = () => [...slider.querySelectorAll('[data-tick="x"]')].map((t) => t.textContent);
    const whole = ticks();
    drag('pointerDown', -8, 0);
    drag('pointerMove', 4, 1);
    drag('pointerUp', 12, 2);
    expect(button('Ask about these 3 points')).toBeInTheDocument();
    fireEvent.click(button('Zoom in')!);
    expect(ticks()).not.toEqual(whole);
    const details = interactions.details.mock.lastCall![0] as () => Record<string, unknown>;
    expect(details()).toHaveProperty('Shown range');
    fireEvent.click(button('Reset zoom')!);
    expect(ticks()).toEqual(whole);
  });

  it('zooms with plus and minus and goes back with zero, then leaves Escape to the page', () => {
    const outside = vi.fn();
    render(<div onKeyDown={outside}>{view('LineChart', { points: line })}</div>);
    press('+');
    expect(button('Reset zoom')).toBeInTheDocument();
    press('0');
    expect(button('Reset zoom')).toBeNull();
    press('+');
    press('Escape');
    expect(button('Reset zoom')).toBeNull();
    expect(outside).not.toHaveBeenCalled();
    press('Escape');
    expect(outside).toHaveBeenCalledTimes(1);
  });
});

describe('the data behind a chart', () => {
  const rows = () =>
    screen
      .getAllByRole('row')
      .map((row) => [...row.children].map((cell) => cell.textContent).join(' | '));

  it('takes the place of the plot as a table, one column for each series', () => {
    render(view('LineChart', { points: sample, xTitle: 'Place' }));
    fireEvent.click(button('Show data')!);
    expect(screen.queryByRole('slider')).toBeNull();
    expect(rows()).toEqual(['Place | North | South', 'First | 10 | −8', 'Second | 15 | ']);
    fireEvent.click(button('Show plot')!);
    expect(plot()).toHaveFocus();
  });

  it('sorts by a column, finds a label and shows its mark on the plot', () => {
    const points = Array.from({ length: 24 }, (_, i) => ({
      x: i,
      y: (i * 7) % 24,
      label: 'S' + i,
    }));
    render(view('ScatterPlot', { points }));
    fireEvent.click(button('Show data')!);
    const header = screen.getByRole('button', { name: 'y' });
    fireEvent.click(header);
    expect(header.closest('th')).toHaveAttribute('aria-sort', 'descending');
    expect(rows()[1]).toBe('S17 | 17 | 23');
    fireEvent.click(header);
    expect(rows()[1]).toBe('S0 | 0 | 0');
    const find = screen.getByRole('searchbox', { name: 'Find a label' });
    fireEvent.change(find, { target: { value: 'nothing' } });
    expect(screen.getByText('Nothing matches “nothing”.')).toBeInTheDocument();
    fireEvent.change(find, { target: { value: 's21' } });
    expect(rows()).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: 'S21' }));
    expect(said()).toBe('S21, 21, 3');
    expect(button('Ask about this')).toBeInTheDocument();
  });

  it('closes with Escape', () => {
    render(view('BarChart', { points: sample }));
    fireEvent.click(button('Show data')!);
    const table = screen.getByRole('region', { name: 'Data of Bar chart' });
    expect(table).toHaveFocus();
    fireEvent.keyDown(table, { key: 'Escape' });
    expect(plot()).toHaveFocus();
  });

  it('gives its actions to the frame that has a row for them', () => {
    let handle: FigureHandle | null = null;
    const host = vi.fn((next: FigureHandle | null) => void (handle = next));
    const { unmount } = render(
      <FigureHostContext.Provider value={host}>
        {view('LineChart', { points: sample })}
      </FigureHostContext.Provider>
    );
    expect(button('Show data')).toBeNull();
    expect(handle).toMatchObject({ shows: 'plot', zoomed: false });
    expect(handle!.data()).toBe('Name\tNorth\tSouth\nFirst\t10\t-8\nSecond\t15\t');
    press('+');
    expect(handle).toMatchObject({ zoomed: true });
    act(() => handle!.do('reset'));
    expect(handle).toMatchObject({ zoomed: false });
    act(() => handle!.do('table'));
    expect(handle).toMatchObject({ shows: 'table' });
    expect(screen.getByRole('table')).toBeInTheDocument();
    unmount();
    expect(handle).toBeNull();
  });
});

describe('what cannot be drawn', () => {
  it('says so in a sentence', () => {
    const { container, rerender } = render(view('BarChart', { points: [] }));
    expect(container).toHaveTextContent('There are no valid values to plot.');
    const far = [-Number.MAX_VALUE, 0, Number.MAX_VALUE];
    for (const kind of ['LineChart', 'BarChart', 'ScatterPlot'] as const) {
      rerender(view(kind, { points: far.map((x) => ({ x, y: x })) }));
      expect(container).toHaveTextContent('These values are too far apart to plot on one axis.');
    }
    rerender(view('Histogram', { values: far, bins: 8 }));
    expect(container).toHaveTextContent('These values are too far apart to plot on one axis.');
  });

  it.each([
    [1e-300, 2e-300],
    [-1e20, 1e20],
    [1e15, 1e15 + 1],
    [5, 5],
    [0, 0],
  ])('draws finite shapes from %s to %s', (low, high) => {
    const points = [low, high].map((x) => ({ x, y: x }));
    const { container, rerender } = render(view('LineChart', { points }));
    const sound = () => expect(container.innerHTML).not.toMatch(/NaN|Infinity/);
    sound();
    rerender(view('BarChart', { points }));
    sound();
    rerender(view('ScatterPlot', { points }));
    sound();
    rerender(view('Histogram', { values: [low, high] }));
    sound();
  });
});

describe('histogram', () => {
  it('counts a value in the bin that begins at it, and asks with the exact range', () => {
    const ask = vi.fn();
    render(view('Histogram', { values: [0, 1, 1, 2, 3, 4], bins: 4 }, { ask }));
    press('Home');
    expect(said()).toBe('n = 1, 0 to 1');
    press('ArrowRight');
    expect(said()).toBe('n = 2, 1 to 2');
    press('End');
    press('Enter');
    fireEvent.click(button('Ask about this')!);
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), { range: '[3, 4]', count: 2 });
  });

  it('counts in whole numbers', () => {
    render(view('Histogram', { values: [0, 1, 1, 2, 3, 4], bins: 4 }));
    const ticks = [...plot().querySelectorAll('[text-anchor="end"]')].map((t) => t.textContent);
    expect(ticks).toEqual(['0', '1', '2']);
  });

  const data = (values: number[], bins?: number) =>
    chartData('Histogram', { id: 'b', component: 'Histogram', values, bins });

  it('keeps constant samples and empty interior bins', () => {
    expect(data([2, 2, 2], 4)).toEqual([
      { x: 2, y: 3, bin: { lower: 2, upper: 2, inclusive: true } },
    ]);
    expect(data([-2, 0, 2], 4).map((p) => p.y)).toEqual([1, 0, 1, 1]);
  });

  it('assigns a decimal boundary to the bin beginning there', () => {
    const points = data([0.1, 0.2, 0.3, 0.4], 3);
    expect(points.map((p) => p.y)).toEqual([1, 1, 2]);
    expect(points[2].bin?.lower).toBe(0.3);
  });

  it('picks round edges when no number of bins is given, and loses no value', () => {
    const values = Array.from({ length: 200 }, (_, i) => 2.03 + i * 0.017);
    const points = data(values);
    expect(points.reduce((sum, p) => sum + p.y, 0)).toBe(200);
    expect(points[0].bin!.lower).toBe(2);
    expect(points[0].bin!.upper).toBe(2.5);
  });

  it('stands whole numbers one apart each on a bar of its own, and prints years plain', () => {
    const values = [2, 3, 3, 4, 4, 4, 5, 7].flatMap((v) => [v, v]);
    const { rerender } = render(view('Histogram', { values, xTitle: 'Lesions (n)' }));
    expect(data(values).map((p) => [p.bin!.only, p.y])).toEqual([
      [2, 2],
      [3, 4],
      [4, 6],
      [5, 2],
      [6, 0],
      [7, 2],
    ]);
    press('Home');
    expect(said()).toBe('n = 2, 2');
    fireEvent.click(button('Show data')!);
    expect(screen.getAllByRole('row')[0]).toHaveTextContent('LesionsCount');
    fireEvent.click(button('Show plot')!);
    rerender(view('Histogram', { values: values.map((v) => v + 2010) }));
    press('Home');
    expect(said()).toBe('n = 2, 2012');
    expect(plot().textContent).toContain('2014');
    expect(plot().textContent).not.toContain('2,014');
  });

  it('refuses oversized, empty and nonnumeric input', () => {
    for (const points of [[], [{ x: 1, y: Infinity }], Array(10001).fill({ x: 0, y: 0 })])
      expect(chartData('Bar chart', { id: 'a', component: 'BarChart', points })).toEqual([]);
    for (const bins of [0, 1.5, 257]) expect(data([1], bins)).toEqual([]);
  });
});

describe('what a control can move', () => {
  const ink = figureCore(STYLE, () => 5).look('parchment', 'light', 'chat');
  const fills = () =>
    [...document.querySelectorAll('[data-m]')].map((mark) => mark.getAttribute('fill'));
  const genes = ['ALB', 'TTR', 'EPO', 'GCK', 'INS'].map((label, i) => ({
    label,
    x: i,
    y: [2, -9, 4, 1, -6][i],
  }));
  const ticks = () =>
    [...plot().querySelectorAll('text[data-tick="y"]')].map((tick) => tick.textContent);

  it('is how many bars stand: the largest either way, in the order and on the axis they had', () => {
    const { rerender } = render(view('BarChart', { points: genes }));
    const before = ticks();
    expect(plot()).toHaveAttribute('aria-valuemax', '5');
    rerender(view('BarChart', { points: genes, top: 3 }));
    expect(plot()).toHaveAttribute('aria-valuemax', '3');
    const read = ['Home', 'ArrowRight', 'ArrowRight'].map((key) => {
      press(key);
      return said();
    });
    expect(read).toEqual(['−9, TTR', '4, EPO', '−6, INS']);
    rerender(view('BarChart', { points: genes, top: 2 }));
    expect(ticks()).toEqual(before);
    rerender(view('BarChart', { points: genes, top: 200 }));
    expect(plot()).toHaveAttribute('aria-valuemax', '5');
  });

  it('is the bar that stands out, and a name that is not there changes nothing', () => {
    const { rerender } = render(view('BarChart', { points: genes }));
    const plain = fills();
    expect(new Set(plain).size).toBe(1);
    rerender(view('BarChart', { points: genes, highlight: 'EPO' }));
    expect(fills()).toEqual(plain.map((fill, i) => (i === 2 ? fill : ink.otherArea)));
    rerender(view('BarChart', { points: genes, highlight: 'Nobody' }));
    expect(fills()).toEqual(plain);
  });

  it.each(['LineChart', 'ScatterPlot'] as const)(
    'is the series that stands out in a %s',
    (kind) => {
      const colors = () =>
        new Set(
          [...document.querySelectorAll('.br-plot svg *, .br-figure svg *')].flatMap((node) =>
            ['fill', 'stroke'].map((name) => node.getAttribute(name))
          )
        );
      const { rerender } = render(view(kind, { points: sample }));
      const [north, south] = ink.series;
      expect([north, south, ink.other].map((color) => colors().has(color))).toEqual([
        true,
        true,
        false,
      ]);
      rerender(view(kind, { points: sample, highlight: 'South' }));
      // It keeps the color it had, so the eye does not lose it.
      expect([north, south, ink.other].map((color) => colors().has(color))).toEqual([
        false,
        true,
        true,
      ]);
      rerender(view(kind, { points: sample, highlight: 'East' }));
      expect(colors().has(ink.other)).toBe(false);
    }
  );

  it('is the threshold of a histogram: one dashed line that moves, over any number of bins', () => {
    const values = Array.from({ length: 40 }, (_, i) => (i * 7) % 23);
    const rules = () => [...plot().querySelectorAll('line[stroke-dasharray]')];
    const { rerender } = render(view('Histogram', { values }));
    expect(rules()).toHaveLength(0);
    rerender(view('Histogram', { values, threshold: 5 }));
    expect(rules()).toHaveLength(1);
    const before = Number(rules()[0].getAttribute('x1'));
    expect(rules()[0].getAttribute('x2')).toBe(String(before));
    const axis = () =>
      [...plot().querySelectorAll('text[data-tick="x"]')].map((tick) => tick.textContent);
    const start = axis();
    rerender(view('Histogram', { values, threshold: 9, bins: 30 }));
    expect(Number(rules()[0].getAttribute('x1'))).toBeGreaterThan(before);
    expect(axis()).toEqual(start);
    rerender(view('Histogram', { values, threshold: 400 }));
    expect(rules()).toHaveLength(0);
  });

  it('keeps a closer look and the series in focus, which other data does not', () => {
    const more = { points: sample };
    const { rerender } = render(view('ScatterPlot', more));
    fireEvent.click(button('South')!);
    press('+');
    expect(button('Reset zoom')).toBeInTheDocument();
    expect(button('South')).toHaveAttribute('aria-pressed', 'true');
    rerender(view('ScatterPlot', { ...more, highlight: 'North' }));
    expect(button('Reset zoom')).toBeInTheDocument();
    expect(button('South')).toHaveAttribute('aria-pressed', 'true');
    rerender(view('ScatterPlot', { points: sample.slice(1) }));
    expect(button('Reset zoom')).toBeNull();
    expect(button('South')).toHaveAttribute('aria-pressed', 'false');
  });
});

describe('a look', () => {
  const points = [
    { x: 1, y: 4, label: 'Lung' },
    { x: 2, y: 9, label: 'Liver' },
    { x: 3, y: 6, label: 'Heart' },
  ];
  const fills = () =>
    [...document.querySelectorAll('[data-m]')].map((m) => m.getAttribute('fill')!);
  const bars = (look?: unknown, extra: Record<string, unknown> = {}) =>
    view('BarChart', { points, ...extra, ...(look === undefined ? {} : { look }) });

  it('changes nothing when there is none, or when it names nothing that is here', () => {
    const { container, rerender } = render(bars());
    const before = container.innerHTML;
    rerender(bars({ rules: [{ marks: { label: 'Kidney' }, color: 'red' }] }));
    expect(container.innerHTML.replace(/_r_\w+_/g, '')).toBe(before.replace(/_r_\w+_/g, ''));
  });

  it('recolors the mark a rule names and leaves the rest', () => {
    const { rerender } = render(bars());
    const before = fills();
    expect(new Set(before).size).toBe(1);
    rerender(bars({ rules: [{ marks: { label: 'Liver' }, color: 'orange' }] }));
    const [lung, liver, heart] = fills();
    expect([lung, heart]).toEqual([before[0], before[2]]);
    expect(liver).not.toBe(before[1]);
  });

  it('says under the plot what it hides, and reads only what is drawn', () => {
    render(bars({ rules: [{ marks: { label: 'Liver' }, hidden: true }] }));
    expect(fills()).toHaveLength(2);
    expect(plot()).toHaveAttribute('aria-valuemax', '2');
    expect(screen.getByText("1 mark is hidden at the reader's request.")).toBeInTheDocument();
  });

  it('keeps the colors in words when the key is hidden', () => {
    render(view('BarChart', { points: sample, look: { legend: 'none' } }));
    expect(screen.queryByRole('group', { name: /^Series/ })).toBeNull();
    expect(plot().getAttribute('aria-label')).toMatch(/^Bar chart\. North, blue; South, \w+/);
  });

  it('takes the quick looks a person chose over the field of the model they cover', () => {
    const shown = (host: readonly string[]) => (
      <FigureLookContext.Provider value={host}>{bars({ text: 14 })}</FigureLookContext.Provider>
    );
    const sizes = () => Number(plot().querySelector('text')!.getAttribute('font-size'));
    const { rerender } = render(shown([]));
    expect(sizes()).toBe(14);
    rerender(shown(['larger', 'other']));
    expect(sizes()).toBeGreaterThan(18);
    const other = STYLE.quick.other.modes!.light!.series!;
    expect(fills()[0].toUpperCase()).toBe(other[0].toUpperCase());
  });
});

describe('the look of an interface part', () => {
  const style = (component: Partial<Component>) => {
    let css: ReturnType<typeof usePartStyle>;
    const Part = () => {
      css = usePartStyle({ id: 't', component: 'Text', text: 'Words', ...component } as Component);
      return null;
    };
    render(<Part />);
    return css;
  };

  it('is nothing without a look', () => {
    expect(style({})).toBeUndefined();
  });

  it('takes a tone of the app, never a color of its own', () => {
    for (const [word, tone] of [
      ['grey', 'muted'],
      ['blue', 'info'],
      ['green', 'success'],
      ['amber', 'warning'],
    ] as const)
      expect(style({ look: { rules: [{ marks: 'all', color: word }] } }), word).toEqual({
        color: toneColor(tone),
      });
    expect(style({ look: { rules: [{ marks: 'all', color: '#123456' }] } })).toBeUndefined();
  });

  it('keeps a relative size relative to the part, and an absolute one absolute', () => {
    expect(style({ look: { text: '150%' } })).toEqual({
      fontSize: '1.5em',
      '--br-part-text': 'calc(var(--text-prose) * 1.5)',
    });
    expect(style({ look: { text: 20 } })).toEqual({ fontSize: '20px', '--br-part-text': '20px' });
  });
});
