import type { ComponentType } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FigurePlaceContext } from '../figurePlace';
import type { ScientificProps } from '../protocol';
import { Heatmap, NetworkGraph, PipelineGraph } from './GraphPlots';

const interaction = vi.hoisted(() => ({ menu: vi.fn(), view: vi.fn() }));
vi.mock('../viewInteraction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../viewInteraction')>()),
  useItemMenu: () => interaction.menu,
  useViewDetails: interaction.view,
}));
beforeEach(() => {
  interaction.menu.mockClear();
  interaction.view.mockClear();
});

const matrix = {
  id: 'weather',
  component: 'Heatmap',
  rows: ['Coast', 'Inland'],
  columns: ['Mon', 'Tue'],
  values: [
    [-1.2345678, null],
    [0, 4],
  ],
};
const nodes = [
  { id: 'a', label: 'Draft', group: 'Planning' },
  { id: 'b', label: 'Review', group: 'Editing' },
  { id: 'c', label: 'Publish', group: 'Editing' },
];
const edges = [
  { source: 'a', target: 'b', label: 'Check', weight: 0 },
  { source: 'b', target: 'c', label: 'Release', weight: 2 },
];
const graph = { id: 'project', component: 'NetworkGraph', nodes, edges };
const pipeline = { ...graph, component: 'PipelineGraph' };

const plot = () => screen.getByRole('slider');
const press = (...keys: string[]) => keys.forEach((key) => fireEvent.keyDown(plot(), { key }));
const said = () => plot().getAttribute('aria-valuetext');
const button = (name: string | RegExp) => screen.queryByRole('button', { name });
const words = () => [...plot().querySelectorAll('text')].map((t) => t.textContent);
const marks = () => [...plot().querySelectorAll('rect[data-m], circle[data-m], path[data-m]')];
const n = (mark: Element, name: string) => Number(mark.getAttribute(name));
/** jsdom has no layout: the pointer is given in the plot's own px. */
const middle = (mark: Element) =>
  mark.hasAttribute('cx')
    ? { clientX: n(mark, 'cx'), clientY: n(mark, 'cy') }
    : {
        clientX: n(mark, 'x') + n(mark, 'width') / 2,
        clientY: n(mark, 'y') + n(mark, 'height') / 2,
      };

describe('heat map', () => {
  it('asks with the exact value, and tells a missing one from zero', () => {
    const ask = vi.fn();
    render(<Heatmap component={matrix} readOnly={false} ask={ask} />);
    const askHeld = () => {
      press('Enter');
      fireEvent.click(button('Ask about this')!);
      return ask.mock.lastCall![1];
    };
    press('Home');
    expect(said()).toBe('−1.2, Coast, Mon');
    expect(askHeld()).toEqual({ row: 'Coast', column: 'Mon', value: -1.2345678 });
    press('ArrowRight');
    expect(said()).toBe('No value, Coast, Tue');
    expect(askHeld()).toEqual({ row: 'Coast', column: 'Tue', value: null });
    press('ArrowDown', 'ArrowLeft');
    expect(askHeld()).toEqual({ row: 'Inland', column: 'Mon', value: 0 });
    expect(ask).toHaveBeenCalledTimes(3);
  });

  it('scales two colors evenly around zero, and one color from the lowest value', () => {
    const { rerender } = render(<Heatmap component={matrix} readOnly ask={vi.fn()} />);
    expect(words().slice(0, 2)).toEqual(['−4.0', '+4.0']);
    const values = [
      [60, 70],
      [80, 95],
    ];
    rerender(<Heatmap component={{ ...matrix, values }} readOnly ask={vi.fn()} />);
    expect(words().slice(0, 2)).toEqual(['60', '95']);
  });

  it('cuts long names on the plot, never in the question', () => {
    const prefix = 'Region '.repeat(16);
    const rows = [prefix + 'West', prefix + 'East'];
    render(<Heatmap component={{ ...matrix, rows }} readOnly={false} ask={vi.fn()} />);
    expect(words()).not.toContain(rows[1]);
    fireEvent.contextMenu(plot(), { button: 2, ...middle(marks()[2]) });
    expect(interaction.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      `0.0, ${rows[1]}, Mon`,
      { row: rows[1], column: 'Mon', value: 0 }
    );
  });

  it('paints a large grid in a few shapes, reads every cell and says where it stops', () => {
    const rows = Array.from({ length: 800 }, (_, i) => 'R' + i);
    const columns = Array.from({ length: 30 }, (_, i) => 'C' + i);
    const values = rows.map((_, y) => columns.map((_, x) => x + y));
    const { container } = render(
      <Heatmap component={{ ...matrix, rows, columns, values }} ask={vi.fn()} readOnly />
    );
    expect(container.querySelectorAll('.br-figure__plot svg *').length).toBeLessThan(600);
    expect(plot()).toHaveAttribute('aria-valuemax', String(600 * 30));
    press('End');
    expect(said()).toBe('628, R599, C29');
    press('ArrowUp', 'Home');
    expect(said()).toBe('0, R0, C0');
    expect(container).toHaveTextContent('First 600 of 800 rows.');
  });

  it('invents nothing for an empty or a constant matrix, and refuses a ragged one', () => {
    const of = (values: unknown) => (
      <Heatmap component={{ ...matrix, values }} ask={vi.fn()} readOnly />
    );
    const { container, rerender } = render(of([Array(2).fill(null), Array(2).fill(null)]));
    expect(words()).toEqual(['Coast', 'Inland', 'Mon', 'Tue']);
    press('Home');
    expect(said()).toBe('No value, Coast, Mon');
    rerender(of([Array(2).fill(2), Array(2).fill(2)]));
    expect(new Set(marks().map((m) => m.getAttribute('fill'))).size).toBe(1);
    expect(container.innerHTML).not.toMatch(/NaN|Infinity/);
    rerender(of([[1, 2], [3]]));
    expect(container).toHaveTextContent('No rectangular matrix to display.');
  });
});

describe('network and pipeline', () => {
  it('reads a step with its links and asks with their names, never their hidden ids', () => {
    const ask = vi.fn();
    const { rerender } = render(<NetworkGraph component={graph} ask={ask} readOnly={false} />);
    const askReview = () => {
      press('Home', 'ArrowRight');
      expect(said()).toBe('Review, Editing, 2 links');
      press('Enter');
      fireEvent.click(button('Ask about this')!);
      return ask.mock.lastCall![1];
    };
    const review = { label: 'Review', group: 'Editing', connections: 2 };
    expect(askReview()).toEqual({ ...review, 'linked to': ['Draft', 'Publish'] });
    rerender(<PipelineGraph component={pipeline} ask={ask} readOnly={false} />);
    expect(askReview()).toEqual({ ...review, from: ['Draft'], to: ['Publish'] });
  });

  it.each([
    ['touch', NetworkGraph, graph],
    ['pen', PipelineGraph, pipeline],
  ] as const)('opens the menu on a long %s press of a step', (pointerType, View, component) => {
    render(<View component={component} ask={vi.fn()} readOnly={false} />);
    fireEvent.pointerDown(plot(), { pointerType, ...middle(marks()[0]) });
    expect(interaction.menu).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      'Draft, Planning, 1 link',
      expect.objectContaining({ label: 'Draft', group: 'Planning' })
    );
    expect(said()).toBe('No mark chosen');
  });

  it('runs a pipeline in the order of its links, through a loop back and a step that waits', () => {
    const component = {
      ...pipeline,
      nodes: [...nodes, { id: 'd', label: 'Archive' }],
      edges: [
        ...edges,
        { source: 'b', target: 'a', label: 'Again' },
        edges[1],
        { source: 'c', target: 'c' },
        { source: 'c', target: 'd' },
      ],
    };
    const { container, rerender } = render(
      <PipelineGraph component={component} ask={vi.fn()} readOnly />
    );
    const places = marks().map(middle);
    const along = (i: number) => places[i].clientX + places[i].clientY;
    expect(along(0)).toBeLessThan(along(1));
    expect(along(1)).toBeLessThan(along(2));
    expect(along(2)).toBeLessThan(along(3));
    expect(words()).toEqual(expect.arrayContaining(['Check', 'Again', 'Release']));
    const drawn = plot().innerHTML;
    expect(drawn).not.toMatch(/NaN|Infinity/);
    rerender(
      <PipelineGraph
        component={{ ...component, edges: [...component.edges] }}
        ask={vi.fn()}
        readOnly
      />
    );
    expect(plot().innerHTML).toBe(drawn);
    expect(container.querySelectorAll('circle')).toHaveLength(1);
  });

  it('settles the same network the same way every time', () => {
    const first = render(<NetworkGraph component={graph} ask={vi.fn()} readOnly />);
    const drawn = plot().innerHTML;
    first.unmount();
    render(<NetworkGraph component={graph} ask={vi.fn()} readOnly />);
    expect(plot().innerHTML.replace(/_r_\w+_/g, '')).toBe(drawn.replace(/_r_\w+_/g, ''));
    expect(drawn).not.toMatch(/NaN|Infinity/);
  });

  it('reads a name whole when its box shows a part of it', () => {
    const label = '東'.repeat(98) + '🧪 測定';
    const component = { ...pipeline, nodes: [{ id: 'a', label }], edges: [] };
    const { container } = render(<PipelineGraph component={component} ask={vi.fn()} readOnly />);
    expect(words().join('')).not.toBe(label);
    press('Home');
    expect(container.querySelector('.br-figure__read b')).toHaveTextContent(label);
  });

  it('repeats no name that its box shows in full', () => {
    const { container } = render(<PipelineGraph component={pipeline} ask={vi.fn()} readOnly />);
    press('Home');
    expect(container.querySelector('.br-figure__read')!.textContent).toBe('Planning, 1 link');
  });

  it('gathers the groups past the palette under one name', () => {
    const many = Array.from({ length: 13 }, (_, i) => ({
      id: 'n' + i,
      label: 'N' + i,
      group: 'G' + i,
    }));
    const { container } = render(
      <NetworkGraph component={{ ...graph, nodes: many, edges: [] }} ask={vi.fn()} readOnly />
    );
    const keys = [...container.querySelectorAll('.br-figure__key button')].map(
      (k) => k.textContent
    );
    // Ten colors, then one gray for the rest.
    expect(keys).toEqual([...Array.from({ length: 10 }, (_, i) => 'G' + i), 'Other']);
  });

  it('lists every link, and the steps that have none', () => {
    const component = { ...graph, nodes: [...nodes, { id: 'd', label: 'Archive' }] };
    render(<NetworkGraph component={component} ask={vi.fn()} readOnly />);
    fireEvent.click(button('Show data')!);
    const rows = screen
      .getAllByRole('row')
      .map((row) => [...row.children].map((cell) => cell.textContent).join(' | '));
    expect(rows).toEqual([
      'From | To | Link | Weight',
      'Draft | Review | Check | 0',
      'Review | Publish | Release | 2',
      'Archive |  |  | ',
    ]);
  });

  it('lets go when its graph changes, and refuses a link to nowhere', () => {
    const show = (more: Record<string, unknown>) => (
      <NetworkGraph component={{ ...graph, ...more }} ask={vi.fn()} readOnly={false} />
    );
    const { container, rerender } = render(show({}));
    press('Home', 'Enter');
    expect(button('Ask about this')).toBeInTheDocument();
    rerender(show({ nodes: nodes.slice(1), edges: edges.slice(1) }));
    expect(button('Ask about this')).toBeNull();
    for (const more of [{ nodes: [] }, { edges: [{ source: 'a', target: 'absent' }] }]) {
      rerender(show(more));
      expect(container).toHaveTextContent('No valid graph to display.');
    }
  });

  it.each([
    ['network', NetworkGraph as ComponentType<ScientificProps>, graph],
    ['pipeline', PipelineGraph as ComponentType<ScientificProps>, pipeline],
  ])('offers a closer look at a %s in the side panel only', (_name, View, component) => {
    const at = (place: 'chat' | 'panel') => (
      <FigurePlaceContext.Provider value={place}>
        <View component={component} ask={vi.fn()} readOnly />
      </FigurePlaceContext.Provider>
    );
    const { rerender } = render(at('chat'));
    expect(button('Zoom in')).toBeNull();
    rerender(at('panel'));
    fireEvent.click(button('Zoom in')!);
    expect(button('Reset zoom')).toHaveTextContent('125%');
  });
});
