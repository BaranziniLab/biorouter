import { beforeEach, describe, expect, it, vi } from 'vitest';

const getSession = vi.hoisted(() => vi.fn());
vi.mock('../../api', () => ({ getSession }));
vi.mock('../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));

import { hasClosedTabs, rememberClosedTabs, resetClosedTabs, type ClosedTab } from './closedTabs';
import {
  consumePendingTab,
  registerTabRequests,
  resetNewTabRegistry,
  type TabRequest,
} from './newTabRegistry';
import { reopenClosedTab } from './reopenClosedTab';

const tab = (sessionId: string): ClosedTab => ({
  sessionId,
  title: `Chat ${sessionId}`,
  userSetName: false,
  groupId: 'g1',
  index: 0,
});

/** What the daemon says of each chat, by its status. */
const daemon = (status: Record<string, number>) =>
  getSession.mockImplementation(async ({ path }: { path: { session_id: string } }) => ({
    response: { status: status[path.session_id] ?? 200 },
  }));

const openChats = vi.fn();
let opened: TabRequest[] = [];
const strip = () =>
  registerTabRequests((request) => {
    opened.push(request);
  });

beforeEach(() => {
  resetClosedTabs();
  resetNewTabRegistry();
  vi.clearAllMocks();
  opened = [];
  daemon({});
});

describe('Reopen closed tab', () => {
  it('opens the last one closed, then the one before it', async () => {
    strip();
    rememberClosedTabs([tab('a'), tab('b')]);
    await Promise.all([reopenClosedTab(openChats), reopenClosedTab(openChats)]);
    expect(opened).toEqual([
      { kind: 'reopen', tab: tab('b') },
      { kind: 'reopen', tab: tab('a') },
    ]);
    expect(openChats).not.toHaveBeenCalled();
  });

  it('passes over a chat that was deleted, and asks with the person’s proof', async () => {
    strip();
    daemon({ b: 404 });
    rememberClosedTabs([tab('a'), tab('b')]);
    await reopenClosedTab(openChats);
    expect(opened).toEqual([{ kind: 'reopen', tab: tab('a') }]);
    expect(getSession).toHaveBeenCalledWith({
      path: { session_id: 'b' },
      query: { metadata_only: true },
      headers: { 'X-User-Action': 'proof' },
    });
  });

  it.each([403, 500])(
    'opens one the daemon answers %s about: the chat says why',
    async (status) => {
      strip();
      daemon({ a: status });
      rememberClosedTabs([tab('a')]);
      await reopenClosedTab(openChats);
      expect(opened).toHaveLength(1);
    }
  );

  it('opens one when the daemon does not answer', async () => {
    strip();
    getSession.mockRejectedValue(new Error('offline'));
    rememberClosedTabs([tab('a')]);
    await reopenClosedTab(openChats);
    expect(opened).toHaveLength(1);
  });

  it('opens the chats from another page, where the tab waits', async () => {
    rememberClosedTabs([tab('a')]);
    await reopenClosedTab(openChats);
    expect(openChats).toHaveBeenCalledOnce();
    expect(consumePendingTab()).toEqual({ kind: 'reopen', tab: tab('a') });
  });

  it('does nothing when nothing was closed', async () => {
    await reopenClosedTab(openChats);
    expect(hasClosedTabs()).toBe(false);
    expect(openChats).not.toHaveBeenCalled();
    expect(getSession).not.toHaveBeenCalled();
  });
});
