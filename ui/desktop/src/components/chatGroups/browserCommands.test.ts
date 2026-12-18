import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_NO_DESKTOP, isSessionOnScreen, runBrowserCommand } from './browserCommands';
import {
  BROWSER_CHAT_NOT_ON_SCREEN,
  applyWorkspaceCommand,
  hasPendingWorkspaceCommands,
  resetWorkspaceCommandRegistry,
  type WorkspaceCommand,
} from './workspaceCommandRegistry';
import type { ChatGroupsState } from './chatGroupsTypes';

/**
 * BB-10 and BB-15 in the renderer: a browser frame runs only for a chat on screen in this
 * window, is forwarded to main as it came, and is never queued for later.
 */

const frame = (extra: Partial<WorkspaceCommand> & { provider?: unknown } = {}): WorkspaceCommand =>
  ({
    type: 'workspace',
    cmd: 'browser',
    session_id: 'chat-a',
    request_id: 'wsreq-7',
    op: 'click',
    args: { ref: '@e3' },
    grant: 'observe',
    tier: 'private',
    provider: 'versa_azure',
    deadline_ms: 30_000,
    ...extra,
  }) as WorkspaceCommand;

const state = (active: string, background: string): Pick<ChatGroupsState, 'layout' | 'groups'> =>
  ({
    layout: { kind: 'leaf', groupId: 'g1' },
    groups: {
      g1: {
        groupId: 'g1',
        activeTabId: 't1',
        tabs: [
          { tabId: 't1', sessionId: active, title: 'A' },
          { tabId: 't2', sessionId: background, title: 'B' },
        ],
      },
    },
  }) as unknown as Pick<ChatGroupsState, 'layout' | 'groups'>;

const run = vi.fn();
const cancel = vi.fn();

beforeEach(() => {
  run
    .mockReset()
    .mockResolvedValue({ ok: true, detail: 'clicked [button] "Go"', data: { tab: 't1' } });
  cancel.mockReset().mockResolvedValue(true);
  (window as unknown as { electron: unknown }).electron = { browserAgent: { run, cancel } };
});
afterEach(() => {
  resetWorkspaceCommandRegistry();
  delete (window as unknown as { electron?: unknown }).electron;
});

describe('runBrowserCommand', () => {
  it('forwards an operation as the daemon sent it, with what only the window knows', async () => {
    const result = await runBrowserCommand(
      frame({ download_dir: '/w/downloads', args: { ref: '@e3', tab: 'p-4' } }),
      () => true,
      { front: () => 'p-2' }
    );
    expect(run).toHaveBeenCalledWith({
      requestId: 'wsreq-7',
      sessionId: 'chat-a',
      op: 'click',
      args: { ref: '@e3', tab: 'p-4' },
      grant: 'observe',
      tier: 'private',
      deadlineMs: 30_000,
      downloadDir: '/w/downloads',
      tab: 'p-4',
      front: 'p-2',
      onScreen: true,
      provider: 'versa_azure',
    });
    expect(result).toEqual({ ok: true, detail: 'clicked [button] "Go"', data: { tab: 't1' } });
  });

  it.each([
    ['private', 'versa_azure'],
    ['public', 'claude_code'],
  ])('passes the frame tier %s and provider %s to main unchanged', async (tier, provider) => {
    await runBrowserCommand(frame({ tier, provider } as Partial<WorkspaceCommand>), () => true);
    expect(run.mock.calls[0][0]).toMatchObject({ tier, provider });
  });

  it('lets a look at a chat that is open but not on screen reach main, which decides', async () => {
    await runBrowserCommand(frame({ op: 'snapshot', args: {} }), () => false);
    expect(run).toHaveBeenCalledOnce();
    expect(run.mock.calls[0][0]).toMatchObject({ op: 'snapshot', onScreen: false, front: null });
    expect(run.mock.calls[0][0]).not.toHaveProperty('tab');
  });

  it('never invents a tab: a name that is not a panel id is left out', async () => {
    await runBrowserCommand(frame({ args: { tab: 't2' } }), () => true, { front: () => 'tab 1' });
    expect(run.mock.calls[0][0]).not.toHaveProperty('tab');
    expect(run.mock.calls[0][0].front).toBeNull();
  });

  it('refuses a frame with no provider rather than guessing one', async () => {
    const result = await runBrowserCommand(frame({ provider: undefined }), () => true);
    expect(result.ok).toBe(false);
    expect(run).not.toHaveBeenCalled();
  });

  it('reads a missing tier as public, and refuses a frame with no grant or a bad op', async () => {
    await runBrowserCommand(frame({ tier: undefined }), () => true);
    expect(run.mock.calls[0][0].tier).toBe('public');
    expect((await runBrowserCommand(frame({ grant: undefined }), () => true)).ok).toBe(false);
    expect((await runBrowserCommand(frame({ op: 'eval' }), () => true)).ok).toBe(false);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it('makes the copy main asks for and runs the operation once more', async () => {
    const copy = vi.fn().mockResolvedValue(true);
    (window as unknown as { electron: unknown }).electron = {
      browserAgent: { run, cancel },
      panelAgent: { copy },
    };
    run
      .mockResolvedValueOnce({
        ok: false,
        detail: 'p-3 is not a web page or application here.',
        data: { error_kind: 'needs_copy', tab: 'p-3' },
      })
      .mockResolvedValueOnce({ ok: true, detail: 'took a snapshot (in a copy)', data: {} });
    const doc = { revision: 'r1', html: '<p>figure</p>', width: 540, height: 800 };
    const copyDoc = vi.fn().mockResolvedValue(doc);
    const result = await runBrowserCommand(
      frame({ op: 'snapshot', args: { tab: 'p-3' } }),
      () => true,
      { front: () => 'p-3', copyDoc }
    );
    expect(copyDoc).toHaveBeenCalledWith('chat-a', 'p-3');
    expect(copy).toHaveBeenCalledWith({ sessionId: 'chat-a', tab: 'p-3', doc });
    expect(run).toHaveBeenCalledTimes(2);
    expect(run.mock.calls[1][0]).toMatchObject({ tab: 'p-3' });
    expect(result.ok).toBe(true);
  });

  it('works on the figure in front through its copy when the call names no tab', async () => {
    const copy = vi.fn().mockResolvedValue(true);
    (window as unknown as { electron: unknown }).electron = {
      browserAgent: { run, cancel },
      panelAgent: { copy },
    };
    run
      .mockResolvedValueOnce({
        ok: false,
        detail: 'p-3 is not a web page or application here.',
        data: { error_kind: 'needs_copy', tab: 'p-3' },
      })
      .mockResolvedValueOnce({ ok: true, detail: 'took a snapshot (in a copy)', data: {} });
    const doc = { revision: 'r1', html: '<p>figure</p>', width: 540, height: 800 };
    await runBrowserCommand(frame({ op: 'snapshot', args: {} }), () => true, {
      front: () => 'p-3',
      copyDoc: async () => doc,
    });
    expect(run.mock.calls[0][0]).not.toHaveProperty('tab');
    expect(run.mock.calls[1][0]).toMatchObject({ tab: 'p-3', front: 'p-3' });
  });

  it('goes to the agent’s own tabs when the tab in front has nothing to copy', async () => {
    run
      .mockResolvedValueOnce({
        ok: false,
        detail: 'p-5 is not a web page or application here.',
        data: { error_kind: 'needs_copy', tab: 'p-5' },
      })
      .mockResolvedValueOnce({ ok: true, detail: 'took a snapshot', data: {} });
    const result = await runBrowserCommand(frame({ op: 'snapshot', args: {} }), () => true, {
      front: () => 'p-5',
      copyDoc: async () => null,
    });
    expect(run.mock.calls[1][0]).toMatchObject({ front: null });
    expect(run.mock.calls[1][0]).not.toHaveProperty('tab');
    expect(result.ok).toBe(true);
  });

  it('gives main’s answer when the tab has no document to copy', async () => {
    run.mockResolvedValueOnce({
      ok: false,
      detail: 'p-3 is not a web page or application here.',
      data: { error_kind: 'needs_copy', tab: 'p-3' },
    });
    const result = await runBrowserCommand(frame({ args: { tab: 'p-3' } }), () => true, {
      front: () => null,
      copyDoc: async () => null,
    });
    expect(result).toMatchObject({
      ok: false,
      detail: 'p-3 is not a web page or application here.',
    });
    expect(run).toHaveBeenCalledOnce();
  });

  it('says so in a web browser, where there is no desktop to host the page', async () => {
    (window as unknown as { electron: unknown }).electron = {};
    const result = await runBrowserCommand(frame(), () => true);
    expect(result.detail).toBe(BROWSER_NO_DESKTOP);
  });

  it('abandons the operation a cancel frame names', async () => {
    await runBrowserCommand(
      {
        type: 'workspace',
        cmd: 'browser_cancel',
        session_id: 'chat-a',
        cancel_request_id: 'wsreq-7',
      },
      () => true
    );
    expect(cancel).toHaveBeenCalledWith('wsreq-7');
  });
});

describe('isSessionOnScreen', () => {
  it('is the active tab of a visible group, not a tab behind it', () => {
    expect(isSessionOnScreen(state('chat-a', 'chat-b'), 'chat-a')).toBe(true);
    expect(isSessionOnScreen(state('chat-a', 'chat-b'), 'chat-b')).toBe(false);
    expect(isSessionOnScreen(state('chat-a', 'chat-b'), 'chat-c')).toBe(false);
  });
});

describe('applyWorkspaceCommand', () => {
  it('never queues a browser operation while no chat surface is mounted', () => {
    const result = applyWorkspaceCommand(frame());
    expect(result).toMatchObject({ ok: false, detail: BROWSER_CHAT_NOT_ON_SCREEN });
    expect(hasPendingWorkspaceCommands()).toBe(false);
  });
});
