import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest';
import { renderHook, act } from '@testing-library/react';
import {
  buildEchoFrame,
  resetWorkspaceChannelForTests,
  sendWorkspaceEcho,
  sendWorkspaceLeft,
  useWorkspaceChannel,
  type EchoFrame,
} from './useWorkspaceChannel';
import {
  registerWorkspaceCommands,
  resetWorkspaceCommandRegistry,
} from '../components/chatGroups/workspaceCommandRegistry';
import {
  chatGroupsReducer,
  createInitialChatGroupsState,
} from '../components/chatGroups/chatGroupsReducer';
import { leafGroupIds } from '../components/chatGroups/chatGroupsTypes';

/** Comfortably past the hook's 300 ms echo debounce. */
const ECHO_DEBOUNCE_WAIT_MS = 400;

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];
  static OPEN = 1;
  static CLOSED = 3;
  readyState = FakeWebSocket.OPEN;
  sent: string[] = [];
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onopen: (() => void) | null = null;
  constructor(public url: string) {
    FakeWebSocket.instances.push(this);
    queueMicrotask(() => this.onopen?.());
  }
  send(data: string) {
    this.sent.push(data);
  }
  /**
   * ASYNCHRONOUS, because a real one is: `close()` begins the closing handshake
   * and the close event arrives on a later tick. A synchronous fake makes the
   * effect's cleanup look atomic — the old socket's `onclose` runs *inside* the
   * cleanup, before the replacement exists — and hides every ordering bug that
   * lives in the gap. The stale-socket case below is exactly such a bug.
   */
  close() {
    this.readyState = FakeWebSocket.CLOSED;
    queueMicrotask(() => this.onclose?.());
  }
}

const echo = (over: Partial<EchoFrame> = {}): EchoFrame => ({
  type: 'workspace_echo',
  window_id: 'w1',
  focused_session: 's-1',
  layout: [],
  ...over,
});
const settled = () =>
  act(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, ECHO_DEBOUNCE_WAIT_MS));
  });

describe('useWorkspaceChannel', () => {
  beforeEach(() => {
    resetWorkspaceCommandRegistry();
    resetWorkspaceChannelForTests();
    Object.assign(window, { electron: { getSecretKey: async () => 's' } });
    vi.stubGlobal('WebSocket', FakeWebSocket as unknown as typeof WebSocket);
    // getApiUrl reads window.appConfig, which the preload supplies in the real
    // app and jsdom does not. Without it the hook's first connect throws before
    // it can build a socket — a fixture gap, not a behaviour under test.
    (window as unknown as { appConfig: { get: (key: string) => unknown } }).appConfig = {
      get: () => 'http://localhost:9999',
    };
    FakeWebSocket.instances = [];
  });
  afterEach(() => vi.unstubAllGlobals());

  it('applies inbound frames through the registry and answers request_ids', async () => {
    const applied: string[] = [];
    registerWorkspaceCommands((cmd) => {
      applied.push(cmd.cmd);
      return { ok: true, detail: 'done' };
    });
    sendWorkspaceEcho(echo());
    renderHook(() => useWorkspaceChannel());
    await act(async () => {});
    const ws = FakeWebSocket.instances[0];
    act(() => {
      ws.onmessage?.({
        data: JSON.stringify({
          type: 'workspace',
          cmd: 'open_tab',
          session_id: 's1',
          request_id: 'wsreq-1',
        }),
      });
    });
    expect(applied).toEqual(['open_tab']);
    // The reply now leaves on a microtask: handlers may be async, because a
    // panel capture cannot be anything else.
    await act(async () => {});
    const reply = ws.sent.map((s) => JSON.parse(s)).find((f) => f.type === 'workspace_result');
    expect(reply).toMatchObject({ request_id: 'wsreq-1', ok: true, detail: 'done' });
  });

  it('answers the daemon even when applying the command throws', async () => {
    // Every workspace tool that carries a `request_id` parks on the matching
    // `workspace_result` (WorkspaceBridge's pending map). An exception escaping
    // the executor skips the reply, so the tool call does not fail — it HANGS,
    // to whatever timeout the daemon has, with the renderer perfectly healthy.
    // A refusal the daemon can read is strictly better than silence.
    registerWorkspaceCommands(() => {
      throw new Error('boom');
    });
    sendWorkspaceEcho(echo());
    renderHook(() => useWorkspaceChannel());
    await act(async () => {});
    const ws = FakeWebSocket.instances[0];
    act(() => {
      ws.onmessage?.({
        data: JSON.stringify({
          type: 'workspace',
          cmd: 'open_tab',
          session_id: 's1',
          request_id: 'wsreq-boom',
        }),
      });
    });
    await act(async () => {});
    const reply = ws.sent.map((s) => JSON.parse(s)).find((f) => f.type === 'workspace_result');
    expect(reply).toMatchObject({ request_id: 'wsreq-boom', ok: false });
    expect(reply.detail).toContain('boom');
  });

  it('a stale socket closing does not silence the live one', async () => {
    // The effect re-runs whenever the secret or the window id changes. Cleanup
    // closes the old socket, but the close event is asynchronous, so it lands
    // AFTER the replacement is already installed. An `onclose` that nulls the
    // shared ref unconditionally therefore clears a socket that is perfectly
    // open — and every echo after that is dropped in silence, with no reconnect,
    // because the live socket never closed.
    renderHook(() => useWorkspaceChannel());
    act(() => sendWorkspaceEcho(echo()));
    await act(async () => {});
    expect(FakeWebSocket.instances).toHaveLength(1);

    act(() => sendWorkspaceEcho(echo({ window_id: 'w2' })));
    await act(async () => {});
    expect(FakeWebSocket.instances).toHaveLength(2);
    const stale = FakeWebSocket.instances[0];
    const live = FakeWebSocket.instances[1];
    expect(stale.readyState).toBe(FakeWebSocket.CLOSED);
    expect(live.readyState).toBe(FakeWebSocket.OPEN);
    await settled();

    const before = live.sent.length;
    act(() => sendWorkspaceEcho(echo({ window_id: 'w2', focused_session: 's-2' })));
    await settled();
    expect(live.sent.length).toBe(before + 1);
    expect(JSON.parse(live.sent[live.sent.length - 1])).toMatchObject({
      type: 'workspace_echo',
      window_id: 'w2',
      focused_session: 's-2',
    });
  });

  it('opens no socket before a chat was opened here, nor without the key', async () => {
    const first = renderHook(() => useWorkspaceChannel());
    await act(async () => {});
    expect(FakeWebSocket.instances).toHaveLength(0);
    first.unmount();

    Object.assign(window, { electron: {} });
    sendWorkspaceEcho(echo());
    renderHook(() => useWorkspaceChannel());
    await act(async () => {});
    expect(FakeWebSocket.instances).toHaveLength(0);
  });

  it('stays open with another page in front: the chats are still here, none is in focus', async () => {
    const layout = [
      {
        group_id: 'g',
        active_tab: 't',
        tabs: [{ tab_id: 't', session_id: 's-1', title: 'A' }],
      },
    ];
    renderHook(() => useWorkspaceChannel());
    act(() => sendWorkspaceEcho(echo({ layout })));
    await settled();
    act(() => sendWorkspaceLeft());
    await settled();
    expect(FakeWebSocket.instances).toHaveLength(1);
    const [ws] = FakeWebSocket.instances;
    expect(ws.readyState).toBe(FakeWebSocket.OPEN);
    expect(JSON.parse(ws.sent[ws.sent.length - 1])).toEqual(
      echo({ layout, focused_session: null })
    );
  });

  it('a reply cannot be forged by what a handler puts in its data', async () => {
    registerWorkspaceCommands(() => ({
      ok: false,
      detail: 'no',
      data: { type: 'x', request_id: 'other', ok: true, detail: 'yes', tab: 'p-1' },
    }));
    sendWorkspaceEcho(echo());
    renderHook(() => useWorkspaceChannel());
    await act(async () => {});
    const ws = FakeWebSocket.instances[0];
    act(() => {
      ws.onmessage?.({
        data: JSON.stringify({ type: 'workspace', cmd: 'open_tab', request_id: 'wsreq-2' }),
      });
    });
    await act(async () => {});
    const reply = ws.sent.map((s) => JSON.parse(s)).find((f) => f.type === 'workspace_result');
    expect(reply).toEqual({
      type: 'workspace_result',
      request_id: 'wsreq-2',
      ok: false,
      detail: 'no',
      tab: 'p-1',
    });
  });

  it('buildEchoFrame reports the layout tree in LEAF order, with session bindings', () => {
    // Real state, built by the real reducer — not a hand-written literal. Two
    // reasons, both learned the hard way: `ChatTab.userSetName` is required, so
    // a `{ tabId, sessionId, title }` literal does not typecheck against
    // `ChatGroupsState`; and a fixture that agrees with `Object.keys(groups)`
    // cannot catch the one bug this function has.
    //
    // The split is deliberately LEFT. `splitLeaf` puts the new group BEFORE the
    // one it split (`chatGroupsLayout.ts` BEFORE.left === true) while the
    // `groups` record is keyed by insertion order — so after this the leaf walk
    // says [grp-new, grp-1] and `Object.keys(state.groups)` says
    // [grp-1, grp-new]. An implementation that walks `Object.values(state.groups)`
    // passes a single-group or right-split fixture and reports the two panes to
    // the daemon in the WRONG ORDER, silently. This fixture is the only thing
    // standing between that and `workspace_list`'s `gui` block.
    let state = createInitialChatGroupsState();
    state = chatGroupsReducer(state, {
      type: 'openTab',
      payload: { sessionId: 's-focused', title: 'A' },
    });
    // sessionId '' is a real, reachable state: a tab opened and not yet bound.
    state = chatGroupsReducer(state, {
      type: 'openTab',
      payload: { sessionId: '', title: 'blank' },
    });
    const moved = state.groups[state.activeGroupId].tabs[0];
    state = chatGroupsReducer(state, {
      type: 'moveTabToGroup',
      tabId: moved.tabId,
      targetGroupId: state.activeGroupId,
      zone: 'left',
    });

    const leaves = leafGroupIds(state.layout);
    // The fixture is only meaningful if the two orders disagree. Assert that,
    // so a reducer change that quietly makes them agree fails HERE rather than
    // turning the assertions below into a tautology.
    expect(leaves).not.toEqual(Object.keys(state.groups));

    const echo = buildEchoFrame('w1', 's-focused', state);
    // What the panel shows stays in the window until the model asks, behind every guard.
    expect(echo).not.toHaveProperty('panel');
    expect(echo.type).toBe('workspace_echo');
    expect(echo.window_id).toBe('w1');
    expect(echo.focused_session).toBe('s-focused');
    expect(echo.layout.map((g) => g.group_id)).toEqual(leaves);
    const first = echo.layout[0];
    expect(first.tabs[0].session_id).toBe('s-focused');
    expect(first.active_tab).toBe(state.groups[leaves[0]].activeTabId);
    // The UNBOUND tab is reported, not filtered: merged_layout() has to know a
    // blank tab exists before it can decide to reuse it.
    expect(echo.layout.flatMap((g) => g.tabs)).toHaveLength(2);
  });
});
