/**
 * The window side of the settings channel (agent-settings S4): the applier registry, census 14,
 * and how one window applies and answers a poll's window-owned and main-owned deltas.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SettingDelta } from '../api';
import { readSidebarChatView } from '../components/BioRouterSidebar/sidebarChatView';
import { readStoredSidebarWidth } from '../components/ui/sidebarWidth';
import { getReasoningEffort, sessionReasoningScope } from '../store/reasoningEffort';
import {
  APPLIERS,
  acceptsValue,
  applyWindowDeltas,
  readWindowSnapshot,
  resetAppliersForTests,
  type WindowAnswers,
} from './appliers';
import { SETTINGS_REGISTRY, WINDOW_SETTINGS, type SettingId } from './registry.generated';
import { SETTING_CHANGED_EVENT, type SettingChangedDetail } from './useSettingValue';
import {
  noteOpenChat,
  registerGroupApplier,
  resetWindowOwnersForTests,
  type WindowSettingValues,
} from './windowOwners';

let serial = 0;
const delta = (id: string, value: unknown, extra: Partial<SettingDelta> = {}): SettingDelta => {
  const entry = SETTINGS_REGISTRY[id as SettingId];
  const store = entry?.store;
  return {
    id,
    owner: store?.kind === 'main' ? 'main' : 'appWindow',
    group: store && 'group' in store ? store.group : undefined,
    value,
    changeId: `change-${++serial}`,
    expiresAtMs: 10_000,
    ...extra,
  };
};

const clock = { serverNowMs: 1_000, receivedAt: 0, now: () => 0 };

async function apply(deltas: SettingDelta[]) {
  const report = vi.fn<(answers: WindowAnswers) => void>();
  const answers = await applyWindowDeltas(deltas, { ...clock, report });
  return { answers, report };
}

/** A stand-in for `ThemeProvider`'s registration: holds the pair and counts its writes. */
function appearanceOwner() {
  const state: Record<string, unknown> = {
    'appearance.theme': 'system',
    'appearance.palette': 'parchment',
  };
  const writes: WindowSettingValues[] = [];
  const unregister = registerGroupApplier('appearance', {
    read: (id) => state[id],
    write: (values) => {
      writes.push(values);
      Object.assign(state, values);
    },
  });
  return { state, writes, unregister };
}

beforeEach(() => {
  localStorage.clear();
  resetAppliersForTests();
  resetWindowOwnersForTests();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('every_app_window_and_main_setting_has_an_applier (census 14)', () => {
  it('has one applier per window-owned and main-owned entry, and no other', () => {
    const windowIds = Object.entries(SETTINGS_REGISTRY)
      .filter(([, entry]) => entry.store.kind === 'app_window' || entry.store.kind === 'main')
      .map(([id]) => id)
      .sort();
    expect(Object.keys(APPLIERS).sort()).toEqual(windowIds);
    expect(Object.keys(WINDOW_SETTINGS).sort()).toEqual(windowIds);
  });

  it('refuses every held and person entry, and only those', () => {
    for (const [id, spec] of Object.entries(WINDOW_SETTINGS)) {
      const applier = APPLIERS[id as keyof typeof APPLIERS];
      expect(Boolean(applier.refusal), id).toBe(spec.refuse !== undefined);
    }
    expect(APPLIERS['general.external_server_secret'].refusal).toBeTruthy();
  });
});

describe('applyWindowDeltas', () => {
  it('applies a group with one write and answers once, with what it replaced', async () => {
    const owner = appearanceOwner();
    const announced: SettingChangedDetail[] = [];
    const listener = (event: Event) =>
      announced.push((event as CustomEvent<SettingChangedDetail>).detail);
    window.addEventListener(SETTING_CHANGED_EVENT, listener);
    const theme = delta('appearance.theme', 'dark');
    const palette = delta('appearance.palette', 'alma-mater');
    const { answers, report } = await apply([theme, palette]);
    window.removeEventListener(SETTING_CHANGED_EVENT, listener);

    expect(owner.writes).toEqual([
      { 'appearance.theme': 'dark', 'appearance.palette': 'alma-mater' },
    ]);
    expect(answers.applied).toEqual([
      { changeId: theme.changeId, before: 'system', after: 'dark' },
      { changeId: palette.changeId, before: 'parchment', after: 'alma-mater' },
    ]);
    expect(answers.skipped).toEqual([]);
    expect(report).toHaveBeenCalledTimes(1);
    expect(announced.map((detail) => detail.ids)).toEqual([
      ['appearance.theme', 'appearance.palette'],
    ]);
  });

  it('drops an unknown id, a daemon-owned id, a bad value and a wrong owner without answering', async () => {
    const owner = appearanceOwner();
    const { answers, report } = await apply([
      delta('appearance.no_such_setting', 'dark'),
      delta('approvals.max_turns', 5, { owner: 'appWindow' }),
      delta('appearance.theme', 'purple'),
      delta('appearance.theme', 'dark', { owner: 'main' }),
      delta('layout.sidebar_width', 900),
      delta('layout.sidebar_width', 300.5),
    ]);
    expect(answers).toEqual({ applied: [], skipped: [] });
    expect(report).not.toHaveBeenCalled();
    expect(owner.writes).toEqual([]);
    expect(readStoredSidebarWidth()).toBe(288);
  });

  it('drops a delta past its expiry by the daemon clock', async () => {
    const owner = appearanceOwner();
    const late = delta('appearance.theme', 'dark', { expiresAtMs: 1_500 });
    // The poll answered at 1000 by the daemon's clock; this window took 600ms to get to it.
    const answers = await applyWindowDeltas([late], {
      serverNowMs: 1_000,
      receivedAt: 0,
      now: () => 600,
      report: vi.fn(),
    });
    expect(answers.applied).toEqual([]);
    expect(owner.writes).toEqual([]);
  });

  it('ignores a change id it has answered', async () => {
    const owner = appearanceOwner();
    const theme = delta('appearance.theme', 'dark');
    await apply([theme]);
    owner.state['appearance.theme'] = 'light';
    const { answers, report } = await apply([theme]);
    expect(answers).toEqual({ applied: [], skipped: [] });
    expect(report).not.toHaveBeenCalled();
    expect(owner.state['appearance.theme']).toBe('light');
  });

  it('answers moved with the current value when it is not the value the card showed', async () => {
    const owner = appearanceOwner();
    owner.state['appearance.theme'] = 'light';
    const theme = delta('appearance.theme', 'dark', { expectedBefore: 'system' });
    const { answers } = await apply([theme]);
    expect(answers.skipped).toEqual([{ changeId: theme.changeId, reason: 'moved', now: 'light' }]);
    expect(owner.writes).toEqual([]);
  });

  it('applies when the value is the one the card showed', async () => {
    appearanceOwner();
    const theme = delta('appearance.theme', 'dark', { expectedBefore: 'system' });
    const { answers } = await apply([theme]);
    expect(answers.applied).toEqual([
      { changeId: theme.changeId, before: 'system', after: 'dark' },
    ]);
  });

  it('answers already when this window alone holds the value, so the daemon does not wait', async () => {
    const owner = appearanceOwner();
    owner.state['appearance.theme'] = 'dark';
    const theme = delta('appearance.theme', 'dark');
    const { answers, report } = await apply([theme]);
    expect(answers).toEqual({
      applied: [],
      skipped: [{ changeId: theme.changeId, reason: 'already' }],
    });
    expect(report).toHaveBeenCalledWith(answers);
    expect(owner.writes).toEqual([]);
  });

  it("answers already for a chat's effort the chat already has, where the chat is open", async () => {
    // Its own chat: the effort store is memory shared by every test in this file.
    const close = noteOpenChat('chat-already');
    const first = delta('this_chat.effort', 'deep', { sessionId: 'chat-already' });
    await apply([first]);
    const again = delta('this_chat.effort', 'deep', { sessionId: 'chat-already' });
    const { answers, report } = await apply([again]);
    close();
    expect(answers).toEqual({
      applied: [],
      skipped: [{ changeId: again.changeId, reason: 'already' }],
    });
    expect(report).toHaveBeenCalledTimes(1);
  });

  it("re-reads this window's rows for a main-owned value another window already wrote", async () => {
    // Window 1 wrote the menu bar through main; this window answers `already`, and its open
    // Settings > App switch re-reads rather than keep what it read before (preview 5, F2).
    vi.stubGlobal('electron', { getMenuBarIconState: async () => false });
    const announced: SettingChangedDetail[] = [];
    const listener = (event: Event) =>
      announced.push((event as CustomEvent<SettingChangedDetail>).detail);
    window.addEventListener(SETTING_CHANGED_EVENT, listener);
    const menuBar = delta('general.menu_bar_icon', false);
    const { answers } = await apply([menuBar]);
    window.removeEventListener(SETTING_CHANGED_EVENT, listener);
    vi.unstubAllGlobals();
    expect(answers).toEqual({
      applied: [],
      skipped: [{ changeId: menuBar.changeId, reason: 'already' }],
    });
    expect(announced.map((detail) => detail.ids)).toEqual([['general.menu_bar_icon']]);
  });

  it('announces nothing for a value this window alone already holds', async () => {
    const owner = appearanceOwner();
    owner.state['appearance.theme'] = 'dark';
    const announced: SettingChangedDetail[] = [];
    const listener = (event: Event) =>
      announced.push((event as CustomEvent<SettingChangedDetail>).detail);
    window.addEventListener(SETTING_CHANGED_EVENT, listener);
    await apply([delta('appearance.theme', 'dark')]);
    window.removeEventListener(SETTING_CHANGED_EVENT, listener);
    expect(announced).toEqual([]);
  });

  it('answers refused when the owner is not in this window', async () => {
    const theme = delta('appearance.theme', 'dark');
    const { answers } = await apply([theme]);
    expect(answers.skipped).toEqual([{ changeId: theme.changeId, reason: 'refused' }]);
  });

  it('answers unmoved when the write did not take', async () => {
    registerGroupApplier('sidebar_open', { read: () => true, write: () => undefined });
    const open = delta('layout.sidebar_open', false);
    const { answers } = await apply([open]);
    expect(answers.skipped).toEqual([{ changeId: open.changeId, reason: 'unmoved' }]);
  });

  it('applies a chat-scoped change only where that chat is open', async () => {
    const elsewhere = delta('this_chat.effort', 'deep', { sessionId: 'chat-b' });
    const here = delta('this_chat.effort', 'quick', { sessionId: 'chat-a' });
    const close = noteOpenChat('chat-a');
    const { answers } = await apply([elsewhere, here]);
    close();
    expect(answers.skipped).toEqual([{ changeId: elsewhere.changeId, reason: 'chat_not_open' }]);
    expect(answers.applied).toEqual([
      { changeId: here.changeId, before: 'normal', after: 'quick' },
    ]);
    expect(getReasoningEffort(sessionReasoningScope('chat-a'))).toBe('quick');
    expect(getReasoningEffort(sessionReasoningScope('chat-b'))).toBe('normal');
  });

  it('refuses a chat-scoped delta with no chat, and a machine one that names a chat', async () => {
    const close = noteOpenChat('chat-a');
    const { answers } = await apply([
      delta('this_chat.effort', 'deep'),
      delta('layout.sidebar_width', 300, { sessionId: 'chat-a' }),
    ]);
    close();
    expect(answers).toEqual({ applied: [], skipped: [] });
  });

  it('writes the chat list pair as one stored view', async () => {
    const { answers } = await apply([
      delta('layout.chat_list_group', 'folder'),
      delta('layout.chat_list_sort', 'name'),
    ]);
    expect(answers.applied).toHaveLength(2);
    expect(readSidebarChatView()).toEqual({ groupBy: 'folder', sortBy: 'name' });
  });

  it('writes each layout store and the stores read at use', async () => {
    // The sidebar's width is the window's own, held by the sidebar (`ui/sidebar.tsx`), which
    // writes the stored width too.
    let width = 288;
    registerGroupApplier('sidebar_width', {
      read: () => width,
      write: (values) => {
        width = values['layout.sidebar_width'] as number;
      },
    });
    const { answers } = await apply([
      delta('layout.sidebar_width', 320),
      delta('layout.home_usage_range', '7d'),
      delta('layout.summary_panel', false),
      delta('display.open_links_in', 'default'),
      delta('display.show_costs', false),
      delta('appearance.text_size', 'large'),
      delta('dictation.floating_button', false),
      delta('dictation.microphone', 'abcdefgh12345678'),
    ]);
    expect(answers.skipped).toEqual([]);
    expect(answers.applied).toHaveLength(8);
    expect(width).toBe(320);
    expect(localStorage.getItem('biorouter-home-usage-range')).toBe('7d');
    expect(localStorage.getItem('biorouter:summary-rail')).toBe('closed');
    expect(localStorage.getItem('biorouter:open-links-in')).toBe('default');
    expect(localStorage.getItem('show_pricing')).toBe('false');
    expect(localStorage.getItem('biorouter:text-size')).toBe('large');
    expect(JSON.parse(localStorage.getItem('biorouter:dictation-viewer') ?? '{}')).toMatchObject({
      showButton: false,
      deviceId: 'abcdefgh12345678',
    });
  });

  it('carries the change id to main, and a refused main write reads as unmoved', async () => {
    const setWakelock = vi.fn(async () => false);
    vi.stubGlobal('electron', { getWakelockState: async () => false, setWakelock });
    const wake = delta('general.prevent_sleep', true);
    const { answers } = await apply([wake]);
    expect(setWakelock).toHaveBeenCalledWith(true, wake.changeId);
    expect(answers.skipped).toEqual([{ changeId: wake.changeId, reason: 'unmoved' }]);
    vi.unstubAllGlobals();
  });
});

describe('acceptsValue', () => {
  it('reads each type as the daemon does', () => {
    expect(acceptsValue({ kind: 'int', min: 216, max: 360 }, 216)).toBe(true);
    expect(acceptsValue({ kind: 'int', min: 216, max: 360 }, 361)).toBe(false);
    expect(acceptsValue({ kind: 'bool' }, 'true')).toBe(false);
    expect(acceptsValue({ kind: 'shortcut' }, null)).toBe(true);
    expect(acceptsValue({ kind: 'shortcut' }, 'Command+Shift+D')).toBe(true);
    expect(acceptsValue({ kind: 'shortcut' }, 'rm -rf')).toBe(false);
    expect(
      acceptsValue({ kind: 'text', pattern: '^(default|[A-Za-z0-9+/=_-]{8,128})$' }, 'x')
    ).toBe(false);
    expect(acceptsValue(null, 'anything')).toBe(false);
  });
});

describe('readWindowSnapshot', () => {
  it('holds only reportable values, and no main value on a served page', async () => {
    appearanceOwner();
    const desktop = await readWindowSnapshot('desktop');
    for (const id of Object.keys(desktop)) {
      expect(WINDOW_SETTINGS[id as keyof typeof WINDOW_SETTINGS].reportable, id).toBe(true);
    }
    expect(desktop['appearance.theme']).toBe('system');
    expect(desktop).not.toHaveProperty('this_chat.effort');
    const served = await readWindowSnapshot('served');
    for (const id of Object.keys(served)) {
      expect(SETTINGS_REGISTRY[id as SettingId].store.kind, id).toBe('app_window');
    }
  });
});
