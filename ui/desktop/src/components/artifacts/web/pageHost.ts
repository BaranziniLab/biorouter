import type { EmbeddedBrowserState } from '../../../browser/types';
import { findEntry } from '../panel/panelHistory';
import { isLiveKey, panelStore, setPageFacts, type PageFacts } from '../panel/panelStore';
import type { PanelEntry, PanelKey } from '../panel/panelTypes';

/**
 * Every Biorouter Browser page in this window, kept outside React (panel.md 13.1 and 13.3). A page
 * outlives the component that shows it: a person's page keeps running hidden when its tab is not in
 * front, its panel is closed or its chat is off screen, and ends when its tab closes, its entry
 * leaves the tab's history, its chat closes or is deleted, or it is evicted. A page the agent
 * opened is main's and is never evicted.
 *
 * Only `show` makes a page or loads one again: the agent asking for a page that ended loads
 * nothing. `bind` tells main whose each page is, so main answers the agent by the same rule.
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

/** What main's `embeddedBrowser` gains in step 2 (panel.md 20); absent until main has it. */
interface BrowserAdditions {
  bind?: (viewId: string, to: PageBinding) => Promise<void>;
  answerSite?: (viewId: string, site: string, answer: 'yes' | 'no') => Promise<void>;
}

type Browser = NonNullable<Window['electron']>['embeddedBrowser'] & BrowserAdditions;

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
  working: boolean;
  bound: string | null;
}

const pages = new Map<string, PageRecord>();
const states = new Map<string, EmbeddedBrowserState>();
const subscribers = new Map<string, Set<(state: EmbeddedBrowserState | null) => void>>();
const keySubscriptions = new Map<PanelKey, () => void>();
let listeningTo: Browser | null = null;
let stopListening: (() => void) | null = null;
let stopMoved: (() => void) | null = null;
let clock = 0;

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
      })
    );
  }
  const agent = window.electron?.browserAgent;
  if (typeof agent?.onActivity === 'function') {
    stops.push(
      agent.onActivity((activity) => {
        const record = pages.get(activity.viewId);
        if (record) record.working = activity.active;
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

function bindingFor(record: PageRecord): PageBinding | null {
  if (!record.key || !record.entryId) return null;
  const found = findEntry(panelStore.get(record.key), record.entryId);
  if (!found) return null;
  return {
    sessionId: record.key.startsWith('chat:') ? record.key.slice(5) : null,
    tab: found.current ? found.tab.id : null,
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
    const changed = record.key !== page.key || record.entryId !== page.entryId;
    record.key = page.key;
    record.entryId = page.entryId;
    if (!record.url) record.url = page.url;
    record.managedOnly = page.managedOnly ?? record.managedOnly;
    record.agent = page.agent ?? record.agent;
    if (page.alive) record.alive = true;
    if (changed) record.bound = null;
    watchKey(page.key);
    bind(record);
  },

  /**
   * Shows a page in the panel: makes it in main, or attaches to the one main holds. The only call
   * that loads an evicted or restored page.
   */
  async show(
    viewId: string,
    how: { url: string; managedOnly?: boolean }
  ): Promise<EmbeddedBrowserState | null> {
    const bridge = browser();
    const record = recordFor(viewId);
    if (!record.url) record.url = how.url;
    if (how.managedOnly !== undefined) record.managedOnly = how.managedOnly;
    record.onScreen = true;
    record.shownAt = ++clock;
    if (!bridge) return null;
    // A page that ended loads its last address again; one that lives is attached.
    const target = record.alive ? how.url : record.url || how.url;
    const initial = record.managedOnly
      ? await bridge.create(viewId, target, true)
      : await bridge.create(viewId, target);
    if (initial) {
      record.alive = true;
      states.set(viewId, initial);
      bind(record);
    }
    return initial;
  },

  /** The panel stopped showing it: main hides it and it keeps running, under the cap. */
  hide(viewId: string): void {
    const record = pages.get(viewId);
    const bridge = browser();
    if (record) record.onScreen = false;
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

  /** The person's answer for a site (context.md 4.2): main records it. */
  async answerSite(viewId: string, site: string, answer: 'yes' | 'no'): Promise<void> {
    const bridge = browser();
    if (typeof bridge?.answerSite === 'function') await bridge.answerSite(viewId, site, answer);
  },
};

function end(viewId: string) {
  const record = pages.get(viewId);
  pages.delete(viewId);
  states.delete(viewId);
  const bridge = browser();
  if ((record?.alive ?? true) && typeof bridge?.destroy === 'function') {
    void bridge.destroy(viewId);
  }
  for (const listener of [...(subscribers.get(viewId) ?? [])]) listener(null);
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
  clock = 0;
  setPageFacts(pageFactsFor);
}
