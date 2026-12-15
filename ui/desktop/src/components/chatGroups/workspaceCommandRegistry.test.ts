import { describe, expect, it, beforeEach } from 'vitest';
import {
  BROWSER_CHAT_NOT_ON_SCREEN,
  isChatOnScreen,
  registerChatsOnScreen,
  registerRootCommands,
  registerWorkspaceCommands,
  applyWorkspaceCommand,
  drainPendingWorkspaceCommands,
  hasPendingWorkspaceCommands,
  resetWorkspaceCommandRegistry,
  type WorkspaceCommand,
  type WorkspaceCommandResult,
} from './workspaceCommandRegistry';

// Every handler in this file is synchronous, which is what these cases are
// about. `applyWorkspaceCommand` now returns a union because a *capture* cannot
// be sync; narrowing here keeps each assertion testing what it always tested.
const applySync = (cmd: Parameters<typeof applyWorkspaceCommand>[0]) =>
  applyWorkspaceCommand(cmd) as WorkspaceCommandResult;

const openTab: WorkspaceCommand = {
  type: 'workspace',
  cmd: 'open_tab',
  session_id: 's1',
  placement: 'tab',
  focus: false,
};

const activateTab: WorkspaceCommand = {
  type: 'workspace',
  cmd: 'activate_tab',
  session_id: 's2',
};

const notify: WorkspaceCommand = {
  type: 'workspace',
  cmd: 'notify',
  level: 'info',
  message: 'done',
};

describe('workspaceCommandRegistry — the daemon→tabs hand-off', () => {
  beforeEach(() => resetWorkspaceCommandRegistry());

  it('dispatches to a live handler and reports its result', () => {
    const seen: WorkspaceCommand[] = [];
    registerWorkspaceCommands((cmd) => {
      seen.push(cmd);
      return { ok: true, detail: 'opened' };
    });
    const result = applyWorkspaceCommand(openTab);
    expect(result).toEqual({ ok: true, detail: 'opened' });
    expect(seen).toHaveLength(1);
  });

  it('queues commands with no provider mounted, for the mounting provider to drain', () => {
    // Both edges of the peek, not just the true one: a hasPending() stuck at
    // true is the dangerous mutation, because the obvious Task 26+ move is to
    // gate the empty-/pair redirect on it beside hasPendingNewTab() — and a
    // permanently-true peek would suppress the issue #38 redirect for good,
    // with a green suite.
    expect(hasPendingWorkspaceCommands()).toBe(false);
    const result = applySync(openTab);
    expect(result.ok).toBe(false);
    expect(hasPendingWorkspaceCommands()).toBe(true);
    const drained = drainPendingWorkspaceCommands();
    expect(drained).toEqual([openTab]);
    // Consume-once: StrictMode double-mount must not double-apply (same
    // rationale as newTabRegistry.consumePendingNewTab).
    expect(drainPendingWorkspaceCommands()).toEqual([]);
    expect(hasPendingWorkspaceCommands()).toBe(false);
  });

  it('drains a multi-command queue in arrival order', () => {
    // Replay order decides which tab ends up focused, so the queue is a FIFO
    // and not a bag: an unshift- or Set-backed drain would activate s2 before
    // the open_tab that creates it.
    applyWorkspaceCommand(openTab);
    applyWorkspaceCommand(activateTab);
    applyWorkspaceCommand(notify);
    expect(drainPendingWorkspaceCommands()).toEqual([openTab, activateTab, notify]);
  });

  it('reset clears queued commands, not just the handler', () => {
    // The reset exists to stop the singleton leaking across cases; if it only
    // dropped the handler, a queued frame from one case would be drained by
    // the next one's provider (Tasks 26/28/30 all mount against this).
    applyWorkspaceCommand(openTab);
    resetWorkspaceCommandRegistry();
    expect(hasPendingWorkspaceCommands()).toBe(false);
    expect(drainPendingWorkspaceCommands()).toEqual([]);
  });

  it('disposer only clears its own handler (mount-B-then-dispose-A order)', () => {
    const disposeA = registerWorkspaceCommands(() => ({ ok: true }));
    registerWorkspaceCommands(() => ({ ok: true, detail: 'B' }));
    disposeA();
    expect(applySync(openTab).detail).toBe('B');
  });
});

/**
 * What the model asks of the side panel and the Biorouter Browser is answered by the app root, so
 * it works with Settings or another page in front, where the chat strip is not mounted.
 */
describe('workspaceCommandRegistry — the side panel and the browser', () => {
  beforeEach(() => resetWorkspaceCommandRegistry());

  const frames = (
    ['read_panel', 'capture_panel', 'show_in_panel', 'browser', 'browser_cancel'] as const
  ).map((cmd): WorkspaceCommand => ({ type: 'workspace', cmd, session_id: 's1' }));

  it('goes to the app root, with the chat strip mounted or not, and never to the strip', () => {
    const strip: string[] = [];
    const root: string[] = [];
    const leave = registerWorkspaceCommands((cmd) => {
      strip.push(cmd.cmd);
      return { ok: true };
    });
    registerRootCommands((cmd) => {
      root.push(cmd.cmd);
      return { ok: true, detail: 'root' };
    });
    for (const frame of frames) expect(applySync(frame).detail).toBe('root');
    leave();
    for (const frame of frames) expect(applySync(frame).detail).toBe('root');
    expect(root).toHaveLength(10);
    expect(strip).toEqual([]);
    expect(hasPendingWorkspaceCommands()).toBe(false);
  });

  it('is refused and never queued while nothing answers: replayed later it would be a surprise', () => {
    registerWorkspaceCommands(() => ({ ok: true }));
    for (const frame of frames) {
      const result = applySync(frame);
      expect(result.ok).toBe(false);
      expect(result.data).toEqual(
        frame.cmd.startsWith('browser')
          ? { error_kind: 'chat_not_on_screen' }
          : // Every reply says what is open, a refusal too.
            { open: false, tabs: [], front: null, error_kind: 'no_chat' }
      );
      if (frame.cmd === 'browser') expect(result.detail).toBe(BROWSER_CHAT_NOT_ON_SCREEN);
    }
    expect(hasPendingWorkspaceCommands()).toBe(false);
  });

  it('takes out only the handler it put in', () => {
    const leave = registerRootCommands(() => ({ ok: true, detail: 'A' }));
    registerRootCommands(() => ({ ok: true, detail: 'B' }));
    leave();
    expect(applySync(frames[0]).detail).toBe('B');
  });

  it('knows which chats are on screen from the strip, and none without it', () => {
    expect(isChatOnScreen('s1')).toBe(false);
    const leave = registerChatsOnScreen((sessionId) => sessionId === 's1');
    expect(isChatOnScreen('s1')).toBe(true);
    expect(isChatOnScreen('s2')).toBe(false);
    leave();
    expect(isChatOnScreen('s1')).toBe(false);
  });
});
