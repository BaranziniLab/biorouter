import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  registerNewTab,
  requestNewTab,
  consumePendingNewTab,
  hasPendingNewTab,
  acknowledgeNewTabCommit,
  resetNewTabRegistry,
  registerTabRequests,
  requestTab,
  consumePendingTab,
  type TabRequest,
} from './newTabRegistry';

describe('newTabRegistry — the Cmd+T hand-off', () => {
  beforeEach(resetNewTabRegistry);

  it('delegates to the registered handler and claims the keystroke', () => {
    const handler = vi.fn();
    registerNewTab(handler);

    expect(requestNewTab()).toBe(true);
    expect(handler).toHaveBeenCalledTimes(1);
    // The provider commits the dispatched tab and acknowledges; nothing is
    // left to cash in later.
    acknowledgeNewTabCommit(1);
    expect(consumePendingNewTab()).toBe(false);
  });

  it('with no handler it REMEMBERS the request instead of dropping it', () => {
    // Cmd+T on Settings: the root navigates to /pair, and the provider that
    // mounts there must still open a tab. Forgetting here would silently
    // downgrade Cmd+T to a plain navigation.
    expect(requestNewTab()).toBe(false);
    expect(consumePendingNewTab()).toBe(true);
  });

  it('a pending request is consumed exactly ONCE', () => {
    // StrictMode mounts, unmounts and remounts the provider, so the consuming
    // effect runs twice. A readable flag would open two blank tabs for one key.
    requestNewTab();
    expect(consumePendingNewTab()).toBe(true);
    expect(consumePendingNewTab()).toBe(false);
  });

  it('reports no pending request when nothing asked', () => {
    expect(consumePendingNewTab()).toBe(false);
  });

  it('disposing unregisters, and a later request falls back to pending', () => {
    const dispose = registerNewTab(vi.fn());
    dispose();

    expect(requestNewTab()).toBe(false);
    expect(consumePendingNewTab()).toBe(true);
  });

  describe('hasPendingNewTab — the non-consuming peek (issue #38)', () => {
    it('peeking does NOT consume: the provider still cashes the request in', () => {
      requestNewTab(); // no handler -> remembered
      expect(hasPendingNewTab()).toBe(true);
      expect(hasPendingNewTab()).toBe(true); // still there — peek is idempotent
      expect(consumePendingNewTab()).toBe(true); // the consume still wins the race
      expect(hasPendingNewTab()).toBe(false);
    });

    it('reports false when nothing is pending', () => {
      expect(hasPendingNewTab()).toBe(false);
    });

    it('a DISPATCHED request stays observable until the provider commits nonzero tabs', () => {
      // Codex review B6 finding 2: Cmd+T on a mounted /pair dispatches through
      // the handler, but the tab exists only after React commits the reducer
      // update. The zero-tab redirect effect can run in that gap and must
      // still see the request, or the keystroke is bounced Home.
      registerNewTab(vi.fn());
      requestNewTab();
      expect(hasPendingNewTab()).toBe(true);

      // A zero-tab commit (e.g. the stale close that preceded the Cmd+T) does
      // NOT retire it…
      acknowledgeNewTabCommit(0);
      expect(hasPendingNewTab()).toBe(true);

      // …the commit that actually lands the tab does.
      acknowledgeNewTabCommit(1);
      expect(hasPendingNewTab()).toBe(false);
    });

    it('a dispatch that died with an unmounting provider is honoured by the next mount', () => {
      // The dispatch was queued into a reducer that unmounted before
      // committing: never acknowledged. The next provider's consume-once must
      // treat it as a remembered request — the user pressed Cmd+T.
      registerNewTab(vi.fn());
      requestNewTab();
      expect(consumePendingNewTab()).toBe(true);
      expect(consumePendingNewTab()).toBe(false); // still consume-once
    });

    it('consume still clears exactly once after any number of peeks', () => {
      requestNewTab();
      hasPendingNewTab();
      hasPendingNewTab();
      expect(consumePendingNewTab()).toBe(true);
      expect(consumePendingNewTab()).toBe(false);
    });
  });

  it('a StrictMode double-mount cannot leave the registry empty', () => {
    // Mount A, mount B, THEN dispose A — React's order. A's disposer must not
    // clear B's handler, or Cmd+T would navigate instead of opening a tab.
    const a = vi.fn();
    const b = vi.fn();
    const disposeA = registerNewTab(a);
    registerNewTab(b);
    disposeA();

    expect(requestNewTab()).toBe(true);
    expect(b).toHaveBeenCalledTimes(1);
    expect(a).not.toHaveBeenCalled();
  });
});

describe('a number and Reopen closed tab, asked for from any page', () => {
  beforeEach(resetNewTabRegistry);

  const second: TabRequest = { kind: 'select', place: 2 };
  const reopen: TabRequest = {
    kind: 'reopen',
    tab: { sessionId: 's1', title: 'Volcano plot', userSetName: true, groupId: 'grp-1', index: 0 },
  };

  it('go to the strip that is there', () => {
    const handler = vi.fn();
    registerTabRequests(handler);
    expect(requestTab(second)).toBe(true);
    expect(handler).toHaveBeenCalledExactlyOnceWith(second);
    expect(consumePendingTab()).toBeNull();
  });

  it('are remembered away from the chat page, the last one, once', () => {
    expect(requestTab(reopen)).toBe(false);
    expect(requestTab(second)).toBe(false);
    expect(consumePendingTab()).toEqual(second);
    expect(consumePendingTab()).toBeNull();
  });

  it('leave the strip behind when its page goes, in either order of mount and dispose', () => {
    const disposeFirst = registerTabRequests(vi.fn());
    const next = vi.fn();
    const disposeNext = registerTabRequests(next);
    disposeFirst();
    expect(requestTab(second)).toBe(true);
    expect(next).toHaveBeenCalledTimes(1);
    disposeNext();
    expect(requestTab(second)).toBe(false);
  });

  it('keep an empty chat page from going Home while a reopened tab is on its way', () => {
    requestTab(reopen);
    expect(hasPendingNewTab()).toBe(true);
    // The redirect runs in a child, whose effects come first: it still sees the request after the
    // provider has taken it, until the tab is there.
    consumePendingTab();
    expect(hasPendingNewTab()).toBe(true);
    acknowledgeNewTabCommit(0);
    expect(hasPendingNewTab()).toBe(true);
    acknowledgeNewTabCommit(1);
    expect(hasPendingNewTab()).toBe(false);

    registerTabRequests(vi.fn());
    requestTab(reopen);
    expect(hasPendingNewTab()).toBe(true);
    acknowledgeNewTabCommit(1);
    expect(hasPendingNewTab()).toBe(false);
  });

  it('let an empty chat page go Home after a number, which opens nothing', () => {
    requestTab(second);
    expect(hasPendingNewTab()).toBe(false);
    consumePendingTab();
    expect(hasPendingNewTab()).toBe(false);
  });
});
