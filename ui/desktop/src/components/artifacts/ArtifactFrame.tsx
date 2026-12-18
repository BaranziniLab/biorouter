import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type Ref,
  type SyntheticEvent,
} from 'react';
import { cn } from '../../utils';
import type { PreviewScrollPosition } from '../../utils/previewSize';
import {
  buildFrameDocument,
  markFrameLoaded,
  prepareFrameHtml,
  preparedFrameHtml,
  useFrameLook,
} from './frameDocument';
import {
  figureDo,
  figureFile,
  registerFrame,
  type ArtifactRenderError,
  type FigureAction,
  type FigureFileKind,
  type FigureState,
  type FrameHandlers,
  type ReportCut,
} from './frameMessages';
import type { QuickLook } from './quickLooks';
import { markRenderedHtmlLoaded, registerRenderedHtmlFrame } from './renderedHtmlReview';

export interface ArtifactFrameHandle {
  /** The iframe, or null before it mounts. */
  readonly frame: HTMLIFrameElement | null;
  figureDo(what: FigureAction): void;
  figureFile(kind: FigureFileKind): Promise<string | null>;
}

export interface ArtifactFrameProps {
  /** Keys the prepared document cache (artifactIdentity.ts). */
  artifactKey: string;
  /** The frame's accessible name. */
  title: string;
  html: string;
  /** Already through `prepareArtifactHtml` (the panel's loader did it). Never twice. */
  prepared?: boolean;
  /** Markup a document brought with it (`inertHtml.ts`): no script runs in it but Biorouter's own. */
  inert?: boolean;
  place: 'chat' | 'panel';
  /** The host shows a trusted title, so the document's own is hidden. */
  hideTitle: boolean;
  /** The surface's summary, read after the name. */
  description?: string;
  /**
   * A local .html file: its edits mark the tab unsaved, and with a path and a
   * revision it answers the agent's rendered review.
   */
  review?: { path?: string; revision?: string };
  /** The panel is being dragged: the frame must not take the pointer. */
  isResizing?: boolean;
  /** The quick looks a person chose for this figure (`__BR_VIZ_HOST_LOOK__`). */
  quickLook?: readonly QuickLook[];
  onHeight?: (px: number) => void;
  onError?: (error: ArtifactRenderError) => void;
  onDirty?: () => void;
  /** Passed for a current figure in a live chat; anywhere else drafts are dropped. */
  onDraft?: (text: string) => void;
  onFigureState?: (state: FigureState) => void;
  /** Chat only: where a report may be cut. */
  onCuts?: (cuts: ReportCut[]) => void;
  /** Panel only: where the document starts, restored by the frame's own script. */
  initialScroll?: PreviewScrollPosition;
  /** Panel only. */
  onScroll?: (at: PreviewScrollPosition) => void;
  /** The iframe element itself, for listeners that predate this component. */
  frameRef?: Ref<HTMLIFrameElement>;
  ref?: Ref<ArtifactFrameHandle>;
  className?: string;
}

function assignRef<T>(ref: Ref<T> | undefined, value: T | null) {
  if (typeof ref === 'function') ref(value);
  else if (ref) (ref as { current: T | null }).current = value;
}

/**
 * The only component that writes an artifact iframe (artifacts.md 1).
 *
 * The element is always the same: a `srcdoc` document named
 * `biorouter-artifact-preview` (main.ts watches that name), sandboxed to
 * scripts and downloads only, never `src`, `allow`, same origin, popups or
 * forms. Its document comes from `buildFrameDocument`, its messages go through
 * `frameMessages.ts`, and a figure's or report's frame has its document's
 * `color-scheme`, so a transparent one shows the ground behind it rather than an
 * opaque canvas. Chromium reads the scheme of an element once for its document: a
 * frame turned from light to dark paints an opaque canvas, so each mode has a
 * frame of its own.
 *
 * A change of theme, family or Text size builds a new document; the caller's box
 * keeps its height until the new one reports.
 */
export function ArtifactFrame({
  artifactKey,
  title,
  html,
  prepared = false,
  inert = false,
  place,
  hideTitle,
  description,
  review,
  isResizing = false,
  quickLook,
  onHeight,
  onError,
  onDirty,
  onDraft,
  onFigureState,
  onCuts,
  initialScroll,
  onScroll,
  frameRef,
  ref,
  className,
}: ArtifactFrameProps) {
  const look = useFrameLook();
  const frameElement = useRef<HTMLIFrameElement | null>(null);

  // Step 1 of the build: offline substitution, unless the caller did it.
  const [preparedHtml, setPreparedHtml] = useState<{
    key: string;
    source: string;
    out: string;
  } | null>(null);
  // Looked up once: the shared list keeps only the newest few, and a frame that is drawn must not
  // lose its document because other figures were.
  const cached = useMemo(() => preparedFrameHtml(artifactKey, html), [artifactKey, html]);
  const ready = prepared
    ? html
    : preparedHtml && preparedHtml.key === artifactKey && preparedHtml.source === html
      ? preparedHtml.out
      : (cached ?? null);
  useEffect(() => {
    if (prepared || cached !== undefined) return;
    let current = true;
    void prepareFrameHtml(artifactKey, html).then((out) => {
      if (current) setPreparedHtml({ key: artifactKey, source: html, out });
    });
    return () => {
      current = false;
    };
  }, [artifactKey, html, prepared, cached]);

  // Read when a document is built, never a reason to build one. A change of theme
  // or Text size rebuilds this artifact without the caller rendering, so where
  // the frame last was wins over where the caller said to start.
  const initialScrollRef = useRef(initialScroll);
  initialScrollRef.current = initialScroll;
  const lastScroll = useRef<{ key: string; at: PreviewScrollPosition } | null>(null);
  const quickKey = (quickLook ?? []).join(' ');
  const ask = place === 'chat' && Boolean(onDraft);
  const reviewPath = review?.path;
  const reviewRevision = review?.revision;
  const tracksReview = review !== undefined;
  const built = useMemo(() => {
    if (ready === null) return null;
    return buildFrameDocument({
      html: ready,
      host: {
        ...look,
        place,
        ask,
        hideTitle,
        quick: quickKey ? (quickKey.split(' ') as QuickLook[]) : undefined,
      },
      review: tracksReview ? { path: reviewPath, revision: reviewRevision } : undefined,
      inert,
      scroll:
        place === 'panel'
          ? {
              initial:
                lastScroll.current?.key === artifactKey
                  ? lastScroll.current.at
                  : initialScrollRef.current,
            }
          : undefined,
    });
  }, [
    artifactKey,
    ready,
    look,
    inert,
    place,
    ask,
    hideTitle,
    quickKey,
    tracksReview,
    reviewPath,
    reviewRevision,
  ]);

  // The latest handlers, read when a message arrives, so a new callback never
  // re-registers the frame.
  const handlers = useRef<FrameHandlers>({ place, review: tracksReview, title });
  handlers.current = {
    place,
    review: tracksReview,
    title,
    onHeight,
    onError,
    onDirty,
    onDraft: place === 'chat' ? onDraft : undefined,
    onFigureState,
    onCuts,
    onScroll:
      place === 'panel'
        ? (at) => {
            lastScroll.current = { key: artifactKey, at };
            onScroll?.(at);
          }
        : undefined,
  };
  // Every field is read when a message arrives, so the registry always sees
  // the handlers of the latest render.
  const relay = useMemo<FrameHandlers>(
    () => ({
      get place() {
        return handlers.current.place;
      },
      get review() {
        return handlers.current.review;
      },
      get title() {
        return handlers.current.title;
      },
      get onHeight() {
        return handlers.current.onHeight;
      },
      get onError() {
        return handlers.current.onError;
      },
      get onDirty() {
        return handlers.current.onDirty;
      },
      get onDraft() {
        return handlers.current.onDraft;
      },
      get onFigureState() {
        return handlers.current.onFigureState;
      },
      get onCuts() {
        return handlers.current.onCuts;
      },
      get onScroll() {
        return handlers.current.onScroll;
      },
    }),
    []
  );

  // The window the frame is registered under, and the way to forget it. The
  // registration outlives a load and a rebuild, so what the frame may still say
  // (a second between drafts, one report of an error) is not reset by either.
  const known = useRef<{ view: Window | null; forget: () => void } | null>(null);
  const register = useCallback(
    (frame: HTMLIFrameElement) => {
      if (known.current && known.current.view === frame.contentWindow) return;
      known.current?.forget();
      known.current = { view: frame.contentWindow, forget: registerFrame(frame, relay) };
    },
    [relay]
  );
  // React calls the ref with null and then the same element when the callback
  // changes, so a frame is forgotten only here, when it is really gone.
  useEffect(
    () => () => {
      known.current?.forget();
      known.current = null;
    },
    []
  );

  const documentId = built?.documentId;
  const setFrame = useCallback(
    (frame: HTMLIFrameElement | null) => {
      frameElement.current = frame;
      assignRef(frameRef, frame);
      if (!frame) return;
      register(frame);
      if (documentId && reviewPath && reviewRevision) {
        registerRenderedHtmlFrame(frame, reviewPath, reviewRevision, documentId);
      }
    },
    [documentId, frameRef, register, reviewPath, reviewRevision]
  );

  useImperativeHandle(
    ref,
    () => ({
      get frame() {
        return frameElement.current;
      },
      figureDo: (what) => {
        if (frameElement.current) figureDo(frameElement.current, what);
      },
      figureFile: (kind) =>
        frameElement.current ? figureFile(frameElement.current, kind) : Promise.resolve(null),
    }),
    []
  );

  const onLoad = useCallback(
    (event: SyntheticEvent<HTMLIFrameElement>) => {
      const frame = event.currentTarget;
      // The window can be new after a load; the registry follows it.
      register(frame);
      markRenderedHtmlLoaded(frame);
      markFrameLoaded(event);
    },
    [register]
  );

  // StrictMode runs the effects above twice; the second run registers again.
  useLayoutEffect(() => {
    if (frameElement.current) register(frameElement.current);
  });

  if (!built) return null;

  return (
    <iframe
      name="biorouter-artifact-preview"
      key={`${built.frameKey ?? 'frame'}:${built.mode}`}
      ref={setFrame}
      aria-label={title}
      aria-description={description}
      data-preview-gesture={built.gesture}
      data-place={place}
      srcDoc={built.srcDoc}
      // Keep the HTML isolated from the renderer and its preload: no
      // `allow-same-origin`, and no `allow-popups`, with which a document could
      // window.open() a `data:` URL that becomes a real window.
      sandbox="allow-scripts allow-downloads"
      scrolling={place === 'chat' ? 'no' : undefined}
      // Held transparent until its document has painted, then faded in
      // (preview-panel.css), so a page never flashes before it is drawn.
      data-loaded="false"
      onLoad={onLoad}
      // Only for a document the host themes: another page picks its own scheme, and
      // a frame that matched a dark one would show the white behind its white text.
      style={built.runtime === 'none' ? undefined : { colorScheme: built.mode }}
      className={cn(
        'br-preview-frame',
        place === 'panel' && 'h-full w-full',
        // A page with no runtime keeps a white ground: an agent's page with no
        // background must still read as a page in dark mode. A figure or report
        // is transparent and stands on the ground behind it.
        built.runtime === 'none' && 'bg-white',
        isResizing && 'pointer-events-none',
        className
      )}
    />
  );
}
