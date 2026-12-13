import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { Component } from '../protocol';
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
  it('sorts stably with nulls last, navigates by keyboard and drafts only the selected source rows', async () => {
    const user = userEvent.setup();
    const ask = vi.fn();
    render(<DataFrameViewer component={table} ask={ask} readOnly={false} />);
    button('Station').focus();
    await user.keyboard('{ArrowRight}');
    expect(button('Count')).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(visibleStations()).toEqual(['Pine', 'Birch', 'Oak', 'Ash']);
    expect(button('Count').closest('th')).toHaveAttribute('aria-sort', 'ascending');
    await user.click(screen.getByRole('checkbox', { name: 'Select row 2' }));
    await user.click(button('Count'));
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Birch', 'Ash']);
    expect(ask).not.toHaveBeenCalled();
    await user.click(button('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      columns: ['Station', 'Count'],
      rows: [{ row: 2, values: ['Pine', 2] }],
    });
    await user.type(screen.getByRole('searchbox'), 'bIR');
    expect(visibleStations()).toEqual(['Birch']);
    expect(screen.queryByText('Ask about selection')).toBeNull();
  });

  it('keeps cell coordinates tied to source rows and reports only current view choices', async () => {
    const user = userEvent.setup();
    const ask = vi.fn();
    render(<DataFrameViewer component={table} ask={ask} readOnly={false} />);
    await user.type(screen.getByRole('searchbox'), 'i');
    await user.click(button('Station'));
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
    await user.click(button('Clear sort'));
    await user.clear(screen.getByRole('searchbox'));
    expect(viewDetails).toHaveBeenLastCalledWith({ Rows: '1–4 of 4' });
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Ash', 'Birch']);
  });

  it('distinguishes duplicate headers and missing values even for read-only copy', () => {
    const ask = vi.fn();
    const frame = { ...table, columns: ['Group', 'Group'], rows: [['One', null]] };
    render(<DataFrameViewer component={frame} ask={ask} readOnly />);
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
    expect(screen.getAllByRole('row')).toHaveLength(11);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select row 1' }));
    fireEvent.click(button('Next'));
    expect(screen.getByText('Page 2 of 1000')).toBeInTheDocument();
    expect(viewDetails).toHaveBeenLastCalledWith({
      Rows: '11–20 of 10000',
      Page: '2 of 1000',
      'Selected rows': '1',
    });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select row 11' }));
    fireEvent.click(button('Ask about selection'));
    expect(ask.mock.calls[0][1].rows).toEqual([
      { row: 1, values: ['Station', 0] },
      { row: 11, values: ['Station', 10] },
    ]);
    rerender(<DataFrameViewer component={table} ask={ask} readOnly={false} />);
    expect(screen.queryByText('Ask about selection')).toBeNull();
    expect(visibleStations()).toEqual(['Oak', 'Pine', 'Ash', 'Birch']);
  });

  it('discloses when an oversized selection can include only its source row numbers', () => {
    const ask = vi.fn();
    render(
      <DataFrameViewer
        component={{ ...table, rows: [['x'.repeat(3000), false]] }}
        ask={ask}
        readOnly={false}
      />
    );
    fireEvent.click(screen.getByRole('checkbox'));
    expect(screen.getByText(/Only row numbers/)).toBeInTheDocument();
    fireEvent.click(button('Ask about selection'));
    expect(ask.mock.calls[0][1]).toEqual({ rowNumbers: [1] });
  });

  it('retains original row numbers on a later filtered page even when values do not fit', () => {
    const ask = vi.fn();
    const rows = Array.from({ length: 24 }, (_, i) => [
      i % 2 === 0 ? `East ${'x'.repeat(2400)}` : 'West',
      24 - i,
    ]);
    render(<DataFrameViewer component={{ ...table, rows }} ask={ask} readOnly={false} />);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'East' } });
    fireEvent.click(button('Count'));
    fireEvent.click(button('Next'));
    const row = screen.getAllByRole('rowheader')[0];
    const checkbox = within(row).getByRole('checkbox', { name: 'Select row 3' });
    itemMenu.mockClear();
    pointerDown(checkbox, 'touch');
    pointerDown(row, 'mouse');
    expect(itemMenu).not.toHaveBeenCalled();
    pointerDown(row, 'touch');
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'Row 3', { rowNumbers: [3] });
    pointerDown(screen.getAllByRole('cell')[1], 'pen');
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), '22', {
      Row: 3,
      Column: 'Count',
      Value: 22,
    });
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(checkbox);
    fireEvent.click(button('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), { rowNumbers: [3] });
  });

  it('keeps read-only inspection and filtering available without a draft action', () => {
    const ask = vi.fn();
    render(<DataFrameViewer component={table} ask={ask} readOnly />);
    fireEvent.click(button('Station'));
    expect(visibleStations()[0]).toBe('Ash');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'absent' } });
    expect(screen.getByText('No rows match this filter.')).toBeInTheDocument();
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(ask).not.toHaveBeenCalled();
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
    const { container } = render(<ArtifactViewer component={component} ask={ask} readOnly />);
    expect(screen.getByText(component.name)).toBeInTheDocument();
    expect(screen.getByRole('textbox')).toHaveValue(content);
    expect(container.querySelector('a,img,script,iframe,object,embed,video,audio')).toBeNull();
    fireEvent.click(screen.getByRole('checkbox', { name: 'Wrap lines' }));
    expect(screen.getByRole('textbox')).toHaveAttribute('wrap', 'soft');
    expect(ask).not.toHaveBeenCalled();
  });

  it('offers only a selected excerpt for review without running code', () => {
    const ask = vi.fn();
    const component = {
      id: 'root',
      component: 'CodePreview',
      language: 'text',
      code: 'first\nsecond',
    };
    render(<CodePreview component={component} ask={ask} readOnly={false} />);
    const preview = screen.getByRole('textbox') as HTMLTextAreaElement;
    expect(preview.readOnly).toBe(true);
    preview.focus();
    preview.setSelectionRange(0, 5);
    fireEvent.select(preview);
    pointerDown(preview, 'pen');
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'first', { excerpt: 'first' });
    fireEvent.contextMenu(preview);
    expect(itemMenu).toHaveBeenLastCalledWith(expect.anything(), 'first', { excerpt: 'first' });
    expect(ask).not.toHaveBeenCalled();
    fireEvent.click(button('Ask about selection'));
    expect(ask).toHaveBeenCalledExactlyOnceWith(expect.any(String), { excerpt: 'first' });
  });
});
