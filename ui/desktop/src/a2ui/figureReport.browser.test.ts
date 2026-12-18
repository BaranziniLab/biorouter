// @vitest-environment node
/**
 * A report of four panels, two failing, drawn and measured in Chromium.
 *
 * The page is put together as Rust does it: each library once in the store, each panel a document
 * of its own that leaves its libraries out. The first panel also leaves out the figure runtime,
 * which the report keeps once for all of them; the second brings its own, as an older report does.
 * Every figure by itself is checked in `figures.browser.test.ts`.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, describe, expect, it } from 'vitest';

const MCP = resolve(dirname(fileURLToPath(import.meta.url)), '../../../../crates/biorouter-mcp');
const read = (path: string) =>
  readFileSync(resolve(MCP, 'src/autovisualiser', path), 'utf8').trim();

/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
const json = (value: unknown) => JSON.stringify(value).replace(/</g, '\\u003c');
const data = (path: string) => json(JSON.parse(read(path)));
const b64 = (text: string) => Buffer.from(text).toString('base64');

/** What `{{FIGURE}}` becomes after a figure's own words. */
const RUNTIME = [
  `window.__BR_VIZ_STYLE__=${data('figure/figure-style.json')};`,
  `window.__BR_VIZ_LOOK_WORDS__=${data('figure/look-words.json')};`,
  read('figure/figure-core.mjs').replace('export const figureCore', 'const figureCore'),
  read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
  read('figure/figure.js'),
  `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(read('figure/figure.css'))}}));`,
].join('\n');
const WORDS = 'window.__BR_VIZ_TEXT__={};window.__BR_VIZ_LOOK_ADAPTERS__={};\n';
/** Stands in a panel where the runtime would be. */
const MARK = '/*AUTOVIS_FIGURE*/';
/** Stands in a panel where its libraries would be. */
const PLACEHOLDER = '<!--AUTOVIS_ASSETS-->';
const MERMAID = read('templates/assets/mermaid.min.js');

const flowchart = (code: string, runtime: string) =>
  read('templates/mermaid_template.html')
    .replace('{{ASSETS}}', PLACEHOLDER)
    .replace('{{FIGURE}}', () => WORDS + runtime)
    .replace(/\{\{TITLE\}\}/g, 'Figure')
    .replace(/\{\{[A-Z]+_(?:DATA|CODE)\}\}/, () => json(code));
const PANELS = [
  flowchart('flowchart LR\n A[Referral] --> B{Eligible?}\n B -->|yes| C[Enrol]', MARK),
  flowchart('flowchart LR\n A["<img src=x>"] --> B', RUNTIME),
];

const panel = (more: object) => ({
  title: null,
  caption: null,
  notes: null,
  height: null,
  width: 'half',
  index: null,
  assets: [],
  error: null,
  ...more,
});
const DATA = {
  title: 'Two figures and a fault',
  subtitle: null,
  summary: 'Both come from *one* library.',
  footer: null,
  sections: [
    {
      title: null,
      description: null,
      panels: [
        panel({
          title: 'Quality control',
          caption: 'Who is asked.',
          index: 0,
          assets: ['mermaid'],
        }),
        panel({ title: 'Markup', index: 1, assets: ['mermaid'] }),
        panel({ title: 'Dose', error: 'Give at least one dataset.' }),
        panel({ caption: '  ', error: 'Give a table.' }),
      ],
    },
  ],
};

/** The report's page, after what the app writes ahead of it. */
const reportOf = (host: Record<string, unknown>) =>
  read('templates/dashboard_template.html')
    .replace(
      '<head>',
      () =>
        `<head><script>${Object.entries(host)
          .map(([name, value]) => `window.__BR_VIZ_HOST_${name}__=${json(value)}`)
          .join(';')}</script>`
    )
    .replace('{{FIGURE}}', () => WORDS + RUNTIME)
    .replace("'{{ASSET_PLACEHOLDER}}'", () => json(PLACEHOLDER))
    .replace('{{TITLE}}', 'Report')
    .replace('{{DASHBOARD_DATA}}', () => json(DATA))
    .replace(
      '{{ASSET_STORE}}',
      () =>
        `<script type="text/plain" data-autovis-asset="mermaid" data-kind="js">${MERMAID}</script>`
    )
    .replace('{{PANEL_STORE}}', () =>
      PANELS.map(
        (body, i) => `<script type="text/plain" id="autovis-panel-${i}">${b64(body)}</script>`
      ).join('\n')
    );

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch({ ...options, args: ['--disable-gpu'] });
    } catch {
      // try the next build
    }
  }
  return null;
};

const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the report tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
afterAll(async () => {
  await browser?.close();
}, 120_000);

/** Where the page pretends to live. Nothing is ever asked of the network. */
const HOST = 'http://report.test/';

/** The report in a window this wide, once each of its figures has said how tall it is. */
const open = async (width: number, host: Record<string, unknown>) => {
  const page = await browser!.newPage({ viewport: { width, height: 900 } });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  const html = reportOf(host);
  await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
  await page.goto(HOST);
  await page.waitForFunction(
    () => {
      const frames = [...document.querySelectorAll('iframe')];
      return frames.length === 2 && frames.every((frame) => frame.style.height !== '360px');
    },
    null,
    { timeout: 30_000 }
  );
  return { page, errors };
};

const topsOf = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll('figure')].map((figure) =>
      Math.round(figure.getBoundingClientRect().top)
    )
  );

/** What a panel's figure was told, and what it drew. */
const inside = (frame: Frame) =>
  frame.evaluate(() => {
    const told = window as unknown as {
      BioRouterViz: { style: Record<string, unknown> };
      __BR_VIZ_IN_REPORT__?: boolean;
    };
    const { mode, place, family, scale } = told.BioRouterViz.style;
    const title = document.querySelector('.fig > h1');
    return {
      told: [mode, place, family, scale, told.__BR_VIZ_IN_REPORT__],
      titled: !!title && getComputedStyle(title).display !== 'none',
      note: document.querySelector('.fig-note')?.textContent ?? '',
      words: [...document.querySelectorAll('.fig svg text, .fig svg p')]
        .map((word) => word.textContent?.trim())
        .filter(Boolean),
      images: document.querySelectorAll('img').length,
    };
  });

describe.skipIf(!browser)('a report of figures', () => {
  it('numbers its figures, says which failed and fits a phone', async () => {
    const { page, errors } = await open(1100, { THEME: 'light', PLACE: 'panel' });
    try {
      // A caption starts with its number. A figure with none is named by its title, or by its
      // number when it has no title either: no line holds a number alone.
      expect(await page.locator('figcaption').allTextContents()).toEqual(['Figure 1Who is asked.']);
      expect(await page.locator('figure .name').allTextContents()).toEqual([
        'Quality control',
        'Markup',
        'Dose',
        'Figure 4',
      ]);
      // A figure is read by its caption, or by its name where it has none.
      for (const name of ['Markup', 'Dose', 'Figure 4'])
        await expect(page.getByRole('figure', { name, exact: true }).count()).resolves.toBe(1);
      expect(await page.locator('.fig-note').allTextContents()).toEqual([
        'This figure could not be drawn.Give at least one dataset.',
        'This figure could not be drawn.Give a table.',
      ]);

      const [first, second, third] = await topsOf(page);
      expect(second).toBe(first);
      expect(third).toBeGreaterThan(first);
      await page.setViewportSize({ width: 360, height: 700 });
      expect((await topsOf(page))[1]).toBeGreaterThan(first);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 60_000);

  it('gives each figure its library, the runtime, the theme and the size, and no markup', async () => {
    // The panel under test is only its own words and its data.
    expect(PANELS[0].length).toBeLessThan(PANELS[1].length - RUNTIME.length + 100);
    const { page } = await open(760, {
      THEME: 'dark',
      PLACE: 'panel',
      FAMILY: 'alma-mater',
      SCALE: 1.15,
    });
    try {
      const frames = page.frames().slice(1);
      expect(frames).toHaveLength(2);
      const [drawn, refused] = await Promise.all(frames.map(inside));
      expect(drawn.told).toEqual(['dark', 'panel', 'alma-mater', 1.15, true]);
      expect(refused.told).toEqual(drawn.told);
      expect(drawn.titled).toBe(false);
      expect(drawn.note).toBe('');
      expect(drawn.words).toEqual(expect.arrayContaining(['Referral', 'Eligible?', 'Enrol']));
      expect(refused.note).toContain('Diagram markup is unavailable.');
      expect(refused.images).toBe(0);
    } finally {
      await page.close();
    }
  }, 60_000);
});
