import { describe, expect, it } from 'vitest';
import {
  backTab,
  clampSpot,
  closeTabIn,
  currentEntry,
  emptyPanel,
  forwardTab,
  liftIn,
  MAX_TAB_ENTRIES,
  makeEntry,
  makeTab,
  navigateTab,
  openPanelIn,
  openPlaceIn,
  reorderIn,
  setTreeIn,
  type HistoryIds,
} from './panelHistory';
import type { ChatPanel, PanelPlace } from './panelTypes';

function counter(): HistoryIds {
  let tab = 0;
  let entry = 0;
  let time = 1000;
  return {
    tab: () => `p-${++tab}`,
    entry: () => `e-${++entry}`,
    now: () => ++time,
  };
}

const file = (path: string, line?: number): PanelPlace =>
  line === undefined ? { kind: 'file', path } : { kind: 'file', path, line };
const web = (url: string, origin: 'person' | 'agent' | 'link' = 'person'): PanelPlace => ({
  kind: 'web',
  url,
  origin,
});

describe('navigateTab (3.1)', () => {
  it('drops the forward entries, appends, and moves there', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/a'), 'a'));
    tab = navigateTab(tab, file('/b'), 'b', ids);
    tab = navigateTab(tab, file('/c'), 'c', ids);
    tab = backTab(backTab(tab));
    tab = navigateTab(tab, file('/d'), 'd', ids);
    expect(tab.entries.map((entry) => entry.title)).toEqual(['a', 'd']);
    expect(tab.index).toBe(1);
  });

  it('raises openedAt for the place already shown and adds nothing', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/a', 3), 'a'));
    const first = currentEntry(tab)!;
    tab = navigateTab(tab, file('/a', 9), 'a', ids);
    expect(tab.entries).toHaveLength(1);
    expect(currentEntry(tab)!.id).toBe(first.id);
    expect(currentEntry(tab)!.openedAt).toBeGreaterThan(first.openedAt);
    expect(currentEntry(tab)!.place).toEqual(file('/a', 9));
  });

  it('replaces a start entry, so a fresh tab has no Back', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, { kind: 'start' }, 'New tab'));
    tab = navigateTab(tab, file('/a'), 'a', ids);
    expect(tab.entries).toHaveLength(1);
    expect(tab.index).toBe(0);
  });

  it('keeps one entry for an artifact, coming or going (3.6)', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/a'), 'a'));
    tab = navigateTab(tab, { kind: 'artifact', key: 'fig:x' }, 'Figure', ids);
    expect(tab.entries).toHaveLength(1);
    tab = navigateTab(tab, file('/b'), 'b', ids);
    expect(tab.entries.map((entry) => entry.title)).toEqual(['b']);
  });

  it('keeps at most 50 entries, the oldest going first', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/0'), '0'));
    for (let n = 1; n <= MAX_TAB_ENTRIES + 5; n += 1) {
      tab = navigateTab(tab, file(`/${n}`), String(n), ids);
    }
    expect(tab.entries).toHaveLength(MAX_TAB_ENTRIES);
    expect(tab.entries[0].title).toBe('6');
    expect(tab.index).toBe(MAX_TAB_ENTRIES - 1);
  });

  it('never lowers a page the person opened to a link', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, web('https://a.test/', 'person'), 'a'));
    tab = navigateTab(tab, web('https://a.test/', 'link'), 'a', ids);
    expect(currentEntry(tab)!.place).toEqual(web('https://a.test/', 'person'));
  });

  it('makes the tab the person’s when they navigate it', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/a'), 'a'), { openedBy: 'agent' });
    tab = navigateTab(tab, file('/b'), 'b', ids);
    expect(tab.openedBy).toBe('person');
  });

  it('back and forward stop at the ends', () => {
    const ids = counter();
    let tab = makeTab(ids, makeEntry(ids, file('/a'), 'a'));
    tab = navigateTab(tab, file('/b'), 'b', ids);
    expect(forwardTab(tab)).toBe(tab);
    const back = backTab(tab);
    expect(back.index).toBe(0);
    expect(backTab(back)).toBe(back);
    expect(forwardTab(back).index).toBe(1);
  });
});

describe('openPlaceIn (3.5)', () => {
  const start = (ids: HistoryIds): ChatPanel => openPanelIn(emptyPanel('chat:s'), ids, 'New tab');

  it('brings forward the tab whose current entry is the same place', () => {
    const ids = counter();
    let panel = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', {}, ids).panel;
    panel = openPlaceIn(panel, file('/b'), 'b', {}, ids).panel;
    const again = openPlaceIn(panel, file('/a', 4), 'a', {}, ids);
    expect(again.alreadyOpen).toBe(true);
    expect(again.panel.tabs).toHaveLength(2);
    expect(again.panel.activeTabId).toBe(panel.tabs[0].id);
  });

  it('fills the start tab in front, else opens a new tab at the end', () => {
    const ids = counter();
    const panel = start(ids);
    const filled = openPlaceIn(panel, file('/a'), 'a', {}, ids);
    expect(filled.tabId).toBe(panel.tabs[0].id);
    const next = openPlaceIn(filled.panel, file('/b'), 'b', {}, ids);
    expect(next.panel.tabs.map((tab) => tab.id)).toEqual([panel.tabs[0].id, next.tabId]);
  });

  it('opens behind the tab in front when asked, and opens the panel', () => {
    const ids = counter();
    const first = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', {}, ids).panel;
    const closed = { ...first, open: false };
    const behind = openPlaceIn(closed, file('/b'), 'b', { background: true }, ids);
    expect(behind.panel.activeTabId).toBe(first.tabs[0].id);
    expect(behind.panel.open).toBe(true);
  });

  it('never fills a person’s full tab for the agent, nor matches a hidden one', () => {
    const ids = counter();
    let panel = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', {}, ids).panel;
    panel = { ...panel, tabs: [{ ...panel.tabs[0], hidden: true }] };
    const agent = openPlaceIn(panel, file('/a'), 'a', { by: 'agent', into: panel.tabs[0].id }, ids);
    expect(agent.alreadyOpen).toBe(false);
    expect(agent.panel.tabs).toHaveLength(2);
    expect(agent.panel.tabs[1].openedBy).toBe('agent');
  });

  it('fills an agent tab named by into', () => {
    const ids = counter();
    const first = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', { by: 'agent' }, ids);
    const next = openPlaceIn(first.panel, file('/b'), 'b', { by: 'agent', into: first.tabId }, ids);
    expect(next.tabId).toBe(first.tabId);
    expect(next.panel.tabs).toHaveLength(1);
    expect(next.panel.tabs[0].entries).toHaveLength(2);
  });

  it('lets the agent fill the empty start tab in front, and leaves it alone with newTab', () => {
    // Step 2 has no location field, so nobody types in a start tab yet. Once one does, the
    // caller (the model's open, step 3) passes newTab while the person is typing there.
    const ids = counter();
    const panel = start(ids);
    const filled = openPlaceIn(panel, web('https://a.test/'), 'a', { by: 'agent' }, ids);
    expect(filled.tabId).toBe(panel.tabs[0].id);
    expect(filled.panel.tabs[0].openedBy).toBe('agent');
    const beside = openPlaceIn(
      panel,
      web('https://a.test/'),
      'a',
      { by: 'agent', newTab: true },
      ids
    );
    expect(beside.panel.tabs).toHaveLength(2);
    expect(currentEntry(beside.panel.tabs[0])?.place.kind).toBe('start');
  });

  it('opens a tab hidden when asked', () => {
    const ids = counter();
    const opened = openPlaceIn(
      emptyPanel('chat:s'),
      web('https://a.test/'),
      'a',
      { hidden: true },
      ids
    );
    expect(opened.panel.tabs[0].hidden).toBe(true);
  });
});

describe('tabs', () => {
  it('closing picks the tab at the closed one’s place, and the last closes the panel (3.7)', () => {
    const ids = counter();
    let panel = emptyPanel('chat:s');
    for (const path of ['/a', '/b', '/c']) {
      panel = openPlaceIn(panel, file(path), path, { newTab: true }, ids).panel;
    }
    const [a, b, c] = panel.tabs.map((tab) => tab.id);
    panel = { ...panel, activeTabId: b };
    panel = closeTabIn(panel, b);
    expect(panel.activeTabId).toBe(c);
    panel = closeTabIn(panel, c);
    expect(panel.activeTabId).toBe(a);
    panel = closeTabIn(panel, a);
    expect(panel.open).toBe(false);
    expect(panel.activeTabId).toBeNull();
  });

  it('reorders by moving the dragged tab to the target’s place', () => {
    const ids = counter();
    let panel = emptyPanel('chat:s');
    for (const path of ['/a', '/b', '/c']) {
      panel = openPlaceIn(panel, file(path), path, { newTab: true }, ids).panel;
    }
    const [a, b, c] = panel.tabs.map((tab) => tab.id);
    expect(reorderIn(panel, c, a).tabs.map((tab) => tab.id)).toEqual([c, a, b]);
    expect(reorderIn(panel, a, a)).toBe(panel);
  });

  it('opening an empty panel adds one start tab', () => {
    const ids = counter();
    const panel = openPanelIn(emptyPanel('chat:s'), ids, 'New tab');
    expect(panel.open).toBe(true);
    expect(currentEntry(panel.tabs[0])!.place).toEqual({ kind: 'start' });
  });

  it('a tree keeps its width in range and at most 200 folders', () => {
    const ids = counter();
    const panel = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', {}, ids).panel;
    const tabId = panel.tabs[0].id;
    const folders = Array.from({ length: 250 }, (_, n) => `/f${n}`);
    const tree = setTreeIn(panel, tabId, { width: 900, expanded: folders }).tabs[0].tree;
    expect(tree.width).toBe(420);
    expect(tree.expanded).toHaveLength(200);
    expect(tree.expanded[199]).toBe('/f249');
  });
});

describe('liftIn (3.4)', () => {
  it('moves the entry the first click opened to a new tab beside, and restores the tab', () => {
    const ids = counter();
    const panel = openPlaceIn(emptyPanel('chat:s'), file('/a'), 'a', {}, ids).panel;
    const before = panel.tabs[0];
    const navigated = { ...panel, tabs: [navigateTab(before, file('/b'), 'b', ids)] };
    const lifted = liftIn(navigated, before.id, before, ids);
    expect(lifted.tabs).toHaveLength(2);
    expect(lifted.tabs[0]).toBe(before);
    expect(currentEntry(lifted.tabs[1])!.id).toBe(currentEntry(navigated.tabs[0])!.id);
    expect(lifted.activeTabId).toBe(lifted.tabs[1].id);
  });
});

describe('clampSpot', () => {
  it('keeps lines and pages from 1 and zoom from 25% to 400%', () => {
    expect(clampSpot({ line: 0, page: -2, zoom: 10 })).toEqual({ line: 1, page: 1, zoom: 4 });
    expect(clampSpot({ zoom: 0 })).toEqual({ zoom: 'fit' });
    expect(clampSpot({ zoom: 0.1, sheet: 'Data' })).toEqual({ zoom: 0.25, sheet: 'Data' });
  });
});
