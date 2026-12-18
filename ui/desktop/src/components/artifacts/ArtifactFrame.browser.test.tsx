// @vitest-environment node
/**
 * The artifact frame in a real browser: what the element is, what its document is
 * told, and what shows through it. jsdom draws nothing and runs no sandboxed
 * document, so none of this can be asked there.
 *
 * The page behind the frame is a colour no document uses, so a pixel of it inside
 * the frame is proof the frame is transparent. Two documents are drawn: the parts
 * of the runtime stored with figures and reports in old chats, and the crate's
 * own shared figure script, read from where Rust reads it.
 */
import { readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const HERE = dirname(fileURLToPath(import.meta.url));
const FIGURE_DIR = resolve(HERE, '../../../../../crates/biorouter-mcp/src/autovisualiser/figure');
const HOST = 'http://artifact-frame.test/';
const GROUND = [12, 200, 90];

const FAMILIES = ['parchment', 'alma-mater', 'roche-limit'] as const;
const MODES = ['light', 'dark'] as const;
const SIZES = { small: 1, standard: 1.07, large: 1.15 } as const;
type Size = keyof typeof SIZES;

/** What a stored figure carries, cut to what the host changes: theme, card, title, size. */
const STORED = (body = '<svg id="chart" width="400" height="240"></svg>') =>
  `<!DOCTYPE html><html lang="en"><head><meta charset="UTF-8"><title>Box Plot</title><script>
(function () {
  var dark = window.__BR_VIZ_HOST_THEME__ === 'dark';
  var root = document.documentElement;
  root.style.setProperty('--bg', dark ? '#1b1b19' : '#ffffff');
  root.style.setProperty('--text', dark ? '#f4f0e6' : '#2a2520');
  window.BioRouterViz = { theme: dark ? 'dark' : 'light' };
})();</script><style>
html,body{margin:0;background:var(--bg);color:var(--text)}
.viz-root{max-width:900px;margin:24px auto;padding:0 24px}
.container{background:#fff;border:1px solid #ccc;border-radius:12px;padding:24px;box-shadow:0 2px 8px #0003}
.header h1{font-size:20px;margin:0 0 12px}</style></head><body><div class="viz-root"><div class="container">
<div class="header"><h1 id="title">Box Plot</h1></div>${body}</div></div></body></html>`;

const read = (name: string) => readFileSync(resolve(FIGURE_DIR, name), 'utf8');
const inScript = (text: string) => text.replace(/<\/script/gi, '<\\/script');
/** A figure drawn by the shared script, as Rust writes it in place of `{{FIGURE}}`. */
const FIGURE = (script: string) =>
  `<!doctype html><html><head><script>${[
    `window.__BR_VIZ_TEXT__={"title":"Dose"};`,
    `window.__BR_VIZ_STYLE__=${read('figure-style.json')};`,
    read('figure-core.mjs').replace('export const figureCore', 'const figureCore'),
    read('figure.js'),
    `document.head.append(Object.assign(document.createElement('style'),{textContent:${JSON.stringify(read('figure.css'))}}));`,
  ]
    .map(inScript)
    .join('\n')}</script></head><body><main></main><script>${script}</script></body></html>`;

const entry = `
import { StrictMode, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { setFontSize } from '../../hooks/useFontSize';
import { ArtifactFrame } from './ArtifactFrame';

let root;
window.heard = [];
const hear = (name) => (value) => window.heard.push([name, value]);
function Host({ html, place, width, height, hideTitle, draft }) {
  const [tall, setTall] = useState(height);
  const at = useRef(undefined);
  const frame = useRef(null);
  window.handle = frame;
  return (
    <div style={{ width, height: place === 'chat' ? tall : height }}>
      <ArtifactFrame ref={frame} artifactKey="test" title="Dose" html={html} prepared place={place}
        hideTitle={Boolean(hideTitle)} description="A dose curve."
        onHeight={(px) => { hear('height')(px); if (place === 'chat') setTall(px); }}
        onError={hear('error')} onFigureState={hear('state')}
        onDraft={draft ? hear('draft') : undefined}
        initialScroll={at.current}
        onScroll={(to) => { at.current = to; hear('scroll')(to); }} />
    </div>
  );
}
window.mount = (props) => {
  root?.unmount();
  window.heard.length = 0;
  root = createRoot(document.getElementById('root'));
  root.render(<StrictMode><ThemeProvider><Host {...props} /></ThemeProvider></StrictMode>);
};
window.setTextSize = setFontSize;
`;

const inlineAssets: Plugin = {
  name: 'inline-assets',
  setup(api) {
    api.onResolve({ filter: /\?url&inline$/ }, ({ path, resolveDir }) => ({
      path: resolve(resolveDir, path.replace(/\?.*$/, '')),
      namespace: 'inline',
    }));
    api.onLoad({ filter: /.*/, namespace: 'inline' }, async ({ path }) => ({
      contents: await readFile(path),
      loader: 'dataurl',
    }));
  },
};

async function launch(): Promise<Browser | undefined> {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // Try the next installed browser.
    }
  }
  return undefined;
}

let browser: Browser | undefined;
let bundle = '';
beforeAll(async () => {
  browser = await launch();
  if (!browser) return;
  const built = await build({
    stdin: { contents: entry, loader: 'tsx', resolveDir: HERE },
    bundle: true,
    write: false,
    jsx: 'automatic',
    platform: 'browser',
    define: { 'process.env.NODE_ENV': '"development"' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    plugins: [inlineAssets],
    logLevel: 'silent',
  });
  bundle = built.outputFiles[0].text;
});
afterAll(async () => {
  await browser?.close();
});

interface Look {
  family?: (typeof FAMILIES)[number];
  mode?: (typeof MODES)[number];
  size?: Size;
}

async function open({ family = 'parchment', mode = 'light', size = 'standard' }: Look = {}) {
  const context = await browser!.newContext({
    viewport: { width: 900, height: 700 },
    reducedMotion: 'reduce',
  });
  const page = await context.newPage();
  await page.addInitScript(
    ([theme, chosen, text]) => {
      if (location.hostname !== 'artifact-frame.test') return;
      localStorage.setItem('use_system_theme', 'false');
      localStorage.setItem('theme', theme);
      localStorage.setItem('theme_family', chosen);
      localStorage.setItem('biorouter:text-size', text);
    },
    [mode, family, size] as const
  );
  await page.route('**/*', (route) =>
    route.request().url() === HOST
      ? route.fulfill({
          contentType: 'text/html',
          body: `<!doctype html><style>
            body { margin: 0; background: rgb(${GROUND.join(' ')}); }
            iframe { display: block; border: 0; width: 100%; height: 100%; }
            .bg-white { background: #fff; }
          </style><div id="root"></div>`,
        })
      : route.abort()
  );
  await page.goto(HOST);
  await page.addScriptTag({ content: bundle });
  return page;
}

async function mount(page: Page, props: Record<string, unknown>): Promise<Frame> {
  await page.evaluate((given) => (window as never as { mount(p: unknown): void }).mount(given), {
    width: 700,
    height: 400,
    ...props,
  });
  const element = page.locator('iframe[data-loaded="true"]');
  await element.waitFor();
  const frame = (await (await element.elementHandle())!.contentFrame())!;
  // `load` comes before the first paint, and a frame that has not painted shows the ground
  // behind it, which is just what several tests look for.
  await frame.evaluate(
    () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
  );
  return frame;
}

const heard = (page: Page, name: string) =>
  page.evaluate(
    (wanted) =>
      (window as never as { heard: [string, unknown][] }).heard
        .filter(([kind]) => kind === wanted)
        .map(([, value]) => value),
    name
  );

/** The colour at a point of the page, read back from a screenshot of it. */
async function pixel(page: Page, x: number, y: number) {
  const shot = await page.screenshot({ clip: { x, y, width: 1, height: 1 } });
  return page.evaluate(async (data) => {
    const image = new Image();
    image.src = `data:image/png;base64,${data}`;
    await image.decode();
    const canvas = document.createElement('canvas');
    const pen = canvas.getContext('2d')!;
    pen.drawImage(image, 0, 0);
    return [...pen.getImageData(0, 0, 1, 1).data.slice(0, 3)];
  }, shot.toString('base64'));
}

const hostValues = (frame: Frame) =>
  frame.evaluate(() => {
    const given = window as never as Record<string, unknown>;
    return [
      given.__BR_VIZ_HOST_THEME__,
      given.__BR_VIZ_HOST_FAMILY__,
      given.__BR_VIZ_HOST_SCALE__,
      given.__BR_VIZ_HOST_PLACE__,
    ];
  });

const DRAW = `document.querySelector('main').innerHTML='<div style="height:260px">plot</div>'`;

describe('ArtifactFrame', () => {
  it('is one sandboxed srcdoc frame, with nothing else granted', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    await mount(page, { html: STORED(), place: 'panel' });
    const attributes = await page
      .locator('iframe')
      .evaluate((frame) =>
        Object.fromEntries([...frame.attributes].map(({ name, value }) => [name, value]))
      );
    expect(attributes).toMatchObject({
      name: 'biorouter-artifact-preview',
      sandbox: 'allow-scripts allow-downloads',
      'aria-label': 'Dose',
      'aria-description': 'A dose curve.',
      'data-place': 'panel',
      'data-loaded': 'true',
    });
    for (const absent of ['src', 'allow', 'allowfullscreen', 'referrerpolicy', 'title']) {
      expect(attributes).not.toHaveProperty(absent);
    }
    expect(attributes).not.toHaveProperty('scrolling');
    await mount(page, { html: STORED(), place: 'chat' });
    await expect(page.locator('iframe').getAttribute('scrolling')).resolves.toBe('no');
    await page.context().close();
  });

  const looks = FAMILIES.flatMap((family) =>
    MODES.flatMap((mode) => (Object.keys(SIZES) as Size[]).map((size) => ({ family, mode, size })))
  );

  it.each(looks)(
    'shows a stored and a new figure on the ground behind them: $family, $mode, $size',
    async (look) => {
      if (!browser) return;
      const page = await open(look);
      const expected = [look.mode, look.family, SIZES[look.size]];

      // A figure from an old chat: the right theme, no card and no page of its own.
      const stored = await mount(page, { html: STORED(), place: 'panel' });
      await expect(hostValues(stored)).resolves.toEqual([...expected, 'panel']);
      const drawn = await stored.evaluate(() => {
        const card = getComputedStyle(document.querySelector('.container')!);
        return {
          scheme: getComputedStyle(document.documentElement).colorScheme,
          ink: getComputedStyle(document.body).color,
          card: [card.backgroundColor, card.borderTopWidth, card.boxShadow],
          titled: getComputedStyle(document.querySelector('h1')!).display !== 'none',
          left: document.querySelector('.container')!.getBoundingClientRect().left,
        };
      });
      expect(drawn).toEqual({
        scheme: look.mode,
        ink: look.mode === 'dark' ? 'rgb(244, 240, 230)' : 'rgb(42, 37, 32)',
        card: ['rgba(0, 0, 0, 0)', '0px', 'none'],
        titled: true,
        left: 24,
      });
      const element = page.locator('iframe');
      await expect(element.evaluate((frame) => getComputedStyle(frame).colorScheme)).resolves.toBe(
        look.mode
      );
      await expect(pixel(page, 4, 4)).resolves.toEqual(GROUND);
      await expect(pixel(page, 400, 380)).resolves.toEqual(GROUND);

      // A new figure, in the panel and in the chat, whose box is as tall as it says.
      for (const place of ['panel', 'chat'] as const) {
        const figure = await mount(page, { html: FIGURE(DRAW), place });
        await expect(hostValues(figure)).resolves.toEqual([...expected, place]);
        await expect(
          figure.evaluate(() => getComputedStyle(document.documentElement).colorScheme)
        ).resolves.toBe(look.mode);
        await expect(
          element.evaluate((frame) => getComputedStyle(frame).colorScheme)
        ).resolves.toBe(look.mode);
        await expect(pixel(page, 2, 2)).resolves.toEqual(GROUND);
        // Its own upright and italic faces, which the document's policy must let in.
        const fonts = await figure.evaluate(async () => {
          await document.fonts.load('14px "Schibsted Grotesk"');
          await document.fonts.load('italic 14px "Schibsted Grotesk"');
          return [...document.fonts].map((face) => `${face.style} ${face.status}`).sort();
        });
        expect(fonts).toEqual(
          look.family === 'alma-mater' ? [] : ['italic loaded', 'normal loaded']
        );
      }
      await expect.poll(() => heard(page, 'height').then((all) => all.length)).toBeGreaterThan(0);
      const height = (await heard(page, 'height')).pop() as number;
      await expect
        .poll(() => element.evaluate((frame) => frame.getBoundingClientRect().height))
        .toBe(height);
      const chat = (await (await element.elementHandle())!.contentFrame())!;
      const bottom = await chat.evaluate(
        () => document.querySelector('main')!.getBoundingClientRect().bottom
      );
      expect(height).toBeGreaterThanOrEqual(Math.floor(bottom));
      expect(height - bottom).toBeLessThan(40);
      await page.context().close();
    }
  );

  it('keeps a page with no runtime on white, and a locked report on its own ground', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open({ mode: 'dark' });
    await mount(page, {
      html: '<!doctype html><html><head></head><body></body></html>',
      place: 'panel',
    });
    expect(await page.locator('iframe').getAttribute('class')).toContain('bg-white');
    await expect.poll(() => pixel(page, 4, 4)).toEqual([255, 255, 255]);
    // A page that says it is dark draws on the dark ground the browser gives it. With
    // the app's own scheme on the frame it would show through to the white, text and all.
    await mount(page, {
      html: '<!doctype html><html><head><style>:root{color-scheme:dark}</style></head><body>Notes</body></html>',
      place: 'panel',
    });
    await expect.poll(async () => (await pixel(page, 4, 300))[0]).toBeLessThan(60);
    const locked = STORED().replace(
      "window.__BR_VIZ_HOST_THEME__ === 'dark'",
      "(window.__BR_VIZ_THEME__='light') === 'dark'"
    );
    await mount(page, { html: locked, place: 'panel' });
    await expect(
      page.locator('iframe').evaluate((frame) => getComputedStyle(frame).colorScheme)
    ).resolves.toBe('light');
    await expect.poll(() => pixel(page, 4, 4)).toEqual([255, 255, 255]);
    await page.context().close();
  });

  it('draws the figures inside a stored report on the report, in dark too', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open({ mode: 'dark' });
    const inner = `<!doctype html><html><head><style>html,body{margin:0;background:transparent}
      i{display:block;width:40px;height:40px;background:rgb(200 10 10)}</style></head><body><i></i></body></html>`;
    const report = STORED()
      .replace('<div class="viz-root">', '<div class="report" id="report">')
      .replace(
        '</body>',
        `<script>
          var frame = document.createElement('iframe');
          frame.setAttribute('sandbox', 'allow-scripts');
          frame.style.cssText = 'position:absolute;left:300px;top:200px;width:200px;height:100px;border:0';
          frame.srcdoc = ${JSON.stringify(inner)};
          document.body.append(frame);
        </script></body>`
      );
    const frame = await mount(page, { html: report, place: 'panel' });
    // Read off the page: Playwright does not always list a frame inside this one.
    await expect.poll(() => pixel(page, 310, 210)).toEqual([200, 10, 10]);
    await expect(pixel(page, 490, 290)).resolves.toEqual(GROUND);
    // A report has margins of its own, so it gets no second one.
    const left = await frame.evaluate(
      () => document.getElementById('report')!.getBoundingClientRect().left
    );
    expect(left).toBe(0);
    await page.context().close();
  });

  it('gives a new figure the margin of a stored one in the panel, and never moves it', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    // A key hangs 8px past the plot, which centring would take for a page to shift.
    const hung = `document.querySelector('main').innerHTML='<div class="fig"><div class="fig-body"><div class="fig-key"><button>Up</button></div><div class="fig-plot" style="height:80px"></div></div></div>'`;
    for (const [place, left] of [
      ['panel', 24],
      ['chat', 8],
    ] as const) {
      const frame = await mount(page, { html: FIGURE(hung), place });
      await page.waitForTimeout(150);
      const at = await frame.evaluate(
        () => document.querySelector('.fig-body')!.getBoundingClientRect().left
      );
      expect(at).toBe(left);
    }
    await page.context().close();
  });

  it('hides the title only where the host shows one', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    const bare = STORED().replace(
      '<div class="header"><h1 id="title">Box Plot</h1></div>',
      '<h1>Sites</h1>'
    );
    for (const [html, title] of [
      [STORED(), '.header h1'],
      [bare, '.container>h1'],
      [
        FIGURE(`document.querySelector('main').innerHTML='<div class="fig"><h1>Dose</h1></div>'`),
        '.fig>h1',
      ],
    ]) {
      for (const hideTitle of [true, false]) {
        const frame = await mount(page, { html, place: 'chat', hideTitle });
        const display = await frame.evaluate(
          (selector) => getComputedStyle(document.querySelector(selector)!).display,
          title
        );
        expect(display === 'none').toBe(hideTitle);
      }
    }
    await page.context().close();
  });

  it('keeps its place in a page through a change of Text size', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    const long = STORED('<div style="height:3000px">long</div>');
    let frame = await mount(page, { html: long, place: 'panel' });
    await frame.evaluate(() => window.scrollTo(0, 900));
    await expect
      .poll(() => heard(page, 'scroll').then((all) => all.pop()))
      .toEqual({
        top: 900,
        left: 0,
      });
    await page.evaluate(() =>
      (window as never as { setTextSize(size: string): void }).setTextSize('large')
    );
    await expect
      .poll(async () => {
        frame = (await (await page.locator('iframe').elementHandle())!.contentFrame())!;
        return frame
          .evaluate(() => [
            (window as never as Record<string, unknown>).__BR_VIZ_HOST_SCALE__,
            Math.round(window.scrollY),
          ])
          .catch(() => null);
      })
      .toEqual([1.15, 900]);
    await page.context().close();
  });

  it('lets the wheel scroll the chat over a stored map that would take it', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    const map = STORED().replace(
      '</body>',
      `<script>window.addEventListener('wheel',function(e){e.preventDefault()},{passive:false});</script></body>`
    );
    await mount(page, { html: map, place: 'chat' });
    await page.evaluate(() => {
      document.body.style.height = '4000px';
    });
    await page.mouse.move(200, 100);
    await page.mouse.wheel(0, 300);
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(200);
    await page.context().close();
  });

  it('hears a figure only after a person has clicked in it', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open();
    const post = `parent.postMessage({type:'biorouter-artifact-draft',v:1,text:'Compare them.'},'*')`;
    const html = STORED(`<button id="ask" onclick="${post}">Ask</button>`).replace(
      '</body>',
      `<script>${post}</script></body>`
    );
    const frame = await mount(page, { html, place: 'chat', draft: true });
    await page.waitForTimeout(150);
    expect(await heard(page, 'draft')).toEqual([]);
    await frame.locator('#ask').click();
    await expect.poll(() => heard(page, 'draft')).toEqual(['Compare them.']);

    // An earlier version takes none, whatever it is clicked.
    const earlier = await mount(page, { html, place: 'chat', draft: false });
    await earlier.locator('#ask').click();
    await page.waitForTimeout(150);
    expect(await heard(page, 'draft')).toEqual([]);
    await page.context().close();
  });
});
