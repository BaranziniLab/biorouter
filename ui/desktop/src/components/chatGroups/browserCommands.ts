import type { BrowserAgentOp, BrowserAgentRequest } from '../../browser/agent/types';
import { BROWSER_AGENT_OPS } from '../../browser/agent/types';
import { leafGroupIds, type ChatGroupsState } from './chatGroupsTypes';
import type { WorkspaceCommand, WorkspaceCommandResult } from './workspaceCommandRegistry';

/**
 * The renderer's half of the Biorouter Browser's agent channel (BB-10, context.md 4).
 *
 * The daemon sends one `browser` frame per operation to the window whose layout echo holds the
 * chat. This window forwards it to main over preload IPC with what only the window knows: the
 * tab in front of the chat's panel and whether the chat is on screen. main decides the rest
 * (context.md 4.1): looking works in any readable tab of a chat that is open here, acting needs
 * the chat on screen. `tier` and `provider` are the daemon's and go to main exactly as the frame
 * has them; nothing here decides what the agent may read.
 *
 * A call that names a figure, report, sheet or HTML file is worked on in a private copy
 * (context.md 4.7): main answers `needs_copy`, the panel builds the document its frame draws,
 * hands it to main and the operation runs once more.
 *
 * A `browser_cancel` frame (the daemon gave up: a timeout, Stop, the turn cancelled) tells main
 * to abandon that operation. Nothing here is ever queued for later.
 */

export const BROWSER_NO_DESKTOP =
  'The Biorouter Browser runs in the Biorouter desktop app, and this window is a web browser. Use webdocuments web_scrape for the plain text of a public page, or tell the person the browser is not available here.';

/** A panel tab id as the daemon and the store spell it (context.md 0). */
const PANEL_TAB_ID = /^p-[1-9][0-9]{0,6}$/;

/** The document a figure, report, sheet or HTML file draws, for the agent's copy (context.md 4.7). */
export type BrowserCopyDoc = { revision: string; html: string; width: number; height: number };

/** What the window knows about a chat's panel, beyond whether the chat is on screen. */
export type BrowserPanelFacts = {
  /** The tab in front of the chat's panel, or null while the panel is closed. */
  front(sessionId: string): string | null;
  /** The document a copy is made from, for a tab that is not a page; null when it has none. */
  copyDoc?(sessionId: string, tab: string): Promise<BrowserCopyDoc | null>;
};

/** Until the panel store answers, no tab is known to be in front. */
const NO_PANEL: BrowserPanelFacts = { front: () => null };

export async function runBrowserCommand(
  cmd: WorkspaceCommand,
  isOnScreen: (sessionId: string) => boolean,
  panel: BrowserPanelFacts = NO_PANEL
): Promise<WorkspaceCommandResult> {
  const agent = window.electron?.browserAgent;
  if (cmd.cmd === 'browser_cancel') {
    if (agent && cmd.cancel_request_id) await agent.cancel(cmd.cancel_request_id);
    return { ok: true, detail: 'canceled' };
  }
  if (!agent) {
    return { ok: false, detail: BROWSER_NO_DESKTOP, data: { error_kind: 'no_desktop' } };
  }
  const sessionId = cmd.session_id;
  if (!sessionId || !cmd.request_id) {
    return { ok: false, detail: 'the browser operation named no chat' };
  }
  if (typeof cmd.op !== 'string' || !BROWSER_AGENT_OPS.has(cmd.op)) {
    return { ok: false, detail: `${String(cmd.op)} is not a browser operation` };
  }
  if (cmd.grant !== 'observe' && cmd.grant !== 'act') {
    return { ok: false, detail: 'the browser operation carried no grant' };
  }
  // `provider` rides every browser frame beside `tier` (context.md 0). The frame is JSON: check it.
  const provider: unknown = cmd.provider;
  if (typeof provider !== 'string' || provider.length < 1 || provider.length > 200) {
    return { ok: false, detail: 'the browser operation named no model provider' };
  }
  const args: Record<string, unknown> =
    cmd.args && typeof cmd.args === 'object' && !Array.isArray(cmd.args) ? cmd.args : {};
  const named = typeof args.tab === 'string' && PANEL_TAB_ID.test(args.tab) ? args.tab : undefined;
  const front = panel.front(sessionId);
  const request: BrowserAgentRequest = {
    requestId: cmd.request_id,
    sessionId,
    op: cmd.op as BrowserAgentOp,
    args,
    grant: cmd.grant,
    tier: cmd.tier === 'private' ? 'private' : 'public',
    deadlineMs: Number(cmd.deadline_ms) || 30_000,
    downloadDir: typeof cmd.download_dir === 'string' ? cmd.download_dir : undefined,
    ...(named ? { tab: named } : {}),
    front: front && PANEL_TAB_ID.test(front) ? front : null,
    onScreen: isOnScreen(sessionId),
    provider,
  };
  let result = await agent.run(request);
  const copyTab = result.data?.error_kind === 'needs_copy' ? result.data.tab : undefined;
  const panelAgent = window.electron?.panelAgent;
  if (copyTab && PANEL_TAB_ID.test(copyTab)) {
    // A figure, report, sheet or HTML file: main works on a copy the panel builds (4.7).
    const doc = panel.copyDoc ? await panel.copyDoc(sessionId, copyTab).catch(() => null) : null;
    if (doc && panelAgent && (await panelAgent.copy({ sessionId, tab: copyTab, doc }))) {
      result = await agent.run({ ...request, tab: copyTab });
    } else if (!named && copyTab === request.front) {
      // The tab in front holds nothing to copy (a terminal, a folder): the call names no tab,
      // so it goes to the agent's own tabs as if nothing were in front.
      result = await agent.run({ ...request, front: null });
    }
  }
  return {
    ok: result.ok,
    detail: result.detail,
    data: result.data as Record<string, unknown> | undefined,
  };
}

/**
 * Whether a chat is on screen in this window: the active tab of one of its visible groups. A
 * chat behind another tab of its group is open but not on screen (BB-15).
 */
export function isSessionOnScreen(
  state: Pick<ChatGroupsState, 'layout' | 'groups'>,
  sessionId: string
): boolean {
  return leafGroupIds(state.layout).some((groupId) => {
    const group = state.groups[groupId];
    const active = group?.tabs.find((tab) => tab.tabId === group.activeTabId);
    return active?.sessionId === sessionId;
  });
}
