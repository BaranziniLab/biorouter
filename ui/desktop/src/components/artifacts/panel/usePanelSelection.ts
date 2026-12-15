import { useCallback, useEffect, type RefObject } from 'react';
import { ARTIFACT_PANEL_ATTR } from '../../../utils/tabCycle';
import { textSelectedInside } from '../../QuotedTextSelection';
import { activeTabOf } from './panelHistory';
import { panelStore } from './panelStore';
import type { PanelKey, PanelSelection } from './panelTypes';

/**
 * What the person has selected in the side panel, for the message they send next (panel.md 2.4,
 * context.md 2).
 *
 * A click in the composer takes the selection away before the message is sent, so the last one
 * made in the panel is kept until it is sent, until the person selects something else, or until
 * the panel shows something else. Memory only. It is kept by the panel tab's id, which stays the
 * same when a new chat's panel moves to the chat its first message starts.
 *
 * A website's comes from the main process at the send. Text selected inside a figure's or an HTML
 * file's frame is left out: only the frame's own script can say what is selected there, and a
 * script could name text the person never chose. Ask about it, which shows the text, covers those.
 */

/** The longest a send waits for a website to say what is selected in it. */
export const PAGE_SELECTION_MS = 100;

/** One selection exists in a window, so one is kept. */
let kept: { tabId: string; entryId: string; text: string } | null = null;

/** The panel's content in front: not its tabs, its bar, or a layer on its way out. */
function panelContent(root: HTMLElement | null): HTMLElement | null {
  const panel = root?.querySelector<HTMLElement>(`[${ARTIFACT_PANEL_ATTR}]`) ?? null;
  return panel?.querySelector<HTMLElement>('[data-preview-layer="current"]') ?? panel;
}

/** The tab and the place in front, or null while the panel is closed or empty. */
function front(key: PanelKey): { tabId: string; entryId: string } | null {
  const panel = panelStore.get(key);
  const tab = panel.open ? activeTabOf(panel) : null;
  const entry = tab?.entries[tab.index];
  return tab && entry ? { tabId: tab.id, entryId: entry.id } : null;
}

async function pageSelection(viewId: string): Promise<string | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      window.electron.embeddedBrowser.selection(viewId),
      new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), PAGE_SELECTION_MS);
      }),
    ]);
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Gives a function that takes the selection, once. It answers at once, except for a website in
 * front, so an ordinary send waits for nothing.
 */
export function usePanelSelection(
  panelKey: PanelKey,
  hostRef: RefObject<HTMLElement | null>
): () => PanelSelection | null | Promise<PanelSelection | null> {
  useEffect(() => {
    const onSelectionChange = () => {
      const at = front(panelKey);
      if (!at) return;
      const content = panelContent(hostRef.current);
      const text = textSelectedInside(content).trim();
      if (text) {
        kept = { ...at, text };
        return;
      }
      // Another pane's panel keeps its own.
      if (kept?.tabId !== at.tabId) return;
      // The caret went to a control outside the panel, such as the composer, and nothing else is
      // selected: what was selected in the panel is still what the person means.
      const focused = document.activeElement;
      const moved = focused && focused !== document.body && !content?.contains(focused);
      if (moved && document.getSelection()?.isCollapsed !== false) return;
      kept = null;
    };
    document.addEventListener('selectionchange', onSelectionChange);
    return () => document.removeEventListener('selectionchange', onSelectionChange);
  }, [hostRef, panelKey]);

  return useCallback(() => {
    const at = front(panelKey);
    if (!at) return null;
    const { tabId, entryId } = at;
    const mine = kept?.tabId === tabId ? kept : null;
    if (mine) kept = null;
    const tab = panelStore.snapshot(panelKey).tabs.find((each) => each.id === tabId);
    if (!tab || tab.hidden) return null;
    if (tab.viewId) {
      // The address before the answer: words that come from another page by then go nowhere.
      const { url } = tab;
      return pageSelection(tab.viewId).then((said) => {
        const text = said?.trim();
        return text ? { tabId, entryId, text, url } : null;
      });
    }
    return mine?.entryId === entryId ? { tabId, entryId, text: mine.text } : null;
  }, [panelKey]);
}
