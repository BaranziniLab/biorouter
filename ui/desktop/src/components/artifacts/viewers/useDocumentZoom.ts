import { useLayoutEffect, useMemo, useRef, type CSSProperties, type RefObject } from 'react';
import { useFrameZoom, type FrameZoom } from './useFrameZoom';
import { useViewerBar } from './viewerBar';
import { VIEWER_COPY } from './viewerCopy';

/**
 * The scroller's gutters, kept on it as a custom property, for the room after a page.
 *
 * The scrollers keep a scrollbar's gutter on both edges (`scrollbar-gutter: stable both-edges`,
 * main.css), so a page that fits sits in the middle of the panel. Chromium leaves those gutters out
 * of how far a box scrolls sideways. With classic scrollbars (Windows, Linux, a Mac set to always
 * show them) a page wider than the panel stopped 15 to 30px short of its end: its edge stayed under
 * the scrollbar, or past the panel. Overlay scrollbars keep no gutter, so there the room is 0.
 */
const GUTTERS = '--br-document-gutters';

/**
 * The room after a box `width` wide: none while it fits its scroller (`100%`), and the scroller's
 * gutters once it is wider. Where a scrollbar is drawn, the end then has a gutter more air than the
 * start, never less. A box over by a pixel or less still fits: a Word page's width is rounded up,
 * and a panel is seldom a whole number of pixels wide.
 */
export const pageEndRoom = (width: string) =>
  `clamp(0px, (${width} - 100% - 1px) * 1000, var(${GUTTERS}, 0px))`;

/**
 * A box of pages `width` wide, a child of the scroller: in its middle while it fits, and with its
 * room after it once it is wider. A margin counts toward the scroll only on the scroller's own
 * children.
 */
export function pagesBoxStyle(width: string): CSSProperties {
  return {
    width,
    marginInlineStart: `max(0px, (100% - ${width}) / 2)`,
    marginInlineEnd: pageEndRoom(width),
  };
}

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
  // Measured on every draw, since the gutters follow the scrollbars a person picks and the window's
  // zoom, and ahead of the centring below, so the end it is held to is the page's end. The
  // scrollers have no border: all their width leaves is gutters.
  useLayoutEffect(() => {
    const scroller = scrollRef.current;
    if (!scroller) return;
    const gutters = `${Math.max(0, scroller.offsetWidth - scroller.clientWidth)}px`;
    if (scroller.style.getPropertyValue(GUTTERS) !== gutters) {
      scroller.style.setProperty(GUTTERS, gutters);
    }
  });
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
