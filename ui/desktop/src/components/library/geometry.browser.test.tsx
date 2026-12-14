// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser } from 'playwright';
import { expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const styles = readFileSync(resolve(here, 'library.css'), 'utf8');
const entry = `
import { createRoot } from 'react-dom/client';
import { LibraryRow } from './LibraryRow';
const row = i => <LibraryRow key={i} kind="skill" query="" selected={false} run={()=>{}} open={()=>{}}
  item={{id:'row-'+i, source:'personal',name:'A very long example name '.repeat(10),description:'A very long example description '.repeat(20)}}/>;
createRoot(document.getElementById('root')).render(
  <div className="br-library-measure">
    <ul className="br-library-grid">{[1,2,3,4].map(row)}</ul>
    <ul className="br-library-grid">{row(5)}</ul>
  </div>
);
`;
const base = `
*{box-sizing:border-box}
body,button{margin:0;padding:0;border:0;font:14px/20px Arial,sans-serif}
[data-slot=button]{width:28px;height:28px}
[data-slot=button] svg {width:16px;height:16px}
`;

it('fits two library columns at a 752px measure, one below, and keeps a singleton full width', async (ctx) => {
  let browser: Browser | undefined;
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
    try {
      browser = await chromium.launch(options);
      break;
    } catch {
      /* Try the next installed browser. */
    }
  }
  if (!browser) {
    ctx.skip();
    return;
  }
  try {
    const bundle = await build({
      stdin: { contents: entry, loader: 'tsx', resolveDir: here },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
      logLevel: 'silent',
    });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    await page.setContent('<div id="root"></div>');
    await page.addStyleTag({ content: base + styles });
    await page.addScriptTag({ content: bundle.outputFiles[0].text });
    await page.locator('.br-library-line').first().waitFor();
    for (const [width, measure, column] of [
      [1100, 960, 468],
      [926, 878, 427],
      [800, 752, 364],
      [799, 751, 751],
    ]) {
      await page.setViewportSize({ width, height: 680 });
      const rows = await page.locator('.br-library-line').evaluateAll((nodes) =>
        nodes.map((node) => {
          const { x, y, width, height } = node.getBoundingClientRect();
          return { x, y, width, height };
        })
      );
      expect(rows[0]).toMatchObject({ width: column, height: 60 });
      expect(rows[1].x - rows[0].x).toBe(column === measure ? 0 : column + 24);
      expect(rows[column === measure ? 1 : 2].y - rows[0].y).toBe(68);
      expect(rows[4].width).toBe(measure);
      expect(await page.evaluate(() => document.body.scrollWidth)).toBe(width);
    }
    const action = page.getByRole('button', { name: /More actions for/ }).first();
    expect(
      await action.evaluate((button) => {
        const box = button.getBoundingClientRect();
        return button.contains(document.elementFromPoint(box.left + 4, box.top + 4));
      })
    ).toBe(true);
    const tile = await page.locator('.br-library-tile').first().boundingBox();
    expect(tile).toMatchObject({ width: 36, height: 36 });
  } finally {
    await browser.close();
  }
}, 120_000);
