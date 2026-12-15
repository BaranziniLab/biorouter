import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CLOSED_TABS_KEPT,
  forgetClosedTab,
  hasClosedTabs,
  rememberClosedTabs,
  reopenPayload,
  resetClosedTabs,
  tabsClosedBy,
  takeClosedTab,
} from './closedTabs';
import {
  chatGroupsReducer,
  createInitialChatGroupsState,
  type ChatGroupsAction,
} from './chatGroupsReducer';
import { leafGroupIds, type ChatGroupsState } from './chatGroupsTypes';

/** The window, as the provider keeps it: what an action closes is remembered before it is closed. */
let state: ChatGroupsState;

function dispatch(action: ChatGroupsAction) {
  rememberClosedTabs(tabsClosedBy(state, action));
  state = chatGroupsReducer(state, action);
}

const open = (sessionId: string, groupId?: string) =>
  dispatch({ type: 'openTab', payload: { sessionId, title: `Chat ${sessionId}`, groupId } });

const tabOf = (sessionId: string) => {
  const tab = Object.values(state.groups)
    .flatMap((group) => group.tabs)
    .find((one) => one.sessionId === sessionId);
  if (!tab) throw new Error(`${sessionId} is not open`);
  return tab;
};

const close = (sessionId: string) => dispatch({ type: 'closeTab', tabId: tabOf(sessionId).tabId });

/** The key, with these chats deleted since. */
async function reopen(...deleted: string[]) {
  const tab = await takeClosedTab(({ sessionId }) => !deleted.includes(sessionId));
  if (tab) dispatch({ type: 'openTab', payload: reopenPayload(state, tab) });
  return tab;
}

const strip = (groupId = state.activeGroupId) =>
  state.groups[groupId].tabs.map((tab) => tab.sessionId);

const active = () => {
  const group = state.groups[state.activeGroupId];
  return group.tabs.find((tab) => tab.tabId === group.activeTabId)?.sessionId;
};

beforeEach(() => {
  resetClosedTabs();
  state = createInitialChatGroupsState();
  ['a', 'b', 'c'].forEach((id) => open(id));
});

describe('Reopen closed tab', () => {
  it('puts the last tab closed back in its place, with its name, and selects it', async () => {
    dispatch({ type: 'renameTab', sessionId: 'b', title: 'Volcano plot', userSetName: true });
    dispatch({ type: 'setTabCwd', sessionId: 'b', cwd: '/work' });
    close('b');
    expect(strip()).toEqual(['a', 'c']);
    await reopen();
    expect(strip()).toEqual(['a', 'b', 'c']);
    expect(active()).toBe('b');
    expect(tabOf('b')).toMatchObject({ title: 'Volcano plot', userSetName: true, cwd: '/work' });
  });

  it('goes back through the tabs, the last one closed first', async () => {
    close('a');
    close('c');
    await reopen();
    expect(strip()).toEqual(['b', 'c']);
    await reopen();
    expect(strip()).toEqual(['a', 'b', 'c']);
    expect(hasClosedTabs()).toBe(false);
  });

  it('does nothing with nothing left', async () => {
    const before = state;
    expect(await reopen()).toBeNull();
    expect(state).toBe(before);
  });

  it('brings every tab back after Close other tabs', async () => {
    dispatch({ type: 'closeOtherTabs', tabId: tabOf('b').tabId });
    expect(strip()).toEqual(['b']);
    await reopen();
    await reopen();
    expect(strip()).toEqual(['a', 'b', 'c']);
  });

  it('selects the tab when the chat is open again, and opens no second one', async () => {
    close('b');
    open('b');
    open('d');
    await reopen();
    expect(strip()).toEqual(['a', 'c', 'b', 'd']);
    expect(active()).toBe('b');
  });

  it('skips a chat that was deleted and opens the next one', async () => {
    close('a');
    close('b');
    await reopen('b');
    expect(strip()).toEqual(['a', 'c']);
    expect(hasClosedTabs()).toBe(false);
  });

  it('opens the chat when nobody can say whether it was deleted', async () => {
    close('b');
    const tab = await takeClosedTab(vi.fn(() => Promise.reject(new Error('offline'))));
    expect(tab?.sessionId).toBe('b');
  });
});

describe('a tab from a split', () => {
  const split = () => {
    dispatch({
      type: 'moveTabToGroup',
      tabId: tabOf('c').tabId,
      targetGroupId: state.activeGroupId,
      zone: 'right',
    });
    return leafGroupIds(state.layout);
  };

  it('returns to its own pane, not the one in use', async () => {
    const [left, right] = split();
    open('d', right);
    close('c');
    dispatch({ type: 'setActiveGroup', groupId: left });
    await reopen();
    expect(strip(right)).toEqual(['c', 'd']);
    expect(strip(left)).toEqual(['a', 'b']);
    expect(state.activeGroupId).toBe(right);
  });

  it('goes to the pane in use, at the end, when its own has gone', async () => {
    split();
    // The last tab of a pane takes the pane with it.
    close('c');
    expect(leafGroupIds(state.layout)).toHaveLength(1);
    await reopen();
    expect(strip()).toEqual(['a', 'b', 'c']);
  });
});

describe('what is remembered', () => {
  it('is not a new chat with nothing in it, nor a tab that went to another window', () => {
    dispatch({ type: 'openTab', payload: { sessionId: '' } });
    close('');
    dispatch({ type: 'closeTab', tabId: tabOf('b').tabId, moved: true });
    expect(strip()).toEqual(['a', 'c']);
    expect(hasClosedTabs()).toBe(false);
  });

  it('is nothing for an action that closes no tab', () => {
    dispatch({ type: 'activateTab', tabId: tabOf('a').tabId });
    dispatch({ type: 'closeTab', tabId: 'tab-gone' });
    expect(hasClosedTabs()).toBe(false);
  });

  it(`is the last ${CLOSED_TABS_KEPT}`, async () => {
    const ids = Array.from({ length: CLOSED_TABS_KEPT + 2 }, (_, i) => `n${i}`);
    ids.forEach((id) => open(id));
    ids.forEach((id) => close(id));
    const back: string[] = [];
    for (let tab = await reopen(); tab; tab = await reopen()) back.push(tab.sessionId);
    expect(back).toEqual(ids.slice(2).reverse());
  });

  it('forgets a chat that is deleted', () => {
    close('b');
    forgetClosedTab('b');
    expect(hasClosedTabs()).toBe(false);
  });
});
