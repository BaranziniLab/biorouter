import { PREVIEW_COPY } from '../copy';
import {
  activateIn,
  backIn,
  closePanelIn,
  closeTabIn,
  clampSpot,
  currentEntry,
  emptyPanel,
  entryIdsOf,
  forwardIn,
  goToIn,
  liftIn,
  navigateIn,
  openPanelIn,
  openPlaceIn,
  reorderIn,
  setHiddenIn,
  setTreeIn,
  type HistoryIds,
} from './panelHistory';
import { highestIds, PANEL_STORAGE_KEY, readPanels, writePanels } from './panelStorage';
import type {
  ChatPanel,
  EntryFacts,
  EntryView,
  OpenPlaceHow,
  PanelEntry,
  PanelKey,
  PanelPlace,
  PanelSelection,
  PanelSnapshot,
  PanelStore,
  PanelTab,
  PanelTree,
} from './panelTypes';
import type { PanelSpot } from './panelWire';

/**
 * The per-window panel store (panel.md 2). A module singleton with no React: each chat's panel is
 * one immutable record, and a write replaces only that chat's record and tells only its listeners.
 * What a reload brings back is in `panelStorage.ts`; the rules for tabs and history are in
 * `panelHistory.ts`.
 */

/** Session storage is written this long after the last change (and on `pagehide`). */
export const PANEL_SAVE_DELAY_MS = 400;
/** The longest selection latched at a send (panel.md 2.4). */
export const LATCHED_SELECTION_CHARS = 400;

/** What a web entry's page says now, for the snapshot and for saving. `pageHost` answers it. */
export interface PageFacts {
  viewId: string;
  url: string;
  title: string;
  managedApp: boolean;
}

const EMPTY_VIEW: EntryView = Object.freeze({}) as EntryView;

const records = new Map<PanelKey, ChatPanel>();
const empties = new Map<PanelKey, ChatPanel>();
const listeners = new Map<PanelKey, Set<() => void>>();
const movedListeners = new Set<(from: PanelKey, to: PanelKey) => void>();
const views = new Map<string, EntryView>();
const facts = new Map<string, EntryFacts>();
const chatMeta = new Map<PanelKey, { created?: string; used: number }>();
const attached = new Map<PanelKey, number>();
/** A new chat's panel whose id already had a record: it moves once that record proves to be an older chat's. */
const waiting = new Map<PanelKey, PanelKey>();
const latches = new Map<
  PanelKey,
  {
    selection: (PanelSelection & { entryId: string }) | null;
    /** By the id of the entry, so that a page number never goes with another file. */
    spots: Map<string, { page?: number; sheet?: string }>;
  }
>();
/** The tab as it was before its last navigation, for a double-click's lift (3.4). */
const beforeNavigation = new Map<string, { before: PanelTab; entryId: string }>();

let tabCounter = 0;
let entryCounter = 0;
let restored = false;
let saveTimer: ReturnType<typeof setTimeout> | null = null;
let pagehideBound = false;
/** The sessions and chat tabs open in this window; null until the chat strip first says. */
let liveSessions: Set<string> | null = null;
let liveTabs: Set<string> | null = null;
/** Chats Home has just started, until the chat strip first says they are open here. */
const starting = new Set<string>();
let pageFacts: (entry: PanelEntry) => PageFacts | null = () => null;

const ids: HistoryIds = {
  tab: () => `p-${++tabCounter}`,
  entry: () => `e-${++entryCounter}`,
  now: () => Date.now(),
};

function sessionStore(): Storage | null {
  try {
    return typeof window === 'undefined' ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

function restoreOnce() {
  if (restored) return;
  restored = true;
  const chats = readPanels(sessionStore());
  const highest = highestIds(chats);
  tabCounter = Math.max(tabCounter, highest.tab);
  entryCounter = Math.max(entryCounter, highest.entry);
  for (const chat of chats) {
    if (records.has(chat.panel.key)) continue;
    records.set(chat.panel.key, chat.panel);
    chatMeta.set(chat.panel.key, { created: chat.created, used: chat.used });
    for (const [entryId, view] of chat.views) views.set(entryId, view);
  }
  if (!pagehideBound && typeof window !== 'undefined') {
    pagehideBound = true;
    window.addEventListener('pagehide', saveNow);
  }
}

function emptyFor(key: PanelKey): ChatPanel {
  let empty = empties.get(key);
  if (!empty) {
    empty = emptyPanel(key);
    empties.set(key, empty);
  }
  return empty;
}

function notify(key: PanelKey) {
  const set = listeners.get(key);
  if (!set) return;
  for (const listener of [...set]) listener();
}

function saveNow() {
  if (saveTimer !== null) {
    clearTimeout(saveTimer);
    saveTimer = null;
  }
  const chats = [...records.values()]
    .filter((panel) => panel.key.startsWith('chat:'))
    .map((panel) => ({
      panel,
      created: chatMeta.get(panel.key)?.created,
      used: chatMeta.get(panel.key)?.used ?? 0,
    }));
  writePanels(
    sessionStore(),
    chats,
    (entryId) => views.get(entryId),
    (entry) => pageFacts(entry)?.url
  );
}

function scheduleSave() {
  if (saveTimer !== null) clearTimeout(saveTimer);
  saveTimer = setTimeout(saveNow, PANEL_SAVE_DELAY_MS);
}

/** Drops what was kept about entries that no record holds any more. */
function forgetEntries(previous: ChatPanel, next: ChatPanel | null) {
  const kept = next ? entryIdsOf(next) : new Set<string>();
  for (const entryId of entryIdsOf(previous)) {
    if (kept.has(entryId)) continue;
    views.delete(entryId);
    facts.delete(entryId);
  }
}

/** Replaces a chat's record. False when nothing changed. */
function commit(key: PanelKey, next: ChatPanel): boolean {
  const previous = records.get(key) ?? emptyFor(key);
  if (next === previous) return false;
  const stamped: ChatPanel = { ...next, key, revision: previous.revision + 1 };
  records.set(key, stamped);
  forgetEntries(previous, stamped);
  if (key.startsWith('chat:')) {
    const meta = chatMeta.get(key);
    chatMeta.set(key, { created: meta?.created, used: Date.now() });
    scheduleSave();
  }
  notify(key);
  return true;
}

function drop(key: PanelKey) {
  const previous = records.get(key);
  if (!previous) return;
  records.delete(key);
  forgetEntries(previous, null);
  latches.delete(key);
  if (key.startsWith('chat:')) scheduleSave();
  notify(key);
}

function fireMoved(from: PanelKey, to: PanelKey) {
  for (const listener of [...movedListeners]) listener(from, to);
}

/** Moves a record to another key without telling anyone; the caller decides when. */
function moveRecord(from: PanelKey, to: PanelKey): boolean {
  const record = records.get(from);
  if (!record || records.has(to)) return false;
  records.delete(from);
  records.set(to, { ...record, key: to });
  latches.delete(from);
  if (to.startsWith('chat:')) {
    chatMeta.set(to, { created: chatMeta.get(to)?.created, used: Date.now() });
    scheduleSave();
  }
  return true;
}

function write(key: PanelKey, change: (panel: ChatPanel) => ChatPanel) {
  restoreOnce();
  const panel = records.get(key) ?? emptyFor(key);
  commit(key, change(panel));
}

function snapshotKind(
  entry: PanelEntry,
  page: PageFacts | null
): PanelSnapshot['tabs'][number]['kind'] {
  switch (entry.place.kind) {
    case 'start':
      return 'start';
    case 'file':
      return facts.get(entry.id)?.folder ? 'folder' : 'file';
    case 'web':
      return page?.managedApp ? 'app' : 'website';
    case 'artifact':
      return 'artifact';
    case 'decisions':
      return 'decisions';
  }
}

function treeShown(tab: PanelTab, entry: PanelEntry): boolean {
  if (tab.tree.open !== null) return tab.tree.open;
  return entry.place.kind === 'file' && facts.get(entry.id)?.folder === true;
}

export const panelStore: PanelStore = {
  get(key) {
    restoreOnce();
    return records.get(key) ?? emptyFor(key);
  },

  subscribe(key, listener) {
    let set = listeners.get(key);
    if (!set) {
      set = new Set();
      listeners.set(key, set);
    }
    set.add(listener);
    return () => {
      const current = listeners.get(key);
      current?.delete(listener);
      if (current && current.size === 0) listeners.delete(key);
    };
  },

  keyFor(sessionId, tabId) {
    restoreOnce();
    if (sessionId) {
      const chatKey: PanelKey = `chat:${sessionId}`;
      if (tabId) {
        const tabKey: PanelKey = `tab:${tabId}`;
        // Runs in render: nothing is told now. The new key has no listener yet; `onMoved` is told
        // once the render has committed.
        if (moveRecord(tabKey, chatKey)) setTimeout(() => fireMoved(tabKey, chatKey), 0);
        else if (records.has(tabKey)) waiting.set(chatKey, tabKey);
      }
      return chatKey;
    }
    return `tab:${tabId || 'untitled'}`;
  },

  adopt(from, sessionId) {
    restoreOnce();
    const to: PanelKey = `chat:${sessionId}`;
    const source = records.get(from);
    if (!source || from === to) return;
    starting.add(sessionId);
    // Home always starts a new chat and session ids are reissued: what is kept under this id from a
    // dated chat that is not on screen is another chat's. Left there, its date would make `attach`
    // drop Home's tabs.
    if (!attached.has(to) && chatMeta.get(to)?.created) {
      drop(to);
      chatMeta.delete(to);
    }
    const target = records.get(to);
    if (!target) {
      moveRecord(from, to);
    } else {
      records.delete(from);
      latches.delete(from);
      commit(to, {
        ...target,
        tabs: [...target.tabs, ...source.tabs],
        open: target.open || source.open,
        activeTabId: source.activeTabId ?? target.activeTabId,
        width: target.width ?? source.width,
      });
    }
    // First: its pages must be the chat's before anyone reads the old key as empty.
    fireMoved(from, to);
    notify(from);
    notify(to);
  },

  onMoved(listener) {
    movedListeners.add(listener);
    return () => movedListeners.delete(listener);
  },

  attach(key, info) {
    restoreOnce();
    attached.set(key, (attached.get(key) ?? 0) + 1);
    if (key.startsWith('chat:') && info.createdAt) {
      const meta = chatMeta.get(key);
      // Session ids are reissued on this app: a record from another chat with this id goes, and the
      // panel this chat had before it had an id takes its place.
      if (meta?.created && meta.created !== info.createdAt) {
        drop(key);
        const from = waiting.get(key);
        if (from && moveRecord(from, key)) {
          fireMoved(from, key);
          notify(key);
        }
      }
      waiting.delete(key);
      chatMeta.set(key, { created: info.createdAt, used: meta?.used ?? Date.now() });
    }
    let detached = false;
    return () => {
      if (detached) return;
      detached = true;
      const count = (attached.get(key) ?? 1) - 1;
      if (count > 0) attached.set(key, count);
      else attached.delete(key);
      // A replay ends with its host, one tick later so StrictMode's second mount keeps it.
      if (key.startsWith('view:')) {
        setTimeout(() => {
          if (!attached.has(key)) drop(key);
        }, 0);
      }
    };
  },

  openPlace(key, place: PanelPlace, title, how: OpenPlaceHow = {}) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const result = openPlaceIn(panel, place, title, how, ids);
    commit(key, result.panel);
    return { tabId: result.tabId, alreadyOpen: result.alreadyOpen };
  },

  goTo(key, tabId, at: PanelSpot) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const spot = clampSpot(at);
    const result = goToIn(panel, tabId, spot, ids);
    if (!result.entryId) return;
    const view: EntryView = { ...views.get(result.entryId) };
    if (spot.page !== undefined) view.page = spot.page;
    if (spot.sheet !== undefined) view.sheet = spot.sheet;
    if (spot.zoom !== undefined) view.zoom = spot.zoom;
    // Where the person last was gives way to the place asked for. A new zoom alone keeps it.
    if (spot.line !== undefined || spot.page !== undefined || spot.sheet !== undefined) {
      delete view.scroll;
    }
    views.set(result.entryId, view);
    commit(key, result.panel);
  },

  setHidden(key, tabId, hidden) {
    write(key, (panel) => setHiddenIn(panel, tabId, hidden));
  },

  navigate(key, tabId, place, title) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const before = panel.tabs.find((tab) => tab.id === tabId);
    const next = navigateIn(panel, tabId, place, title, ids);
    const after = next.tabs.find((tab) => tab.id === tabId);
    const entry = currentEntry(after);
    if (before && entry && !before.entries.some((item) => item.id === entry.id)) {
      beforeNavigation.set(tabId, { before, entryId: entry.id });
    } else {
      beforeNavigation.delete(tabId);
    }
    commit(key, next);
  },

  liftToNewTab(key, tabId) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const tab = panel.tabs.find((item) => item.id === tabId);
    const remembered = beforeNavigation.get(tabId);
    const before =
      remembered && currentEntry(tab)?.id === remembered.entryId ? remembered.before : null;
    beforeNavigation.delete(tabId);
    commit(key, liftIn(panel, tabId, before, ids));
  },

  back(key, tabId) {
    write(key, (panel) => backIn(panel, tabId));
  },

  forward(key, tabId) {
    write(key, (panel) => forwardIn(panel, tabId));
  },

  activate(key, tabId) {
    write(key, (panel) => activateIn(panel, tabId));
  },

  closeTab(key, tabId) {
    beforeNavigation.delete(tabId);
    write(key, (panel) => closeTabIn(panel, tabId));
  },

  reorder(key, fromId, toId) {
    write(key, (panel) => reorderIn(panel, fromId, toId));
  },

  openPanel(key) {
    write(key, (panel) => openPanelIn(panel, ids, PREVIEW_COPY.newTab));
  },

  closePanel(key) {
    write(key, closePanelIn);
  },

  resize(key, size) {
    write(key, (panel) => {
      const width = size.width !== undefined ? size.width : panel.width;
      const stackRatio = size.stackRatio !== undefined ? size.stackRatio : panel.stackRatio;
      const folded = size.folded !== undefined ? size.folded : panel.folded;
      if (width === panel.width && stackRatio === panel.stackRatio && folded === panel.folded) {
        return panel;
      }
      return { ...panel, width, stackRatio, folded };
    });
  },

  setTree(key, tabId, patch: Partial<PanelTree>) {
    write(key, (panel) => setTreeIn(panel, tabId, patch));
  },

  view(entryId) {
    return views.get(entryId) ?? EMPTY_VIEW;
  },

  noteView(entryId, patch) {
    views.set(entryId, { ...views.get(entryId), ...patch });
    scheduleSave();
  },

  noteFacts(entryId, patch: EntryFacts) {
    facts.set(entryId, { ...facts.get(entryId), ...patch });
  },

  latchForSend(key, selection) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const spots = new Map<string, { page?: number; sheet?: string }>();
    for (const tab of panel.tabs) {
      const entry = currentEntry(tab);
      if (!entry) continue;
      const view = views.get(entry.id);
      if (view?.page !== undefined || view?.sheet !== undefined) {
        spots.set(entry.id, { page: view.page, sheet: view.sheet });
      }
    }
    const tab = panel.tabs.find((each) => each.id === selection?.tabId);
    const entryId = selection?.entryId ?? currentEntry(tab)?.id;
    latches.set(key, {
      selection:
        selection && entryId && !tab?.hidden
          ? { ...selection, entryId, text: selection.text.slice(0, LATCHED_SELECTION_CHARS) }
          : null,
      spots,
    });
  },

  forgetChat(sessionId) {
    restoreOnce();
    const key: PanelKey = `chat:${sessionId}`;
    chatMeta.delete(key);
    starting.delete(sessionId);
    drop(key);
    scheduleSave();
  },

  retainOpenChats(sessionIds, tabIds) {
    restoreOnce();
    const sessions = new Set(sessionIds);
    const tabs = new Set(tabIds);
    const wasLive = (key: PanelKey) => isLiveKey(key);
    const previous = new Map([...records.keys()].map((key) => [key, wasLive(key)] as const));
    liveSessions = sessions;
    for (const id of sessions) starting.delete(id);
    liveTabs = tabs;
    for (const key of [...records.keys()]) {
      // Home's panel and a chat shown without a tab strip are not a tab of a group.
      if (
        key.startsWith('tab:') &&
        key !== 'tab:home' &&
        key !== 'tab:untitled' &&
        !tabs.has(key.slice(4))
      ) {
        drop(key);
        continue;
      }
      // A chat no longer open here keeps its tabs; its pages end (pageHost listens).
      if (previous.get(key) && !isLiveKey(key)) notify(key);
    }
  },

  snapshot(key) {
    restoreOnce();
    const panel = records.get(key) ?? emptyFor(key);
    const latch = latches.get(key);
    const tabs: PanelSnapshot['tabs'] = [];
    let selection: PanelSnapshot['selection'] = null;
    for (const tab of panel.tabs) {
      const entry = currentEntry(tab);
      if (!entry) continue;
      const page = entry.place.kind === 'web' ? pageFacts(entry) : null;
      const known = facts.get(entry.id);
      const item: PanelSnapshot['tabs'][number] = {
        id: tab.id,
        kind: snapshotKind(entry, page),
        title: page?.title || entry.title,
        openedBy: tab.openedBy,
      };
      if (entry.place.kind === 'file') item.path = entry.place.path;
      if (entry.place.kind === 'web') {
        item.url = page?.url || entry.place.url;
        if (page?.viewId) item.viewId = page.viewId;
      }
      if (entry.place.kind === 'artifact') item.artifactKey = entry.place.key;
      if (known?.format) item.format = known.format;
      if (tab.tree.root && treeShown(tab, entry)) item.treeRoot = tab.tree.root;
      const spot = latch?.spots.get(entry.id);
      if (spot?.page !== undefined) item.page = spot.page;
      if (spot?.sheet !== undefined) item.sheet = spot.sheet;
      if (tab.hidden) item.hidden = true;
      if (known?.unsaved) item.unsaved = true;
      if (known?.missing) item.missing = true;
      if (latch?.selection?.tabId === tab.id && latch.selection.entryId === entry.id) {
        const { text, url } = latch.selection;
        selection = { tabId: tab.id, text, ...(url ? { url } : {}) };
      }
      tabs.push(item);
    }
    return {
      open: panel.open,
      revision: panel.revision,
      activeTabId: panel.activeTabId,
      selection,
      tabs,
    };
  },
};

/**
 * Whether a key's chat is open in this window. Before the chat strip has said which are, every key
 * is. A replay is live while its host is mounted.
 */
export function isLiveKey(key: PanelKey): boolean {
  if (key.startsWith('chat:')) {
    const id = key.slice(5);
    return !liveSessions || liveSessions.has(id) || starting.has(id);
  }
  if (key.startsWith('tab:')) {
    return key === 'tab:home' || key === 'tab:untitled' || !liveTabs || liveTabs.has(key.slice(4));
  }
  return true;
}

/** Every key that has a record. */
export function panelKeys(): PanelKey[] {
  restoreOnce();
  return [...records.keys()];
}

/** What the page host tells the store about web entries (title, address, app). */
export function setPageFacts(answer: (entry: PanelEntry) => PageFacts | null): () => void {
  pageFacts = answer;
  return () => {
    if (pageFacts === answer) pageFacts = () => null;
  };
}

/** Writes session storage now, without waiting for the debounce. */
export function flushPanelStore(): void {
  saveNow();
}

/**
 * Tests only: forgets every record, timer and counter, and reads storage again on next use. What
 * an earlier test saved is removed too, unless `keepStorage` (a reload: the store reads back what
 * it wrote). Without that, a test slow enough for the 400 ms save started the next one with its tabs.
 */
export function resetPanelStoreForTests(options: { keepStorage?: boolean } = {}): void {
  if (saveTimer !== null) clearTimeout(saveTimer);
  saveTimer = null;
  records.clear();
  empties.clear();
  listeners.clear();
  movedListeners.clear();
  views.clear();
  facts.clear();
  chatMeta.clear();
  attached.clear();
  waiting.clear();
  latches.clear();
  beforeNavigation.clear();
  tabCounter = 0;
  entryCounter = 0;
  restored = false;
  liveSessions = null;
  liveTabs = null;
  starting.clear();
  pageFacts = () => null;
  if (!options.keepStorage) {
    try {
      sessionStore()?.removeItem(PANEL_STORAGE_KEY);
    } catch {
      // A storage that refuses is a storage with nothing in it.
    }
  }
}
