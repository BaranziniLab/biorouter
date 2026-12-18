import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { foldedCount, ShowAll } from './show-all';

describe('foldedCount', () => {
  it('folds only when it hides at least three rows', () => {
    expect(foldedCount(5, 6)).toBe(5);
    expect(foldedCount(8, 6)).toBe(8);
    expect(foldedCount(9, 6)).toBe(6);
    expect(foldedCount(106, 6)).toBe(6);
    expect(foldedCount(0, 6)).toBe(0);
  });
});

describe('ShowAll', () => {
  it('names what it opens, and closes again', () => {
    const change = vi.fn();
    const { rerender } = render(
      <ShowAll
        total={23}
        noun="providers"
        expanded={false}
        onExpandedChange={change}
        controls="x"
      />
    );
    const open = screen.getByRole('button', { name: 'Show all 23 providers' });
    expect(open.getAttribute('aria-expanded')).toBe('false');
    expect(open.getAttribute('aria-controls')).toBe('x');
    fireEvent.click(open);
    expect(change).toHaveBeenLastCalledWith(true);
    rerender(<ShowAll total={23} expanded onExpandedChange={change} />);
    fireEvent.click(screen.getByRole('button', { name: 'Show fewer' }));
    expect(change).toHaveBeenLastCalledWith(false);
  });
});
