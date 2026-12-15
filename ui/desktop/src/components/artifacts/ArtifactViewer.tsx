import { hasSelectedText } from '../../utils/previewTextSelection';
import { QuotedTextSelection, useTextSelection, attachSelectedText } from '../QuotedTextSelection';
import { usePreviewMotion } from './usePreviewMotion';
import {
  type CSSProperties,
  type PointerEvent,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { FigurePlaceContext } from '../../a2ui/figurePlace';
import { useTheme } from '../../contexts/ThemeContext';
import { cn } from '../../utils';
import { openInBrowser } from '../../utils/openInBrowser';
import {
  ARTIFACT_PANEL_ATTR,
  isTabCycleEvent,
  isWithinArtifactPanel,
  nextTabIndex,
  tabCycleOffset,
} from '../../utils/tabCycle';
import { Camera, ChevronUp, ExternalLink, RefreshCw, TextQuote, X } from '../icons/app-icons';
import type { PreviewPanelMode } from '../Layout/yieldLadder';
import { DropdownMenuItem } from '../ui/dropdown-menu';
import { PREVIEW_COPY } from './copy';
import {
  PreviewBar,
  PreviewBarGate,
  PreviewBarScope,
  PreviewIconButton,
  PreviewPanelPresence,
  PreviewMoreMenu,
  PreviewSkeleton,
} from './PreviewBar';
import { artifactHoverTitle, artifactKey, hostTitle } from './artifactIdentity';
import './preview-panel.css';
import AnnotationOverlay, { ANNOTATION_MODIFIERS_HINT } from './AnnotationOverlay';
import { annotateBrowserReason } from './captureOnBrowser';
import { stopBrowser } from '../browser/browserApi';
import type { EmbeddedBrowserState, LiveBrowserShare } from './WebPagePreview';
import type { ArtifactSource } from './artifactTypes';
import { dirnameFromPath } from './artifactUtils';
import { useContentHeight } from './panel/contentHeight';
import { activeTabOf, currentEntry } from './panel/panelHistory';
import { panelStore } from './panel/panelStore';
import type { PanelEntry, PanelKey, PanelTab } from './panel/panelTypes';
import {
  PanelTabStrip,
  type StripState,
  type StripTab,
  useTabStripMeasures,
  useTabStripPointer,
} from './panel/PanelTabStrip';
import { artifactFromPlace } from './panel/placeFromArtifact';
import { openSourceInPanel, useEntryScroll, usePanel } from './panel/usePanel';
import { pageHost, pageIdFor } from './web/pageHost';
import { barOnReadingColumn, isLivePagePreview, type PreviewState } from './panel/previewState';
import { useAreaSelection } from './panel/useAreaSelection';
import { useContentLayers } from './panel/useContentLayers';
import { usePreviewLoader } from './panel/usePreviewLoader';
import { type ArtifactRenderError, useRenderErrors } from './panel/useRenderErrors';
import { ArtifactPreviewBody } from './viewers/PreviewBody';

export { iconForArtifact } from './artifactIdentity';
export { measurePreviewContentHeight } from './panel/contentHeight';
export { LIBRARY_UNAVAILABLE_REASON, type ArtifactRenderError } from './panel/useRenderErrors';
export { safeTiffDimensions } from './viewers/ImageFile';
export { ERROR_DETAILS_LABEL } from './viewers/StateMessage';

// The header's actions are `PreviewIconButton`s (PreviewBar.tsx): the shared
// ghost square `Button` at 32px, the same control every 44px band uses, so the
// panel's actions can no longer drift from the chat header's by hand.

interface ArtifactViewerProps {
  /**
   * Whose tabs this panel draws (panel.md 2). The panel reads and changes them in the store, so
   * a tab, its history and its page outlive this component: one viewer per host, never keyed.
   */
  panelKey: PanelKey;
  isOpen?: boolean;
  motionReady?: boolean;
  isResizing?: boolean;
  onClose: () => void;
  onResizeStart?: (event: PointerEvent<HTMLDivElement>) => void;
  onRenderError?: (error: ArtifactRenderError) => void;
  /** Present only while the user has explicitly shared a live web tab. */
  onLiveBrowserShareChange?: (share: LiveBrowserShare | null) => void;
  /** Exact revision of the file bytes currently rendered in this panel. */
  onFilePreviewRevisionChange?: (revision: string | null) => void;
  /**
   * The chat this panel belongs to. Chat-only, exactly like `onRenderError`:
   * a read-only transcript passes nothing, so the annotate control never
   * appears there — annotating a saved session would attach a region to a
   * conversation that is not running.
   */
  sessionId?: string;
  quoteScope?: string;
  readOnly?: boolean;
  refreshRevision?: number;
  /** The panel's element id, which the header's Show side panel button names. */
  id?: string;
  className?: string;
  style?: CSSProperties;
  /**
   * Rung 2 of the yield ladder: a column beside the conversation, or a sheet
   * above it. The host decides (`useArtifactPanel`) and places the panel with
   * CSS; the panel only needs it to name its resize edge's orientation. Nothing
   * here renders differently by layout — a crossing must not remount anything.
   */
  layout?: PreviewPanelMode;
  /** Stack only: the sheet is folded to its strip. */
  folded?: boolean;
  onToggleFold?: () => void;
  /** A tab click or a click on the bare strip unfolds a folded sheet. */
  onUnfold?: () => void;
  /**
   * The height this panel needs to show its content whole (strip included), or
   * null when the content cannot say (an image, a live page, a directory). Called
   * only once the content is READY — never for the loading placeholder — so the
   * host can hold a fresh sheet back until it knows how tall to make it.
   */
  onContentHeightChange?: (height: number | null) => void;
}

/** A page in a panel is live once a person chose it, or when it is the agent's own tab. */
function isBrowsingSource(candidate: ArtifactSource | null | undefined): boolean {
  return (
    candidate?.kind === 'externalUrl' &&
    (candidate.openedBy === 'click' || candidate.openedBy === 'agent')
  );
}

/**
 * What each tab's current entry shows, as a source, kept the same object while the entry is: a
 * new object reloads a preview. A figure is looked up each time, since its body may arrive after
 * its tab (a reload).
 */
function useEntrySources(tabs: readonly PanelTab[]) {
  const cacheRef = useRef(new Map<string, { entry: PanelEntry; source: ArtifactSource | null }>());
  const resolve = (entry: PanelEntry): ArtifactSource | null => {
    if (entry.place.kind === 'artifact') return artifactFromPlace(entry.place);
    const cached = cacheRef.current.get(entry.id);
    if (cached && cached.entry === entry) return cached.source;
    const source = artifactFromPlace(entry.place, entry.title, entry.openedAt);
    cacheRef.current.set(entry.id, { entry, source });
    return source;
  };
  const sources = new Map<string, ArtifactSource | null>();
  for (const tab of tabs) {
    const entry = currentEntry(tab);
    if (entry) sources.set(entry.id, resolve(entry));
  }
  for (const id of cacheRef.current.keys()) {
    if (!sources.has(id)) cacheRef.current.delete(id);
  }
  return sources;
}

export default function ArtifactViewer({
  panelKey,
  isOpen = true,
  motionReady = true,
  isResizing = false,
  onClose,
  onResizeStart,
  onRenderError,
  onLiveBrowserShareChange,
  onFilePreviewRevisionChange,
  sessionId,
  quoteScope,
  readOnly = false,
  refreshRevision = 0,
  id,
  className,
  style,
  layout = 'side',
  folded = false,
  onToggleFold,
  onUnfold,
  onContentHeightChange,
}: ArtifactViewerProps) {
  const { resolvedTheme } = useTheme();
  const trustedFrameRef = useRef<HTMLIFrameElement | null>(null);
  // A fading layer's frame is never the trusted one: render errors come only
  // from the frame the person is looking at.
  const outgoingFrameRef = useRef<HTMLIFrameElement | null>(null);
  const [tabOverflowOpen, setTabOverflowOpen] = useState(false);
  const previewBodyRef = useRef<HTMLDivElement | null>(null);
  usePreviewMotion(previewBodyRef, { isOpen, layout, ready: motionReady });
  // The preview the tabs name in `aria-controls`. Per panel, never a literal:
  // the document resolves a shared id to its first holder, which is how every
  // composer's Send came to submit the left pane's form in a split. Only the
  // active group's panel renders today (`artifactPanelEnabled={isActiveGroup}`
  // in ChatGroupsShell), so two panels do not coexist in the running app — but
  // nothing about this component requires that, and a literal id here would
  // quietly point a second panel's tabs at the first one's preview.
  // `ArtifactViewer.splitPane.test.tsx`.
  const previewContentId = useId();
  const annotateReasonId = useId();

  // The panel's hooks, in the order React runs their effects.
  const panel = usePanel(panelKey);
  const sources = useEntrySources(panel.tabs);
  const activeTab = activeTabOf(panel);
  const activeEntry = currentEntry(activeTab);
  const activeArtifact = activeEntry ? (sources.get(activeEntry.id) ?? null) : null;
  // Where the front entry was scrolled to, kept across a tab, a chat, a close and a reload.
  useEntryScroll(previewBodyRef, activeEntry?.id ?? null);
  // Content is keyed by the entry, not by the source: a tab's page and its loaded preview stay
  // while it shows the same thing, and the next entry in its history is another layer.
  const activeSourceKey = activeArtifact && activeEntry ? activeEntry.id : null;
  const activeBrowserViewId = activeEntry ? pageIdFor(activeEntry) : null;
  const tabState: StripState = {
    tabs: panel.tabs.map((tab) => {
      const entry = currentEntry(tab);
      return { id: tab.id, artifact: entry ? (sources.get(entry.id) ?? null) : null };
    }),
    activeTabId: panel.activeTabId,
  };
  const tabKeys = useMemo(
    () => panel.tabs.map((tab) => currentEntry(tab)?.id ?? tab.id),
    [panel.tabs]
  );
  /** Each live page's title, for its panel tab's label. */
  const [liveTitles, setLiveTitles] = useState<ReadonlyMap<string, string>>(() => new Map());
  const stripMeasures = useTabStripMeasures(tabState.tabs.length);
  const {
    isAnnotating,
    annotationSnapshot,
    finishAnnotation,
    captureAnnotation,
    toggleAnnotation,
    handleLiveBrowserViewChange,
  } = useAreaSelection({
    activeArtifact,
    activeSourceKey,
    previewBodyRef,
    sessionId,
    onLiveBrowserShareChange,
  });
  const openArtifactInTab = useCallback(
    (next: ArtifactSource) => openSourceInPanel(panelKey, next),
    [panelKey]
  );
  /** A blocked popup's "Open in a new tab": the person's click on the note. */
  const openPageInNewTab = useCallback(
    (url: string) =>
      void panelStore.openPlace(panelKey, { kind: 'web', url, origin: 'person' }, hostTitle(url), {
        newTab: true,
      }),
    [panelKey]
  );
  const handleLiveState = useCallback((viewId: string, state: EmbeddedBrowserState | null) => {
    const title = state?.title?.trim();
    if (!title) return;
    setLiveTitles((current) => {
      if (current.get(viewId) === title) return current;
      const next = new Map(current);
      next.set(viewId, title);
      return next;
    });
  }, []);
  const closeTab = useCallback((tabId: string) => panelStore.closeTab(panelKey, tabId), [panelKey]);
  const activateTab = (tab: StripTab) => {
    onUnfold?.();
    panelStore.activate(panelKey, tab.id);
  };
  /** The Open here card's button: the person chose to load the page, in the same entry. */
  const startBrowsing = (url: string) => {
    if (!activeTab || activeEntry?.place.kind !== 'web') return;
    panelStore.navigate(
      panelKey,
      activeTab.id,
      { ...activeEntry.place, url, origin: 'person' },
      activeEntry.title
    );
  };
  const reorderTab = useCallback(
    (draggedTabId: string, targetTabId: string) =>
      panelStore.reorder(panelKey, draggedTabId, targetTabId),
    [panelKey]
  );
  const stripPointer = useTabStripPointer({
    tabState,
    onReorder: reorderTab,
    tabListRef: stripMeasures.tabListRef,
    showTabOverflowMenu: stripMeasures.showTabOverflowMenu,
    activateTab,
  });

  // Ctrl+Tab and Ctrl+Shift+Tab move through the panel's tabs while focus is in the panel.
  // Cmd+W reaches the panel through the window's close command (panelToggleRegistry).
  useEffect(() => {
    const cycleTabs = (event: KeyboardEvent) => {
      if (!isOpen || !isTabCycleEvent(event)) return;
      // Ctrl+Tab belongs to whichever strip has focus. The chat strip consults the same
      // predicate and takes the other branch, so the two cannot both answer.
      if (!isWithinArtifactPanel(event.target)) return;
      const current = panelStore.get(panelKey);
      const activeIndex = current.tabs.findIndex((tab) => tab.id === current.activeTabId);
      const nextIndex = nextTabIndex(current.tabs.length, activeIndex, tabCycleOffset(event));
      if (nextIndex === null) return;
      event.preventDefault();
      event.stopPropagation();
      panelStore.activate(panelKey, current.tabs[nextIndex].id);
    };
    window.addEventListener('keydown', cycleTabs, true);
    return () => window.removeEventListener('keydown', cycleTabs, true);
  }, [isOpen, panelKey]);

  // Whose each page is: the page host binds it, keeps it hidden and ends it with its entry.
  useLayoutEffect(() => {
    for (const tab of panel.tabs) {
      const entry = currentEntry(tab);
      const viewId = entry ? pageIdFor(entry) : null;
      if (!entry || !viewId || entry.place.kind !== 'web') continue;
      pageHost.track({
        viewId,
        key: panelKey,
        entryId: entry.id,
        url: entry.place.url,
        agent: entry.place.origin === 'agent',
      });
    }
  }, [panel.tabs, panelKey]);
  const {
    preview,
    previewSourceKey,
    visiblePreview,
    loadedKindOf: loadedKindOfKey,
    updateReady,
    refreshFailed,
    applyUpdate,
  } = usePreviewLoader({
    activeArtifact,
    activeSourceKey,
    tabKeys,
    sessionId,
    previewBodyRef,
    isAnnotating,
    isResizing,
    refreshRevision,
    onFilePreviewRevisionChange,
  });
  useRenderErrors(activeArtifact, trustedFrameRef, onRenderError);

  const quotedRevision =
    visiblePreview.kind === 'file' && 'revision' in visiblePreview.preview
      ? visiblePreview.preview.revision
      : undefined;
  const quotedSelection = useTextSelection(
    previewBodyRef,
    JSON.stringify([
      sessionId,
      quoteScope,
      isOpen,
      activeTab?.id,
      visiblePreview.kind,
      activeSourceKey,
      quotedRevision,
    ])
  );
  const quoteSourceKey = activeArtifact ? artifactKey(activeArtifact) : undefined;
  const quoteSource = {
    sessionId: sessionId ?? '',
    scope: quoteScope,
    title: activeArtifact?.title ?? 'Preview',
    locator:
      activeArtifact?.kind === 'file'
        ? activeArtifact.path
        : activeArtifact?.kind === 'externalUrl'
          ? activeArtifact.url
          : undefined,
    revision: quotedRevision,
  };

  const layers = useContentLayers({
    activeSourceKey,
    activeArtifact,
    visiblePreview,
    isBrowsingArtifact: isBrowsingSource,
  });
  const panelRef = useRef<HTMLElement | null>(null);
  const hasPanel = Boolean(activeTab);
  useContentHeight(panelRef, previewBodyRef, layout, hasPanel, onContentHeightChange);

  if (!activeTab || !activeEntry) return null;

  /** A live page's tab is named by its page, as in a browser; everything else by its source. */
  const tabLabel = (tab: StripTab) => {
    const entry = currentEntry(panel.tabs.find((candidate) => candidate.id === tab.id));
    const viewId = entry ? pageIdFor(entry) : null;
    const live =
      viewId && isBrowsingSource(tab.artifact)
        ? (liveTitles.get(viewId) ?? pageHost.state(viewId)?.title)
        : undefined;
    return live || tab.artifact?.title || entry?.title || PREVIEW_COPY.newTab;
  };
  const loadedKindOf = (tab: StripTab) => {
    const entry = currentEntry(panel.tabs.find((candidate) => candidate.id === tab.id));
    return entry ? loadedKindOfKey(entry.id) : undefined;
  };

  const openStandalone = async () => {
    if (!activeArtifact) return;
    if (activeArtifact.kind === 'html') {
      // Expand opens the offline preview in the user's default browser. Live
      // applications use the explicit launch link returned by the tool.
      await window.electron.openArtifactInBrowser({
        html: visiblePreview.kind === 'html' ? visiblePreview.html : activeArtifact.html,
        title: activeArtifact.title,
        theme: resolvedTheme,
      });
      return;
    }
    if (activeArtifact.kind === 'externalUrl') {
      // A live app's link is opened through a fresh launch link, and its failure is shown.
      await openInBrowser(activeArtifact.url);
      return;
    }
    if (activeArtifact.kind === 'file') {
      await window.electron.openDirectoryInExplorer(activeArtifact.path);
    }
  };

  const isBrowsingActive = isBrowsingSource(activeArtifact);
  // A live page brings its own 32px toolbar (address, back, reload); it stands in
  // for the bar rather than stacking a second row above it.
  const livePage = isLivePagePreview(visiblePreview, isBrowsingActive);
  const revealLabel =
    window.electron?.platform === 'darwin'
      ? PREVIEW_COPY.revealInFinder
      : PREVIEW_COPY.showInFolder;
  const annotateUnavailable = annotateBrowserReason();
  const quoteReadOnly = readOnly || !isOpen || folded || !(sessionId || quoteScope);
  const canQuote = !quoteReadOnly && hasSelectedText(quotedSelection.text);
  const quoteSelectionToChat = () =>
    attachSelectedText(quoteSource, quotedSelection, previewBodyRef.current ?? undefined);
  // A menu of one is the control with a click in front of it. A figure, a report
  // or a page has nothing for ⋯ to hold but "Send a region to the chat", so that
  // action stands in the header as an icon, where the menu would be. It keeps the
  // menu only where the menu has a second item (a file also reveals itself), and
  // where the action is off and the menu's visible reason is what says why
  // (a `biorouter serve` browser, principle 2).
  const annotateInline =
    Boolean(sessionId) &&
    Boolean(activeArtifact) &&
    activeArtifact?.kind !== 'file' &&
    annotateUnavailable === null;
  const showMoreMenu =
    Boolean(activeArtifact) &&
    !annotateInline &&
    (Boolean(sessionId) || activeArtifact?.kind === 'file');

  const renderLayer = (
    key: string,
    role: 'current' | 'outgoing',
    layerPreview: PreviewState,
    layerArtifact: ArtifactSource,
    animate: boolean
  ) => {
    const body = (
      <ArtifactPreviewBody
        preview={layerPreview}
        artifact={layerArtifact}
        resolvedTheme={resolvedTheme}
        isResizing={isResizing}
        trustedFrameRef={role === 'current' ? trustedFrameRef : outgoingFrameRef}
        onOpenArtifactInTab={openArtifactInTab}
        isBrowsingUrl={isBrowsingSource(layerArtifact)}
        onStartBrowsing={startBrowsing}
        browserViewId={role === 'current' ? (activeBrowserViewId ?? undefined) : undefined}
        onOpenInNewTab={openPageInNewTab}
        onCloseBrowserTab={
          role === 'current' && activeTab ? () => closeTab(activeTab.id) : undefined
        }
        onLiveState={handleLiveState}
        isMenuCovering={tabOverflowOpen}
        onLiveBrowserViewChange={role === 'current' ? handleLiveBrowserViewChange : undefined}
        onLiveBrowserShareChange={role === 'current' ? onLiveBrowserShareChange : undefined}
        onStopAgent={
          sessionId && role === 'current'
            ? () => void stopBrowser(sessionId).catch(() => undefined)
            : undefined
        }
        isAnnotating={role === 'current' && isAnnotating}
        annotationSnapshotDataUrl={
          role === 'current' ? (annotationSnapshot?.dataUrl ?? null) : null
        }
        refreshRevision={refreshRevision}
        renderedReviewPath={
          sessionId && layerArtifact.kind === 'file' ? layerArtifact.path : undefined
        }
      />
    );
    return (
      <div
        key={key}
        className="br-preview-layer"
        data-preview-layer={role}
        data-preview-file-kind={
          layerPreview.kind === 'file' ? layerPreview.preview.kind : undefined
        }
        data-enter={role === 'current' && animate ? '' : undefined}
        aria-hidden={role === 'outgoing' ? true : undefined}
        // `inert` keeps a fading layer out of the tab order and the pointer's way.
        {...(role === 'outgoing' ? { inert: true } : {})}
      >
        {/* The bar is the incoming tab's: a fading layer puts nothing into it. The
            gate wraps BOTH roles, so a layer going out is not remounted. */}
        <PreviewBarGate detached={role === 'outgoing'}>
          <FigurePlaceContext.Provider value="panel">{body}</FigurePlaceContext.Provider>
        </PreviewBarGate>
      </div>
    );
  };

  return (
    // `isOpen` is false for the exit: every control's tooltip stays shut for it (PreviewTip).
    <PreviewPanelPresence value={isOpen}>
      {onResizeStart && (
        // THE RESIZE EDGE IS THE PANEL'S SIBLING, NOT ITS CHILD. The panel clips
        // its own paint (`contain: paint`, `overflow: hidden`), so an edge inside
        // it could only ever sit over the preview's content. As a sibling, rung
        // 2's grid places it ON the seam (`.br-preview-resize-handle` in
        // main.css): the panel's left edge beside the conversation, and the
        // transcript's 8px top padding under a stacked sheet — covering nothing
        // either side can use. ONE element for both layouts, so a crossing
        // changes an attribute and mounts nothing.
        <div
          role="separator"
          aria-orientation={layout === 'stack' ? 'horizontal' : 'vertical'}
          aria-label={PREVIEW_COPY.resizePanel}
          onPointerDown={onResizeStart}
          className="br-preview-resize-handle"
        />
      )}
      <aside
        ref={panelRef}
        id={id}
        data-testid="artifact-viewer"
        // The anchor Ctrl+Tab arbitrates on: a keystroke landing inside this
        // subtree is aimed at the preview's tabs, anything else at the chat's.
        // Deliberately not the testid above — behaviour must not hang off a
        // promise we only made to tests.
        {...{ [ARTIFACT_PANEL_ATTR]: '' }}
        // The strip and the bar fade with the body (preview-panel.css), keyed on
        // the same open state the body's motion follows, so no part of the panel
        // appears or vanishes in a single frame.
        data-panel-open={isOpen ? 'true' : 'false'}
        style={{
          ...style,
          contain: 'layout paint',
        }}
        // Paper for every kind (spec 3.8): the strip keeps the band's ground and
        // everything under it is the page, so a switch never changes the ground.
        className={cn(
          'br-preview-panel no-drag relative isolate flex h-full min-h-0 w-full flex-col overflow-hidden',
          className
        )}
      >
        {/* Keep the strip level with the chat header beside it. */}
        <PanelTabStrip
          tabState={tabState}
          tabLabel={tabLabel}
          loadedKindOf={loadedKindOf}
          measures={stripMeasures}
          pointer={stripPointer}
          activateTab={activateTab}
          closeTab={closeTab}
          previewContentId={previewContentId}
          folded={folded}
          onUnfold={onUnfold}
          onOverflowOpenChange={setTabOverflowOpen}
          actions={
            // Two actions always, the rest when wanted (spec 3.8): Open externally
            // and Close; Quote while text is selected; the pressed region tool
            // while a region is being picked; the refresh dot while an update
            // waits; everything else in ⋯.
            <>
              {canQuote && (
                <PreviewIconButton
                  label={PREVIEW_COPY.quoteSelection}
                  data-testid="artifact-quote"
                  // Keep the selection: a press on a button would collapse it first.
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={quoteSelectionToChat}
                >
                  <TextQuote className="h-4 w-4" aria-hidden="true" />
                </PreviewIconButton>
              )}
              {isAnnotating && !annotateInline && (
                <PreviewIconButton
                  label={PREVIEW_COPY.cancelAnnotate}
                  hint={annotateHint(PREVIEW_COPY.cancelAnnotate)}
                  data-testid="artifact-annotate-cancel"
                  aria-pressed={true}
                  onClick={() => void toggleAnnotation()}
                  className="br-preview-icon-button--pressed"
                >
                  <Camera className="h-4 w-4" aria-hidden="true" />
                </PreviewIconButton>
              )}
              {(updateReady || refreshFailed) && activeArtifact?.kind === 'file' && (
                <PreviewIconButton
                  label={refreshFailed ? PREVIEW_COPY.retryUpdate : PREVIEW_COPY.updateReady}
                  hint={refreshFailed ? PREVIEW_COPY.retryUpdateHint : PREVIEW_COPY.updateReadyHint}
                  data-testid="artifact-update"
                  disabled={isAnnotating || isResizing}
                  onClick={applyUpdate}
                  className="relative"
                >
                  <RefreshCw className="h-4 w-4" aria-hidden="true" />
                  <span className="br-preview-update-dot" aria-hidden="true" />
                </PreviewIconButton>
              )}
              {activeArtifact &&
                activeArtifact.kind !== 'mcpResource' &&
                activeArtifact.kind !== 'decisions' && (
                  <PreviewIconButton label={PREVIEW_COPY.openExternally} onClick={openStandalone}>
                    <ExternalLink className="h-4 w-4" aria-hidden="true" />
                  </PreviewIconButton>
                )}
              {annotateInline && (
                // One control for both states, in the one place: while a region is
                // being picked it is the pressed tool, and pressing it again cancels.
                <PreviewIconButton
                  label={isAnnotating ? PREVIEW_COPY.cancelAnnotate : PREVIEW_COPY.annotate}
                  hint={annotateHint(
                    isAnnotating ? PREVIEW_COPY.cancelAnnotate : PREVIEW_COPY.annotate
                  )}
                  data-testid={isAnnotating ? 'artifact-annotate-cancel' : 'artifact-annotate'}
                  aria-pressed={isAnnotating ? true : undefined}
                  onClick={() => void toggleAnnotation()}
                  className={isAnnotating ? 'br-preview-icon-button--pressed' : undefined}
                >
                  <Camera className="h-4 w-4" aria-hidden="true" />
                </PreviewIconButton>
              )}
              {showMoreMenu && (
                <PreviewMoreMenu
                  label={PREVIEW_COPY.moreActions}
                  data-testid="artifact-more-actions"
                >
                  {canQuote && (
                    // The same action as the header's Quote icon, kept in the menu
                    // for a reader who reaches the selection from the keyboard. Only
                    // while a selection exists: an item that can do nothing is noise.
                    <DropdownMenuItem
                      data-testid="artifact-quote-menu-item"
                      onSelect={quoteSelectionToChat}
                    >
                      {PREVIEW_COPY.quoteSelection}
                    </DropdownMenuItem>
                  )}
                  {sessionId && (
                    // Annotation is available on EVERY preview kind, not just one:
                    // a researcher reads a generated report and needs to point at
                    // something in it. For this audience the report IS the artifact.
                    <DropdownMenuItem
                      data-testid="artifact-annotate"
                      disabled={annotateUnavailable !== null}
                      onSelect={() => void toggleAnnotation()}
                      // The name stays the action; the reason it is off is the
                      // item's description, and it stays visible (principle 2:
                      // a refusal says why before the item is ever pressed).
                      aria-label={PREVIEW_COPY.annotate}
                      aria-describedby={annotateUnavailable ? annotateReasonId : undefined}
                      className="flex-col items-start gap-0.5"
                    >
                      <span>{PREVIEW_COPY.annotate}</span>
                      {annotateUnavailable && (
                        <span id={annotateReasonId} className="text-supporting text-text-muted">
                          {annotateUnavailable}
                        </span>
                      )}
                    </DropdownMenuItem>
                  )}
                  {activeArtifact?.kind === 'file' && (
                    <DropdownMenuItem
                      data-testid="artifact-reveal"
                      onSelect={() =>
                        void window.electron.openDirectoryInExplorer(
                          dirnameFromPath(activeArtifact.path)
                        )
                      }
                    >
                      {revealLabel}
                    </DropdownMenuItem>
                  )}
                </PreviewMoreMenu>
              )}
              {onToggleFold && (
                // Rendered in both layouts and hidden beside the conversation by
                // main.css (`.br-preview-fold-toggle`): a side column has nothing to
                // fold, and a crossing must not mount or unmount a control.
                <PreviewIconButton
                  data-testid="artifact-fold-toggle"
                  onClick={onToggleFold}
                  aria-expanded={!folded}
                  aria-controls={previewContentId}
                  className="br-preview-fold-toggle"
                  label={folded ? PREVIEW_COPY.unfoldPreview : PREVIEW_COPY.foldPreview}
                >
                  {/* One glyph, turned by main.css when folded: swapping two icons
                    would mount and unmount an element on every fold. */}
                  <ChevronUp className="h-4 w-4" aria-hidden="true" />
                </PreviewIconButton>
              )}
              <PreviewIconButton label={PREVIEW_COPY.closePanel} onClick={onClose}>
                <X className="h-4 w-4" aria-hidden="true" />
              </PreviewIconButton>
            </>
          }
        />

        <PreviewBarScope>
          {/* The one bar (spec 3.8), from the artifact's own name before its
              content loads, so a switch never takes it away. Over text it starts
              on the reading column's left edge, the edge the prose, the code and
              a table share; over a figure, an image, a document or a folder,
              which use the panel's whole width, it keeps to the gutter. */}
          {!livePage && activeArtifact && (
            <PreviewBar
              name={activeArtifact.title}
              path={artifactHoverTitle(activeArtifact)}
              className={
                barOnReadingColumn(activeArtifact, visiblePreview)
                  ? 'br-preview-measure-strip'
                  : 'br-preview-bar--gutter'
              }
            />
          )}
          {!activeArtifact && activeEntry.place.kind !== 'start' && (
            // A figure whose body has not come back yet after a reload: its name, then loading.
            <PreviewBar name={activeEntry.title} className="br-preview-bar--gutter" />
          )}
          <QuotedTextSelection
            source={quoteSource}
            sourceKey={quoteSourceKey}
            selection={quotedSelection}
            readOnly={quoteReadOnly}
          >
            <div
              id={previewContentId}
              data-testid="artifact-preview-content"
              data-preview-open={isOpen ? 'true' : 'false'}
              ref={previewBodyRef}
              className="br-preview-body relative z-0 min-h-0 flex-1 overflow-hidden"
            >
              {isResizing && (
                <div
                  data-testid="artifact-resize-shield"
                  aria-hidden="true"
                  className="absolute inset-0 z-50 cursor-col-resize"
                />
              )}
              {isAnnotating && (
                <AnnotationOverlay
                  onCancel={finishAnnotation}
                  onSelect={(region) => {
                    void captureAnnotation(region, { preview, previewSourceKey });
                  }}
                />
              )}
              {layers.outgoing &&
                renderLayer(
                  layers.outgoing.key,
                  'outgoing',
                  layers.outgoing.preview,
                  layers.outgoing.artifact,
                  false
                )}
              {activeArtifact ? (
                renderLayer(
                  activeSourceKey ?? activeEntry.id,
                  'current',
                  visiblePreview,
                  activeArtifact,
                  layers.animate
                )
              ) : (
                // An empty tab shows nothing yet; a figure still on its way shows loading.
                <div
                  key={activeEntry.id}
                  className="br-preview-layer"
                  data-preview-layer="current"
                  data-preview-empty={activeEntry.place.kind === 'start' ? '' : undefined}
                >
                  {activeEntry.place.kind !== 'start' && <PreviewSkeleton />}
                </div>
              )}
            </div>
          </QuotedTextSelection>
        </PreviewBarScope>
      </aside>
    </PreviewPanelPresence>
  );
}

/**
 * The camera button's tooltip: its name, then the modifier keys the region overlay honours. They
 * used to be a five-item list in the pill over the preview; the pill now says only the action and
 * the way out, and the overlay takes no pointer events, so the keys live on the button that starts
 * and cancels the mode (owner, 2026-11-13).
 */
function annotateHint(label: string): string {
  return `${label}. ${ANNOTATION_MODIFIERS_HINT}`;
}
