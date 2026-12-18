import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentTabInfo, AgentUse } from '../../utils/embeddedBrowser';

const pages = vi.hoisted(() => ({
  tabs: [] as AgentTabInfo[],
  rule: new Map<string, string>(),
}));

vi.mock('electron-log', () => ({ default: { info: vi.fn(), warn: vi.fn(), error: vi.fn() } }));
vi.mock('../../utils/panelBench', () => ({
  COPY_NOTE: 'in a copy',
  STALE_COPY: 'That tab changed. Take a new snapshot.',
  panelBench: () => ({ get: () => null, wasDropped: () => false }),
}));
vi.mock('../../utils/embeddedBrowser', () => ({
  agentBrowserTabs: vi.fn(() => pages.tabs),
  agentBrowserTab: vi.fn(
    (_w: unknown, viewId: string) => pages.tabs.find((tab) => tab.viewId === viewId) ?? null
  ),
  agentBrowserTabByPanelId: vi.fn(
    (_w: unknown, _s: string, tab: string) => pages.tabs.find((info) => info.tab === tab) ?? null
  ),
  agentMayUse: vi.fn((_w: unknown, viewId: string) => pages.rule.get(viewId) ?? 'yes'),
  agentFrameClosed: vi.fn(() => false),
  agentBrowserTabLoad: vi.fn(),
  beginAgentInput: vi.fn(),
  endAgentInput: vi.fn(),
  closeAgentBrowserTab: vi.fn(),
  controlAgentBrowserTab: vi.fn(),
  createAgentBrowserTab: vi.fn(() => null),
  navigateAgentBrowserTab: vi.fn(),
  onPageClosedToAgent: vi.fn(),
  panelPageRevision: vi.fn(() => 'r1'),
  panelPageSize: vi.fn(() => ({ width: 540, height: 800 })),
  reportAgentActivity: vi.fn(),
  setAgentDownloadRoute: vi.fn(),
  settleWindowDictationBeforeAgentFocus: vi.fn(async () => undefined),
  showAgentBrowserTab: vi.fn(),
  siteAnswersHeard: vi.fn(),
}));

import * as embedded from '../../utils/embeddedBrowser';
import { runAgentBrowserOperation } from './driver';
import type { BrowserAgentRequest } from './types';

/**
 * The driver on panel ids (context.md 4.5, 4.6): what it refuses before it touches a page, and
 * that acting brings a tab behind forward first. Every case here ends before the debugger is
 * attached (the one that gets further stops at the page's first listener, a mock that throws), so
 * nothing is read from or done to a page; what happens inside a page is covered by the live
 * Electron checks.
 */

const window = { id: 1, webContents: { id: 1 } } as never;
const deps = { writeScreenshot: vi.fn(async () => '/tmp/x.png') };

function tab(extra: Partial<AgentTabInfo> & { viewId: string; tab: string }): AgentTabInfo {
  const url = extra.url ?? 'https://lab.test/page';
  return {
    contents: { isDestroyed: () => false, getURL: () => url, id: 9 } as never,
    visible: true,
    url,
    title: 'Lab page',
    isLoading: false,
    personInputAt: 0,
    openedBy: 'person',
    hidden: false,
    appId: null,
    appPrivateModel: null,
    site: 'lab.test',
    ...extra,
  } as AgentTabInfo;
}

const ask = (extra: Partial<BrowserAgentRequest> = {}): BrowserAgentRequest => ({
  requestId: `r-${Math.random()}`,
  sessionId: 'chat-a',
  op: 'snapshot',
  args: {},
  grant: 'observe',
  tier: 'public',
  deadlineMs: 5_000,
  front: null,
  onScreen: true,
  provider: 'claude_code',
  ...extra,
});

beforeEach(() => {
  vi.clearAllMocks();
  pages.tabs = [];
  pages.rule.clear();
});

describe('runAgentBrowserOperation', () => {
  it('hears the frame’s tier and provider before anything else', async () => {
    await runAgentBrowserOperation(window, ask({ op: 'tabs', args: { action: 'list' } }), deps);
    expect(embedded.siteAnswersHeard).toHaveBeenCalledWith('chat-a', 'public', 'claude_code');
  });

  it('refuses to act for a chat that is not on screen, and looks without bringing anything forward', async () => {
    pages.tabs = [tab({ viewId: 'v1', tab: 'p-1' })];
    pages.rule.set('v1', 'ask');
    const acted = await runAgentBrowserOperation(
      window,
      ask({ op: 'click', args: { ref: '@e1' }, onScreen: false, grant: 'act', tab: 'p-1' }),
      deps
    );
    expect(acted).toMatchObject({ ok: false, data: { error_kind: 'chat_not_on_screen' } });
    const looked = await runAgentBrowserOperation(
      window,
      ask({ op: 'snapshot', onScreen: false, tab: 'p-1' }),
      deps
    );
    expect(looked).toMatchObject({ ok: false, data: { tab: 'p-1', error_kind: 'page_ask' } });
    expect(looked.detail).toContain('Allow above the page');
    expect(embedded.showAgentBrowserTab).not.toHaveBeenCalled();
  });

  it.each<[Exclude<AgentUse, 'yes' | 'gone'>, string]>([
    ['hidden', 'The person hid p-1 from you.'],
    ['declined', 'chose not to let'],
    ['local', 'on this computer or the local network'],
  ])('gives the %s sentence and nothing from the page', async (use, words) => {
    pages.tabs = [tab({ viewId: 'v1', tab: 'p-1', title: 'Secret title' })];
    pages.rule.set('v1', use);
    const result = await runAgentBrowserOperation(window, ask({ tab: 'p-1' }), deps);
    expect(result.detail).toContain(words);
    expect(JSON.stringify(result)).not.toContain('Secret title');
    expect(JSON.stringify(result)).not.toContain('lab.test/page');
  });

  it('lists the chat’s tabs with what the rule allows of each', async () => {
    pages.tabs = [
      tab({ viewId: 'v1', tab: 'p-1' }),
      tab({ viewId: 'v2', tab: 'p-2', title: 'Hidden one', url: 'https://hidden.test/' }),
      tab({ viewId: 'v3', tab: 'p-3', site: 'ask.test', url: 'https://ask.test/x', title: 'Ask' }),
      tab({ viewId: 'v4', tab: 'p-4', openedBy: 'agent' }),
      tab({ viewId: 'v5', tab: 'p-5' }),
    ];
    pages.rule.set('v2', 'hidden').set('v3', 'ask').set('v5', 'gone');
    // A chat of its own, so no earlier call made one of these its current tab.
    const result = await runAgentBrowserOperation(
      window,
      ask({ op: 'tabs', sessionId: 'chat-list' }),
      deps
    );
    expect(result.data?.tabs).toEqual([
      {
        tab: 'p-1',
        title: 'Lab page',
        url: 'https://lab.test/page',
        active: false,
        opened_by: 'person',
      },
      { tab: 'p-2', title: '', url: '', active: false, opened_by: 'person', closed: 'hidden' },
      { tab: 'p-3', title: '', url: 'ask.test', active: false, opened_by: 'person', closed: 'ask' },
      {
        tab: 'p-4',
        title: 'Lab page',
        url: 'https://lab.test/page',
        active: false,
        opened_by: 'agent',
      },
    ]);
  });

  it('never closes the person’s tab', async () => {
    pages.tabs = [tab({ viewId: 'v1', tab: 'p-1' })];
    const result = await runAgentBrowserOperation(
      window,
      ask({ op: 'tabs', args: { action: 'close', tab: 'p-1' }, grant: 'act' }),
      deps
    );
    expect(result.detail).toBe("p-1 is the person's tab; only they can close it.");
    expect(embedded.closeAgentBrowserTab).not.toHaveBeenCalled();
  });

  it('switches to a tab without showing it', async () => {
    pages.tabs = [tab({ viewId: 'v1', tab: 'p-1' })];
    const result = await runAgentBrowserOperation(
      window,
      ask({ op: 'tabs', args: { action: 'switch', tab: 'p-1' } }),
      deps
    );
    // Who opened it: the daemon shortens the address of a tab that is not the agent's.
    expect(result).toMatchObject({ ok: true, data: { tab: 'p-1', opened_by: 'person' } });
    expect(embedded.showAgentBrowserTab).not.toHaveBeenCalled();
  });

  /** A tab that never comes forward, so an act on it fails before it runs. */
  async function failsWhileWaiting(
    page: AgentTabInfo,
    asked: Partial<BrowserAgentRequest>,
    meanwhile: () => void
  ) {
    vi.useFakeTimers();
    try {
      pages.tabs = [page];
      vi.mocked(embedded.showAgentBrowserTab).mockImplementationOnce(() => {
        meanwhile();
      });
      const running = runAgentBrowserOperation(window, ask({ grant: 'act', ...asked }), deps);
      await vi.advanceTimersByTimeAsync(3_000);
      return await running;
    } finally {
      vi.useRealTimers();
    }
  }

  it('gives no address or title of a tab that was hidden while the call waited', async () => {
    const page = tab({
      viewId: 'v1',
      tab: 'p-1',
      visible: false,
      title: 'Smith, J, MRN 123',
      url: 'https://secret.test/patients?mrn=123',
    });
    const result = await failsWhileWaiting(
      page,
      { op: 'click', args: { ref: '@e1' }, tab: 'p-1' },
      () => pages.rule.set('v1', 'hidden')
    );
    expect(result).toEqual({
      ok: false,
      detail: 'The person hid p-1 from you. Go on without it.',
      data: { tab: 'p-1', error_kind: 'page_hidden' },
    });
  });

  it('gives no address or title of its own tab when the person declined that site', async () => {
    const page = tab({
      viewId: 'v1',
      tab: 'p-1',
      visible: false,
      openedBy: 'agent',
      title: 'Inbox (3) Jane Smith',
      url: 'https://declined.test/inbox?u=7',
    });
    vi.mocked(embedded.createAgentBrowserTab).mockReturnValueOnce(page);
    pages.rule.set('v1', 'declined');
    const result = await failsWhileWaiting(
      page,
      { op: 'open', args: { url: 'https://other.test/' }, sessionId: 'chat-own' },
      () => undefined
    );
    expect(result).toMatchObject({
      ok: false,
      data: { tab: 'p-1', opened_by: 'agent', error_kind: 'not_visible' },
    });
    expect(result.detail).toContain('The browser panel is not visible right now');
    expect(JSON.stringify(result)).not.toMatch(/Jane Smith|declined\.test/);
  });

  it('keeps to itself what a dialog says in its own tab once the person declined that site', async () => {
    let says: (event: unknown, method: string, params: unknown) => void = () => undefined;
    const page = tab({
      viewId: 'v1',
      tab: 'p-1',
      openedBy: 'agent',
      contents: {
        isDestroyed: () => false,
        getURL: () => 'https://declined.test/inbox',
        id: 9,
        once: vi.fn(),
        debugger: {
          isAttached: () => false,
          attach: vi.fn(),
          on: (event: string, listener: typeof says) => {
            if (event === 'message') says = listener;
          },
          sendCommand: vi.fn(async () => {
            throw new Error('no page here');
          }),
        },
      } as never,
    });
    pages.tabs = [page];
    const asked = { tab: 'p-1', sessionId: 'chat-dialog' };
    await runAgentBrowserOperation(window, ask({ ...asked, op: 'read' }), deps);
    says(null, 'Page.javascriptDialogOpening', { type: 'alert', message: 'Balance 12,345' });

    const open = { ...asked, op: 'open' as const, args: { url: 'https://o.test/' } };
    const allowed = await runAgentBrowserOperation(window, ask({ ...open, grant: 'act' }), deps);
    expect(allowed.data?.dialog).toEqual({ type: 'alert', message: 'Balance 12,345' });

    pages.rule.set('v1', 'declined');
    const declined = await runAgentBrowserOperation(window, ask({ ...open, grant: 'act' }), deps);
    expect(declined).toMatchObject({ ok: false, data: { tab: 'p-1' } });
    expect(declined.detail).toContain('dialog is open');
    expect(JSON.stringify(declined)).not.toMatch(/12,345|declined\.test/);
  });

  it('brings a tab behind forward before acting, once dictation has settled', async () => {
    // The first thing done to the page once it is in front.
    const reached = vi.fn(() => {
      throw new Error('the page was reached');
    });
    const behind = tab({
      viewId: 'v1',
      tab: 'p-1',
      visible: false,
      contents: {
        isDestroyed: () => false,
        getURL: () => 'https://lab.test/page',
        id: 9,
        once: reached,
      } as never,
    });
    pages.tabs = [behind];
    // The panel shows it a moment later, as the store does when main asks.
    vi.mocked(embedded.showAgentBrowserTab).mockImplementationOnce(() => {
      pages.tabs = [{ ...behind, visible: true }];
    });
    const result = await runAgentBrowserOperation(
      window,
      ask({ op: 'click', args: { ref: '@e1' }, grant: 'act', tab: 'p-1' }),
      deps
    );
    expect(embedded.showAgentBrowserTab).toHaveBeenCalledTimes(1);
    expect(embedded.showAgentBrowserTab).toHaveBeenCalledWith(window, 'v1');
    const settled = vi.mocked(embedded.settleWindowDictationBeforeAgentFocus).mock
      .invocationCallOrder[0];
    expect(settled).toBeLessThan(
      vi.mocked(embedded.showAgentBrowserTab).mock.invocationCallOrder[0]
    );
    // Past the wait: the click went on to the page.
    expect(reached).toHaveBeenCalled();
    expect(result.detail).toContain('the page was reached');
  });

  it('acts on nothing when the tab never comes forward', async () => {
    vi.useFakeTimers();
    try {
      const reached = vi.fn();
      pages.tabs = [
        tab({
          viewId: 'v1',
          tab: 'p-1',
          visible: false,
          contents: {
            isDestroyed: () => false,
            getURL: () => 'https://lab.test/page',
            id: 9,
            once: reached,
          } as never,
        }),
      ];
      const running = runAgentBrowserOperation(
        window,
        ask({ op: 'click', args: { ref: '@e1' }, grant: 'act', tab: 'p-1' }),
        deps
      );
      await vi.advanceTimersByTimeAsync(3_000);
      const result = await running;
      expect(result).toMatchObject({ ok: false, data: { error_kind: 'not_visible' } });
      expect(result.detail).toContain('The browser panel is not visible right now');
      expect(embedded.showAgentBrowserTab).toHaveBeenCalledTimes(1);
      expect(reached).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(['scroll', 'hover', 'click', 'fill', 'type', 'press', 'select', 'dialog', 'drag'])(
    '%s on the person’s tab needs the act grant',
    async (op) => {
      pages.tabs = [tab({ viewId: 'v1', tab: 'p-1' })];
      const result = await runAgentBrowserOperation(
        window,
        ask({ op: op as BrowserAgentRequest['op'], args: { ref: '@e1' }, tab: 'p-1' }),
        deps
      );
      expect(result).toMatchObject({ ok: false, data: { needs_act_grant: true, tab: 'p-1' } });
      expect(embedded.showAgentBrowserTab).not.toHaveBeenCalled();
    }
  );

  it('says which tab to copy when a call names one that is not a page', async () => {
    const result = await runAgentBrowserOperation(window, ask({ tab: 'p-7' }), deps);
    expect(result).toMatchObject({ ok: false, data: { error_kind: 'needs_copy', tab: 'p-7' } });
  });

  it('works on the tab in front when a call names none and has no tab yet', async () => {
    const result = await runAgentBrowserOperation(window, ask({ front: 'p-8' }), deps);
    expect(result).toMatchObject({ ok: false, data: { error_kind: 'needs_copy', tab: 'p-8' } });
  });

  describe('applications', () => {
    const origin = 'http://127.0.0.1:53111';
    const app = () =>
      tab({
        viewId: 'v1',
        tab: 'p-1',
        appId: 'grant-tracker',
        url: 'application grant-tracker',
        site: 'app:grant-tracker',
        contents: {
          isDestroyed: () => false,
          getURL: () => `${origin}/apps/grant-tracker/?launch=0123456789abcdef`,
        } as never,
      });

    it('only reloads, and names no address', async () => {
      pages.tabs = [app()];
      const result = await runAgentBrowserOperation(
        window,
        ask({ op: 'navigate', args: { url: `${origin}/apps/other/` }, grant: 'act', tab: 'p-1' }),
        deps
      );
      expect(result.detail).toBe('p-1 is an application. browser_navigate can only reload it.');
      expect(JSON.stringify(result)).not.toContain('127.0.0.1');
      expect(JSON.stringify(result)).not.toContain('0123456789abcdef');
    });

    it('refuses a private chat in an application that does not say its model is private', async () => {
      pages.tabs = [app()];
      const result = await runAgentBrowserOperation(
        window,
        ask({ op: 'click', args: { ref: '@e1' }, grant: 'act', tier: 'private', tab: 'p-1' }),
        deps
      );
      expect(result.detail).toBe(
        "This application's agent runs on a public model, so this private chat cannot work in it."
      );
    });

    it('gives a public model the application sentence when the application is private', async () => {
      pages.tabs = [app()];
      pages.rule.set('v1', 'local');
      const result = await runAgentBrowserOperation(window, ask({ tab: 'p-1' }), deps);
      expect(result.detail).toBe(
        "This application works with a private model, which this chat's model cannot read."
      );
    });
  });
});
