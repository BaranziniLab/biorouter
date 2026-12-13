// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const SETTINGS_CSS = readFileSync(resolve(here, 'settings.css'), 'utf8');

const ENTRY = `
import { createRoot } from 'react-dom/client';
import { PageHeader } from '../Layout/PageHeader';
import { ThemeProvider } from '../../contexts/ThemeContext';
import ThemeFamilySelector from '../BioRouterSidebar/ThemeFamilySelector';

createRoot(document.getElementById('root')!).render(
  <ThemeProvider>
    <PageHeader title="Settings" />
    <div className="br-settings-page"><ThemeFamilySelector /></div>
  </ThemeProvider>
);
`;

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

describe('Settings header and theme tiles in Chromium', () => {
  let browser: Browser | null = null;
  let script = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found (Playwright’s or Google Chrome): skipping the Settings band geometry tests.'
      );
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(width: number): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 1100, height: 600 } });
    await tab.route('https://settings.test/', (route) =>
      route.fulfill({
        contentType: 'text/html',
        body: `<!doctype html><style>
      * { box-sizing:border-box }
      body, button { font: 14px/20px Arial, sans-serif; margin:0 }
      .br-settings-page { width:${width}px }
      ${SETTINGS_CSS}
      </style><div id="root"></div>`,
      })
    );
    await tab.goto('https://settings.test/');
    await tab.addScriptTag({ content: script });
    await tab.waitForSelector('.br-theme-tile');
    return tab;
  }

  it.each([639, 640])('lays out the tiles in a %ipx reading column', async (width) => {
    if (!browser) return;
    const tab = await open(width);
    try {
      expect(await tab.getByRole('banner').textContent()).toBe('Settings');
      const tiles = tab.getByRole('radio');
      const rects = await tiles.evaluateAll((nodes) =>
        nodes.map((node) => {
          const { x, y, width, height } = node.getBoundingClientRect();
          return { x, y, width, height };
        })
      );
      expect(rects).toHaveLength(3);
      for (const rect of rects) {
        expect(rect.height).toBe(48);
        expect(rect.width).toBeCloseTo(width < 640 ? width : (width - 16) / 3, 1);
      }
      if (width < 640) {
        expect(rects[1].y - rects[0].y).toBe(56);
        expect(rects[1].x).toBe(rects[0].x);
      } else {
        expect(rects[1].x - rects[0].x - rects[0].width).toBeCloseTo(8, 1);
        expect(rects[1].y).toBe(rects[0].y);
      }
      const swatch = tab.locator('.br-theme-swatch').first();
      expect((await swatch.boundingBox())?.width).toBe(20);
      expect(await swatch.evaluate((node) => getComputedStyle(node).backgroundImage)).toContain(
        'linear-gradient'
      );
      await tiles.first().press('ArrowRight');
      expect(await tiles.nth(1).getAttribute('aria-checked')).toBe('true');
      expect(await tiles.nth(1).locator('svg').isVisible()).toBe(true);
      expect(await tiles.first().locator('svg').isVisible()).toBe(false);
      await tab.emulateMedia({ reducedMotion: 'reduce' });
      expect(
        await tiles.first().evaluate((node) => getComputedStyle(node).transitionDuration)
      ).toBe('0s');
    } finally {
      await tab.close();
    }
  });
});
