import type { DecisionHistoryFilter } from '../../../utils/sessionDecisions';
import { DECISION_HISTORY_TITLE } from '../../../utils/sessionDecisions';
import { hostTitle } from '../artifactIdentity';
import { clampTreeWidth, DEFAULT_TREE, MAX_EXPANDED_FOLDERS } from './panelHistory';
import type {
  ChatPanel,
  EntryView,
  PanelEntry,
  PanelKey,
  PanelPlace,
  PanelTab,
  PanelTree,
} from './panelTypes';
import { baseName } from './placeFromArtifact';

/**
 * The panel in the window's session storage (panel.md 4): what a reload brings back, and nothing
 * that outlives the window. Places, view state and the hidden mark; never contents, titles, page
 * text, selections, an agent's tab, or the query and fragment of an address.
 */

export const PANEL_STORAGE_KEY = 'biorouter:panel:v1';

export const PANEL_STORAGE_LIMITS = {
  chats: 20,
  tabsPerChat: 24,
  entriesPerTab: 20,
  expandedFolders: MAX_EXPANDED_FOLDERS,
  /** Characters in one path or address; a longer one drops its entry. */
  pathChars: 4096,
  /** Characters in the whole value. */
  totalChars: 512 * 1024,
} as const;

/** One chat as the store hands it over to be saved. */
export interface ChatToSave {
  panel: ChatPanel;
  created?: string;
  used: number;
}

/** One chat as storage gives it back. */
export interface RestoredChat {
  panel: ChatPanel;
  created?: string;
  used: number;
  views: Map<string, EntryView>;
}

interface StoredEntry {
  id: string;
  place: PanelPlace;
  view?: EntryView;
}
interface StoredTab {
  id: string;
  index: number;
  hidden: boolean;
  tree: PanelTree;
  entries: StoredEntry[];
}
interface StoredChat {
  session: string;
  created?: string;
  used: number;
  open: boolean;
  width: number | null;
  ratio: number | null;
  folded: boolean;
  active: string | null;
  tabs: StoredTab[];
}

/**
 * An address as it is written: no `user:password@`, no query, no fragment, so a token in a link
 * (a managed app's one-time access) is never written. Null when it is not an address at all.
 */
export function addressToSave(url: string): string | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
  parsed.username = '';
  parsed.password = '';
  parsed.search = '';
  parsed.hash = '';
  return parsed.toString();
}

/** The form a place is written in, or null when it is not written. */
function placeToSave(place: PanelPlace, currentUrl?: string): PanelPlace | null {
  const tooLong = (value: string) => value.length > PANEL_STORAGE_LIMITS.pathChars;
  switch (place.kind) {
    case 'start':
      return null;
    case 'file':
      if (tooLong(place.path)) return null;
      return place.line !== undefined
        ? { kind: 'file', path: place.path, line: place.line }
        : { kind: 'file', path: place.path };
    case 'web': {
      if (place.origin === 'agent') return null;
      const address = addressToSave(currentUrl || place.url);
      if (!address || tooLong(address)) return null;
      return { kind: 'web', url: address, origin: place.origin };
    }
    case 'artifact':
      return tooLong(place.key) ? null : { kind: 'artifact', key: place.key };
    case 'decisions':
      return { kind: 'decisions', sessionId: place.sessionId, filter: place.filter };
  }
}

function viewToSave(view: EntryView | undefined): EntryView | undefined {
  if (!view) return undefined;
  const saved = readView(view);
  return saved && Object.keys(saved).length > 0 ? saved : undefined;
}

/** `count` entries around `index`, so Back and Forward both keep some. */
export function entriesAround<T>(entries: readonly T[], index: number, count: number) {
  if (entries.length <= count) return { entries: entries.slice(), index };
  let start = Math.max(0, index - Math.floor(count / 2));
  start = Math.min(start, entries.length - count);
  return { entries: entries.slice(start, start + count), index: index - start };
}

function tabToSave(
  tab: PanelTab,
  views: (entryId: string) => EntryView | undefined,
  currentUrl: (entry: PanelEntry) => string | undefined
): StoredTab | null {
  const kept: StoredEntry[] = [];
  let index = -1;
  tab.entries.forEach((entry, at) => {
    const place = placeToSave(entry.place, currentUrl(entry));
    if (!place) return;
    if (at <= tab.index) index = kept.length;
    const view = viewToSave(views(entry.id));
    kept.push(view ? { id: entry.id, place, view } : { id: entry.id, place });
  });
  if (kept.length === 0) return null;
  const around = entriesAround(kept, Math.max(0, index), PANEL_STORAGE_LIMITS.entriesPerTab);
  return {
    id: tab.id,
    index: around.index,
    hidden: tab.hidden,
    tree: {
      open: tab.tree.open,
      root:
        tab.tree.root && tab.tree.root.length <= PANEL_STORAGE_LIMITS.pathChars
          ? tab.tree.root
          : null,
      width: tab.tree.width,
      expanded: tab.tree.expanded
        .filter((folder) => folder.length <= PANEL_STORAGE_LIMITS.pathChars)
        .slice(-PANEL_STORAGE_LIMITS.expandedFolders),
    },
    entries: around.entries,
  };
}

function chatToSave(
  chat: ChatToSave,
  views: (entryId: string) => EntryView | undefined,
  currentUrl: (entry: PanelEntry) => string | undefined
): StoredChat | null {
  if (!chat.panel.key.startsWith('chat:')) return null;
  const session = chat.panel.key.slice('chat:'.length);
  if (!session) return null;
  let tabs = chat.panel.tabs;
  if (tabs.length > PANEL_STORAGE_LIMITS.tabsPerChat) {
    // The active tab is always kept; the others in order until the limit.
    const active = chat.panel.activeTabId;
    const others = tabs.filter((tab) => tab.id !== active);
    const keep = new Set(
      others.slice(0, PANEL_STORAGE_LIMITS.tabsPerChat - (active ? 1 : 0)).map((tab) => tab.id)
    );
    if (active) keep.add(active);
    tabs = tabs.filter((tab) => keep.has(tab.id));
  }
  const stored = tabs
    .map((tab) => tabToSave(tab, views, currentUrl))
    .filter((tab): tab is StoredTab => tab !== null);
  const active = stored.some((tab) => tab.id === chat.panel.activeTabId)
    ? chat.panel.activeTabId
    : (stored[0]?.id ?? null);
  return {
    session,
    ...(chat.created ? { created: chat.created } : {}),
    used: chat.used,
    open: stored.length > 0 && chat.panel.open,
    width: chat.panel.width,
    ratio: chat.panel.stackRatio,
    folded: chat.panel.folded,
    active,
    tabs: stored,
  };
}

/**
 * The value to write, within every limit: the 20 chats used last, the oldest dropped until the
 * whole fits. `maxChats` lets a failed write try again with fewer.
 */
export function serializePanels(
  chats: readonly ChatToSave[],
  views: (entryId: string) => EntryView | undefined,
  currentUrl: (entry: PanelEntry) => string | undefined = () => undefined,
  maxChats: number = PANEL_STORAGE_LIMITS.chats
): string {
  const stored = [...chats]
    .sort((a, b) => b.used - a.used)
    .map((chat) => chatToSave(chat, views, currentUrl))
    .filter((chat): chat is StoredChat => chat !== null)
    .slice(0, Math.max(0, maxChats));
  let text = JSON.stringify({ v: 1, chats: stored });
  while (text.length > PANEL_STORAGE_LIMITS.totalChars && stored.length > 0) {
    stored.pop();
    text = JSON.stringify({ v: 1, chats: stored });
  }
  return text;
}

/**
 * Writes the panels. A write that throws (the quota) is tried once more with half the chats, then
 * given up quietly: the panel works without it.
 */
export function writePanels(
  storage: Pick<Storage, 'setItem'> | null,
  chats: readonly ChatToSave[],
  views: (entryId: string) => EntryView | undefined,
  currentUrl?: (entry: PanelEntry) => string | undefined
): boolean {
  if (!storage) return false;
  const first = serializePanels(chats, views, currentUrl);
  try {
    storage.setItem(PANEL_STORAGE_KEY, first);
    return true;
  } catch {
    const count = (JSON.parse(first) as { chats: unknown[] }).chats.length;
    try {
      storage.setItem(
        PANEL_STORAGE_KEY,
        serializePanels(chats, views, currentUrl, Math.floor(count / 2))
      );
      return true;
    } catch {
      return false;
    }
  }
}

// Reading: field by field. Anything of the wrong type, range or kind is dropped.

const TAB_ID = /^p-[1-9][0-9]{0,6}$/;
const ENTRY_ID = /^e-[1-9][0-9]{0,8}$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function finiteOrNull(value: unknown, min: number, max: number): number | null {
  return typeof value === 'number' && Number.isFinite(value) && value >= min && value <= max
    ? value
    : null;
}

function readPath(value: unknown): string | null {
  return typeof value === 'string' &&
    value.length > 0 &&
    value.length <= PANEL_STORAGE_LIMITS.pathChars
    ? value
    : null;
}

function readFilter(value: unknown): DecisionHistoryFilter {
  if (!isRecord(value)) return {};
  const filter: Record<string, unknown> = {};
  for (const name of ['decisionId', 'origin', 'originId', 'turnId', 'batchId', 'outcome']) {
    const field = value[name];
    if (field === null || (typeof field === 'string' && field.length <= 256)) filter[name] = field;
  }
  if (typeof value.errorsOnly === 'boolean') filter.errorsOnly = value.errorsOnly;
  for (const name of ['minP', 'maxP']) {
    const field = value[name];
    if (field === null) filter[name] = null;
    else if (typeof field === 'number' && Number.isFinite(field)) filter[name] = field;
  }
  return filter as DecisionHistoryFilter;
}

function readPlace(value: unknown): PanelPlace | null {
  if (!isRecord(value)) return null;
  switch (value.kind) {
    case 'file': {
      const path = readPath(value.path);
      if (!path) return null;
      const line = finiteOrNull(value.line, 1, Number.MAX_SAFE_INTEGER);
      return line !== null
        ? { kind: 'file', path, line: Math.floor(line) }
        : { kind: 'file', path };
    }
    case 'web': {
      const url = readPath(value.url);
      if (!url || (value.origin !== 'person' && value.origin !== 'link')) return null;
      // Written already reduced; reduced again, so a hand-made value cannot carry a token.
      const address = addressToSave(url);
      return address ? { kind: 'web', url: address, origin: value.origin } : null;
    }
    case 'artifact': {
      const key = readPath(value.key);
      return key ? { kind: 'artifact', key } : null;
    }
    case 'decisions': {
      const sessionId = readPath(value.sessionId);
      return sessionId ? { kind: 'decisions', sessionId, filter: readFilter(value.filter) } : null;
    }
    default:
      return null;
  }
}

/** A view state, field by field. */
export function readView(value: unknown): EntryView | undefined {
  if (!isRecord(value)) return undefined;
  const view: EntryView = {};
  if (value.mode === 'preview' || value.mode === 'raw') view.mode = value.mode;
  if (isRecord(value.scroll)) {
    const top = finiteOrNull(value.scroll.top, 0, 1e9);
    const left = finiteOrNull(value.scroll.left, 0, 1e9);
    if (top !== null && left !== null) view.scroll = { top, left };
  }
  const page = finiteOrNull(value.page, 1, 1e6);
  if (page !== null) view.page = Math.floor(page);
  if (typeof value.sheet === 'string' && value.sheet.length > 0 && value.sheet.length <= 128) {
    view.sheet = value.sheet;
  }
  if (value.zoom === 'fit') view.zoom = 'fit';
  else {
    const zoom = finiteOrNull(value.zoom, 0.25, 4);
    if (zoom !== null) view.zoom = zoom;
  }
  return view;
}

function readTree(value: unknown): PanelTree {
  if (!isRecord(value)) return DEFAULT_TREE;
  const open = typeof value.open === 'boolean' ? value.open : null;
  const root = readPath(value.root);
  const width =
    typeof value.width === 'number' && Number.isFinite(value.width)
      ? clampTreeWidth(value.width)
      : DEFAULT_TREE.width;
  const expanded = Array.isArray(value.expanded)
    ? [
        ...new Set(value.expanded.filter((folder): folder is string => readPath(folder) !== null)),
      ].slice(-PANEL_STORAGE_LIMITS.expandedFolders)
    : [];
  return { open, root, width, expanded };
}

/** The title a restored entry shows until its content gives a better one. */
export function restoredTitle(place: PanelPlace): string {
  switch (place.kind) {
    case 'file':
      return baseName(place.path);
    case 'web':
      return hostTitle(place.url);
    case 'decisions':
      return DECISION_HISTORY_TITLE;
    default:
      return '';
  }
}

function readTab(
  value: unknown,
  seenTabs: Set<string>,
  seenEntries: Set<string>,
  views: Map<string, EntryView>
): PanelTab | null {
  if (!isRecord(value) || typeof value.id !== 'string' || !TAB_ID.test(value.id)) return null;
  if (seenTabs.has(value.id) || !Array.isArray(value.entries)) return null;
  const entries: PanelEntry[] = [];
  const index = finiteOrNull(value.index, 0, PANEL_STORAGE_LIMITS.entriesPerTab - 1);
  let kept = -1;
  value.entries.slice(0, PANEL_STORAGE_LIMITS.entriesPerTab).forEach((raw, at) => {
    if (!isRecord(raw) || typeof raw.id !== 'string' || !ENTRY_ID.test(raw.id)) return;
    if (seenEntries.has(raw.id)) return;
    const place = readPlace(raw.place);
    if (!place) return;
    seenEntries.add(raw.id);
    if (index !== null && at <= index) kept = entries.length;
    entries.push({ id: raw.id, place, title: restoredTitle(place), openedAt: 0 });
    const view = readView(raw.view);
    if (view && Object.keys(view).length > 0) views.set(raw.id, view);
  });
  if (entries.length === 0) return null;
  seenTabs.add(value.id);
  return {
    id: value.id,
    entries,
    index: Math.max(0, Math.min(kept, entries.length - 1)),
    tree: readTree(value.tree),
    // After a reload every tab is the person's (panel.md 2).
    openedBy: 'person',
    hidden: value.hidden === true,
  };
}

function readChat(value: unknown, seenTabs: Set<string>, seenEntries: Set<string>) {
  if (!isRecord(value) || typeof value.session !== 'string' || !value.session) return null;
  if (value.session.length > 256) return null;
  const views = new Map<string, EntryView>();
  const tabs = Array.isArray(value.tabs)
    ? value.tabs
        .slice(0, PANEL_STORAGE_LIMITS.tabsPerChat)
        .map((tab) => readTab(tab, seenTabs, seenEntries, views))
        .filter((tab): tab is PanelTab => tab !== null)
    : [];
  const key: PanelKey = `chat:${value.session}`;
  const activeTabId =
    typeof value.active === 'string' && tabs.some((tab) => tab.id === value.active)
      ? value.active
      : (tabs[0]?.id ?? null);
  const panel: ChatPanel = {
    key,
    // A chat with no valid tab is kept closed and empty.
    open: tabs.length > 0 && value.open === true,
    tabs,
    activeTabId,
    width: finiteOrNull(value.width, 1, 100_000),
    stackRatio: finiteOrNull(value.ratio, 0, 1),
    folded: value.folded === true,
    revision: 0,
  };
  const restored: RestoredChat = {
    panel,
    used: finiteOrNull(value.used, 0, Number.MAX_SAFE_INTEGER) ?? 0,
    views,
  };
  if (typeof value.created === 'string' && value.created.length <= 64) {
    restored.created = value.created;
  }
  return restored;
}

/** Reads what was written. Anything not understood is dropped; an unknown version is ignored. */
export function parsePanels(text: string | null): RestoredChat[] {
  if (!text || text.length > PANEL_STORAGE_LIMITS.totalChars * 2) return [];
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return [];
  }
  if (!isRecord(value) || value.v !== 1 || !Array.isArray(value.chats)) return [];
  const seenTabs = new Set<string>();
  const seenEntries = new Set<string>();
  const seenChats = new Set<string>();
  const chats: RestoredChat[] = [];
  for (const raw of value.chats.slice(0, PANEL_STORAGE_LIMITS.chats)) {
    const chat = readChat(raw, seenTabs, seenEntries);
    if (!chat || seenChats.has(chat.panel.key)) continue;
    seenChats.add(chat.panel.key);
    chats.push(chat);
  }
  return chats;
}

export function readPanels(storage: Pick<Storage, 'getItem'> | null): RestoredChat[] {
  if (!storage) return [];
  try {
    return parsePanels(storage.getItem(PANEL_STORAGE_KEY));
  } catch {
    return [];
  }
}

/** The highest `p-` and `e-` numbers restored, so new ids continue above them. */
export function highestIds(chats: readonly RestoredChat[]): { tab: number; entry: number } {
  let tab = 0;
  let entry = 0;
  for (const chat of chats) {
    for (const item of chat.panel.tabs) {
      tab = Math.max(tab, Number(item.id.slice(2)));
      for (const step of item.entries) entry = Math.max(entry, Number(step.id.slice(2)));
    }
  }
  return { tab, entry };
}
