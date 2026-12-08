/**
 * The window's report (agent-settings S4): it never carries a sensitive, person-only, held or
 * chat-scoped value, it carries the person's proof, and its client id never reaches storage.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const putClientState = vi.fn();
vi.mock('../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../api')>()),
  putClientState: (...args: unknown[]) => putClientState(...args),
}));

import { setFontSize } from '../hooks/useFontSize';
import { SETTINGS_REGISTRY, WINDOW_SETTINGS, type SettingId } from './registry.generated';
import {
  buildClientState,
  clientId,
  noteWindowSnapshotDue,
  reportWindowAnswers,
  resetClientStateForTests,
  startWindowSnapshots,
} from './clientState';

const main = {
  getUserActionKey: async () => 'user-action-key',
  getMenuBarIconState: async () => true,
  getDockIconState: async () => true,
  getWakelockState: async () => false,
  getSpellcheckState: async () => true,
  dictationAnywhereGet: async () => ({ enabled: false, shortcut: null, disclosureShown: false }),
  dictationFnGet: async () => ({
    settings: { enabled: true, otherApps: false, combination: 'automatic', modifier: 'option' },
  }),
  dictationInsertGet: async () => ({ supported: true, enabled: true, allowed: true }),
  getSettings: async () => ({
    externalBiorouterd: { enabled: true, url: 'http://example.invalid', secret: 'shh' },
  }),
};

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  resetClientStateForTests();
  putClientState.mockReset();
  putClientState.mockResolvedValue({ data: undefined, error: undefined });
  vi.stubGlobal('electron', main);
});

afterEach(() => vi.unstubAllGlobals());

describe('the snapshot', () => {
  it('omits every sensitive, person-only, held and chat-scoped entry', async () => {
    const state = await buildClientState();
    const reported = Object.keys(state.snapshot ?? {});
    expect(reported.length).toBeGreaterThan(10);
    for (const id of reported) {
      const spec = WINDOW_SETTINGS[id as keyof typeof WINDOW_SETTINGS];
      expect(spec, id).toBeDefined();
      expect(spec.reportable, id).toBe(true);
      expect(spec.refuse, id).toBeUndefined();
      expect(spec.scope, id).not.toBe('chat');
    }
    for (const id of [
      'general.external_server',
      'general.external_server_url',
      'general.external_server_secret',
      'general.external_server_user_action',
      'display.tool_call_details',
      'this_chat.effort',
    ]) {
      expect(reported, id).not.toContain(id);
    }
    // Main's values ride along on the desktop.
    expect(state.snapshot).toMatchObject({
      'general.menu_bar_icon': true,
      'dictation.key': 'automatic',
    });
    expect(JSON.stringify(state)).not.toContain('shh');
  });

  it('names only registry ids', async () => {
    const state = await buildClientState();
    for (const id of Object.keys(state.snapshot ?? {})) {
      expect(SETTINGS_REGISTRY[id as SettingId], id).toBeDefined();
    }
  });
});

describe('the report', () => {
  it('carries the answers, the snapshot and the proof', async () => {
    await reportWindowAnswers({
      applied: [{ changeId: 'c1', before: 'light', after: 'dark' }],
      skipped: [{ changeId: 'c2', reason: 'chat_not_open' }],
    });
    expect(putClientState).toHaveBeenCalledTimes(1);
    const [options] = putClientState.mock.calls[0] as [
      {
        body: { clientId: string; surface: string; applied: unknown[] };
        headers: Record<string, string>;
      },
    ];
    expect(options.headers).toEqual({ 'X-User-Action': 'user-action-key' });
    expect(options.body.clientId).toBe(clientId());
    expect(options.body.surface).toBe('desktop');
    expect(options.body.applied).toEqual([{ changeId: 'c1', before: 'light', after: 'dark' }]);
  });

  it('sends a snapshot at most every twenty seconds from the poll heartbeat', async () => {
    noteWindowSnapshotDue();
    noteWindowSnapshotDue();
    await vi.waitFor(() => expect(putClientState).toHaveBeenCalledTimes(1));
  });

  it("reports the snapshot right after this window's own change, not at the next heartbeat", async () => {
    const stop = startWindowSnapshots();
    try {
      await vi.waitFor(() => expect(putClientState).toHaveBeenCalledTimes(1));
      // The person picks large text here: no storage event fires in the window that wrote.
      setFontSize('large');
      await vi.waitFor(() => expect(putClientState).toHaveBeenCalledTimes(2));
      const [options] = putClientState.mock.calls[1] as [
        { body: { snapshot: Record<string, unknown> } },
      ];
      expect(options.body.snapshot['appearance.text_size']).toBe('large');
    } finally {
      stop();
    }
  });

  it('never writes the client id to storage or a cookie', async () => {
    await reportWindowAnswers({ applied: [], skipped: [] });
    const id = clientId();
    expect(id).toMatch(/^[A-Za-z0-9_-]{8,64}$/);
    const stored = [
      ...Object.keys(localStorage).map((key) => `${key}=${localStorage.getItem(key)}`),
      ...Object.keys(sessionStorage).map((key) => `${key}=${sessionStorage.getItem(key)}`),
      document.cookie,
    ].join('\n');
    expect(stored).not.toContain(id);
  });
});
