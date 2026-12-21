import type {
  ChatPanel,
  OpenPlaceHow,
  PanelEntry,
  PanelKey,
  PanelPlace,
  PanelTab,
  PanelTree,
} from './panelTypes';
import type { PanelSpot } from './panelWire';
import { placeKey } from './placeFromArtifact';

/**
 * The panel's history rules (panel.md 3), as pure functions over one chat's record. No timers, no
 * window, no React: `panelStore.ts` applies them and keeps the ids, `panelHistory.test.ts` drives
 * them directly.
 */

/** 3.8: the entries a tab keeps; the oldest goes first, with its page. */
export const MAX_TAB_ENTRIES = 50;
/** A tree is 180 to 420 wide, 220 to start with. */
export const TREE_WIDTH = { min: 180, max: 420, initial: 220 } as const;
/** Expanded folders a tree remembers. */
export const MAX_EXPANDED_FOLDERS = 200;
/** The zoom a spot may ask for: 25% to 400%. */
export const ZOOM_RANGE = { min: 0.25, max: 4 } as const;

export const DEFAULT_TREE: PanelTree = {
  open: null,
  root: null,
  width: TREE_WIDTH.initial,
  expanded: [],
};

/** Where new ids and times come from, so a test can name them. */
export interface HistoryIds {
  tab(): string;
  entry(): string;
  now(): number;
}

export const START_PLACE: PanelPlace = { kind: 'start' };

export function emptyPanel(key: PanelKey): ChatPanel {
  return {
    key,
    open: false,
    tabs: [],
    activeTabId: null,
    width: null,
    stackRatio: null,
    folded: false,
    revision: 0,
  };
}

export function currentEntry(tab: PanelTab | null | undefined): PanelEntry | null {
  if (!tab) return null;
  return tab.entries[tab.index] ?? null;
}

export function activeTabOf(panel: ChatPanel): PanelTab | null {
  return panel.tabs.find((tab) => tab.id === panel.activeTabId) ?? null;
}

export function isStartTab(tab: PanelTab | null | undefined): boolean {
  return currentEntry(tab)?.place.kind === 'start';
}

/** 3.6: an artifact or the decisions view is always a tab of its own, with no history. */
export function placeHasHistory(place: PanelPlace): boolean {
  return place.kind === 'start' || place.kind === 'file' || place.kind === 'web';
}

export function makeEntry(
  ids: HistoryIds,
  place: PanelPlace,
  title: string,
  openedAt = ids.now()
): PanelEntry {
  return { id: ids.entry(), place, title, openedAt };
}

export function makeTab(
  ids: HistoryIds,
  entry: PanelEntry,
  how: { openedBy?: 'person' | 'agent'; hidden?: boolean } = {}
): PanelTab {
  return {
    id: ids.tab(),
    entries: [entry],
    index: 0,
    tree: DEFAULT_TREE,
    openedBy: how.openedBy ?? 'person',
    hidden: how.hidden ?? false,
  };
}

/** A time later than `previous`, so a raise is always seen as one. */
function laterThan(previous: number, now: number): number {
  return now > previous ? now : previous + 1;
}

/**
 * The same place as `previous` (same `placeKey`), opened again: the newer line wins, a page that
 * already exists is kept, and an origin is never lowered (a link opened as `link` stays a page the
 * person opened).
 */
export function mergePlace(previous: PanelPlace, next: PanelPlace): PanelPlace {
  if (previous.kind === 'web' && next.kind === 'web') {
    const origin =
      next.origin === 'link' && previous.origin !== 'link' ? previous.origin : next.origin;
    const viewId = next.viewId ?? previous.viewId;
    return viewId ? { ...next, origin, viewId } : { kind: 'web', url: next.url, origin };
  }
  if (previous.kind === 'file' && next.kind === 'file') {
    // A person's open of a file the answer only mentioned makes it a real open.
    return next;
  }
  return next;
}

/** Raises the entry's `openedAt` and takes the newer form of its place. */
function raiseEntry(entry: PanelEntry, place: PanelPlace, title: string, now: number): PanelEntry {
  return {
    ...entry,
    place: mergePlace(entry.place, place),
    title: title || entry.title,
    openedAt: laterThan(entry.openedAt, now),
  };
}

/** Keeps the newest `MAX_TAB_ENTRIES`, moving the index with them. */
function capEntries(tab: PanelTab): PanelTab {
  const over = tab.entries.length - MAX_TAB_ENTRIES;
  if (over <= 0) return tab;
  return { ...tab, entries: tab.entries.slice(over), index: Math.max(0, tab.index - over) };
}

/**
 * 3.1 and 3.6. Navigating a tab: the same place raises `openedAt` and adds nothing; a start entry is
 * replaced; otherwise the forward entries go and the new one is appended. An artifact or the
 * decisions view, coming or going, makes the tab one entry.
 */
export function navigateTab(
  tab: PanelTab,
  place: PanelPlace,
  title: string,
  ids: HistoryIds,
  by: 'person' | 'agent' = 'person'
): PanelTab {
  const current = currentEntry(tab);
  const openedBy = by === 'person' ? 'person' : tab.openedBy;
  if (current && placeKey(current.place) === placeKey(place)) {
    const entries = tab.entries.slice();
    entries[tab.index] = raiseEntry(current, place, title, ids.now());
    return { ...tab, entries, openedBy };
  }
  const entry = makeEntry(ids, place, title);
  if (
    !current ||
    current.place.kind === 'start' ||
    !placeHasHistory(current.place) ||
    !placeHasHistory(place)
  ) {
    if (current && current.place.kind === 'start' && placeHasHistory(place)) {
      // Back entries before a start page stay (a start entry only ever stands at the end).
      const entries = [...tab.entries.slice(0, tab.index), entry];
      return capEntries({ ...tab, entries, index: entries.length - 1, openedBy });
    }
    return { ...tab, entries: [entry], index: 0, openedBy };
  }
  const entries = [...tab.entries.slice(0, tab.index + 1), entry];
  return capEntries({ ...tab, entries, index: entries.length - 1, openedBy });
}

export function backTab(tab: PanelTab): PanelTab {
  return tab.index > 0 ? { ...tab, index: tab.index - 1 } : tab;
}

export function forwardTab(tab: PanelTab): PanelTab {
  return tab.index < tab.entries.length - 1 ? { ...tab, index: tab.index + 1 } : tab;
}

function replaceTab(panel: ChatPanel, next: PanelTab): ChatPanel {
  return { ...panel, tabs: panel.tabs.map((tab) => (tab.id === next.id ? next : tab)) };
}

function findTab(panel: ChatPanel, tabId: string): PanelTab | null {
  return panel.tabs.find((tab) => tab.id === tabId) ?? null;
}

export function navigateIn(
  panel: ChatPanel,
  tabId: string,
  place: PanelPlace,
  title: string,
  ids: HistoryIds
): ChatPanel {
  const tab = findTab(panel, tabId);
  if (!tab) return panel;
  return replaceTab(panel, navigateTab(tab, place, title, ids, 'person'));
}

export function backIn(panel: ChatPanel, tabId: string): ChatPanel {
  const tab = findTab(panel, tabId);
  if (!tab) return panel;
  const next = backTab(tab);
  return next === tab ? panel : replaceTab(panel, next);
}

export function forwardIn(panel: ChatPanel, tabId: string): ChatPanel {
  const tab = findTab(panel, tabId);
  if (!tab) return panel;
  const next = forwardTab(tab);
  return next === tab ? panel : replaceTab(panel, next);
}

/**
 * 3.5. Opening from the chat (a card, a link, a summary row) or for the agent: the tab whose
 * current entry is the same place is brought forward unless `into` names an empty tab. Otherwise
 * fill the named tab or the empty tab in front when eligible, or append a new tab. A person's tab
 * with content is never filled for the agent, and a hidden tab is never matched for it.
 */
export function openPlaceIn(
  panel: ChatPanel,
  place: PanelPlace,
  title: string,
  how: OpenPlaceHow,
  ids: HistoryIds
): { panel: ChatPanel; tabId: string; alreadyOpen: boolean } {
  const by = how.by ?? 'person';
  const key = placeKey(place);
  const front = (tabId: string) =>
    how.background && panel.activeTabId && panel.tabs.some((tab) => tab.id === panel.activeTabId)
      ? panel.activeTabId
      : tabId;

  const target = how.into ? findTab(panel, how.into) : how.newTab ? null : activeTabOf(panel);
  if (!how.newTab && !(how.into && isStartTab(target))) {
    const match = panel.tabs.find((tab) => {
      const entry = currentEntry(tab);
      if (!entry || entry.place.kind === 'start' || placeKey(entry.place) !== key) return false;
      return !(by === 'agent' && tab.hidden);
    });
    if (match) {
      const entries = match.entries.slice();
      entries[match.index] = raiseEntry(entries[match.index], place, title, ids.now());
      const next = replaceTab(panel, { ...match, entries });
      return {
        panel: { ...next, open: true, activeTabId: front(match.id) },
        tabId: match.id,
        alreadyOpen: true,
      };
    }
  }

  const fillable = (tab: PanelTab | null) =>
    !!tab && (isStartTab(tab) || (by === 'agent' && tab.openedBy === 'agent'));
  if (target && fillable(target) && (how.into || isStartTab(target))) {
    const filled = navigateTab(target, place, title, ids, by);
    const tab: PanelTab = {
      ...filled,
      openedBy: by,
      hidden: target.hidden || !!how.hidden,
    };
    return {
      panel: { ...replaceTab(panel, tab), open: true, activeTabId: front(tab.id) },
      tabId: tab.id,
      alreadyOpen: false,
    };
  }

  const tab = makeTab(ids, makeEntry(ids, place, title), { openedBy: by, hidden: how.hidden });
  return {
    panel: { ...panel, tabs: [...panel.tabs, tab], open: true, activeTabId: front(tab.id) },
    tabId: tab.id,
    alreadyOpen: false,
  };
}

/** Shows the tabs, or one empty tab when there are none. */
export function openPanelIn(panel: ChatPanel, ids: HistoryIds, startTitle: string): ChatPanel {
  if (panel.tabs.length === 0) {
    const tab = makeTab(ids, makeEntry(ids, START_PLACE, startTitle));
    return { ...panel, open: true, tabs: [tab], activeTabId: tab.id };
  }
  const activeTabId = panel.tabs.some((tab) => tab.id === panel.activeTabId)
    ? panel.activeTabId
    : panel.tabs[0].id;
  return panel.open && activeTabId === panel.activeTabId
    ? panel
    : { ...panel, open: true, activeTabId };
}

export function closePanelIn(panel: ChatPanel): ChatPanel {
  return panel.open ? { ...panel, open: false } : panel;
}

export function activateIn(panel: ChatPanel, tabId: string): ChatPanel {
  if (!findTab(panel, tabId) || panel.activeTabId === tabId) return panel;
  return { ...panel, activeTabId: tabId };
}

/** 3.7: the tab at the closed one's place, else the last; closing the last closes the panel. */
export function closeTabIn(panel: ChatPanel, tabId: string): ChatPanel {
  const closingIndex = panel.tabs.findIndex((tab) => tab.id === tabId);
  if (closingIndex < 0) return panel;
  const tabs = panel.tabs.filter((tab) => tab.id !== tabId);
  if (tabs.length === 0) return { ...panel, tabs, activeTabId: null, open: false };
  if (panel.activeTabId !== tabId) return { ...panel, tabs };
  const next = tabs[Math.min(closingIndex, tabs.length - 1)];
  return { ...panel, tabs, activeTabId: next.id };
}

/** The dragged tab takes the target's place. */
export function reorderIn(panel: ChatPanel, fromId: string, toId: string): ChatPanel {
  const from = panel.tabs.findIndex((tab) => tab.id === fromId);
  const to = panel.tabs.findIndex((tab) => tab.id === toId);
  if (from < 0 || to < 0 || from === to) return panel;
  const tabs = panel.tabs.slice();
  const [moved] = tabs.splice(from, 1);
  tabs.splice(to, 0, moved);
  return { ...panel, tabs };
}

export function setHiddenIn(panel: ChatPanel, tabId: string, hidden: boolean): ChatPanel {
  const tab = findTab(panel, tabId);
  if (!tab || tab.hidden === hidden) return panel;
  return replaceTab(panel, { ...tab, hidden });
}

export function clampTreeWidth(width: number): number {
  if (!Number.isFinite(width)) return TREE_WIDTH.initial;
  return Math.round(Math.min(TREE_WIDTH.max, Math.max(TREE_WIDTH.min, width)));
}

export function setTreeIn(panel: ChatPanel, tabId: string, patch: Partial<PanelTree>): ChatPanel {
  const tab = findTab(panel, tabId);
  if (!tab) return panel;
  const tree: PanelTree = {
    open: patch.open !== undefined ? patch.open : tab.tree.open,
    root: patch.root !== undefined ? patch.root : tab.tree.root,
    width: patch.width !== undefined ? clampTreeWidth(patch.width) : tab.tree.width,
    expanded:
      patch.expanded !== undefined
        ? [...new Set(patch.expanded)].slice(-MAX_EXPANDED_FOLDERS)
        : tab.tree.expanded,
  };
  return replaceTab(panel, { ...tab, tree });
}

/**
 * The parts of a spot the panel can take: a line and a page from 1, a sheet by name, zoom from 25%
 * to 400% or `fit`. Nothing else, and nothing out of range. A part the document does not have is
 * clamped later, by the viewer that knows how many it has.
 */
export function clampSpot(at: PanelSpot): PanelSpot {
  const spot: PanelSpot = {};
  if (typeof at.line === 'number' && Number.isFinite(at.line)) {
    spot.line = Math.max(1, Math.floor(at.line));
  }
  if (typeof at.page === 'number' && Number.isFinite(at.page)) {
    spot.page = Math.max(1, Math.floor(at.page));
  }
  if (typeof at.sheet === 'string' && at.sheet.length > 0) spot.sheet = at.sheet.slice(0, 128);
  if (at.zoom === 'fit') spot.zoom = 'fit';
  else if (typeof at.zoom === 'number' && Number.isFinite(at.zoom)) {
    spot.zoom = at.zoom <= 0 ? 'fit' : Math.min(ZOOM_RANGE.max, Math.max(ZOOM_RANGE.min, at.zoom));
  }
  return spot;
}

/** Going to a spot in a tab's current entry: its `openedAt` rises once, a file takes the line. */
export function goToIn(
  panel: ChatPanel,
  tabId: string,
  at: PanelSpot,
  ids: HistoryIds
): { panel: ChatPanel; entryId: string | null } {
  const tab = findTab(panel, tabId);
  const entry = currentEntry(tab);
  if (!tab || !entry) return { panel, entryId: null };
  const place =
    entry.place.kind === 'file' && at.line !== undefined
      ? { ...entry.place, line: at.line }
      : entry.place;
  const entries = tab.entries.slice();
  entries[tab.index] = { ...entry, place, openedAt: laterThan(entry.openedAt, ids.now()) };
  return { panel: replaceTab(panel, { ...tab, entries }), entryId: entry.id };
}

/**
 * 3.4. A double-click: the entry the first click just navigated to leaves this tab for a new one
 * beside it, with the same id (so nothing loads twice), and this tab is as it was before. `before`
 * is the tab as it was before that navigation, when the store still has it.
 */
export function liftIn(
  panel: ChatPanel,
  tabId: string,
  before: PanelTab | null,
  ids: HistoryIds
): ChatPanel {
  const tab = findTab(panel, tabId);
  const entry = currentEntry(tab);
  if (!tab || !entry || entry.place.kind === 'start') return panel;
  let rest: PanelTab;
  if (before && before.id === tab.id && !before.entries.some((item) => item.id === entry.id)) {
    rest = before;
  } else {
    if (tab.entries.length < 2) return panel;
    const entries = tab.entries.filter((item) => item.id !== entry.id);
    rest = { ...tab, entries, index: Math.min(Math.max(0, tab.index - 1), entries.length - 1) };
  }
  const lifted: PanelTab = {
    id: ids.tab(),
    entries: [entry],
    index: 0,
    tree: tab.tree,
    openedBy: 'person',
    hidden: tab.hidden,
  };
  const at = panel.tabs.findIndex((item) => item.id === tab.id);
  const tabs = panel.tabs.slice();
  tabs.splice(at, 1, rest, lifted);
  return { ...panel, tabs, activeTabId: lifted.id };
}

/** Every entry id a record holds, in any tab, at any index. */
export function entryIdsOf(panel: ChatPanel): Set<string> {
  const found = new Set<string>();
  for (const tab of panel.tabs) for (const entry of tab.entries) found.add(entry.id);
  return found;
}

/** Finds an entry and the tab that holds it. */
export function findEntry(
  panel: ChatPanel,
  entryId: string
): { tab: PanelTab; entry: PanelEntry; current: boolean } | null {
  for (const tab of panel.tabs) {
    const index = tab.entries.findIndex((entry) => entry.id === entryId);
    if (index >= 0) return { tab, entry: tab.entries[index], current: index === tab.index };
  }
  return null;
}
