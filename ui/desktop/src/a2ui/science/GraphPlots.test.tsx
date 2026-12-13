import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { Heatmap, NetworkGraph, PipelineGraph } from './GraphPlots';

const interaction = vi.hoisted(() => ({ itemMenu: vi.fn(), view: vi.fn() }));
vi.mock('../viewInteraction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../viewInteraction')>()),
  useItemMenu: () => interaction.itemMenu,
  useViewDetails: interaction.view,
}));
beforeEach(() => {
  interaction.itemMenu.mockClear();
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
const controls = (name: string) => screen.getByRole('button', { name });

function press(target: Element, pointerType: 'touch' | 'pen' | 'mouse') {
  fireEvent(target, Object.assign(new Event('pointerdown', { bubbles: true }), { pointerType }));
}

describe('Heatmap', () => {
  it('distinguishes shared label prefixes on long press, right click and explicit selection', () => {
    const ask = vi.fn();
    const prefix = 'Region '.repeat(16);
    const rows = [prefix + 'West', prefix + 'East'];
    const columns = [prefix + 'Mon', prefix + 'Tue'];
    render(<Heatmap component={{ ...matrix, rows, columns }} readOnly={false} ask={ask} />);
    const row = screen.getByRole('rowheader', { name: rows[1] });
    const column = screen.getByRole('columnheader', { name: columns[0] });
    press(row, 'mouse');
    expect(interaction.itemMenu).not.toHaveBeenCalled();
    press(row, 'touch');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), rows[1], {
      row: rows[1],
    });
    press(column, 'pen');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), columns[0], {
      column: columns[0],
    });
    const label = rows[1] + ' · ' + columns[0] + ' · 0';
    const cell = controls(label);
    const detail = { row: rows[1], column: columns[0], value: 0 };
    press(cell, 'touch');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), label, detail);
    expect(cell).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(cell);
    interaction.itemMenu.mockClear();
    fireEvent.contextMenu(screen.getByText(rows[1]));
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), label, detail);
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), detail);
  });

  it('flags an oversized selection without drafting a shortened value', () => {
    const ask = vi.fn();
    const row = '🌍'.repeat(500);
    render(<Heatmap component={{ ...matrix, rows: [row, 'Inland'] }} readOnly={false} ask={ask} />);
    const cell = controls(row + ' · Tue · No value');
    fireEvent.click(cell);
    expect(screen.getByText('Selection too long to include in a draft.')).toBeInTheDocument();
    expect(screen.queryByText('Ask about selection')).toBeNull();
    fireEvent.contextMenu(cell);
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(
      expect.anything(),
      row + ' · Tue · No value',
      { row, column: 'Tue', value: null }
    );
    expect(ask).not.toHaveBeenCalled();
  });

  it('uses the right-clicked cell at the current zoom without changing the active selection', () => {
    const ask = vi.fn();
    render(<Heatmap component={matrix} readOnly={false} ask={ask} />);
    expect(interaction.view).toHaveBeenCalledWith({ Rows: 2, Columns: 2, Missing: 1 });
    const first = controls('Coast · Mon · -1.2345678');
    fireEvent.click(first);
    fireEvent.click(controls('Zoom in'));
    expect(controls('Reset zoom')).toHaveTextContent('125%');
    expect(interaction.view).toHaveBeenCalledWith({ Zoom: '125%' });
    fireEvent.contextMenu(controls('Inland · Mon · 0'));
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'Inland · Mon · 0', {
      row: 'Inland',
      column: 'Mon',
      value: 0,
    });
    fireEvent.contextMenu(controls('Coast · Tue · No value'));
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(
      expect.anything(),
      'Coast · Tue · No value',
      { row: 'Coast', column: 'Tue', value: null }
    );
    expect(first).toHaveAttribute('aria-pressed', 'true');
    expect(ask).not.toHaveBeenCalled();
  });

  it('retains exact numeric context, distinguishes a missing observation from zero and waits for an explicit question', () => {
    const ask = vi.fn();
    render(<Heatmap component={matrix} readOnly={false} ask={ask} />);
    const table = screen.getByRole('table', { name: 'Heatmap' });
    expect(within(table).getAllByRole('rowheader')).toHaveLength(2);
    expect(screen.getByRole('group', { name: 'Color scale from -4 to 4' })).toBeInTheDocument();
    const first = controls('Coast · Mon · -1.2345678');
    fireEvent.click(first);
    expect(first).toHaveAttribute('aria-pressed', 'true');
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenCalledWith(expect.any(String), {
      row: 'Coast',
      column: 'Mon',
      value: -1.2345678,
    });
    fireEvent.keyDown(first, { key: 'ArrowRight' });
    const absent = controls('Coast · Tue · No value');
    expect(absent).toHaveFocus();
    fireEvent.click(absent);
    expect(absent).toHaveTextContent('—');
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenLastCalledWith(expect.any(String), {
      row: 'Coast',
      column: 'Tue',
      value: null,
    });
    fireEvent.click(controls('Inland · Mon · 0'));
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenLastCalledWith(expect.any(String), {
      row: 'Inland',
      column: 'Mon',
      value: 0,
    });
  });

  it('reveals the last cell at 150% and pans back past sticky headers without moving the transcript', () => {
    const ask = vi.fn();
    const component = {
      ...matrix,
      rows: ['North', 'South'],
      columns: ['Morning', 'Noon', 'Evening'],
      values: [
        [12, 18, null],
        [14, 20, 15],
      ],
    };
    const { container } = render(<Heatmap component={component} readOnly={false} ask={ask} />);
    const viewport = screen.getByRole('region', { name: 'Plot viewport' });
    const table = screen.getByRole('table') as HTMLTableElement;
    const stage = table.parentElement!;
    container.scrollTop = 320;
    // jsdom has no layout. Model the zoomed stage inside a scaled transcript,
    // with a sticky 60 × 30 corner in the viewport's local coordinates.
    Object.defineProperties(viewport, {
      clientWidth: { value: 400 },
      offsetWidth: { value: 400 },
      clientHeight: { value: 180 },
      offsetHeight: { value: 180 },
      scrollWidth: { get: () => 4 * parseFloat(stage.style.width) },
      scrollHeight: { get: () => 1.8 * parseFloat(stage.style.width) },
    });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue(new DOMRect(75, 30, 600, 270));
    vi.spyOn(table.tHead!.rows[0].cells[0], 'getBoundingClientRect').mockReturnValue(
      new DOMRect(75, 30, 90, 45)
    );
    const cells = [...table.querySelectorAll('td button')];
    cells.forEach((cell, i) => {
      vi.spyOn(cell, 'getBoundingClientRect').mockImplementation(
        () =>
          new DOMRect(
            75 + (63 + (i % 3) * 180 - viewport.scrollLeft) * 1.5,
            30 + (33 + Math.floor(i / 3) * 120 - viewport.scrollTop) * 1.5,
            174 * 1.5,
            114 * 1.5
          )
      );
    });
    fireEvent.click(controls('Zoom in'));
    fireEvent.keyDown(viewport, { key: '=' });
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([100, 45]);
    const last = controls('South · Evening · 15');
    const focus = vi.spyOn(last, 'focus');
    fireEvent.keyDown(cells[0], { key: 'End', ctrlKey: true });
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
    expect(last).toHaveFocus();
    expect(last).toHaveAttribute('aria-pressed', 'false');
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([200, 90]);
    fireEvent.scroll(viewport);
    expect(interaction.view).toHaveBeenCalledWith({ Zoom: '150%', Pan: '100% across, 100% down' });
    fireEvent.click(last);
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      row: 'South',
      column: 'Evening',
      value: 15,
    });
    fireEvent.keyDown(last, { key: 'ArrowLeft' });
    fireEvent.keyDown(cells[4], { key: 'ArrowLeft' });
    expect(viewport.scrollLeft).toBe(0);
    fireEvent.keyDown(cells[3], { key: 'ArrowUp' });
    expect(cells[0]).toHaveFocus();
    expect(viewport.scrollTop).toBe(0);
    fireEvent.keyDown(cells[0], { key: 'ArrowRight' });
    fireEvent.keyDown(cells[1], { key: 'ArrowRight' });
    fireEvent.keyDown(cells[2], { key: 'ArrowDown' });
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([200, 90]);
    expect(container.scrollTop).toBe(320);
  });

  it('centers the value in the unobstructed area when a cell is larger than that area', () => {
    render(<Heatmap component={matrix} readOnly ask={vi.fn()} />);
    const viewport = screen.getByRole('region', { name: 'Plot viewport' });
    const corner = screen.getByRole('columnheader', { name: 'Row labels' });
    const last = controls('Inland · Tue · 4');
    Object.defineProperties(viewport, {
      clientWidth: { value: 160 },
      offsetWidth: { value: 160 },
      clientHeight: { value: 100 },
      offsetHeight: { value: 100 },
      scrollWidth: { value: 440 },
      scrollHeight: { value: 230 },
    });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 160, 100));
    vi.spyOn(corner, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 80, 42));
    vi.spyOn(last, 'getBoundingClientRect').mockReturnValue(new DOMRect(160, 100, 240, 120));
    fireEvent.keyDown(controls('Coast · Mon · -1.2345678'), { key: 'End', ctrlKey: true });
    expect(last).toHaveFocus();
    expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([160, 89]);
  });

  it('keeps one tab stop in a bounded matrix and crosses both page boundaries by keyboard', () => {
    const rows = Array.from({ length: 80 }, (_, i) => 'R' + i);
    const columns = Array.from({ length: 30 }, (_, i) => 'C' + i);
    const values = rows.map((_, y) => columns.map((_, x) => x + y));
    const { container } = render(
      <Heatmap component={{ ...matrix, rows, columns, values }} ask={vi.fn()} readOnly />
    );
    expect(container.querySelectorAll('td')).toHaveLength(32 * 24);
    expect(container.querySelectorAll('td button[tabindex="0"]')).toHaveLength(1);
    fireEvent.keyDown(container.querySelector('td button')!, { key: 'End', ctrlKey: true });
    const end = controls('R79 · C29 · 108');
    expect(end).toHaveFocus();
    expect(controls('Next rows')).toBeDisabled();
    expect(controls('Next columns')).toBeDisabled();
    fireEvent.click(end);
    expect(screen.queryByText('Ask about selection')).toBeNull();
  });

  it('handles empty and constant domains without fabricating measurements', () => {
    const props = { ask: vi.fn(), readOnly: true };
    const { rerender } = render(
      <Heatmap
        {...props}
        component={{
          ...matrix,
          values: [
            [null, null],
            [null, null],
          ],
        }}
      />
    );
    expect(screen.getByText('4 missing')).toBeInTheDocument();
    expect(screen.queryByLabelText(/Color scale/)).toBeNull();
    rerender(
      <Heatmap
        {...props}
        component={{
          ...matrix,
          values: [
            [2, 2],
            [2, 2],
          ],
        }}
      />
    );
    expect(screen.getByLabelText('Color scale from 2 to 2')).toBeInTheDocument();
    rerender(<Heatmap {...props} component={{ ...matrix, values: [[1, 2], [3]] }} />);
    expect(screen.queryByRole('table')).toBeNull();
    expect(screen.getByText(/No rectangular matrix/)).toBeInTheDocument();
  });
});

describe('NetworkGraph and PipelineGraph', () => {
  it('uses spare pipeline width for captions while keeping arrows and labels between the nodes', () => {
    let resize: (width: number) => void;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(notify: (entries: { contentRect: { width: number } }[]) => void) {
          resize = (width) => notify([{ contentRect: { width } }]);
        }
        observe() {}
        disconnect() {}
      }
    );
    try {
      const component = {
        ...graph,
        component: 'PipelineGraph',
        nodes: [
          { id: 'a', label: 'Read values' },
          { id: 'b', label: 'Draw trend' },
          { id: 'c', label: 'Write caption' },
        ],
        edges: [edges[0], { source: 'b', target: 'c', label: 'Next' }],
      };
      const { container, rerender } = render(
        <PipelineGraph component={component} ask={vi.fn()} readOnly />
      );
      const x = (label: string) => parseFloat(controls(label).style.left);
      for (const [space, width] of [
        [704, 160],
        [647, 153],
        [540, 132],
        [724, 160],
      ]) {
        act(() => resize(space));
        expect(controls('Write caption').style.width).toBe(width + 'px');
        const start = x('Draw trend') + width / 2;
        const end = x('Write caption') - width / 2;
        expect(end - start).toBe(60);
        expect(parseFloat(screen.getByText('Next').style.left)).toBe((start + end) / 2);
        const path = container.querySelectorAll('path[marker-end]')[1];
        const route = path
          .getAttribute('d')!
          .match(/[\d.]+/g)!
          .map(Number);
        expect([route[0], route[route.length - 2]]).toEqual([start, end]);
      }
      rerender(<NetworkGraph component={graph} ask={vi.fn()} readOnly />);
      act(() => resize(724));
      expect(controls('Draft · Planning').style.width).toBe('132px');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('retains the whole multibyte pipeline name when the preview ends at a surrogate pair', () => {
    const label = '東'.repeat(98) + '🧪 測定';
    const component = {
      ...graph,
      component: 'PipelineGraph',
      nodes: [{ id: 'a', label }],
      edges: [],
    };
    render(<PipelineGraph component={component} ask={vi.fn()} readOnly />);
    const node = controls(label);
    expect(node).toHaveAttribute('title', label);
    expect(node.textContent).toBe('#1 · ' + '東'.repeat(98) + '…');
    fireEvent.click(node);
    expect(screen.getByText(label)).toBeVisible();
  });

  it('keeps full node, group and parallel link identities for touch and pen inspection', () => {
    const prefix = 'Observation '.repeat(10);
    const first = prefix + 'West';
    const second = prefix + 'East';
    const group = prefix + 'Zone';
    const label = prefix + 'Final';
    const component = {
      ...graph,
      nodes: [
        { id: 'internal-a', label: first },
        { id: 'internal-b', label: second, group },
      ],
      edges: [prefix + 'Initial', label].map((name) => ({
        source: 'internal-a',
        target: 'internal-b',
        label: name,
      })),
    };
    const ask = vi.fn();
    const { container } = render(<NetworkGraph component={component} readOnly={false} ask={ask} />);
    const east = controls(second + ' · ' + group);
    const west = controls(first);
    expect(west.querySelector('.br-a2ui-graph-name')).toHaveTextContent(/^#1 ·/);
    expect(east.querySelector('.br-a2ui-graph-name')).toHaveTextContent(/^#2 ·/);
    press(east, 'pen');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(
      expect.anything(),
      second + ' · ' + group + ' · 2 links',
      { label: second, group, connections: 2 }
    );
    expect(east).toHaveAttribute('aria-pressed', 'false');
    const text = first + ' — ' + second + ' · ' + label;
    const detail = { source: first, target: second, label };
    press(container.querySelectorAll('.br-a2ui-graph-link')[1], 'touch');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), text, detail);
    fireEvent.click(west);
    const picker = screen.getByRole('combobox', { name: 'Inspect' });
    const options = within(picker).getAllByRole('option');
    expect(options[1]).toHaveTextContent(/^Link 1 ·/);
    expect(options[2]).toHaveTextContent(/^Link 2 ·/);
    fireEvent.change(picker, { target: { value: '1' } });
    interaction.itemMenu.mockClear();
    press(picker, 'pen');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), text, detail);
    interaction.itemMenu.mockClear();
    press(screen.getByText(first + ' — ' + second), 'touch');
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(expect.anything(), text, detail);
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), detail);
  });

  it('offers visible node and directed link details for copying independently of selection and hover', () => {
    const ask = vi.fn();
    const { container } = render(
      <PipelineGraph component={{ ...graph, component: 'PipelineGraph' }} readOnly ask={ask} />
    );
    fireEvent.click(controls('Zoom in'));
    expect(interaction.view).toHaveBeenCalledWith({
      Zoom: controls('Reset zoom').textContent,
      Nodes: 3,
      'Directed links': 2,
    });
    const publish = controls('Publish · Editing');
    fireEvent.click(publish);
    fireEvent.mouseEnter(controls('Review · Editing'));
    fireEvent.contextMenu(controls('Draft · Planning'));
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(
      expect.anything(),
      'Draft · Planning · 1 link',
      { label: 'Draft', group: 'Planning', connections: 1 }
    );
    fireEvent.contextMenu(container.querySelector('.br-a2ui-graph-link')!);
    expect(interaction.itemMenu).toHaveBeenLastCalledWith(
      expect.anything(),
      'Draft → Review · Check · Weight 0',
      { source: 'Draft', target: 'Review', label: 'Check', weight: 0 }
    );
    expect(publish).toHaveAttribute('aria-pressed', 'true');
    expect(ask).not.toHaveBeenCalled();
  });

  it('presents undirected links, selected group and exact weight without sending hidden node IDs', () => {
    const ask = vi.fn();
    const { container } = render(<NetworkGraph component={graph} ask={ask} readOnly={false} />);
    expect(container.querySelectorAll('[marker-end]')).toHaveLength(0);
    fireEvent.keyDown(controls('Draft · Planning'), { key: 'ArrowRight' });
    const review = controls('Review · Editing');
    expect(review).toHaveFocus();
    fireEvent.click(review);
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      label: 'Review',
      group: 'Editing',
      connections: 2,
    });
    const links = screen.getByRole('combobox', { name: 'Inspect' });
    expect(
      within(links).getByRole('option', { name: 'Draft — Review · Check · Weight 0' })
    ).toBeInTheDocument();
    fireEvent.change(links, { target: { value: '0' } });
    expect(container.querySelectorAll('path[data-state="active"]')).toHaveLength(1);
    expect(ask).toHaveBeenCalledTimes(1);
    fireEvent.click(controls('Ask about selection'));
    expect(ask).toHaveBeenLastCalledWith(expect.any(String), {
      source: 'Draft',
      target: 'Review',
      label: 'Check',
      weight: 0,
    });
    fireEvent.click(review);
    expect(screen.queryByRole('combobox')).toBeNull();
    expect(screen.queryByText('Ask about selection')).toBeNull();
  });

  it('lays out a cycle, parallel links, self-loop and downstream node deterministically', () => {
    const component = {
      ...graph,
      component: 'PipelineGraph',
      nodes: [...nodes, { id: 'd', label: 'Archive' }],
      edges: [
        ...edges,
        { source: 'b', target: 'a' },
        edges[1],
        { source: 'c', target: 'c' },
        { source: 'c', target: 'd' },
      ],
    };
    const ask = vi.fn();
    const { container, rerender } = render(
      <PipelineGraph component={component} ask={ask} readOnly />
    );
    const x = (label: string) => parseFloat(controls(label).style.left);
    expect(x('Draft · Planning')).toBe(x('Review · Editing'));
    expect(x('Publish · Editing')).toBeGreaterThan(x('Review · Editing'));
    expect(x('Archive')).toBeGreaterThan(x('Publish · Editing'));
    const routes = () =>
      Array.from(container.querySelectorAll('path[marker-end]'), (e) => e.getAttribute('d'));
    const before = routes();
    expect(new Set(before).size).toBe(component.edges.length);
    expect(before.join(' ')).not.toMatch(/NaN|Infinity/);
    rerender(<PipelineGraph component={{ ...component }} ask={ask} readOnly />);
    expect(routes()).toEqual(before);
    fireEvent.click(controls('Publish · Editing'));
    expect(screen.getByRole('option', { name: 'Publish → Publish' })).toBeInTheDocument();
    expect(screen.queryByText('Ask about selection')).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });

  it('supports zoom and fit, clears stale selection and refuses unresolved endpoints', () => {
    const ask = vi.fn();
    const { rerender } = render(<NetworkGraph component={graph} ask={ask} readOnly={false} />);
    const zoom = () => controls('Reset zoom').textContent;
    const original = zoom();
    fireEvent.click(controls('Zoom in'));
    expect(zoom()).not.toBe(original);
    fireEvent.click(controls('Fit graph'));
    expect(zoom()).toBe(original);
    fireEvent.click(controls('Draft · Planning'));
    rerender(
      <NetworkGraph
        component={{ ...graph, nodes: nodes.slice(1), edges: edges.slice(1) }}
        ask={ask}
        readOnly={false}
      />
    );
    expect(screen.queryByText('Ask about selection')).toBeNull();
    rerender(<NetworkGraph component={{ ...graph, nodes: [] }} ask={ask} readOnly={false} />);
    expect(screen.getByText('No valid graph to display.')).toBeInTheDocument();
    rerender(
      <NetworkGraph
        component={{ ...graph, edges: [{ source: 'a', target: 'absent' }] }}
        ask={ask}
        readOnly={false}
      />
    );
    expect(screen.queryByRole('group', { name: 'Network' })).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });
});
