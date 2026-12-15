import type { EmbeddedBrowserState } from '../../../browser/types';
import { subscribeSessionBindingChanges } from '../../../utils/sessionBindingSync';
import { currentEntry, findEntry } from '../panel/panelHistory';
import { isLiveKey, panelStore, setPageFacts, type PageFacts } from '../panel/panelStore';
import type { PanelEntry, PanelKey, PanelTab } from '../panel/panelTypes';

/**
 * Every Biorouter Browser page in this window, kept outside React (panel.md 13.1 and 13.3). A page
 * outlives the component that shows it: a person's page keeps running hidden when its tab is not in
 * front, its panel is closed or its chat is off screen, and ends when its tab closes, its entry
 * leaves the tab's history, its chat closes or is deleted, or it is evicted. A page the agent
 * opened is main's and is never evicted.
 *
 * Only `show` makes a page or loads one again: the agent asking for a page that ended loads
 * nothing. `bind` tells main whose each page is, so main answers the agent by the same rule.
 *
 * What the panel's parts share about a page lives here too, because they are drawn apart (the bar,
 * the rows above the page, the page itself): its state, whether the agent is working in it, and
 * whether its find row is open.
 */

/** Hidden pages kept per window, over every chat: the person's only. */
export const MAX_HIDDEN_PAGES = 6;

/** Whose page it is, as main is told. */
export interface PageBinding {
  sessionId: string | null;
  tab: string | null;
  hidden: boolean;
  openedBy: 'person' | 'agent';
}

type Browser = NonNullable<Window['electron']>['embeddedBrowser'];

interface PageRecord {
  viewId: string;
  key: PanelKey | null;
  entryId: string | null;
  /** The address it loads when it is made again: its last one. */
  url: string;
  managedOnly: boolean;
  /** A tab the agent opened: main's. Never evicted. */
  agent: boolean;
  /** Main holds a page for it. */
  alive: boolean;
  onScreen: boolean;
  shownAt: number;
  /** An agent operation is running in it. */
  working: boolean;
  bound: string | null;
  /** The entry's `openedAt` the page has acted on; a newer one is a second click on its link. */
  openedAt: number | null;
  /** The find row above the page: 0 is closed, and each request to open it is a higher number. */
  find: number;
}

const pages = new Map<string, PageRecord>();
const states = new Map<string, EmbeddedBrowserState>();
const subscribers = new Map<string, Set<(state: EmbeddedBrowserState | null) => void>>();
const watchers = new Map<string, Set<() => void>>();
const versions = new Map<string, number>();
const keySubscriptions = new Map<PanelKey, () => void>();
let listeningTo: Browser | null = null;
let stopListening: (() => void) | null = null;
let stopMoved: (() => void) | null = null;
let clock = 0;
let findRequests = 0;

/** Anything the panel draws about a page changed. */
function changed(viewId: string) {
  versions.set(viewId, (versions.get(viewId) ?? 0) + 1);
  for (const listener of [...(watchers.get(viewId) ?? [])]) listener();
}

function browser(): Browser | null {
  const found = (typeof window === 'undefined' ? undefined : window.electron?.embeddedBrowser) as
    | Browser
    | undefined;
  if (!found) return null;
  if (found !== listeningTo) listen(found);
  return found;
}

/** One state listener and one activity listener per window, set again when the bridge changes. */
function listen(found: Browser) {
  stopListening?.();
  listeningTo = found;
  const stops: (() => void)[] = [];
  if (typeof found.onState === 'function') {
    stops.push(
      found.onState(({ viewId, state }) => {
        states.set(viewId, state);
        const record = pages.get(viewId);
        if (record && state.url) record.url = state.url;
        for (const listener of [...(subscribers.get(viewId) ?? [])]) listener(state);
        changed(viewId);
      })
    );
  }
  const agent = window.electron?.browserAgent;
  if (typeof agent?.onActivity === 'function') {
    stops.push(
      agent.onActivity((activity) => {
        const record = pages.get(activity.viewId);
        if (!record) return;
        record.working = activity.active;
        changed(activity.viewId);
      })
    );
  }
  // The site answers are for one provider: main hears of a move at once, not at the next turn.
  if (typeof found.chatMoved === 'function') {
    stops.push(
      subscribeSessionBindingChanges(({ sessionId, provider }) => {
        void found.chatMoved(sessionId, provider).catch(() => undefined);
      })
    );
  }
  stopListening = () => {
    for (const stop of stops) stop();
  };
  if (!stopMoved) stopMoved = panelStore.onMoved(moveKey);
}

/** The page a web entry shows: main's own for an agent or a page-opened tab, else the entry's. */
export function pageIdFor(entry: PanelEntry): string | null {
  if (entry.place.kind !== 'web') return null;
  return entry.place.viewId ?? `browser-${entry.id}`;
}

/**
 * What main is told of a page. A page in no tab (`tab: null`) is one the agent cannot use, and that
 * is what the person's pages are while their panel is closed: a closed panel is never read
 * (context.md 3.6). The agent's own pages go on answering.
 */
function bindingFor(record: PageRecord): PageBinding | null {
  if (!record.key || !record.entryId) return null;
  const panel = panelStore.get(record.key);
  const found = findEntry(panel, record.entryId);
  if (!found) return null;
  const usable = found.current && (panel.open || found.tab.openedBy === 'agent');
  return {
    sessionId: record.key.startsWith('chat:') ? record.key.slice(5) : null,
    tab: usable ? found.tab.id : null,
    hidden: found.tab.hidden,
    openedBy: found.tab.openedBy,
  };
}

/** Tells main whose the page is, when that changed since it was last told. */
function bind(record: PageRecord) {
  if (!record.alive) return;
  const binding = bindingFor(record);
  if (!binding) return;
  const said = JSON.stringify(binding);
  if (said === record.bound) return;
  const bridge = browser();
  if (typeof bridge?.bind !== 'function') return;
  record.bound = said;
  void bridge.bind(record.viewId, binding).catch(() => {
    if (record.bound === said) record.bound = null;
  });
}

function watchKey(key: PanelKey) {
  if (keySubscriptions.has(key)) return;
  keySubscriptions.set(
    key,
    panelStore.subscribe(key, () => reconcile(key))
  );
}

function unwatchUnusedKeys() {
  for (const [key, stop] of keySubscriptions) {
    if ([...pages.values()].some((record) => record.key === key)) continue;
    stop();
    keySubscriptions.delete(key);
  }
}

/** A chat's record changed: end the pages its tabs no longer hold, and tell main of the rest. */
function reconcile(key: PanelKey) {
  const panel = panelStore.get(key);
  const live = isLiveKey(key);
  for (const record of [...pages.values()]) {
    if (record.key !== key || !record.entryId) continue;
    const found = findEntry(panel, record.entryId);
    if (!found) {
      end(record.viewId);
      continue;
    }
    if (!live) {
      // A chat no longer open in this window: the person's pages end; an agent's is main's.
      if (!record.agent) end(record.viewId);
      continue;
    }
    bind(record);
  }
  unwatchUnusedKeys();
}

/** The first message of a new chat moved its panel: its pages go with it. */
function moveKey(from: PanelKey, to: PanelKey) {
  let moved = false;
  for (const record of pages.values()) {
    if (record.key !== from) continue;
    record.key = to;
    moved = true;
  }
  if (!moved) return;
  watchKey(to);
  unwatchUnusedKeys();
  for (const record of pages.values()) if (record.key === to) bind(record);
}

function recordFor(viewId: string): PageRecord {
  let record = pages.get(viewId);
  if (!record) {
    record = {
      viewId,
      key: null,
      entryId: null,
      url: '',
      managedOnly: false,
      agent: false,
      alive: false,
      onScreen: false,
      shownAt: 0,
      working: false,
      bound: null,
      openedAt: null,
      find: 0,
    };
    pages.set(viewId, record);
  }
  return record;
}

function isDownloading(state: EmbeddedBrowserState | undefined): boolean {
  return state?.download?.state === 'progressing';
}

/**
 * After a hide: while more than six of the person's pages are hidden, the least recently shown
 * goes, websites before applications. Never the page on screen, an agent's tab, a page the agent
 * is working in or one with a download in progress.
 */
function evict() {
  const hidden = [...pages.values()].filter(
    (record) => record.alive && !record.onScreen && !record.agent
  );
  if (hidden.length <= MAX_HIDDEN_PAGES) return;
  const candidates = hidden
    .filter((record) => !record.working && !isDownloading(states.get(record.viewId)))
    .sort((a, b) => {
      const appA = states.get(a.viewId)?.managedApp ? 1 : 0;
      const appB = states.get(b.viewId)?.managedApp ? 1 : 0;
      return appA - appB || a.shownAt - b.shownAt;
    });
  let over = hidden.length - MAX_HIDDEN_PAGES;
  for (const record of candidates) {
    if (over <= 0) break;
    const bridge = browser();
    record.alive = false;
    record.bound = null;
    record.find = 0;
    if (typeof bridge?.destroy === 'function') void bridge.destroy(record.viewId);
    over -= 1;
  }
}

export const pageHost = {
  /**
   * Whose a page is: the chat and the entry that show it. Loads nothing. An agent's tab or a tab a
   * page opened is `alive` from the start: main made it.
   */
  track(page: {
    viewId: string;
    key: PanelKey;
    entryId: string;
    url: string;
    managedOnly?: boolean;
    agent?: boolean;
    alive?: boolean;
  }): void {
    browser();
    const record = recordFor(page.viewId);
    const moved = record.key !== page.key || record.entryId !== page.entryId;
    record.key = page.key;
    record.entryId = page.entryId;
    if (!record.url) record.url = page.url;
    record.managedOnly = page.managedOnly ?? record.managedOnly;
    record.agent = page.agent ?? record.agent;
    if (page.alive) record.alive = true;
    if (moved) record.bound = null;
    watchKey(page.key);
    bind(record);
  },

  /**
   * Shows a page in the panel: makes it in main, or attaches to the one main holds. The only call
   * that loads an evicted or restored page.
   */
  async show(
    viewId: string,
    how: { url: string; managedOnly?: boolean; openedAt?: number }
  ): Promise<EmbeddedBrowserState | null> {
    const bridge = browser();
    const record = recordFor(viewId);
    if (!record.url) record.url = how.url;
    if (how.managedOnly !== undefined) record.managedOnly = how.managedOnly;
    record.onScreen = true;
    record.shownAt = ++clock;
    if (!bridge) return null;
    // The person clicked the link again while the page was elsewhere or out of sight.
    const again = opensAgain(record, how.openedAt);
    const attached = record.alive;
    // A page that ended loads its last address again; one that lives is attached.
    const target = record.alive || again ? how.url : record.url || how.url;
    const initial = record.managedOnly
      ? await bridge.create(viewId, target, true)
      : await bridge.create(viewId, target);
    if (initial) {
      record.alive = true;
      states.set(viewId, initial);
      bind(record);
      changed(viewId);
      if (again && attached && initial.url !== how.url) void bridge.navigate(viewId, how.url);
    }
    return initial;
  },

  /** The link this page was opened for was clicked again while the page is shown: back to it. */
  openAgain(viewId: string, how: { url: string; openedAt: number }): void {
    const record = pages.get(viewId);
    if (!record?.alive || record.openedAt === null) return;
    if (opensAgain(record, how.openedAt) && states.get(viewId)?.url !== how.url) {
      void browser()?.navigate(viewId, how.url);
    }
  },

  /**
   * The person typed an address, or chose one, while this tab shows a page that lives: the page
   * goes there and the tab's history gains nothing (panel.md 3.2). False when there is no such
   * page; the caller then opens the address as a place (`panelStore.navigate`).
   */
  navigate(key: PanelKey, tabId: string, url: string): boolean {
    const tab = panelStore.get(key).tabs.find((item) => item.id === tabId);
    const entry = currentEntry(tab);
    const viewId = entry ? pageIdFor(entry) : null;
    const record = viewId ? pages.get(viewId) : undefined;
    if (!tab || !entry || !record?.alive) return false;
    takeOver(key, tab, entry);
    void browser()?.navigate(record.viewId, url);
    return true;
  },

  /**
   * The person typed in a page the agent opened, or sent it somewhere: the tab is theirs from now
   * on, so a public model is asked about for its sites like any other tab (context.md 4.2).
   */
  takenOver(viewId: string): void {
    const record = pages.get(viewId);
    if (!record?.key || !record.entryId) return;
    const found = findEntry(panelStore.get(record.key), record.entryId);
    if (found) takeOver(record.key, found.tab, found.entry);
  },

  /** The panel stopped showing it: main hides it and it keeps running, under the cap. */
  hide(viewId: string): void {
    const record = pages.get(viewId);
    const bridge = browser();
    if (record) record.onScreen = false;
    // A search is for the page in front: coming back to the tab does not bring its row back.
    pageHost.closeFind(viewId);
    if (bridge) void (bridge.release ?? bridge.destroy)(viewId);
    evict();
  },

  /** The page is over: its tab closed, its entry left the history, its chat went. */
  end(viewId: string): void {
    end(viewId);
  },

  /** The page's last state, also while it is hidden; null before its first. */
  state(viewId: string): EmbeddedBrowserState | null {
    return states.get(viewId) ?? null;
  },

  /** Whether main holds a page for it now. */
  isAlive(viewId: string): boolean {
    return pages.get(viewId)?.alive === true;
  },

  /** Whether an agent operation is running in it now. */
  isWorking(viewId: string): boolean {
    return pages.get(viewId)?.working === true;
  },

  /** The find row above the page: 0 while closed, a higher number at each request to open it. */
  findRequest(viewId: string): number {
    return pages.get(viewId)?.find ?? 0;
  },

  /** Opens the find row, or puts the keyboard back in it. */
  openFind(viewId: string): void {
    const record = pages.get(viewId);
    if (!record) return;
    record.find = ++findRequests;
    changed(viewId);
  },

  closeFind(viewId: string): void {
    const record = pages.get(viewId);
    if (!record || record.find === 0) return;
    record.find = 0;
    const bridge = browser();
    if (typeof bridge?.stopFind === 'function') void bridge.stopFind(viewId);
    changed(viewId);
  },

  /** One more at each change `watch` tells of, for `useSyncExternalStore`. */
  version(viewId: string): number {
    return versions.get(viewId) ?? 0;
  },

  /** Told at any change to what the panel draws about a page: its state, the agent, find, its end. */
  watch(viewId: string, listener: () => void): () => void {
    browser();
    let set = watchers.get(viewId);
    if (!set) {
      set = new Set();
      watchers.set(viewId, set);
    }
    set.add(listener);
    return () => {
      set?.delete(listener);
      if (set && set.size === 0) watchers.delete(viewId);
    };
  },

  subscribe(viewId: string, listener: (state: EmbeddedBrowserState | null) => void): () => void {
    browser();
    let set = subscribers.get(viewId);
    if (!set) {
      set = new Set();
      subscribers.set(viewId, set);
    }
    set.add(listener);
    return () => {
      set?.delete(listener);
      if (set && set.size === 0) subscribers.delete(viewId);
    };
  },

  /**
   * The person's answer for a site (context.md 4.2): main records it, for the provider the line
   * named and no other.
   */
  async answerSite(
    viewId: string,
    site: string,
    answer: 'yes' | 'no',
    provider: string | null
  ): Promise<void> {
    const bridge = browser();
    if (typeof bridge?.answerSite !== 'function') return;
    await bridge.answerSite(viewId, site, answer, provider);
  },
};

/** Whether `openedAt` is newer than the one the page acted on; it has acted on it from now on. */
function opensAgain(record: PageRecord, openedAt: number | undefined): boolean {
  if (openedAt === undefined || record.openedAt === openedAt) return false;
  const before = record.openedAt;
  record.openedAt = openedAt;
  return before !== null;
}

/** The agent's tab becomes the person's, on the page it shows. Nothing is loaded. */
function takeOver(key: PanelKey, tab: PanelTab, entry: PanelEntry) {
  if (tab.openedBy !== 'agent' || entry.place.kind !== 'web') return;
  if (currentEntry(tab)?.id !== entry.id) return;
  panelStore.navigate(key, tab.id, { ...entry.place, origin: 'person' }, entry.title);
  const record = pages.get(pageIdFor(entry) ?? '');
  const raised = findEntry(panelStore.get(key), entry.id)?.entry;
  // Raised by us, not by a click on its link.
  if (record && raised) record.openedAt = raised.openedAt;
}

function end(viewId: string) {
  const record = pages.get(viewId);
  pages.delete(viewId);
  states.delete(viewId);
  const bridge = browser();
  if ((record?.alive ?? true) && typeof bridge?.destroy === 'function') {
    void bridge.destroy(viewId);
  }
  for (const listener of [...(subscribers.get(viewId) ?? [])]) listener(null);
  changed(viewId);
  unwatchUnusedKeys();
}

/** What the store reads about a web entry: its page's title and address, while it exists. */
function pageFactsFor(entry: PanelEntry): PageFacts | null {
  const viewId = pageIdFor(entry);
  if (!viewId) return null;
  const record = pages.get(viewId);
  const state = states.get(viewId);
  if (!record && !state) return null;
  return {
    viewId: record?.alive ? viewId : '',
    url: state?.url || record?.url || '',
    title: state?.title ?? '',
    managedApp: state?.managedApp === true,
  };
}

setPageFacts(pageFactsFor);

/** Tests only. */
export function resetPageHostForTests(): void {
  stopListening?.();
  stopListening = null;
  listeningTo = null;
  stopMoved?.();
  stopMoved = null;
  for (const stop of keySubscriptions.values()) stop();
  keySubscriptions.clear();
  pages.clear();
  states.clear();
  subscribers.clear();
  watchers.clear();
  versions.clear();
  clock = 0;
  findRequests = 0;
  setPageFacts(pageFactsFor);
}
