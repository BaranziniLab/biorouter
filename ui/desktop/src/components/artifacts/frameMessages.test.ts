import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { PREVIEW_SCROLL_MESSAGE_TYPE, PREVIEW_SIZE_MESSAGE_TYPE } from '../../utils/previewSize';
import {
  FIGURE_FILE_WAIT_MS,
  acceptFrameDraft,
  figureDo,
  figureFile,
  registerFrame,
  resetFrameMessagesForTests,
  trustedFigureFile,
  type FrameHandlers,
} from './frameMessages';

const draft = (text = 'Compare these two groups.') => ({
  type: 'biorouter-artifact-draft',
  v: 1,
  text,
});

function addFrame() {
  const frame = document.createElement('iframe');
  document.body.append(frame);
  return frame;
}

/** What `frame`'s document would post to its host. */
function say(frame: HTMLIFrameElement | null, data: unknown) {
  window.dispatchEvent(
    new MessageEvent('message', { data, source: frame ? frame.contentWindow : window })
  );
}

const handlers = (extra: Partial<FrameHandlers> = {}): FrameHandlers => ({
  place: 'chat',
  review: false,
  title: 'Dose',
  onHeight: vi.fn(),
  onError: vi.fn(),
  onDirty: vi.fn(),
  onDraft: vi.fn(),
  onFigureState: vi.fn(),
  onScroll: vi.fn(),
  ...extra,
});

let active = true;
beforeEach(() => {
  active = true;
  Object.defineProperty(navigator, 'userActivation', {
    configurable: true,
    get: () => ({ isActive: active, hasBeenActive: true }),
  });
  vi.spyOn(document, 'hasFocus').mockReturnValue(true);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetFrameMessagesForTests();
  document.body.replaceChildren();
  Reflect.deleteProperty(navigator, 'userActivation');
});

describe('the one listener', () => {
  it('drops a message from a window no frame registered', () => {
    const known = addFrame();
    const stranger = addFrame();
    const heard = handlers();
    registerFrame(known, heard);
    say(stranger, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 400 });
    say(null, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 400 });
    expect(heard.onHeight).not.toHaveBeenCalled();
    say(known, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 400 });
    expect(heard.onHeight).toHaveBeenCalledExactlyOnceWith(400);
  });

  it('hears nothing from a frame that left, and stops listening with the last one', () => {
    const removed = vi.spyOn(window, 'removeEventListener');
    const first = addFrame();
    const second = addFrame();
    const heard = handlers();
    const forgetFirst = registerFrame(first, heard);
    const forgetSecond = registerFrame(second, handlers());
    forgetFirst();
    say(first, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 400 });
    expect(heard.onHeight).not.toHaveBeenCalled();
    expect(removed).not.toHaveBeenCalledWith('message', expect.anything());
    forgetSecond();
    expect(removed).toHaveBeenCalledWith('message', expect.anything());
  });

  it('takes heights from 1 to 20,000 and no others', () => {
    const frame = addFrame();
    const heard = handlers();
    registerFrame(frame, heard);
    for (const height of [0, -1, 20_001, Infinity, NaN, '400', null]) {
      say(frame, { type: PREVIEW_SIZE_MESSAGE_TYPE, height });
    }
    expect(heard.onHeight).not.toHaveBeenCalled();
    say(frame, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 1 });
    say(frame, { type: PREVIEW_SIZE_MESSAGE_TYPE, height: 20_000 });
    expect(vi.mocked(heard.onHeight!).mock.calls).toEqual([[1], [20_000]]);
  });

  it('drops ui-size-change, which ratchets, and anything it does not know', () => {
    const frame = addFrame();
    const heard = handlers();
    registerFrame(frame, heard);
    for (const data of [
      { type: 'ui-size-change', payload: { height: 400 } },
      { type: 'other' },
      'text',
      null,
      ['biorouter-preview-size'],
    ]) {
      say(frame, data);
    }
    for (const name of ['onHeight', 'onError', 'onDirty', 'onDraft', 'onFigureState'] as const) {
      expect(heard[name]).not.toHaveBeenCalled();
    }
  });

  it('reports a render error once, clipped, and never a library that is offline', () => {
    const frame = addFrame();
    const heard = handlers();
    registerFrame(frame, heard);
    const error = {
      type: 'biorouter-viz-render-error',
      payload: { message: 'x'.repeat(5000), detail: 'line 3' },
    };
    say(frame, error);
    say(frame, error);
    // Still one after the document is built again and registered again.
    registerFrame(frame, heard);
    say(frame, error);
    expect(heard.onError).toHaveBeenCalledTimes(1);
    const reported = vi.mocked(heard.onError!).mock.calls[0][0];
    expect(reported).toMatchObject({ artifactTitle: 'Dose', detail: 'line 3' });
    expect(reported.message.length).toBeLessThanOrEqual(2001);
    say(frame, {
      type: 'biorouter-viz-render-error',
      payload: { message: 'Chart.js', reason: 'library-unavailable' },
    });
    expect(heard.onError).toHaveBeenCalledTimes(1);
  });

  it('marks unsaved only a local file', () => {
    const frame = addFrame();
    const figure = handlers();
    registerFrame(frame, figure);
    say(frame, { type: 'biorouter-artifact-dirty' });
    expect(figure.onDirty).not.toHaveBeenCalled();
    const file = handlers({ review: true });
    registerFrame(frame, file);
    say(frame, { type: 'biorouter-artifact-dirty' });
    expect(file.onDirty).toHaveBeenCalledTimes(1);
  });

  it('keeps only the abilities it knows', () => {
    const frame = addFrame();
    const heard = handlers();
    registerFrame(frame, heard);
    say(frame, {
      type: 'biorouter-figure-state',
      v: 1,
      can: ['png', 'run', 'table', 'png'],
      shows: 'elsewhere',
      zoomed: 'yes',
    });
    expect(heard.onFigureState).toHaveBeenCalledExactlyOnceWith({
      can: ['table', 'png'],
      shows: 'plot',
      zoomed: false,
    });
    say(frame, { type: 'biorouter-figure-state', v: 2, can: ['table'], shows: 'table' });
    expect(heard.onFigureState).toHaveBeenCalledTimes(1);
    say(frame, {
      type: 'biorouter-figure-state',
      v: 1,
      can: [],
      looks: ['other', 'run', 'larger'],
    });
    expect(heard.onFigureState).toHaveBeenLastCalledWith(
      expect.objectContaining({ looks: ['larger', 'other'] })
    );
  });

  it('takes the places a report may be cut, and nothing that is not one', () => {
    const frame = addFrame();
    const heard = handlers({ onCuts: vi.fn() });
    registerFrame(frame, heard);
    const cuts = (list: unknown, v = 1) =>
      say(frame, { type: 'biorouter-report-cuts', v, cuts: list });
    cuts([
      [412, 3, 2],
      [900, 0, 5],
    ]);
    expect(heard.onCuts).toHaveBeenCalledExactlyOnceWith([
      { at: 412, hidden: 3, shown: 2 },
      { at: 900, hidden: 0, shown: 5 },
    ]);
    // A report of an older chat says only what is below: one figure stands above its first place.
    cuts([
      [412, 2],
      [900, 0],
    ]);
    expect(heard.onCuts).toHaveBeenLastCalledWith([
      { at: 412, hidden: 2, shown: 1 },
      { at: 900, hidden: 0, shown: 3 },
    ]);
    for (const bad of [
      'all',
      [[0, 1]],
      [[412, -1]],
      [[412, 1.5]],
      [['412', 1]],
      [[412, 1, -1]],
      [[412, 1, 0.5]],
      [
        [900, 1],
        [412, 0],
      ],
      [
        [412, 1, 1],
        [900, 0],
      ],
      [
        [412, 1, 2],
        [900, 0, 1],
      ],
      [
        [412, 0, 2],
        [900, 1, 2],
      ],
      [[30_000, 0]],
      Array.from({ length: 201 }, (_, i) => [i + 1, 0]),
    ])
      cuts(bad);
    cuts([[412, 2]], 2);
    expect(heard.onCuts).toHaveBeenCalledTimes(2);
  });

  it('gives the panel the scroll position at most every 100ms, the last one included', () => {
    vi.useFakeTimers({ now: 10_000 });
    const frame = addFrame();
    const heard = handlers({ place: 'panel' });
    registerFrame(frame, heard);
    const at = (top: unknown, left: unknown = 0) =>
      say(frame, { type: PREVIEW_SCROLL_MESSAGE_TYPE, top, left });
    for (const bad of [-1, NaN, Infinity, '9']) at(bad);
    expect(heard.onScroll).not.toHaveBeenCalled();
    at(10);
    at(20);
    at(30);
    expect(vi.mocked(heard.onScroll!).mock.calls).toEqual([[{ top: 10, left: 0 }]]);
    vi.advanceTimersByTime(100);
    expect(heard.onScroll).toHaveBeenLastCalledWith({ top: 30, left: 0 });
    expect(heard.onScroll).toHaveBeenCalledTimes(2);

    const inChat = addFrame();
    const chat = handlers({ place: 'chat' });
    registerFrame(inChat, chat);
    say(inChat, { type: PREVIEW_SCROLL_MESSAGE_TYPE, top: 5, left: 0 });
    vi.advanceTimersByTime(200);
    expect(chat.onScroll).not.toHaveBeenCalled();
  });
});

describe('acceptFrameDraft', () => {
  const NOW = 50_000;
  const ready = (extra: Partial<FrameHandlers> = {}) => {
    const frame = addFrame();
    registerFrame(frame, handlers(extra));
    frame.focus();
    expect(document.activeElement).toBe(frame);
    return frame;
  };

  it('takes a draft from a focused, used figure in a live chat', () => {
    expect(acceptFrameDraft(ready(), draft(), undefined, NOW)).toBe('Compare these two groups.');
  });

  // Each condition is broken alone: everything else is as in the test above.
  it.each<[string, (frame: HTMLIFrameElement) => void]>([
    ['the window is not focused', () => vi.mocked(document.hasFocus).mockReturnValue(false)],
    ['focus is elsewhere', (frame) => frame.blur()],
    ['nobody has just used the page', () => (active = false)],
    ['the frame is inert', (frame) => frame.setAttribute('inert', '')],
    ['a box around it is inert', (frame) => frame.parentElement!.setAttribute('inert', '')],
  ])('refuses when %s', (_why, spoil) => {
    const frame = ready();
    spoil(frame);
    expect(acceptFrameDraft(frame, draft(), undefined, NOW)).toBeNull();
    document.body.removeAttribute('inert');
  });

  it('refuses when this version takes no drafts, in the panel, or from a stranger', () => {
    expect(acceptFrameDraft(ready({ onDraft: undefined }), draft(), undefined, NOW)).toBeNull();
    expect(acceptFrameDraft(ready({ place: 'panel' }), draft(), undefined, NOW)).toBeNull();
    const stranger = addFrame();
    stranger.focus();
    expect(acceptFrameDraft(stranger, draft(), undefined, NOW)).toBeNull();
  });

  it.each([
    ['no version', { text: 'a' }],
    ['another version', { v: 2, text: 'a' }],
    ['no text', { v: 1 }],
    ['text that is not a string', { v: 1, text: ['a'] }],
    ['nothing written', { v: 1, text: '' }],
    ['only spaces', { v: 1, text: ' \n ' }],
    ['too much text', { v: 1, text: 'a'.repeat(2001) }],
    ['nothing', null],
  ])('refuses %s', (_why, data) => {
    expect(acceptFrameDraft(ready(), data, undefined, NOW)).toBeNull();
  });

  it('refuses a second within a second, and the same words again later', () => {
    const frame = ready();
    const last = { at: NOW, text: 'one' };
    expect(acceptFrameDraft(frame, draft('two'), last, NOW + 999)).toBeNull();
    expect(acceptFrameDraft(frame, draft('two'), last, NOW + 1000)).toBe('two');
    expect(acceptFrameDraft(frame, draft('one'), last, NOW + 60_000)).toBeNull();
  });

  it('is asked by the listener, whose memory a reload does not clear', () => {
    vi.useFakeTimers({ now: NOW });
    const heard = handlers();
    const frame = addFrame();
    registerFrame(frame, heard);
    frame.focus();
    say(frame, draft('one'));
    registerFrame(frame, heard);
    say(frame, draft('two'));
    expect(vi.mocked(heard.onDraft!).mock.calls).toEqual([['one']]);
    vi.advanceTimersByTime(1000);
    say(frame, draft('two'));
    expect(vi.mocked(heard.onDraft!).mock.calls).toEqual([['one'], ['two']]);
  });
});

describe('what the host asks of a figure', () => {
  const ask = (frame: HTMLIFrameElement) =>
    vi.spyOn(frame.contentWindow!, 'postMessage').mockImplementation(() => {});
  const PNG = `data:image/png;base64,${btoa('\x89PNG\r\n\x1a\n rest')}`;

  it('says nothing to a frame it does not know', async () => {
    const frame = addFrame();
    const posted = ask(frame);
    figureDo(frame, 'table');
    await expect(figureFile(frame, 'png')).resolves.toBeNull();
    expect(posted).not.toHaveBeenCalled();
  });

  it('takes a file once, from the frame it asked, of the kind it asked for', async () => {
    const frame = addFrame();
    const other = addFrame();
    registerFrame(frame, handlers());
    registerFrame(other, handlers());
    const posted = ask(frame);
    const answer = figureFile(frame, 'png');
    const { id } = posted.mock.calls[0][0] as { id: string };
    expect(posted.mock.calls[0][0]).toMatchObject({ type: 'biorouter-figure-do', v: 1, do: 'png' });
    const file = { type: 'biorouter-figure-file', v: 1, id, kind: 'png', data: PNG };
    say(other, file);
    say(frame, { ...file, kind: 'svg' });
    say(frame, { ...file, id: 'r999' });
    say(frame, file);
    say(frame, { ...file, data: 'data:image/png;base64,AAAA' });
    await expect(answer).resolves.toBe(PNG);
  });

  it('copy is answered as text', async () => {
    const frame = addFrame();
    registerFrame(frame, handlers());
    const posted = ask(frame);
    const answer = figureFile(frame, 'copy');
    const { id } = posted.mock.calls[0][0] as { id: string };
    say(frame, { type: 'biorouter-figure-file', v: 1, id, kind: 'text', data: 'a\tb' });
    await expect(answer).resolves.toBe('a\tb');
  });

  it('gives up after eight seconds, and an answer after that is nothing', async () => {
    vi.useFakeTimers();
    const frame = addFrame();
    registerFrame(frame, handlers());
    const posted = ask(frame);
    const answer = figureFile(frame, 'png');
    const { id } = posted.mock.calls[0][0] as { id: string };
    vi.advanceTimersByTime(FIGURE_FILE_WAIT_MS);
    say(frame, { type: 'biorouter-figure-file', v: 1, id, kind: 'png', data: PNG });
    await expect(answer).resolves.toBeNull();
  });
});

describe('trustedFigureFile', () => {
  const svg = (inside: string, attributes = '') =>
    `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"${attributes}>${inside}</svg>`;

  it('takes what a figure writes', () => {
    for (const file of [
      svg('<title>Dose</title><rect width="4" height="4" fill="#fff"/>'),
      svg('<defs><clipPath id="a"/></defs><g clip-path="url(#a)"><use href="#b"/></g>'),
      svg('<image href="data:image/png;base64,AAAA"/>'),
      svg('<style>@font-face{font-family:A;src:url(data:font/woff2;base64,AAAA)}</style>'),
      `<!-- drawn by Biorouter -->${svg('<text style="font-size:12px">a</text>')}`,
    ]) {
      expect([file, trustedFigureFile('svg', file)]).toEqual([file, true]);
    }
  });

  it.each([
    ['a script', '<script>1</script>'],
    ['foreign content', '<foreignObject/>'],
    ['an event handler', '<rect onload="1"/>'],
    ['a link out', '<a href="https://x.test/"><rect/></a>'],
    ['an xlink out', '<use xlink:href="https://x.test/a.svg#b"/>'],
    ['a javascript link', '<a href="javascript:1"/>'],
    ['another kind of data', '<image href="data:image/svg+xml,x"/>'],
    ['a picture out', '<rect fill="url(https://x.test/#a)"/>'],
    ['a style out', '<rect style="fill:url(&quot;https://x.test/a&quot;)"/>'],
    ['an escaped address', '<rect style="fill:\\75 rl(https://x.test/a)"/>'],
    ['a sheet', '<style>@import "https://x.test/a.css"</style>'],
    ['an escaped sheet', '<style>@\\69mport "https://x.test/a.css"</style>'],
    ['a picture by name', '<style>a{background:image-set("https://x.test/a" 1x)}</style>'],
    [
      'an address between two strings',
      '<style>a{content:"/*";fill:url(https://x.test/a);content:"*/"}</style>',
    ],
    ['an animated link', '<a href="#a"><set attributeName="href" to="https://x.test/"/></a>'],
    ['a page element', '<img xmlns="http://www.w3.org/1999/xhtml" src="https://x.test/a"/>'],
  ])('refuses %s', (_why, inside) => {
    expect(trustedFigureFile('svg', svg(inside))).toBe(false);
  });

  it('refuses what is around the drawing, and what is not one', () => {
    for (const file of [
      `<!DOCTYPE svg SYSTEM "https://x.test/a.dtd">${svg('')}`,
      `<?xml-stylesheet href="https://x.test/a.css"?>${svg('')}`,
      svg('<rect/>', ' xml:base="https://x.test/"'),
      '<html/>',
      'not xml',
      '',
      svg(`<text>${'a'.repeat(10_000_000)}</text>`),
      null,
    ]) {
      expect(trustedFigureFile('svg', file)).toBe(false);
    }
  });

  it('takes a PNG by its first bytes, and text by its size', () => {
    expect(trustedFigureFile('png', `data:image/png;base64,${btoa('\x89PNG\r\n\x1a\nabc')}`)).toBe(
      true
    );
    expect(trustedFigureFile('png', `data:image/png;base64,${btoa('GIF89a abcdef')}`)).toBe(false);
    expect(trustedFigureFile('png', 'data:image/png;base64,***')).toBe(false);
    expect(trustedFigureFile('png', `data:image/svg+xml;base64,${btoa('\x89PNG')}`)).toBe(false);
    expect(trustedFigureFile('text', 'a'.repeat(2_000_000))).toBe(true);
    expect(trustedFigureFile('text', 'a'.repeat(2_000_001))).toBe(false);
    expect(trustedFigureFile('text', { toString: () => 'a' })).toBe(false);
  });
});
