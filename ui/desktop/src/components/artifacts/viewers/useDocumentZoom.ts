import { useLayoutEffect, useMemo, useRef, type RefObject } from 'react';
import { useFrameZoom, type FrameZoom } from './useFrameZoom';
import { useViewerBar } from './viewerBar';
import { VIEWER_COPY } from './viewerCopy';

/**
 * The zoom of a document whose pages are drawn to the panel's width (PDF, Word, PowerPoint), which
 * is its 100%. A page that is wider than the panel scrolls sideways, so a narrow panel can still
 * be read. Its items are in the bar's `⋯`, as a website's are.
 */
export function useDocumentZoom(
  scrollRef: RefObject<HTMLElement | null>,
  /** Holds the page being read while the pages take their new size (`useShownPage`). */
  stay: () => void,
  /** Gives the pages their size, where the size of their box does not. */
  fit?: (percent: number) => void
): FrameZoom {
  const zoom = useFrameZoom(VIEWER_COPY.fitWidth);
  useViewerBar(useMemo(() => ({ more: zoom.actions }), [zoom.actions]));
  const { percent } = zoom;
  const drawn = useRef(percent);
  useLayoutEffect(() => {
    const scroller = scrollRef.current;
    if (!scroller || drawn.current === percent) return;
    const centre = (scroller.scrollLeft + scroller.clientWidth / 2) * (percent / drawn.current);
    drawn.current = percent;
    stay();
    fit?.(percent);
    scroller.scrollLeft = centre - scroller.clientWidth / 2;
  }, [fit, percent, scrollRef, stay]);
  return zoom;
}
