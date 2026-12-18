// @vitest-environment node
/**
 * The list of keyboard shortcuts, measured in Chromium with the app's own stylesheet: two columns
 * when there is room and one when there is not, no row wider than the dialog, and a dialog that
 * keeps its size while a search makes the list shorter.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import postcss from 'postcss';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../vite-plugins/fontScale.mjs';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const require = createRequire(import.meta.url);

const ENTRY = `
import { createRoot } from 'react-dom/client';
import { askCommandSlot } from '../../shortcuts/commandSlots';
import { ShortcutsDialog } from './ShortcutsDialog';

window.electron = {
  platform: 'darwin',
  globalKeys: async () => ({ 'window.front': 'Cmd+Alt+G', 'launcher.open': 'Cmd+Alt+Shift+G' }),
};
window.show = () => askCommandSlot('shortcuts');
createRoot(document.getElementById('root')!).render(<ShortcutsDialog />);
`;

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: join(SRC, 'components/shortcuts') },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    logLevel: 'silent',
  });
  const js = out.outputFiles[0].text;
  const { compile } = await import(require.resolve('@tailwindcss/node'));
  const { Scanner } = require('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(join(SRC, 'styles/main.css'), 'utf8'), {
    base: join(SRC, 'styles'),
    onDependency() {},
  });
  const classes = new Scanner({}).scanFiles([{ content: js, extension: 'js' }]);
  const own = readFileSync(join(SRC, 'components/shortcuts/shortcuts.css'), 'utf8');
  const css = [compiler.build(classes), own].join('\n');
  return { js, css: (await postcss([fontScale()]).process(css, { from: undefined })).css };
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
const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the shortcut list tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let app = { js: '', css: '' };
beforeAll(async () => {
  if (browser) app = await bundle();
}, 120_000);
afterAll(async () => {
  await browser?.close();
}, 120_000);

async function open(width: number, height = 800): Promise<Page> {
  const page = await browser!.newPage({ viewport: { width, height }, reducedMotion: 'reduce' });
  await page.setContent(
    `<!doctype html><html class="light"><head><style>${app.css}</style></head><body><div id="root"></div></body></html>`
  );
  await page.addScriptTag({ content: app.js });
  await page.waitForFunction(() => (window as unknown as { show: () => boolean }).show());
  await page.waitForSelector('[role="dialog"]');
  return page;
}

const measure = (page: Page) =>
  page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    const scroller = dialog.querySelector<HTMLElement>('.br-shortcuts')!;
    const groups = Array.from(dialog.querySelectorAll('.br-shortcuts__group'));
    const { width, height } = getComputedStyle(dialog);
    return {
      size: [width, height],
      columns: new Set(groups.map((group) => Math.round(group.getBoundingClientRect().left))).size,
      rows: dialog.querySelectorAll('.br-shortcuts__row').length,
      sideways: scroller.scrollWidth - scroller.clientWidth,
      scrolls: scroller.scrollHeight - scroller.clientHeight,
      at: scroller.scrollTop,
    };
  });

describe.runIf(browser)('the list of shortcuts', () => {
  it.each([
    [1180, 2],
    [760, 2],
    [640, 1],
    [360, 1],
  ])('at %ipx it has %i column(s) and nothing to scroll sideways', async (width, columns) => {
    const page = await open(width);
    const shown = await measure(page);
    expect(shown).toMatchObject({ columns, sideways: 0 });
    expect(shown.rows).toBeGreaterThan(30);
    await page.close();
  });

  it.each([1180, 360])('at %ipx it keeps its size while the list gets shorter', async (width) => {
    const page = await open(width);
    const { size } = await measure(page);
    await page.locator('.br-shortcuts').evaluate((scroller) => scroller.scrollTo(0, 300));
    await page.getByRole('searchbox').fill('zoom');
    expect(await measure(page)).toMatchObject({ size, rows: 2, scrolls: 0, at: 0 });
    await page.getByRole('searchbox').fill('qqq');
    expect(await measure(page)).toMatchObject({ size, rows: 0, scrolls: 0 });
    await page.getByRole('searchbox').fill('');
    expect((await measure(page)).size).toEqual(size);
    await page.close();
  });

  it('keeps the search in view while the list scrolls under it', async () => {
    const page = await open(1180, 600);
    // Against the box it sits in, so the dialog may still be arriving.
    const top = () =>
      page.getByRole('searchbox').evaluate((el) => {
        const box = el.closest('.br-shortcuts')!;
        return Math.round(el.getBoundingClientRect().top - box.getBoundingClientRect().top);
      });
    const before = await top();
    await page.locator('.br-shortcuts').evaluate((scroller) => scroller.scrollTo(0, 9999));
    expect((await measure(page)).at).toBeGreaterThan(100);
    expect(await top()).toBe(before);
    await page.close();
  });
});
