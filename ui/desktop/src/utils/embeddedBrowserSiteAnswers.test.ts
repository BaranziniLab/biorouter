import type { BrowserWindow } from 'electron';
import { afterEach, describe, expect, it, vi } from 'vitest';

/**
 * A site's Allow is for the provider its line named (context.md 4.1 and 4.2): whoever the daemon
 * names first does not inherit it, a move away and back asks again, and a tab the agent opened is
 * the person's once the person's own click takes it to another site.
 */

const electron = vi.hoisted(() => {
  const events = () => {
    const listeners = new Map<string, ((...args: unknown[]) => void)[]>();
    const on = (name: string, callback: (...args: unknown[]) => void) => {
      listeners.set(name, [...(listeners.get(name) ?? []), callback]);
    };
    return {
      on,
      once: on,
      removeListener: vi.fn(),
      emit: (name: string, ...args: unknown[]) =>
        [...(listeners.get(name) ?? [])].forEach((callback) => callback(...args)),
    };
  };
  const session = {
    setProxy: vi.fn(async () => {}),
    setUserAgent: vi.fn(),
    setPermissionRequestHandler: vi.fn(),
    setPermissionCheckHandler: vi.fn(),
    setDevicePermissionHandler: vi.fn(),
    setDisplayMediaRequestHandler: vi.fn(),
    webRequest: {
      onBeforeRequest: vi.fn(),
      onBeforeSendHeaders: vi.fn(),
      onHeadersReceived: vi.fn(),
    },
    on: vi.fn(),
  };
  const pages: { url: string; emit: (name: string, ...args: unknown[]) => void }[] = [];
  return { events, session, pages };
});

vi.mock('electron', () => ({
  app: { once: vi.fn(), on: vi.fn() },
  BrowserWindow: class {},
  dialog: { showMessageBox: vi.fn() },
  shell: { openExternal: vi.fn() },
  session: { fromPartition: () => electron.session },
  ipcMain: { handle: vi.fn(), on: vi.fn() },
  Menu: class {},
  MenuItem: class {},
  WebContentsView: class {
    webContents: Record<string, unknown>;
    setBackgroundColor = vi.fn();
    setBounds = vi.fn();
    setVisible = vi.fn();
    constructor() {
      const page = { url: '', ...electron.events() };
      electron.pages.push(page);
      this.webContents = {
        ...page,
        id: 100 + electron.pages.length,
        session: electron.session,
        setWebRTCIPHandlingPolicy: vi.fn(),
        setWindowOpenHandler: vi.fn(),
        getURL: () => page.url,
        getTitle: () => 'A page',
        getZoomFactor: () => 1,
        isLoading: () => false,
        isLoadingMainFrame: () => false,
        isFocused: () => false,
        isDestroyed: () => false,
        isCrashed: () => false,
        loadURL: vi.fn(async (url: string) => {
          page.url = url;
        }),
        executeJavaScriptInIsolatedWorld: vi.fn(async () => null),
        close: vi.fn(),
        navigationHistory: { canGoBack: () => false, canGoForward: () => false },
      };
    }
  },
}));
vi.mock('electron-log', () => ({ default: { info: vi.fn(), warn: vi.fn() } }));
vi.mock('./embeddedBrowserProxy', () => ({
  startEmbeddedBrowserProxy: vi.fn().mockResolvedValue(41001),
  stopEmbeddedBrowserProxy: vi.fn().mockResolvedValue(undefined),
}));

import type { EmbeddedBrowserState } from '../browser/types';
import {
  answerEmbeddedBrowserSite,
  beginAgentInput,
  bindEmbeddedBrowser,
  chatMovedToProvider,
  createEmbeddedBrowser,
  destroyEmbeddedBrowsersForWindow,
  forgetChatSiteAnswers,
  panelAgentPages,
} from './embeddedBrowser';

const send = vi.fn();
const owner = {
  ...electron.events(),
  webContents: {
    id: 19,
    isDestroyed: () => false,
    isFocused: () => true,
    send,
    ...electron.events(),
  },
  contentView: { addChildView: vi.fn(), removeChildView: vi.fn() },
  isDestroyed: () => false,
  isFocused: () => true,
} as unknown as BrowserWindow;

const SITE = 'ucsf.edu';
const HERE = `https://${SITE}/research`;

/** A website in tab p-1 of `chat`, loaded. Returns its page and the last state the window heard. */
async function open(chat: string | null, openedBy: 'person' | 'agent' = 'person') {
  let state: EmbeddedBrowserState | null = null;
  createEmbeddedBrowser(owner, 'view', HERE, (next) => {
    state = next;
  });
  await vi.waitFor(() => expect(electron.pages[0].url).toBe(HERE));
  bindEmbeddedBrowser(owner, 'view', { sessionId: chat, tab: 'p-1', hidden: false, openedBy });
  return { page: electron.pages[0], state: () => state };
}

/** What the agent of `chat` is told of the page: `null` when it may read it. */
function closedTo(chat: string, provider: string) {
  return panelAgentPages(owner, chat, 'public', provider)[0].closed ?? null;
}

afterEach(() => {
  destroyEmbeddedBrowsersForWindow(owner);
  for (const chat of ['a', 'b']) forgetChatSiteAnswers(chat);
  electron.pages.length = 0;
  send.mockClear();
  vi.useRealTimers();
});

describe('an Allow given before the chat has an id', () => {
  it('is for the provider the line named, when that one speaks first', async () => {
    const { state } = await open(null);
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', 'claude_code');
    expect(state()?.answer).toBe('yes');
    bindEmbeddedBrowser(owner, 'view', {
      sessionId: 'a',
      tab: 'p-1',
      hidden: false,
      openedBy: 'person',
    });
    expect(closedTo('a', 'claude_code')).toBeNull();
  });

  it('is not taken over by another provider that speaks first', async () => {
    const { state } = await open(null);
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', 'claude_code');
    bindEmbeddedBrowser(owner, 'view', {
      sessionId: 'a',
      tab: 'p-1',
      hidden: false,
      openedBy: 'person',
    });
    expect(closedTo('a', 'codex')).toBe('ask');
    expect(state()?.answer).toBeNull();
  });

  it('is no yes when the window could not say whose it is', async () => {
    await open('a');
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', null);
    expect(closedTo('a', 'codex')).toBe('ask');
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'no', null);
    expect(closedTo('a', 'codex')).toBe('declined');
  });
});

describe('a chat that moves to another model', () => {
  it('asks again when it comes back, although the daemon never spoke in between', async () => {
    const { state } = await open('a');
    expect(closedTo('a', 'claude_code')).toBe('ask');
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', 'claude_code');
    expect(closedTo('a', 'claude_code')).toBeNull();
    chatMovedToProvider('a', 'versa_azure');
    expect(state()?.answer).toBeNull();
    chatMovedToProvider('a', 'claude_code');
    expect(closedTo('a', 'claude_code')).toBe('ask');
  });

  it('keeps its answers for another model of the same provider, and other chats keep theirs', async () => {
    await open('a');
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', 'claude_code');
    chatMovedToProvider('a', 'claude_code');
    chatMovedToProvider('b', 'versa_azure');
    expect(closedTo('a', 'claude_code')).toBeNull();
  });

  it('an Allow right after the move is for the new provider, and stands', async () => {
    await open('a');
    expect(closedTo('a', 'claude_code')).toBe('ask');
    answerEmbeddedBrowserSite(owner, 'view', SITE, 'yes', 'codex');
    expect(closedTo('a', 'codex')).toBeNull();
    expect(closedTo('a', 'claude_code')).toBe('ask');
  });
});

describe('a tab the agent opened', () => {
  const leave = (page: { emit: (name: string, ...args: unknown[]) => void }, url: string) =>
    page.emit('will-navigate', { preventDefault: vi.fn(), defaultPrevented: false }, url);
  const press = (page: { emit: (name: string, ...args: unknown[]) => void }) =>
    page.emit('input-event', {}, { type: 'mouseDown' });

  it('is the person’s once their click takes it to another site', async () => {
    const { page } = await open('a', 'agent');
    expect(closedTo('a', 'codex')).toBeNull();
    press(page);
    leave(page, 'https://mail.example.com/inbox');
    expect(send).toHaveBeenCalledWith('embedded-browser:taken-over', { viewId: 'view' });
    expect(closedTo('a', 'codex')).toBe('ask');
  });

  it('stays the agent’s for a click within the site, and for a page that moves by itself', async () => {
    const { page } = await open('a', 'agent');
    press(page);
    leave(page, `https://www.${SITE}/people`);
    vi.useFakeTimers({ now: Date.now() + 60_000 });
    leave(page, 'https://elsewhere.example.com/');
    expect(send).not.toHaveBeenCalledWith('embedded-browser:taken-over', expect.anything());
    expect(closedTo('a', 'codex')).toBeNull();
  });

  it('stays the agent’s while the agent itself is clicking', async () => {
    const { page } = await open('a', 'agent');
    press(page);
    await beginAgentInput(owner, 'view');
    leave(page, 'https://elsewhere.example.com/');
    expect(send).not.toHaveBeenCalledWith('embedded-browser:taken-over', expect.anything());
  });
});
