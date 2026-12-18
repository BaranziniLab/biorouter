import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { THEME_FAMILIES } from '../../contexts/ThemeContext';
import { PREVIEW_CENTRING_INSTALL } from '../../utils/previewCentring';
import { PREVIEW_SCROLL_MESSAGE_TYPE } from '../../utils/previewSize';
import {
  HOST_CHROME_CSS,
  buildFrameDocument,
  documentMode,
  frameRuntime,
  lockedTheme,
  openInBrowser,
  prepareFrameHtml,
  preparedFrameHtml,
  resetPreparedFrameHtmlForTests,
  withFrameHost,
  type FrameHost,
} from './frameDocument';

const host = (extra: Partial<FrameHost> = {}): FrameHost => ({
  mode: 'light',
  family: 'parchment',
  scale: 1.07,
  place: 'panel',
  ...extra,
});

const FIGURE =
  '<!DOCTYPE html><html><head><script>window.__BR_VIZ_STYLE__={};</script></head><body></body></html>';
const LEGACY =
  '<!DOCTYPE html><html><head><script>/*common*/window.BioRouterViz={};</script></head><body><div class="viz-root"></div></body></html>';
const PAGE = '<!doctype html><html><head></head><body>hi</body></html>';

/** The host script's values, as the document's own code would read them. */
function globals(html: string): Record<string, unknown> {
  const script = /<head[^>]*><script>([\s\S]*?)<\/script>/.exec(html)![1];
  const window: Record<string, unknown> = { addEventListener: vi.fn() };
  new Function('window', script)(window);
  return window;
}

describe('what a document carries', () => {
  it('tells the shared runtime, a stored figure and any other page apart', () => {
    expect(frameRuntime(FIGURE)).toBe('figure');
    expect(frameRuntime(LEGACY)).toBe('legacy');
    expect(frameRuntime(PAGE)).toBe('none');
    expect(frameRuntime('<p>BioRouterVizard</p>')).toBe('none');
  });

  it('reads a locked theme only from an assignment of its own', () => {
    const locked = LEGACY.replace('/*common*/', 'window.__BR_VIZ_THEME__="dark";');
    expect(lockedTheme(locked)).toBe('dark');
    expect(documentMode(locked, 'light')).toBe('dark');
    // A report's runtime spells the name to hand its own theme to its panels.
    const passes = LEGACY.replace('/*common*/', `'<script>window.__BR_VIZ_THEME__=' + theme;`);
    expect(lockedTheme(passes)).toBeNull();
    expect(documentMode(passes, 'light')).toBe('light');
  });
});

describe('withFrameHost', () => {
  it('writes the host values first, before any script of the document', () => {
    for (const family of THEME_FAMILIES) {
      for (const mode of ['light', 'dark'] as const) {
        const out = withFrameHost(LEGACY, host({ family, mode }));
        expect(out.startsWith('<!DOCTYPE html><head><script>window.__BR_VIZ_HOST')).toBe(true);
        expect(out.indexOf('__BR_VIZ_HOST_THEME__')).toBeLessThan(out.indexOf('/*common*/'));
        expect(globals(out)).toMatchObject({
          __BR_VIZ_HOST_THEME__: mode,
          __BR_VIZ_HOST_FAMILY__: family,
          __BR_VIZ_HOST_SCALE__: 1.07,
          __BR_VIZ_HOST_PLACE__: 'panel',
        });
      }
    }
  });

  it('writes into the one head, whether the document has its own or none', () => {
    for (const html of [
      '<html lang="en"><body>a</body></html>',
      '<!doctype html><p>a</p>',
      '<!doctype html><html lang="en"><head><title>T</title></head><body class="b">a</body></html>',
    ]) {
      const page = new DOMParser().parseFromString(withFrameHost(html, host()), 'text/html');
      const own = new DOMParser().parseFromString(html, 'text/html');
      expect(page.head.firstElementChild?.textContent).toContain('__BR_VIZ_HOST_THEME__');
      page.head.firstElementChild?.remove();
      expect(page.documentElement.outerHTML).toBe(own.documentElement.outerHTML);
      expect(page.compatMode).toBe(own.compatMode);
    }
  });

  it('writes only values it knows', () => {
    const out = withFrameHost(
      FIGURE,
      host({
        mode: 'blue' as never,
        family: '"</script><script>alert(1)//' as never,
        scale: 4,
        place: 'window' as never,
        quick: ['larger', 'wild' as never],
      })
    );
    expect(globals(out)).toMatchObject({
      __BR_VIZ_HOST_THEME__: 'light',
      __BR_VIZ_HOST_FAMILY__: 'parchment',
      __BR_VIZ_HOST_SCALE__: 1,
      __BR_VIZ_HOST_PLACE__: 'page',
      __BR_VIZ_HOST_LOOK__: ['larger'],
    });
    expect(out).not.toContain('alert(1)');
  });

  it('offers Ask and guards the wheel only in the chat', () => {
    const chat = globals(withFrameHost(FIGURE, host({ place: 'chat', ask: true })));
    expect(chat.__BR_VIZ_HOST_ASK__).toBe(true);
    expect(chat.addEventListener).toHaveBeenCalledWith('wheel', expect.any(Function), {
      capture: true,
      passive: true,
    });
    const replay = globals(withFrameHost(FIGURE, host({ place: 'chat' })));
    expect('__BR_VIZ_HOST_ASK__' in replay).toBe(false);
    const panel = globals(withFrameHost(FIGURE, host({ ask: true })));
    expect('__BR_VIZ_HOST_ASK__' in panel).toBe(false);
    expect(panel.addEventListener).not.toHaveBeenCalled();
    expect('__BR_VIZ_HOST_LOOK__' in panel).toBe(false);
  });

  it('lets Ctrl or Cmd with the wheel reach the page, and nothing else', () => {
    const listener = vi.mocked(
      globals(withFrameHost(FIGURE, host({ place: 'chat' }))).addEventListener as () => void
    ).mock.calls[0] as unknown as [string, (event: unknown) => void];
    const wheel = (keys: object) => {
      const event = { ctrlKey: false, metaKey: false, ...keys, stopImmediatePropagation: vi.fn() };
      listener[1](event);
      return event.stopImmediatePropagation.mock.calls.length;
    };
    expect(wheel({})).toBe(1);
    expect(wheel({ ctrlKey: true })).toBe(0);
    expect(wheel({ metaKey: true })).toBe(0);
  });

  it('takes the card off a stored figure, and only there', () => {
    const stored = withFrameHost(LEGACY, host({ mode: 'dark' }));
    expect(stored).toContain(HOST_CHROME_CSS);
    expect(stored).toContain(':root{color-scheme:dark}');
    expect(stored).toContain('html,body{background:transparent!important}');
    for (const other of [
      withFrameHost(FIGURE, host()),
      withFrameHost(PAGE, host()),
      // In the browser it is a page of its own and keeps its card.
      withFrameHost(LEGACY, host({ place: 'page' })),
    ]) {
      expect(other).not.toContain(HOST_CHROME_CSS);
    }
  });

  it('leaves a report that locked the other theme on its own ground', () => {
    const locked = LEGACY.replace('/*common*/', 'window.__BR_VIZ_THEME__="dark";');
    const light = withFrameHost(locked, host());
    expect(light).toContain(':root{color-scheme:dark}');
    expect(light).not.toContain('html,body{background:transparent!important}');
    expect(withFrameHost(locked, host({ mode: 'dark' }))).toContain(
      'html,body{background:transparent!important}'
    );
  });

  it('hides the title only where the host shows one', () => {
    const hides = /\.report-title\{display:none!important\}/;
    for (const html of [FIGURE, LEGACY]) {
      expect(withFrameHost(html, host({ hideTitle: true }))).toMatch(hides);
      expect(withFrameHost(html, host())).not.toMatch(hides);
      expect(withFrameHost(html, host({ hideTitle: true, place: 'page' }))).not.toMatch(hides);
    }
    expect(withFrameHost(PAGE, host({ hideTitle: true }))).not.toMatch(hides);
  });

  it('lets a tall figure scroll in the panel, whose frame is the height of the panel', () => {
    const scrolls = 'html.fig-hosted body{overflow:visible!important;padding:24px!important}';
    expect(withFrameHost(FIGURE, host())).toContain(scrolls);
    expect(withFrameHost(FIGURE, host({ place: 'chat' }))).not.toContain(scrolls);
  });
});

describe('buildFrameDocument', () => {
  it('holds one policy, and keeps the runtime ahead of the document', () => {
    const { srcDoc } = buildFrameDocument({ html: LEGACY, host: host() });
    expect(srcDoc.match(/http-equiv="Content-Security-Policy"/gi)).toHaveLength(1);
    expect(srcDoc.indexOf('biorouter-preview-size')).toBeLessThan(srcDoc.indexOf('/*common*/'));
  });

  it('lets only its own scripts run in a page of a document, by a nonce of that page', () => {
    const build = () => buildFrameDocument({ html: PAGE, host: host(), inert: true }).srcDoc;
    const [first, second] = [build(), build()];
    const nonce = (srcDoc: string) => /script-src 'nonce-([0-9a-f]{32})'/.exec(srcDoc)?.[1];
    expect(first.match(/<script[^>]*>/g)).toEqual(
      Array.from({ length: 2 }, () => `<script nonce="${nonce(first)}">`)
    );
    expect(first).not.toMatch(/script-src[^;"]*unsafe/);
    expect(first).toContain("default-src 'none'");
    expect(nonce(second)).not.toBe(nonce(first));
    expect(buildFrameDocument({ html: PAGE, host: host() }).srcDoc).not.toContain('nonce');
  });

  it('centres a page or a stored figure, never a figure that fills its frame', () => {
    const centred = (html: string) =>
      buildFrameDocument({ html, host: host() }).srcDoc.includes(PREVIEW_CENTRING_INSTALL);
    expect([PAGE, LEGACY, FIGURE].map(centred)).toEqual([true, true, false]);
  });

  it('answers a rendered review only for a file with a path and a revision', () => {
    const reviewed = buildFrameDocument({
      html: PAGE,
      host: host(),
      review: { path: '/work/a.html', revision: 'r1' },
    });
    expect(reviewed.documentId).toBeTruthy();
    expect(reviewed.srcDoc).toContain(reviewed.documentId!);
    const tracked = buildFrameDocument({ html: PAGE, host: host(), review: {} });
    expect(tracked.documentId).toBeUndefined();
    expect(tracked.srcDoc).toContain('biorouter-artifact-dirty');
    const figure = buildFrameDocument({ html: FIGURE, host: host() });
    expect(figure.srcDoc).not.toContain('biorouter-artifact-dirty');
  });

  it('reports the scroll position only when asked', () => {
    const build = (scroll?: object) => buildFrameDocument({ html: FIGURE, host: host(), scroll });
    expect(build({}).srcDoc).toContain(PREVIEW_SCROLL_MESSAGE_TYPE);
    expect(build().srcDoc).not.toContain(PREVIEW_SCROLL_MESSAGE_TYPE);
  });
});

describe('prepareFrameHtml', () => {
  const prepareArtifactHtml = vi.fn(async ({ html }: { html: string }) => ({ html: `${html}!` }));
  beforeEach(() => {
    resetPreparedFrameHtmlForTests();
    prepareArtifactHtml.mockClear();
    vi.stubGlobal('electron', { prepareArtifactHtml });
  });
  afterEach(() => vi.unstubAllGlobals());

  it('prepares a document once, and again when its text changes at the same length', async () => {
    await expect(prepareFrameHtml('fig:a', 'one')).resolves.toBe('one!');
    await expect(prepareFrameHtml('fig:a', 'one')).resolves.toBe('one!');
    expect(prepareArtifactHtml).toHaveBeenCalledTimes(1);
    expect(preparedFrameHtml('fig:a', 'one')).toBe('one!');
    expect(preparedFrameHtml('fig:a', 'two')).toBeUndefined();
    await expect(prepareFrameHtml('fig:a', 'two')).resolves.toBe('two!');
  });

  it('keeps the newest eight', async () => {
    for (let i = 0; i < 8; i += 1) await prepareFrameHtml(`fig:${i}`, 'x');
    await prepareFrameHtml('fig:0', 'x');
    await prepareFrameHtml('fig:8', 'x');
    expect(preparedFrameHtml('fig:0', 'x')).toBe('x!');
    expect(preparedFrameHtml('fig:1', 'x')).toBeUndefined();
  });

  it('keeps the raw document when preparing fails', async () => {
    prepareArtifactHtml.mockRejectedValueOnce(new Error('no'));
    await expect(prepareFrameHtml('fig:a', 'one')).resolves.toBe('one');
  });
});

describe('openInBrowser', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('sends the same page with its place, its title, its theme and its looks', async () => {
    const openArtifactInBrowser = vi.fn(async (_: { html: string }) => ({ ok: true }));
    vi.stubGlobal('electron', { openArtifactInBrowser });
    const look = { mode: 'dark', family: 'alma-mater', scale: 1.15 } as const;
    await openInBrowser({ html: LEGACY, title: 'Dose', look, quick: ['larger'] });
    const { html } = openArtifactInBrowser.mock.calls[0][0];
    expect(openArtifactInBrowser).toHaveBeenCalledExactlyOnceWith({
      html: withFrameHost(LEGACY, { ...look, quick: ['larger'], place: 'page' }),
      title: 'Dose',
      theme: 'dark',
    });
    expect(html).toContain('window.__BR_VIZ_HOST_LOOK__=["larger"];');
  });
});
