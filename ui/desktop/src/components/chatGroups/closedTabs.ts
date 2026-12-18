import { findTabBySession, type ChatGroupsAction, type OpenTabPayload } from './chatGroupsReducer';
import type { ChatGroupId, ChatGroupsState } from './chatGroupsTypes';

/**
 * The tabs closed in this window, for Reopen closed tab (⇧⌘T, Ctrl+Shift+T).
 *
 * One list per window, kept in memory only and never written down: after a restart the key opens
 * nothing, rather than a chat somebody closed last week. It holds where a tab was, not the chat:
 * the chat itself is on the daemon, as it is for any other way of opening one.
 *
 * The reducer stays pure, so it records nothing. Whoever dispatches asks `tabsClosedBy` first and
 * hands the answer to `rememberClosedTabs`.
 */

/** How many closed tabs the window remembers. */
export const CLOSED_TABS_KEPT = 10;

/** A closed tab and its place. */
export interface ClosedTab {
  sessionId: string;
  title: string;
  userSetName: boolean;
  cwd?: string;
  /** The pane it was in, which may be gone by now. */
  groupId: ChatGroupId;
  /** Its place in that pane's strip, counted from 0. */
  index: number;
}

/** The last closed comes last. */
let closed: ClosedTab[] = [];

/**
 * The tabs this action would close, in the order to remember them.
 *
 * - A new chat with nothing in it is left out: there is no chat to come back to.
 * - A tab that moves to another window (`moved`) is not closed.
 * - "Close other tabs" gives each one, the leftmost last, so that reopening them one by one, from
 *   the left, puts every tab back in the place it had.
 */
export function tabsClosedBy(state: ChatGroupsState, action: ChatGroupsAction): ClosedTab[] {
  if (action.type !== 'closeTab' && action.type !== 'closeOtherTabs') return [];
  if (action.type === 'closeTab' && action.moved) return [];
  const group = Object.values(state.groups).find((one) =>
    one.tabs.some((tab) => tab.tabId === action.tabId)
  );
  if (!group) return [];
  return group.tabs
    .map((tab, index) => ({ tab, index }))
    .filter(({ tab }) => (tab.tabId === action.tabId) === (action.type === 'closeTab'))
    .filter(({ tab }) => tab.sessionId !== '')
    .reverse()
    .map(({ tab, index }) => ({
      sessionId: tab.sessionId,
      title: tab.title,
      userSetName: tab.userSetName,
      cwd: tab.cwd,
      groupId: group.groupId,
      index,
    }));
}

export function rememberClosedTabs(tabs: readonly ClosedTab[]): void {
  for (const tab of tabs) {
    // Closed twice, it comes back once: the older place is out of date.
    forgetClosedTab(tab.sessionId);
    closed.push(tab);
  }
  closed = closed.slice(-CLOSED_TABS_KEPT);
}

/** The chat was deleted. */
export function forgetClosedTab(sessionId: string): void {
  closed = closed.filter((tab) => tab.sessionId !== sessionId);
}

/** Whether there is anything to reopen. */
export function hasClosedTabs(): boolean {
  return closed.length > 0;
}

/**
 * The tab to reopen, taken off the list: the last one closed whose chat still exists. Null when
 * none is left.
 *
 * @param exists Whether the chat is still there. One that was deleted is skipped. When the question
 *   itself fails the tab is given anyway, and the chat says what is wrong.
 */
export async function takeClosedTab(
  exists: (tab: ClosedTab) => boolean | Promise<boolean>
): Promise<ClosedTab | null> {
  for (let tab = closed.pop(); tab; tab = closed.pop()) {
    const found = await Promise.resolve(tab)
      .then(exists)
      .catch(() => true);
    if (found) return tab;
  }
  return null;
}

/**
 * How to open it again (`openTab`): in its own pane and place, or at the end of the pane in use
 * when that pane has gone. `openTab` selects the tab instead when the chat is already open.
 */
export function reopenPayload(state: ChatGroupsState, tab: ClosedTab): OpenTabPayload {
  const { sessionId, title, userSetName, cwd, groupId, index } = tab;
  const chat = { sessionId, title, userSetName, cwd };
  if (findTabBySession(state, sessionId) || !state.groups[groupId]) return chat;
  return { ...chat, groupId, index };
}

/** Tests only: the list is the window's. */
export function resetClosedTabs(): void {
  closed = [];
}
