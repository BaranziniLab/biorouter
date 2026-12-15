import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { currentEntry } from './panelHistory';
import { PANEL_STORAGE_KEY, parsePanels } from './panelStorage';
import {
  flushPanelStore,
  isLiveKey,
  panelStore,
  PANEL_SAVE_DELAY_MS,
  resetPanelStoreForTests,
} from './panelStore';
import type { PanelKey } from './panelTypes';

const file = (path: string) => ({ kind: 'file' as const, path });

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
});

afterEach(() => {
  vi.useRealTimers();
  resetPanelStoreForTests();
  window.sessionStorage.clear();
});

/** A reload: the store forgets everything and reads session storage again. */
function reload() {
  flushPanelStore();
  resetPanelStoreForTests({ keepStorage: true });
}

describe('records', () => {
  it('gives a stable empty record for a key with nothing in it', () => {
    const key: PanelKey = 'chat:none';
    expect(panelStore.get(key)).toBe(panelStore.get(key));
    expect(panelStore.get(key).tabs).toEqual([]);
  });

  it('tells only the changed chat’s listeners, and raises its revision', () => {
    const a = vi.fn();
    const b = vi.fn();
    panelStore.subscribe('chat:a', a);
    panelStore.subscribe('chat:b', b);
    panelStore.openPlace('chat:a', file('/x'), 'x');
    expect(a).toHaveBeenCalledTimes(1);
    expect(b).not.toHaveBeenCalled();
    expect(panelStore.get('chat:a').revision).toBe(1);
  });

  it('closing keeps the tabs; opening shows them again', () => {
    panelStore.openPlace('chat:a', file('/x'), 'x');
    panelStore.closePanel('chat:a');
    expect(panelStore.get('chat:a').open).toBe(false);
    expect(panelStore.get('chat:a').tabs).toHaveLength(1);
    panelStore.openPanel('chat:a');
    expect(panelStore.get('chat:a').open).toBe(true);
    expect(panelStore.get('chat:a').tabs).toHaveLength(1);
  });

  it('opening a panel with no tabs adds one empty tab', () => {
    panelStore.openPanel('tab:t1');
    const panel = panelStore.get('tab:t1');
    expect(panel.open).toBe(true);
    expect(currentEntry(panel.tabs[0])?.place).toEqual({ kind: 'start' });
    expect(currentEntry(panel.tabs[0])?.title).toBe('New tab');
  });
});

describe('a new chat (2.2)', () => {
  it('keyFor moves a tab: record to the chat the first time it has an id', async () => {
    vi.useFakeTimers();
    const moved = vi.fn();
    panelStore.onMoved(moved);
    expect(panelStore.keyFor(undefined, 't1')).toBe('tab:t1');
    panelStore.openPanel('tab:t1');
    const before = panelStore.get('tab:t1');
    expect(panelStore.keyFor('s1', 't1')).toBe('chat:s1');
    expect(panelStore.get('chat:s1').tabs).toEqual(before.tabs);
    expect(panelStore.get('tab:t1').tabs).toEqual([]);
    expect(moved).not.toHaveBeenCalled();
    vi.runAllTimers();
    expect(moved).toHaveBeenCalledWith('tab:t1', 'chat:s1');
    // Idempotent.
    expect(panelStore.keyFor('s1', 't1')).toBe('chat:s1');
    vi.runAllTimers();
    expect(moved).toHaveBeenCalledTimes(1);
  });

  it('adopt hands Home’s tabs, hidden marks and width to the chat its first message started', () => {
    const moved = vi.fn();
    panelStore.onMoved(moved);
    const { tabId } = panelStore.openPlace('tab:home', file('/x'), 'x');
    panelStore.setHidden('tab:home', tabId, true);
    panelStore.resize('tab:home', { width: 500 });
    panelStore.adopt('tab:home', 's9');
    const chat = panelStore.get('chat:s9');
    expect(chat.tabs.map((tab) => tab.id)).toEqual([tabId]);
    expect(chat.tabs[0].hidden).toBe(true);
    expect(chat.width).toBe(500);
    expect(chat.open).toBe(true);
    expect(panelStore.get('tab:home').tabs).toEqual([]);
    expect(moved).toHaveBeenCalledWith('tab:home', 'chat:s9');
  });

  it('keeps Home’s tabs when the new chat has an id an older chat had', () => {
    const old = '2026-12-01T00:00:00Z';
    const now = '2026-12-14T00:00:00Z';
    const detach = panelStore.attach('chat:s9', { createdAt: old });
    panelStore.openPlace('chat:s9', file('/old'), 'old');
    detach();
    const { tabId } = panelStore.openPlace('tab:home', file('/x'), 'x');
    panelStore.adopt('tab:home', 's9');
    expect(panelStore.get('chat:s9').tabs.map((tab) => tab.id)).toEqual([tabId]);
    panelStore.attach('chat:s9', { createdAt: now });
    expect(panelStore.get('chat:s9').tabs.map((tab) => tab.id)).toEqual([tabId]);
  });

  it('keeps Home’s tabs when only the older chat’s date is left', () => {
    panelStore.attach('chat:s9', { createdAt: '2026-12-01T00:00:00Z' })();
    const { tabId } = panelStore.openPlace('tab:home', file('/x'), 'x');
    panelStore.adopt('tab:home', 's9');
    panelStore.attach('chat:s9', { createdAt: '2026-12-14T00:00:00Z' });
    expect(panelStore.get('chat:s9').tabs.map((tab) => tab.id)).toEqual([tabId]);
  });

  it('adds Home’s tabs to a chat that is already on screen', () => {
    panelStore.attach('chat:s9', { createdAt: '2026-12-14T00:00:00Z' });
    const own = panelStore.openPlace('chat:s9', file('/own'), 'own').tabId;
    const { tabId } = panelStore.openPlace('tab:home', file('/x'), 'x');
    panelStore.adopt('tab:home', 's9');
    expect(panelStore.get('chat:s9').tabs.map((tab) => tab.id)).toEqual([own, tabId]);
  });

  it('keeps a new tab’s panel when its first message gets an id an older chat had', () => {
    const detach = panelStore.attach('chat:s1', { createdAt: '2026-12-01T00:00:00Z' });
    panelStore.openPlace('chat:s1', file('/old'), 'old');
    detach();
    const { tabId } = panelStore.openPlace('tab:t1', file('/x'), 'x');
    expect(panelStore.keyFor('s1', 't1')).toBe('chat:s1');
    const moved = vi.fn();
    panelStore.onMoved(moved);
    panelStore.attach('chat:s1', { createdAt: '2026-12-14T00:00:00Z' });
    expect(panelStore.get('chat:s1').tabs.map((tab) => tab.id)).toEqual([tabId]);
    expect(moved).toHaveBeenCalledWith('tab:t1', 'chat:s1');
  });

  it('leaves an existing chat its own panel when a new tab is switched to it', () => {
    const created = '2026-12-01T00:00:00Z';
    const detach = panelStore.attach('chat:s1', { createdAt: created });
    const own = panelStore.openPlace('chat:s1', file('/own'), 'own').tabId;
    detach();
    panelStore.openPlace('tab:t1', file('/x'), 'x');
    panelStore.keyFor('s1', 't1');
    panelStore.attach('chat:s1', { createdAt: created });
    expect(panelStore.get('chat:s1').tabs.map((tab) => tab.id)).toEqual([own]);
  });

  it('adopt says the panel moved before Home’s panel is seen empty', () => {
    panelStore.openPlace('tab:home', file('/x'), 'x');
    const told: string[] = [];
    panelStore.onMoved((from, to) => told.push(`${from} is ${to}`));
    panelStore.subscribe('tab:home', () => told.push('home'));
    panelStore.subscribe('chat:s9', () => told.push('chat'));
    panelStore.adopt('tab:home', 's9');
    expect(told).toEqual(['tab:home is chat:s9', 'home', 'chat']);
  });

  it('a chat Home has just started is open here before the chat strip has it', () => {
    panelStore.retainOpenChats(['old'], ['t1']);
    panelStore.openPlace('tab:home', file('/x'), 'x');
    expect(isLiveKey('chat:s9')).toBe(false);
    panelStore.adopt('tab:home', 's9');
    expect(isLiveKey('chat:s9')).toBe(true);
    // The strip changes for another reason, then has the chat, then loses it.
    panelStore.retainOpenChats(['old'], ['t1']);
    expect(isLiveKey('chat:s9')).toBe(true);
    panelStore.retainOpenChats(['old', 's9'], ['t1', 't2']);
    expect(isLiveKey('chat:s9')).toBe(true);
    panelStore.retainOpenChats(['old'], ['t1']);
    expect(isLiveKey('chat:s9')).toBe(false);
  });

  it('a chat Home started is not open here any more once it is deleted', () => {
    panelStore.retainOpenChats(['old'], ['t1']);
    panelStore.openPlace('tab:home', file('/x'), 'x');
    panelStore.adopt('tab:home', 's9');
    panelStore.forgetChat('s9');
    expect(isLiveKey('chat:s9')).toBe(false);
  });
});

describe('the agent and the hidden mark', () => {
  it('openPlace with hidden opens a hidden tab; setHidden turns it on and off', () => {
    const { tabId } = panelStore.openPlace(
      'chat:a',
      { kind: 'web', url: 'https://a.test/', origin: 'person', viewId: 'v1' },
      'a',
      { hidden: true, newTab: true }
    );
    expect(panelStore.get('chat:a').tabs[0].hidden).toBe(true);
    expect(panelStore.snapshot('chat:a').tabs[0]).toMatchObject({ id: tabId, hidden: true });
    panelStore.setHidden('chat:a', tabId, false);
    expect(panelStore.get('chat:a').tabs[0].hidden).toBe(false);
    const revision = panelStore.get('chat:a').revision;
    panelStore.setHidden('chat:a', 'p-404', true);
    expect(panelStore.get('chat:a').revision).toBe(revision);
  });

  it('the hidden mark survives a reload', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('/x'), 'x');
    panelStore.setHidden('chat:a', tabId, true);
    reload();
    expect(panelStore.get('chat:a').tabs[0]).toMatchObject({ id: tabId, hidden: true });
  });

  it('goTo writes the view, raises openedAt once, and clamps', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('/doc.pdf'), 'doc.pdf');
    const entry = currentEntry(panelStore.get('chat:a').tabs[0])!;
    panelStore.goTo('chat:a', tabId, { page: 0, zoom: 9, line: 4 });
    const after = currentEntry(panelStore.get('chat:a').tabs[0])!;
    expect(after.id).toBe(entry.id);
    expect(after.openedAt).toBeGreaterThan(entry.openedAt);
    expect(after.place).toEqual({ kind: 'file', path: '/doc.pdf', line: 4 });
    expect(panelStore.view(entry.id)).toEqual({ page: 1, zoom: 4 });
    const revision = panelStore.get('chat:a').revision;
    panelStore.goTo('chat:a', 'p-404', { page: 2 });
    expect(panelStore.get('chat:a').revision).toBe(revision);
  });

  it('goTo drops the kept scroll for a line, a page or a sheet, and keeps it for a zoom', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('/doc.pdf'), 'doc.pdf');
    const { id } = currentEntry(panelStore.get('chat:a').tabs[0])!;
    const scroll = { top: 900, left: 0 };
    panelStore.noteView(id, { scroll });
    panelStore.goTo('chat:a', tabId, { zoom: 2 });
    expect(panelStore.view(id)).toEqual({ zoom: 2, scroll });
    for (const spot of [{ line: 4 }, { page: 2 }, { sheet: 'Doses' }]) {
      panelStore.noteView(id, { scroll });
      panelStore.goTo('chat:a', tabId, spot);
      expect(panelStore.view(id)).not.toHaveProperty('scroll');
    }
  });

  it('the snapshot sends a hidden tab as its id and the latched page', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('/doc.pdf'), 'doc.pdf');
    const entry = currentEntry(panelStore.get('chat:a').tabs[0])!;
    panelStore.noteView(entry.id, { page: 3 });
    panelStore.latchForSend('chat:a', { tabId, text: 'x'.repeat(600) });
    const snapshot = panelStore.snapshot('chat:a');
    expect(snapshot.tabs[0]).toMatchObject({ kind: 'file', path: '/doc.pdf', page: 3 });
    expect(snapshot.selection?.text).toHaveLength(400);
  });

  it('keeps the latched words and page with the file they came from, not with its tab', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('/w/.env'), '.env');
    const entry = currentEntry(panelStore.get('chat:a').tabs[0])!;
    panelStore.noteView(entry.id, { page: 3 });
    panelStore.latchForSend('chat:a', { tabId, entryId: entry.id, text: 'PASSWORD=x' });
    panelStore.navigate('chat:a', tabId, file('/w/notes.pdf'), 'notes.pdf');
    const moved = panelStore.snapshot('chat:a');
    expect(moved.tabs[0].path).toBe('/w/notes.pdf');
    expect(moved.selection).toBeNull();
    expect(moved.tabs[0].page).toBeUndefined();
    // Nor when the tab had already moved on while a website was asked what is selected in it.
    panelStore.latchForSend('chat:a', { tabId, entryId: entry.id, text: 'PASSWORD=x' });
    expect(panelStore.snapshot('chat:a').selection).toBeNull();
  });
});

describe('lifecycle (panel.md 5)', () => {
  it('forgetChat drops the chat and its storage', () => {
    panelStore.openPlace('chat:a', file('/x'), 'x');
    flushPanelStore();
    panelStore.forgetChat('a');
    flushPanelStore();
    expect(panelStore.get('chat:a').tabs).toEqual([]);
    expect(parsePanels(window.sessionStorage.getItem(PANEL_STORAGE_KEY))).toEqual([]);
  });

  it('retainOpenChats keeps a closed chat’s tabs, marks it not live and drops closed tab: records', () => {
    panelStore.openPlace('chat:a', file('/x'), 'x');
    panelStore.openPanel('tab:t1');
    panelStore.openPanel('tab:home');
    const told = vi.fn();
    panelStore.subscribe('chat:a', told);
    panelStore.retainOpenChats(['b'], ['t2']);
    expect(panelStore.get('chat:a').tabs).toHaveLength(1);
    expect(isLiveKey('chat:a')).toBe(false);
    expect(told).toHaveBeenCalled();
    expect(panelStore.get('tab:t1').tabs).toEqual([]);
    expect(panelStore.get('tab:home').tabs).toHaveLength(1);
  });

  it('a replay is dropped one tick after its host detaches, not when StrictMode remounts', () => {
    vi.useFakeTimers();
    const detach = panelStore.attach('view:skills', {});
    panelStore.openPlace('view:skills', file('/x'), 'x');
    detach();
    const again = panelStore.attach('view:skills', {});
    vi.runAllTimers();
    expect(panelStore.get('view:skills').tabs).toHaveLength(1);
    again();
    vi.runAllTimers();
    expect(panelStore.get('view:skills').tabs).toEqual([]);
  });

  it('a reissued session id drops the record', () => {
    const detach = panelStore.attach('chat:a', { createdAt: '2026-12-01T00:00:00Z' });
    panelStore.openPlace('chat:a', file('/x'), 'x');
    detach();
    reload();
    panelStore.attach('chat:a', { createdAt: '2026-12-01T00:00:00Z' });
    expect(panelStore.get('chat:a').tabs).toHaveLength(1);
    panelStore.attach('chat:a', { createdAt: '2026-12-14T00:00:00Z' });
    expect(panelStore.get('chat:a').tabs).toEqual([]);
  });
});

describe('session storage', () => {
  it('a test reset removes what an earlier test saved, and a reload keeps it', () => {
    panelStore.openPlace('chat:a', file('/x'), 'x');
    flushPanelStore();
    reload();
    expect(panelStore.get('chat:a').tabs).toHaveLength(1);
    flushPanelStore();
    resetPanelStoreForTests();
    expect(window.sessionStorage.getItem(PANEL_STORAGE_KEY)).toBeNull();
    expect(panelStore.get('chat:a').tabs).toEqual([]);
  });

  it('writes 400 ms after the last change, only chat: keys', () => {
    vi.useFakeTimers();
    panelStore.openPlace('chat:a', file('/x'), 'x');
    panelStore.openPlace('tab:t', file('/y'), 'y');
    expect(window.sessionStorage.getItem(PANEL_STORAGE_KEY)).toBeNull();
    vi.advanceTimersByTime(PANEL_SAVE_DELAY_MS);
    const saved = parsePanels(window.sessionStorage.getItem(PANEL_STORAGE_KEY));
    expect(saved.map((chat) => chat.panel.key)).toEqual(['chat:a']);
  });

  it('a reload brings back tabs, order, width, fold and scroll, and new ids continue above', () => {
    const first = panelStore.openPlace('chat:a', file('/x'), 'x', { newTab: true });
    const second = panelStore.openPlace('chat:a', file('/y'), 'y', { newTab: true });
    panelStore.reorder('chat:a', second.tabId, first.tabId);
    panelStore.resize('chat:a', { width: 610, folded: true });
    const entry = currentEntry(panelStore.get('chat:a').tabs[0])!;
    panelStore.noteView(entry.id, { scroll: { top: 300, left: 0 } });
    panelStore.closePanel('chat:a');
    reload();
    const panel = panelStore.get('chat:a');
    expect(panel.open).toBe(false);
    expect(panel.tabs.map((tab) => tab.id)).toEqual([second.tabId, first.tabId]);
    expect(panel.width).toBe(610);
    expect(panel.folded).toBe(true);
    expect(panelStore.view(entry.id)).toEqual({ scroll: { top: 300, left: 0 } });
    const next = panelStore.openPlace('chat:a', file('/z'), 'z', { newTab: true });
    expect(Number(next.tabId.slice(2))).toBeGreaterThan(Number(second.tabId.slice(2)));
  });
});
