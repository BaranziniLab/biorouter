/**
 * BR-71 §4.3 renderer side: one WebSocket per window to GET /ui/workspace.
 * Inbound workspace frames are applied through workspaceCommandRegistry (the
 * ChatGroupsProvider registers the real handler for the chat strip, and the app
 * root the one for the side panel and the browser); every frame carrying a
 * request_id is answered with workspace_result. Outbound: debounced
 * workspace_echo layout reports.
 *
 * Mounted once, at the app root, so the daemon still reaches this window with
 * Settings or another page in front: a running chat's model goes on reading the
 * side panel. The chat strip reports the layout (`sendWorkspaceEcho`), and the
 * socket opens with the first report, because nothing here can be asked about a
 * chat before one was opened.
 *
 * Reconnects with backoff; the daemon side is generation-guarded, so a
 * reconnect simply claims a new generation (WorkspaceBridge.attach).
 */
import { useEffect, useRef, useState } from 'react';
import { getApiUrl } from '../config';
import {
  applyWorkspaceCommand,
  type WorkspaceCommand,
  type WorkspaceCommandResult,
} from '../components/chatGroups/workspaceCommandRegistry';
// State + layout types live in chatGroupsTypes, never in chatGroupsReducer —
// the reducer imports them and re-exports nothing.
import { leafGroupIds, type ChatGroupsState } from '../components/chatGroups/chatGroupsTypes';

type EchoLayoutGroup = {
  group_id: string;
  active_tab: string | null;
  tabs: { tab_id: string; session_id: string; title: string }[];
};

export type EchoFrame = {
  type: 'workspace_echo';
  window_id: string;
  focused_session: string | null;
  layout: EchoLayoutGroup[];
};

/** How long a burst of layout changes is allowed to settle before it is reported. */
const ECHO_DEBOUNCE_MS = 300;

/**
 * Pure: ChatGroups state → echo frame (unit-tested without a socket).
 *
 * The layout is a TREE (`GroupLayout`), never an ordered list — `ChatGroupsState`
 * has no `order` field and never had one. Strip order therefore comes from the
 * in-order leaf walk `leafGroupIds` (`chatGroupsTypes.ts`), which is exactly
 * what `ChatGroupsShell` renders.
 *
 * Do NOT reach for `Object.values(state.groups)`. It is the obvious substitute
 * and it is wrong: the record is keyed by INSERTION, and `splitLeaf` inserts a
 * left/top split's new group into the tree BEFORE the group it split while the
 * record still appends it last. This frame is the only thing the daemon's
 * `merged_layout()` / `focused_or_recent()` (Task 22) ever see, so getting the
 * order wrong mis-describes the user's window to every workspace tool, with no
 * error and no failing test anywhere else.
 */
export function buildEchoFrame(
  windowId: string,
  focusedSession: string | null,
  state: ChatGroupsState
): EchoFrame {
  return {
    type: 'workspace_echo',
    window_id: windowId,
    focused_session: focusedSession,
    layout: leafGroupIds(state.layout)
      .map((groupId) => state.groups[groupId])
      .filter(Boolean)
      .map((group) => ({
        group_id: group.groupId,
        active_tab: group.activeTabId,
        tabs: group.tabs.map((tab) => ({
          tab_id: tab.tabId,
          session_id: tab.sessionId,
          title: tab.title,
        })),
      })),
  };
}

/** The chat strip's last report, kept here because the strip is unmounted on other pages. */
let lastEcho: EchoFrame | null = null;
let onEcho: ((echo: EchoFrame) => void) | null = null;

/** Reports this window's layout to the daemon, after a burst of changes settles. */
export function sendWorkspaceEcho(echo: EchoFrame): void {
  lastEcho = echo;
  onEcho?.(echo);
}

/**
 * Another page is in front. The chats stay open here, so the layout stays as it was and the daemon
 * still finds them in this window; none of them is the one the person is in.
 */
export function sendWorkspaceLeft(): void {
  if (lastEcho) sendWorkspaceEcho({ ...lastEcho, focused_session: null });
}

/** Tests only: the last report must not leak across cases. */
export function resetWorkspaceChannelForTests(): void {
  lastEcho = null;
  onEcho = null;
}

/** The daemon's key. Null: a page that has none, or is not in the desktop app's window. */
function useSecret(): string | null {
  const [secret, setSecret] = useState<string | null>(null);
  useEffect(() => {
    // The same capability probe renderer.tsx uses to detect the headless case.
    if (typeof window.electron?.getSecretKey !== 'function') return;
    let cancelled = false;
    void Promise.resolve(window.electron.getSecretKey())
      .then((key) => {
        if (!cancelled) setSecret(key || null);
      })
      .catch(() => {
        // No secret, no channel. The window keeps working without it.
      });
    return () => {
      cancelled = true;
    };
  }, []);
  return secret;
}

/** Keeps this window's channel to the daemon. Mounted once, at the app root. */
export function useWorkspaceChannel(): void {
  const secret = useSecret();
  const [windowId, setWindowId] = useState<string | null>(() => lastEcho?.window_id ?? null);
  const socketRef = useRef<WebSocket | null>(null);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const report = (echo: EchoFrame) => {
      setWindowId(echo.window_id);
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        const ws = socketRef.current;
        if (ws && ws.readyState === WebSocket.OPEN && lastEcho) ws.send(JSON.stringify(lastEcho));
      }, ECHO_DEBOUNCE_MS); // debounced (§4.3)
    };
    onEcho = report;
    // The chat strip's effects run before this one, so its first report may be here already.
    if (lastEcho) report(lastEcho);
    return () => {
      if (onEcho === report) onEcho = null;
      if (timer) clearTimeout(timer);
    };
  }, []);

  useEffect(() => {
    if (!secret || !windowId) return;
    let disposed = false;
    let retryMs = 1000;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;

    const connect = () => {
      if (disposed) return;
      let ws: WebSocket;
      try {
        const base = getApiUrl('/ui/workspace').replace(/^http/, 'ws');
        ws = new WebSocket(
          `${base}?secret=${encodeURIComponent(secret)}&window_id=${encodeURIComponent(windowId)}`
        );
      } catch {
        // No usable endpoint (no appConfig yet, malformed host). Retrying is
        // harmless and the window keeps working without the channel.
        retryTimer = setTimeout(connect, retryMs);
        retryMs = Math.min(retryMs * 2, 15000);
        return;
      }
      socketRef.current = ws;
      ws.onopen = () => {
        retryMs = 1000;
        if (lastEcho) ws.send(JSON.stringify(lastEcho));
      };
      ws.onmessage = (event) => {
        let frame: WorkspaceCommand;
        try {
          frame = JSON.parse(String(event.data));
        } catch {
          return;
        }
        if (frame.type !== 'workspace') return;
        // Handlers may be async — a capture cannot be anything else. The
        // rejection path matters as much as the resolution one: a frame
        // carrying a request_id is a tool call PARKED on this reply
        // (WorkspaceBridge's pending map), so letting an error escape does not
        // fail that call, it HANGS it to the daemon's timeout while this
        // renderer carries on looking perfectly healthy. Every outcome must
        // send something back.
        // ⚠ The handler is invoked SYNCHRONOUSLY and only its *result* is
        // awaited. Deferring the call itself to a microtask would be the
        // easier shape and is wrong: `planWorkspaceCommand` is documented to
        // be the whole answer with nothing left for a later tick, precisely
        // because a frame arrives on a macrotask while React commits on the
        // Scheduler's own — the same race that produced issue #38.
        let outcome: WorkspaceCommandResult | Promise<WorkspaceCommandResult>;
        try {
          outcome = applyWorkspaceCommand(frame);
        } catch (err) {
          outcome = { ok: false, detail: `renderer error: ${String(err)}` };
        }
        void Promise.resolve(outcome)
          .catch((err: unknown) => ({
            ok: false,
            detail: `renderer error: ${String(err)}`,
          }))
          .then((result: WorkspaceCommandResult) => {
            if (!frame.request_id) return;
            if (ws.readyState !== WebSocket.OPEN) return;
            ws.send(
              JSON.stringify({
                // First, so a handler can never overwrite the envelope's own
                // fields and forge a different reply.
                ...(result.data ?? {}),
                type: 'workspace_result',
                request_id: frame.request_id,
                ok: result.ok,
                detail: result.detail ?? '',
              })
            );
          });
      };
      ws.onclose = () => {
        // Only if this socket is still the live one. `socketRef` is shared
        // across effect runs, and a close event is asynchronous: when the effect
        // re-runs (a new secret or window id) the cleanup closes the old socket
        // but its close event lands AFTER the replacement is installed. Nulling
        // unconditionally would clear a socket that is open, and every echo
        // after that is dropped in silence — with no reconnect, because nothing
        // actually closed.
        if (socketRef.current === ws) socketRef.current = null;
        if (!disposed) {
          retryTimer = setTimeout(connect, retryMs);
          retryMs = Math.min(retryMs * 2, 15000);
        }
      };
    };
    connect();
    return () => {
      disposed = true;
      if (retryTimer) clearTimeout(retryTimer);
      socketRef.current?.close();
    };
  }, [secret, windowId]);
}
