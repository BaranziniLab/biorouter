import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react';
import { toastError } from '../../../toasts';
import { sendArtifactAnnotation } from '../../../utils/annotationChannel';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '../../ui/dropdown-menu';
import AnnotationOverlay, { type SelectedRegion } from '../AnnotationOverlay';
import { annotateBrowserReason } from '../captureOnBrowser';
import { nextPaint } from '../copyArtifact';
import { shownRevision } from '../viewers/viewerEntry';
import { coverPage, whenPageCovered } from '../web/pageCover';
import { pageIdFor } from '../web/pageHost';
import type { PanelEntry, PanelTab } from './panelTypes';

/** What the area's menu says. Its words are the selection menu's (panel.md 22). */
export const AREA_COPY = {
  ask: 'Ask about it',
  copy: 'Copy',
  couldNotCopy: 'Could not copy this area',
  couldNotTake: 'Could not take a picture of this area',
  tryAgain: 'Try again.',
} as const;

type Phase =
  | { step: 'idle' }
  /** On a website, while its picture is being taken. */
  | { step: 'covering' }
  | { step: 'picking' }
  | { step: 'chosen'; region: SelectedRegion }
  /** The rectangle and the menu are out of the way, and the picture is being taken. */
  | { step: 'taking'; region: SelectedRegion };

const IDLE: Phase = { step: 'idle' };

/** What an area of a website is a picture of: the still that covers the page. */
interface PageStill {
  url: string;
  title: string;
  sourceRevision: string;
}

export interface AreaSelection {
  /** An area is being selected: the bar's button is pressed, and an update waits. */
  active: boolean;
  /** Why it cannot work here (`biorouter serve`); the button is disabled with it. */
  unavailable: string | null;
  toggle(): void;
  /** Draw it in the panel's body, above its content. */
  overlay: ReactNode;
}

type AreaProps = {
  tab: PanelTab | null;
  bodyRef: RefObject<HTMLElement | null>;
  sessionId?: string;
};

interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** What two boxes share, in whole pixels: a size rounded outwards is refused by the main process. */
function shared(a: Box, b: Box): Box {
  const x = Math.ceil(Math.max(a.x, b.x));
  const y = Math.ceil(Math.max(a.y, b.y));
  return {
    x,
    y,
    width: Math.max(0, Math.floor(Math.min(a.x + a.width, b.x + b.width)) - x),
    height: Math.max(0, Math.floor(Math.min(a.y + a.height, b.y + b.height)) - y),
  };
}

/**
 * The rectangle in the window's own coordinates, for `captureRegion` and `copyRegion`, with the
 * body's box as what it may not leave. Both stop at the window, which is all a capture reads.
 */
function windowRegion(body: DOMRect, region: SelectedRegion): Box & { containment: Box } {
  const containment = shared(
    { x: body.left, y: body.top, width: body.width, height: body.height },
    { x: 0, y: 0, width: window.innerWidth, height: window.innerHeight }
  );
  return {
    ...shared({ ...region, x: body.left + region.x, y: body.top + region.y }, containment),
    containment,
  };
}

/**
 * Select an area of what the tab shows (panel.md 22): drag a rectangle, then **Ask about it** or
 * **Copy** from the menu at it. Neither sends anything. Escape, or a second press of the button,
 * cancels. A website is painted above the app, so there the rectangle is drawn over a still of the
 * page, and the area names that still's own address.
 */
export function useAreaSelection({ tab, bodyRef, sessionId }: AreaProps): AreaSelection {
  const entry = tab ? (tab.entries[tab.index] ?? null) : null;
  const unavailable = annotateBrowserReason();
  const [phase, setPhase] = useState<Phase>(IDLE);
  const stillRef = useRef<PageStill | null>(null);
  const releaseRef = useRef<(() => void) | null>(null);
  /** One number per selection: what an answer that arrives late is compared with. */
  const runRef = useRef(0);

  const finish = useCallback(() => {
    runRef.current += 1;
    stillRef.current = null;
    releaseRef.current?.();
    releaseRef.current = null;
    setPhase(IDLE);
  }, []);

  // Another tab, another place in it, or no panel: the rectangle belonged to what was shown.
  const entryId = entry?.id ?? null;
  useLayoutEffect(() => finish, [entryId, finish]);

  const startOnPage = useCallback(
    async (viewId: string) => {
      const run = runRef.current;
      setPhase({ step: 'covering' });
      releaseRef.current = coverPage('area');
      const still = await whenPageCovered(viewId);
      if (run !== runRef.current) return;
      if (!still) {
        finish();
        toastError({ title: AREA_COPY.couldNotTake, msg: AREA_COPY.tryAgain });
        return;
      }
      stillRef.current = still;
      setPhase({ step: 'picking' });
    },
    [finish]
  );

  const active = phase.step !== 'idle';
  const toggle = useCallback(() => {
    if (active) {
      finish();
      return;
    }
    if (unavailable !== null || !entry || entry.place.kind === 'start') return;
    runRef.current += 1;
    const viewId = pageIdFor(entry);
    if (viewId) void startOnPage(viewId);
    else setPhase({ step: 'picking' });
  }, [active, entry, finish, startOnPage, unavailable]);

  const take = useCallback(
    async (what: 'ask' | 'copy', region: SelectedRegion) => {
      const body = bodyRef.current;
      const run = runRef.current;
      if (!body || !entry) return finish();
      const bodyRect = body.getBoundingClientRect();
      const still = stillRef.current;
      setPhase({ step: 'taking', region });
      await nextPaint();
      if (run !== runRef.current) return;
      const rect = windowRegion(bodyRect, region);
      if (what === 'copy') {
        const copied = await Promise.resolve(window.electron?.copyRegion?.(rect)).catch(
          () => false
        );
        if (copied !== true) toastError({ title: AREA_COPY.couldNotCopy, msg: AREA_COPY.tryAgain });
        if (run === runRef.current) finish();
        return;
      }
      const shot = await Promise.resolve(
        window.electron?.captureRegion?.({ ...rect, label: 'annotation' })
      ).catch(() => null);
      if (run !== runRef.current) {
        if (shot) window.electron?.deleteTempFile(shot.path);
        return;
      }
      finish();
      if (!shot || !sessionId) {
        if (shot) window.electron?.deleteTempFile(shot.path);
        else toastError({ title: AREA_COPY.couldNotTake, msg: AREA_COPY.tryAgain });
        return;
      }
      sendArtifactAnnotation({
        sessionId,
        imagePath: shot.path,
        ...sourceOf(entry, still),
        region: {
          ...region,
          surfaceWidth: bodyRect.width,
          surfaceHeight: bodyRect.height,
        },
        width: region.width,
        height: region.height,
      });
    },
    [bodyRef, entry, finish, sessionId]
  );

  const picking = useCallback(() => setPhase({ step: 'picking' }), []);
  const choose = useCallback((region: SelectedRegion) => setPhase({ step: 'chosen', region }), []);
  // Choosing an item closes the menu too, and by then the picture is being taken.
  const dismiss = useCallback(
    () => setPhase((now) => (now.step === 'chosen' ? { step: 'picking' } : now)),
    []
  );

  const region = phase.step === 'chosen' || phase.step === 'taking' ? phase.region : null;
  const overlay =
    phase.step === 'idle' || phase.step === 'covering' ? null : (
      <>
        <AnnotationOverlay
          onSelect={choose}
          onCancel={finish}
          onStart={picking}
          chosen={region}
          hidden={phase.step === 'taking'}
        />
        {phase.step === 'chosen' && (
          <AreaMenu
            region={phase.region}
            onAsk={sessionId ? () => void take('ask', phase.region) : undefined}
            onCopy={() => void take('copy', phase.region)}
            onDismiss={dismiss}
          />
        )}
      </>
    );

  return { active, unavailable, toggle, overlay };
}

/** What the attachment says the area is a picture of. */
function sourceOf(entry: PanelEntry, still: PageStill | null) {
  const { place } = entry;
  if (place.kind === 'web') {
    return {
      sourceTitle: still?.title || entry.title || 'Preview',
      sourceLocator: still?.url ?? place.url,
      sourceRevision: still?.sourceRevision,
      sourceTrust: 'untrusted_external' as const,
    };
  }
  return {
    sourceTitle: entry.title || 'Preview',
    sourceLocator: place.kind === 'file' ? place.path : undefined,
    sourceRevision: place.kind === 'file' ? shownRevision(entry.id) : undefined,
    sourceTrust: 'local' as const,
  };
}

/** The two items, at the rectangle. Not modal, so a press beside it starts another rectangle. */
function AreaMenu({
  region,
  onAsk,
  onCopy,
  onDismiss,
}: {
  region: SelectedRegion;
  onAsk?: () => void;
  onCopy: () => void;
  onDismiss: () => void;
}) {
  return (
    <DropdownMenu open modal={false} onOpenChange={(open) => !open && onDismiss()}>
      <DropdownMenuTrigger asChild>
        <div
          aria-hidden="true"
          tabIndex={-1}
          className="pointer-events-none absolute"
          style={{ left: region.x, top: region.y, width: region.width, height: region.height }}
        />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" data-testid="area-menu">
        {onAsk && (
          <DropdownMenuItem action="ask" onSelect={onAsk}>
            {AREA_COPY.ask}
          </DropdownMenuItem>
        )}
        <DropdownMenuItem action="copy" onSelect={onCopy}>
          {AREA_COPY.copy}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
