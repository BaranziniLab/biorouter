import { useEffect, useLayoutEffect, useRef, useState, type ReactElement } from 'react';
import { openInBrowser } from '../../../utils/openInBrowser';
import { ExternalLink, Globe } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { PREVIEW_COPY } from '../copy';
import { PreviewSkeleton } from '../panel/panelControls';
import { panelStore } from '../panel/panelStore';
import type { PanelEntry, PanelKey } from '../panel/panelTypes';
import { coverPage, showPageIn } from './pageCover';
import { pageHost, pageIdFor } from './pageHost';
import { useManagedApp, usePageNow, webPlaceKind } from './useWebPage';
import './web.css';

/** Whether something around the slot is being moved, so it is not yet where it will be. */
function isSliding(slot: HTMLElement): boolean {
  return (
    document.getAnimations?.().some((animation) => {
      const target = (animation.effect as { target?: Element | null } | null)?.target;
      return (
        animation.playState === 'running' &&
        target?.contains(slot) === true &&
        animation.effect?.getComputedTiming().endTime !== Infinity
      );
    }) ?? false
  );
}

/**
 * A website or an application in the panel's body (panel.md 13). **It renders no page content**:
 * the page is a native view main owns, painted above every part of this window, so what is here is
 * the box it is painted over, and the still picture that stands in for it while a menu, a dialog or
 * a selected area needs the place (pageCover.ts). The slot is never inside a scroller: a native
 * view cannot clip to one, and the page scrolls itself.
 *
 * Mounting attaches to the page main holds, or loads it; leaving only hides it, so a tab keeps its
 * page, its history and its place while another is shown (pageHost.ts).
 */
export function WebPageView({
  panelKey,
  tabId,
  entry,
  isResizing,
}: {
  panelKey: PanelKey;
  tabId: string;
  entry: PanelEntry;
  isResizing: boolean;
}): ReactElement {
  const viewId = pageIdFor(entry);
  const url = entry.place.kind === 'web' ? entry.place.url : null;
  const managed = useManagedApp(url);
  const kind = webPlaceKind(entry, usePageNow(viewId), managed);

  // Only a web entry reaches here; an address main is still asked about shows the panel's paper.
  if (viewId === null || url === null || kind === null || managed === undefined) {
    return <PreviewSkeleton />;
  }
  if (kind === 'link') {
    return <OpenHere panelKey={panelKey} tabId={tabId} entry={entry} url={url} />;
  }
  return (
    <PageSlot
      key={viewId}
      panelKey={panelKey}
      entry={entry}
      viewId={viewId}
      url={url}
      managedOnly={managed}
      isResizing={isResizing}
    />
  );
}

function PageSlot({
  panelKey,
  entry,
  viewId,
  url,
  managedOnly,
  isResizing,
}: {
  panelKey: PanelKey;
  entry: PanelEntry;
  viewId: string;
  url: string;
  managedOnly: boolean;
  isResizing: boolean;
}) {
  const slotRef = useRef<HTMLDivElement | null>(null);
  const { state, working } = usePageNow(viewId);
  const bridge = window.electron?.embeddedBrowser;
  const [failed, setFailed] = useState(false);
  const agents = entry.place.kind === 'web' && entry.place.origin === 'agent';
  const { id: entryId } = entry;
  // A link's tab goes back to its link when that is clicked again. A page main made (the agent's, or
  // one a page opened) was opened for no link: it stays where it is.
  const openedAt =
    entry.place.kind === 'web' && entry.place.viewId === undefined ? entry.openedAt : undefined;
  const opened = useRef({ url, openedAt });
  opened.current = { url, openedAt };
  // Main holds the page, so it can be placed and shown.
  const [ready, setReady] = useState(false);

  useEffect(() => {
    pageHost.track({ viewId, key: panelKey, entryId, url, agent: agents || undefined });
  }, [agents, entryId, panelKey, url, viewId]);

  useEffect(() => {
    if (!bridge) return;
    let left = false;
    setFailed(false);
    void pageHost
      .show(viewId, { ...opened.current, managedOnly })
      .catch(() => null)
      .then((shown) => {
        if (left) return;
        if (shown) setReady(true);
        else setFailed(true);
      });
    return () => {
      left = true;
      setReady(false);
      pageHost.hide(viewId);
    };
  }, [bridge, managedOnly, viewId]);

  // A second click on the link this tab was opened for, while the tab is on screen.
  useEffect(() => {
    if (ready && openedAt !== undefined) pageHost.openAgain(viewId, { url, openedAt });
  }, [openedAt, ready, url, viewId]);

  // The page stays over the slot. A ResizeObserver alone is not enough: the slot can move without
  // changing size (a row above it goes, the window is resized, the chat beside it grows, the
  // panel's entrance slides its body in).
  useLayoutEffect(() => {
    const element = slotRef.current;
    if (!element || !bridge || !ready) return;
    let frame = 0;
    let said = '';
    const place = () => {
      const box = element.getBoundingClientRect();
      const bounds = { x: box.left, y: box.top, width: box.width, height: box.height };
      const now = JSON.stringify(bounds);
      if (now === said) return;
      said = now;
      void bridge.setBounds(viewId, bounds);
    };
    const shown = showPageIn({ viewId, element, place });
    const follow = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        place();
        shown.moved();
        if (isSliding(element)) follow();
      });
    };
    follow();
    const sizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(follow);
    sizes?.observe(element);
    window.addEventListener('resize', follow);
    // Capture phase: a scroll anywhere above moves the slot.
    window.addEventListener('scroll', follow, true);
    return () => {
      cancelAnimationFrame(frame);
      sizes?.disconnect();
      window.removeEventListener('resize', follow);
      window.removeEventListener('scroll', follow, true);
      shown.release();
    };
  }, [bridge, ready, viewId]);

  useLayoutEffect(() => (isResizing ? coverPage('resize') : undefined), [isResizing]);

  if (!bridge || failed) {
    return (
      <div className="br-preview-state" data-preview-native="">
        <p className="br-preview-state__line text-body text-text-muted">
          {PREVIEW_COPY.pageUnavailable}
        </p>
        <Button type="button" variant="secondary" size="sm" onClick={() => void openInBrowser(url)}>
          {PREVIEW_COPY.openInBrowserShort}
        </Button>
      </div>
    );
  }

  return (
    // `data-preview-native`: a native view cannot move with the DOM, so the panel's switch fades
    // this layer and never slides it (preview-panel.css).
    <div className="br-page" data-preview-native="">
      <div
        ref={slotRef}
        data-testid="embedded-browser-slot"
        className="br-page-slot"
        role="group"
        aria-label={state?.title || entry.title || url}
        data-agent-active={working ? '' : undefined}
      />
    </div>
  );
}

/** A link nobody opened: the two ways to open it. Its address is in the bar, and nothing is loaded. */
function OpenHere({
  panelKey,
  tabId,
  entry,
  url,
}: {
  panelKey: PanelKey;
  tabId: string;
  entry: PanelEntry;
  url: string;
}) {
  return (
    <div data-testid="artifact-external-page" className="br-preview-state">
      <div className="flex flex-wrap items-center justify-center gap-2">
        <Button
          type="button"
          variant="secondary"
          size="sm"
          data-testid="artifact-open-here"
          onClick={() => {
            if (entry.place.kind !== 'web') return;
            panelStore.navigate(panelKey, tabId, { ...entry.place, origin: 'person' }, entry.title);
          }}
        >
          <Globe className="h-4 w-4" aria-hidden="true" />
          {PREVIEW_COPY.openHere}
        </Button>
        <Button type="button" variant="ghost" size="sm" onClick={() => void openInBrowser(url)}>
          <ExternalLink className="h-4 w-4" aria-hidden="true" />
          {PREVIEW_COPY.openInBrowser}
        </Button>
      </div>
    </div>
  );
}
