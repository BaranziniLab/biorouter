import { useEffect, useRef, type RefObject } from 'react';
import { PREVIEW_SIZE_MESSAGE_TYPE } from '../../../utils/previewSize';
import type { PreviewPanelMode } from '../../Layout/yieldLadder';

/** The two frame names a preview's document can live in. */
export const PREVIEW_FRAME_SELECTOR = 'iframe[name="biorouter-artifact-preview"]';

/**
 * The height a panel needs to show its content whole: the panel's own chrome
 * (tab strip, borders, the stacked sheet's resize band) plus the content's
 * natural height.
 *
 * Three answers, and the difference between the last two is load-bearing:
 *
 *   - a number — the content said how tall it is: an element marked
 *     `data-preview-intrinsic` whose box is its natural height (a markdown body,
 *     a table, or with `="code"` the `<code>` of a code view), measured inside
 *     its nearest `data-preview-scroller`; or a preview frame that reported its
 *     intrinsic document height (`utils/previewSize.ts`);
 *   - `null` — the content is ready and cannot say (an image, a directory tree,
 *     a live page, a notebook, an error card): the host falls back to half;
 *   - `undefined` — not ready yet (the loading placeholder, a frame that has not
 *     reported). The host keeps waiting; reporting null here would size a fresh
 *     sheet to half and then to its content, the two-step jump this exists to end.
 *
 * Independent of the sheet's height by construction — every term is fixed chrome
 * or a box sized by the content and the panel's WIDTH — so the host resizing the
 * sheet to this number cannot change the number.
 */
export function measurePreviewContentHeight(
  panel: HTMLElement,
  body: HTMLElement,
  frameReport: { source: MessageEvent['source']; height: number } | null
): number | null | undefined {
  // During a switch the outgoing layer is still in the body for its exit; only
  // the current layer says anything about the content's height.
  const content = body.querySelector<HTMLElement>('[data-preview-layer="current"]') ?? body;
  if (content.querySelector('[data-preview-loading]')) return undefined;
  // A directory tree nests a file preview beside its rail; that preview's height
  // says nothing about the tree's.
  if (content.querySelector('[data-preview-opaque]')) return null;
  const panelRect = panel.getBoundingClientRect();
  const bodyRect = body.getBoundingClientRect();
  const chrome = panelRect.height - bodyRect.height;
  const frame = content.querySelector<HTMLIFrameElement>(PREVIEW_FRAME_SELECTOR);
  if (frame) {
    if (!frameReport || !frame.contentWindow || frameReport.source !== frame.contentWindow) {
      return undefined;
    }
    // Panning the enlarged document must not change the sheet's intrinsic height.
    const viewport = frame.closest('.br-preview-zoom') ?? frame;
    const height =
      chrome + (viewport.getBoundingClientRect().top - bodyRect.top) + frameReport.height;
    return Number.isFinite(height) && height > 0 ? Math.ceil(height) : null;
  }
  const marked = content.querySelector<HTMLElement>('[data-preview-intrinsic]');
  if (!marked) return null;
  // `="code"`: the highlighter's block is `min-height: 100%` of the scroller, so
  // ITS height follows the sheet and would only ever ratchet up. The `<code>`
  // inside it is sized by the text alone.
  const target =
    marked.getAttribute('data-preview-intrinsic') === 'code'
      ? marked.querySelector<HTMLElement>('code')
      : marked;
  if (!target) return null;
  const scroller = marked.closest<HTMLElement>('[data-preview-scroller]') ?? content;
  let below = 0;
  for (let el = target.parentElement; el && el !== scroller; el = el.parentElement) {
    const cs = getComputedStyle(el);
    below +=
      (Number.parseFloat(cs.paddingBottom) || 0) + (Number.parseFloat(cs.borderBottomWidth) || 0);
  }
  const scrollerRect = scroller.getBoundingClientRect();
  const style = getComputedStyle(scroller);
  const horizontalScrollbar = Math.max(
    0,
    scroller.offsetHeight -
      scroller.clientHeight -
      (Number.parseFloat(style.borderTopWidth) || 0) -
      (Number.parseFloat(style.borderBottomWidth) || 0)
  );
  const contentBottom =
    target.getBoundingClientRect().bottom -
    scrollerRect.top +
    scroller.scrollTop +
    below +
    (Number.parseFloat(style.paddingBottom) || 0) +
    horizontalScrollbar;
  const height = chrome + (scrollerRect.top - bodyRect.top) + contentBottom;
  return Number.isFinite(height) && height > 0 ? Math.ceil(height) : null;
}

// Tell the host how tall this panel's content needs it to be. Measured on
// CONTENT change only — the content's DOM changing (a file finishing loading, a
// tab switch), its intrinsic box resizing (a re-wrap at a new width), a frame
// reporting its document height, or the layout changing the panel's chrome —
// never on the panel's own box resizing, which is the sheet the answer sizes.
// One rAF coalesces a burst; nothing runs per frame at rest.
export function useContentHeight(
  panelRef: RefObject<HTMLElement | null>,
  bodyRef: RefObject<HTMLDivElement | null>,
  layout: PreviewPanelMode,
  hasPanel: boolean,
  onContentHeightChange: ((height: number | null) => void) | undefined
) {
  const frameReportRef = useRef<{ source: MessageEvent['source']; height: number } | null>(null);
  useEffect(() => {
    const panel = panelRef.current;
    const body = bodyRef.current;
    if (!onContentHeightChange || !panel || !body) return;
    let frame = 0;
    let last: number | null | undefined;
    const observed = new Set<Element>();
    const resizeObserver =
      typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => schedule());
    const observeIntrinsic = () => {
      const content = body.querySelector('[data-preview-layer="current"]') ?? body;
      const marked = content.querySelector('[data-preview-intrinsic]');
      const element =
        marked?.getAttribute('data-preview-intrinsic') === 'code'
          ? marked.querySelector('code')
          : marked;
      if (element && !observed.has(element)) {
        observed.add(element);
        resizeObserver?.observe(element);
      }
    };
    const measure = () => {
      frame = 0;
      observeIntrinsic();
      const next = measurePreviewContentHeight(panel, body, frameReportRef.current);
      if (next === undefined || next === last) return;
      last = next;
      onContentHeightChange(next);
    };
    function schedule() {
      if (!frame) frame = window.requestAnimationFrame(measure);
    }
    const mutationObserver =
      typeof MutationObserver === 'undefined' ? null : new MutationObserver(schedule);
    mutationObserver?.observe(body, { childList: true, subtree: true });
    const handleMessage = (event: MessageEvent) => {
      const data = event.data as { type?: unknown; height?: unknown } | undefined;
      if (!data || data.type !== PREVIEW_SIZE_MESSAGE_TYPE) return;
      const height = Number(data.height);
      if (!Number.isFinite(height) || height <= 0) return;
      // Only a frame inside THIS panel; a second panel's figure is not ours.
      const frames = body.querySelectorAll('iframe');
      if (![...frames].some((candidate) => candidate.contentWindow === event.source)) return;
      frameReportRef.current = { source: event.source, height };
      schedule();
    };
    window.addEventListener('message', handleMessage);
    schedule();
    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      window.removeEventListener('message', handleMessage);
    };
  }, [layout, onContentHeightChange, hasPanel, panelRef, bodyRef]);
}
