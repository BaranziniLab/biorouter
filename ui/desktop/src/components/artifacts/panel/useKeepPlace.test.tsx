import { act, render } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { SELECTION_REACH, findNear, useKeepPlace } from './useKeepPlace';
import type { PreviewState } from './previewState';

const text = (body: string): PreviewState => ({
  kind: 'file',
  preview: {
    kind: 'text',
    title: 'a.txt',
    path: '/a.txt',
    mimeType: 'text/plain',
    text: body,
    size: body.length,
    found: true,
  },
});
const bodyOf = (state: PreviewState) =>
  state.kind === 'file' && state.preview.kind === 'text' ? state.preview.text : '';

/** Each version is drawn by new elements, as a highlighter draws one. */
function Page({ entryId, state }: { entryId: string; state: PreviewState }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useKeepPlace(ref, entryId, state);
  return (
    <div ref={ref}>
      <div key={bodyOf(state)} data-testid="scroller">
        {bodyOf(state)
          .split('\n')
          .map((line, index) => (
            <p key={index}>{line}</p>
          ))}
      </div>
    </div>
  );
}

const scroller = (root: HTMLElement) => root.querySelector<HTMLElement>('[data-testid]')!;

function scrollTo(root: HTMLElement, top: number) {
  act(() => {
    scroller(root).scrollTop = top;
    scroller(root).dispatchEvent(new Event('scroll'));
  });
}

function select(root: HTMLElement, word: string) {
  for (const line of root.querySelectorAll('p')) {
    const at = line.textContent?.indexOf(word) ?? -1;
    if (at < 0) continue;
    const range = document.createRange();
    range.setStart(line.firstChild!, at);
    range.setEnd(line.firstChild!, at + word.length);
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);
    return;
  }
}

afterEach(() => window.getSelection()?.removeAllRanges());

describe('useKeepPlace', () => {
  it('keeps the scroll when the same tab’s content is drawn again', () => {
    const { container, rerender } = render(<Page entryId="e-1" state={text('one\ntwo')} />);
    scrollTo(container, 420);
    rerender(<Page entryId="e-1" state={text('one\ntwo\nthree')} />);
    expect(scroller(container).scrollTop).toBe(420);
  });

  it('keeps the selection by its text, found again where an edit moved it', () => {
    const { container, rerender } = render(<Page entryId="e-1" state={text('a\nkeep this')} />);
    select(container, 'keep');
    rerender(<Page entryId="e-1" state={text('a\nnew line\nalso keep this')} />);
    expect(window.getSelection()!.toString()).toBe('keep');
    expect(window.getSelection()!.anchorNode!.textContent).toBe('also keep this');
  });

  it('drops a selection whose text is gone', () => {
    const { container, rerender } = render(<Page entryId="e-1" state={text('a\nkeep this')} />);
    select(container, 'keep');
    rerender(<Page entryId="e-1" state={text('a\nnothing')} />);
    expect(window.getSelection()!.toString()).toBe('');
  });

  it('gives another tab nothing of this one’s place', () => {
    const { container, rerender } = render(<Page entryId="e-1" state={text('one')} />);
    scrollTo(container, 420);
    rerender(<Page entryId="e-2" state={text('two')} />);
    expect(scroller(container).scrollTop).toBe(0);
  });

  it('stops as soon as the person moves', () => {
    const { container, rerender } = render(<Page entryId="e-1" state={text('one')} />);
    scrollTo(container, 420);
    rerender(<Page entryId="e-1" state={text('one\ntwo')} />);
    act(() => {
      window.dispatchEvent(new Event('wheel'));
    });
    scrollTo(container, 10);
    act(() => {
      scroller(container).append(document.createElement('p'));
    });
    expect(scroller(container).scrollTop).toBe(10);
  });
});

describe('findNear', () => {
  it('prefers where it was, then the nearest, and gives up far away', () => {
    expect(findNear('ab ab ab', 'ab', 3)).toBe(3);
    expect(findNear('xx ab xxxxx ab', 'ab', 5)).toBe(3);
    expect(findNear('xx ab xxxxx ab', 'ab', 10)).toBe(12);
    expect(findNear(`${' '.repeat(SELECTION_REACH + 10)}ab`, 'ab', 0)).toBe(-1);
    expect(findNear('abc', 'z', 0)).toBe(-1);
  });
});
