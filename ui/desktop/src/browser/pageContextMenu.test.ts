import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('electron', () => ({
  app: { getPath: () => '/nonexistent' },
  Menu: class {},
  MenuItem: class {},
}));

import {
  ASK_TEXT_MAX_CHARS,
  attachPageContextMenu,
  pageMenuItems,
  runPageMenuChoice,
  type PageAsk,
  type PageMenuParams,
} from './pageContextMenu';
import type { ShortcutSystem } from '../shortcuts/registry';

/**
 * A page's own menu (context.md 8): edit items in a field, Ask about it and Copy on a selection or
 * an image, nothing on a password field. Ask fills the composer of the window that owns the page;
 * the clipboard is never written by a test (the copy items call the page's own commands).
 *
 * On Windows and Linux each label carries its access letter after an `&` (`nativeLabel`), which
 * Electron underlines; macOS has none. So every label is checked on all three systems.
 */

const at = (extra: Partial<PageMenuParams> = {}): PageMenuParams => ({ x: 40, y: 60, ...extra });
const labels = (params: PageMenuParams, system?: ShortcutSystem) =>
  pageMenuItems(params, system).map((item) =>
    item.kind === 'edit' ? item.item.label : item.label
  );

const realPlatform = process.platform;
const onPlatform = (platform: typeof process.platform) =>
  Object.defineProperty(process, 'platform', { value: platform, configurable: true });
afterEach(() => onPlatform(realPlatform));

/** The platforms Electron reports, and the system each one is. */
const PLATFORMS: [typeof process.platform, ShortcutSystem][] = [
  ['darwin', 'mac'],
  ['win32', 'windows'],
  ['linux', 'linux'],
];

const ASK_COPY = { mac: ['Ask about it', 'Copy'], other: ['&Ask about it', '&Copy'] };

/** What the menu shows on macOS, and on Windows and Linux. */
const MENUS: [string, Partial<PageMenuParams>, { mac: string[]; other: string[] }][] = [
  ['nothing under the pointer', {}, { mac: [], other: [] }],
  ['selected text', { selectionText: 'TP53 variant' }, ASK_COPY],
  ['only spaces selected', { selectionText: '   ' }, { mac: [], other: [] }],
  ['an image', { mediaType: 'image' }, ASK_COPY],
  ['an image drawn in a canvas', { hasImageContents: true }, ASK_COPY],
  ['an empty field', { isEditable: true }, { mac: ['Paste'], other: ['&Paste'] }],
  [
    'text selected in a field',
    { isEditable: true, selectionText: 'x' },
    { mac: ['Cut', 'Copy', 'Paste'], other: ['Cu&t', '&Copy', '&Paste'] },
  ],
  [
    'a password field',
    { isEditable: true, formControlType: 'input-password' },
    { mac: [], other: [] },
  ],
  [
    'a password field, older spelling',
    { isEditable: true, inputFieldType: 'password' },
    { mac: [], other: [] },
  ],
  [
    'text selected in a password field',
    { isEditable: true, selectionText: 'x', formControlType: 'input-password' },
    { mac: [], other: [] },
  ],
];

const expectedOn = (system: ShortcutSystem, menu: { mac: string[]; other: string[] }) =>
  system === 'mac' ? menu.mac : menu.other;

describe('pageMenuItems', () => {
  describe.each(PLATFORMS)('on %s', (_platform, system) => {
    it.each(MENUS)('%s', (_name, params, menu) => {
      expect(labels(at(params), system)).toEqual(expectedOn(system, menu));
    });
  });

  it.each(PLATFORMS)('reads the system from the platform it runs on: %s', (platform, system) => {
    onPlatform(platform);
    for (const [, params, menu] of MENUS) {
      expect(labels(at(params))).toEqual(expectedOn(system, menu));
    }
  });
});

function fakeContents(box: unknown = { x: 10, y: 20, width: 30, height: 40 }) {
  return {
    copy: vi.fn(),
    copyImageAt: vi.fn(),
    isDestroyed: () => false,
    executeJavaScriptInIsolatedWorld: vi.fn().mockResolvedValue(box),
    capturePage: vi.fn().mockResolvedValue({
      isEmpty: () => false,
      getSize: () => ({ width: 30, height: 40 }),
      toPNG: () => Buffer.from('png'),
    }),
  };
}

const page = () => ({ viewId: 'v1', title: 'PubMed', url: 'https://pubmed.ncbi.nlm.nih.gov/' });

describe('runPageMenuChoice', () => {
  it('sends selected text to the owning window, cut to its limit', async () => {
    const send = vi.fn();
    const long = 'a'.repeat(ASK_TEXT_MAX_CHARS + 50);
    await runPageMenuChoice(fakeContents() as never, 'ask-text', at({ selectionText: long }), {
      page,
      send,
      writePicture: vi.fn(),
    });
    expect(send).toHaveBeenCalledWith({
      ...page(),
      kind: 'text',
      text: 'a'.repeat(ASK_TEXT_MAX_CHARS),
    });
  });

  it('pictures an image as drawn, writes it where attachments go, and sends its path', async () => {
    const contents = fakeContents();
    const send = vi.fn();
    const writePicture = vi.fn().mockResolvedValue('/tmp/test/browser-ask-1.png');
    await runPageMenuChoice(contents as never, 'ask-image', at({ mediaType: 'image' }), {
      page,
      send,
      writePicture,
    });
    expect(contents.capturePage).toHaveBeenCalledWith({ x: 10, y: 20, width: 30, height: 40 });
    expect(writePicture).toHaveBeenCalledWith(Buffer.from('png'));
    expect(send).toHaveBeenCalledWith({
      ...page(),
      kind: 'image',
      path: '/tmp/test/browser-ask-1.png',
      width: 30,
      height: 40,
    } satisfies PageAsk);
  });

  it('sends nothing for an image it cannot find on the page', async () => {
    const send = vi.fn();
    await runPageMenuChoice(fakeContents(null) as never, 'ask-image', at({ mediaType: 'image' }), {
      page,
      send,
      writePicture: vi.fn(),
    });
    expect(send).not.toHaveBeenCalled();
  });

  it('copies through the page’s own commands, never by writing the clipboard itself', async () => {
    const contents = fakeContents();
    const deps = { page, send: vi.fn(), writePicture: vi.fn() };
    await runPageMenuChoice(contents as never, 'copy-text', at({ selectionText: 'x' }), deps);
    await runPageMenuChoice(contents as never, 'copy-image', at({ x: 12.4, y: 7.6 }), deps);
    expect(contents.copy).toHaveBeenCalledOnce();
    expect(contents.copyImageAt).toHaveBeenCalledWith(12, 8);
    expect(deps.send).not.toHaveBeenCalled();
  });
});

describe('attachPageContextMenu', () => {
  type Listener = (event: unknown, params: unknown) => void;
  const contentsWithMenu = () => {
    let listener: Listener | null = null;
    return {
      ...fakeContents(),
      on: vi.fn((name: string, callback: Listener) => {
        if (name === 'context-menu') listener = callback;
      }),
      open: (params: PageMenuParams) => listener?.({}, params),
    };
  };
  const window = { isDestroyed: () => false };

  it.each(PLATFORMS)(
    'shows the menu over the window that owns the page, and runs a choice from it: %s',
    async (platform, system) => {
      onPlatform(platform);
      const contents = contentsWithMenu();
      const popup = vi.fn();
      const send = vi.fn();
      attachPageContextMenu(contents as never, {
        owner: () => window as never,
        page,
        send,
        popup,
      });
      contents.open(at({ selectionText: 'BRCA1' }));
      expect(popup).toHaveBeenCalledOnce();
      const [items, shownOver] = popup.mock.calls[0];
      expect(shownOver).toBe(window);
      expect(items.map((item: { label: string }) => item.label)).toEqual(
        expectedOn(system, ASK_COPY)
      );
      items[0].run();
      await Promise.resolve();
      expect(send).toHaveBeenCalledWith({ ...page(), kind: 'text', text: 'BRCA1' });
    }
  );

  it('shows nothing on a password field, or once the page has no window', () => {
    const contents = contentsWithMenu();
    const popup = vi.fn();
    let owner: typeof window | null = window;
    attachPageContextMenu(contents as never, {
      owner: () => owner as never,
      page,
      send: vi.fn(),
      popup,
    });
    contents.open(at({ isEditable: true, selectionText: 'x', formControlType: 'input-password' }));
    owner = null;
    contents.open(at({ selectionText: 'x' }));
    expect(popup).not.toHaveBeenCalled();
  });
});
