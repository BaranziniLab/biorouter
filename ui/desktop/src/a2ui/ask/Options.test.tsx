import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { AskBlock, type AskBlockProps } from './AskBlock';
import { cleanField } from './ask';
import type { Ask } from './types';

function draw(
  options: unknown[],
  { many = false, closed = false, whenOther = false } = {}
) {
  const ask: Ask = {
    key: 'export',
    kind: 'form',
    fields: [
      cleanField({ name: 'format', label: 'Format', type: 'choice', options, many, closed })!,
    ],
  };
  if (whenOther) {
    ask.fields.push(
      cleanField({
        name: 'reason',
        label: 'Reason',
        type: 'text',
        when: { name: 'format', is: 'Other' },
      })!
    );
  }
  const send = vi.fn<AskBlockProps['send']>(() => true);
  render(<AskBlock ask={ask} state="open" send={send} />);
  return send;
}

describe('a form choice with custom words', () => {
  it.each([
    { many: false, role: 'radio', answer: 'Format: TSV' },
    { many: true, role: 'checkbox', answer: 'Format: CSV, TSV' },
  ])('replaces redundant options with the custom $role', async ({ many, role, answer }) => {
    const user = userEvent.setup();
    const send = draw(['CSV', 'Other', 'Something else'], { many });

    expect(screen.queryByRole(role, { name: 'Other' })).toBeNull();
    if (many) await user.click(screen.getByRole(role, { name: 'CSV' }));
    await user.click(screen.getByRole(role, { name: 'Something else' }));
    await user.type(screen.getByRole('textbox', { name: 'Something else' }), 'TSV');
    await user.click(screen.getByRole('button', { name: 'Send' }));
    expect(send.mock.calls.map(([words]) => words)).toEqual([answer]);
  });

  it('keeps an Other option with its own meaning', async () => {
    const user = userEvent.setup();
    const send = draw(['CSV', { label: 'Other', note: 'Keep the source format' }]);

    expect(screen.getByRole('radio', { name: 'Something else' })).toBeInTheDocument();
    await user.click(screen.getByRole('radio', { name: /Other/ }));
    await user.click(screen.getByRole('button', { name: 'Send' }));
    expect(send.mock.calls.map(([words]) => words)).toEqual(['Format: Other']);
  });

  it('keeps Other when choosing it opens a follow-up field', async () => {
    const user = userEvent.setup();
    draw(['CSV', 'Other'], { whenOther: true });

    expect(screen.queryByRole('textbox', { name: 'Reason' })).toBeNull();
    await user.click(screen.getByRole('radio', { name: 'Other' }));
    expect(screen.getByRole('textbox', { name: 'Reason' })).toBeInTheDocument();
  });

  it('keeps a bare Other option in a closed choice', () => {
    draw(['CSV', 'Other'], { closed: true, many: true });

    expect(screen.getByRole('checkbox', { name: 'Other' })).toBeInTheDocument();
    expect(screen.queryByRole('checkbox', { name: 'Something else' })).toBeNull();
  });
});
