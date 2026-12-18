import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { RefObject } from 'react';
import { PREVIEW_COPY } from '../copy';
import type { BarSpec } from '../panel/barSpec';
import { useKeptScroll, useKeptView, useOpening, type ScrollPlace } from './viewerEntry';

const TOP: ScrollPlace = { top: 0, left: 0 };

/**
 * Preview or Raw, for a file that can be read both ways (panel.md 8.2, 14.4).
 *
 * A line is a place in the text, so an opening that names one shows Raw, once: after that the
 * person's own choice stands until the next opening. Each view keeps its own scroll, so switching
 * back lands where you were, and the entry keeps the one of the view that shows.
 */
export function useRawView({
  renderable,
  scrollsInside = false,
  sourceLine,
  label = PREVIEW_COPY.preview,
}: {
  /** False for code: there is only the text. */
  renderable: boolean;
  /** The rendered view scrolls in a box of its own and says where it is (`notePreviewScroll`). */
  scrollsInside?: boolean;
  sourceLine?: number;
  /** What the rendered view is called: Preview, or Table. */
  label?: string;
}): {
  showRaw: boolean;
  /** The view was switched since the file opened, so the incoming one fades in. */
  switched: boolean;
  scrollerRef: RefObject<HTMLDivElement | null>;
  previewScroll: ScrollPlace | undefined;
  notePreviewScroll: (at: ScrollPlace) => void;
  view: BarSpec['view'];
} {
  const { openedAt, fresh } = useOpening();
  const [mode, setMode] = useKeptView('mode');
  const namesALine = renderable && fresh && sourceLine !== undefined;
  const opening = `${openedAt}:${sourceLine ?? ''}`;
  const [chosenFor, setChosenFor] = useState<string | null>(null);
  const showRaw = !renderable || (namesALine && chosenFor !== opening) || mode === 'raw';
  useEffect(() => {
    if (namesALine) setMode('raw');
  }, [namesALine, opening, setMode]);

  const { initial, note } = useKeptScroll();
  const scrollerRef = useRef<HTMLDivElement>(null);
  const scrolls = useRef<{ raw?: ScrollPlace; preview?: ScrollPlace }>(
    showRaw ? { raw: initial } : { preview: initial }
  );
  const [switched, setSwitched] = useState(false);

  const onChange = useCallback(
    (next: string) => {
      const scroller = scrollerRef.current;
      if (scroller && (showRaw || !scrollsInside)) {
        scrolls.current[showRaw ? 'raw' : 'preview'] = {
          top: scroller.scrollTop,
          left: scroller.scrollLeft,
        };
      }
      setSwitched(true);
      setChosenFor(opening);
      setMode(next === 'raw' ? 'raw' : 'preview');
    },
    [opening, scrollsInside, setMode, showRaw]
  );

  const shownRaw = useRef(showRaw);
  useLayoutEffect(() => {
    if (shownRaw.current === showRaw) return;
    shownRaw.current = showRaw;
    const at = scrolls.current[showRaw ? 'raw' : 'preview'] ?? TOP;
    scrollerRef.current?.scrollTo?.(at);
    note(at);
  }, [note, showRaw]);

  const notePreviewScroll = useCallback(
    (at: ScrollPlace) => {
      scrolls.current.preview = at;
      note(at);
    },
    [note]
  );

  const view = useMemo(
    () =>
      renderable
        ? {
            value: showRaw ? 'raw' : 'preview',
            options: [
              { value: 'preview', label },
              { value: 'raw', label: PREVIEW_COPY.raw },
            ],
            onChange,
          }
        : undefined,
    [label, onChange, renderable, showRaw]
  );

  return {
    showRaw,
    switched,
    scrollerRef,
    previewScroll: scrolls.current.preview,
    notePreviewScroll,
    view,
  };
}
