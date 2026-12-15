import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { Component } from './protocol';
import { displayField, DraftButton } from './SurfaceControls';

const child: Component = { id: 'words', component: 'Text', text: 'Start the alignment.' };
const button: Component = {
  id: 'go',
  component: 'Button',
  child: 'words',
  action: { event: { name: 'align', context: { cohort: 'Puno', samples: 409, note: '' } } },
};
const fields = [
  { label: 'Reference', value: 'GRCh38' },
  { label: 'Keep duplicates', value: false },
  { label: 'Note', value: '' },
];

describe('DraftButton', () => {
  it('shows what it will say and drafts it only when pressed', async () => {
    const draft = vi.fn();
    render(<DraftButton item={button} child={child} draft={draft} fields={fields} />);
    expect(screen.getByText('Start the alignment.')).toBeVisible();
    const said = screen.getAllByRole('definition').map((value) => value.textContent);
    expect(said).toEqual(['Puno', '409', 'Empty']);
    expect(draft).not.toHaveBeenCalled();
    // One quiet button, the same as every other in an answer, and no field of its own.
    const [press, ...others] = screen.getAllByRole('button');
    expect(others).toEqual([]);
    expect(press).toHaveTextContent('Draft reply');
    expect(press).toHaveAccessibleName('Draft reply for Start the alignment.');
    expect(press).toHaveAccessibleDescription(/all form fields/);
    expect(press).toHaveClass('br-fill-rest', 'h-control-sm');
    await userEvent.click(press);
    expect(draft).toHaveBeenCalledExactlyOnceWith(
      'Start the alignment.\nReference = GRCh38\nKeep duplicates = false\nNote = (empty)',
      'align',
      { cohort: 'Puno', samples: 409, note: '' }
    );
  });

  it('has no button where nothing can be sent, and no note about fields where there are none', () => {
    const { rerender } = render(<DraftButton item={button} child={child} fields={fields} />);
    expect(screen.getByText('Puno')).toBeVisible();
    expect(screen.queryByRole('button')).toBeNull();
    expect(screen.queryByText(/all form fields/)).toBeNull();
    const plain = { ...button, action: { event: { name: 'align' } } };
    rerender(<DraftButton item={plain} child={child} draft={vi.fn()} fields={[]} />);
    expect(screen.getByRole('button')).not.toHaveAccessibleDescription();
    expect(screen.queryByRole('definition')).toBeNull();
  });

  it('takes a tone, a text size and a width from its look, and nothing without one', () => {
    const { container, rerender } = render(
      <DraftButton item={button} child={child} draft={vi.fn()} fields={[]} />
    );
    const part = container.firstElementChild as HTMLElement;
    expect(part).not.toHaveAttribute('style');
    const look = { width: 320, rules: [{ marks: 'all', color: 'grey' }] };
    rerender(<DraftButton item={{ ...button, look }} child={child} draft={vi.fn()} fields={[]} />);
    expect(part.style.color).toBe('var(--text-muted)');
    expect(part.style.maxWidth).toBe('320px');
  });
});

it('names the choice a person sees, not the value behind it', () => {
  const choice = {
    id: 'a',
    component: 'ChoicePicker',
    label: 'Reference',
    options: [{ label: 'GRCh38', value: 'hg38' }],
  };
  expect(displayField({ ...choice, value: 'hg38' })).toEqual({
    label: 'Reference',
    value: 'GRCh38',
  });
  expect(displayField({ ...choice, value: 'gone' }).value).toBe('');
  expect(displayField({ id: 'b', component: 'CheckBox', label: 'Keep' })).toEqual({
    label: 'Keep',
    value: false,
  });
});
