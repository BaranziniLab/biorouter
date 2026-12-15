// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser } from 'playwright';
import { expect, it } from 'vitest';

import { fontScale } from '../../../vite-plugins/fontScale.mjs';
import { FONT_SIZE_SCALE } from '../../hooks/useFontSize';

const here = dirname(fileURLToPath(import.meta.url));
const styles = ['library.css', 'bundle-controls.css']
  .map((file) => readFileSync(resolve(here, file), 'utf8'))
  .join('\n');
const entry = `
import { createRoot } from 'react-dom/client';
import { LibraryRow } from './LibraryRow';
const row = (i, more) => <LibraryRow key={i} kind="extension" query="" selected={false} run={()=>{}} open={()=>{}}
  item={{id:'row-'+i, source:'personal',name:'A name',description:'A very long example description '.repeat(20), ...more}}/>;
const install = { label: 'Install', onSelect() {} };
createRoot(document.getElementById('root')).render(
  <div className="br-library-measure">
    <ul className="br-library-grid">{[1,2,3,4].map(i => row(i))}</ul>
    <ul className="br-library-grid">{row(5)}</ul>
    <ul className="br-library-grid">{row(6, {notice: <span>Update held.</span>})}</ul>
    <ul className="br-library-grid" id="long">{[7,8].map(i => row(i, i === 7 ? {name:'A very long example name '.repeat(10)} : {}))}</ul>
    <section className="br-library-part" id="plain"><ul className="br-library-grid">{[9,10,11,12].map(i => row(i, {source:'market', primary: install, tier: i % 4 ? 'private' : 'public', tierHelp: 'Where it comes from.'}))}</ul></section>
    <section className="br-library-part" id="mixed"><ul className="br-library-grid">{[13,14,15,16].map(i => row(i, {source:'market', installed: i === 14, primary: install, tier: i % 4 ? 'private' : 'public', tierHelp: 'Where it comes from.'}))}</ul></section>
    <section className="br-library-part" id="update"><ul className="br-library-grid">{[17,18,19,20].map(i => row(i, {updateVersion: i === 18 ? '2.0' : undefined, primary: install, tier: i % 4 ? 'private' : 'public', tierHelp: 'Where it comes from.'}))}</ul></section>
  </div>
);
`;
const base = `
:root{--text-supporting:12px;--text-supporting--line-height:16px}
*{box-sizing:border-box}
body,button{margin:0;padding:0;border:0;font:14px/20px Arial,sans-serif}
[data-slot=button]{width:28px;height:28px}
.br-library-action>[data-slot=button]:not([aria-label]){width:72px}
[data-slot=button] svg {width:16px;height:16px}
.br-library-badges>span:first-child{white-space:nowrap}
.sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}
`;

const bundled = (contents: string) =>
  build({
    stdin: { contents, loader: 'tsx', resolveDir: here },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    // The page is given its styles whole, through the Text size scaling.
    loader: { '.css': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"' },
    logLevel: 'silent',
  });

async function launch(): Promise<Browser | undefined> {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
    try {
      return await chromium.launch(options);
    } catch {
      /* Try the next installed browser. */
    }
  }
  return undefined;
}

it('fits two library columns at a 752px measure, one below, and keeps a singleton full width', async (ctx) => {
  const browser = await launch();
  if (!browser) {
    ctx.skip();
    return;
  }
  try {
    const bundle = await bundled(entry);
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    await page.setContent('<div id="root"></div>');
    // Through the Text size scaling the renderer's own build applies.
    const sheet = await postcss([fontScale()]).process(base + styles, { from: undefined });
    await page.addStyleTag({ content: sheet.css });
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
    // A name on two lines makes its own row taller and moves nothing in it: the tile, the first
    // line, the description's end and the controls all hang from the top, level with its neighbour.
    await page.setViewportSize({ width: 1100, height: 680 });
    const [long, short] = await page.locator('#long .br-library-line').evaluateAll((nodes) =>
      nodes.map((node) => {
        const y = (part: string) => node.querySelector(part)!.getBoundingClientRect().y;
        const name = node.querySelector<HTMLElement>('.br-library-copy > span')!;
        return {
          row: node.getBoundingClientRect().height,
          name: name.clientHeight / parseFloat(getComputedStyle(name).lineHeight),
          tops: ['.br-library-tile', '.br-library-copy > span', '.br-row-actions'].map(y),
        };
      })
    );
    expect([long.name, short.name]).toEqual([2, 1]);
    expect(long.row).toBe(short.row + 20);
    expect(long.tops).toEqual(short.tops);

    const columns = (part: string) =>
      page.locator(part + ' .br-library-line').evaluateAll((nodes) =>
        nodes.map((node) => {
          const left = node.getBoundingClientRect().left;
          const box = (name: string) => node.querySelector(name)!.getBoundingClientRect();
          const chip = node.querySelector('[data-privacy]')?.getBoundingClientRect();
          return {
            copy: box('.br-library-copy').right - left,
            chip: chip && [chip.left - left, chip.right - left],
            action: [box('.br-library-action').left - left, box('.br-library-action').right - left],
          };
        })
      );
    for (const part of ['#plain', '#mixed', '#update']) {
      const rows = await columns(part);
      // Only Private is marked, so one row of the four has no chip.
      const marked = rows.map((row) => !!row.chip);
      expect(marked, part).toEqual([true, true, true, false]);
      // Every chip and every action ends on one line down the list, whatever each one says.
      expect(new Set(rows.flatMap((row) => row.chip?.[1] ?? [])).size, part).toBe(1);
      expect(new Set(rows.map((row) => row.action[1])), part).toEqual(new Set([468]));
      // The text runs to the chip, or to the action: nothing between them but the gap.
      for (const row of rows)
        expect((row.chip ?? row.action)[0] - row.copy, part).toBeCloseTo(8, 0);
    }
    const [plain] = await columns('#plain');
    expect(plain.action[1] - plain.chip![1]).toBe(28 + 8);
    const action = page.getByRole('button', { name: /More actions for/ }).first();
    expect(
      await action.evaluate((button) => {
        const box = button.getBoundingClientRect();
        return button.contains(document.elementFromPoint(box.left + 4, box.top + 4));
      })
    ).toBe(true);
    const tile = await page.locator('.br-library-tile').first().boundingBox();
    expect(tile).toMatchObject({ width: 36, height: 36 });
    for (const [size, scale] of Object.entries(FONT_SIZE_SCALE)) {
      const [text, notice] = await page.evaluate((value) => {
        document.documentElement.style.setProperty('--app-font-scale', String(value));
        const row = document.querySelector('.br-library-row:has(.br-library-notice)')!;
        return ['.br-library-copy', '.br-library-notice'].map(
          (part) => row.querySelector(part)!.getBoundingClientRect().left
        );
      }, scale);
      expect(notice, `a notice starts under the row's text, ${size} Text size`).toBeCloseTo(
        text,
        1
      );
    }
  } finally {
    await browser.close();
  }
}, 120_000);

const bundleEntry = `
import { createRoot } from 'react-dom/client';
import { LibraryPage } from './LibraryPage';
const skill = (name, more) => ({id:name, source:'personal', name, description:'What ' + name + ' does. '.repeat(20), enabled:true, onToggle(){}, ...more});
const members = ['one','two','three','four','five','six'].map((name) => skill('writing-' + name));
createRoot(document.getElementById('root')).render(
  <LibraryPage kind="skill" addActions={[]} onCreate={()=>{}} items={[
    skill('a-writing-bundle', {members, switchState:'some', fold:'bundle:writing'}),
    skill('beside'), skill('c-below'), skill('d-corner'),
  ]}/>
);
`;

it('opens a bundle in two columns without moving the row beside it', async (ctx) => {
  const browser = await launch();
  if (!browser) {
    ctx.skip();
    return;
  }
  try {
    const script = await bundled(bundleEntry);
    const page = await browser.newPage({
      reducedMotion: 'reduce',
      viewport: { width: 1100, height: 900 },
    });
    await page.route('http://library.test/', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<div id="root"></div>' })
    );
    await page.goto('http://library.test/');
    const sheet = await postcss([fontScale()]).process(base + styles, { from: undefined });
    await page.addStyleTag({ content: sheet.css });
    await page.addScriptTag({ content: script.outputFiles[0].text });
    const boxes = () =>
      page.evaluate(() =>
        Object.fromEntries(
          [...document.querySelectorAll('[data-library-id]')].map((row) => {
            const { x, y, width } = row.querySelector('.br-library-line')!.getBoundingClientRect();
            const name = row.querySelector('.br-library-copy')!.getBoundingClientRect().x;
            return [row.getAttribute('data-library-id')!, { x, y, width, name }];
          })
        )
      );
    await page.getByRole('button', { name: 'a-writing-bundle', exact: true }).waitFor();
    const closed = await boxes();
    expect(Object.keys(closed)).toHaveLength(4);
    expect(closed.beside.x).toBeGreaterThan(closed['a-writing-bundle'].x);
    expect(closed.beside.y).toBe(closed['a-writing-bundle'].y);

    await page.getByRole('button', { name: 'Show the 6 skills in a-writing-bundle' }).click();
    const open = await boxes();
    expect(Object.keys(open)).toHaveLength(10);
    expect(open['a-writing-bundle']).toEqual(closed['a-writing-bundle']);
    expect(open.beside).toEqual(closed.beside);
    // The members stay in the bundle's own column, their names under its name.
    for (const one of ['one', 'six'].map((name) => open['writing-' + name])) {
      expect(one.name).toBe(open['a-writing-bundle'].name);
      expect(one.x + one.width).toBeLessThan(open.beside.x);
    }
  } finally {
    await browser.close();
  }
}, 120_000);
