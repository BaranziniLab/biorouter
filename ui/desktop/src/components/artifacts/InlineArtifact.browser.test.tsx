// @vitest-environment node
/**
 * Figures in a chat, in a real browser (artifacts.md 3): how many frames are alive, that nothing
 * moves while the chat scrolls, what a wheel over a figure does, what a tall report costs, what
 * the row of actions does from the keyboard, and what an earlier version becomes.
 *
 * The real message list is bundled with esbuild, styled by `main.css` as Tailwind compiles it, and
 * shows pages drawn by the crate's own figure script. The clipboard is never written: the picture
 * bridge is a list the page keeps.
 *
 * Set `INLINE_SHOTS_DIR` to save pictures of the figures in both modes at two widths.
 */
import { mkdirSync, readFileSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import postcss from 'postcss';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../vite-plugins/fontScale.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const COMPONENTS = resolve(here, '..');
const STYLES = resolve(here, '../../styles');
const CRATE = resolve(here, '../../../../../crates/biorouter-mcp');
const HOST = 'http://inline-artifact.test/';
const SHOTS = process.env.INLINE_SHOTS_DIR;
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

const ENTRY = `
import { useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import ProgressiveMessageList from './ProgressiveMessageList';
import { TranscriptScrollArea } from './TranscriptSelectionMenu';
import { AppTooltipProvider } from './ui/Tooltip';
import { ArtifactChatProvider, useArtifactIndexStore } from './artifacts/ArtifactChatContext';
import { buildArtifactIndex } from './artifacts/artifactIndex';
import { ThemeProvider, useTheme } from '../contexts/ThemeContext';

Object.assign(window, { opened: [], prompts: [], pictures: [], words: [], errors: [] });
window.electron = {
  platform: 'darwin',
  logInfo() {},
  on() {},
  off() {},
  copyRegion: async (rect) => {
    const block = document.querySelector('[data-capturing]');
    window.pictures.push({
      ...rect,
      row: block ? getComputedStyle(block.querySelector('.br-figure-row')).opacity : '',
    });
    return window.refuseCopy !== true;
  },
  copySelectedText: async (text) => void window.words.push(text),
  captureRegion: async () => null,
};

const shown = { userVisible: true, agentVisible: true };
const row = (id, role, content) => ({ id, role, created: 1700000000, metadata: shown, content });
const text = (value) => ({ type: 'text', text: value });
const encoded = (html) =>
  btoa(Array.from(new TextEncoder().encode(html), (byte) => String.fromCharCode(byte)).join(''));
const address = (n) => 'ui://biorouter/a2ui/00000000-0000-4000-8000-' + String(n).padStart(12, '0');

/** A call and its answer, as the figure tools write them. */
function figureRows(figure, n) {
  const { html, title, id, kind = 'custom', caption, summary, tool = 'a2ui__render_figure' } = figure;
  const uri = figure.uri ?? (kind === 'dashboard' ? 'ui://dashboard/report' : 'ui://custom/view');
  const surface = { surfaceId: 'figure', components: [
    { id: 'root', component: 'Figure', title, caption, summary: summary ?? 'In words.', kind } ] };
  const content = [{
    type: 'resource',
    resource: {
      uri, mimeType: 'text/html', blob: encoded(html),
      ...(figure.unnamed ? {} : { _meta: {
        'biorouter/artifact': { id, title, kind, renderedTitle: figure.renderedTitle },
      } }),
    },
  }];
  if (!figure.bare)
    content.push({
      type: 'resource',
      resource: {
        uri: address(n), mimeType: 'application/vnd.a2ui+json',
        text: [
          { version: '1.0', createSurface: { surfaceId: 'figure', catalogId: 'biorouter:science:v1' } },
          { version: '1.0', updateComponents: surface },
        ].map((line) => JSON.stringify(line)).join('\\n'),
      },
    });
  return [
    row('a' + n, 'assistant', [{
      type: 'toolRequest', id: 'call-' + n,
      toolCall: { status: 'success', value: { name: tool, arguments: {} } },
    }]),
    row('r' + n, 'user', [{
      type: 'toolResponse', id: 'call-' + n,
      toolResult: { status: 'success', value: { content, isError: false } },
    }]),
    ...(figure.after ? [row('t' + n, 'assistant', [text(figure.after)])] : []),
  ];
}

function Theme() {
  window.theme = useTheme().setUserThemePreference;
  return null;
}

let add;
function Chat({ figures, live, answer, follow }) {
  const [all, setAll] = useState(figures);
  add = (figure) => setAll((known) => [...known, figure]);
  const messages = useMemo(
    () => [
      row('u', 'user', [text('Draw what we have.')]),
      ...all.flatMap(figureRows),
      ...(answer ? [row('answer', 'assistant', [text(answer)])] : []),
      row('last', 'assistant', [text('The last answer ends here.')]),
    ],
    [all, answer]
  );
  const index = useArtifactIndexStore(useMemo(() => buildArtifactIndex(messages), [messages]));
  const value = useMemo(
    () => ({ index, onRenderError: live ? (error) => window.errors.push(error) : undefined }),
    [index, live]
  );
  return (
    <ArtifactChatProvider value={value}>
      <div style={{ display: 'flex', flexDirection: 'column', height: '100vh' }}>
        <TranscriptScrollArea
          className="flex-1 min-h-0 relative px-1"
          data-preview-transcript=""
          quoteTarget={live ? { sessionId: 'chat', scope: undefined } : undefined}
          paddingX={6}
          paddingY={0}
          autoScroll={follow}
        >
          <div className="biorouter-chat-column mx-auto w-full max-w-measure-chat">
            <ProgressiveMessageList
              messages={messages}
              chat={{ sessionId: 'chat' }}
              chatState={live ? 'idle' : undefined}
              opensAt="start"
              batchSize={500}
              isUserMessage={(message) => message.role === 'user'}
              onA2UIPrompt={live ? (...asked) => (window.prompts.push(asked), true) : undefined}
              onOpenArtifact={({ kind, key, title }) => window.opened.push({ kind, key, title })}
              onRunInTerminal={null}
            />
          </div>
        </TranscriptScrollArea>
        <textarea id="field" aria-label="Message" />
      </div>
    </ArtifactChatProvider>
  );
}
window.add = (figure) => add(figure);
window.mount = (props) =>
  createRoot(document.getElementById('root')).render(
    <ThemeProvider><Theme /><AppTooltipProvider><Chat live {...props} /></AppTooltipProvider></ThemeProvider>
  );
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

async function bundle(): Promise<{ script: string; css: string }> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: COMPONENTS, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    outdir: resolve(here, '.inline-artifact-bundle'),
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    define: {
      'process.env.NODE_ENV': '"production"',
      'import.meta.env': JSON.stringify({ MODE: 'production', DEV: false, PROD: true }),
    },
    loader: {
      '.svg': 'dataurl',
      '.png': 'dataurl',
      '.woff': 'empty',
      '.woff2': 'empty',
      '.ttf': 'empty',
    },
    plugins: [inlineAssets],
    logLevel: 'silent',
  });
  const script = out.outputFiles.find(({ path }) => path.endsWith('.js'))!.text;
  const components = out.outputFiles.find(({ path }) => path.endsWith('.css'))?.text ?? '';
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
    base: STYLES,
    onDependency() {},
  });
  const tailwind = compiler.build(
    new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
  );
  const sheet = await postcss([fontScale()]).process(tailwind + components, { from: undefined });
  return { script, css: sheet.css };
}

// The pages, put together as the crate does it.

const read = (path: string) =>
  readFileSync(resolve(CRATE, 'src/autovisualiser', path), 'utf8').trim();
const json = (value: unknown) => JSON.stringify(value).replace(/</g, '\\u003c');
const unbraced = (value: string) => value.replace(/\{\{/g, '{\\u007b');
const data = (path: string) => json(JSON.parse(read(path)));
const RUNTIME = [
  `window.__BR_VIZ_STYLE__=${data('figure/figure-style.json')};`,
  `window.__BR_VIZ_LOOK_WORDS__=${data('figure/look-words.json')};`,
  read('figure/figure-core.mjs').replace('export const figureCore', 'const figureCore'),
  read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
  read('figure/figure.js'),
  `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(read('figure/figure.css'))}}));`,
].join('\n');
const ADAPTERS = JSON.parse(read('figure/look-adapters.json')) as Record<string, unknown>;
const runtimeOf = (kind: string, words: object, look?: object) =>
  [
    `window.__BR_VIZ_TEXT__=${unbraced(json(words))};`,
    `window.__BR_VIZ_LOOK_ADAPTERS__=${unbraced(json(Object.fromEntries(Object.entries(ADAPTERS).filter(([name]) => name === kind || name.startsWith(kind + '.')))))};`,
    look && `window.__BR_VIZ_LOOK__=${unbraced(json(look))};`,
    RUNTIME,
  ]
    .filter(Boolean)
    .join('\n');

interface Drawn {
  title: string;
  html: string;
  kind: string;
  id?: string;
  caption?: string;
  summary?: string;
  after?: string;
  [more: string]: unknown;
}

/** A figure of the crate's own example data. Only kinds whose template needs no library. */
function example(kind: string, more: Partial<Drawn> = {}, look?: object, named = true): Drawn {
  const { data: given, page } = JSON.parse(
    readFileSync(resolve(CRATE, `tests/fixtures/figures/${kind}.json`), 'utf8')
  );
  const title = given.title ?? 'Figure';
  const html = read(`templates/${kind}_template.html`)
    .replace('{{ASSETS}}', '')
    .replace('{{FIGURE}}', () => runtimeOf(kind, named ? { title } : {}, look))
    .replace(/\{\{TITLE\}\}/g, () => title)
    .replace(/\{\{[A-Z]+_(?:DATA|CODE)\}\}/, () => json(page ?? given));
  return {
    title,
    html,
    kind,
    id: kind.replace(/_/g, '-'),
    caption: [given.subtitle, given.caption].filter(Boolean).join('. ') || undefined,
    ...more,
  };
}

/** A page the figure script runs in, with a body of its own. */
const page = (script: string, words: object = {}) =>
  `<!doctype html><html><head><meta charset="utf-8"><script>${runtimeOf('custom', words)}</script></head><body><main></main><script>${script}</script></body></html>`;
const block = (height: number, label: string) =>
  page(
    `document.querySelector('main').innerHTML='<button>${label}</button><div style="height:${height}px;background:#7aa5">${label}</div>'`
  );

/** A report of this many plates. A plate's title and caption may be left out. */
const report = (
  panels: number,
  {
    id = 'plates',
    title = (n: number): string | null => `Plate ${n}`,
    caption = (_n: number): string | null => 'Yield by arm.',
  } = {}
): Drawn => {
  // A figure that was given no title has none of its own either, as the report would say it.
  const named = example('boxplot').html;
  const unnamed = example('boxplot', {}, undefined, false).html;
  const sections = [
    {
      title: 'Every plate',
      description: 'One figure for each plate, in the order they were read.',
      panels: Array.from({ length: panels }, (_, index) => ({
        title: title(index + 1),
        caption: caption(index + 1),
        notes: null,
        height: null,
        width: 'full',
        index,
        assets: [],
        error: null,
      })),
    },
  ];
  return {
    title: 'Plate report',
    kind: 'dashboard',
    id,
    tool: 'a2ui__render_dashboard',
    html: read('templates/dashboard_template.html')
      .replace('{{FIGURE}}', () => runtimeOf('dashboard', {}))
      .replace("'{{ASSET_PLACEHOLDER}}'", () => json('<!--AUTOVIS_ASSETS-->'))
      .replace('{{TITLE}}', 'Report')
      .replace('{{DASHBOARD_DATA}}', () =>
        json({ title: 'Plate report', subtitle: null, summary: null, footer: null, sections })
      )
      .replace('{{ASSET_STORE}}', '')
      .replace('{{PANEL_STORE}}', () =>
        sections[0].panels
          .map(
            (one, i) =>
              `<script type="text/plain" id="autovis-panel-${i}">${Buffer.from(one.title ? named : unnamed).toString('base64')}</script>`
          )
          .join('\n')
      ),
  };
};

async function launch(): Promise<Browser | null> {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      // `point` below needs it.
      return await chromium.launch({ ...options, args: ['--enable-gpu-benchmarking'] });
    } catch {
      // try the next build
    }
  }
  return null;
}

type Kept = {
  opened: { kind: string; key: string; title: string }[];
  prompts: [string, { action: { name: string; surfaceId: string } }, string][];
  pictures: { x: number; y: number; width: number; height: number; row: string }[];
  words: string[];
  errors: { artifactId?: string; callId?: string; message: string }[];
};
interface Mount {
  figures: Drawn[];
  live?: boolean;
  answer?: string;
  /** The list follows its end, as a live chat's does. */
  follow?: boolean;
}
type Harness = Kept & {
  mount(props: Mount): void;
  add(figure: Drawn): void;
  theme(mode: 'light' | 'dark'): void;
  refuseCopy?: boolean;
};

describe('figures in an answer', () => {
  let browser: Browser | null = null;
  let built: { script: string; css: string };
  let tab: Page;

  beforeAll(async () => {
    browser = await launch();
    if (!browser) {
      console.warn('No Chromium found: skipping the figures in an answer.');
      return;
    }
    built = await bundle();
  }, 240_000);
  afterAll(async () => {
    await browser?.close();
  }, 120_000);
  afterEach(async () => {
    await tab?.context().close();
  });

  async function open(
    props: Mount,
    { width = 900, height = 800, mode = 'light', family = 'parchment', scale = SHOTS ? 2 : 1 } = {}
  ) {
    const context = await browser!.newContext({
      viewport: { width, height },
      reducedMotion: 'reduce',
      deviceScaleFactor: scale,
    });
    tab = await context.newPage();
    tab.setDefaultTimeout(10_000);
    await tab.addInitScript(
      ([theme, chosen]) => {
        if (location.hostname !== 'inline-artifact.test') return;
        localStorage.setItem('use_system_theme', 'false');
        localStorage.setItem('theme', theme);
        localStorage.setItem('theme_family', chosen);
      },
      [mode, family] as const
    );
    await tab.route('**/*', (route) =>
      route.request().url() === HOST
        ? route.fulfill({
            contentType: 'text/html',
            body: `<!doctype html><html><head><style>${built.css}</style></head><body style="--background-canvas: var(--background-default); background: var(--background-canvas)"><div id="root"></div></body></html>`,
          })
        : route.abort()
    );
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(String(error)));
    await tab.goto(HOST);
    await tab.addScriptTag({ content: built.script });
    await tab.evaluate((given) => (window as unknown as Harness).mount(given), props);
    await expect
      .poll(async () => (await tab.getByText('The last answer ends here.').count()) || errors, {
        message: 'the chat is drawn',
        timeout: 10_000,
      })
      .toBe(1);
  }

  const kept = <K extends keyof Kept>(name: K): Promise<Kept[K]> =>
    tab.evaluate((wanted) => (window as unknown as Kept)[wanted], name) as Promise<Kept[K]>;
  const viewport = () => tab.locator('[data-radix-scroll-area-viewport]');
  const top = () => viewport().evaluate((element) => element.scrollTop);
  const block_ = (title: string) => tab.getByRole('figure', { name: title, exact: true });
  const drawn = (title: string) =>
    block_(title).locator('iframe[data-loaded="true"]').waitFor({ timeout: 20_000 });
  /**
   * Moves the pointer as a mouse does. A page in a sandbox of its own is another process, and the
   * moves Playwright sends go to it alone: the block around it never hears that the pointer came.
   */
  const point = (x: number, y: number) =>
    tab.evaluate(
      (at) =>
        new Promise<void>((done) => {
          type Move = { source: 'mouse'; actions: { name: 'pointerMove'; x: number; y: number }[] };
          type Moves = {
            gpuBenchmarking: { pointerActionSequence(a: Move[], b: () => void): void };
          };
          const { gpuBenchmarking } = (window as unknown as { chrome: Moves }).chrome;
          gpuBenchmarking.pointerActionSequence(
            [{ source: 'mouse', actions: [{ name: 'pointerMove', ...at }] }],
            done
          );
        }),
      { x, y }
    );
  /** Each pixel of a part of the screen, as one number. */
  const colors = async (clip: { x: number; y: number; width: number; height: number }) =>
    tab.evaluate(
      async (png) => {
        const image = new Image();
        image.src = `data:image/png;base64,${png}`;
        await image.decode();
        const canvas = new OffscreenCanvas(image.width, image.height);
        const paint = canvas.getContext('2d')!;
        paint.drawImage(image, 0, 0);
        const { data } = paint.getImageData(0, 0, image.width, image.height);
        return Array.from({ length: data.length / 4 }, (_, i) =>
          data.slice(4 * i, 4 * i + 3).reduce((all, one) => all * 256 + one, 0)
        );
      },
      (await tab.screenshot({ clip })).toString('base64')
    );
  /** The open menu, without the letters at its end. */
  const items = () =>
    tab.getByRole('menuitem').evaluateAll((all) =>
      all.map((item) => {
        const copy = item.cloneNode(true) as HTMLElement;
        copy.querySelector('[data-slot="menu-key"]')?.remove();
        return copy.textContent!.trim();
      })
    );
  /** Waits until nothing in the list changed its height for a while. */
  const still = () =>
    tab.evaluate(async () => {
      const list = document.querySelector('[data-radix-scroll-area-viewport]')!;
      for (let last = -1, same = 0; same < 12; ) {
        await new Promise((go) => setTimeout(go, 50));
        same = list.scrollHeight === last ? same + 1 : 0;
        last = list.scrollHeight;
      }
    });

  it('keeps at most six of thirty figures drawn, and every one that is in view', async (ctx) => {
    if (!browser) return ctx.skip();
    const figures = Array.from({ length: 30 }, (_, i) => ({
      title: `Figure ${i + 1}`,
      kind: 'custom',
      id: `f-${i + 1}`,
      html: block(200 + (i % 4) * 90, `Plot ${i + 1}`),
      after: 'A paragraph about it, as an answer has one. '.repeat(4),
    }));
    await open({ figures });
    await drawn('Figure 1');
    await still();

    type Seen = { live: number; missing: string[]; moved: number };
    const walk = (by: number) =>
      tab.evaluate(async (step) => {
        const list = document.querySelector('[data-radix-scroll-area-viewport]')!;
        const seen: Seen = { live: 0, missing: [], moved: 0 };
        const frames = () => new Promise((go) => requestAnimationFrame(() => go(0)));
        const inView = () =>
          [...document.querySelectorAll<HTMLElement>('[data-inline-artifact]')].filter((box) => {
            const { top, bottom } = box.getBoundingClientRect();
            return bottom > 40 && top < list.clientHeight - 40;
          });
        for (;;) {
          const from = list.scrollTop;
          list.scrollTop += step;
          if (list.scrollTop === from) return seen;
          const anchor = inView()[0];
          const at = anchor?.getBoundingClientRect().top;
          // Long enough for a figure that stays in view to be drawn, at a reading pace.
          for (const until = performance.now() + 450; performance.now() < until; ) {
            await frames();
            seen.live = Math.max(seen.live, document.querySelectorAll('iframe').length);
          }
          if (anchor && step < 0)
            seen.moved = Math.max(seen.moved, Math.abs(anchor.getBoundingClientRect().top - at!));
          for (const box of inView())
            if (!box.querySelector('iframe'))
              seen.missing.push(
                `${box.dataset.inlineArtifact} at ${Math.round(box.getBoundingClientRect().top)}, ${box.dataset.empty === undefined ? 'waits for its page' : 'is given no frame'}`
              );
        }
      }, by);
    const down = await walk(500);
    expect(down.live).toBeLessThanOrEqual(6);
    expect(down.missing).toEqual([]);
    const up = await walk(-500);
    expect(up.live).toBeLessThanOrEqual(6);
    expect(up.missing).toEqual([]);
    expect(up.moved, 'what is read never moves').toBe(0);
  }, 180_000);

  it('gives the wheel over a figure to the chat', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({
      figures: [
        { title: 'Whole', kind: 'custom', html: block(420, 'whole') },
        { title: 'Tall', kind: 'custom', html: block(2600, 'tall') },
      ],
    });
    await drawn('Whole');
    await still();
    for (const title of ['Whole', 'Tall']) {
      await block_(title).locator('[data-inline-artifact]').scrollIntoViewIfNeeded();
      const box = (await block_(title).locator('[data-inline-artifact]').boundingBox())!;
      const from = await top();
      await tab.mouse.move(box.x + 200, Math.max(60, Math.min(box.y + 120, 700)));
      await tab.mouse.wheel(0, -90);
      await tab.mouse.wheel(0, 160);
      await expect.poll(top, { message: `the chat moves under ${title}` }).not.toBe(from);
    }
  }, 60_000);

  /** What a report's own page shows in the chat. */
  const insideReport = async (title: string) => {
    const box = block_(title).locator('[data-inline-artifact]');
    const frame = (await (await box.locator('iframe').elementHandle())!.contentFrame())!;
    return () =>
      frame.evaluate(() => {
        const figures = [...document.querySelectorAll('figure')];
        return {
          tall: document.documentElement.scrollHeight,
          view: innerHeight,
          panels: figures.length,
          built: document.querySelectorAll('iframe[srcdoc]').length,
          third: Math.ceil(figures[Math.min(2, figures.length - 1)].getBoundingClientRect().bottom),
          kept: figures.filter((figure) => !figure.inert).length,
          // The first three have drawn and said how tall they are.
          sized: [...document.querySelectorAll('iframe')]
            .slice(0, 3)
            .every((panel) => panel.srcdoc && panel.style.height !== '360px'),
        };
      });
  };

  it('shows a tall report of two or three figures whole', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const panels of [2, 3]) {
      await open({ figures: [report(panels)] }, { width: 360, height: 800 });
      await drawn('Plate report');
      await still();
      const box = block_('Plate report').locator('[data-inline-artifact]');
      const inside = await insideReport('Plate report');
      await expect
        .poll(async () => (await inside()).view, { message: `${panels} figures` })
        .toBeGreaterThan(720);
      const whole = await inside();
      expect(whole.panels).toBe(panels);
      expect(whole.view, 'nothing of it is cut').toBe(whole.tall);
      expect(whole.kept, 'every figure is in reach').toBe(panels);
      expect(await box.getByRole('button').count()).toBe(0);
      await expect(box.getAttribute('data-cut')).resolves.toBeNull();
      await tab.context().close();
    }
  }, 120_000);

  it('cuts a tall report under its third figure and opens the rest where it stands', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({ figures: [{ ...report(10), after: 'Ten plates.' }], follow: true });
    await drawn('Plate report');
    await still();
    const box = block_('Plate report').locator('[data-inline-artifact]');
    await expect(box.getAttribute('data-cut')).resolves.toBeNull();
    const inside = await insideReport('Plate report');
    const cut = await inside();
    expect(cut.panels).toBe(10);
    expect(cut.tall).toBeGreaterThan(3000);
    expect(cut.view, 'down to the foot of the third figure').toBe(cut.third);
    expect(cut.kept, 'the keyboard reaches what is shown').toBe(3);
    expect(cut.built, 'only what is near the cut is drawn').toBeLessThan(7);

    // The reader is at the end of the chat, which follows what grows there. The figures above the
    // cut are drawn once they are seen, and the cut moves with them.
    const end = () => viewport().evaluate((list) => list.scrollTo(0, list.scrollHeight));
    await end();
    await expect.poll(async () => (await inside()).sized, { timeout: 20_000 }).toBe(true);
    await still();
    await end();
    await still();
    const more = box.getByRole('button', { name: 'Show 7 more figures' });
    const place = (await box.boundingBox())!.y;
    await more.click();
    await more.waitFor({ state: 'detached' });
    await still();
    expect(Math.abs((await box.boundingBox())!.y - place)).toBeLessThanOrEqual(2);
    expect(await kept('opened')).toEqual([]);
    const whole = await inside();
    expect(whole.view).toBeGreaterThan(3000);
    expect(whole.kept).toBe(10);
    await block_('Plate report')
      .getByRole('toolbar')
      .getByRole('button', { name: 'Open in the side panel' })
      .press('Enter');
    expect(await kept('opened')).toEqual([
      { kind: 'html', key: 'fig:plates', title: 'Plate report' },
    ]);
  }, 60_000);

  it('cuts any other tall page where it falls and opens it beside the chat', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({
      figures: [{ title: 'Tall', kind: 'custom', id: 'tall', html: block(2600, 'x') }],
    });
    await drawn('Tall');
    await still();
    const box = block_('Tall').locator('[data-inline-artifact]');
    await expect(box.getAttribute('data-cut')).resolves.toBe('');
    expect(Math.round((await box.boundingBox())!.height)).toBe(560);
    await box.getByRole('button', { name: 'Open in the side panel' }).click();
    // A press anywhere else on the cut page does the same: there is nothing to use in it.
    await box.click({ position: { x: 60, y: 60 } });
    const tall = { kind: 'html', key: 'fig:tall', title: 'Tall' };
    expect(await kept('opened')).toEqual([tall, tall]);
  }, 60_000);

  it.each(['light', 'dark'])(
    'leaves nothing of a cut page above its button, in %s',
    async (mode) => {
      if (!browser) return;
      const words = page(
        `document.querySelector('main').innerHTML='<p>Words that reach into the fade.</p>'.repeat(60)`
      );
      await open(
        { figures: [{ title: 'Tall', kind: 'custom', html: words }] },
        { width: 360, height: 900, mode }
      );
      await drawn('Tall');
      await still();
      const foot = block_('Tall').locator('.br-inline-artifact__foot');
      await foot.scrollIntoViewIfNeeded();
      const button = (await foot.getByRole('button').boundingBox())!;
      const { x, width } = (await foot.boundingBox())!;
      const seen = await colors({ x, width, y: button.y - 24, height: 23 });
      expect(new Set(seen).size, 'plain ground over the button').toBe(1);
    },
    60_000
  );

  // Chromium paints an opaque canvas behind a frame whose scheme it read before the page turned.
  it('stands on the ground of the chat, before and after the theme turns', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const from of ['light', 'dark'] as const) {
      await open(
        { figures: [{ ...example('boxplot'), title: 'Yield' }, report(2)] },
        { height: 1500, mode: from }
      );
      await drawn('Yield');
      let shown: string = from;
      for (const mode of [from, from === 'light' ? 'dark' : 'light', from] as const) {
        const turned = await tab.evaluate((next) => {
          const was = document.querySelector('iframe')!;
          (window as unknown as Harness).theme(next);
          return new Promise<boolean>((done) => setTimeout(() => done(!was.isConnected), 50));
        }, mode);
        expect(turned, 'each mode has a frame of its own').toBe(mode !== shown);
        shown = mode;
        await drawn('Yield');
        await drawn('Plate report');
        await still();
        await tab.waitForTimeout(400);
        const panel = block_('Plate report')
          .locator('iframe')
          .contentFrame()
          .locator('iframe')
          .first();
        for (const one of [
          block_('Yield').locator('iframe'),
          block_('Plate report').locator('iframe'),
          panel,
        ]) {
          const { x, y, width, height } = (await one.boundingBox())!;
          // Its right edge, and the ground beside it: no plot reaches either.
          const strip = { x: x + width - 3, y: y + 40, width: 12, height: height - 80 };
          const seen = await colors(strip);
          expect(new Set(seen).size, `one ground in ${mode}, opened in ${from}`).toBe(1);
          expect(seen[0] < 0x808080, 'the page did turn').toBe(mode === 'dark');
        }
      }
      await tab.context().close();
    }
  }, 120_000);

  it('shows its row while the pointer is over the figure, its page included', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({ figures: [example('boxplot')] });
    const { title } = example('boxplot');
    await drawn(title);
    await still();
    const row = block_(title).getByRole('toolbar', { name: 'Figure actions' });
    const shown = () => row.evaluate((element) => Number(getComputedStyle(element).opacity));
    const { x, y, width } = (await block_(title).locator('iframe').boundingBox())!;
    expect(await shown()).toBe(0);
    await point(x + 200, y + 150);
    await expect.poll(shown, { message: 'over the plot' }).toBe(1);
    await point(x + 320, y + 240);
    await tab.waitForTimeout(200);
    expect(await shown(), 'moving in the plot').toBe(1);
    await point(x + width - 60, y - 14);
    await row.getByRole('button', { name: 'Open in the side panel' }).click();
    expect((await kept('opened')).map(({ key }) => key)).toEqual(['fig:boxplot']);
    await tab.locator('#field').focus();
    await point(3, 3);
    await expect.poll(shown, { message: 'gone with the pointer' }).toBe(0);
  }, 60_000);

  it('does everything from the keyboard, and shows its row only then', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({ figures: [example('boxplot')] });
    const { title } = example('boxplot');
    await drawn(title);
    const figure = block_(title);
    const row = figure.getByRole('toolbar', { name: 'Figure actions' });
    const shown = () => row.evaluate((element) => Number(getComputedStyle(element).opacity));
    await tab.mouse.move(2, 2);
    expect(await shown()).toBe(0);
    await row.getByRole('button', { name: 'Show data' }).waitFor({ state: 'detached' });

    await row.getByRole('button', { name: 'Ask about it' }).focus();
    await tab.keyboard.press('ArrowRight');
    await expect.poll(shown).toBe(1);
    await expect(
      row
        .getByRole('button', { name: 'Copy picture' })
        .evaluate((b) => b === document.activeElement)
    ).resolves.toBe(true);
    await tab.keyboard.press('Enter');
    await expect.poll(() => kept('pictures').then((all) => all.length)).toBe(1);
    const [picture] = await kept('pictures');
    const box = (await figure.locator('.br-figure-body').boundingBox())!;
    expect(picture.row, 'the row is not in the picture').toBe('0');
    expect(Math.abs(picture.height - box.height)).toBeLessThanOrEqual(2);
    expect(Math.abs(picture.width - box.width)).toBeLessThanOrEqual(2);
    await expect(row.getByRole('status').textContent()).resolves.toBe('Copied');

    await tab.keyboard.press('ArrowRight');
    await tab.keyboard.press('Enter');
    expect((await kept('opened')).map(({ key }) => key)).toEqual(['fig:boxplot']);

    await tab.keyboard.press('End');
    await tab.keyboard.press('Enter');
    await tab.getByRole('menuitem', { name: 'Show data' }).waitFor();
    expect(await items()).toEqual(['Show data', 'Copy data', 'Save as SVG', 'Save as PNG']);
    await tab.getByRole('menuitem', { name: 'Show data' }).press('Enter');
    const back = row.getByRole('button', { name: 'Show plot' });
    await back.waitFor();
    // A changed figure says how to undo it, with the pointer anywhere.
    await tab.locator('#field').focus();
    expect(await shown()).toBe(1);
    await back.click();
    await back.waitFor({ state: 'detached' });

    await row.getByRole('button', { name: 'Ask about it' }).press('Enter');
    const [[asked, event, how]] = await kept('prompts');
    expect(asked).toBe(`About “${title}”: `);
    expect(event.action.name).toBe('askFigure');
    expect(how).toBe('draft');
  }, 60_000);

  it('draws a chart of the app with the same row, and a table copies its rows', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({
      figures: [],
      answer:
        'Here.\n\n<a2ui>\nroot = Column([a, b])\na = BarChart(title="Desks", points=[{x:1,y:4,label:"North"},{x:2,y:7,label:"South"}])\n' +
        'b = DataFrameViewer(title="Rooms", columns=["Floor","Count"], rows=[["North",4],["South",7]])\n</a2ui>',
    });
    const chart = block_('Desks');
    await chart.hover();
    await chart.getByRole('button', { name: 'More' }).click();
    expect(await items()).toEqual(['Show data', 'Copy data', 'Save as PNG']);
    await tab.getByRole('menuitem', { name: 'Copy data' }).click();
    await expect.poll(() => kept('words').then((all) => all.length)).toBe(1);
    expect((await kept('words'))[0]).toContain('North\t4');
    const table = block_('Rooms');
    await table.hover();
    await table.getByRole('button', { name: 'Copy', exact: true }).click();
    await expect.poll(() => kept('words').then((all) => all.length)).toBe(2);
    expect((await kept('words'))[1]).toBe('Floor\tCount\nNorth\t4\nSouth\t7');
    await table.getByRole('button', { name: 'Open in the side panel' }).click();
    expect(await kept('opened')).toEqual([
      { kind: 'view', key: expect.stringMatching(/^view:answer\/1\/.+#b$/), title: 'Rooms' },
    ]);
  }, 60_000);

  it('folds an earlier version as soon as there is a newer one, and goes to it at the end', async (ctx) => {
    if (!browser) return ctx.skip();
    const first = example('boxplot', { after: 'Here it is.' });
    await open({ figures: [first], follow: true });
    await drawn(first.title);
    await still();
    await viewport().evaluate((list) => list.scrollTo(0, list.scrollHeight));
    await tab.evaluate(
      (next) => (window as unknown as Harness).add(next),
      example('boxplot', { title: 'Yield, revised' }, { text: 'larger' })
    );
    const line = tab.locator('.br-figure-earlier');
    await line.waitFor({ state: 'attached', timeout: 1000 });
    expect(await block_(first.title).count(), 'one figure, not two').toBe(0);
    await drawn('Yield, revised');
    await still();
    const seen = (await block_('Yield, revised').boundingBox())!;
    expect(seen.y + seen.height, 'the new one is in view').toBeLessThanOrEqual(800);

    await viewport().evaluate((list) => list.scrollTo(0, 0));
    expect((await line.boundingBox())!.height).toBe(28);
    await expect(line.innerText()).resolves.toMatch(/^An earlier version\s*Show$/);
    await line.getByRole('button').click();
    await drawn(first.title);
    // It is only looked at and copied.
    await block_(first.title).hover();
    await expect
      .poll(() =>
        block_(first.title)
          .getByRole('toolbar')
          .getByRole('button')
          .evaluateAll((all) => all.map((each) => each.getAttribute('aria-label')))
      )
      .toEqual(['Copy picture']);
    await line.getByRole('button', { name: 'Hide the earlier version' }).click();
    await expect.poll(() => block_(first.title).count()).toBe(0);
  }, 60_000);

  it('folds an earlier version without moving what is read, and never under the keyboard', async (ctx) => {
    if (!browser) return ctx.skip();
    const first = example('boxplot', { after: 'A long story. '.repeat(900) });
    const next = example('boxplot', { title: 'Yield, revised' });
    const add = () => tab.evaluate((more) => (window as unknown as Harness).add(more), next);
    const line = () => tab.locator('.br-figure-earlier');
    await open({ figures: [first] });
    await drawn(first.title);
    await still();
    const placeOf = async () => (await tab.getByText('A long story.').first().boundingBox())!.y;
    // The foot of the figure and the start of the story are on screen.
    await viewport().evaluate((list) => list.scrollTo(0, 520));
    await tab.waitForTimeout(300);
    const read = await placeOf();
    expect(read).toBeGreaterThan(0);
    await add();
    await line().waitFor({ state: 'attached', timeout: 1000 });
    await still();
    expect(await top()).toBeGreaterThan(0);
    expect(Math.abs((await placeOf()) - read)).toBeLessThanOrEqual(1);
    await tab.context().close();

    await open({ figures: [first] });
    await drawn(first.title);
    await still();
    await viewport().evaluate((list) => list.scrollTo(0, 0));
    await block_(first.title).locator('iframe').focus();
    await add();
    await tab.waitForTimeout(500);
    expect(await line().count()).toBe(0);
    await tab.getByText('The last answer ends here.').scrollIntoViewIfNeeded();
    await line().waitFor({ state: 'attached' });
  }, 60_000);

  it('takes a draft from a custom view after a press in it, and refuses everything else', async (ctx) => {
    if (!browser) return ctx.skip();
    const draft = (how: string) =>
      page(
        `document.querySelector('main').innerHTML='<button id="pick">Pick it</button><div style="height:300px"></div>';` +
          how
      );
    const ask = `BioRouterViz.ask('Which patients are in arm B?')`;
    await open({
      figures: [
        {
          title: 'Pressed',
          kind: 'custom',
          id: 'a',
          html: draft(`document.querySelector('#pick').onclick=()=>${ask}`),
        },
        { title: 'Unasked', kind: 'custom', id: 'b', html: draft(`setTimeout(()=>${ask},50)`) },
      ],
    });
    await drawn('Pressed');
    await drawn('Unasked');
    await still();
    expect(await kept('prompts')).toEqual([]);
    const frame = block_('Pressed').locator('iframe').contentFrame();
    await frame.getByRole('button', { name: 'Pick it' }).click();
    await expect.poll(() => kept('prompts').then((all) => all.length)).toBe(1);
    const [[text, event, how]] = await kept('prompts');
    expect(text).toBe('In “Pressed”\nWhich patients are in arm B?');
    expect(event.action.surfaceId).toBe('fig:a');
    expect(how, 'written for the person, never sent').toBe('draft');
    await tab.context().close();

    // A saved chat draws the same figure and takes nothing from it.
    await open({
      live: false,
      figures: [
        {
          title: 'Pressed',
          kind: 'custom',
          id: 'a',
          html: draft(`document.querySelector('#pick').onclick=()=>${ask}`),
        },
      ],
    });
    await drawn('Pressed');
    await block_('Pressed').locator('iframe').contentFrame().getByRole('button').click();
    await tab.waitForTimeout(300);
    expect(await kept('prompts')).toEqual([]);
    await expect(
      block_('Pressed').getByRole('button', { name: 'Ask about it' }).count()
    ).resolves.toBe(0);
  }, 60_000);

  it('shows a matching Vega-Lite title once and keeps the chat figure named', async (ctx) => {
    if (!browser) return ctx.skip();
    const chart = (id: string, title: string, renderedTitle?: string): Drawn => ({
      id,
      uri: `ui://vega-lite/${id}`,
      title,
      kind: 'vega-lite',
      renderedTitle,
      html: `<!doctype html><title>${title}</title><img alt="${title}" width="100" height="20">`,
    });
    await open({
      figures: [
        chart('match', 'Synthetic station readings', 'Synthetic station readings'),
        {
          ...chart('scripted', 'Readings from a script', 'Readings from a script'),
          bare: true,
          tool: 'code_execution__execute_code',
        },
        {
          ...chart('right-id', 'Inconsistent resource identity', 'Inconsistent resource identity'),
          bare: true,
          tool: 'code_execution__execute_code',
          uri: 'ui://vega-lite/wrong-id',
        },
        chart('different', 'Summary of the experiment', 'Synthetic station readings'),
        chart('untitled', 'Vega-Lite figure'),
        {
          ...chart('extension', 'Extension plot', 'Extension plot'),
          tool: 'lab__render_figure',
        },
        {
          ...chart('other', 'Legacy plot', 'Legacy plot'),
          uri: 'ui://bar/chart',
          kind: 'bar',
        },
      ],
    });
    const title = 'Synthetic station readings';
    const heading = (name: string) => block_(name).getByRole('heading', { name, exact: true });
    expect(await heading(title).getAttribute('class')).toBe('sr-only');
    expect(await heading('Readings from a script').getAttribute('class')).toBe('sr-only');
    await drawn(title);
    expect(
      await block_(title).locator('iframe').contentFrame().getByRole('img', { name: title }).count()
    ).toBe(1);

    for (const name of [
      'Summary of the experiment',
      'Vega-Lite figure',
      'Inconsistent resource identity',
      'Extension plot',
      'Legacy plot',
    ]) {
      expect(await heading(name).getAttribute('class')).toBe('br-figure-title');
    }
  });

  it('draws a page that came without words for it: from code, from an old chat, from an extension', async () => {
    if (!browser) return;
    await open({
      figures: [
        { ...example('boxplot'), id: 'code', bare: true, tool: 'code_execution__execute_code' },
        {
          title: 'Plate map',
          kind: 'custom',
          html: block(200, 'map'),
          bare: true,
          unnamed: true,
          uri: 'ui://plates/map',
          tool: 'lab__plate_map',
        },
      ],
    });
    await drawn('IL-6 by disease stage');
    const blocks = tab.locator('[data-figure-block]');
    expect(await blocks.count()).toBe(2);
    expect(await tab.getByText('could not be displayed').count()).toBe(0);
    // A page with no title of its own in the answer keeps the one it prints.
    expect(await blocks.nth(1).getAttribute('data-own-title')).toBe('');
    await expect.poll(() => blocks.nth(1).locator('figcaption').innerText()).toBe('From lab');
  });

  it('reports a figure that cannot draw once, with the figure it is', async (ctx) => {
    if (!browser) return ctx.skip();
    await open({
      figures: [
        {
          title: 'Broken',
          kind: 'custom',
          id: 'broken',
          html: page(`throw new Error('no dose column')`),
        },
      ],
    });
    await drawn('Broken');
    await expect.poll(() => kept('errors').then((all) => all.length)).toBe(1);
    expect((await kept('errors'))[0]).toMatchObject({ artifactId: 'broken', callId: 'call-0' });
    await tab.waitForTimeout(400);
    expect(await kept('errors')).toHaveLength(1);
  }, 60_000);

  it.runIf(SHOTS)(
    'pictures of reports',
    async () => {
      if (!browser) return;
      mkdirSync(SHOTS!, { recursive: true });
      const figures = [
        // Two figures, the first with no caption: shown whole, named by its title alone.
        {
          ...report(2, { id: 'two', caption: (n) => (n === 1 ? null : 'Yield by arm.') }),
          after: 'Two plates.',
        },
        // Five, the third with neither title nor caption: cut under the third, named by its number.
        {
          ...report(5, {
            id: 'five',
            title: (n) => (n === 3 ? null : `Plate ${n}`),
            caption: (n) => (n === 2 || n === 3 ? null : 'Yield by arm.'),
          }),
          after: 'Five plates.',
        },
      ];
      for (const mode of ['light', 'dark'])
        for (const width of [360, 900]) {
          // One pixel to a point: at two, Chromium tells a report's own page half its height, and
          // what is below that half is never drawn.
          await open({ figures }, { width, height: 2600, mode, scale: 1 });
          const blocks = tab.locator('[data-figure-block]');
          for (let i = 0; i < figures.length; i++) {
            const one = blocks.nth(i);
            await one.evaluate((element) => {
              element.scrollIntoView({ block: 'start' });
              element.closest('[data-radix-scroll-area-viewport]')!.scrollTop -= 24;
            });
            await one.locator('iframe[data-loaded="true"]').waitFor({ timeout: 20_000 });
            const frame = one.locator('iframe').contentFrame();
            await expect
              .poll(() => frame.locator('iframe[srcdoc]').count(), { timeout: 20_000 })
              .toBeGreaterThanOrEqual(Math.min(3, i ? 5 : 2));
            await still();
            await tab.waitForTimeout(800);
            // The frame stands 8px outside its box, as a figure's does.
            const { x, y, width: wide, height: tall } = (await one.boundingBox())!;
            await tab.screenshot({
              path: resolve(SHOTS!, `report-${mode}-${width}-${i}.png`),
              clip: {
                x: Math.max(0, x - 8),
                y: Math.max(0, y - 8),
                width: wide + 16,
                height: tall + 16,
              },
            });
          }
          await tab.context().close();
        }
    },
    600_000
  );

  it.runIf(SHOTS)(
    'pictures',
    async () => {
      if (!browser) return;
      mkdirSync(SHOTS!, { recursive: true });
      const figures = [
        example('volcano', { after: 'EPAS1 moved most in the hypoxia arm, and VHL fell.' }),
        example('boxplot', { after: 'Here it is again with larger words and other colors.' }),
        example(
          'volcano',
          { id: 'look', title: 'The same, as it was asked for' },
          {
            text: 'larger',
            palette: 'okabe-ito',
          }
        ),
        example('kaplan_meier'),
        example('heatmap'),
        example('gauge'),
        report(4),
        example('histogram', {
          unnamed: true,
          bare: true,
          tool: 'labtools__plot',
          uri: 'ui://labtools/plot',
        }),
      ];
      for (const mode of ['light', 'dark'])
        for (const width of [360, 900]) {
          await open({ figures }, { width, height: 900, mode });
          const blocks = tab.locator('[data-figure-block]');
          for (let i = 0; i < figures.length; i++) {
            const one = blocks.nth(i);
            await one.evaluate((element) => element.scrollIntoView({ block: 'center' }));
            await one.locator('iframe[data-loaded="true"]').waitFor({ timeout: 20_000 });
            await tab.waitForTimeout(500);
            const { x, y } = (await one.boundingBox())!;
            await point(x + 20, Math.max(20, y + 60));
            await tab.waitForTimeout(250);
            await tab.screenshot({ path: resolve(SHOTS!, `${mode}-${width}-${i}.png`) });
          }
          await tab.context().close();
        }
    },
    600_000
  );
});
