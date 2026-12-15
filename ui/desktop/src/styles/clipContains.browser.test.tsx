// @vitest-environment node
/**
 * A box that cuts or scrolls its content holds all of it, measured in Chromium.
 *
 * **The defect.** An absolutely positioned box belongs to its nearest positioned ancestor, so a
 * box that folds its content with `overflow: hidden` but is not positioned neither cuts nor
 * scrolls it. Every InfoTip describes its trigger with a 1px `sr-only` span, so every folded row
 * with help left one behind, and the page around the fold scrolled on into blank space: with
 * Advanced closed, Settings scrolled 3,238px for 1,446px of content (2026-12-14). The source rule
 * is in `clipContains.test.ts`; this file measures what it buys.
 *
 * **What is real.** The first half opens the real Settings page: `SettingsView` and the real
 * `AppSettingsSection` with all of its sections, bundled with esbuild and drawn by React, styled by
 * `main.css` compiled by Tailwind plus the stylesheets the components import. Only the daemon is
 * stubbed (the config context, `fetch`, the Electron bridge), so rows show their defaults. The
 * second half puts each shared fold of the app's stylesheets, closed, over a tall body ending in
 * a line of text that holds an `sr-only` span, inside a scroller, and asks the scroller for its
 * height.
 *
 * Each half ends with the instrument: the same page with the fix taken back out of the stylesheet
 * must show the defect, or the measurement proves nothing.
 *
 * Set `CLIP_SHOTS=<dir>` to save what Settings looked like in each state measured.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { WINDOW_MIN_WIDTH } from '../components/Layout/yieldLadder';

const here = dirname(fileURLToPath(import.meta.url));
const SRC = resolve(here, '..');
const SETTINGS = resolve(SRC, 'components/settings');
const requireFromDesktop = createRequire(resolve(here, '../../package.json'));

/** The window sizes: a laptop, and the window's floor at its shortest. */
const SIZES = [
  { width: 1440, height: 900 },
  { width: WINDOW_MIN_WIDTH, height: 600 },
] as const;

/** What a page may scroll past its last box. Rounding, never a row. */
const SLACK = 2;

/** The stylesheet with the fix taken back out: no base rule, and no `position` on `selectors`. */
function unfix(css: string, selectors: readonly string[]): string {
  const root = postcss.parse(css);
  const plain = (selector: string) => selector.replace(/\s+/g, ' ').replace(/"/g, "'");
  const hit = new Set<string>();
  let base = false;
  root.walkRules((rule) => {
    const selector = plain(rule.selector);
    if (selector.replace(/ /g, '').startsWith(':where(.overflow-hidden,')) {
      rule.remove();
      base = true;
      return;
    }
    const named = rule.selectors.map(plain).filter((one) => selectors.includes(one));
    if (named.length === 0) return;
    rule.walkDecls('position', (decl) => {
      decl.remove();
      for (const one of named) hit.add(one);
    });
  });
  if (!base) throw new Error('the base rule is not in the stylesheet');
  for (const selector of selectors)
    if (!hit.has(selector)) throw new Error(`no position to take out of ${selector}`);
  return root.toString();
}

async function tailwind(main: string, scan: string): Promise<string> {
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(main, { base: here, onDependency() {} });
  return compiler.build(new Scanner({}).scanFiles([{ content: scan, extension: 'html' }]));
}

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // try the next build
    }
  }
  return null;
};

/**
 * Every absolutely positioned box that sits inside a box that cuts or scrolls, without that box
 * being its containing block or inside it. The walk stops at what makes a containing block.
 */
const escapes = (tab: Page): Promise<string[]> =>
  tab.evaluate(() => {
    const name = (el: Element) =>
      el.tagName.toLowerCase() +
      [...el.classList]
        .slice(0, 3)
        .map((c) => '.' + c)
        .join('');
    const holds = (s: CSSStyleDeclaration) =>
      s.position !== 'static' ||
      s.transform !== 'none' ||
      s.perspective !== 'none' ||
      s.filter !== 'none' ||
      s.containerType !== 'normal' ||
      /layout|paint|strict|content/.test(s.contain) ||
      /transform|perspective|filter/.test(s.willChange);
    const found: string[] = [];
    for (const el of document.body.querySelectorAll('*')) {
      const style = getComputedStyle(el);
      if (style.position !== 'absolute' || style.display === 'none') continue;
      for (let up = el.parentElement; up && up !== document.body; up = up.parentElement) {
        const s = getComputedStyle(up);
        if (s.overflowX !== 'visible' || s.overflowY !== 'visible') {
          if (!holds(s)) found.push(`${name(el)} escapes ${name(up)}`);
        }
        if (holds(s)) break;
      }
    }
    return found;
  });

// ---------------------------------------------------------------------------------------------
// The real Settings page
// ---------------------------------------------------------------------------------------------

/** The daemon, the way a bare page has none: every config read answers nothing. */
const STUBS: Array<{ filter: RegExp; contents: string }> = [
  {
    filter: /\/ConfigContext$/,
    contents: `
      const base = {
        config: {}, providersList: [], extensionsList: [], extensionWarnings: [],
        read: async () => undefined,
        getProviders: async () => [],
        getExtensions: async () => [],
        getProviderModels: async () => [],
      };
      const api = new Proxy(base, {
        get: (target, key) => (key in target ? target[key] : async () => undefined),
      });
      export const useConfig = () => api;
      export const usePrivacyTiersEnabled = () => true;
      export const usePrivacyTiersRecord = () => null;
      export const useExtensionsListIfProvided = () => [];
      export class MalformedConfigError extends Error {}
      export const CONFIG_READ_REUSE_MS = 2000;
      export const ConfigProvider = ({ children }) => children;
    `,
  },
];

function stubPlugin(): Plugin {
  return {
    name: 'clip-contains-stubs',
    setup(b) {
      for (const { filter, contents } of STUBS) {
        b.onResolve({ filter }, (args) => ({
          path: args.path,
          namespace: 'stub',
          pluginData: contents,
        }));
      }
      b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({
        contents: args.pluginData as string,
        loader: 'js',
        resolveDir: here,
      }));
    },
  };
}

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { ThemeProvider } from '${SRC}/contexts/ThemeContext';
import { ModelAndProviderProvider } from '${SRC}/components/ModelAndProviderContext';
import SettingsView from '${SETTINGS}/SettingsView';

createRoot(document.getElementById('root')!).render(
  <ThemeProvider>
    <ModelAndProviderProvider>
      <MemoryRouter>
        <div id="shell">
          <SettingsView onClose={() => {}} setView={() => {}} viewOptions={{}} />
        </div>
      </MemoryRouter>
    </ModelAndProviderProvider>
  </ThemeProvider>
);
`;

/** What the page's stylesheet takes out to put the Settings defect back. */
const SETTINGS_FOLD = ['.br-settings-collapse > div'] as const;

type Prepared = { script: string; css: string };

async function prepareSettings(): Promise<{ fixed: Prepared; unfixed: Prepared }> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    outdir: '/clip-contains',
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    plugins: [stubPlugin()],
    define: { 'process.env.NODE_ENV': '"production"' },
    loader: { '.svg': 'dataurl', '.png': 'dataurl', '.woff2': 'dataurl' },
    logLevel: 'silent',
  });
  const script = out.outputFiles.find((file) => file.path.endsWith('.js'))!.text;
  const componentCss = out.outputFiles.find((file) => file.path.endsWith('.css'))?.text ?? '';
  const main = readFileSync(resolve(here, 'main.css'), 'utf8');
  const css = `${await tailwind(main, script)}\n${componentCss}`;
  return {
    fixed: { script, css },
    unfixed: { script, css: unfix(css, SETTINGS_FOLD) },
  };
}

/**
 * The Electron bridge, answering every question with nothing: any member is a function, and what
 * it returns is the same again (an unsubscribe, a handle) and also settles, as a promise, to
 * nothing.
 */
const BRIDGE = `
  const nothing = () => new Proxy(function () {}, {
    get: (_, key) =>
      key === 'then' || key === 'catch' || key === 'finally'
        ? (...args) => Promise.resolve(undefined)[key](...args)
      : key === Symbol.toPrimitive || key === 'toString' || key === 'valueOf' ? () => ''
      : typeof key === 'symbol' ? undefined
      : nothing(),
    apply: () => nothing(),
  });
  window.electron = new Proxy({ platform: 'darwin' }, {
    get: (target, key) => (key in target ? target[key] : nothing()),
  });
  window.appConfig = { get: () => undefined, getAll: () => ({}) };
  window.fetch = () => Promise.resolve(new Response('{}', {
    status: 404, headers: { 'content-type': 'application/json' },
  }));
`;

type PageMeasure = { scroll: number; client: number; content: number; escapes: string[] };

/** The Settings scroller's height against the height of what it holds, in one frame. */
async function measureSettings(tab: Page): Promise<PageMeasure> {
  const box = await tab.evaluate(() => {
    const viewport = document.querySelector<HTMLElement>(
      '.br-scroll-root > [data-radix-scroll-area-viewport]'
    )!;
    const content = viewport.firstElementChild as HTMLElement;
    return {
      scroll: viewport.scrollHeight,
      client: viewport.clientHeight,
      content: content.getBoundingClientRect().height,
    };
  });
  return { ...box, escapes: await escapes(tab) };
}

/** Wait for the fold's transition, whichever way it runs. */
const settle = (tab: Page) =>
  tab.evaluate(() =>
    Promise.all(document.getAnimations().map((a) => a.finished.catch(() => undefined)))
  );

// ---------------------------------------------------------------------------------------------
// Every shared fold
// ---------------------------------------------------------------------------------------------

/**
 * A tall body ending in the kind of box that escaped: an InfoTip's hidden description, in a line
 * of text, as in a settings row's label. Measured 2026-12-14: Chromium adds such a box to the
 * scroller that is its containing block when it sits in a line, and not when it stands alone.
 */
const BODY = `<div style="height:1200px">Rows</div><p>The last row <span class="sr-only">Help for it.</span></p>`;

type Fold = {
  name: string;
  /** The fold, closed, around `BODY`. */
  markup: string;
  /** The stylesheets that hold its rules, besides `main.css`. */
  sheets?: string[];
  /** The rules whose `position` holds it (none for a Tailwind utility, which the base rule holds). */
  selectors: string[];
};

const FOLDS: Fold[] = [
  {
    name: 'Settings, Advanced closed',
    markup: `<div class="br-settings-collapse" aria-hidden="true"><div>${BODY}</div></div>`,
    sheets: ['components/settings/settings.css'],
    selectors: ['.br-settings-collapse > div'],
  },
  {
    name: 'Home usage card, hidden',
    markup: `<div class="biorouter-home-usage" data-fit="hidden">${BODY}</div>`,
    selectors: [
      ".biorouter-home-usage[data-fit='hidden']",
      ".biorouter-home-usage[data-fit='compact'] .br-usage-card-extra",
    ],
  },
  {
    name: 'Home usage card, compact',
    markup: `<div class="biorouter-home-usage" data-fit="compact"><div class="br-usage-card-extra">${BODY}</div></div>`,
    selectors: [
      ".biorouter-home-usage[data-fit='hidden']",
      ".biorouter-home-usage[data-fit='compact'] .br-usage-card-extra",
    ],
  },
  {
    name: 'a disclosure, half closed',
    markup: `<div class="biorouter-disclosure-panel" data-state="closed" style="height:200px">${BODY}</div>`,
    selectors: ['.biorouter-disclosure-panel'],
  },
  {
    name: 'a copy field, folded',
    markup: `<div class="biorouter-copy-field" data-clamp="collapsed"><div class="biorouter-copy-field-value">${BODY}</div><button>Copy</button></div>`,
    selectors: [".biorouter-copy-field[data-clamp='collapsed'] .biorouter-copy-field-value"],
  },
  {
    name: 'a long Crew message, folded',
    markup: `<div class="crew-message-body" data-clamped="true" style="--crew-clamp-height:200px">${BODY}</div>`,
    sheets: ['components/crew/timeline/timeline.css'],
    selectors: [".crew-message-body[data-clamped='true']"],
  },
  {
    name: 'a call preview',
    markup: `<div class="br-tool-preview" style="height:200px">${BODY}</div>`,
    sheets: ['components/tool-call.css'],
    selectors: ['.br-tool-preview'],
  },
  {
    name: 'a fold drawn with Tailwind utilities',
    markup: `<div class="max-h-[200px] overflow-hidden">${BODY}</div>`,
    selectors: [],
  },
  {
    name: 'a dialog body that scrolls, drawn with Tailwind utilities',
    markup: `<div class="flex h-[200px] flex-col"><div class="min-h-0 flex-1 overflow-y-auto">${BODY}</div></div>`,
    selectors: [],
  },
];

/** Every fold in one page, each in its own 300px scroller. */
const foldsPage = (css: string) =>
  `<!doctype html><html><head><meta charset="utf-8"><style>${css}
    .fixture { position: relative; height: 300px; width: 480px; overflow: auto; margin: 8px; }
  </style></head><body style="margin:0">` +
  FOLDS.map((fold, i) => `<div class="fixture" id="fold-${i}">${fold.markup}</div>`).join('') +
  `</body></html>`;

/** How far each scroller scrolls past its last in-flow box. */
const pastTheEnd = (tab: Page): Promise<number[]> =>
  tab.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>('.fixture')].map((fixture) => {
      const top = fixture.getBoundingClientRect().top - fixture.scrollTop;
      const bottom = Math.max(
        ...[...fixture.children].map((child) => child.getBoundingClientRect().bottom - top)
      );
      return fixture.scrollHeight - Math.max(fixture.clientHeight, Math.ceil(bottom));
    })
  );

async function openFolds(browser: Browser, css: string): Promise<Page> {
  const tab = await browser.newPage({ viewport: { width: 520, height: 900 } });
  await tab.setContent(foldsPage(css));
  // Hold the disclosure half way through its close, where it clips and still has height.
  await tab.evaluate(() => {
    for (const animation of document.getAnimations()) {
      animation.pause();
      animation.currentTime = Number(animation.effect?.getTiming().duration ?? 0) / 2;
    }
  });
  return tab;
}

describe('a box that cuts or scrolls its content holds all of it', () => {
  let browser: Browser | null = null;
  let settings: { fixed: Prepared; unfixed: Prepared } | null = null;
  let folds = { fixed: '', unfixed: [] as string[] };

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the clip tests.');
      return;
    }
    settings = await prepareSettings();
    const markup = FOLDS.map((fold) => fold.markup).join('\n');
    const sheets = [...new Set(FOLDS.flatMap((fold) => fold.sheets ?? []))]
      .map((sheet) => readFileSync(resolve(SRC, sheet), 'utf8'))
      .join('\n');
    const css = `${await tailwind(readFileSync(resolve(here, 'main.css'), 'utf8'), markup)}\n${sheets}`;
    folds = { fixed: css, unfixed: FOLDS.map((fold) => unfix(css, fold.selectors)) };
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function openSettings(prepared: Prepared, size: { width: number; height: number }) {
    const tab = await browser!.newPage({ viewport: size, reducedMotion: 'reduce' });
    // An origin of its own, so the page has the storage Settings reads.
    const html =
      `<!doctype html><html><head><meta charset="utf-8"><style>${prepared.css}
        #shell { height: 100vh; display: flex; flex-direction: column; }</style>
        <script>${BRIDGE}</script></head>` +
      `<body style="margin:0;background:var(--background-canvas)"><div id="root"></div></body></html>`;
    await tab.route('http://settings.test/', (route) =>
      route.fulfill({ body: html, contentType: 'text/html' })
    );
    await tab.goto('http://settings.test/');
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(String(error.stack ?? error)));
    await tab.addScriptTag({ content: prepared.script });
    await tab
      .getByRole('button', { name: 'Show advanced settings' })
      .waitFor({ timeout: 20_000 })
      .catch((error) => {
        throw new Error(`Settings did not draw: ${errors.join('; ') || String(error)}`);
      });
    await settle(tab);
    return tab;
  }

  for (const size of SIZES) {
    const at = `${size.width}x${size.height}`;

    it(`Settings scrolls no further than its content, Advanced closed and open, at ${at}`, async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openSettings(settings!.fixed, size);
      try {
        const sections = await tab.locator('.biorouter-settings-section').count();
        expect(sections, 'the real sections, not a stub').toBeGreaterThan(5);
        for (const state of ['closed', 'open', 'closed again']) {
          if (state !== 'closed') {
            const name = state === 'open' ? 'Show advanced settings' : 'Hide advanced settings';
            await tab.getByRole('button', { name }).click();
            await settle(tab);
          }
          const m = await measureSettings(tab);
          if (process.env.CLIP_SHOTS)
            await tab.screenshot({
              path: `${process.env.CLIP_SHOTS}/settings-${at}-${state}.png`,
              fullPage: true,
            });
          const label = `${state}: ${JSON.stringify(m)}`;
          expect(m.escapes, label).toEqual([]);
          expect(m.scroll, label).toBeLessThanOrEqual(Math.max(m.client, m.content) + SLACK);
        }
      } finally {
        await tab.close();
      }
    }, 120_000);
  }

  it('the instrument: without the fix, closed Settings scrolls on into blank space', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await openSettings(settings!.unfixed, SIZES[0]);
    try {
      const m = await measureSettings(tab);
      expect(m.escapes.length, JSON.stringify(m)).toBeGreaterThan(0);
      expect(m.scroll - Math.max(m.client, m.content), JSON.stringify(m)).toBeGreaterThan(500);
    } finally {
      await tab.close();
    }
  }, 120_000);

  it('no shared fold scrolls the page past its own end', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await openFolds(browser!, folds.fixed);
    try {
      const past = await pastTheEnd(tab);
      expect(
        FOLDS.map((fold, i) => `${fold.name}: ${past[i]}px`),
        (await escapes(tab)).join('\n')
      ).toEqual(FOLDS.map((fold) => `${fold.name}: 0px`));
      expect(await escapes(tab)).toEqual([]);
    } finally {
      await tab.close();
    }
  }, 120_000);

  it('the instrument: each fold without its fix scrolls on into blank space', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [i, fold] of FOLDS.entries()) {
      const tab = await openFolds(browser!, folds.unfixed[i]);
      try {
        expect((await pastTheEnd(tab))[i], fold.name).toBeGreaterThan(500);
      } finally {
        await tab.close();
      }
    }
  }, 180_000);
});
