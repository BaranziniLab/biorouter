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
import type { Prompt } from '../../a2ui/protocol';
import { cn } from '../../utils';
import { homeFolder } from '../../utils/folderPath';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';
import { isBrowserSurface } from '../../utils/surface';
import { ChevronUp, X } from '../icons/app-icons';
import type { PreviewPanelMode } from '../Layout/yieldLadder';
import { QuotedTextSelection, useTextSelection } from '../QuotedTextSelection';
import { useArtifactChat, type FigureRenderError } from './ArtifactChatContext';
import type { ArtifactFilePreview } from './artifactTypes';
import { resolveArtifactPath } from './artifactUtils';
import { PREVIEW_COPY } from './copy';
import { parentFolder } from './files/treeFit';
import { useTreePane } from './files/useTreePane';
import { PanelBar, type PanelBarProps } from './panel/PanelBar';
import {
  PanelTabStrip,
  useTabStripMeasures,
  useTabStripPointer,
  type StripTab,
} from './panel/PanelTabStrip';
import { StartPage } from './panel/StartPage';
import { BarSpecGate, BarSpecScope, useShownBarSpec, type BarNavigation } from './panel/barSpec';
import { useContentHeight } from './panel/contentHeight';
import { FIGURE_GONE } from './panel/loadContent';
import { LocationField, LocationRefusal, type LocationText } from './panel/LocationField';
import { addressParts, pathParts } from './panel/locationText';
import { PreviewIconButton, PreviewPanelPresence } from './panel/panelControls';
import { focusPanelSoon, usePanelFocus } from './panel/panelFocus';
import { activeTabOf, currentEntry } from './panel/panelHistory';
import { usePanelShortcuts } from './panel/panelShortcuts';
import { panelStore } from './panel/panelStore';
import type { PanelEntry, PanelKey, PanelPlace, PanelTab } from './panel/panelTypes';
import { placeKey } from './panel/placeFromArtifact';
import { tabIdentity, titleOf } from './panel/tabIdentity';
import { tabFolders } from './panel/tabLabels';
import { useAreaSelection } from './panel/useAreaSelection';
import { useContentLayers, type ContentLayer } from './panel/useContentLayers';
import { useKeepPlace } from './panel/useKeepPlace';
import { useLocationField } from './panel/useLocationField';
import { useOnScreen } from './panel/useOnScreen';
import { useEntryScroll, usePanel } from './panel/usePanel';
import { usePanelContent } from './panel/usePanelContent';
import { usePanelDrop } from './panel/usePanelDrop';
import './preview-panel.css';
import { usePreviewMotion } from './usePreviewMotion';
import { PreviewBody } from './viewers/PreviewBody';
import { WebPageView } from './web/WebPageView';
import { useAgentModel } from './web/PageNotices';
import { coverPage } from './web/pageCover';
import { onFocusAddress } from './web/pageEvents';
import { pageHost, pageIdFor } from './web/pageHost';
import { usePageStates, useWebPage } from './web/useWebPage';

interface ArtifactViewerProps {
  /**
   * Whose tabs this panel draws (panel.md 2). The panel reads and changes them in the store, so
   * a tab, its history and its page outlive this component: one viewer per host, never keyed.
   */
  panelKey: PanelKey;
  /** A live chat (Home included), or a saved, shared or read-only page, which opens nothing. */
  surface: 'chat' | 'replay';
  isOpen?: boolean;
  motionReady?: boolean;
  isResizing?: boolean;
  onClose: () => void;
  onResizeStart?: (event: PointerEvent<HTMLDivElement>) => void;
  onRenderError?: (error: FigureRenderError) => void;
  /** What an answer's view asks goes to the composer of this chat. */
  onPrompt?: Prompt;
  /** The chat this panel belongs to. None on Home, whose chat does not exist yet. */
  sessionId?: string;
  quoteScope?: string;
  /** The chat takes nothing from the person (a sub-agent's tab). */
  readOnly?: boolean;
  /** The chat's folder: what a relative path is in, and where the start page begins. */
  workingDir?: string;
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

/** The side panel of a chat (panel.md). Nothing is drawn for a panel with no tab. */
export default function ArtifactViewer(props: ArtifactViewerProps) {
  const panel = usePanel(props.panelKey);
  const tab = activeTabOf(panel);
  const entry = currentEntry(tab);
  if (!tab || !entry) return null;
  return <SidePanel {...props} tabs={panel.tabs} tab={tab} entry={entry} />;
}

const isFolderKind = (kind: ArtifactFilePreview['kind']) =>
  kind === 'directory' || kind === 'gitDirectory';

function SidePanel({
  panelKey,
  surface,
  isOpen = true,
  motionReady = true,
  isResizing = false,
  onClose,
  onResizeStart,
  onRenderError,
  onPrompt,
  sessionId,
  quoteScope,
  readOnly = false,
  workingDir,
  refreshRevision = 0,
  id,
  className,
  style,
  layout = 'side',
  folded = false,
  onToggleFold,
  onUnfold,
  onContentHeightChange,
  tabs,
  tab,
  entry,
}: ArtifactViewerProps & { tabs: readonly PanelTab[]; tab: PanelTab; entry: PanelEntry }) {
  const panelRef = useRef<HTMLElement | null>(null);
  /** Everything under the bar: the files beside the content, and the content. */
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  // The preview the tabs name in `aria-controls`. Per panel, never a literal:
  // the document resolves a shared id to its first holder, which is how every
  // composer's Send came to submit the left pane's form in a split.
  // `ArtifactViewer.splitPane.test.tsx`.
  const previewContentId = useId();
  const listId = useId();
  usePreviewMotion(bodyRef, { isOpen, layout, ready: motionReady });

  const { place } = entry;
  const isStart = place.kind === 'start';
  /** The chat's agent sees the panel, and the person can write to it. */
  const live = surface === 'chat' && !readOnly;

  // ── What the tab shows ──
  const area = useAreaSelection({ tab, bodyRef: contentRef, sessionId });
  const onScreen = useOnScreen(bodyRef);
  const content = usePanelContent({
    panelKey,
    tab,
    visible: isOpen && onScreen,
    held: area.active,
    workingDir,
    resizing: isResizing,
    refreshRevision,
  });
  const { state } = content;
  useEntryScroll(contentRef, entry.id);
  useKeepPlace(contentRef, entry.id, state);
  const file = state.kind === 'file' && place.kind === 'file' ? state.preview : null;
  const isFolder = file !== null && isFolderKind(file.kind);
  const tree = useTreePane({ panelKey, tab, isFolder, bodyRef, workingDir });
  const page = useWebPage({
    panelKey,
    tab,
    sessionId,
    quoteScope,
    agentSeesPanel: live,
    refreshRevision,
  });
  const layers = useContentLayers({ entry, state, draw: content.draw });

  // ── The tabs ──
  const index = useArtifactChat()?.index ?? null;
  const pageIds = tabs.flatMap((each) => {
    const viewId = pageIdFor(currentEntry(each) ?? entry);
    return viewId && currentEntry(each)?.place.kind === 'web' ? [viewId] : [];
  });
  usePageStates(pageIds);
  // The provider of the public model that would read the panel; null with a private one.
  const [publicModel, setPublicModel] = useState<string | null>(null);
  const declined = (each: PanelTab) => {
    const shown = currentEntry(each);
    const viewId = shown?.place.kind === 'web' ? pageIdFor(shown) : null;
    return viewId !== null && pageHost.state(viewId)?.answer === 'no';
  };
  const isHidden = (each: PanelTab) =>
    live && (each.hidden || (publicModel !== null && declined(each)));
  const pathOf = (path: string) => resolveArtifactPath(path, workingDir) ?? path;
  const named = tabs.map((each) => {
    const shown = currentEntry(each) ?? entry;
    return { tab: each, ...tabIdentity(shown, index?.get() ?? null, pathOf) };
  });
  const folders = tabFolders(
    named.map((each) => ({ id: each.tab.id, name: each.name, path: each.path }))
  );
  const strip: StripTab[] = named.map((each) => ({
    id: each.tab.id,
    name: each.name,
    folder: folders.get(each.tab.id),
    hover: each.full,
    icon: each.icon,
    hidden: isHidden(each.tab),
  }));
  const front = named.find((each) => each.tab.id === tab.id);
  const name = front?.name ?? entry.title;

  // Whose each page is: the page host binds it, keeps it hidden and ends it with its entry.
  useLayoutEffect(() => {
    for (const each of tabs) {
      const shown = currentEntry(each);
      const viewId = shown ? pageIdFor(shown) : null;
      if (!shown || !viewId || shown.place.kind !== 'web') continue;
      pageHost.track({
        viewId,
        key: panelKey,
        entryId: shown.id,
        url: shown.place.url,
        agent: shown.place.origin === 'agent',
      });
    }
  }, [tabs, panelKey]);

  const stripMeasures = useTabStripMeasures(strip.length);
  const activateTab = (tabId: string) => {
    onUnfold?.();
    panelStore.activate(panelKey, tabId);
  };
  const reorderTab = useCallback(
    (draggedTabId: string, targetTabId: string) =>
      panelStore.reorder(panelKey, draggedTabId, targetTabId),
    [panelKey]
  );
  const tabState = { tabs: strip, activeTabId: tab.id };
  const stripPointer = useTabStripPointer({
    tabState,
    onReorder: reorderTab,
    tabListRef: stripMeasures.tabListRef,
    showTabOverflowMenu: stripMeasures.showTabOverflowMenu,
    activateTab,
  });
  const closeTab = (tabId: string) => panelStore.closeTab(panelKey, tabId);
  const newTab = () => {
    onUnfold?.();
    focusPanelSoon(panelKey);
    panelStore.openPlace(panelKey, { kind: 'start' }, PREVIEW_COPY.newTab, { newTab: true });
  };
  const hideTab = (tabId: string, hidden: boolean) => {
    panelStore.setHidden(panelKey, tabId, hidden);
    const shown = currentEntry(tabs.find((each) => each.id === tabId));
    const viewId = shown ? pageIdFor(shown) : null;
    const site = viewId ? pageHost.state(viewId) : null;
    // Showing a website the person had said no to is a yes to it, for the model it is hidden from.
    if (!hidden && publicModel && viewId && site?.site && site.answer === 'no') {
      void pageHost.answerSite(viewId, site.site, 'yes', publicModel);
    }
  };

  // ── Where the tab is ──
  const isApp = page.kind === 'app';
  const address = place.kind === 'web' && !isApp ? (front?.full ?? place.url) : null;
  const filePath = place.kind === 'file' ? pathOf(place.path) : null;
  const full = surface === 'replay' ? null : (filePath ?? address);
  const field = useLocationField({
    panelKey,
    tab,
    entry,
    full: isStart ? '' : full,
    base: filePath === null ? null : isFolder ? filePath : parentFolder(filePath),
    workingDir,
    listId,
    onUnchanged: () => (page.navigation ?? content).reload(),
  });
  const locationText: LocationText =
    filePath !== null
      ? { kind: 'path', parts: pathParts(filePath, workingDir, homeFolder()) }
      : address !== null
        ? { kind: 'address', ...addressParts(address) }
        : { kind: 'named' };
  /** The list of places stands over the tab's own content while its location is being changed. */
  const listed = !isStart && field.typed !== null;
  const editLocation = () => {
    if (surface === 'replay') return false;
    onUnfold?.();
    return field.edit();
  };
  const editLocationRef = useRef(editLocation);
  editLocationRef.current = editLocation;
  useEffect(() => onFocusAddress(panelKey, () => void editLocationRef.current()), [panelKey]);

  const navigation: BarNavigation = page.navigation ?? {
    canGoBack: tab.index > 0,
    canGoForward: tab.index < tab.entries.length - 1,
    isLoading: false,
    back: () => panelStore.back(panelKey, tab.id),
    forward: () => panelStore.forward(panelKey, tab.id),
    reload: content.reload,
    stop: () => {},
  };
  usePanelShortcuts({
    panelKey,
    isOpen,
    editLocation,
    back: () => navigation.canGoBack && navigation.back(),
    forward: () => navigation.canGoForward && navigation.forward(),
    foldTree: () => {
      if (!tree.contentInert) return false;
      tree.toggle();
      return true;
    },
  });

  const drop = usePanelDrop(panelKey, surface === 'chat' && isOpen);
  // A page is painted over everything this window draws, so it gives its place to a picture of
  // itself while the list or the drop's edge stands over it.
  const coversPage = place.kind === 'web' && (listed || drop.shield);
  useLayoutEffect(() => (coversPage ? coverPage('over') : undefined), [coversPage]);

  usePanelFocus({
    panelKey,
    panelId: id,
    isOpen,
    panelRef,
    tabListRef: stripMeasures.tabListRef,
    activeTabRef: stripPointer.activeTabButtonRef,
    fieldRef: field.inputRef,
    isEditing: field.editing,
  });

  // ── Text selected in it ──
  const revision = file && 'revision' in file ? file.revision : undefined;
  const quotedSelection = useTextSelection(
    contentRef,
    JSON.stringify([sessionId, quoteScope, isOpen, tab.id, state.kind, entry.id, revision])
  );
  const quoteSource = {
    sessionId: sessionId ?? '',
    scope: quoteScope,
    title: name || 'Preview',
    locator: filePath ?? address ?? undefined,
    revision,
  };

  useContentHeight(panelRef, bodyRef, layout, true, onContentHeightChange);

  // ── The bar ──
  const opened = place.kind !== 'web' || (page.kind !== null && page.kind !== 'link');
  const hasHistory =
    !isStart && (place.kind === 'file' || page.kind === 'page' || tab.entries.length > 1);
  // A figure the chat no longer holds has nothing to be read from again.
  const isGone = state.kind === 'error' && state.message === FIGURE_GONE;
  const hasReload =
    place.kind === 'file' ||
    (place.kind === 'artifact' && !isGone) ||
    (place.kind === 'web' && opened);
  const canSelectArea =
    live &&
    !isStart &&
    place.kind !== 'decisions' &&
    opened &&
    state.kind !== 'error' &&
    file?.kind !== 'binary' &&
    file?.kind !== 'error';
  const waiting = area.active || isResizing;
  const update: PanelBarProps['update'] = page.updateReady
    ? {
        label: PREVIEW_COPY.update,
        hint: PREVIEW_COPY.appUpdateHint,
        disabled: waiting,
        run: navigation.reload,
      }
    : content.updateReady
      ? {
          label: PREVIEW_COPY.update,
          hint: PREVIEW_COPY.updateHint,
          disabled: waiting,
          run: content.applyUpdate,
        }
      : content.refreshFailed
        ? {
            label: PREVIEW_COPY.retryUpdate,
            hint: PREVIEW_COPY.retryUpdateHint,
            disabled: waiting,
            run: content.reload,
          }
        : null;
  const hidden = isHidden(tab);

  const onOpenPlace = useCallback(
    (next: PanelPlace, how: { newTab: boolean }) => {
      const title = titleOf(next);
      if (how.newTab) panelStore.openPlace(panelKey, next, title, { newTab: true });
      else panelStore.navigate(panelKey, tab.id, next, title);
    },
    [panelKey, tab.id]
  );
  const artifactKey = place.kind === 'artifact' ? place.key : undefined;
  const reportRenderError = useMemo(
    () =>
      onRenderError &&
      ((error: Parameters<typeof onRenderError>[0]) => onRenderError({ ...error, artifactKey })),
    [artifactKey, onRenderError]
  );

  const renderLayer = (layer: ContentLayer, role: 'current' | 'outgoing') => (
    <div
      key={layer.entry.id}
      className="br-preview-layer"
      data-preview-layer={role}
      data-preview-file-kind={layer.state.kind === 'file' ? layer.state.preview.kind : undefined}
      data-preview-empty={layer.entry.place.kind === 'start' ? '' : undefined}
      data-enter={role === 'current' && layers.animate ? '' : undefined}
      aria-hidden={role === 'outgoing' ? true : undefined}
      // `inert` keeps a fading layer out of the tab order and the pointer's way.
      {...(role === 'outgoing' ? { inert: true } : {})}
    >
      {/* The bar is the incoming tab's: a fading layer puts nothing into it. The
          gate wraps BOTH roles, so a layer going out is not remounted. */}
      <BarSpecGate detached={role === 'outgoing'}>
        <FigurePlaceContext.Provider value="panel">
          {layer.entry.place.kind === 'start' ? (
            <StartPage field={field} sessionId={sessionId} workingDir={workingDir} />
          ) : layer.entry.place.kind === 'web' ? (
            <WebPageView
              panelKey={panelKey}
              tabId={tab.id}
              entry={layer.entry}
              isResizing={isResizing}
            />
          ) : (
            <PreviewBody
              key={`${layer.entry.id}:${layer.draw}`}
              panelKey={panelKey}
              entry={layer.entry}
              state={layer.state}
              role={role}
              surface={surface}
              sessionId={sessionId}
              workingDir={workingDir}
              readOnly={readOnly}
              isResizing={isResizing}
              onOpenPlace={onOpenPlace}
              onDirty={content.onDirty}
              onRenderError={reportRenderError}
              onPrompt={onPrompt}
            />
          )}
        </FigurePlaceContext.Provider>
      </BarSpecGate>
    </div>
  );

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
        aria-label={PREVIEW_COPY.panel}
        data-testid="artifact-viewer"
        // What the panel's own keys are matched against: a keystroke landing inside this
        // subtree is aimed at the panel's tabs, anything else at the chat's.
        // Deliberately not the testid above — behaviour must not hang off a
        // promise we only made to tests.
        {...{ [ARTIFACT_PANEL_ATTR]: panelKey }}
        // The strip and the bar fade with the body (preview-panel.css), keyed on
        // the same open state the body's motion follows, so no part of the panel
        // appears or vanishes in a single frame.
        data-panel-open={isOpen ? 'true' : 'false'}
        data-drop-zone={drop.shield ? 'true' : undefined}
        {...drop.handlers}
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
        {live && tabs.some(declined) && (
          <AgentModel panelKey={panelKey} sessionId={sessionId} onPublic={setPublicModel} />
        )}
        {/* Keep the strip level with the chat header beside it. */}
        <PanelTabStrip
          tabState={tabState}
          measures={stripMeasures}
          pointer={stripPointer}
          activateTab={activateTab}
          closeTab={closeTab}
          onNewTab={surface === 'chat' ? newTab : undefined}
          onHide={live ? hideTab : undefined}
          previewContentId={previewContentId}
          folded={folded}
          onUnfold={onUnfold}
          actions={
            <>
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

        <BarSpecScope>
          <Bar
            name={name}
            tree={tree.available ? tree : null}
            navigation={navigation}
            history={hasHistory}
            reload={hasReload}
            location={
              <LocationField
                field={field}
                text={locationText}
                full={full}
                isStart={isStart}
                placeholder={
                  isBrowserSurface()
                    ? PREVIEW_COPY.typePath
                    : field.website
                      ? PREVIEW_COPY.typeAddress
                      : PREVIEW_COPY.typeAddressOrPath
                }
              />
            }
            isEditing={field.editing}
            pageSpec={place.kind === 'web' ? page.spec : undefined}
            update={update}
            area={canSelectArea ? area : null}
            agent={live && !isStart ? { hidden, toggle: () => hideTab(tab.id, !hidden) } : null}
          />
          {field.refused && <LocationRefusal field={field} />}
          {page.rows}
          <div
            id={previewContentId}
            data-testid="artifact-preview-content"
            data-preview-open={isOpen ? 'true' : 'false'}
            ref={bodyRef}
            className="br-preview-body br-panel-body relative z-0 flex min-h-0 flex-1 overflow-hidden"
          >
            {tree.pane}
            <QuotedTextSelection
              source={quoteSource}
              sourceKey={placeKey(place)}
              selection={quotedSelection}
              readOnly={readOnly || !isOpen || folded || !(sessionId || quoteScope)}
            >
              <div
                ref={contentRef}
                className="br-panel-content relative min-h-0 min-w-0 flex-1 overflow-hidden"
                inert={tree.contentInert || listed ? true : undefined}
              >
                {isResizing && (
                  <div
                    data-testid="artifact-resize-shield"
                    aria-hidden="true"
                    className="absolute inset-0 z-50 cursor-col-resize"
                  />
                )}
                {area.overlay}
                {layers.outgoing && renderLayer(layers.outgoing, 'outgoing')}
                {renderLayer({ entry, state, draw: content.draw }, 'current')}
              </div>
            </QuotedTextSelection>
            {listed && (
              <div className="br-start-over">
                <StartPage field={field} sessionId={sessionId} workingDir={workingDir} />
              </div>
            )}
          </div>
        </BarSpecScope>
        {drop.shield && (
          // Over the content while a file is dragged in the window: a figure's frame would take
          // the drop for itself.
          <div
            className="br-panel-drop"
            data-testid="panel-drop"
            data-over={drop.over ? '' : undefined}
          >
            {drop.over && PREVIEW_COPY.dropToOpen}
          </div>
        )}
      </aside>
    </PreviewPanelPresence>
  );
}

/** The bar with what the content in front declares. Only this is drawn again when that changes. */
function Bar({
  pageSpec,
  ...props
}: Omit<PanelBarProps, 'spec'> & {
  /** A website's, which is not declared by its content. Undefined for every other place. */
  pageSpec: PanelBarProps['spec'] | undefined;
}) {
  const shown = useShownBarSpec();
  return <PanelBar {...props} spec={pageSpec === undefined ? shown : pageSpec} />;
}

/** Says which public model's provider would read the panel, while that is the question. */
function AgentModel({
  panelKey,
  sessionId,
  onPublic,
}: {
  panelKey: PanelKey;
  sessionId?: string;
  onPublic: (provider: string | null) => void;
}) {
  const model = useAgentModel(panelKey, sessionId);
  const provider = model.isPublic ? model.provider : null;
  useEffect(() => {
    onPublic(provider);
    return () => onPublic(null);
  }, [provider, onPublic]);
  return null;
}
