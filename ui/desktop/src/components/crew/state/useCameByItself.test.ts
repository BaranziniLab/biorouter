import { act, renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { useCameByItself, type CrewStanding } from './useCameByItself';

/** Whether a screen came up by itself. What the screens do with it: `EmptyStates.focus.test.tsx`. */

const start: CrewStanding = {
  connectionId: 'conn-1',
  view: true,
  stands: 'connected',
  acting: false,
};

function follow(from: Partial<CrewStanding> = {}) {
  let standing = { ...start, ...from };
  const { result, rerender } = renderHook((props: CrewStanding) => useCameByItself(props), {
    initialProps: standing,
  });
  return {
    now: () => result.current.byItself,
    then: (change: Partial<CrewStanding>, noted = false) => {
      standing = { ...standing, ...change };
      act(() => {
        if (noted) result.current.noteAct();
        rerender(standing);
      });
      return result.current.byItself;
    },
  };
}

describe('useCameByItself', () => {
  it('a view that is lost, or a connection that moves, came about by itself', () => {
    expect(follow().then({ view: false })).toBe(true);
    expect(follow({ view: false, stands: 'needs_you' }).then({ stands: 'retrying' })).toBe(true);
  });

  it('opening Crew, and choosing another workspace, is the person’s', () => {
    const opened = follow({ connectionId: '', view: false, stands: '' });
    expect(opened.now()).toBe(false);
    expect(opened.then({ connectionId: 'conn-1', stands: 'retrying' })).toBe(false);
    const dropped = follow();
    expect(dropped.then({ view: false })).toBe(true);
    expect(dropped.then({ connectionId: 'conn-2', stands: 'off' })).toBe(false);
  });

  it('what an act leaves behind is the person’s, also in the render it ends in', () => {
    const closing = follow({ acting: true });
    expect(closing.then({ acting: false, view: false, stands: 'off' })).toBe(false);
    // Over before anything was drawn.
    expect(follow().then({ view: false, stands: 'off' }, true)).toBe(false);
  });

  it('an act that ended says nothing about a later drop', () => {
    const closed = follow({ acting: true });
    expect(closed.then({ acting: false })).toBe(false);
    expect(closed.then({ view: false })).toBe(true);
  });
});
