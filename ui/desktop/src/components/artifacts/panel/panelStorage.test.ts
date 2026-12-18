import { describe, expect, it } from 'vitest';
import { DEFAULT_TREE } from './panelHistory';
import {
  addressToSave,
  highestIds,
  PANEL_STORAGE_KEY,
  PANEL_STORAGE_LIMITS,
  parsePanels,
  serializePanels,
  writePanels,
  type ChatToSave,
} from './panelStorage';
import type { ChatPanel, EntryView, PanelEntry, PanelPlace, PanelTab } from './panelTypes';

let nextEntry = 0;
function entry(place: PanelPlace, title = 'x'): PanelEntry {
  nextEntry += 1;
  return { id: `e-${nextEntry}`, place, title, openedAt: nextEntry };
}

function tab(id: string, entries: PanelEntry[], extra: Partial<PanelTab> = {}): PanelTab {
  return {
    id,
    entries,
    index: entries.length - 1,
    tree: DEFAULT_TREE,
    openedBy: 'person',
    hidden: false,
    ...extra,
  };
}

function chat(session: string, tabs: PanelTab[], extra: Partial<ChatPanel> = {}): ChatPanel {
  return {
    key: `chat:${session}`,
    open: true,
    tabs,
    activeTabId: tabs[0]?.id ?? null,
    width: 540,
    stackRatio: null,
    folded: false,
    revision: 3,
    ...extra,
  };
}

const noViews = () => undefined;

describe('round trip', () => {
  it('brings back places, order, the active tab, width, view state and the hidden mark', () => {
    const a = entry({ kind: 'file', path: '/w/a.R', line: 12 }, 'a.R');
    const b = entry({ kind: 'web', url: 'https://example.test/page', origin: 'person' }, 'Page');
    const c = entry({ kind: 'artifact', key: 'fig:abc' }, 'Figure');
    const panel = chat(
      's1',
      [
        tab('p-4', [a, b], { index: 0, hidden: true, tree: { ...DEFAULT_TREE, root: '/w' } }),
        tab('p-7', [c]),
      ],
      { activeTabId: 'p-7', folded: true, stackRatio: 0.4 }
    );
    const views = new Map<string, EntryView>([
      [a.id, { mode: 'raw', scroll: { top: 1200, left: 0 } }],
    ]);
    const text = serializePanels([{ panel, created: '2026-12-14T09:00:00Z', used: 5 }], (id) =>
      views.get(id)
    );
    const [restored] = parsePanels(text);
    expect(restored.created).toBe('2026-12-14T09:00:00Z');
    expect(restored.panel.key).toBe('chat:s1');
    expect(restored.panel.activeTabId).toBe('p-7');
    expect(restored.panel.width).toBe(540);
    expect(restored.panel.folded).toBe(true);
    expect(restored.panel.stackRatio).toBe(0.4);
    expect(restored.panel.tabs.map((item) => item.id)).toEqual(['p-4', 'p-7']);
    expect(restored.panel.tabs[0].hidden).toBe(true);
    expect(restored.panel.tabs[0].index).toBe(0);
    expect(restored.panel.tabs[0].tree.root).toBe('/w');
    expect(restored.panel.tabs[0].entries.map((item) => item.place)).toEqual([a.place, b.place]);
    expect(restored.views.get(a.id)).toEqual({ mode: 'raw', scroll: { top: 1200, left: 0 } });
    // Titles are never written; they are rebuilt from the path and the host.
    expect(text).not.toContain('"title"');
    expect(restored.panel.tabs[0].entries[0].title).toBe('a.R');
    expect(restored.panel.tabs[0].entries[1].title).toBe('example.test');
  });

  it('makes every restored tab the person’s', () => {
    const panel = chat('s', [
      tab('p-1', [entry({ kind: 'file', path: '/a' })], { openedBy: 'agent' }),
    ]);
    const [restored] = parsePanels(serializePanels([{ panel, used: 1 }], noViews));
    expect(restored.panel.tabs[0].openedBy).toBe('person');
  });

  it('writes no start page, no agent page, no tab: or view: record', () => {
    const panel = chat('s', [
      tab('p-1', [entry({ kind: 'start' })]),
      tab('p-2', [
        entry({ kind: 'web', url: 'https://a.test/', origin: 'agent', viewId: 'agent-view-9' }),
      ]),
      tab('p-3', [entry({ kind: 'file', path: '/a', mentionedOnly: true })]),
    ]);
    const others: ChatToSave[] = [
      { panel: { ...panel, key: 'tab:t1' }, used: 9 },
      { panel: { ...panel, key: 'view:skills' }, used: 9 },
    ];
    const text = serializePanels([{ panel, used: 1 }, ...others], noViews);
    const restored = parsePanels(text);
    expect(restored).toHaveLength(1);
    expect(restored[0].panel.tabs.map((item) => item.id)).toEqual(['p-3']);
    expect(text).not.toContain('mentionedOnly');
    expect(text).not.toContain('agent-view-9');
  });
});

describe('addresses', () => {
  it('drops the query, the fragment and user:password@', () => {
    expect(addressToSave('https://user:pw@a.test/path?token=secret#frag')).toBe(
      'https://a.test/path'
    );
    expect(addressToSave('javascript:alert(1)')).toBeNull();
    const panel = chat('s', [
      tab('p-1', [
        entry({ kind: 'web', url: 'http://127.0.0.1:4000/apps/x/?access=abc#t', origin: 'link' }),
      ]),
    ]);
    const text = serializePanels([{ panel, used: 1 }], noViews);
    expect(text).not.toContain('access');
    expect(text).not.toContain('#t');
    expect(parsePanels(text)[0].panel.tabs[0].entries[0].place).toEqual({
      kind: 'web',
      url: 'http://127.0.0.1:4000/apps/x/',
      origin: 'link',
    });
  });

  it('saves the page’s current address when the page host knows it', () => {
    const page = entry({ kind: 'web', url: 'https://a.test/', origin: 'person' });
    const panel = chat('s', [tab('p-1', [page])]);
    const text = serializePanels([{ panel, used: 1 }], noViews, () => 'https://a.test/b?q=1');
    expect(parsePanels(text)[0].panel.tabs[0].entries[0].place).toMatchObject({
      url: 'https://a.test/b',
    });
  });
});

describe('limits', () => {
  it('keeps the 20 chats used last', () => {
    const chats = Array.from({ length: 25 }, (_, n) => ({
      panel: chat(`s${n}`, [tab(`p-${n + 1}`, [entry({ kind: 'file', path: `/f${n}` })])]),
      used: n,
    }));
    const restored = parsePanels(serializePanels(chats, noViews));
    expect(restored).toHaveLength(PANEL_STORAGE_LIMITS.chats);
    expect(restored.map((item) => item.panel.key)).not.toContain('chat:s0');
    expect(restored[0].panel.key).toBe('chat:s24');
  });

  it('keeps 24 tabs a chat, the active one always among them', () => {
    const tabs = Array.from({ length: 30 }, (_, n) =>
      tab(`p-${n + 1}`, [entry({ kind: 'file', path: `/f${n}` })])
    );
    const panel = chat('s', tabs, { activeTabId: 'p-30' });
    const [restored] = parsePanels(serializePanels([{ panel, used: 1 }], noViews));
    expect(restored.panel.tabs).toHaveLength(24);
    expect(restored.panel.activeTabId).toBe('p-30');
  });

  it('keeps 20 entries a tab, centred on the index', () => {
    const entries = Array.from({ length: 40 }, (_, n) => entry({ kind: 'file', path: `/f${n}` }));
    const panel = chat('s', [tab('p-1', entries, { index: 30 })]);
    const [restored] = parsePanels(serializePanels([{ panel, used: 1 }], noViews));
    const kept = restored.panel.tabs[0];
    expect(kept.entries).toHaveLength(20);
    expect(kept.entries[kept.index].place).toEqual({ kind: 'file', path: '/f30' });
    expect(kept.entries[0].place).toEqual({ kind: 'file', path: '/f20' });
  });

  it('drops an entry whose path is longer than 4,096 characters', () => {
    const long = `/${'a'.repeat(4100)}`;
    const panel = chat('s', [
      tab('p-1', [entry({ kind: 'file', path: long }), entry({ kind: 'file', path: '/ok' })]),
    ]);
    const [restored] = parsePanels(serializePanels([{ panel, used: 1 }], noViews));
    expect(restored.panel.tabs[0].entries.map((item) => item.place)).toEqual([
      { kind: 'file', path: '/ok' },
    ]);
  });

  it('keeps 200 expanded folders', () => {
    const expanded = Array.from({ length: 260 }, (_, n) => `/f${n}`);
    const panel = chat('s', [
      tab('p-1', [entry({ kind: 'file', path: '/a' })], { tree: { ...DEFAULT_TREE, expanded } }),
    ]);
    const [restored] = parsePanels(serializePanels([{ panel, used: 1 }], noViews));
    expect(restored.panel.tabs[0].tree.expanded).toHaveLength(200);
  });

  it('drops the oldest chats until the value fits in 512 KB', () => {
    const chats = Array.from({ length: 20 }, (_, n) => ({
      panel: chat(
        `s${n}`,
        Array.from({ length: 24 }, (_, t) =>
          tab(
            `p-${n * 100 + t + 1}`,
            Array.from({ length: 20 }, (_, e) =>
              entry({ kind: 'file', path: `/${'x'.repeat(200)}/${n}/${t}/${e}` })
            )
          )
        )
      ),
      used: n,
    }));
    const text = serializePanels(chats, noViews);
    expect(text.length).toBeLessThanOrEqual(PANEL_STORAGE_LIMITS.totalChars);
    const restored = parsePanels(text);
    expect(restored.length).toBeGreaterThan(0);
    expect(restored.length).toBeLessThan(20);
    expect(restored[0].panel.key).toBe('chat:s19');
  });

  it('a write that throws halves the chats once, then gives up quietly', () => {
    const chats = Array.from({ length: 8 }, (_, n) => ({
      panel: chat(`s${n}`, [tab(`p-${n + 1}`, [entry({ kind: 'file', path: `/f${n}` })])]),
      used: n,
    }));
    const writes: string[] = [];
    const halving = {
      setItem: (_key: string, value: string) => {
        writes.push(value);
        if (writes.length === 1) throw new Error('quota');
      },
    };
    expect(writePanels(halving, chats, noViews)).toBe(true);
    expect(parsePanels(writes[1])).toHaveLength(4);
    let calls = 0;
    const full = {
      setItem: () => {
        calls += 1;
        throw new Error('quota');
      },
    };
    expect(writePanels(full, chats, noViews)).toBe(false);
    expect(calls).toBe(2);
  });
});

describe('reading', () => {
  it('drops anything of the wrong type, range or kind, field by field', () => {
    const text = JSON.stringify({
      v: 1,
      chats: [
        'nonsense',
        { session: 7 },
        {
          session: 'ok',
          used: 'yesterday',
          open: true,
          width: 'wide',
          ratio: 9,
          folded: 'yes',
          active: 'p-99',
          tabs: [
            {
              id: 'tab-1',
              index: 0,
              entries: [{ id: 'e-1', place: { kind: 'file', path: '/a' } }],
            },
            {
              id: 'p-2',
              index: 40,
              hidden: 'true',
              tree: { open: 'no', width: 9999, expanded: [1, '/x', '/x'] },
              entries: [
                { id: 'e-2', place: { kind: 'file', path: '/b', line: -1 } },
                { id: 'e-3', place: { kind: 'web', url: 'https://a.test/', origin: 'agent' } },
                { id: 'e-4', place: { kind: 'html', html: '<script>' } },
                { id: 'bad', place: { kind: 'file', path: '/c' } },
                {
                  id: 'e-5',
                  place: { kind: 'web', url: 'https://b.test/?t=1', origin: 'link' },
                  view: { zoom: 99, page: 0, mode: 'odd', sheet: 'S' },
                },
              ],
            },
          ],
        },
      ],
    });
    const [restored] = parsePanels(text);
    expect(restored.used).toBe(0);
    const panel = restored.panel;
    expect(panel.width).toBeNull();
    expect(panel.stackRatio).toBeNull();
    expect(panel.folded).toBe(false);
    expect(panel.tabs.map((item) => item.id)).toEqual(['p-2']);
    expect(panel.activeTabId).toBe('p-2');
    const kept = panel.tabs[0];
    expect(kept.hidden).toBe(false);
    expect(kept.tree.open).toBeNull();
    expect(kept.tree.width).toBe(420);
    expect(kept.tree.expanded).toEqual(['/x']);
    expect(kept.entries.map((item) => item.place)).toEqual([
      { kind: 'file', path: '/b' },
      { kind: 'web', url: 'https://b.test/', origin: 'link' },
    ]);
    expect(kept.index).toBe(0);
    expect(restored.views.get('e-5')).toEqual({ sheet: 'S' });
  });

  it('ignores an unknown version, broken JSON and a chat with no valid tab kept closed', () => {
    expect(parsePanels(JSON.stringify({ v: 2, chats: [] }))).toEqual([]);
    expect(parsePanels('{not json')).toEqual([]);
    expect(parsePanels(null)).toEqual([]);
    const [empty] = parsePanels(
      JSON.stringify({ v: 1, chats: [{ session: 's', open: true, tabs: [] }] })
    );
    expect(empty.panel.open).toBe(false);
    expect(empty.panel.tabs).toEqual([]);
  });

  it('drops a tab or an entry whose id was already used', () => {
    const text = JSON.stringify({
      v: 1,
      chats: [
        {
          session: 'a',
          tabs: [{ id: 'p-1', entries: [{ id: 'e-1', place: { kind: 'file', path: '/a' } }] }],
        },
        {
          session: 'b',
          tabs: [{ id: 'p-1', entries: [{ id: 'e-2', place: { kind: 'file', path: '/b' } }] }],
        },
        {
          session: 'c',
          tabs: [{ id: 'p-3', entries: [{ id: 'e-1', place: { kind: 'file', path: '/c' } }] }],
        },
      ],
    });
    const restored = parsePanels(text);
    expect(restored.map((item) => item.panel.tabs.length)).toEqual([1, 0, 0]);
  });

  it('reports the highest ids restored, so new ones continue above them', () => {
    const text = JSON.stringify({
      v: 1,
      chats: [
        {
          session: 'a',
          tabs: [{ id: 'p-12', entries: [{ id: 'e-40', place: { kind: 'file', path: '/a' } }] }],
        },
      ],
    });
    expect(highestIds(parsePanels(text))).toEqual({ tab: 12, entry: 40 });
  });

  it('uses its own key', () => {
    expect(PANEL_STORAGE_KEY).toBe('biorouter:panel:v1');
  });
});
