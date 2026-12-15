import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, PointerEvent as ReactPointerEvent, RefObject } from 'react';
import {
  PREVIEW_MIN_WIDTH,
  PREVIEW_PREFERRED_CHAT_WIDTH,
  previewChatFloor,
  previewPanelMode,
  previewSideWidth,
  previewStackDrag,
  previewStackHeight,
  type PreviewPanelMode,
} from '../Layout/yieldLadder';
import type { ArtifactSource } from './artifactTypes';
import { activeTabOf, currentEntry } from './panel/panelHistory';
import { panelStore } from './panel/panelStore';
import type { PanelKey } from './panel/panelTypes';
import { artifactFromPlace } from './panel/placeFromArtifact';
import { openSourceInPanel, usePanel } from './panel/usePanel';

/**
 * The artifact side panel's geometry and open/close state, as one hook.
 *
 * WHY THIS IS A HOOK AND NOT INLINE IN A CHAT. The panel is the ONLY surface on
 * which a generated artifact is ever displayed — a `ui://` figure, an app
 * preview card, a file the agent wrote. Every surface that shows a transcript
 * therefore needs one: the live chat, the saved-session replay, and the shared
 * (read-only) session view. This state machine used to live inside `BaseChat`,
 * which is why the other two had no panel at all and fell back to rendering
 * figures inline in the message flow — a second renderer with its own CSP, its
 * own action channel and its own resize behaviour, silently diverging from this
 * one. One hook, three mounts, no second renderer.
 *
 * WHAT IS DELIBERATELY NOT HERE. Two behaviours are genuinely chat-only and stay
 * with the caller that has the state for them:
 *
 *   - **Auto-open.** Springing the panel on the newest artifact belongs to a
 *     LIVE turn. A saved transcript must open nothing until the reader clicks a
 *     card — `decideArtifactAutoOpen` in BaseChat encodes that rule and is not
 *     generalised here, because "never auto-open" needs no machinery.
 *   - **Auto-repair.** Feeding a render failure back to the agent needs a live
 *     conversation to feed it to. A read-only surface passes no `onRenderError`,
 *     and `ArtifactViewer` then never installs the listener at all.
 *
 * RUNG 2 OF THE YIELD LADDER (the geometry). Every decision is a pure function in
 * `Layout/yieldLadder.ts`; this hook only measures the split box and hands the
 * answers to CSS:
 *
 *   - the split box gets `data-preview-split`, `data-preview-layout` (side |
 *     stack), `data-preview-folded`, and the lengths `--preview-panel-width`,
 *     `--preview-stack-height` and `--preview-chat-floor`;
 *   - ONE authored grid in `main.css` places the header, the preview, the
 *     transcript and the composer by `data-preview-area`, so side ↔ stack is a
 *     template change on the same DOM nodes. Nothing is re-parented and no
 *     `<ArtifactViewer>` is re-keyed, which is what keeps a figure's frame from
 *     reloading at every crossing.
 */

// The floor is shared with the ladder rather than re-declared, so the number the
// rule reasons about and the number the panel clamps to cannot drift apart.
const ARTIFACT_PANEL_MIN_WIDTH = PREVIEW_MIN_WIDTH;
// The conversation's PREFERRED width beside the panel. The window still grows to
// seat a 360px panel beside it plus the composer gutter: unchanged by rung 2.
const ARTIFACT_PANEL_MIN_CHAT_WIDTH = PREVIEW_PREFERRED_CHAT_WIDTH;
const ARTIFACT_PANEL_AUTO_TUCK_WIDTH =
  ARTIFACT_PANEL_MIN_WIDTH + ARTIFACT_PANEL_MIN_CHAT_WIDTH + 48;
const ARTIFACT_PANEL_AUTO_EXPAND_PADDING = 24;
/**
 * How long a closing panel keeps its place in the grid: the body's exit
 * (`--dur-fast`, 125ms; `usePreviewMotion`). The panel leaves the grid, and
 * `onPresentedChange` fires with `presented: false`, when it has run.
 */
export const ARTIFACT_PANEL_EXIT_MS = 125;
/**
 * How long a freshly opened sheet waits, invisible and taking no room, for its
 * content to say how tall it is. Text answers in the same frame it renders; a
 * figure answers when its frame has laid out. A document that never answers
 * (a broken figure, a slow read) gets the default half after this.
 */
export const ARTIFACT_PANEL_MEASURE_TIMEOUT_MS = 600;

/** The split box a host spreads `splitPaneProps` onto. */
export const PREVIEW_SPLIT_ATTR = 'data-preview-split';
/**
 * Where an element sits in the rung-2 grid: `column` and `body` are flattened
 * (`display: contents`), `header`, `subheader`, `transcript` and `composer` are
 * placed. A replay marks its whole reading column `conversation`.
 */
export const PREVIEW_AREA_ATTR = 'data-preview-area';
/** The box whose height is the transcript, for measuring the conversation's chrome. */
export const PREVIEW_TRANSCRIPT_ATTR = 'data-preview-transcript';

export function getDefaultArtifactPanelWidth(containerWidth: number): number {
  return previewSideWidth({ paneWidth: containerWidth });
}

export function getArtifactPanelExpansionContentWidth(
  contentWidth: number,
  splitPaneWidth: number
): number | null {
  if (!Number.isFinite(contentWidth) || !Number.isFinite(splitPaneWidth)) return null;
  const deficit = ARTIFACT_PANEL_AUTO_TUCK_WIDTH - splitPaneWidth;
  if (deficit <= 0) return null;
  return Math.ceil(contentWidth + deficit + ARTIFACT_PANEL_AUTO_EXPAND_PADDING);
}

/**
 * The OS-window content width this surface needs to fit its artifact panel, or
 * null if it must not resize the window at all.
 *
 * Resizing the window is app-scoped, but the surfaces that host a panel are not.
 * When more than one is mounted (chat tabs and split panes do this), only the
 * focused one may resize — otherwise a background chat opening an artifact yanks
 * the window out from under the one the user is actually looking at. A saved
 * transcript never resizes: the reader opened a page, not a workspace.
 */
export function artifactPanelTargetContentWidth(opts: {
  isMobile: boolean;
  allowWindowResize: boolean;
  windowWidth: number;
  splitPaneWidth: number;
}): number | null {
  if (opts.isMobile) return null;
  if (!opts.allowWindowResize) return null;
  return getArtifactPanelExpansionContentWidth(opts.windowWidth, opts.splitPaneWidth) || null;
}

/** What rung 2 reads off the split box. */
export interface PreviewPaneGeometry {
  /** The split box's width — the pane, never the window. */
  paneWidth: number;
  /** The split box's height below its header band (H). */
  bodyHeight: number;
  /** Everything in the conversation that is not transcript (the composer bar), or null. */
  chrome: number | null;
}

const UNMEASURED: PreviewPaneGeometry = { paneWidth: 0, bodyHeight: 0, chrome: null };

/**
 * Read rung 2's inputs off a split box. Every term is independent of the sheet's
 * own height, so resizing the sheet to the answer cannot change the answer:
 *
 *   - H is the box's height less its header band (the chat header and a
 *     subagent's second header, or nothing in a replay);
 *   - the chrome is H less the row a stacked sheet occupies (the gap between the
 *     header band and the conversation's top) less the transcript's box — the
 *     composer bar in a chat, the page header in a replay. It is MEASURED, not a
 *     constant, so a composer holding a queued message or a long draft counts.
 */
export function measurePreviewPaneGeometry(split: HTMLElement): PreviewPaneGeometry {
  const splitTop = split.getBoundingClientRect().top;
  let headerBottom = 0;
  for (const band of split.querySelectorAll<HTMLElement>(
    `[${PREVIEW_AREA_ATTR}="header"], [${PREVIEW_AREA_ATTR}="subheader"]`
  )) {
    const rect = band.getBoundingClientRect();
    if (rect.height > 0) headerBottom = Math.max(headerBottom, rect.bottom - splitTop);
  }
  const bodyHeight = Math.max(0, Math.round(split.clientHeight - headerBottom));

  let chrome: number | null = null;
  const conversation = split.querySelector<HTMLElement>(
    `[${PREVIEW_AREA_ATTR}="transcript"], [${PREVIEW_AREA_ATTR}="conversation"]`
  );
  const transcript = split.querySelector<HTMLElement>(`[${PREVIEW_TRANSCRIPT_ATTR}]`);
  if (conversation && transcript) {
    const sheetRow = Math.max(
      0,
      conversation.getBoundingClientRect().top - splitTop - headerBottom
    );
    const value = bodyHeight - sheetRow - transcript.getBoundingClientRect().height;
    if (Number.isFinite(value) && value >= 0) chrome = Math.round(value);
  }
  return { paneWidth: Math.round(split.clientWidth), bodyHeight, chrome };
}

export interface UseArtifactPanelOptions {
  /** Whose panel it is (panel.md 2): the chat's, a new chat's tab's, or a replay's. */
  panelKey: PanelKey;
  /**
   * A mobile-width window. Callers pass `useIsMobile()`. It does NOT decide where
   * the panel goes — the pane's own width does, at every window width — it only
   * stops a phone-sized surface from trying to grow its window.
   */
  isMobile: boolean;
  /**
   * Grow the OS window to seat the panel when the pane is too narrow. Only the
   * focused chat may do this; read-only transcripts pass false.
   */
  allowWindowResize?: boolean;
  /**
   * Whether the host actually renders the panel it holds. A chat in a background
   * group keeps its panel but draws none, and its split box must then keep the
   * ordinary layout. Defaults to true.
   */
  enabled?: boolean;
  /**
   * Told when a panel is about to take its place in the grid, or to leave it,
   * because the person (or an agent's tab) opened or closed one. It is called
   * synchronously, immediately BEFORE the state update that changes the grid, so
   * the DOM still shows the previous layout: a FLIP can read its "first" rects
   * here and play after the commit, which React makes in the same task.
   *
   * Only an action reports. A chat switch, a panel restored after a reload,
   * switching tabs inside a panel that is already presented, a window or split
   * resize and a side ↔ stack crossing do not call it: those changes snap.
   */
  onPresentedChange?: (change: ArtifactPanelPresentedChange) => void;
}

/** What `onPresentedChange` reports. */
export interface ArtifactPanelPresentedChange {
  /** True when a panel is about to enter the grid, false when it is about to leave it. */
  presented: boolean;
  /** The layout the panel enters (or leaves) in. */
  layout: PreviewPanelMode;
  /** The side column's width the change adds or removes; 0 for a stacked sheet. */
  sideWidth: number;
  /**
   * The open asked the OS window to grow so the panel fits. The conversation
   * barely moves when the window grows under it, so a glide should skip.
   */
  windowGrowing: boolean;
}

/** Everything a host spreads onto `<ArtifactViewer>` so the mounts cannot drift. */
export interface ArtifactViewerHostProps {
  /** Whose tabs the panel draws; the panel reads and writes them in the store. */
  panelKey: PanelKey;
  isOpen: boolean;
  motionReady: boolean;
  isResizing: boolean;
  onClose: () => void;
  onResizeStart: ((event: ReactPointerEvent<HTMLDivElement>) => void) | undefined;
  layout: PreviewPanelMode;
  folded: boolean;
  onToggleFold: () => void;
  onUnfold: () => void;
  onContentHeightChange: (height: number | null) => void;
}

/** Spread onto the split box: rung 2's attributes and lengths, read by `main.css`. */
export interface PreviewSplitPaneProps {
  'data-preview-split': '';
  'data-preview-layout'?: PreviewPanelMode;
  'data-preview-folded'?: '';
  'data-preview-measuring'?: '';
  style?: CSSProperties;
}

export interface ArtifactPanelController {
  /**
   * Attach to the element that is the split container — the box the
   * conversation and the panel share. Rung 2 measures THIS, not the window: in
   * a split pane the two are decoupled.
   */
  splitPaneRef: RefObject<HTMLDivElement | null>;
  splitPaneProps: PreviewSplitPaneProps;
  /** The panel is open, or inside its 125ms exit: the host mounts the viewer on it. */
  presented: boolean;
  /** What the tab in front shows, as a source; null for an empty tab or a closed panel. */
  artifact: ArtifactSource | null;
  previewMode: PreviewPanelMode;
  /**
   * The side panel's resolved width (it follows a drag), or 0 when no panel is
   * rendered or it is stacked. What a neighbour in the same row (the summary
   * rail) subtracts from the pane to learn the room it has.
   */
  sideWidth: number;
  /**
   * Whether a stacked sheet is on screen right now. Read at the moment a
   * transcript's viewport resizes (`ScrollArea`'s `anchorBottomOnResize`), so it
   * is a function over a ref rather than a value captured at render.
   */
  isStacked: () => boolean;
  /** Opens a source from the chat in this panel (panel.md 3.5). */
  openArtifact: (artifact: ArtifactSource) => void;
  /** The header button and the shortcut: shows the tabs (one empty tab if none), or hides them. */
  togglePanel: () => void;
  closePanel: () => void;
  viewerProps: ArtifactViewerHostProps;
}

type StackDrag = { folded: boolean; height: number };

/** What the grid shows for a key: kept apart from the store so a close can play its exit. */
interface Shown {
  key: PanelKey;
  presented: boolean;
  isOpen: boolean;
}

export function useArtifactPanel(options: UseArtifactPanelOptions): ArtifactPanelController {
  const {
    panelKey,
    isMobile,
    allowWindowResize = false,
    enabled = true,
    onPresentedChange,
  } = options;
  // Read at call time, so a host may pass an inline function without re-creating
  // `openArtifact` and `closePanel` every render.
  const onPresentedChangeRef = useRef(onPresentedChange);
  onPresentedChangeRef.current = onPresentedChange;

  const panel = usePanel(panelKey);
  // First mount or another chat: what its panel is, at once, with no entrance.
  const [shown, setShown] = useState<Shown>(() => ({
    key: panelKey,
    presented: panel.open,
    isOpen: panel.open,
  }));
  let current = shown;
  if (shown.key !== panelKey) {
    current = { key: panelKey, presented: panel.open, isOpen: panel.open };
    setShown(current);
  }
  const presented = current.presented;
  const isOpen = current.isOpen;

  const [isResizing, setIsResizing] = useState(false);
  // A side width being dragged; the store takes it when the drag ends.
  const [dragWidth, setDragWidth] = useState<number | null>(null);
  // Rung 2's inputs, re-read from ResizeObserver callbacks that bail out on equal
  // values — so a splitter drag that does not change the answer re-renders nothing.
  const [geometry, setGeometry] = useState<PreviewPaneGeometry>(UNMEASURED);
  // How tall the sheet's content needs it to be (strip included), as the panel
  // measured it; null = the content cannot say.
  const [contentHeight, setContentHeight] = useState<number | null>(null);
  // A fresh sheet takes no room until its content has answered (see main.css).
  const [measuring, setMeasuring] = useState(false);
  const [stackDrag, setStackDrag] = useState<StackDrag | null>(null);

  // The width, ratio and fold are the chat's, in the store: they survive a close.
  const userWidth = dragWidth ?? panel.width;
  const stackRatio = panel.stackRatio;
  const folded = panel.folded;

  const presentedRef = useRef(presented);
  presentedRef.current = presented;
  const panelKeyRef = useRef(panelKey);
  panelKeyRef.current = panelKey;
  const splitPaneRef = useRef<HTMLDivElement>(null);
  const openRequestRef = useRef(0);
  const closeTimerRef = useRef<number | null>(null);
  const openFrameRef = useRef<number | null>(null);
  const measureTimerRef = useRef<number | null>(null);
  const resizeFrameRef = useRef<number | null>(null);
  const pendingSizeRef = useRef<(() => void) | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);

  const [previewMode, setPreviewMode] = useState<PreviewPanelMode>('side');
  const mounted = presented && enabled;
  const stackedRef = useRef(false);
  stackedRef.current = mounted && previewMode === 'stack';
  // What the grid holds right now, for `onPresentedChange` to report on close.
  const presentedLayoutRef = useRef<{ layout: PreviewPanelMode; sideWidth: number }>({
    layout: 'side',
    sideWidth: 0,
  });
  const enabledRef = useRef(enabled);
  enabledRef.current = enabled;

  useEffect(() => {
    return () => {
      openRequestRef.current += 1;
      if (closeTimerRef.current) window.clearTimeout(closeTimerRef.current);
      if (openFrameRef.current) window.cancelAnimationFrame(openFrameRef.current);
      if (measureTimerRef.current) window.clearTimeout(measureTimerRef.current);
      if (resizeFrameRef.current) window.cancelAnimationFrame(resizeFrameRef.current);
      resizeCleanupRef.current?.();
    };
  }, []);

  /**
   * WHILE THE WINDOW GROWS, rung 2 decides on the width the split box is growing
   * TO, not the width it has this frame. The panel opens in the same frame as the
   * request (spec 3.8, "Window grow"), so it must not be laid out as a stacked
   * sheet in the narrow window and then cross to the side a few frames later as
   * the OS animates the edge outwards. Cleared, and the box re-measured for real,
   * when the grow settles (the IPC resolves once the OS has resized the window).
   */
  const growingPaneRef = useRef<number | null>(null);

  /**
   * Ask the OS window to grow if the panel needs it, WITHOUT waiting for it.
   * Returns whether it asked. Awaiting it held the panel back for the whole OS
   * animation (343ms measured on macOS, where the resize is synchronous in the
   * main process) and the window grew with nothing in it.
   */
  const requestFit = useCallback(
    (onSettled: () => void): boolean => {
      const splitPaneWidth = splitPaneRef.current?.clientWidth ?? window.innerWidth;
      const targetWidth = artifactPanelTargetContentWidth({
        isMobile,
        allowWindowResize,
        windowWidth: window.innerWidth,
        splitPaneWidth,
      });
      if (!targetWidth || !window.electron.ensureWindowContentWidth) return false;
      const growingTo = splitPaneWidth + Math.max(0, targetWidth - window.innerWidth);
      growingPaneRef.current = growingTo;
      void window.electron
        .ensureWindowContentWidth(targetWidth)
        .catch(() => undefined)
        .then(() => {
          if (growingPaneRef.current === growingTo) growingPaneRef.current = null;
          onSettled();
        });
      return true;
    },
    [isMobile, allowWindowResize]
  );

  // The mode the last measurement settled on, so an action can name the layout
  // it is about to produce before React has committed it.
  const previewModeRef = useRef<PreviewPanelMode>('side');

  /** Re-read the split box. Same values → React bails out, so it is free at rest. */
  const measureGeometry = useCallback((): PreviewPaneGeometry | null => {
    const split = splitPaneRef.current;
    if (!split) return null;
    const measured = measurePreviewPaneGeometry(split);
    // Decide on the width the box is growing to while the window grows.
    const growingTo = growingPaneRef.current;
    const next =
      growingTo !== null && growingTo > measured.paneWidth
        ? { ...measured, paneWidth: growingTo }
        : measured;
    previewModeRef.current = previewPanelMode({
      paneWidth: next.paneWidth,
      previous: previewModeRef.current,
    });
    setPreviewMode((previous) => previewPanelMode({ paneWidth: next.paneWidth, previous }));
    setGeometry((previous) =>
      previous.paneWidth === next.paneWidth &&
      previous.bodyHeight === next.bodyHeight &&
      previous.chrome === next.chrome
        ? previous
        : next
    );
    return next;
  }, []);

  const stopMeasuring = useCallback(() => {
    if (measureTimerRef.current) {
      window.clearTimeout(measureTimerRef.current);
      measureTimerRef.current = null;
    }
    setMeasuring(false);
  }, []);

  // Another chat: whatever the last one was doing (an exit, a drag, a measuring
  // sheet) is not this one's. Nothing animates and nothing reports.
  const keySeenRef = useRef(panelKey);
  useLayoutEffect(() => {
    if (keySeenRef.current === panelKey) return;
    keySeenRef.current = panelKey;
    openRequestRef.current += 1;
    if (closeTimerRef.current) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (openFrameRef.current) {
      window.cancelAnimationFrame(openFrameRef.current);
      openFrameRef.current = null;
    }
    resizeCleanupRef.current?.();
    stopMeasuring();
    setIsResizing(false);
    setDragWidth(null);
    setContentHeight(null);
    setStackDrag(null);
  }, [panelKey, stopMeasuring]);

  /** The panel of a closed chat panel opens: the entrance, the window grow, the report. */
  const enter = useCallback(() => {
    openRequestRef.current += 1;
    if (closeTimerRef.current) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (openFrameRef.current) {
      window.cancelAnimationFrame(openFrameRef.current);
      openFrameRef.current = null;
    }
    const key = panelKeyRef.current;
    // A fresh open still unfolds; the width and the ratio are kept.
    if (panelStore.get(key).folded) panelStore.resize(key, { folded: false });
    setContentHeight(null);
    // In the same frame as the request: the window grows while the panel
    // enters, and the box is re-measured for real once the grow settles.
    const windowGrowing = requestFit(() => {
      if (presentedRef.current) measureGeometry();
    });
    // Prime rung 2 BEFORE the panel exists: the observer below only starts once
    // a panel is presented, so without this the first frame would paint the
    // panel in whichever shape the last one left behind.
    const measuredPane = measureGeometry();
    if (enabledRef.current) {
      const layout = previewModeRef.current;
      const sideWidth =
        layout === 'side'
          ? previewSideWidth({
              paneWidth: measuredPane?.paneWidth ?? 0,
              userWidth: panelStore.get(key).width,
            })
          : 0;
      onPresentedChangeRef.current?.({ presented: true, layout, sideWidth, windowGrowing });
    }
    setShown({ key, presented: true, isOpen: false });

    // A fresh sheet waits for its content's height before it takes any room,
    // so the conversation moves once — to the right height — instead of to half
    // and then to the content (the flash a prototype measured at 33ms → 101ms).
    setMeasuring(true);
    if (measureTimerRef.current) window.clearTimeout(measureTimerRef.current);
    measureTimerRef.current = window.setTimeout(() => {
      measureTimerRef.current = null;
      setMeasuring(false);
    }, ARTIFACT_PANEL_MEASURE_TIMEOUT_MS);

    openFrameRef.current = window.requestAnimationFrame(() => {
      openFrameRef.current = null;
      setShown((value) => (value.key === key ? { ...value, isOpen: true } : value));
    });
  }, [measureGeometry, requestFit]);

  /** The panel closes: its exit plays, then it leaves the grid. The tabs stay in the store. */
  const exit = useCallback(() => {
    openRequestRef.current += 1;
    if (openFrameRef.current) {
      window.cancelAnimationFrame(openFrameRef.current);
      openFrameRef.current = null;
    }
    resizeCleanupRef.current?.();
    setIsResizing(false);
    const key = panelKeyRef.current;
    setShown((value) => (value.key === key ? { ...value, isOpen: false } : value));
    if (closeTimerRef.current) window.clearTimeout(closeTimerRef.current);
    closeTimerRef.current = window.setTimeout(() => {
      closeTimerRef.current = null;
      if (presentedRef.current && enabledRef.current) {
        onPresentedChangeRef.current?.({
          presented: false,
          ...presentedLayoutRef.current,
          windowGrowing: false,
        });
      }
      setShown((value) => (value.key === key ? { ...value, presented: false } : value));
      setIsResizing(false);
      setStackDrag(null);
      stopMeasuring();
    }, ARTIFACT_PANEL_EXIT_MS);
  }, [stopMeasuring]);

  // The store says open or closed; the grid follows with its motion. The store
  // may change from anywhere: this host's button, the shortcut, the agent's tab.
  useLayoutEffect(() => {
    if (shown.key !== panelKey) return;
    if (panel.open && !shown.presented) enter();
    else if (panel.open && !shown.isOpen && closeTimerRef.current !== null) {
      // Opened again inside the exit: it stays.
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
      setShown((value) => ({ ...value, isOpen: true }));
    } else if (!panel.open && shown.presented && closeTimerRef.current === null) exit();
  }, [enter, exit, panel.open, panelKey, shown]);

  const openArtifact = useCallback((artifact: ArtifactSource) => {
    openSourceInPanel(panelKeyRef.current, artifact);
  }, []);

  const closePanel = useCallback(() => panelStore.closePanel(panelKeyRef.current), []);

  const togglePanel = useCallback(() => {
    const key = panelKeyRef.current;
    if (panelStore.get(key).open) panelStore.closePanel(key);
    else panelStore.openPanel(key);
  }, []);

  const handleContentHeightChange = useCallback(
    (height: number | null) => {
      setContentHeight((previous) => (previous === height ? previous : height));
      stopMeasuring();
    },
    [stopMeasuring]
  );

  const toggleFold = useCallback(() => {
    const key = panelKeyRef.current;
    panelStore.resize(key, { folded: !panelStore.get(key).folded });
  }, []);
  const unfold = useCallback(() => panelStore.resize(panelKeyRef.current, { folded: false }), []);

  useEffect(() => {
    const splitPane = splitPaneRef.current;
    if (!splitPane || !presented) return;

    measureGeometry();

    if (typeof ResizeObserver === 'undefined') {
      window.addEventListener('resize', measureGeometry);
      return () => window.removeEventListener('resize', measureGeometry);
    }

    // No feedback loop: this observes the split box, which is sized by the layout
    // above it, and rung 2 only ever moves the panel INSIDE that box. Neither
    // shape can change the observed box. The return buffer prevents repeated
    // flips during a window-edge drag. The header bands are watched
    // because a subagent's second header loading in moves H without resizing the
    // box; the composer because its growth is the conversation's chrome.
    const resizeObserver = new ResizeObserver(measureGeometry);
    resizeObserver.observe(splitPane);
    for (const element of splitPane.querySelectorAll(
      `[${PREVIEW_AREA_ATTR}="header"], [${PREVIEW_AREA_ATTR}="subheader"], [${PREVIEW_AREA_ATTR}="composer"]`
    )) {
      resizeObserver.observe(element);
    }
    return () => resizeObserver.disconnect();
  }, [measureGeometry, presented]);

  const { paneWidth, bodyHeight, chrome } = geometry;
  const chatFloor = previewChatFloor(chrome);
  const resolvedWidth = previewSideWidth({ paneWidth, userWidth });
  const settledStackHeight = previewStackHeight({
    bodyHeight,
    chatFloor,
    ratio: stackRatio,
    contentHeight,
    folded,
  });
  const stackHeight = stackDrag ? stackDrag.height : measuring ? 0 : settledStackHeight;
  // The height a still-measuring sheet is laid out at while it takes no room: the
  // undragged default, so a figure's frame has a real viewport to lay out in.
  const provisionalStackHeight = previewStackHeight({ bodyHeight, chatFloor });

  const handleResizeStart = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      // One gesture, two axes: a side column drags its left edge, a stacked sheet
      // its bottom edge. Both clamp through the ladder's own functions, so a drag
      // can never reach a size the automatic sizing would refuse.
      const axis = previewMode === 'stack' ? 'y' : 'x';

      event.preventDefault();
      event.stopPropagation();

      resizeCleanupRef.current?.();

      const key = panelKeyRef.current;
      const startX = event.clientX;
      const startY = event.clientY;
      const startWidth = resolvedWidth;
      const startStackHeight = settledStackHeight;
      const split = splitPaneRef.current;
      const startGeometry = split ? measurePreviewPaneGeometry(split) : geometry;
      const startFloor = previewChatFloor(startGeometry.chrome);
      const previousCursor = document.body.style.cursor;
      const previousUserSelect = document.body.style.userSelect;
      const resizeHandle = event.currentTarget;
      const pointerId = event.pointerId;
      let finished = false;
      let latestDrag: ReturnType<typeof previewStackDrag> | null = null;
      let latestWidth: number | null = null;

      try {
        resizeHandle.setPointerCapture(pointerId);
      } catch {
        // Global listeners below still keep the resize usable when capture is unavailable.
      }

      setIsResizing(true);
      document.body.style.cursor = axis === 'y' ? 'row-resize' : 'col-resize';
      document.body.style.userSelect = 'none';

      const applyPending = () => {
        resizeFrameRef.current = null;
        const apply = pendingSizeRef.current;
        pendingSizeRef.current = null;
        apply?.();
      };

      const schedule = (apply: () => void) => {
        pendingSizeRef.current = apply;
        if (resizeFrameRef.current !== null) return;
        resizeFrameRef.current = window.requestAnimationFrame(applyPending);
      };

      const handleMove = (moveEvent: globalThis.PointerEvent) => {
        if (moveEvent.pointerId !== pointerId) return;
        if (axis === 'y') {
          const drag = previewStackDrag({
            bodyHeight: startGeometry.bodyHeight,
            chatFloor: startFloor,
            wantedHeight: startStackHeight + (moveEvent.clientY - startY),
          });
          latestDrag = drag;
          schedule(() => setStackDrag({ folded: drag.folded, height: drag.height }));
          return;
        }
        const next = previewSideWidth({
          paneWidth: splitPaneRef.current?.clientWidth ?? startGeometry.paneWidth,
          userWidth: startWidth - (moveEvent.clientX - startX),
        });
        latestWidth = next;
        schedule(() => setDragWidth(next));
      };

      const finishResize = (commit: boolean, updateState: boolean) => {
        if (finished) return;
        finished = true;
        if (resizeFrameRef.current !== null) {
          window.cancelAnimationFrame(resizeFrameRef.current);
          resizeFrameRef.current = null;
        }
        pendingSizeRef.current = null;
        // The drag is local; the store takes its result once, at the end.
        if (commit && axis === 'x' && latestWidth !== null) {
          panelStore.resize(key, { width: latestWidth });
        }
        if (commit && axis === 'y' && latestDrag !== null) {
          // A drag that folds keeps the size the sheet had when the drag began:
          // unfolding returns to it, not to the sliver the pointer passed through.
          if (latestDrag.folded) panelStore.resize(key, { folded: true });
          else panelStore.resize(key, { folded: false, stackRatio: latestDrag.ratio });
        }
        setDragWidth(null);
        if (updateState) {
          setIsResizing(false);
          setStackDrag(null);
        }
        document.body.style.cursor = previousCursor;
        document.body.style.userSelect = previousUserSelect;
        window.removeEventListener('pointermove', handleMove);
        window.removeEventListener('pointerup', handleEnd);
        window.removeEventListener('pointercancel', handleEnd);
        window.removeEventListener('blur', handleWindowBlur);
        resizeHandle.removeEventListener('lostpointercapture', handleLostPointerCapture);
        try {
          if (resizeHandle.hasPointerCapture(pointerId))
            resizeHandle.releasePointerCapture(pointerId);
        } catch {
          // The element may have left the document while the pointer was outside the window.
        }
        resizeCleanupRef.current = null;
      };

      const handleEnd = (endEvent: globalThis.PointerEvent) => {
        if (endEvent.pointerId !== pointerId) return;
        finishResize(true, true);
      };

      const handleWindowBlur = () => finishResize(true, true);
      const handleLostPointerCapture = (lostEvent: globalThis.PointerEvent) => {
        if (lostEvent.pointerId === pointerId) finishResize(true, true);
      };

      resizeCleanupRef.current = () => {
        finishResize(false, false);
        setStackDrag(null);
      };

      window.addEventListener('pointermove', handleMove);
      window.addEventListener('pointerup', handleEnd);
      window.addEventListener('pointercancel', handleEnd);
      window.addEventListener('blur', handleWindowBlur);
      resizeHandle.addEventListener('lostpointercapture', handleLostPointerCapture);
    },
    [geometry, previewMode, resolvedWidth, settledStackHeight]
  );

  const isStacked = useCallback(() => stackedRef.current, []);
  const sideWidth = mounted && previewMode === 'side' ? resolvedWidth : 0;
  presentedLayoutRef.current = { layout: previewMode, sideWidth };

  const splitPaneProps: PreviewSplitPaneProps = mounted
    ? {
        [PREVIEW_SPLIT_ATTR]: '',
        'data-preview-layout': previewMode,
        'data-preview-folded': folded && !stackDrag ? '' : undefined,
        'data-preview-measuring': measuring && !stackDrag ? '' : undefined,
        style: {
          '--preview-panel-width': `${resolvedWidth}px`,
          '--preview-stack-height': `${stackHeight}px`,
          '--preview-provisional-height': `${provisionalStackHeight}px`,
          '--preview-chat-floor': `${chatFloor}px`,
        } as CSSProperties,
      }
    : { [PREVIEW_SPLIT_ATTR]: '' };

  // The source the tab in front shows, kept the same object while its entry is.
  const activeEntry = currentEntry(activeTabOf(panel));
  const artifact = useMemo(
    () =>
      activeEntry
        ? artifactFromPlace(activeEntry.place, activeEntry.title, activeEntry.openedAt)
        : null,
    [activeEntry]
  );

  return {
    splitPaneRef,
    splitPaneProps,
    presented,
    artifact: presented ? artifact : null,
    previewMode,
    sideWidth,
    isStacked,
    openArtifact,
    togglePanel,
    closePanel,
    viewerProps: {
      panelKey,
      isOpen,
      motionReady: previewMode === 'side' || !measuring,
      isResizing,
      onClose: closePanel,
      onResizeStart: handleResizeStart,
      layout: previewMode,
      folded: stackDrag ? stackDrag.folded : folded,
      onToggleFold: toggleFold,
      onUnfold: unfold,
      onContentHeightChange: handleContentHeightChange,
    },
  };
}
