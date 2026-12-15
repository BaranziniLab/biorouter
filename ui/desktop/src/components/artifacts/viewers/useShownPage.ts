import { useCallback, useEffect, useRef, type RefObject } from 'react';
import { useKeptView, useOpening } from './viewerEntry';

/** The space left above a page a person is taken to, so its top edge shows. */
const PAGE_LEAD = 12;
/** How long a page is held in place while the pages around it take their size. */
const HOLD_MS = 3000;
/** How long nothing must have moved before it counts as there. */
const SETTLED_MS = 400;
/** What the person does to move on: after any of these, where they are is where they want to be. */
const INTENTS = ['wheel', 'pointerdown', 'keydown', 'touchstart'] as const;

/**
 * The page being read, from 1: the one that fills most of the view. `current` stays it for as long
 * as all of it shows, so a page someone was taken to is the page named, even a short last one.
 */
export function pageInView(
  scroller: HTMLElement,
  pages: ArrayLike<HTMLElement>,
  current: number
): number {
  const view = scroller.getBoundingClientRect();
  let page = current;
  let most = 0;
  for (let index = 0; index < pages.length; index++) {
    const box = pages[index].getBoundingClientRect();
    const shown = Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top);
    if (index + 1 === current && box.height > 0 && shown >= box.height - 1) return current;
    if (shown > most) {
      most = shown;
      page = index + 1;
    }
  }
  return page;
}

/**
 * The page, or slide, of a document that scrolls all of them (panel.md 14.4): which one is being
 * read, kept in the entry, and the way to one that an opening names (`panelStore.goTo`). A page
 * past the end is the last one. `count` is 0 until the pages are there to be looked at.
 *
 * `stay` holds the place while the renderer draws everything again: pptx-renderer empties its box
 * on every new width.
 */
export function useShownPage(
  scrollerRef: RefObject<HTMLElement | null>,
  selector: string,
  count: number
): { page: number; stay: () => void } {
  const [kept = 1, keep] = useKeptView('page');
  const { openedAt, moved } = useOpening();
  const page = Math.min(Math.max(1, Math.round(kept)), Math.max(1, count));
  const latest = useRef({ page, keep });
  latest.current = { page, keep };
  const holding = useRef<(() => void) | null>(null);

  const hold = useCallback(
    (target: number, into: number) => {
      const scroller = scrollerRef.current;
      if (!scroller) return;
      holding.current?.();
      let settle: ReturnType<typeof setTimeout> | undefined;
      const align = () => {
        const element = scroller.querySelectorAll<HTMLElement>(selector)[target - 1];
        if (element) {
          const box = element.getBoundingClientRect();
          const top = box.top - scroller.getBoundingClientRect().top + scroller.scrollTop;
          scroller.scrollTop = Math.max(0, into > 0 ? top + into * box.height : top - PAGE_LEAD);
        }
        clearTimeout(settle);
        if (element) settle = setTimeout(stop, SETTLED_MS);
      };
      const resizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(align);
      const giveUp = setTimeout(stop, HOLD_MS);
      function stop() {
        clearTimeout(settle);
        clearTimeout(giveUp);
        resizes?.disconnect();
        for (const intent of INTENTS) scroller?.removeEventListener(intent, stop, true);
        if (holding.current === stop) holding.current = null;
      }
      holding.current = stop;
      for (const intent of INTENTS) scroller.addEventListener(intent, stop, true);
      if (scroller.firstElementChild) resizes?.observe(scroller.firstElementChild);
      align();
    },
    [scrollerRef, selector]
  );
  useEffect(() => () => holding.current?.(), []);

  const ready = count > 1;
  /** The opening that was last gone to: the same file read again keeps the reader's place. */
  const gone = useRef<number | null>(null);
  useEffect(() => {
    if (!ready || !moved || gone.current === openedAt) return;
    gone.current = openedAt;
    const target = latest.current.page;
    latest.current.keep(target);
    hold(target, 0);
  }, [hold, moved, openedAt, ready]);

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!ready || !scroller) return;
    let frame = 0;
    const read = () => {
      frame = 0;
      if (holding.current) return;
      const pages = scroller.querySelectorAll<HTMLElement>(selector);
      latest.current.keep(pageInView(scroller, pages, latest.current.page));
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(read);
    };
    scroller.addEventListener('scroll', onScroll, { passive: true });
    onScroll();
    return () => {
      scroller.removeEventListener('scroll', onScroll);
      cancelAnimationFrame(frame);
    };
  }, [ready, scrollerRef, selector]);

  const stay = useCallback(() => {
    const scroller = scrollerRef.current;
    const target = latest.current.page;
    const element = scroller?.querySelectorAll<HTMLElement>(selector)[target - 1];
    if (!scroller || !element) return;
    const box = element.getBoundingClientRect();
    const into = (scroller.getBoundingClientRect().top - box.top) / Math.max(1, box.height);
    hold(target, Math.max(0, into));
  }, [hold, scrollerRef, selector]);

  return { page, stay };
}
