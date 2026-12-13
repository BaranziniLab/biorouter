// @vitest-environment node
// Exercise the real launch controller and inline B1 SVG with the compiled app stylesheet.
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { GENERATED_THEMES } from './styles/themes.generated';
import { fontScale } from '../vite-plugins/fontScale.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const DESKTOP = resolve(here, '..');
const STYLES = resolve(here, 'styles');
const requireFromDesktop = createRequire(resolve(DESKTOP, 'package.json'));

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

const MARK_ENTRY = `
import { createRoot } from 'react-dom/client';
import { BioRouterMark } from './BioRouterMark';
createRoot(document.getElementById('root')!).render(
  <BioRouterMark variant="compact" style={{ width: 44, height: 40, display: 'block' }} />
);
`;

/**
 * What `renderer.tsx` mounts, reduced to the two parts that matter to the hand-off: the app's real
 * `ThemeProvider`, and `DismissBootSplash` as its SIBLING, which React runs after the provider's
 * own effect. A copy of either would test the copy.
 */
const MOUNT_ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { ThemeProvider } from './contexts/ThemeContext';
function DismissBootSplash() {
  React.useEffect(() => {
    window.__brBootSplash?.dismiss();
  }, []);
  return null;
}
createRoot(document.getElementById('root')!).render(
  <>
    <ThemeProvider>
      <div />
    </ThemeProvider>
    <DismissBootSplash />
  </>
);
`;

const noCss: Plugin = {
  name: 'nocss',
  setup(b) {
    b.onLoad({ filter: /\.css$/ }, () => ({ contents: '', loader: 'js' }));
  },
};

const FAMILIES = ['parchment', 'alma-mater', 'roche-limit'] as const;

type Ink = { left: number; right: number; top: number; bottom: number };

describe('The boot splash draws the mark at rest on the page ground (FR-R1-7)', () => {
  let browser: Browser | null = null;
  let css = '';
  let markScript = '';
  let mountScript = '';
  let indexHtml = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the boot splash browser tests.');
      return;
    }
    const bundle = await build({
      stdin: {
        contents: MARK_ENTRY,
        loader: 'tsx',
        resolveDir: resolve(here, 'components', 'icons'),
        sourcefile: 'entry.tsx',
      },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
      plugins: [noCss],
      logLevel: 'silent',
    });
    markScript = bundle.outputFiles[0].text;
    const mount = await build({
      stdin: {
        contents: MOUNT_ENTRY,
        loader: 'tsx',
        resolveDir: here,
        sourcefile: 'mount.tsx',
      },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
      plugins: [noCss],
      logLevel: 'silent',
    });
    mountScript = mount.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    const tailwind = compiler.build(
      new Scanner({}).scanFiles([{ content: markScript, extension: 'js' }])
    );
    css = (await postcss([fontScale()]).process(tailwind, { from: undefined })).css;

    // The shipped page, with the stylesheet inlined where the <link> was and the React entry
    // dropped. Each swap is asserted, so a markup change cannot leave this testing a stub.
    const source = readFileSync(resolve(DESKTOP, 'index.html'), 'utf8');
    const link = /<link href="\.\/src\/styles\/main\.css" rel="stylesheet"\/>/;
    const entry = /<script type="module" src="\.\/src\/renderer\.tsx"><\/script>/;
    if (!link.test(source) || !entry.test(source)) {
      throw new Error('index.html no longer has the stylesheet link or the renderer entry');
    }
    indexHtml = source.replace(link, () => `<style>${css}</style>`).replace(entry, '');
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /** The real page at an http origin (so localStorage works), theme chosen the way the app does. */
  async function openSplash(
    options: {
      width?: number;
      height?: number;
      dark?: boolean;
      family?: (typeof FAMILIES)[number];
      media?: { forcedColors?: 'active'; reducedMotion?: 'reduce' };
      scale?: number;
      /** `stored`: a saved choice (the default). `none`: a fresh install, so the OS decides.
       *  `blocked`: storage that throws on every read. */
      storage?: 'stored' | 'none' | 'blocked';
    } = {}
  ): Promise<Page> {
    const {
      width = 1440,
      height = 900,
      dark = false,
      family = 'parchment',
      media,
      scale,
      storage = 'stored',
    } = options;
    const ctx = await browser!.newContext({
      viewport: { width, height },
      colorScheme: dark ? 'dark' : 'light',
      deviceScaleFactor: scale ?? 1,
      ...(media?.forcedColors ? { forcedColors: media.forcedColors } : {}),
      ...(media?.reducedMotion ? { reducedMotion: media.reducedMotion } : {}),
    });
    const tab = await ctx.newPage();
    if (storage === 'stored') {
      await tab.addInitScript(
        ([fam, isDark]) => {
          localStorage.setItem('theme_family', fam as string);
          localStorage.setItem('theme', isDark ? 'dark' : 'light');
          localStorage.setItem('use_system_theme', 'false');
        },
        [family, dark] as const
      );
    } else if (storage === 'blocked') {
      await tab.addInitScript(() => {
        Storage.prototype.getItem = () => {
          throw new Error('storage is blocked');
        };
      });
    }
    await tab.route('http://splash.test/', (route) =>
      route.fulfill({ body: indexHtml, contentType: 'text/html' })
    );
    await tab.route('http://splash.test/fonts/**', (route) => route.abort());
    await tab.goto('http://splash.test/');
    return tab;
  }

  /** Resolves in the first animation frame the splash is on screen, with what that frame holds. */
  const firstFrame = (tab: Page) =>
    tab.evaluate(
      () =>
        new Promise<{
          outlineCount: number;
          animations: string[];
          partOpacities: string[];
          partFilters: string[];
          bioLeft: number;
        }>((res) => {
          const tick = () => {
            const splash = window.__brBootSplash;
            if (splash && splash.isShown()) {
              const parts = [...document.querySelectorAll('#br-boot .br-mark > *')];
              res({
                outlineCount: parts.filter((part) => part.matches('path')).length,
                animations: document
                  .getAnimations()
                  .map(
                    (a) => (a as unknown as { animationName?: string }).animationName ?? 'other'
                  ),
                partOpacities: parts.map((p) => getComputedStyle(p).opacity),
                partFilters: parts.map((p) => getComputedStyle(p).filter),
                bioLeft: document.querySelector('#br-boot .br-mark path')!.getBoundingClientRect()
                  .left,
              });
              return;
            }
            requestAnimationFrame(tick);
          };
          requestAnimationFrame(tick);
        })
    );

  /** The ink of whatever is drawn above `limitY` (CSS px), read from a real screenshot. */
  async function inkAbove(tab: Page, limitY: number, scale: number): Promise<Ink> {
    const png = await tab.screenshot();
    const scratch = await browser!.newPage();
    try {
      return await scratch.evaluate(
        async ([b64, limit, dpr]) => {
          const img = new Image();
          img.src = `data:image/png;base64,${b64}`;
          await img.decode();
          const canvas = document.createElement('canvas');
          canvas.width = img.width;
          canvas.height = img.height;
          const g = canvas.getContext('2d')!;
          g.drawImage(img, 0, 0);
          const { data } = g.getImageData(0, 0, img.width, img.height);
          const ground = [data[0], data[1], data[2]];
          let left = img.width;
          let right = -1;
          let top = img.height;
          let bottom = -1;
          const rows = Math.min(img.height, Math.floor((limit as number) * (dpr as number)));
          for (let y = 0; y < rows; y++) {
            for (let x = 0; x < img.width; x++) {
              const i = (y * img.width + x) * 4;
              const d =
                Math.abs(data[i] - ground[0]) +
                Math.abs(data[i + 1] - ground[1]) +
                Math.abs(data[i + 2] - ground[2]);
              if (d > 90) {
                if (x < left) left = x;
                if (x > right) right = x;
                if (y < top) top = y;
                if (y > bottom) bottom = y;
              }
            }
          }
          const s = dpr as number;
          return { left: left / s, right: (right + 1) / s, top: top / s, bottom: (bottom + 1) / s };
        },
        [png.toString('base64'), limitY, scale] as const
      );
    } finally {
      await scratch.close();
    }
  }

  /** How many pixels of the splash's box differ visibly from the component's 44 by 40. */
  async function differingPixels(app: Page, tab: Page) {
    const clip = { x: 0, y: 0, width: 44, height: 40 };
    const appPng = await app.screenshot({ clip });
    const box = await tab.evaluate(() => {
      const r = document.querySelector('#br-boot .br-mark')!.getBoundingClientRect();
      return { x: r.left, y: r.top, width: r.width, height: r.height };
    });
    // The splash sits on the page ground, the component on white: both are white in light mode.
    const splashPng = await tab.screenshot({ clip: box });
    const scratch = await browser!.newPage();
    try {
      return await scratch.evaluate(
        async ([a, b]) => {
          const read = async (b64: string) => {
            const img = new Image();
            img.src = `data:image/png;base64,${b64}`;
            await img.decode();
            const c = document.createElement('canvas');
            c.width = img.width;
            c.height = img.height;
            const g = c.getContext('2d')!;
            g.drawImage(img, 0, 0);
            return g.getImageData(0, 0, img.width, img.height).data;
          };
          const [da, db] = [await read(a), await read(b)];
          let n = 0;
          for (let i = 0; i < da.length; i += 4) {
            const d =
              Math.abs(da[i] - db[i]) +
              Math.abs(da[i + 1] - db[i + 1]) +
              Math.abs(da[i + 2] - db[i + 2]);
            if (d > 48) n += 1;
          }
          return { n, total: da.length / 4 };
        },
        [appPng.toString('base64'), splashPng.toString('base64')] as const
      );
    } finally {
      await scratch.close();
    }
  }

  it('matches the React B1 artwork pixel for pixel with font loading blocked', async () => {
    if (!browser) return;
    const app = await browser.newPage({ viewport: { width: 400, height: 200 } });
    const tab = await openSplash();
    try {
      await app.setContent(
        `<!doctype html><style>${css}</style><body style="margin:0;background:#fff"><div id="root"></div></body>`
      );
      await app.addScriptTag({ content: markScript });
      await app.waitForSelector('#root svg rect');
      await firstFrame(tab);
      expect(await differingPixels(app, tab)).toEqual({ n: 0, total: 44 * 40 });
    } finally {
      await app.close();
      await tab.context().close();
    }
  }, 60_000);

  it("paints the page's own canvas in every family and mode, and the window ground under it", async () => {
    if (!browser) return;
    const tab = await openSplash();
    await firstFrame(tab);
    const grounds = await tab.evaluate(
      ({ families, themes }) => {
        const root = document.documentElement;
        const splash = document.getElementById('br-boot')!;
        const probe = document.createElement('i');
        document.body.appendChild(probe);
        const read = (token: string) => {
          probe.style.background = `var(${token})`;
          return getComputedStyle(probe).backgroundColor;
        };
        const out: {
          scope: string;
          splash: string;
          canvas: string;
          app: string;
          windowGround: string;
          muted: string;
        }[] = [];
        for (const family of families) {
          for (const dark of [false, true]) {
            root.setAttribute('data-theme', family);
            root.classList.toggle('dark', dark);
            probe.style.background = themes[family][dark ? 'dark' : 'light'].appGround;
            out.push({
              windowGround: getComputedStyle(probe).backgroundColor,
              scope: `${family} ${dark ? 'dark' : 'light'}`,
              splash: getComputedStyle(splash).backgroundColor,
              canvas: read('--background-canvas'),
              app: read('--background-app'),
              muted: read('--background-muted'),
            });
          }
        }
        return out;
      },
      { families: [...FAMILIES], themes: GENERATED_THEMES }
    );
    expect(grounds).toHaveLength(6);
    for (const g of grounds) {
      expect(g.splash, `${g.scope}: the splash ground is the page canvas`).toBe(g.canvas);
      expect(g.app, `${g.scope}: the native window ground`).toBe(g.windowGround);
      expect(g.splash, `${g.scope}: never the muted grey it used to be`).not.toBe(g.muted);
    }
    await tab.context().close();
  }, 60_000);

  it('appears whole in its first frame: both outlines drawn, nothing fading, sliding or blurred', async () => {
    if (!browser) return;
    for (const dark of [false, true]) {
      const tab = await openSplash({ dark });
      const first = await firstFrame(tab);
      expect(first.outlineCount).toBe(2);
      expect(first.partOpacities).toHaveLength(4);
      // The only animation on the screen is the sweep.
      expect(first.animations).toEqual(['br-boot-sweep']);
      expect(new Set(first.partOpacities)).toEqual(new Set(['1']));
      expect(new Set(first.partFilters)).toEqual(new Set(['none']));
      // And the letters do not move over the frames after it (no slide-in).
      const later = await tab.evaluate(
        () =>
          new Promise<number[]>((res) => {
            const lefts: number[] = [];
            const tick = () => {
              lefts.push(
                document.querySelector('#br-boot .br-mark path')!.getBoundingClientRect().left
              );
              if (lefts.length < 20) requestAnimationFrame(tick);
              else res(lefts);
            };
            requestAnimationFrame(tick);
          })
      );
      expect(new Set(later.map((n) => n.toFixed(2))).size, 'the lockup moved between frames').toBe(
        1
      );
      expect(later[0].toFixed(2)).toBe(first.bioLeft.toFixed(2));
      await tab.context().close();
    }
  }, 60_000);

  it("sits the mark's ink at the window's centre, with the sweep a fixed distance below", async () => {
    if (!browser) return;
    // 1440 x 900 is the usual window; 1048 x 700 a small one (it was the smallest until the
    // window's floor moved to 721 on 2026-11-19).
    for (const [width, height] of [
      [1440, 900],
      [1048, 700],
    ] as const) {
      const tab = await openSplash({ width, height, scale: 2 });
      await firstFrame(tab);
      const sweep = await tab.evaluate(() => {
        const r = document.querySelector('#br-boot .br-sweep')!.getBoundingClientRect();
        return { top: r.top, left: r.left, width: r.width, height: r.height };
      });
      const ink = await inkAbove(tab, sweep.top - 4, 2);
      const label = `${width}x${height}`;
      expect(
        Math.abs((ink.left + ink.right) / 2 - width / 2),
        `${label}: ink centre x`
      ).toBeLessThanOrEqual(1);
      expect(
        Math.abs((ink.top + ink.bottom) / 2 - height / 2),
        `${label}: ink centre y`
      ).toBeLessThanOrEqual(1);
      // The sweep is centred under it, a small fixed distance from the underline.
      expect(
        Math.abs(sweep.left + sweep.width / 2 - width / 2),
        `${label}: sweep centre x`
      ).toBeLessThanOrEqual(0.5);
      expect(
        sweep.top - ink.bottom,
        `${label}: gap from the underline to the sweep`
      ).toBeGreaterThanOrEqual(20);
      expect(
        sweep.top - ink.bottom,
        `${label}: gap from the underline to the sweep`
      ).toBeLessThanOrEqual(28);
      await tab.context().close();
    }
  }, 90_000);

  it('keeps the mark in the brand inks in every family, with teal on dark Alma Mater', async () => {
    if (!browser) return;
    const inks: Record<string, string[]> = {};
    for (const family of FAMILIES) {
      for (const dark of [false, true]) {
        const tab = await openSplash({ family, dark });
        await firstFrame(tab);
        inks[`${family} ${dark ? 'dark' : 'light'}`] = await tab.evaluate(() => [
          getComputedStyle(document.querySelector('#br-boot .br-mark path.br-navy')!).fill,
          getComputedStyle(document.querySelector('#br-boot .br-mark path.br-coral')!).fill,
          getComputedStyle(document.querySelector('#br-boot .br-mark rect.br-navy')!).fill,
          getComputedStyle(document.querySelector('#br-boot .br-mark rect.br-coral')!).fill,
        ]);
        await tab.context().close();
      }
    }
    for (const [scope, got] of Object.entries(inks)) {
      const dark = scope.endsWith('dark');
      const navy = !dark
        ? 'rgb(5, 32, 73)'
        : scope.startsWith('alma-mater')
          ? 'rgb(24, 163, 172)'
          : 'rgb(118, 151, 201)';
      const coral = dark ? 'rgb(212, 122, 84)' : 'rgb(184, 90, 50)';
      expect(got, scope).toEqual([navy, coral, navy, coral]);
    }
  }, 120_000);

  it('reads in the one ink forced colours guarantees, instead of navy on a canvas it did not choose', async () => {
    if (!browser) return;
    const tab = await openSplash({ media: { forcedColors: 'active' } });
    await firstFrame(tab);
    const fills = await tab.evaluate(() => {
      const probe = document.createElement('i');
      probe.style.color = 'CanvasText';
      document.body.appendChild(probe);
      const canvasText = getComputedStyle(probe).color;
      return {
        canvasText,
        bio: getComputedStyle(document.querySelector('#br-boot path.br-navy')!).fill,
        router: getComputedStyle(document.querySelector('#br-boot path.br-coral')!).fill,
        bar: getComputedStyle(document.querySelector('#br-boot rect.br-navy')!).fill,
        barRight: getComputedStyle(document.querySelector('#br-boot rect.br-coral')!).fill,
      };
    });
    expect(fills.bio).toBe(fills.canvasText);
    expect(fills.router).toBe(fills.canvasText);
    expect(fills.bar).toBe(fills.canvasText);
    expect(fills.barRight).toBe(fills.canvasText);
    await tab.context().close();
  }, 60_000);

  it('stands still under reduced motion: the sweep stops and the logo is exactly where it was', async () => {
    if (!browser) return;
    const calm = await openSplash({ media: { reducedMotion: 'reduce' } });
    const first = await firstFrame(calm);
    expect(first.animations, 'nothing animates under reduced motion').toEqual([]);
    const calmBox = await calm.evaluate(() => {
      const r = document.querySelector('#br-boot .br-mark')!.getBoundingClientRect();
      return [r.left, r.top, r.width, r.height];
    });
    await calm.context().close();

    const moving = await openSplash();
    await firstFrame(moving);
    const movingBox = await moving.evaluate(() => {
      const r = document.querySelector('#br-boot .br-mark')!.getBoundingClientRect();
      return [r.left, r.top, r.width, r.height];
    });
    await moving.context().close();
    expect(calmBox).toEqual(movingBox);
  }, 60_000);

  /** The classes <html> carries once the page's own theme script has run, nothing else added. */
  const modeClasses = (tab: Page) =>
    tab.evaluate(() => [...document.documentElement.classList].sort());

  it('stamps the mode on <html> before React, light as well as dark, whatever storage holds (FR-R4-1)', async () => {
    if (!browser) return;
    // The theme provider decides "did the mode change?" from this class. A light page used to
    // carry no class at all, so every light mount looked like a change from nothing to light.
    const cases = [
      { storage: 'stored', dark: false, want: ['light'] },
      { storage: 'stored', dark: true, want: ['dark'] },
      { storage: 'none', dark: false, want: ['light'] },
      { storage: 'none', dark: true, want: ['dark'] },
      { storage: 'blocked', dark: false, want: ['light'] },
      { storage: 'blocked', dark: true, want: ['dark'] },
    ] as const;
    for (const { storage, dark, want } of cases) {
      const tab = await openSplash({ storage, dark });
      expect(
        await modeClasses(tab),
        `${storage} storage, ${dark ? 'dark' : 'light'} system`
      ).toEqual(want);
      // The theme script retries once the document is parsed; that second run changes nothing.
      await tab.waitForTimeout(120);
      expect(await modeClasses(tab), `${storage} storage, after the retry`).toEqual(want);
      await tab.context().close();
    }
  }, 90_000);

  it('fades out over its 260ms when the app mounts, in light and in dark, with the mode saved or not (FR-R4-1)', async () => {
    if (!browser) return;
    // Every launch path: a saved choice, a fresh install following the OS, in both modes.
    const cases = [
      { storage: 'stored', dark: false },
      { storage: 'stored', dark: true },
      { storage: 'none', dark: false },
      { storage: 'none', dark: true },
    ] as const;
    for (const { storage, dark } of cases) {
      const label = `${storage} storage, ${dark ? 'dark' : 'light'}`;
      const tab = await openSplash({ storage, dark });
      await firstFrame(tab);

      // Read in the same task as the dismissal, before any frame: what the style engine makes of
      // `br-out` is decided by what <html> carries at that moment, so this is the whole question.
      await tab.evaluate(() => {
        const splash = window.__brBootSplash!;
        const real = splash.dismiss;
        splash.dismiss = () => {
          real();
          const el = document.getElementById('br-boot')!;
          const root = document.documentElement;
          (window as unknown as { __dismissProbe: unknown }).__dismissProbe = {
            switching: root.classList.contains('biorouter-theme-switching'),
            transitionDuration: getComputedStyle(el).transitionDuration,
            fades: el
              .getAnimations()
              .filter(
                (a) =>
                  (a as unknown as { transitionProperty?: string }).transitionProperty === 'opacity'
              )
              .map((a) => Number(a.effect!.getTiming().duration)),
          };
        };
      });
      await tab.addScriptTag({ content: mountScript });
      // React commits on its own schedule; the probe exists once the dismissal has run.
      await tab.waitForFunction(
        () => (window as unknown as { __dismissProbe?: unknown }).__dismissProbe !== undefined,
        null,
        { timeout: 10_000 }
      );
      const probe = await tab.evaluate(
        () =>
          (
            window as unknown as {
              __dismissProbe: { switching: boolean; transitionDuration: string; fades: number[] };
            }
          ).__dismissProbe
      );

      expect(probe.switching, `${label}: the mount is not a theme change`).toBe(false);
      expect(probe.transitionDuration, `${label}: the fade keeps its duration`).toBe('0.26s');
      expect(probe.fades, `${label}: an opacity transition is running on the splash`).toEqual([
        260,
      ]);

      // And it still takes itself down once the fade has run.
      await tab.waitForFunction(() => !document.getElementById('br-boot'), null, {
        timeout: 10_000,
      });
      await tab.context().close();
    }
  }, 120_000);
});
