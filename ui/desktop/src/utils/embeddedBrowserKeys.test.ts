import type { BrowserWindow } from 'electron';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { allChordsFor } from '../shortcuts/format';
import { COMMANDS, type CommandId } from '../shortcuts/registry';
import { eventOf } from '../test/keyboard';

/**
 * Keys pressed while a web page in the side panel has the keyboard. Main hears them before the page
 * and before the application menu. A few are the page's own; the ones the app's page answers are
 * sent to it; the menu gets the rest, and the web page every key that is nobody's. So each is
 * answered once, as everywhere else (`shortcuts/oneOwner.test.tsx`).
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
      removeListener: () => {},
      emit: (name: string, ...args: unknown[]) =>
        [...(listeners.get(name) ?? [])].forEach((callback) => callback(...args)),
    };
  };
  const nothing = () => {};
  const session = {
    setProxy: async () => {},
    setUserAgent: nothing,
    setPermissionRequestHandler: nothing,
    setPermissionCheckHandler: nothing,
    setDevicePermissionHandler: nothing,
    setDisplayMediaRequestHandler: nothing,
    webRequest: {
      onBeforeRequest: nothing,
      onBeforeSendHeaders: nothing,
      onHeadersReceived: nothing,
    },
    on: nothing,
  };
  /** What the page was told to do, by its own keys. */
  const did: string[] = [];
  const pages: { emit: (name: string, ...args: unknown[]) => void }[] = [];
  return { events, session, did, pages };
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
      const page = electron.events();
      electron.pages.push(page);
      const { did } = electron;
      this.webContents = {
        ...page,
        id: 100 + electron.pages.length,
        session: electron.session,
        setWebRTCIPHandlingPolicy: vi.fn(),
        setWindowOpenHandler: vi.fn(),
        getURL: () => 'https://ucsf.edu/',
        getTitle: () => 'A page',
        getZoomFactor: () => 1,
        setZoomFactor: (factor: number) =>
          did.push(factor > 1 ? 'zoom in' : factor < 1 ? 'zoom out' : 'zoom reset'),
        isLoading: () => false,
        isLoadingMainFrame: () => false,
        isFocused: () => true,
        isDestroyed: () => false,
        isCrashed: () => false,
        loadURL: vi.fn(async () => {}),
        executeJavaScriptInIsolatedWorld: vi.fn(async () => null),
        close: vi.fn(),
        reload: () => did.push('reload'),
        reloadIgnoringCache: () => did.push('reload past the cache'),
        navigationHistory: {
          canGoBack: () => true,
          canGoForward: () => true,
          goBack: () => did.push('back'),
          goForward: () => did.push('forward'),
        },
      };
    }
  },
}));
vi.mock('electron-log', () => ({ default: { info: vi.fn(), warn: vi.fn() } }));
vi.mock('./embeddedBrowserProxy', () => ({
  startEmbeddedBrowserProxy: vi.fn().mockResolvedValue(41001),
  stopEmbeddedBrowserProxy: vi.fn().mockResolvedValue(undefined),
}));

const { did } = electron;
const realPlatform = process.platform;
let destroy = () => {};

/** A web page on this system. Returns what a press in it does, and whether it was taken. */
async function open(platform: typeof process.platform) {
  Object.defineProperty(process, 'platform', { value: platform, configurable: true });
  vi.resetModules();
  const { createEmbeddedBrowser, destroyEmbeddedBrowsersForWindow } =
    await import('./embeddedBrowser');
  const owner = {
    ...electron.events(),
    webContents: {
      id: 19,
      isDestroyed: () => false,
      isFocused: () => false,
      focus: vi.fn(),
      send: (channel: string, sent: { action?: string; command?: string }) => {
        if (channel === 'embedded-browser:shortcut') did.push(sent.command ?? `app ${sent.action}`);
      },
      ...electron.events(),
    },
    contentView: { addChildView: vi.fn(), removeChildView: vi.fn() },
    isDestroyed: () => false,
    isFocused: () => true,
  } as unknown as BrowserWindow;
  createEmbeddedBrowser(owner, 'view', 'https://ucsf.edu/', () => {});
  destroy = () => destroyEmbeddedBrowsersForWindow(owner);
  return (chord: string, isAutoRepeat = false) => {
    did.length = 0;
    const { key, code, metaKey, ctrlKey, altKey, shiftKey } = eventOf(chord);
    const preventDefault = vi.fn();
    electron.pages[0].emit(
      'before-input-event',
      { preventDefault },
      {
        type: 'keyDown',
        ...{ key, code, isAutoRepeat },
        ...{ meta: metaKey, control: ctrlKey, alt: altKey, shift: shiftKey },
      }
    );
    return { did: [...did], taken: preventDefault.mock.calls.length > 0 };
  };
}

beforeEach(() => (electron.pages.length = 0));
afterEach(() => {
  destroy();
  Object.defineProperty(process, 'platform', { value: realPlatform, configurable: true });
});

/** The keys a browser has for the page it shows. */
const PAGES_OWN: Partial<Record<CommandId, string>> = {
  'composer.focus': 'app focus-address',
  'view.reload': 'reload',
  'go.back': 'back',
  'go.forward': 'forward',
  'find.open': 'app find',
  'tab.close': 'app close-tab',
  'view.zoomIn': 'zoom in',
  'view.zoomOut': 'zoom out',
  'view.zoomReset': 'zoom reset',
};

describe.each([
  ['darwin', 'mac'],
  ['win32', 'windows'],
  ['linux', 'linux'],
] as const)('a key pressed in a web page on %s', (platform, system) => {
  it('is the web page’s, the app’s or the menu’s, and only one of them', async () => {
    const press = await open(platform);
    for (const command of COMMANDS.filter(({ when }) => !when)) {
      const id = command.id as CommandId;
      const key = command.keys[system];
      if (!key) continue;
      const own = PAGES_OWN[id];
      // F2 edits a cell in a spreadsheet, ⌘U underlines, and dictation is for the message box.
      const left = key === 'F2' || id === 'dictate.toggle' || id === 'files.attach';
      const apps = !left && (command.owner === 'page' || /^page\./.test(id));
      expect({ id, key, ...press(key) }).toEqual({
        id,
        key,
        did: own ? [own] : apps ? [id] : [],
        taken: Boolean(own) || apps,
      });
    }
  });

  it('keeps the other keys of a command where they do no harm', async () => {
    const press = await open(platform);
    expect(
      press(allChordsFor(COMMANDS.find(({ id }) => id === 'tab.next')!, system, 'desktop')[1])
    ).toEqual({ did: ['tab.next'], taken: true });
    // ⌘Left moves the caret in a page's field.
    if (system === 'mac') expect(press('Cmd+Left')).toEqual({ did: [], taken: false });
    const reload = system === 'mac' ? 'Cmd+Shift+R' : 'Ctrl+Shift+R';
    expect(press(reload).did).toEqual(['reload past the cache']);
  });

  it('runs once while it is held, and its repeats reach neither the page nor the menu', async () => {
    const press = await open(platform);
    for (const command of COMMANDS.filter(({ when }) => !when)) {
      const key = command.keys[system];
      if (!key) continue;
      const first = press(key);
      // Holding a zoom key goes on zooming, as in a browser.
      const goesOn = command.id.startsWith('view.zoom');
      expect({ key, ...press(key, true) }).toEqual({
        key,
        did: goesOn ? first.did : [],
        taken: first.taken,
      });
    }
  });

  it('is the page’s when it is typing', async () => {
    const press = await open(platform);
    for (const key of ['A', 'Enter', 'Escape', 'Tab', 'Up', '/', 'F2']) {
      expect({ key, ...press(key) }).toEqual({ key, did: [], taken: false });
    }
  });
});
