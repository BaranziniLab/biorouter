import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EmbeddedBrowserState } from '../../../browser/types';
import { currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import type { PanelKey } from '../panel/panelTypes';
import { MAX_HIDDEN_PAGES, pageHost, pageIdFor, resetPageHostForTests } from './pageHost';

function state(url: string, extra: Partial<EmbeddedBrowserState> = {}): EmbeddedBrowserState {
  return {
    url,
    title: url,
    sourceRevision: '1',
    canGoBack: false,
    canGoForward: false,
    isLoading: false,
    error: null,
    site: null,
    answer: null,
    local: false,
    ...extra,
  };
}

function installBrowser() {
  const listeners = new Set<(payload: { viewId: string; state: EmbeddedBrowserState }) => void>();
  const browser = {
    create: vi.fn(async (_viewId: string, url: string) => state(url)),
    release: vi.fn(async (_viewId: string) => {}),
    destroy: vi.fn(async (_viewId: string) => {}),
    bind: vi.fn(async (_viewId: string, _binding: unknown) => {}),
    onState: vi.fn(
      (listener: (payload: { viewId: string; state: EmbeddedBrowserState }) => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      }
    ),
  };
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: { embeddedBrowser: browser },
  });
  return {
    browser,
    emit: (viewId: string, next: EmbeddedBrowserState) => {
      for (const listener of listeners) listener({ viewId, state: next });
    },
  };
}

/** Opens a page the person opened in a chat and returns its page id and entry. */
function openPage(key: PanelKey, url: string) {
  const { tabId } = panelStore.openPlace(key, { kind: 'web', url, origin: 'person' }, url, {
    newTab: true,
  });
  const entry = currentEntry(panelStore.get(key).tabs.find((tab) => tab.id === tabId))!;
  const viewId = pageIdFor(entry)!;
  pageHost.track({ viewId, key, entryId: entry.id, url });
  return { tabId, entry, viewId };
}

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  resetPageHostForTests();
});

afterEach(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  vi.useRealTimers();
});

describe('pageHost', () => {
  it('makes a page only from show, and binds it to its chat and tab', async () => {
    const { browser } = installBrowser();
    const { tabId, viewId } = openPage('chat:s1', 'https://a.test/');
    expect(browser.create).not.toHaveBeenCalled();
    await pageHost.show(viewId, { url: 'https://a.test/' });
    expect(browser.create).toHaveBeenCalledWith(viewId, 'https://a.test/');
    expect(browser.bind).toHaveBeenLastCalledWith(viewId, {
      sessionId: 's1',
      tab: tabId,
      hidden: false,
      openedBy: 'person',
    });
  });

  it('binds again when the hidden mark changes and when the tab goes elsewhere', async () => {
    const { browser } = installBrowser();
    const { tabId, viewId } = openPage('chat:s1', 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    panelStore.setHidden('chat:s1', tabId, true);
    expect(browser.bind).toHaveBeenLastCalledWith(
      viewId,
      expect.objectContaining({ hidden: true })
    );
    panelStore.navigate('chat:s1', tabId, { kind: 'file', path: '/a' }, 'a');
    // Only in the tab's history now: the agent cannot reach it.
    expect(browser.bind).toHaveBeenLastCalledWith(viewId, expect.objectContaining({ tab: null }));
    const calls = browser.bind.mock.calls.length;
    panelStore.resize('chat:s1', { width: 500 });
    expect(browser.bind.mock.calls.length).toBe(calls);
  });

  it('binds again when a new chat gets its id', async () => {
    vi.useFakeTimers();
    const { browser } = installBrowser();
    const key = panelStore.keyFor(undefined, 't1');
    const { viewId } = openPage(key, 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    expect(browser.bind).toHaveBeenLastCalledWith(
      viewId,
      expect.objectContaining({ sessionId: null })
    );
    panelStore.keyFor('s7', 't1');
    vi.runAllTimers();
    expect(browser.bind).toHaveBeenLastCalledWith(
      viewId,
      expect.objectContaining({ sessionId: 's7' })
    );
  });

  it('hiding releases the page; closing its tab destroys it', async () => {
    const { browser } = installBrowser();
    const { tabId, viewId } = openPage('chat:s1', 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    pageHost.hide(viewId);
    expect(browser.release).toHaveBeenCalledWith(viewId);
    expect(browser.destroy).not.toHaveBeenCalled();
    panelStore.closeTab('chat:s1', tabId);
    expect(browser.destroy).toHaveBeenCalledWith(viewId);
  });

  it('keeps six hidden pages, evicting the least recently shown website first', async () => {
    const { browser, emit } = installBrowser();
    const opened: string[] = [];
    for (let n = 0; n < MAX_HIDDEN_PAGES + 2; n += 1) {
      const { viewId } = openPage('chat:s1', `https://site${n}.test/`);
      await pageHost.show(viewId, { url: `https://site${n}.test/` });
      opened.push(viewId);
    }
    // The first page is an application: it goes only when no website is left.
    emit(opened[0], state('http://127.0.0.1/apps/x/', { managedApp: true }));
    for (const viewId of opened) pageHost.hide(viewId);
    const destroyed = browser.destroy.mock.calls.map(([viewId]) => viewId);
    expect(destroyed).toEqual([opened[1], opened[2]]);
    expect(pageHost.isAlive(opened[0])).toBe(true);
  });

  it('never evicts the page on screen, an agent tab or a page with a download', async () => {
    const { browser, emit } = installBrowser();
    const pages: string[] = [];
    for (let n = 0; n < MAX_HIDDEN_PAGES + 3; n += 1) {
      const { viewId } = openPage('chat:s1', `https://site${n}.test/`);
      await pageHost.show(viewId, { url: `https://site${n}.test/` });
      pages.push(viewId);
    }
    pageHost.track({
      viewId: 'agent-1',
      key: 'chat:s1',
      entryId: 'e-none',
      url: 'https://agent.test/',
      agent: true,
      alive: true,
    });
    emit(
      pages[0],
      state('https://site0.test/', {
        download: { id: 'd', filename: 'f', receivedBytes: 1, totalBytes: 2, state: 'progressing' },
      })
    );
    for (const viewId of pages.slice(0, -1)) pageHost.hide(viewId);
    const destroyed = browser.destroy.mock.calls.map(([viewId]) => viewId);
    expect(destroyed).not.toContain(pages[0]);
    expect(destroyed).not.toContain(pages[pages.length - 1]);
    expect(destroyed).not.toContain('agent-1');
    expect(destroyed).toEqual([pages[1], pages[2]]);
  });

  it('an evicted page loads its last address again only when it is shown', async () => {
    const { browser, emit } = installBrowser();
    const pages: string[] = [];
    for (let n = 0; n < MAX_HIDDEN_PAGES + 1; n += 1) {
      const { viewId } = openPage('chat:s1', `https://site${n}.test/`);
      await pageHost.show(viewId, { url: `https://site${n}.test/` });
      pages.push(viewId);
    }
    emit(pages[0], state('https://site0.test/later'));
    for (const viewId of pages) pageHost.hide(viewId);
    expect(pageHost.isAlive(pages[0])).toBe(false);
    browser.create.mockClear();
    // Nothing but show loads it: binding, a snapshot or a state read do not.
    panelStore.snapshot('chat:s1');
    pageHost.state(pages[0]);
    expect(browser.create).not.toHaveBeenCalled();
    await pageHost.show(pages[0], { url: 'https://site0.test/' });
    expect(browser.create).toHaveBeenCalledWith(pages[0], 'https://site0.test/later');
  });

  it('ends the person’s pages of a chat no longer open in this window', async () => {
    const { browser } = installBrowser();
    const { viewId } = openPage('chat:s1', 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    pageHost.hide(viewId);
    panelStore.retainOpenChats(['s2'], []);
    expect(browser.destroy).toHaveBeenCalledWith(viewId);
    // The tabs stay in the store.
    expect(panelStore.get('chat:s1').tabs).toHaveLength(1);
  });

  it('ends a deleted chat’s pages', async () => {
    const { browser } = installBrowser();
    const { viewId } = openPage('chat:s1', 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    panelStore.forgetChat('s1');
    expect(browser.destroy).toHaveBeenCalledWith(viewId);
  });

  it('keeps the page’s last state for a hidden tab and tells the store its address', async () => {
    const { emit } = installBrowser();
    const { viewId } = openPage('chat:s1', 'https://a.test/');
    await pageHost.show(viewId, { url: 'https://a.test/' });
    emit(viewId, state('https://a.test/next', { title: 'Next' }));
    pageHost.hide(viewId);
    expect(pageHost.state(viewId)?.title).toBe('Next');
    expect(panelStore.snapshot('chat:s1').tabs[0]).toMatchObject({
      kind: 'website',
      title: 'Next',
      url: 'https://a.test/next',
      viewId,
    });
  });
});
