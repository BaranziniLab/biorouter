import type { BrowserWindow, Session } from 'electron';
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from 'vitest';
import { Deferred } from '../components/dictation/dictationTestKit';

const electron = vi.hoisted(() => {
  const events = () => {
    type Listener = (...args: unknown[]) => void;
    const listeners = new Map<string, Listener[]>();
    const on = vi.fn((name: string, callback: Listener) => {
      listeners.set(name, [...(listeners.get(name) ?? []), callback]);
    });
    const removeListener = vi.fn((name: string, callback: Listener) => {
      listeners.set(
        name,
        (listeners.get(name) ?? []).filter((item) => item !== callback)
      );
    });
    return {
      on,
      once: on,
      removeListener,
      emit: (name: string, ...args: unknown[]) => {
        for (const callback of [...(listeners.get(name) ?? [])]) callback(...args);
      },
    };
  };
  const sessions = new Map<string, Record<string, unknown>>();
  const views: Array<{
    options: { webPreferences: { session: Session } };
    webContents: {
      loadURL: ReturnType<typeof vi.fn>;
      reload: ReturnType<typeof vi.fn>;
      executeJavaScript: ReturnType<typeof vi.fn>;
      executeJavaScriptInIsolatedWorld: Mock<
        (world: number, scripts: { code: string }[]) => Promise<unknown>
      >;
      isFocused: ReturnType<typeof vi.fn>;
      focus: ReturnType<typeof vi.fn>;
      setGuestFocused: (focused: boolean) => void;
      guestInsert: Mock<(command: string, showUI: boolean, text: string) => boolean>;
      composition: (type: 'compositionstart' | 'compositionend', field: Element) => void;
      emit: (name: string, ...args: unknown[]) => void;
    };
  }> = [];
  const fromPartition = vi.fn((partition: string) => {
    if (!sessions.has(partition)) {
      sessions.set(partition, {
        setProxy: vi.fn().mockResolvedValue(undefined),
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
        clearStorageData: vi.fn().mockResolvedValue(undefined),
        closeAllConnections: vi.fn().mockResolvedValue(undefined),
        cookies: {
          get: vi.fn().mockResolvedValue([]),
          remove: vi.fn().mockResolvedValue(undefined),
        },
      });
    }
    return sessions.get(partition);
  });
  return { sessions, views, fromPartition, events };
});

vi.mock('electron', () => ({
  app: { once: vi.fn() },
  BrowserWindow: class {},
  dialog: { showMessageBox: vi.fn() },
  shell: { openExternal: vi.fn() },
  session: { fromPartition: electron.fromPartition },
  WebContentsView: class {
    url = '';
    closed = false;
    focused = true;
    world = {};
    listeners = new window.AbortController();
    guestEvents = electron.events();
    guestInsert = vi.fn((command: string, _showUI: boolean, text: string) => {
      const field = document.activeElement;
      if (command !== 'insertText') return false;
      if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) {
        field.setRangeText(text, field.selectionStart ?? 0, field.selectionEnd ?? 0, 'end');
      } else if (field instanceof HTMLElement && field.isContentEditable) {
        const range = document.getSelection()?.getRangeAt(0);
        if (!range) return false;
        range.deleteContents();
        range.insertNode(document.createTextNode(text));
      } else return false;
      this.guestEvents.emit('input', { target: field, isTrusted: true, isComposing: false });
      return true;
    });
    guestDocument = {
      get activeElement() {
        return document.activeElement;
      },
      hasFocus: () => document.hasFocus(),
      getSelection: () => document.getSelection(),
      createRange: () => document.createRange(),
      execCommand: this.guestInsert,
      addEventListener: (type: string, listener: (event: Event) => void, capture: boolean) => {
        document.addEventListener(type, listener, { capture, signal: this.listeners.signal });
        this.guestEvents.on(type, (event) => listener(event as Event));
      },
    };
    webContents = {
      ...electron.events(),
      id: 71,
      session: null as unknown as Session,
      setWebRTCIPHandlingPolicy: vi.fn(),
      setWindowOpenHandler: vi.fn(),
      getURL: () => {
        if (this.closed) throw new Error('Object has been destroyed');
        return this.url;
      },
      getTitle: () => '',
      getZoomFactor: () => 1,
      setZoomFactor: vi.fn(),
      isLoading: () => false,
      isLoadingMainFrame: () => false,
      isFocused: vi.fn(() => this.focused),
      focus: vi.fn(() => {
        this.focused = true;
      }),
      setGuestFocused: (focused: boolean) => {
        this.focused = focused;
      },
      guestInsert: this.guestInsert,
      composition: (type: 'compositionstart' | 'compositionend', field: Element) =>
        this.guestEvents.emit(type, { target: field, isTrusted: true }),
      isDestroyed: () => this.closed,
      loadURL: vi.fn(async (url: string) => {
        this.url = url;
        this.webContents.emit('dom-ready');
      }),
      reload: vi.fn(),
      executeJavaScript: vi.fn(async (source: string) =>
        new Function('document', `return ${source}`)(document)
      ),
      // Each mock guest owns its isolated globals. Its fields are inert jsdom controls.
      executeJavaScriptInIsolatedWorld: vi.fn(
        async (_worldId: number, scripts: { code: string }[]) =>
          new Function('document', 'globalThis', `return ${scripts[0].code}`)(
            this.guestDocument,
            this.world
          )
      ),
      close: vi.fn(() => {
        this.listeners.abort();
        this.closed = true;
      }),
      navigationHistory: {
        canGoBack: () => false,
        canGoForward: () => false,
      },
    };
    setBackgroundColor = vi.fn();
    setBounds = vi.fn();
    setVisible = vi.fn();
    constructor(public options: { webPreferences: { session: Session } }) {
      this.webContents.session = options.webPreferences.session;
      electron.views.push(this);
    }
  },
}));

vi.mock('electron-log', () => ({ default: { info: vi.fn(), warn: vi.fn() } }));
vi.mock('./embeddedBrowserProxy', () => ({
  startEmbeddedBrowserProxy: vi.fn().mockResolvedValue(41001),
  stopEmbeddedBrowserProxy: vi.fn().mockResolvedValue(undefined),
}));
vi.mock('./managedAppPreviewProxy', () => ({
  startManagedAppPreviewProxy: vi.fn(async () => ({ port: 42001, close: vi.fn() })),
}));

import {
  beginAgentInput,
  captureEmbeddedDictationTarget,
  clearEmbeddedBrowserData,
  controlEmbeddedBrowser,
  createEmbeddedBrowser,
  destroyEmbeddedBrowser,
  destroyEmbeddedBrowsersForWindow,
  DICTATION_FOCUS_WORLD_ID,
  GUEST_DICTATION_TIMEOUT_MS,
  managedAppHasFocusedField,
  navigateEmbeddedBrowser,
  setEmbeddedBrowserVisible,
  settleWindowDictationBeforeAgentFocus,
} from './embeddedBrowser';
import { startManagedAppPreviewProxy } from './managedAppPreviewProxy';
import { PREVIEW_ACTIVITY_INSTALL } from './previewActivity';

const owner = {
  ...electron.events(),
  webContents: { id: 19, isDestroyed: () => false, isFocused: () => true, ...electron.events() },
  contentView: { addChildView: vi.fn(), removeChildView: vi.fn() },
  isDestroyed: () => false,
  isFocused: () => true,
} as unknown as BrowserWindow;

const lifetimes: AbortController[] = [];
function backend() {
  const lifetime = new AbortController();
  lifetimes.push(lifetime);
  return { baseUrl: 'http://127.0.0.1:64005', signal: lifetime.signal, secretKey: 'daemon-secret' };
}

/** The launch token the stand-in daemon mints (W2-HRD-1). */
const LAUNCH_TOKEN = 'cd'.repeat(32);
/** The address the preview opens `appUrl`'s app at: its launch link. */
function launchUrlFor(appUrl: string): string {
  const url = new URL(appUrl);
  return `${url.origin}${url.pathname}?t=${LAUNCH_TOKEN}`;
}
/** A daemon that mints a launch link for whichever app it is asked about. */
function launchingDaemon() {
  return vi.fn(async (url: string) => {
    const app = /\/apps\/([A-Za-z0-9_-]+)\/launch$/.exec(url)?.[1];
    return {
      ok: Boolean(app),
      status: app ? 200 : 404,
      json: async () => ({ path: `/apps/${app}/?t=${LAUNCH_TOKEN}` }),
    } as Response;
  });
}
beforeEach(() => {
  vi.stubGlobal('fetch', launchingDaemon());
});
afterEach(() => {
  vi.unstubAllGlobals();
  new Function('window', `window[Symbol.for('biorouter.preview.activity.v1')]?.dispose()`)(window);
  document.body.replaceChildren();
  for (const lifetime of lifetimes.splice(0)) lifetime.abort();
  destroyEmbeddedBrowsersForWindow(owner);
  electron.views.length = 0;
  vi.clearAllMocks();
});

describe('managed app preview handoff', () => {
  it('opens the app through a launch link its backend mints for the main process', async () => {
    const context = backend();
    const url = `${context.baseUrl}/apps/queue-workbench/`;
    createEmbeddedBrowser(owner, 'launch', url, vi.fn(), context);
    await vi.waitFor(() =>
      expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(launchUrlFor(url))
    );
    const daemon = vi.mocked(fetch);
    expect(daemon).toHaveBeenCalledOnce();
    const [asked, init] = daemon.mock.calls[0] as unknown as [string, RequestInit];
    expect(asked).toBe(`${context.baseUrl}/apps/queue-workbench/launch`);
    expect(init).toMatchObject({ method: 'POST', headers: { 'X-Secret-Key': 'daemon-secret' } });
    // The secret goes to the daemon from the main process and never onto the
    // page's own requests.
    const sendHeaders = (
      electron.views[0].options.webPreferences.session.webRequest
        .onBeforeSendHeaders as unknown as ReturnType<typeof vi.fn>
    ).mock.calls[0][1] as (
      details: { requestHeaders: Record<string, string> },
      callback: (response: { cancel: boolean; requestHeaders?: Record<string, string> }) => void
    ) => void;
    const answered = vi.fn();
    sendHeaders({ requestHeaders: { Accept: 'text/html' } }, answered);
    expect(JSON.stringify(answered.mock.calls)).not.toContain('daemon-secret');
  });

  it('opens a launch_app link on another loopback port as this backend’s managed app', async () => {
    // A link from an earlier run of the daemon, whose port is gone.
    const context = backend();
    const state = createEmbeddedBrowser(
      owner,
      'stale-port',
      'http://127.0.0.1:50001/apps/queue-workbench/',
      vi.fn(),
      context,
      true
    );
    expect(state?.managedApp).toBe(true);
    await vi.waitFor(() =>
      expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(
        launchUrlFor(`${context.baseUrl}/apps/queue-workbench/`)
      )
    );
    expect(startManagedAppPreviewProxy).toHaveBeenCalledWith(64005, expect.anything());
  });

  /**
   * The shared daemon's case, the default on macOS and Linux: the window talks to a local proxy
   * that refuses a page, and `launch_app`'s link names the daemon's own listener. The link is
   * minted through the proxy, and the page, its transport and its navigation stay on the daemon.
   */
  it('mints through the proxy and shows the app from the shared daemon’s own listener', async () => {
    const lifetime = new AbortController();
    lifetimes.push(lifetime);
    const shared = {
      baseUrl: 'http://127.0.0.1:51852',
      appOrigin: 'http://127.0.0.1:51851',
      signal: lifetime.signal,
      secretKey: 'daemon-secret',
    };
    const link = 'http://127.0.0.1:51851/apps/queue-workbench/';
    const state = createEmbeddedBrowser(owner, 'shared', link, vi.fn(), shared, true);
    expect(state?.managedApp).toBe(true);
    await vi.waitFor(() =>
      expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(launchUrlFor(link))
    );
    expect(vi.mocked(fetch).mock.calls[0][0]).toBe(
      'http://127.0.0.1:51852/apps/queue-workbench/launch'
    );
    expect(startManagedAppPreviewProxy).toHaveBeenCalledWith(51851, expect.anything());
    expect(
      navigateEmbeddedBrowser(owner, 'shared', 'http://127.0.0.1:51852/apps/queue-workbench/')
    ).toBe(false);
    expect(navigateEmbeddedBrowser(owner, 'shared', link)).toBe(true);
  });

  it('keeps the spent launch token out of the address it reports', async () => {
    const context = backend();
    const url = `${context.baseUrl}/apps/queue-workbench/`;
    const onState = vi.fn();
    createEmbeddedBrowser(owner, 'token', url, onState, context);
    await vi.waitFor(() =>
      expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(launchUrlFor(url))
    );
    // The daemon's answer to the link commits before the page moves on.
    electron.views[0].webContents.emit('did-navigate');
    const reported = onState.mock.calls.map(([state]) => (state as { url: string }).url);
    expect(reported[reported.length - 1]).toBe(url);
    expect(JSON.stringify(reported)).not.toContain(LAUNCH_TOKEN);
  });

  it('loads nothing and says why when the backend will not open the app', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({ ok: false, status: 404, json: async () => ({}) }) as Response)
    );
    const context = backend();
    const onState = vi.fn();
    createEmbeddedBrowser(owner, 'gone', `${context.baseUrl}/apps/removed-app/`, onState, context);
    await vi.waitFor(() =>
      expect(onState).toHaveBeenCalledWith(
        expect.objectContaining({ error: 'This application no longer exists.' })
      )
    );
    expect(electron.views[0].webContents.loadURL).not.toHaveBeenCalled();
  });

  it('reports main-owned managed provenance and refreshes the same view only when idle', async () => {
    const context = backend();
    const state = createEmbeddedBrowser(
      owner,
      'live',
      `${context.baseUrl}/apps/qa/`,
      vi.fn(),
      context
    );
    expect(state?.managedApp).toBe(true);
    setEmbeddedBrowserVisible(owner, 'live', true);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    expect(await controlEmbeddedBrowser(owner, 'live', 'reload-if-idle')).toBe(true);
    expect(electron.views[0].webContents.reload).toHaveBeenCalledOnce();
    expect(electron.views).toHaveLength(1);
    const remote = createEmbeddedBrowser(owner, 'remote', 'https://example.test', vi.fn(), context);
    expect(remote?.managedApp).toBe(false);
    expect(await controlEmbeddedBrowser(owner, 'remote', 'reload-if-idle')).toBe(false);
    expect(electron.views[1].webContents.executeJavaScript).not.toHaveBeenCalled();
    expect(electron.views[1].webContents.reload).not.toHaveBeenCalled();
  });

  it.each(['input', 'textarea', 'iframe', 'contenteditable', 'shadow-input', 'busy'])(
    'defers managed refresh for %s without reading user values',
    async (kind) => {
      const context = backend();
      createEmbeddedBrowser(owner, 'editing', `${context.baseUrl}/apps/qa/`, vi.fn(), context);
      setEmbeddedBrowserVisible(owner, 'editing', true);
      await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
      const element = document.createElement(
        kind === 'input' || kind === 'textarea' || kind === 'iframe' ? kind : 'div'
      );
      document.body.append(element);
      if (kind === 'contenteditable') {
        element.contentEditable = 'true';
        element.setAttribute('contenteditable', 'true');
        element.tabIndex = 0;
      }
      if (kind === 'busy') element.setAttribute('aria-busy', 'true');
      if (kind === 'shadow-input') {
        const input = document.createElement('input');
        element.attachShadow({ mode: 'open' }).append(input);
        input.focus();
      } else element.focus();
      expect(await controlEmbeddedBrowser(owner, 'editing', 'reload-if-idle')).toBe(false);
      expect(electron.views[0].webContents.reload).not.toHaveBeenCalled();
      const evaluations = electron.views[0].webContents.executeJavaScript.mock.calls;
      expect(evaluations[evaluations.length - 1][0]).not.toMatch(/\.value|textContent|innerHTML/);
    }
  );

  it.each(['navigation', 'replacement', 'abort', 'hidden'])(
    'drops a delayed idle result after %s',
    async (change) => {
      const context = backend();
      const url = `${context.baseUrl}/apps/qa/`;
      createEmbeddedBrowser(owner, 'racing', url, vi.fn(), context);
      setEmbeddedBrowserVisible(owner, 'racing', true);
      await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
      const contents = electron.views[0].webContents;
      let resolve!: (value: boolean) => void;
      contents.executeJavaScript.mockImplementationOnce(
        () =>
          new Promise<boolean>((done) => {
            resolve = done;
          })
      );
      const pending = controlEmbeddedBrowser(owner, 'racing', 'reload-if-idle');
      if (change === 'navigation') contents.emit('did-navigate-in-page');
      else if (change === 'replacement') {
        // Creating again with the same id now ATTACHES to the tab (BB-01), so a replacement
        // is a destroy followed by a create.
        destroyEmbeddedBrowser(owner, 'racing');
        createEmbeddedBrowser(owner, 'racing', url, vi.fn(), context);
      } else if (change === 'hidden') setEmbeddedBrowserVisible(owner, 'racing', false);
      else lifetimes[lifetimes.length - 1].abort();
      resolve(true);
      expect(await pending).toBe(false);
      expect(contents.reload).not.toHaveBeenCalled();
    }
  );

  it('does not discard dirty form state after focus has left the field', async () => {
    const context = backend();
    createEmbeddedBrowser(owner, 'dirty', `${context.baseUrl}/apps/qa/`, vi.fn(), context);
    setEmbeddedBrowserVisible(owner, 'dirty', true);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    expect(electron.views[0].webContents.executeJavaScript).toHaveBeenCalledWith(
      PREVIEW_ACTIVITY_INSTALL
    );
    const input = document.createElement('input');
    document.body.append(input);
    input.focus();
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.blur();
    expect(await controlEmbeddedBrowser(owner, 'dirty', 'reload-if-idle')).toBe(false);
    expect(electron.views[0].webContents.reload).not.toHaveBeenCalled();
  });

  it('does not send a managed app through the public-only remote browser session', async () => {
    const url = 'http://127.0.0.1:64005/apps/queue-workbench/';
    const context = backend();
    // The extra argument is main-process-owned context, never a renderer flag.
    const state = createEmbeddedBrowser(owner, 'queue-preview', url, vi.fn(), context);
    expect(state).not.toBeNull();
    await vi.waitFor(() =>
      expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(launchUrlFor(url))
    );

    const previewSession = electron.views[0].options.webPreferences.session;
    expect(previewSession).not.toBe(electron.sessions.get('persist:biorouter-embedded-browser'));
    expect(previewSession).not.toBe(electron.sessions.get('persist:biorouter'));
    expect(previewSession.setProxy).toHaveBeenCalledWith({
      proxyRules: expect.stringMatching(/^socks5:\/\/127\.0\.0\.1:\d+$/),
      proxyBypassRules: '<-loopback>',
    });
    expect(previewSession.setProxy).not.toHaveBeenCalledWith(
      expect.objectContaining({ proxyRules: 'socks5://127.0.0.1:41001' })
    );
  });

  it('does not fall back to an unmanaged view when managed-only creation loses provenance', () => {
    const context = backend();
    lifetimes[lifetimes.length - 1]?.abort();

    const state = createEmbeddedBrowser(
      owner,
      'revoked-preview',
      `${context.baseUrl}/apps/queue-workbench/`,
      vi.fn(),
      context,
      true
    );

    expect(state).toBeNull();
    expect(electron.views).toHaveLength(0);
  });

  it('retains app storage for reopen but isolates apps, owners, and backend generations', async () => {
    const context = backend();
    const url = `${context.baseUrl}/apps/queue-workbench/`;
    createEmbeddedBrowser(owner, 'a', url, vi.fn(), context);
    const first = electron.views[0].options.webPreferences.session;
    destroyEmbeddedBrowser(owner, 'a');
    createEmbeddedBrowser(owner, 'a2', url, vi.fn(), context);
    expect(electron.views[1].options.webPreferences.session).toBe(first);
    createEmbeddedBrowser(owner, 'b', `${context.baseUrl}/apps/another-app/`, vi.fn(), context);
    expect(electron.views[2].options.webPreferences.session).not.toBe(first);
    const otherOwner = {
      ...owner,
      ...electron.events(),
      webContents: { id: 20, isDestroyed: () => false },
    } as unknown as BrowserWindow;
    createEmbeddedBrowser(otherOwner, 'a', url, vi.fn(), context);
    expect(electron.views[3].options.webPreferences.session).not.toBe(first);
    destroyEmbeddedBrowsersForWindow(otherOwner);
    createEmbeddedBrowser(owner, 'next', url, vi.fn(), backend());
    expect(electron.views[4].options.webPreferences.session).not.toBe(first);
    await Promise.resolve();
  });

  it('blocks redirects and address-bar escapes without widening the remote session', async () => {
    const context = backend();
    const url = `${context.baseUrl}/apps/queue-workbench/`;
    createEmbeddedBrowser(owner, 'a', url, vi.fn(), context);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    expect(navigateEmbeddedBrowser(owner, 'a', `${context.baseUrl}/sessions`)).toBe(false);
    expect(navigateEmbeddedBrowser(owner, 'a', `${context.baseUrl}/apps/other/`)).toBe(false);
    expect(navigateEmbeddedBrowser(owner, 'a', 'https://example.test')).toBe(false);
    const contents = electron.views[0].webContents as {
      emit: (name: string, ...args: unknown[]) => void;
      loadURL: ReturnType<typeof vi.fn>;
    };
    const event = { preventDefault: vi.fn() };
    contents.emit('will-redirect', event, `${context.baseUrl}/config`);
    expect(event.preventDefault).toHaveBeenCalledOnce();
    createEmbeddedBrowser(owner, 'remote', 'https://example.test', vi.fn(), context);
    expect(electron.views[1].options.webPreferences.session).toBe(
      electron.sessions.get('persist:biorouter-embedded-browser')
    );
  });

  it('denies workers and permissions, preserves CSP, and clears only this app session', async () => {
    const context = backend();
    createEmbeddedBrowser(owner, 'a', `${context.baseUrl}/apps/queue-workbench/`, vi.fn(), context);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    const target = electron.views[0].options.webPreferences.session;
    const headersHook = (target.webRequest.onHeadersReceived as unknown as ReturnType<typeof vi.fn>)
      .mock.calls[0][1];
    const callback = vi.fn();
    headersHook(
      {
        responseHeaders: { 'content-security-policy': ["default-src 'none'"] },
      },
      callback
    );
    expect(callback).toHaveBeenCalledWith({
      cancel: false,
      responseHeaders: {
        'content-security-policy': [
          "default-src 'none'",
          expect.stringContaining("worker-src 'none'"),
        ],
      },
    });
    const workerHook = (
      target.webRequest.onBeforeSendHeaders as unknown as ReturnType<typeof vi.fn>
    ).mock.calls[0][1];
    workerHook(
      {
        requestHeaders: { 'Service-Worker': 'script' },
      },
      callback
    );
    expect(callback).toHaveBeenLastCalledWith({ cancel: true });
    const permission = vi.mocked(target.setPermissionRequestHandler).mock.calls[0][0]!;
    permission(
      {} as Electron.WebContents,
      'notifications',
      callback,
      {} as Electron.PermissionRequest
    );
    expect(callback).toHaveBeenLastCalledWith(false);
    await clearEmbeddedBrowserData(owner, 'a', true);
    expect(target.clearStorageData).toHaveBeenCalledOnce();
    const remote = electron.sessions.get('persist:biorouter-embedded-browser');
    if (remote) expect(remote.clearStorageData).not.toHaveBeenCalled();
  });

  // W2-HRD-1: the preview holds the app's access cookie, set when it opened the
  // app's one-time launch link. "Clear site data" is followed by a reload, and a
  // cleared cookie made that reload answer "Open this application from Biorouter".
  it('clears what the app stored but keeps its access cookie for the reload', async () => {
    const context = backend();
    const appUrl = `${context.baseUrl}/apps/queue-workbench/`;
    createEmbeddedBrowser(owner, 'a', appUrl, vi.fn(), context);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    const target = electron.views[0].options.webPreferences.session;
    vi.mocked(target.cookies.get).mockResolvedValueOnce([
      {
        name: 'biorouter_app_0f1e',
        value: 'access',
        path: '/apps/queue-workbench',
        httpOnly: true,
      },
      { name: 'theme', value: 'dark', path: '/apps/queue-workbench/', httpOnly: false },
      { name: 'seen', value: '1', httpOnly: false },
    ] as Electron.Cookie[]);

    expect(await clearEmbeddedBrowserData(owner, 'a')).toBe(true);

    expect(target.clearStorageData).toHaveBeenCalledOnce();
    const cleared = vi.mocked(target.clearStorageData).mock.calls[0][0];
    expect(cleared?.origin).toBe(context.baseUrl);
    expect(cleared?.storages).not.toContain('cookies');
    expect(cleared?.storages).toEqual(
      expect.arrayContaining([
        'localstorage',
        'indexdb',
        'cachestorage',
        'serviceworkers',
        'filesystem',
        'websql',
      ])
    );
    // Every cookie the page's script wrote goes; the HttpOnly one the daemon set stays.
    expect(vi.mocked(target.cookies.remove).mock.calls).toEqual([
      [appUrl, 'theme'],
      [`${context.baseUrl}/`, 'seen'],
    ]);
    // The toolbar reloads after a clear, and the page still has its cookie.
    expect(controlEmbeddedBrowser(owner, 'a', 'reload')).toBe(true);
    expect(electron.views[0].webContents.reload).toHaveBeenCalledOnce();
  });

  it('still clears everything for a site that is not a managed app', async () => {
    const context = backend();
    createEmbeddedBrowser(owner, 'remote', 'https://example.test/page', vi.fn(), context);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    const remote = electron.views[0].options.webPreferences.session;
    expect(await clearEmbeddedBrowserData(owner, 'remote')).toBe(true);
    expect(remote.clearStorageData).toHaveBeenCalledWith({ origin: 'https://example.test' });
    expect(remote.cookies.get).not.toHaveBeenCalled();
  });

  it('revokes the transport, view, and its ephemeral storage immediately on abort', async () => {
    const context = backend();
    createEmbeddedBrowser(owner, 'a', `${context.baseUrl}/apps/queue-workbench/`, vi.fn(), context);
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    const target = electron.views[0].options.webPreferences.session;
    const proxyCalls = vi.mocked(startManagedAppPreviewProxy).mock.calls;
    const proxySignal = proxyCalls[proxyCalls.length - 1][1];
    lifetimes[lifetimes.length - 1].abort();
    expect(proxySignal.aborted).toBe(true);
    expect(target.closeAllConnections).toHaveBeenCalledOnce();
    expect(target.clearStorageData).toHaveBeenCalledOnce();
    expect(navigateEmbeddedBrowser(owner, 'a', `${context.baseUrl}/apps/queue-workbench/`)).toBe(
      false
    );
  });

  it.each(['auth-workbench', 'login', 'oauth-helper'])(
    'loads and navigates the authorized app %s without remote auth diversion',
    async (id) => {
      const context = backend();
      const url = `${context.baseUrl}/apps/${id}/?client_id=synthetic`;
      createEmbeddedBrowser(owner, 'auth-name', url, vi.fn(), context);
      await vi.waitFor(() =>
        expect(electron.views[0].webContents.loadURL).toHaveBeenCalledWith(launchUrlFor(url))
      );
      expect(navigateEmbeddedBrowser(owner, 'auth-name', url)).toBe(true);
      const contents = electron.views[0].webContents as {
        emit: (name: string, ...args: unknown[]) => void;
        loadURL: ReturnType<typeof vi.fn>;
      };
      const event = { preventDefault: vi.fn() };
      contents.emit('will-redirect', event, url);
      expect(event.preventDefault).not.toHaveBeenCalled();
    }
  );

  it.each(['proxy rejection', 'abort before startup'])(
    'handles %s without reading destroyed webContents',
    async (scenario) => {
      let rejectProxy!: (error: Error) => void;
      vi.mocked(startManagedAppPreviewProxy).mockImplementationOnce(
        () =>
          new Promise((_resolve, reject) => {
            rejectProxy = reject;
          })
      );
      const context = backend();
      const state = vi.fn();
      createEmbeddedBrowser(
        owner,
        'pending',
        `${context.baseUrl}/apps/queue-workbench/`,
        state,
        context
      );
      if (scenario === 'abort before startup') lifetimes[lifetimes.length - 1].abort();
      rejectProxy(new Error('Synthetic proxy startup failure'));
      await vi.waitFor(() =>
        expect(
          electron.views[0].options.webPreferences.session.closeAllConnections
        ).toHaveBeenCalledOnce()
      );
      expect(electron.views[0].webContents.loadURL).not.toHaveBeenCalled();
      expect(
        navigateEmbeddedBrowser(owner, 'pending', `${context.baseUrl}/apps/queue-workbench/`)
      ).toBe(false);
    }
  );
});

/**
 * Dictate into this application (S15) asks the preview whether a text field is focused before main
 * inserts dictated text. World 0 is the page's own main world, where the app's script can
 * redefine `document.activeElement` or `instanceof` and answer for itself.
 */
describe('the Dictate into this application focus check', () => {
  async function openApp(viewId: string, window = owner) {
    const context = backend();
    const index = electron.views.length;
    createEmbeddedBrowser(
      window,
      viewId,
      `${context.baseUrl}/apps/queue-workbench/`,
      vi.fn(),
      context
    );
    const { webContents } = electron.views[index];
    await vi.waitFor(() => expect(webContents.loadURL).toHaveBeenCalled());
    setEmbeddedBrowserVisible(window, viewId, true);
    return webContents;
  }

  function layout(field: HTMLElement) {
    // jsdom has no layout engine. These stand in for Chromium's two visibility checks.
    Object.defineProperties(field, {
      getClientRects: {
        value: () => (field.closest('[hidden]') ? [] : [{ width: 120, height: 24 }]),
      },
      getBoundingClientRect: {
        configurable: true,
        value: () => ({ width: 120, height: 24, top: 5, left: 5, right: 125, bottom: 29 }),
      },
      checkVisibility: {
        value: () =>
          getComputedStyle(field).visibility !== 'hidden' &&
          getComputedStyle(field).opacity !== '0',
      },
    });
  }

  function focusedInput(type = 'text') {
    const input = document.createElement('input');
    input.type = type;
    layout(input);
    document.body.append(input);
    input.focus();
    return input;
  }

  function pauseGuestCommand(
    contents: (typeof electron.views)[number]['webContents'],
    operation: string,
    afterEdit = false
  ) {
    const entered = new Deferred<void>();
    const resume = new Deferred<void>();
    const execute = contents.executeJavaScriptInIsolatedWorld.getMockImplementation()!;
    contents.executeJavaScriptInIsolatedWorld.mockImplementation(
      async (world: number, scripts: { code: string }[]) => {
        if (!scripts[0].code.includes(operation)) return execute(world, scripts);
        const result = afterEdit ? await execute(world, scripts) : undefined;
        entered.resolve();
        await resume.promise;
        return afterEdit ? result : execute(world, scripts);
      }
    );
    return { entered, resume };
  }

  it('accepts an untouched autofocus field after installing the composition observer', async () => {
    const field = focusedInput();
    await openApp('autofocus');
    await vi.waitFor(async () =>
      expect(await managedAppHasFocusedField(owner, 'autofocus')).toBe(true)
    );
    const target = await captureEmbeddedDictationTarget(owner, 'autofocus', 'fn');
    await expect(target!.insert('test', () => true)).resolves.toBe(true);
    expect(field.value).toBe('test');
  });

  it.each(['hidden', 'transparent', 'offscreen', 'nested scroll clip'])(
    'declines a still-focused %s field before changing it',
    async (state) => {
      const contents = await openApp('visibility');
      const field = focusedInput();
      const target = await captureEmbeddedDictationTarget(owner, 'visibility', 'fn');
      if (state === 'hidden') field.hidden = true;
      else if (state === 'transparent') field.style.opacity = '0';
      else if (state === 'offscreen') {
        Object.defineProperty(field, 'getBoundingClientRect', {
          value: () => ({ width: 100, height: 20, left: -200, right: -100, top: 5, bottom: 25 }),
        });
      } else {
        const outer = document.createElement('div');
        const scroll = document.createElement('div');
        scroll.style.overflow = 'auto';
        Object.defineProperties(scroll, {
          getBoundingClientRect: { value: () => ({ left: 0, top: 35 }) },
          clientWidth: { value: 120 },
          clientHeight: { value: 24 },
        });
        document.body.append(outer);
        outer.append(scroll);
        scroll.append(field);
        field.focus();
      }
      await expect(managedAppHasFocusedField(owner, 'visibility')).resolves.toBe(false);
      await expect(target!.insert('fixture', () => true)).resolves.toBe(false);
      expect(contents.guestInsert).not.toHaveBeenCalled();
      expect(field.value).toBe('');
    }
  );

  it('refuses an overlong edit before touching the field and never repeats a partial edit', async () => {
    const contents = await openApp('limited');
    const field = focusedInput();
    field.value = 'AB';
    field.maxLength = 4;
    field.setSelectionRange(2, 2);
    const limited = await captureEmbeddedDictationTarget(owner, 'limited', 'fn');
    await expect(limited!.insert('three', () => true)).resolves.toBe(false);
    expect(field.value).toBe('AB');
    expect(contents.guestInsert).not.toHaveBeenCalled();

    field.removeAttribute('maxlength');
    const partial = await captureEmbeddedDictationTarget(owner, 'limited', 'fn');
    const edit = contents.guestInsert.getMockImplementation()!;
    contents.guestInsert.mockImplementationOnce((command, showUI, text: string) =>
      edit(command, showUI, text.slice(0, 2))
    );
    await expect(partial!.insert('three', () => true)).resolves.toBe(false);
    expect(field.value).toBe('ABth');
    await expect(partial!.insert('three', () => true)).resolves.toBe(false);
    expect(contents.guestInsert).toHaveBeenCalledTimes(1);
  });

  it.each([
    'cancel during preparation',
    'agent during preparation',
    'cancel during dispatch',
    'agent during dispatch',
  ])('leaves the actual field untouched after %s', async (scenario) => {
    const contents = await openApp('pending');
    const field = focusedInput();
    const target = await captureEmbeddedDictationTarget(owner, 'pending', 'fn');
    const dispatch = scenario.endsWith('dispatch');
    const gate = pauseGuestCommand(contents, dispatch ? '?.insert(' : '?.prepared(');
    const pending = target!.insert('fixture', () => true);
    await gate.entered.promise;
    let acknowledged = false;
    const handoff = Promise.resolve(
      scenario.startsWith('agent') ? beginAgentInput(owner, 'pending') : target!.revoke()
    ).then(() => {
      acknowledged = true;
    });
    await Promise.resolve();
    if (dispatch) expect(acknowledged).toBe(false);
    expect(field.value).toBe('');
    gate.resume.resolve();
    await expect(pending).resolves.toBe(false);
    await handoff;
    expect(field.value).toBe('');
    expect(contents.guestInsert).not.toHaveBeenCalled();
  });

  it('grants agent input only after the acknowledgement of an edit already made', async () => {
    const contents = await openApp('committed');
    const field = focusedInput();
    const target = await captureEmbeddedDictationTarget(owner, 'committed', 'fn');
    const gate = pauseGuestCommand(contents, '?.insert(', true);
    const pending = target!.insert('once', () => true);
    await gate.entered.promise;
    expect(field.value).toBe('once');
    let granted = false;
    const handoff = beginAgentInput(owner, 'committed').then(() => {
      granted = true;
    });
    await Promise.resolve();
    expect(granted).toBe(false);
    gate.resume.resolve();
    await expect(pending).resolves.toBe(true);
    await handoff;
    expect(field.value).toBe('once');
    expect(contents.guestInsert).toHaveBeenCalledTimes(1);
  });

  it.each(['acknowledgement', 'deadline'])(
    'holds agent input on visible tab B until hidden tab A reaches its %s',
    async (outcome) => {
      const contents = await openApp('tab-a');
      await openApp('tab-b');
      const otherWindow = {
        ...owner,
        webContents: { ...owner.webContents, id: 20 },
      } as unknown as BrowserWindow;
      await openApp('other-window-tab', otherWindow);
      const field = focusedInput();
      const target = await captureEmbeddedDictationTarget(owner, 'tab-a', 'fn');
      const acknowledged = outcome === 'acknowledgement';
      vi.useFakeTimers();
      const gate = pauseGuestCommand(contents, '?.insert(', acknowledged);
      try {
        const pending = target!.insert('fixture', () => true);
        await gate.entered.promise;
        setEmbeddedBrowserVisible(owner, 'tab-a', false);

        const enteredTabB = vi.fn();
        const enteredOtherWindow = vi.fn();
        const tabB = beginAgentInput(owner, 'tab-b').then(enteredTabB);
        const unrelated = beginAgentInput(otherWindow, 'other-window-tab').then(enteredOtherWindow);
        await vi.advanceTimersByTimeAsync(0);
        expect(enteredTabB).not.toHaveBeenCalled();
        expect(enteredOtherWindow).toHaveBeenCalledOnce();

        if (acknowledged) gate.resume.resolve();
        else await vi.advanceTimersByTimeAsync(GUEST_DICTATION_TIMEOUT_MS);
        await expect(pending).resolves.toBe(acknowledged);
        await tabB;
        await unrelated;
        expect(enteredTabB).toHaveBeenCalledOnce();
        gate.resume.resolve();
        await Promise.resolve();
        expect(field.value).toBe(acknowledged ? 'fixture' : '');
      } finally {
        gate.resume.resolve();
        destroyEmbeddedBrowsersForWindow(otherWindow);
        vi.useRealTimers();
      }
    }
  );

  it('leaves another tab’s prepared capture under its original token', async () => {
    const contents = await openApp('prepared-tab');
    await openApp('agent-tab');
    const field = focusedInput();
    const target = await captureEmbeddedDictationTarget(owner, 'prepared-tab', 'fn');
    const gate = pauseGuestCommand(contents, '?.prepared(');
    const pending = target!.insert('fixture', () => true);
    try {
      await gate.entered.promise;
      await beginAgentInput(owner, 'agent-tab');
      expect(field.value).toBe('');
    } finally {
      gate.resume.resolve();
    }

    await expect(pending).resolves.toBe(true);
    expect(field.value).toBe('fixture');
  });

  it('waits before browser focus moves, then refuses a guest edit that wakes after its deadline', async () => {
    const contents = await openApp('guest-stalled');
    const field = focusedInput();
    const target = await captureEmbeddedDictationTarget(owner, 'guest-stalled', 'fn');
    vi.useFakeTimers();
    try {
      const gate = pauseGuestCommand(contents, '?.insert(');
      const pending = target!.insert('synthetic transcript', () => true);
      await gate.entered.promise;
      let moved = false;
      const handoff = settleWindowDictationBeforeAgentFocus(owner).then(() => {
        moved = true;
      });
      await Promise.resolve();
      expect(moved).toBe(false);
      await vi.advanceTimersByTimeAsync(GUEST_DICTATION_TIMEOUT_MS);
      await expect(pending).resolves.toBe(false);
      await handoff;
      expect(moved).toBe(true);
      gate.resume.resolve();
      await Promise.resolve();
      expect(contents.guestInsert).not.toHaveBeenCalled();
      expect(field.value).toBe('');
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(['password', 'checkbox', 'number'])(
    'excludes %s from the visible toolbar and Fn',
    async (type) => {
      const contents = await openApp('secure');
      focusedInput(type);
      await expect(managedAppHasFocusedField(owner, 'secure')).resolves.toBe(false);
      await expect(captureEmbeddedDictationTarget(owner, 'secure', 'fn')).resolves.toBeNull();
      expect(contents.guestInsert).not.toHaveBeenCalled();
    }
  );

  it.each(['toolbar', 'fn'] as const)(
    'inserts once into the original field through %s',
    async (route) => {
      const contents = await openApp('insert');
      const field = focusedInput();
      field.value = 'one two';
      field.setSelectionRange(4, 7);
      if (route === 'toolbar') contents.setGuestFocused(false);
      const target = await captureEmbeddedDictationTarget(owner, 'insert', route);
      expect(target).not.toBeNull();
      await expect(target!.insert('three', () => true)).resolves.toBe(true);
      expect(field.value).toBe('one three');
      await expect(target!.insert('again', () => true)).resolves.toBe(false);
      expect(contents.guestInsert).toHaveBeenCalledTimes(1);
      expect(contents.focus).toHaveBeenCalledTimes(route === 'toolbar' ? 1 : 0);
    }
  );

  it.each([
    'changed field',
    'password',
    'read-only',
    'disabled',
    'hidden',
    'navigation',
    'composition',
    'cancelled',
  ])('keeps a prior capture out of a field after %s', async (change) => {
    const contents = await openApp('changed');
    const field = focusedInput();
    const target = await captureEmbeddedDictationTarget(owner, 'changed', 'fn');
    expect(target).not.toBeNull();
    if (change === 'changed field') {
      focusedInput();
      field.focus();
    }
    if (change === 'password') field.type = 'password';
    if (change === 'read-only') field.readOnly = true;
    if (change === 'disabled') field.disabled = true;
    if (change === 'hidden') {
      setEmbeddedBrowserVisible(owner, 'changed', false);
      setEmbeddedBrowserVisible(owner, 'changed', true);
    }
    if (change === 'navigation')
      contents.emit('did-start-navigation', { isMainFrame: true, isSameDocument: false });
    if (change === 'composition') {
      contents.composition('compositionstart', field);
      field.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
    }
    await expect(target!.insert('fixture', () => change !== 'cancelled')).resolves.toBe(false);
    expect(contents.guestInsert).not.toHaveBeenCalled();
    expect(field.value).toBe('');
  });

  it('admits a plain tab through Fn only while its page owns keyboard focus and composition has ended', async () => {
    createEmbeddedBrowser(owner, 'tab', 'https://example.org/', vi.fn());
    const contents = electron.views[0].webContents;
    await vi.waitFor(() => expect(contents.loadURL).toHaveBeenCalled());
    setEmbeddedBrowserVisible(owner, 'tab', true);
    const field = focusedInput();
    contents.isFocused.mockReturnValueOnce(false);
    await expect(captureEmbeddedDictationTarget(owner, 'tab', 'fn')).resolves.toBeNull();
    contents.composition('compositionstart', field);
    await expect(captureEmbeddedDictationTarget(owner, 'tab', 'fn')).resolves.toBeNull();
    contents.composition('compositionend', field);
    const target = await captureEmbeddedDictationTarget(owner, 'tab', 'fn');
    expect(target).not.toBeNull();
    contents.isFocused.mockReturnValueOnce(false);
    await expect(target!.insert('fixture', () => true)).resolves.toBe(false);
    expect(contents.guestInsert).not.toHaveBeenCalled();
  });

  it('requires a confirmed edit in the bound field and handles a rejected renderer command', async () => {
    const contents = await openApp('refusal');
    const field = focusedInput();
    const refused = await captureEmbeddedDictationTarget(owner, 'refusal', 'fn');
    contents.guestInsert.mockReturnValueOnce(true);
    await expect(refused!.insert('fixture', () => true)).resolves.toBe(false);
    const rejected = await captureEmbeddedDictationTarget(owner, 'refusal', 'fn');
    contents.executeJavaScriptInIsolatedWorld.mockRejectedValueOnce(new Error('guest closed'));
    await expect(rejected!.insert('fixture', () => true)).resolves.toBe(false);
    expect(field.value).toBe('');
  });

  it('accepts a textarea and checks that the rich text selection belongs to the bound editor', async () => {
    const contents = await openApp('other-fields');
    const area = document.createElement('textarea');
    layout(area);
    document.body.append(area);
    area.focus();
    const plain = await captureEmbeddedDictationTarget(owner, 'other-fields', 'fn');
    await expect(plain!.insert('one', () => true)).resolves.toBe(true);
    expect(area.value).toBe('one');

    const editor = document.createElement('div');
    layout(editor);
    editor.tabIndex = 0;
    // jsdom does not implement isContentEditable.
    Object.defineProperty(editor, 'isContentEditable', { value: true });
    editor.textContent = 'two';
    document.body.append(editor);
    editor.focus();
    for (const selected of [area, editor]) {
      const target = await captureEmbeddedDictationTarget(owner, 'other-fields', 'fn');
      expect(target).not.toBeNull();
      const range = document.createRange();
      range.selectNodeContents(selected);
      const selection = document.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);
      await expect(target!.insert('three', () => true)).resolves.toBe(selected === editor);
    }
    expect(editor.textContent).toBe('three');
    expect(contents.guestInsert).toHaveBeenCalledTimes(2);
  });

  it('runs in a world of its own, never the page’s main world or the preload’s', async () => {
    expect(DICTATION_FOCUS_WORLD_ID).not.toBe(0);
    expect(DICTATION_FOCUS_WORLD_ID).not.toBe(999);
    const contents = await openApp('focus-world');
    contents.executeJavaScript.mockClear();
    contents.executeJavaScriptInIsolatedWorld.mockClear();
    const field = focusedInput();

    await expect(managedAppHasFocusedField(owner, 'focus-world')).resolves.toBe(true);
    expect(contents.executeJavaScriptInIsolatedWorld).toHaveBeenCalledTimes(1);
    expect(contents.executeJavaScriptInIsolatedWorld.mock.calls[0][0]).toBe(
      DICTATION_FOCUS_WORLD_ID
    );
    expect(contents.executeJavaScript).not.toHaveBeenCalled();

    field.blur();
    await expect(managedAppHasFocusedField(owner, 'focus-world')).resolves.toBe(false);
  });

  it('reads any answer but true, or a failure, as no focused field', async () => {
    const contents = await openApp('focus-answers');
    for (const answer of ['true', 1, { valueOf: () => true }]) {
      contents.executeJavaScriptInIsolatedWorld.mockResolvedValueOnce(answer);
      await expect(managedAppHasFocusedField(owner, 'focus-answers')).resolves.toBe(false);
    }
    contents.executeJavaScriptInIsolatedWorld.mockRejectedValueOnce(new Error('gone'));
    await expect(managedAppHasFocusedField(owner, 'focus-answers')).resolves.toBe(false);
  });

  it('never queries an ordinary browser tab on behalf of the managed-app toolbar', async () => {
    createEmbeddedBrowser(owner, 'focus-plain', 'https://example.org/', vi.fn());
    await vi.waitFor(() => expect(electron.views[0].webContents.loadURL).toHaveBeenCalled());
    setEmbeddedBrowserVisible(owner, 'focus-plain', true);
    const contents = electron.views[0].webContents;
    contents.executeJavaScriptInIsolatedWorld.mockClear();
    await expect(managedAppHasFocusedField(owner, 'focus-plain')).resolves.toBe(false);
    expect(contents.executeJavaScriptInIsolatedWorld).not.toHaveBeenCalled();
  });
});
