import { useEffect, useRef, useState, type RefObject } from 'react';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { panelStore } from './panelStore';
import type { EntryFacts } from './panelTypes';
import { LOADING_PREVIEW, type PreviewState } from './previewState';

/**
 * What a loaded file says about its entry, for what the model is told about the panel (panel.md
 * 2.4): its format, whether it is a folder, and whether it could not be read (missing and refused
 * read alike). Null for anything that is not a file.
 */
export function factsOfPreview(preview: PreviewState): EntryFacts | null {
  if (preview.kind !== 'file') return null;
  const file = preview.preview;
  if (!file.found) return { format: undefined, folder: false, missing: true };
  return {
    format: file.kind === 'document' ? file.format : file.kind,
    folder: file.kind === 'directory' || file.kind === 'gitDirectory',
    missing: false,
  };
}

/**
 * Loads the front tab's content, keeps what each tab last showed, and holds back an update.
 * Keys are the panel's entry ids: what a tab shows now, kept while the tab keeps it.
 */
export function usePreviewLoader({
  activeArtifact,
  activeSourceKey,
  tabKeys,
  sessionId,
  previewBodyRef,
  isAnnotating,
  isResizing,
  refreshRevision,
  onFilePreviewRevisionChange,
}: {
  activeArtifact: ArtifactSource | null;
  activeSourceKey: string | null;
  /** The key each open tab shows now. */
  tabKeys: readonly string[];
  sessionId?: string;
  previewBodyRef: RefObject<HTMLDivElement | null>;
  isAnnotating: boolean;
  isResizing: boolean;
  refreshRevision: number;
  onFilePreviewRevisionChange?: (revision: string | null) => void;
}) {
  const [preview, setPreview] = useState<PreviewState>(LOADING_PREVIEW);
  const [previewSourceKey, setPreviewSourceKey] = useState<string | null>(null);
  // The refresh scope (session + source) `preview` was loaded for, as state, so
  // the render can tell a stale scope's preview from this one's.
  const [previewScope, setPreviewScope] = useState('');
  const previewRef = useRef(preview);
  previewRef.current = preview;
  // The refresh scope (session + source) the `preview` state belongs to.
  const loadedScopeRef = useRef('');
  /**
   * STALE-WHILE-LOADING (spec 3.8). The last preview each tab showed, keyed by
   * its refresh scope. Activating a tab renders this at once and refreshes it in
   * the background, so a tab that has been seen never flashes a loading state
   * again — the file is re-read, and only a CHANGED revision re-renders.
   */
  const previewCacheRef = useRef(new Map<string, PreviewState>());
  const refreshTrackerRef = useRef({ scope: '', revision: refreshRevision });
  const [fileRefresh, setFileRefresh] = useState({ scope: '', revision: 0 });
  const [updateReady, setUpdateReady] = useState(false);
  const [refreshFailed, setRefreshFailed] = useState(false);
  const deferredRefreshRef = useRef(false);
  const htmlDirtyRef = useRef(false);
  /** The entry whose page has a form the person typed in, told to the store as `unsaved`. */
  const dirtyEntryRef = useRef<string | null>(null);
  const manualRefreshRef = useRef(false);
  const interactionRef = useRef({ isAnnotating, isResizing });
  interactionRef.current = { isAnnotating, isResizing };

  const refreshScope = JSON.stringify([sessionId, activeSourceKey]);
  const fileRefreshRevision = fileRefresh.scope === refreshScope ? fileRefresh.revision : 0;

  useEffect(() => {
    const tracker = refreshTrackerRef.current;
    if (tracker.scope !== refreshScope) {
      refreshTrackerRef.current = { scope: refreshScope, revision: refreshRevision };
      setUpdateReady(false);
      setRefreshFailed(false);
      deferredRefreshRef.current = false;
      htmlDirtyRef.current = false;
      // The page that held the typing has left the screen, and what was typed with it.
      if (dirtyEntryRef.current) panelStore.noteFacts(dirtyEntryRef.current, { unsaved: false });
      dirtyEntryRef.current = null;
      return;
    }
    if (
      activeArtifact?.kind !== 'file' ||
      (tracker.revision === refreshRevision && !deferredRefreshRef.current)
    )
      return;
    const focused = document.activeElement;
    const editing =
      focused instanceof HTMLElement &&
      previewBodyRef.current?.contains(focused) &&
      (focused.matches('input, textarea, select, iframe, [role="textbox"]') ||
        focused.isContentEditable);
    if (isAnnotating || isResizing || editing || htmlDirtyRef.current) {
      setUpdateReady(true);
      return;
    }
    tracker.revision = refreshRevision;
    deferredRefreshRef.current = false;
    setUpdateReady(false);
    setFileRefresh((previous) => ({ scope: refreshScope, revision: previous.revision + 1 }));
  }, [
    activeArtifact?.kind,
    isAnnotating,
    isResizing,
    previewBodyRef,
    refreshRevision,
    refreshScope,
  ]);

  useEffect(() => {
    let cancelled = false;
    const manualRefresh = manualRefreshRef.current;
    manualRefreshRef.current = false;
    // What this scope showed last: the live state when it is still this scope's,
    // otherwise the cache a tab switch left behind.
    const cached = previewCacheRef.current.get(refreshScope);
    const previous =
      loadedScopeRef.current === refreshScope ? previewRef.current : (cached ?? LOADING_PREVIEW);
    const retainPrevious = previous.kind === 'file' && previous.preview.found;

    /** Show `next` for this scope and remember it for the next activation. */
    const show = (next: PreviewState) => {
      previewCacheRef.current.set(refreshScope, next);
      loadedScopeRef.current = refreshScope;
      const facts = factsOfPreview(next);
      if (facts && activeSourceKey) panelStore.noteFacts(activeSourceKey, facts);
      setPreview(next);
    };

    const publishFile = (response: ArtifactFilePreview) => {
      if (cancelled) return;
      const focused = document.activeElement;
      const editing =
        focused instanceof HTMLElement &&
        previewBodyRef.current?.contains(focused) &&
        (focused.matches('input, textarea, select, iframe, [role="textbox"]') ||
          focused.isContentEditable);
      if (
        retainPrevious &&
        (interactionRef.current.isAnnotating ||
          interactionRef.current.isResizing ||
          editing ||
          (htmlDirtyRef.current && !manualRefresh))
      ) {
        deferredRefreshRef.current = true;
        setUpdateReady(true);
        return;
      }
      if (!response.found && retainPrevious) {
        // The last version stays on screen, but the file can no longer be read.
        if (activeSourceKey) panelStore.noteFacts(activeSourceKey, { missing: true });
        setRefreshFailed(true);
        return;
      }
      setRefreshFailed(false);
      if (
        retainPrevious &&
        previous.kind === 'file' &&
        'revision' in response &&
        response.revision &&
        'revision' in previous.preview &&
        response.revision === previous.preview.revision &&
        (response.kind !== 'html' ||
          (previous.preview.kind === 'html' &&
            response.preparedHtml === previous.preview.preparedHtml))
      )
        return;
      htmlDirtyRef.current = false;
      if (dirtyEntryRef.current) panelStore.noteFacts(dirtyEntryRef.current, { unsaved: false });
      dirtyEntryRef.current = null;
      show({ kind: 'file', preview: response });
    };

    async function loadPreview() {
      if (!activeArtifact || !activeSourceKey) return;
      setPreviewSourceKey(activeSourceKey);
      setPreviewScope(refreshScope);
      if (loadedScopeRef.current !== refreshScope) {
        // A tab that has been seen shows its last preview at once (and never a
        // loading state); a first visit shows the quiet skeleton.
        loadedScopeRef.current = refreshScope;
        setPreview(cached ?? LOADING_PREVIEW);
      } else if (!retainPrevious && previous.kind !== 'loading' && !cached) {
        setPreview(LOADING_PREVIEW);
      }

      if (activeArtifact.kind === 'html') {
        try {
          const prepared = await window.electron.prepareArtifactHtml({
            html: activeArtifact.html,
          });
          if (!cancelled) show({ kind: 'html', html: prepared.html });
        } catch {
          if (!cancelled) show({ kind: 'html', html: activeArtifact.html });
        }
        return;
      }

      if (activeArtifact.kind === 'externalUrl') {
        let managedApp = false;
        try {
          managedApp =
            (await window.electron.embeddedBrowser.isManagedAppUrl?.(activeArtifact.url)) === true;
        } catch {
          managedApp = false;
        }
        if (!cancelled) {
          const current = previewCacheRef.current.get(refreshScope);
          // Same answer as last time: keep the object, so nothing re-renders.
          if (
            current?.kind !== 'externalUrl' ||
            current.url !== activeArtifact.url ||
            current.managedApp !== managedApp
          ) {
            show({ kind: 'externalUrl', url: activeArtifact.url, managedApp });
          }
        }
        return;
      }

      if (activeArtifact.kind === 'mcpResource') {
        show({ kind: 'mcpResource' });
        return;
      }

      if (activeArtifact.kind === 'decisions') {
        show({ kind: 'decisions' });
        return;
      }

      // Nothing makes a `view` source yet, so there is nothing to load for one.
      if (activeArtifact.kind === 'view') return;

      try {
        // No cast: the preload IPC contract and the shared ArtifactFilePreview
        // union are kept in lockstep, so the result assigns structurally.
        const response: ArtifactFilePreview = await window.electron.readArtifactFile(
          activeArtifact.path
        );
        if (cancelled) return;
        if (response.kind === 'html') {
          // An HTML file the agent wrote gets a Preview/Raw toggle, like markdown:
          // keep it a file preview (so `text` remains the raw source) and attach a
          // security-prepared copy for the rendered Preview. A `ui://` figure
          // resource is `artifact.kind === 'html'` and took the branch above, so it
          // still renders figure-only with no raw source — only real files land here.
          let preparedHtml = response.text;
          try {
            const prepared = await window.electron.prepareArtifactHtml({
              html: response.text,
            });
            preparedHtml = prepared.html;
          } catch {
            if (retainPrevious) {
              if (!cancelled) setRefreshFailed(true);
              return;
            }
            // Preparation failed; fall back to the raw HTML for the Preview.
          }
          publishFile({ ...response, preparedHtml });
          return;
        }
        publishFile(response);
      } catch (error) {
        if (!cancelled) {
          if (retainPrevious) setRefreshFailed(true);
          else
            show({
              kind: 'error',
              message: error instanceof Error ? error.message : 'Could not open artifact.',
            });
        }
      }
    }

    loadPreview();
    return () => {
      cancelled = true;
    };
  }, [activeArtifact, activeSourceKey, fileRefreshRevision, previewBodyRef, refreshScope]);

  // A closed tab keeps no preview: the cache is for tabs that can still be
  // switched back to, and a file's bytes (a PDF, a deck) are not small. Scopes are
  // the same string `refreshScope` builds for each tab.
  useEffect(() => {
    const open = new Set(tabKeys.map((key) => JSON.stringify([sessionId, key])));
    for (const scope of previewCacheRef.current.keys()) {
      if (!open.has(scope)) previewCacheRef.current.delete(scope);
    }
  }, [sessionId, tabKeys]);

  /**
   * What the panel last loaded for a tab's file, so its glyph follows the content
   * (a folder, a repository, an image) and not only the name: a path cannot say
   * whether it is a directory. Read from the same cache stale-while-loading keeps,
   * which `show()` fills in the same step that sets `preview`, so the render a
   * landed preview causes is the one that sees it.
   */
  const loadedKindOf = (key: string) => {
    const cached = previewCacheRef.current.get(JSON.stringify([sessionId, key]));
    return cached?.kind === 'file' ? cached.preview.kind : undefined;
  };

  useEffect(() => {
    if (activeArtifact?.kind !== 'file') return;
    const trackDirty = (event: MessageEvent) => {
      if (event.data?.type !== 'biorouter-artifact-dirty') return;
      const frames = previewBodyRef.current?.querySelectorAll(
        'iframe[name="biorouter-artifact-preview"]'
      );
      if (
        frames &&
        [...frames].some((frame) => (frame as HTMLIFrameElement).contentWindow === event.source)
      ) {
        htmlDirtyRef.current = true;
        if (activeSourceKey) {
          dirtyEntryRef.current = activeSourceKey;
          panelStore.noteFacts(activeSourceKey, { unsaved: true });
        }
      }
    };
    window.addEventListener('message', trackDirty);
    return () => window.removeEventListener('message', trackDirty);
  }, [activeArtifact?.kind, activeSourceKey, previewBodyRef, refreshScope]);

  useEffect(() => {
    const revision =
      preview.kind === 'file' && previewSourceKey === activeSourceKey
        ? 'revision' in preview.preview
          ? preview.preview.revision || null
          : null
        : null;
    onFilePreviewRevisionChange?.(revision);
  }, [activeSourceKey, onFilePreviewRevisionChange, preview, previewSourceKey]);

  useEffect(
    () => () => {
      onFilePreviewRevisionChange?.(null);
    },
    [onFilePreviewRevisionChange]
  );

  // The preview for the ACTIVE tab: the live state when it was loaded for this
  // scope, else what this tab showed last (stale-while-loading), else nothing yet.
  const visiblePreview: PreviewState = !activeSourceKey
    ? LOADING_PREVIEW
    : previewScope === refreshScope && previewSourceKey === activeSourceKey
      ? preview
      : (previewCacheRef.current.get(refreshScope) ?? LOADING_PREVIEW);

  /** The update button: read the file again now, whatever held the new version back. */
  const applyUpdate = () => {
    refreshTrackerRef.current.revision = refreshRevision;
    deferredRefreshRef.current = false;
    manualRefreshRef.current = true;
    setUpdateReady(false);
    setFileRefresh((previous) => ({
      scope: refreshScope,
      revision: previous.revision + 1,
    }));
  };

  return {
    preview,
    previewSourceKey,
    visiblePreview,
    loadedKindOf,
    updateReady,
    refreshFailed,
    applyUpdate,
  };
}
