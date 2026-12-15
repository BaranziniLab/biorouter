import { describe, expect, it, vi } from 'vitest';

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

/**
 * A page's own menu (context.md 8): edit items in a field, Ask about it and Copy on a selection or
 * an image, nothing on a password field. Ask fills the composer of the window that owns the page;
 * the clipboard is never written by a test (the copy items call the page's own commands).
 */

const at = (extra: Partial<PageMenuParams> = {}): PageMenuParams => ({ x: 40, y: 60, ...extra });
const labels = (params: PageMenuParams) =>
  pageMenuItems(params).map((item) => (item.kind === 'edit' ? item.item.label : item.label));

describe('pageMenuItems', () => {
  it.each<[string, Partial<PageMenuParams>, string[]]>([
    ['nothing under the pointer', {}, []],
    ['selected text', { selectionText: 'TP53 variant' }, ['Ask about it', 'Copy']],
    ['only spaces selected', { selectionText: '   ' }, []],
    ['an image', { mediaType: 'image' }, ['Ask about it', 'Copy']],
    ['an image drawn in a canvas', { hasImageContents: true }, ['Ask about it', 'Copy']],
    ['an empty field', { isEditable: true }, ['Paste']],
    [
      'text selected in a field',
      { isEditable: true, selectionText: 'x' },
      ['Cut', 'Copy', 'Paste'],
    ],
    ['a password field', { isEditable: true, formControlType: 'input-password' }, []],
    ['a password field, older spelling', { isEditable: true, inputFieldType: 'password' }, []],
    [
      'text selected in a password field',
      { isEditable: true, selectionText: 'x', formControlType: 'input-password' },
      [],
    ],
  ])('%s', (_name, params, expected) => {
    expect(labels(at(params))).toEqual(expected);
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

  it('shows the menu over the window that owns the page, and runs a choice from it', async () => {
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
    expect(items.map((item: { label: string }) => item.label)).toEqual(['Ask about it', 'Copy']);
    items[0].run();
    await Promise.resolve();
    expect(send).toHaveBeenCalledWith({ ...page(), kind: 'text', text: 'BRCA1' });
  });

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
