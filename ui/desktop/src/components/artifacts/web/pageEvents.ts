import type { EmbeddedBrowserOpened, EmbeddedBrowserShortcut } from '../../../browser/types';
import type { PageAsk } from '../../../preload';
import type { CommandId } from '../../../shortcuts/registry';
import { runAppCommand } from '../../../shortcuts/useAppCommands';
import { toastError } from '../../../toasts';
import { sendArtifactAnnotation } from '../../../utils/annotationChannel';
import { sendQuotedText } from '../../../utils/quotedText';
import { ARTIFACT_PANEL_ATTR } from '../../../utils/tabCycle';
import { hostTitle } from '../artifactIdentity';
import { focusPanelSoon } from '../panel/panelFocus';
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

/** The person typed in a page the agent opened: the tab is theirs from now on (context.md 4.2). */
export function handleTakenOver({ viewId }: { viewId: string }): void {
  pageHost.takenOver(viewId);
}

const addressFields = new Map<PanelKey, Set<() => void>>();

/**
 * Cmd or Ctrl L was pressed while a page of this panel had the keyboard: the location field puts
 * the keyboard in itself. Returns the function that stops listening.
 */
export function onFocusAddress(key: PanelKey, focus: () => void): () => void {
  const set = addressFields.get(key) ?? new Set();
  addressFields.set(key, set);
  set.add(focus);
  return () => {
    set.delete(focus);
    if (set.size === 0 && addressFields.get(key) === set) addressFields.delete(key);
  };
}

/** A key pressed while the page had the keyboard, which main mapped (panel.md 13.2). */
export function handleShortcut(pressed: EmbeddedBrowserShortcut): void {
  const found = findPage(pressed.viewId, true);
  if (!found) return;
  if (pressed.action === 'command') runFromPage(found.key, pressed.command);
  else if (pressed.action === 'close-tab') panelStore.closeTab(found.key, found.tab.id);
  else if (pressed.action === 'find') pageHost.openFind(pressed.viewId);
  else for (const focus of [...(addressFields.get(found.key) ?? [])]) focus();
}

/**
 * The app's own key, pressed in the page. The page was in this panel, so the keyboard is in the
 * panel now, on its tab in front, and the command runs as it would from there.
 */
function runFromPage(key: PanelKey, command: CommandId): void {
  const panel = Array.from(document.querySelectorAll(`[${ARTIFACT_PANEL_ATTR}]`)).find(
    (one) => one.getAttribute(ARTIFACT_PANEL_ATTR) === key
  );
  const front = panel?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
  front?.focus({ preventScroll: true });
  const before = panelStore.get(key).activeTabId;
  runAppCommand(command);
  if (panelStore.get(key).activeTabId !== before) focusPanelSoon(key);
}

/** Where what a page asks about goes: the composer beside the panel that shows the page. */
export interface PageComposer {
  /** None on Home, where the chat has not started. */
  sessionId?: string;
  /** The composer's own `quoteScope`. */
  scope?: string;
}

const composers = new Map<PanelKey, PageComposer>();

/** The panel on screen says which composer is its own. Returns the function that takes it back. */
export function setPageComposer(key: PanelKey, composer: PageComposer): () => void {
  composers.set(key, composer);
  return () => {
    if (composers.get(key) === composer) composers.delete(key);
  };
}

export const ASK_COPY = {
  textFailed: 'Could not attach selected text',
  pictureFailed: 'Could not attach the picture',
  openChat: 'Open the chat this page is in, then try again.',
} as const;

/** A page's address without what may name a person or a session in it. */
function reducedAddress(url: string): string {
  return url.replace(/[?#].*$/, '');
}

/**
 * **Ask about it** in a page's own menu (context.md 8): the selected text, or the picture, goes to
 * the composer of the chat the page is in, as text the person selected from another source. It is
 * never sent, and it answers nothing about the site. The same on an agent's tab and a hidden one.
 */
export function handleAsk(ask: PageAsk): void {
  const picture = ask.kind === 'image' ? ask.path : null;
  const found = findPage(ask.viewId, true) ?? findPage(ask.viewId, false);
  const key = found?.key;
  const composer = key ? composers.get(key) : undefined;
  const sessionId = composer?.sessionId ?? (key?.startsWith('chat:') ? key.slice(5) : undefined);
  const title = ask.title || hostTitle(ask.url);
  const locator = reducedAddress(ask.url) || undefined;

  if (ask.kind === 'text') {
    try {
      if (!found || (!sessionId && !composer)) throw new Error(ASK_COPY.openChat);
      sendQuotedText({
        source: { sessionId: sessionId ?? '', scope: composer?.scope, title, locator },
        text: ask.text,
      });
    } catch (error) {
      toastError({
        title: ASK_COPY.textFailed,
        msg: error instanceof Error ? error.message : ASK_COPY.openChat,
      });
    }
    return;
  }
  if (!sessionId || !picture) {
    if (picture) window.electron?.deleteTempFile(picture);
    toastError({ title: ASK_COPY.pictureFailed, msg: ASK_COPY.openChat });
    return;
  }
  sendArtifactAnnotation({
    sessionId,
    imagePath: picture,
    sourceTitle: title,
    sourceLocator: locator,
    sourceTrust: 'untrusted_external',
    // One picture of the page, not an area of the panel.
    whole: true,
    region: {
      x: 0,
      y: 0,
      width: ask.width,
      height: ask.height,
      surfaceWidth: ask.width,
      surfaceHeight: ask.height,
    },
    width: ask.width,
    height: ask.height,
  });
}

let stops: (() => void)[] | null = null;

/** Starts listening, once per window. Returns the function that stops. */
export function startPageEvents(): () => void {
  if (stops) return stopPageEvents;
  stops = [];
  const browser = window.electron?.embeddedBrowser;
  const agent = window.electron?.browserAgent;
  if (typeof browser?.onOpened === 'function') stops.push(browser.onOpened(handleOpened));
  if (typeof browser?.onTakenOver === 'function') {
    stops.push(browser.onTakenOver(handleTakenOver));
  }
  if (typeof browser?.onShortcut === 'function') stops.push(browser.onShortcut(handleShortcut));
  if (typeof browser?.onAsk === 'function') stops.push(browser.onAsk(handleAsk));
  if (typeof agent?.onShowTab === 'function') stops.push(agent.onShowTab(handleShowTab));
  if (typeof agent?.onCloseTab === 'function') stops.push(agent.onCloseTab(handleCloseTab));
  return stopPageEvents;
}

export function stopPageEvents(): void {
  for (const stop of stops ?? []) stop();
  stops = null;
}
