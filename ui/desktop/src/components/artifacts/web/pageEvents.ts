import type { EmbeddedBrowserOpened } from '../../../browser/types';
import { hostTitle } from '../artifactIdentity';
import { currentEntry, findEntry } from '../panel/panelHistory';
import { panelKeys, panelStore } from '../panel/panelStore';
import { activePanelKey } from '../panel/panelToggleRegistry';
import type { PanelKey, PanelTab } from '../panel/panelTypes';
import { pageHost, pageIdFor } from './pageHost';

/**
 * Main's page events for the whole window (panel.md 13.2), started once in App.tsx, so they reach a
 * chat whose panel is not on screen. This is the only code that may attach a page main already
 * holds to a tab (a `viewId` on a place) or open a place as the agent's (`origin: 'agent'`).
 */

/** The panel tab whose page is `viewId`, in any chat. `current`: only a tab showing it now. */
function findPage(viewId: string, current: boolean): { key: PanelKey; tab: PanelTab } | null {
  for (const key of panelKeys()) {
    const panel = panelStore.get(key);
    for (const tab of panel.tabs) {
      const entries = current ? [currentEntry(tab)] : tab.entries;
      if (entries.some((entry) => entry && pageIdFor(entry) === viewId)) return { key, tab };
    }
  }
  return null;
}

/** BB-04: a page in a panel tab opened a new tab (`target=_blank`, a middle click). */
export function handleOpened(opened: EmbeddedBrowserOpened): void {
  const opener = findPage(opened.openerViewId, false);
  if (!opener) return;
  const browser = window.electron?.embeddedBrowser;
  void browser?.claim?.(opened.viewId);
  const onScreen = activePanelKey() === opener.key;
  // The agent's when its own operation opened it; the person's otherwise (context.md 4.1).
  const by = opened.openedBy;
  const { tabId } = panelStore.openPlace(
    opener.key,
    {
      kind: 'web',
      url: opened.url,
      // Claimed from main: the panel's own page, live from the start.
      origin: by,
      viewId: opened.viewId,
    },
    hostTitle(opened.url),
    {
      newTab: true,
      background: !(opened.foreground && onScreen),
      by,
      // A tab a hidden page opened is hidden too: by main, which knew when it opened, or by the
      // person since.
      hidden: opener.tab.hidden || opened.hidden,
    }
  );
  // Beside the tab that opened it.
  const panel = panelStore.get(opener.key);
  const openerIndex = panel.tabs.findIndex((tab) => tab.id === opener.tab.id);
  const after = panel.tabs[openerIndex + 1];
  if (after && after.id !== tabId) panelStore.reorder(opener.key, tabId, after.id);
  const entry = currentEntry(panelStore.get(opener.key).tabs.find((tab) => tab.id === tabId));
  if (entry) {
    pageHost.track({
      viewId: opened.viewId,
      key: opener.key,
      entryId: entry.id,
      url: opened.url,
      agent: by === 'agent',
      alive: true,
    });
  }
}

/** BB-15: main asks a chat's panel to show a tab the agent opened. The panel opens on it. */
export function handleShowTab(shown: {
  sessionId: string;
  viewId: string;
  url: string;
  title: string;
}): void {
  if (!shown.sessionId) return;
  const key: PanelKey = `chat:${shown.sessionId}`;
  const url = shown.url || 'about:blank';
  const { tabId } = panelStore.openPlace(
    key,
    { kind: 'web', url, origin: 'agent', viewId: shown.viewId },
    shown.title || hostTitle(url),
    { by: 'agent' }
  );
  const tab = panelStore.get(key).tabs.find((item) => item.id === tabId);
  const entry = currentEntry(tab);
  if (entry) {
    pageHost.track({
      viewId: shown.viewId,
      key,
      entryId: entry.id,
      url,
      agent: true,
      alive: true,
    });
  }
}

/** BB-15: the agent closed a tab it opened (browser_tabs close): its panel tab goes too. */
export function handleCloseTab(closed: { sessionId: string; viewId: string }): void {
  const key: PanelKey = `chat:${closed.sessionId}`;
  const panel = panelStore.get(key);
  for (const tab of panel.tabs) {
    const entry = currentEntry(tab);
    if (entry && pageIdFor(entry) === closed.viewId) {
      panelStore.closeTab(key, tab.id);
      return;
    }
  }
  // Only in a tab's history: that entry has no page any more.
  for (const tab of panel.tabs) {
    for (const entry of tab.entries) {
      if (pageIdFor(entry) === closed.viewId && findEntry(panel, entry.id)) {
        pageHost.end(closed.viewId);
        return;
      }
    }
  }
}

let stops: (() => void)[] | null = null;

/** Starts listening, once per window. Returns the function that stops. */
export function startPageEvents(): () => void {
  if (stops) return stopPageEvents;
  stops = [];
  const browser = window.electron?.embeddedBrowser;
  const agent = window.electron?.browserAgent;
  if (typeof browser?.onOpened === 'function') stops.push(browser.onOpened(handleOpened));
  if (typeof agent?.onShowTab === 'function') stops.push(agent.onShowTab(handleShowTab));
  if (typeof agent?.onCloseTab === 'function') stops.push(agent.onCloseTab(handleCloseTab));
  return stopPageEvents;
}

export function stopPageEvents(): void {
  for (const stop of stops ?? []) stop();
  stops = null;
}
