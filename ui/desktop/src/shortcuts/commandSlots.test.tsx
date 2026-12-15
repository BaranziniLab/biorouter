import { render } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  askCommandSlot,
  askCommandSlotOnceThere,
  registerCommandSlot,
  resetCommandSlots,
  useCommandSlot,
} from './commandSlots';

afterEach(() => {
  vi.useRealTimers();
  resetCommandSlots();
});

describe('asking a part of the page', () => {
  it('asks the latest first, and goes on to the next when it says no', () => {
    const asked: string[] = [];
    registerCommandSlot('model', () => void asked.push('first pane'));
    const stop = registerCommandSlot('model', () => {
      asked.push('second pane');
      return false;
    });
    expect(askCommandSlot('model')).toBe(true);
    expect(asked).toEqual(['second pane', 'first pane']);
    stop();
    asked.length = 0;
    askCommandSlot('model');
    expect(asked).toEqual(['first pane']);
  });

  it('is false when no part does it', () => {
    expect(askCommandSlot('terminal')).toBe(false);
    registerCommandSlot('terminal', () => false);
    expect(askCommandSlot('terminal')).toBe(false);
  });

  it('is only while the part is there and may', () => {
    const open = vi.fn();
    function Part({ enabled }: { enabled: boolean }) {
      useCommandSlot('terminal', open, enabled);
      return null;
    }
    const { rerender, unmount } = render(<Part enabled={false} />);
    expect(askCommandSlot('terminal')).toBe(false);
    rerender(<Part enabled />);
    expect(askCommandSlot('terminal')).toBe(true);
    unmount();
    expect(askCommandSlot('terminal')).toBe(false);
    expect(open).toHaveBeenCalledOnce();
  });
});

describe('asking a page that is still opening', () => {
  it('is answered once, when it is there', () => {
    const search = vi.fn();
    askCommandSlotOnceThere('search-history');
    const stop = registerCommandSlot('search-history', search);
    expect(search).toHaveBeenCalledOnce();
    stop();
    registerCommandSlot('search-history', search);
    expect(search).toHaveBeenCalledOnce();
  });

  it('is forgotten after a while, and when something else was asked since', () => {
    vi.useFakeTimers();
    const search = vi.fn();
    askCommandSlotOnceThere('search-history');
    vi.advanceTimersByTime(5001);
    registerCommandSlot('search-history', search)();
    askCommandSlotOnceThere('search-history');
    askCommandSlot('conversations');
    registerCommandSlot('search-history', search);
    expect(search).not.toHaveBeenCalled();
  });
});
