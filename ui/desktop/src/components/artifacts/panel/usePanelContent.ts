import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { PanelFolderListing, PanelWatchRequest } from '../../../preload';
import { isWindowResizing } from '../../../styles/motion';
import { useArtifactChat, type ArtifactIndexStore } from '../ArtifactChatContext';
import type { ArtifactSource } from '../artifactTypes';
import { resolveArtifactPath } from '../artifactUtils';
import { resolveArtifact } from './artifactBodies';
import { cachedContent, forgetContent, keepContent, touchContent } from './contentCache';
import { loadContent } from './loadContent';
import { currentEntry, entryIdsOf } from './panelHistory';
import { panelStore } from './panelStore';
import type { EntryFacts, PanelKey, PanelPlace, PanelTab } from './panelTypes';
import { LOADING_PREVIEW, type PreviewState } from './previewState';

/* ------------------------------------------------------------------ watching */

/** The most paths one window may name; main takes no more. */
const MAX_WATCHED = 128;
/** The set is sent at most this often. */
const WATCH_SEND_MS = 100;

type WatchListener = (changed: ReadonlySet<string>) => void;

const watchers = new Map<
  symbol,
  { requests: readonly PanelWatchRequest[]; listener: WatchListener }
>();
let sentWatch = '[]';
let sentWatchAt = Number.NEGATIVE_INFINITY;
let watchTimer: ReturnType<typeof setTimeout> | null = null;
let stopHearing: (() => void) | null = null;

function sendWatch(): void {
  watchTimer = null;
  // The send comes due on a timer, so the window can be gone by then (a test file's environment
  // torn down under a panel it just closed). There is nobody left to tell.
  const files = typeof window === 'undefined' ? undefined : window.electron?.panelFiles;
  if (!files) return;
  const wanted = new Map<string, PanelWatchRequest>();
  for (const { requests } of watchers.values()) {
    for (const request of requests) wanted.set(`${request.kind} ${request.path}`, request);
  }
  // Files first: past the limit it is a folder's listing that goes without.
  const paths = [...wanted.values()]
    .sort((a, b) => Number(a.kind === 'folder') - Number(b.kind === 'folder'))
    .slice(0, MAX_WATCHED);
  const text = JSON.stringify(paths);
  if (text === sentWatch) return;
  sentWatch = text;
  sentWatchAt = Date.now();
  void files.watch(paths).catch(() => {});
}

function planWatch(): void {
  watchTimer ??= setTimeout(sendWatch, Math.max(0, sentWatchAt + WATCH_SEND_MS - Date.now()));
}

/**
 * Watches files and folders for as long as something on screen shows them (panel.md 14.1). Main
 * takes one complete set per window, so what every panel part wants is put together here. The
 * listener hears the paths as they were given. Returns stop. Nothing happens in `biorouter serve`.
 */
export function watchPanelPaths(
  requests: readonly PanelWatchRequest[],
  listener: WatchListener
): () => void {
  const files = window.electron?.panelFiles;
  if (!files || requests.length === 0) return () => {};
  const id = Symbol('watch');
  watchers.set(id, { requests, listener });
  stopHearing ??= files.onChanged((paths) => {
    const changed = new Set(paths);
    for (const watcher of [...watchers.values()]) {
      if (watcher.requests.some((request) => changed.has(request.path))) watcher.listener(changed);
    }
  });
  planWatch();
  return () => {
    watchers.delete(id);
    if (watchers.size === 0) {
      stopHearing?.();
      stopHearing = null;
    }
    planWatch();
  };
}

function usePanelWatch(requests: readonly PanelWatchRequest[], listener: WatchListener): void {
  const latest = useRef(listener);
  latest.current = listener;
  const wanted = JSON.stringify(requests);
  useEffect(
    () =>
      watchPanelPaths(JSON.parse(wanted) as PanelWatchRequest[], (changed) =>
        latest.current(changed)
      ),
    [wanted]
  );
}

/** Tests only. */
export function resetPanelWatchForTests(): void {
  if (watchTimer !== null) clearTimeout(watchTimer);
  stopHearing?.();
  watchers.clear();
  listings.clear();
  listingReads.clear();
  sentWatch = '[]';
  sentWatchAt = Number.NEGATIVE_INFINITY;
  watchTimer = null;
  stopHearing = null;
}

/* ------------------------------------------------------------------ folders */

/** Folders listed lately, so a folder opened again is drawn at once and read behind that. */
const listings = new Map<string, PanelFolderListing>();
const MAX_LISTINGS = 64;
/** The newest read of each folder; an older one that answers later is dropped. */
const listingReads = new Map<string, number>();
const listingListeners = new Set<(path: string) => void>();

async function readFolder(path: string): Promise<void> {
  const files = window.electron?.panelFiles;
  if (!files) return;
  const ticket = (listingReads.get(path) ?? 0) + 1;
  listingReads.set(path, ticket);
  const listing = await files.list(path).catch((): PanelFolderListing => ({ found: false }));
  if (listingReads.get(path) !== ticket) return;
  listingReads.delete(path);
  const same = JSON.stringify(listings.get(path)) === JSON.stringify(listing);
  const next = same ? (listings.get(path) ?? listing) : listing;
  listings.delete(path);
  listings.set(path, next);
  for (const oldest of listings.keys()) {
    if (listings.size <= MAX_LISTINGS) break;
    listings.delete(oldest);
  }
  if (!same) for (const listener of [...listingListeners]) listener(path);
}

/** A folder's listing as it was last read, or undefined. */
export const folderListing = (path: string): PanelFolderListing | undefined => listings.get(path);

/**
 * One level of each of `paths`, read when it is first asked for, kept current while it is on
 * screen. A path that has not answered yet is undefined; one that cannot be read is
 * `{ found: false }` (`folderListing`). `visible` false reads and watches nothing.
 */
export function useFolders(paths: readonly string[], visible = true): void {
  const [, redraw] = useState(0);
  const asked = useRef(new Set<string>());
  const wanted = JSON.stringify(visible ? paths : []);

  useEffect(() => {
    const listener = (path: string) => {
      if (asked.current.has(path)) redraw((count) => count + 1);
    };
    listingListeners.add(listener);
    const seen = asked.current;
    return () => {
      listingListeners.delete(listener);
      seen.clear();
    };
  }, []);

  useEffect(() => {
    const now = JSON.parse(wanted) as string[];
    const fresh = now.filter((path) => !asked.current.has(path));
    asked.current.clear();
    for (const path of now) asked.current.add(path);
    for (const path of fresh) void readFolder(path);
  }, [wanted]);

  usePanelWatch(
    visible ? paths.map((path) => ({ path, kind: 'folder' as const })) : [],
    (changed) => {
      for (const path of asked.current) if (changed.has(path)) void readFolder(path);
    }
  );
}

/* ------------------------------------------------------------------ content */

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

/** Something a reader can read, as against a wait or a refusal. */
function isContent(state: PreviewState): boolean {
  if (state.kind === 'file') return state.preview.found;
  return state.kind !== 'loading' && state.kind !== 'error';
}

/** Whether drawing `next` would change nothing that `shown` draws. */
export function sameContent(shown: PreviewState, next: PreviewState): boolean {
  if (shown.kind === 'file' && next.kind === 'file') {
    const a = shown.preview;
    const b = next.preview;
    if (a.kind !== b.kind || a.path !== b.path) return false;
    if (a.kind === 'error' && b.kind === 'error') return a.error === b.error && a.code === b.code;
    // A folder's own parts list its levels and keep them current.
    if (a.kind === 'directory' || a.kind === 'gitDirectory') return true;
    if (a.kind === 'binary' && b.kind === 'binary') return a.size === b.size;
    if (a.kind === 'html' && b.kind === 'html' && a.preparedHtml !== b.preparedHtml) return false;
    if ('revision' in a && 'revision' in b && (a.revision || b.revision)) {
      return a.revision === b.revision;
    }
    return 'text' in a && 'text' in b && a.text === b.text;
  }
  if (shown.kind === 'html' && next.kind === 'html') return shown.html === next.html;
  if (shown.kind === 'externalUrl' && next.kind === 'externalUrl') {
    return shown.url === next.url && shown.managedApp === next.managedApp;
  }
  if (shown.kind === 'error' && next.kind === 'error') return shown.message === next.message;
  return shown.kind === next.kind && shown.kind !== 'loading';
}

/** The same body, made again: the index hands out a new object for each new message. */
function sameSource(a: ArtifactSource | null, b: ArtifactSource | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (a.kind === 'html' && b.kind === 'html') return a.html === b.html;
  if (a.kind === 'externalUrl' && b.kind === 'externalUrl') return a.url === b.url;
  if (a.kind === 'mcpResource' && b.kind === 'mcpResource') return a.resource === b.resource;
  if (a.kind === 'view' && b.kind === 'view') {
    return a.surface === b.surface && a.componentId === b.componentId;
  }
  if (a.kind === 'file' && b.kind === 'file') return a.path === b.path;
  return false;
}

const noSubscription = () => () => {};

/** An artifact's body as the chat has it now; null for any other place. */
function useArtifactSource(
  index: ArtifactIndexStore | null,
  place: PanelPlace | null
): ArtifactSource | null {
  const key = place?.kind === 'artifact' ? place.key : null;
  const read = () => (key === null ? undefined : index?.get().current(key));
  const current = useSyncExternalStore(index?.subscribe ?? noSubscription, read, read);
  const source = key === null ? null : (current?.source() ?? resolveArtifact(null, key));
  const kept = useRef<ArtifactSource | null>(null);
  if (!sameSource(kept.current, source)) kept.current = source;
  return kept.current;
}

/** What is known of the entry on screen, between renders. */
interface Shown {
  entryId: string;
  state: PreviewState;
  source: ArtifactSource | null;
  /** A form in its page was typed in. */
  dirty: boolean;
  /** A newer version was read and held back. */
  behind: boolean;
  /** The person asked for the newest version, whatever holds it. */
  now: boolean;
  /** Draw it again even when it is the same. */
  again: boolean;
  /** Reads started, and the newest of them that answered. */
  started: number;
  answered: number;
  left: boolean;
  later: ReturnType<typeof setTimeout> | null;
}

interface Drawn {
  entryId: string | null;
  state: PreviewState;
  updateReady: boolean;
  refreshFailed: boolean;
  draw: number;
}

const NOTHING: Drawn = {
  entryId: null,
  state: LOADING_PREVIEW,
  updateReady: false,
  refreshFailed: false,
  draw: 0,
};

/** How long after a resize was seen it is looked at again. */
const RESIZE_WAIT_MS = 100;

/**
 * The front tab's content (panel.md 14): loads it, keeps it across tabs and chats, and reads it
 * again when the file changes on disk, so an edit anywhere is drawn in place within a second.
 *
 * A read of the same content draws nothing. The last good content stays when a read fails, and
 * `refreshFailed` says so. Only a form the person typed in (`onDirty`) or an area being selected
 * (`held`) keeps a new version waiting; then `updateReady` is true and `applyUpdate` draws it.
 */
export function usePanelContent({
  panelKey,
  tab,
  visible,
  held,
  workingDir,
  resizing = false,
  refreshRevision = 0,
}: {
  panelKey: PanelKey;
  tab: PanelTab | null;
  /** The panel is open and its chat is on screen. Otherwise nothing is read or watched. */
  visible: boolean;
  /** An area of the content is being selected. */
  held: boolean;
  workingDir?: string;
  /** The panel's own edge is being dragged: a new version waits for the end of the drag. */
  resizing?: boolean;
  /** `useArtifactLiveRefresh`: how `biorouter serve`, which watches nothing, hears of an edit. */
  refreshRevision?: number;
}): {
  state: PreviewState;
  updateReady: boolean;
  applyUpdate(): void;
  refreshFailed: boolean;
  reload(): void;
  onDirty(): void;
  /** Goes up when Reload draws the same content again: part of the key of what draws it. */
  draw: number;
} {
  const index = useArtifactChat()?.index ?? null;
  const entry = currentEntry(tab);
  const entryId = entry?.id ?? null;
  const source = useArtifactSource(index, entry?.place ?? null);

  const entryPlace = entry?.place ?? null;
  const place = useMemo<PanelPlace | null>(() => {
    if (entryPlace?.kind !== 'file') return entryPlace;
    return {
      ...entryPlace,
      path: resolveArtifactPath(entryPlace.path, workingDir) ?? entryPlace.path,
    };
  }, [entryPlace, workingDir]);

  const [drawn, setDrawn] = useState<Drawn>(NOTHING);
  const shown = useRef<Shown | null>(null);

  // What the entry on screen showed last, at once: never a wait for something already seen.
  const mine = drawn.entryId === entryId ? drawn : null;
  const state =
    entryId === null ? LOADING_PREVIEW : (mine?.state ?? cachedContent(entryId) ?? LOADING_PREVIEW);

  useEffect(() => {
    if (entryId === null) return;
    const kept = cachedContent(entryId) ?? LOADING_PREVIEW;
    const record: Shown = {
      entryId,
      state: kept,
      source: null,
      dirty: false,
      behind: false,
      now: false,
      again: false,
      started: 0,
      answered: 0,
      left: false,
      later: null,
    };
    shown.current = record;
    touchContent(entryId);
    setDrawn({ ...NOTHING, entryId, state: kept });
    return () => {
      record.left = true;
      if (record.later !== null) clearTimeout(record.later);
      // The page that held the typing has left the screen, and what was typed with it.
      if (record.dirty) panelStore.noteFacts(entryId, { unsaved: false });
      if (shown.current === record) shown.current = null;
    };
  }, [entryId]);

  const latest = useRef({ place, source, index, held, resizing });
  latest.current = { place, source, index, held, resizing };

  const read = useCallback(async () => {
    const record = shown.current;
    const { place: reading, source: body, index: chat } = latest.current;
    if (!record || !reading || reading.kind === 'start') return;
    // The chat is still loading, so nothing can say yet whether it has this figure.
    const made = chat?.get();
    if (reading.kind === 'artifact' && !body && made && made.lastTurn + made.entries.length === 0) {
      return;
    }
    const ticket = ++record.started;
    const next = await loadContent(reading, { index: chat?.get() ?? null });
    // A newer read has answered: this one is the older version.
    if (record.left || ticket < record.answered) return;
    record.answered = ticket;

    const note = (patch: Partial<Drawn>) =>
      setDrawn((before) => {
        if (before.entryId !== record.entryId) return before;
        const after = { ...before, ...patch };
        return (Object.keys(patch) as (keyof Drawn)[]).every((key) => before[key] === after[key])
          ? before
          : after;
      });
    const hasContent = isContent(record.state);

    if (hasContent && !isContent(next)) {
      // What was read last stays. Only a file can come back, so only a file offers Retry.
      record.now = false;
      record.again = false;
      if (reading.kind === 'file') {
        panelStore.noteFacts(record.entryId, { missing: true });
        note({ refreshFailed: true });
      }
      return;
    }

    const unprepared =
      hasContent &&
      next.kind === 'file' &&
      next.preview.kind === 'html' &&
      next.preview.preparedHtml === undefined &&
      record.state.kind === 'file' &&
      record.state.preview.kind === 'html' &&
      record.state.preview.preparedHtml !== undefined;
    if (unprepared) {
      note({ refreshFailed: true });
      return;
    }

    const facts = factsOfPreview(next);
    if (facts) panelStore.noteFacts(record.entryId, facts);

    // A resource is drawn from its source, so a new one is drawn though the state says the same.
    const same =
      sameContent(record.state, next) && (next.kind !== 'mcpResource' || record.source === body);
    if (same && !record.again) {
      record.behind = false;
      record.now = false;
      note({ updateReady: false, refreshFailed: false });
      return;
    }

    if (hasContent && !record.now) {
      if (record.dirty || latest.current.held) {
        record.behind = true;
        note({ updateReady: true, refreshFailed: false });
        return;
      }
      if (latest.current.resizing || isWindowResizing()) {
        // It is read again after the drag, with no button for a wait this short.
        record.later ??= setTimeout(() => {
          record.later = null;
          void read();
        }, RESIZE_WAIT_MS);
        return;
      }
    }

    const { again } = record;
    if (record.dirty) panelStore.noteFacts(record.entryId, { unsaved: false });
    Object.assign(record, {
      state: next,
      source: body,
      dirty: false,
      behind: false,
      now: false,
      again: false,
    });
    keepContent(record.entryId, next);
    setDrawn((before) => ({
      entryId: record.entryId,
      state: next,
      updateReady: false,
      refreshFailed: false,
      draw: before.entryId === record.entryId && again ? before.draw + 1 : before.draw,
    }));
  }, []);

  // Read when shown, when it goes elsewhere, and when it is opened again (`openedAt`).
  const readKey =
    place?.kind === 'file' ? place.path : place?.kind === 'web' ? place.url : (entryId ?? '');
  const openedAt = entry?.openedAt ?? 0;
  useEffect(() => {
    if (visible && entryId !== null) void read();
  }, [visible, entryId, readKey, openedAt, source, refreshRevision, read]);

  // The selection ended: the version that waited for it is drawn.
  useEffect(() => {
    if (!held && shown.current?.behind && !shown.current.dirty) void read();
  }, [held, read]);

  const isFolder =
    state.kind === 'file' &&
    (state.preview.kind === 'directory' || state.preview.kind === 'gitDirectory');
  // A folder's listing and the tree watch their own folders.
  const watched = visible && place?.kind === 'file' && !isFolder ? place.path : null;
  usePanelWatch(watched === null ? [] : [{ path: watched, kind: 'file' }], () => void read());

  // What no tab holds any more is forgotten: a closed tab, history cut by a new step.
  useEffect(() => {
    let known = entryIdsOf(panelStore.get(panelKey));
    return panelStore.subscribe(panelKey, () => {
      const panel = panelStore.get(panelKey);
      const now = entryIdsOf(panel);
      // The panel moved to the chat it started: its tabs are there, not gone.
      if (panel.tabs.length === 0) return;
      for (const id of known) if (!now.has(id)) forgetContent(id);
      known = now;
    });
  }, [panelKey]);

  const applyUpdate = useCallback(() => {
    if (!shown.current) return;
    shown.current.now = true;
    void read();
  }, [read]);
  const reload = useCallback(() => {
    if (!shown.current) return;
    shown.current.now = true;
    shown.current.again = true;
    void read();
  }, [read]);
  const onDirty = useCallback(() => {
    const record = shown.current;
    if (!record || record.dirty) return;
    record.dirty = true;
    panelStore.noteFacts(record.entryId, { unsaved: true });
  }, []);

  return {
    state,
    updateReady: mine?.updateReady ?? false,
    refreshFailed: mine?.refreshFailed ?? false,
    applyUpdate,
    reload,
    onDirty,
    draw: mine?.draw ?? 0,
  };
}
