import { act, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { FigurePlaceContext } from '../figurePlace';
import type { Component } from '../protocol';
import { ScientificView } from '../ScientificView';
import { ArtifactViewer, CodePreview, DataFrameViewer, ParameterForm } from './DataTools';

const { itemMenu, viewDetails } = vi.hoisted(() => ({ itemMenu: vi.fn(), viewDetails: vi.fn() }));
vi.mock('../viewInteraction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../viewInteraction')>()),
  useItemMenu: () => itemMenu,
  useViewDetails: viewDetails,
}));

const table: Component = {
  id: 'root',
  component: 'DataFrameViewer',
  columns: ['Station', 'Count'],
  rows: [
    ['Oak', 12],
    ['Pine', 2],
    ['Ash', null],
    ['Birch', 2],
  ],
};

/** The same stations among others: long enough to have pages, a filter and rows to select. */
const forest = {
  ...table,
  rows: [
    ...(table.rows as unknown[]),
    ...Array.from({ length: 10 }, (_, i) => [`Elm ${i}`, 20 + i]),
  ],
};

const form: Component = {
  id: 'root',
  component: 'ParameterForm',
  fields: [
    { name: 'limit', label: 'Limit', type: 'number', min: -1, max: 10, required: true },
    { name: 'group', label: 'Grouping', type: 'select', options: ['Day', 'Week'], required: true },
    { name: 'labels', label: 'Show labels', type: 'boolean', required: true, value: false },
    { name: 'note', label: 'Notes', type: 'text' },
  ],
  submitLabel: 'Compare groupings',
};

function pointerDown(target: HTMLElement, pointerType: 'mouse' | 'touch' | 'pen') {
  fireEvent(target, Object.assign(new Event('pointerdown', { bubbles: true }), { pointerType }));
}

const button = (name: string) => screen.getByRole('button', { name });
const visibleStations = () =>
  screen
    .getAllByRole('row')
    .slice(1)
    .map((row) => within(row).getAllByRole('cell')[0].textContent);

describe('DataFrameViewer', () => {
  it('shows a short table as rows alone, with numbers on one point and nothing invented', () => {
    const rows = [
      ['One', 0.1, 12, 1e-9],
      ['Two', -0.25, 7, 2],
      ['', 93.78999999999999, null, 3],
    ];
    const columns = ['Name', 'Change', 'Count', 'P value'];
    render(
      <DataFrameViewer component={{ ...table, columns, rows }} ask={vi.fn()} readOnly={false} />
    );
    expect(screen.queryByRole('searchbox')).toBeNull();
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(screen.queryByRole('status')).toBeNull();
    expect(screen.getAllByRole('button').map((b) => b.textContent)).toEqual(columns);
    const words = screen.getAllByRole('cell').map((cell) => cell.textContent);
    expect(words).toEqual([
      ...['One', '0.10', '12', '1e−9'],
      ...['Two', '−0.25', '7', '2'],
      ...['(empty)', '93.79', '—', '3'],
    ]);
    // A cell is read and drafted as it was given, not as it is printed.
    fireEvent.contextMenu(screen.getAllByRole('cell')[9]);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), '93.78999999999999', {
      Row: 3,
      Column: 'Change',
      Value: 93.78999999999999,
    });
    const numbers = screen.getAllByRole('cell').filter((cell) => cell.dataset.number);
    expect(numbers).toHaveLength(9);
    expect(button('Count').closest('th')).toHaveAttribute('data-number', 'true');
    expect(button('Name').closest('th')).not.toHaveAttribute('data-number');
  });

  it('sorts up, then down, then as the rows came, with nothing given last', async () => {
    const user = userEvent.setup();
    const ask = vi.fn();
    render(<DataFrameViewer component={table} ask={ask} readOnly={false} />);
    button('Station').focus();
    await user.keyboard('{ArrowRight}');
    expect(button('Count')).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(visibleStations()).toEqual(['Pine', 'Birch', 'Oak', 'Ash']);
    expect(button('Count').closest('th')).toHaveAttribute('aria-sort', 'ascending');
    await user.keyboard('{Enter}');
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Birch', 'Ash']);
    expect(button('Count').closest('th')).toHaveAttribute('aria-sort', 'descending');
    await user.keyboard('{Enter}');
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Ash', 'Birch']);
    expect(button('Count').closest('th')).not.toHaveAttribute('aria-sort');
    expect(button('Count')).toHaveFocus();
    expect(ask).not.toHaveBeenCalled();
  });

  it('drafts only the rows a person asks to select, by their place in the source', async () => {
    const user = userEvent.setup();
    const ask = vi.fn();
    render(<DataFrameViewer component={forest} ask={ask} readOnly={false} />);
    expect(screen.queryByRole('checkbox')).toBeNull();
    await user.click(button('Select rows'));
    expect(button('Cancel')).toHaveFocus();
    expect(screen.getByText('Select up to 10 rows.')).toBeInTheDocument();
    await user.click(screen.getByRole('checkbox', { name: 'Select row 2' }));
    await user.click(button('Count'));
    expect(screen.getByText('Selected rows 2.')).toBeInTheDocument();
    expect(ask).not.toHaveBeenCalled();
    await user.click(button('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      columns: ['Station', 'Count'],
      rows: [{ row: 2, values: ['Pine', 2] }],
    });
    await user.type(screen.getByRole('searchbox'), 'bIR');
    expect(visibleStations()).toEqual(['Birch']);
    expect(screen.queryByText('Ask about selection')).toBeNull();
    await user.click(button('Cancel'));
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(button('Select rows')).toHaveFocus();
  });

  it('keeps cell coordinates tied to source rows and reports only current view choices', async () => {
    const user = userEvent.setup();
    const ask = vi.fn();
    render(<DataFrameViewer component={forest} ask={ask} readOnly={false} />);
    await user.type(screen.getByRole('searchbox'), 'i');
    await user.click(button('Station'));
    await user.click(button('Select rows'));
    await user.click(screen.getByRole('checkbox', { name: 'Select row 2' }));
    expect(viewDetails).toHaveBeenLastCalledWith({
      Rows: '1–2 of 2',
      Filter: 'i',
      'Sorted by': 'Station (ascending)',
      'Selected rows': '2',
    });
    const cells = screen.getAllByRole('cell');
    expect(cells.filter((cell) => cell.tabIndex === 0)).toHaveLength(1);
    cells[0].focus();
    await user.keyboard('{ArrowRight}{ArrowDown}');
    expect(cells[3]).toHaveFocus();
    fireEvent.contextMenu(cells[3]);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), '2', {
      Row: 2,
      Column: 'Count',
      Value: 2,
    });
    await user.keyboard('{Home}{ArrowUp}');
    expect(cells[0]).toHaveFocus();
    fireEvent.contextMenu(cells[0]);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'Birch', {
      Row: 4,
      Column: 'Station',
      Value: 'Birch',
    });
    fireEvent.contextMenu(screen.getAllByRole('rowheader')[0]);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), expect.stringContaining('Row 4'), {
      columns: ['Station', 'Count'],
      rows: [{ row: 4, values: ['Birch', 2] }],
    });
    expect(ask).not.toHaveBeenCalled();
    await user.click(button('Clear selection'));
    await user.click(button('Station'));
    await user.click(button('Station'));
    await user.clear(screen.getByRole('searchbox'));
    expect(viewDetails).toHaveBeenLastCalledWith({ Rows: '1–12 of 14', Page: '1 of 2' });
    expect(visibleStations().slice(0, 4)).toEqual(['Oak', 'Pine', 'Ash', 'Birch']);
  });

  it('keeps the arrow keys inside the rows, with and without their numbers', async () => {
    const user = userEvent.setup();
    render(<DataFrameViewer component={forest} ask={vi.fn()} readOnly={false} />);
    const named = (name: string) => screen.getByRole('cell', { name });
    act(() => named('Oak').focus());
    await user.keyboard('{ArrowLeft}{ArrowUp}{End}{ArrowRight}{ArrowDown}');
    expect(screen.getAllByRole('cell')[3]).toHaveFocus();
    await user.keyboard('{Control>}{End}{/Control}');
    expect(named('27')).toHaveFocus();
    await user.click(button('Select rows'));
    act(() => named('Elm 7').focus());
    await user.keyboard('{ArrowLeft}{ArrowDown}');
    expect(named('Elm 7')).toHaveFocus();
    await user.keyboard('{Control>}{Home}{/Control}');
    expect(named('Oak')).toHaveFocus();
  });

  it('distinguishes duplicate headers and missing values even for read-only copy', () => {
    const ask = vi.fn();
    const frame = { ...table, columns: ['Group', 'Group'], rows: [['One', null]] };
    render(<DataFrameViewer component={frame} ask={ask} readOnly />);
    expect(screen.getByLabelText('Null')).toHaveTextContent('—');
    fireEvent.contextMenu(screen.getAllByRole('cell')[1]);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), '—', {
      Row: 1,
      Column: 'Group (column 2)',
      Value: null,
    });
    expect(ask).not.toHaveBeenCalled();
  });

  it('bounds rendered rows, keeps page selections and resets them on a data replacement', () => {
    const ask = vi.fn();
    const frame = { ...table, rows: Array.from({ length: 10000 }, (_, i) => ['Station', i]) };
    const { rerender } = render(<DataFrameViewer component={frame} ask={ask} readOnly={false} />);
    expect(screen.getAllByRole('row')).toHaveLength(13);
    expect(screen.getByText('1–12 of 10,000')).toBeInTheDocument();
    fireEvent.click(button('Select rows'));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select row 1' }));
    fireEvent.click(button('Next'));
    expect(screen.getByText('13–24 of 10,000')).toBeInTheDocument();
    expect(viewDetails).toHaveBeenLastCalledWith({
      Rows: '13–24 of 10000',
      Page: '2 of 834',
      'Selected rows': '1',
    });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select row 13' }));
    fireEvent.click(button('Ask about selection'));
    expect(ask.mock.calls[0][1].rows).toEqual([
      { row: 1, values: ['Station', 0] },
      { row: 13, values: ['Station', 12] },
    ]);
    rerender(<DataFrameViewer component={table} ask={ask} readOnly={false} />);
    expect(screen.queryByText('Ask about selection')).toBeNull();
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Ash', 'Birch']);
  });

  it('has 50 rows in the side panel, and a filter once there are more than 12', () => {
    const rows = Array.from({ length: 120 }, (_, i) => ['Station', i]);
    const inPanel = (component: Component) => (
      <FigurePlaceContext.Provider value="panel">
        <DataFrameViewer component={component} ask={vi.fn()} readOnly={false} />
      </FigurePlaceContext.Provider>
    );
    const { rerender } = render(inPanel({ ...table, rows }));
    expect(screen.getAllByRole('row')).toHaveLength(51);
    expect(screen.getByText('1–50 of 120')).toBeInTheDocument();
    rerender(inPanel({ ...table, rows: rows.slice(0, 13) }));
    expect(screen.getAllByRole('row')).toHaveLength(14);
    expect(screen.getByText('13 rows')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Next' })).toBeNull();
    expect(screen.getByRole('searchbox')).toBeInTheDocument();
    rerender(inPanel({ ...table, rows: rows.slice(0, 12) }));
    expect(screen.queryByRole('searchbox')).toBeNull();
  });

  it('finds a missing value by the dash it shows, never by a word it does not', () => {
    render(<DataFrameViewer component={forest} ask={vi.fn()} readOnly={false} />);
    const find = (value: string) =>
      fireEvent.change(screen.getByRole('searchbox'), { target: { value } });
    find('null');
    expect(screen.getByText('No rows match this filter.')).toBeInTheDocument();
    find('—');
    expect(visibleStations()).toEqual(['Ash']);
  });

  it('discloses when an oversized selection can include only its source row numbers', () => {
    const ask = vi.fn();
    const rows = [['x'.repeat(3000), false], ...forest.rows!.slice(1)] as Component['rows'];
    render(<DataFrameViewer component={{ ...table, rows }} ask={ask} readOnly={false} />);
    fireEvent.click(button('Select rows'));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select row 1' }));
    expect(screen.getByText(/Only row numbers/)).toBeInTheDocument();
    fireEvent.click(button('Ask about selection'));
    expect(ask.mock.calls[0][1]).toEqual({ rowNumbers: [1] });
  });

  it('retains original row numbers on a later filtered page even when values do not fit', () => {
    const ask = vi.fn();
    const rows = Array.from({ length: 28 }, (_, i) => [
      i % 2 === 0 ? `East ${'x'.repeat(2400)}` : 'West',
      28 - i,
    ]);
    render(<DataFrameViewer component={{ ...table, rows }} ask={ask} readOnly={false} />);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'East' } });
    fireEvent.click(button('Count'));
    fireEvent.click(button('Next'));
    fireEvent.click(button('Select rows'));
    const row = screen.getAllByRole('rowheader')[0];
    const checkbox = within(row).getByRole('checkbox', { name: 'Select row 3' });
    itemMenu.mockClear();
    pointerDown(checkbox, 'touch');
    pointerDown(row, 'mouse');
    expect(itemMenu).not.toHaveBeenCalled();
    pointerDown(row, 'touch');
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'Row 3', { rowNumbers: [3] });
    pointerDown(screen.getAllByRole('cell')[1], 'pen');
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), '26', {
      Row: 3,
      Column: 'Count',
      Value: 26,
    });
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(checkbox);
    fireEvent.click(button('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), { rowNumbers: [3] });
  });

  it('keeps read-only inspection and filtering available without a draft action', () => {
    const ask = vi.fn();
    render(<DataFrameViewer component={forest} ask={ask} readOnly />);
    fireEvent.click(button('Station'));
    expect(visibleStations()[0]).toBe('Ash');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'absent' } });
    expect(screen.getByText('No rows match this filter.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Select rows' })).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });

  it('changes only what a look names', () => {
    const shown = (look?: unknown) => {
      const { container, unmount } = render(
        <DataFrameViewer component={{ ...table, look }} ask={vi.fn()} readOnly />
      );
      const tinted = screen
        .getAllByRole('cell')
        .filter((cell) => cell.style.background)
        .map((cell) => cell.textContent);
      const root = container.firstElementChild as HTMLElement;
      const size = screen.getByRole('table').style.fontSize;
      const result = { tinted, size, width: root.style.maxWidth };
      unmount();
      return result;
    };
    expect(shown()).toEqual({ tinted: [], size: '', width: '' });
    const look = {
      text: 'larger',
      width: 400,
      rules: [{ where: { value: '> 10' }, color: 'blue' }],
    };
    const asked = shown(look);
    expect(asked.tinted).toEqual(['12']);
    expect(parseFloat(asked.size)).toBeGreaterThan(15);
    expect(asked.width).toBe('400px');
  });
});

describe('ParameterForm', () => {
  it('explains bounds once and preserves field names that distinguish similar labels', () => {
    const { rerender } = render(<ParameterForm component={form} ask={vi.fn()} readOnly={false} />);
    expect(screen.queryByText('limit')).toBeNull();
    expect(screen.getByRole('textbox', { name: /Limit/ })).toHaveAccessibleDescription('-1 to 10');
    expect(screen.getByRole('combobox', { name: 'Grouping *' })).toHaveAccessibleDescription(
      'group'
    );
    const fields = ['rate', 'Rate'].map((name) => ({ name, label: 'Rate', type: 'number' }));
    rerender(<ParameterForm component={{ ...form, fields }} ask={vi.fn()} readOnly={false} />);
    const rates = screen.getAllByRole('textbox', { name: 'Rate' });
    expect(rates[0]).toHaveAccessibleDescription('rate');
    expect(rates[1]).toHaveAccessibleDescription('Rate');
  });

  it('validates edits, preserves false and zero, and requires the explicit draft button', async () => {
    const ask = vi.fn();
    const user = userEvent.setup();
    render(<ParameterForm component={form} ask={ask} readOnly={false} />);
    const limit = screen.getByRole('textbox', { name: /Limit/ });
    const draft = button('Draft a question');
    await user.click(draft);
    expect(limit).toHaveFocus();
    expect(limit).toHaveAttribute('aria-invalid', 'true');
    await user.selectOptions(screen.getByRole('combobox', { name: /Grouping/ }), 'Day');
    for (const invalid of ['11', '-1.01', '1e999', '0x09', '1.2.3', '1e-9999']) {
      fireEvent.change(limit, { target: { value: invalid } });
      await user.click(draft);
      expect(limit).toHaveAttribute('aria-invalid', 'true');
    }
    await user.clear(limit);
    await user.type(limit, '0{Enter}');
    expect(ask).not.toHaveBeenCalled();
    await user.click(draft);
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      parameters: { limit: 0, group: 'Day', labels: false },
    });
  });

  it('does not leak local edits across schema replacements or read-only transitions', () => {
    const ask = vi.fn();
    viewDetails.mockClear();
    itemMenu.mockClear();
    const { rerender } = render(<ParameterForm component={form} ask={ask} readOnly={false} />);
    fireEvent.change(screen.getByLabelText('Notes'), { target: { value: 'local value' } });
    rerender(<ParameterForm component={{ ...form }} ask={ask} readOnly={false} />);
    expect(screen.getByLabelText('Notes')).toHaveValue('local value');
    pointerDown(screen.getByLabelText('Notes'), 'touch');
    pointerDown(screen.getByRole('textbox', { name: /Limit/ }), 'pen');
    fireEvent.contextMenu(screen.getByLabelText('Notes'));
    expect(viewDetails).not.toHaveBeenCalled();
    expect(itemMenu).not.toHaveBeenCalled();
    rerender(<ParameterForm component={form} ask={ask} readOnly />);
    expect(screen.getByLabelText('Notes')).toHaveValue('');
    expect(screen.getByLabelText('Notes')).toBeDisabled();
    expect(screen.queryByRole('button')).toBeNull();
    expect(ask).not.toHaveBeenCalled();
  });

  it.each(['__proto__', 'prototype', 'constructor'])('rejects the reserved field %s', (name) => {
    const component = { ...form, fields: [{ name, type: 'text', label: 'Label' }] };
    render(<ParameterForm component={component} ask={vi.fn()} readOnly={false} />);
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.getByText(/Could not display/)).toBeInTheDocument();
  });
});

describe('Inert previews', () => {
  it('treats file paths, HTML and links as literal data with no navigation or embedding', () => {
    const ask = vi.fn();
    const content = '<img src="https://example.invalid/a"><script>alert(1)</script>';
    const component = {
      id: 'root',
      component: 'ArtifactViewer',
      name: 'file:///tmp/no-access',
      mediaType: 'text/html',
      description: 'https://example.invalid',
      content,
    };
    const { container, rerender } = render(
      <ArtifactViewer component={component} ask={ask} readOnly />
    );
    expect(screen.getByText(component.name)).toBeInTheDocument();
    expect(screen.getByText(component.description)).toBeInTheDocument();
    const words = screen.getByRole('region', { name: 'Text of ' + component.name });
    expect(words).toHaveTextContent(content);
    const live = 'a,img,script,iframe,object,embed,video,audio,input,textarea,button';
    expect(container.querySelector(live)).toBeNull();
    expect(ask).not.toHaveBeenCalled();
    rerender(<ArtifactViewer component={{ ...component, content: '' }} ask={ask} readOnly />);
    expect(screen.getByText(/No text preview supplied/)).toBeInTheDocument();
    expect(screen.queryByRole('region')).toBeNull();
  });

  it.each([
    ['python', 'import os  # <b>not bold</b>\nprint("a")\n', true],
    ['text', 'first\n  second\n', false],
    ['python', 'x = 1\n'.repeat(9000), false],
  ])('draws %s as the chat does, every character of it', (language, code, colored) => {
    const component = { id: 'root', component: 'CodePreview', language, code };
    const { container } = render(
      <CodePreview component={component} ask={vi.fn()} readOnly={false} />
    );
    expect(screen.getByText(language)).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Code' }).textContent).toBe(code);
    expect(container.querySelector('.token') !== null).toBe(colored);
    expect(container.querySelector('b, button, textarea')).toBeNull();
  });

  it('drafts a selected excerpt of code from the menu every view has', async () => {
    const draft = vi.fn();
    const code = 'first\nsecond';
    const item = { id: 'root', component: 'CodePreview', title: 'Steps', language: 'text', code };
    render(<ScientificView item={item} draft={draft} />);
    const words = screen.getByText(/first/).firstChild!;
    const range = document.createRange();
    range.setStart(words, 0);
    range.setEnd(words, 5);
    document.getSelection()!.removeAllRanges();
    document.getSelection()!.addRange(range);
    fireEvent.contextMenu(words.parentElement!);
    fireEvent.click(await screen.findByRole('menuitem', { name: /Ask about it/ }));
    expect(draft).toHaveBeenCalledExactlyOnceWith(
      expect.any(String),
      'ask',
      expect.objectContaining({ title: 'Steps', selection: { excerpt: 'first' } }),
      'review'
    );
  });
});
