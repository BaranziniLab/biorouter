// @vitest-environment node
/**
 * Applications while it loads: the placeholder rows are the rows that replace them, measured in a
 * real layout engine at every Text size.
 *
 * The page draws three placeholder rows until `GET /apps` answers (`ApplicationItemSkeleton`),
 * then the real rows in their place. A placeholder row that is a different height, or whose icon
 * place is a different size or sits elsewhere, makes every row jump when the list arrives. jsdom
 * lays nothing out, so this file bundles the real `ApplicationsView` with esbuild, compiles
 * `styles/main.css` with Tailwind and then with the Text size plugin the app's build runs
 * (`vite-plugins/fontScale.mjs`), holds the daemon's `GET /apps` at the network, measures the
 * placeholders, lets the answer through and measures the rows.
 *
 * ⚠ The Text size plugin is the point. It scales line heights, padding, margins and gaps by
 * `--app-font-scale` (Small 1, Standard 1.07, the default, and Large 1.15) and leaves widths and
 * heights alone. Placeholder bars stacked by their fixed heights left the icon's 36px to set the
 * row, while the two real lines grew to 38.5px at Standard. A harness without the plugin (the other
 * Applications browser tests) lays everything out at Small, where the two still matched.
 *
 * Set `VIEWS_A_SHOTS` to a directory to also write a screenshot of each state.
 */
import { mkdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { applicationConfig } from './applicationConfig.fixture';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../vite-plugins/fontScale.mjs';
import { FONT_SIZE_SCALE } from '../../hooks/useFontSize';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));
const SHOTS = process.env.VIEWS_A_SHOTS;
const ORIGIN = 'http://harness.test';

// The client is told where its daemon is, as `renderer.tsx` does, so the icon store asks
// `GET /icons` and the rows draw their tiles rather than the empty place kept until it answers.
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { client } from '../../api/client.gen';
import ApplicationsView from './ApplicationsView';

client.setConfig({ baseUrl: '${ORIGIN}', headers: { 'X-Secret-Key': 'test-secret' } });

createRoot(document.getElementById('root')!).render(
  <div style={{ height: '100vh' }}>
    <MemoryRouter>
      <ApplicationsView />
    </MemoryRouter>
  </div>
);
`;

const CREATED = 1750000000;

/**
 * Three rows of two lines, as the placeholders promise: a model and a knowledge base, a
 * description, and a model. The first ships its own icon; the others draw the plain mark.
 */
const APPS = [
  {
    id: 'cohort-explorer',
    title: 'Cohort Explorer',
    kind: 'agentic',
    created_at: CREATED,
    updated_at: CREATED + 600,
    agent: { model: { provider: 'anthropic', model: 'claude-sonnet-4-5' }, knowledge_base: 'ms' },
  },
  {
    id: 'trial-dashboard',
    title: 'Trial Dashboard',
    description: 'Tracks enrollment across sites.',
    kind: 'static',
    created_at: CREATED,
    updated_at: CREATED + 300,
  },
  {
    id: 'renal-dosing',
    title: 'Renal Dosing',
    kind: 'static',
    created_at: CREATED,
    updated_at: CREATED + 200,
    agent: { model: { provider: 'openai', model: 'gpt-5.5' } },
  },
];

const ICONS = {
  revision: 'r1',
  applications: {
    'cohort-explorer': {
      color: '#2f6fb3',
      accents: ['#c8643c'],
      marks: [
        { d: 'M3 3 L13 3 L13 13 L3 13 Z', stroke: 0 },
        { d: 'M6 6 L10 6 L10 10 L6 10 Z', fill: 1 },
      ],
    },
  },
};

interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface RowGeometry {
  row: Box;
  icon: Box;
  /** The icon's place as the tile itself draws it, so a drawn tile is told from an empty place. */
  iconClass: string;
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

/** Each row in `selector`, with its first child: the icon's place. */
async function rows(tab: Page, selector: string): Promise<RowGeometry[]> {
  return tab.$$eval(selector, (found) =>
    found.map((row) => {
      const box = (element: Element) => {
        const { x, y, width, height } = element.getBoundingClientRect();
        return { x, y, width, height };
      };
      const icon = row.firstElementChild!;
      return { row: box(row), icon: box(icon), iconClass: icon.getAttribute('class') ?? '' };
    })
  );
}

describe('Applications while it loads, in Chromium', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the Applications loading tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      plugins: [applicationConfig],
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      alias: { '@': resolve(here, '../..') },
      define: { 'process.env.NODE_ENV': '"production"' },
      loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    const tailwind = compiler.build(
      new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
    );
    // The tile's own sheet is imported by `PackageIcon.tsx`, which esbuild empties here.
    const tile = readFileSync(resolve(here, '../icons/packageIcon.css'), 'utf8');
    css = (await postcss([fontScale()]).process(`${tailwind}\n${tile}`, { from: undefined })).css;
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /**
   * The view at a Text size, with `GET /apps` held until `release` is called, so the placeholder
   * rows can be measured before the answer replaces them.
   */
  async function open(scale: number): Promise<{ tab: Page; release: () => void }> {
    let release!: () => void;
    const answered = new Promise<void>((resolveRelease) => {
      release = resolveRelease;
    });
    const tab = await browser!.newPage({ viewport: { width: 1440, height: 900 } });
    await tab.route(`${ORIGIN}/**`, async (route) => {
      const url = new URL(route.request().url());
      const json = (body: unknown, status = 200) =>
        route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) });
      if (url.pathname === '/') {
        return route.fulfill({
          contentType: 'text/html',
          body:
            `<!doctype html><html data-theme="parchment" style="--app-font-scale:${scale}">` +
            `<head><style>${css}</style></head>` +
            `<body style="margin:0;background:var(--background-canvas)"><div id="root"></div>` +
            `</body></html>`,
        });
      }
      if (url.pathname === '/apps') {
        await answered;
        return json(APPS);
      }
      if (url.pathname === '/icons') return json(ICONS);
      return json({}, 404);
    });
    await tab.goto(`${ORIGIN}/`);
    await tab.evaluate(() => {
      (window as unknown as { electron: unknown }).electron = {
        platform: 'darwin',
        getSecretKey: async () => 'test-secret',
        getUserActionKey: async () => 'test-proof',
        openExternal: async () => undefined,
        openAppInBrowser: async () => undefined,
      };
    });
    await tab.addScriptTag({ content: script });
    return { tab, release };
  }

  async function shot(tab: Page, name: string) {
    if (!SHOTS) return;
    mkdirSync(SHOTS, { recursive: true });
    await tab.screenshot({ path: resolve(SHOTS, `applications-${name}.png`) });
  }

  const SKELETON_ROWS = '.biorouter-list-shell[aria-hidden] > .biorouter-list-row';

  it('keeps every row, and each row’s icon place, where it was when the list arrives', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [size, scale] of Object.entries(FONT_SIZE_SCALE)) {
      const { tab, release } = await open(scale);
      try {
        await tab.waitForSelector(SKELETON_ROWS);
        const loading = await rows(tab, SKELETON_ROWS);
        await shot(tab, `loading-${size}`);
        release();
        await tab.waitForSelector('[data-testid="app-row"]');
        // The tiles are drawn once `GET /icons` has answered: the place is a tile, not empty.
        await tab.waitForFunction(
          () => document.querySelectorAll('[data-testid="app-row"] > .br-package-icon').length === 3
        );
        expect(await tab.$(SKELETON_ROWS), `${size} placeholders gone`).toBeNull();
        const loaded = await rows(tab, '[data-testid="app-row"]');
        await shot(tab, `loaded-${size}`);

        expect(loading, `${size} placeholder rows`).toHaveLength(3);
        expect(loaded, `${size} rows`).toHaveLength(3);
        expect(loaded[0].iconClass, `${size} the first row draws its own icon's tile`).toContain(
          'br-package-icon'
        );
        for (let i = 0; i < 3; i += 1) {
          const label = `${size} (scale ${scale}) row ${i + 1}`;
          const was = loading[i];
          const now = loaded[i];
          // The icon's place: 36px square in both, whatever the Text size.
          expect(was.icon.width, `${label} placeholder icon width`).toBeCloseTo(36, 1);
          expect(was.icon.height, `${label} placeholder icon height`).toBeCloseTo(36, 1);
          expect(now.icon.width, `${label} icon width`).toBeCloseTo(36, 1);
          expect(now.icon.height, `${label} icon height`).toBeCloseTo(36, 1);
          // Nothing moves: the row's box and the icon's place are where the placeholder's were.
          for (const key of ['x', 'y', 'width', 'height'] as const) {
            expect(
              Math.abs(now.row[key] - was.row[key]),
              `${label} row ${key}: ${was.row[key]} loading, ${now.row[key]} loaded`
            ).toBeLessThanOrEqual(0.5);
            expect(
              Math.abs(now.icon[key] - was.icon[key]),
              `${label} icon ${key}: ${was.icon[key]} loading, ${now.icon[key]} loaded`
            ).toBeLessThanOrEqual(0.5);
          }
        }
      } finally {
        await tab.close();
      }
    }
  }, 180_000);
});
