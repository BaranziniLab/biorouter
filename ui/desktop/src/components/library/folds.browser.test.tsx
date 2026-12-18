// @vitest-environment node
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

/** The real page over the bundled catalog, with 40 skills installed. */
const ENTRY = `
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import registry from '../baam/registry.fallback.json';
import { LibraryPage } from './LibraryPage';
const noop = () => {};
const own = registry.skills.slice(0, 40);
const row = (s, source) => ({
  id: source + ':' + s.id, registryId: s.id, source, name: s.name, description: s.description, category: s.category,
  ...(source === 'market' ? { installed: own.includes(s), primary: { label: 'Install', onSelect: noop } } : { enabled: true, onToggle: noop }),
});
const at = new URLSearchParams(location.search).get('item');
createRoot(document.getElementById('root')).render(
  <MemoryRouter initialEntries={['/skills' + (at ? '?item=' + at : '')]}>
    <LibraryPage kind="skill" registry={{ registry, live: true }} addActions={[]} onCreate={noop}
      items={[...own.map((s) => row(s, 'installed')), ...registry.skills.map((s) => row(s, 'market'))]} />
  </MemoryRouter>
);
`;

let browser: Browser | undefined;
let script = '';
let styles = '';

async function open(width: number, item = ''): Promise<Page> {
  const page = await browser!.newPage({ viewport: { width, height: 800 } });
  await page.route('http://library.test/**', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><style>${styles}</style><style>body{margin:0}#root{height:800px;display:flex}</style><div id="root"></div>`,
    })
  );
  await page.goto('http://library.test/?item=' + item);
  await page.addScriptTag({ content: script });
  await page.locator('.br-library-topic').first().waitFor({ state: 'attached' });
  return page;
}

describe('library folds in a real browser', () => {
  beforeAll(async () => {
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here },
      bundle: true,
      write: false,
      outdir: '/out',
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: {
        'process.env.NODE_ENV': '"production"',
        'process.env.ALPHA': 'false',
        'import.meta.env': '{}',
      },
      external: ['*.woff2'],
      logLevel: 'silent',
    });
    const output = (extension: string) =>
      bundle.outputFiles.find((file) => file.path.endsWith(extension))!.text;
    script = output('.js');
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    styles =
      compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }])) +
      output('.css');
    for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
      try {
        browser = await chromium.launch(options);
        break;
      } catch {
        /* Try the next installed browser. */
      }
    }
  }, 120_000);
  afterAll(() => browser?.close());

  it('keeps each topic on one line at every width, its name whole', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [width, previews] of [
      [1280, true],
      [760, true],
      [480, false],
      [360, false],
    ] as const) {
      const page = await open(width);
      const rows = await page.locator('.br-library-topic').evaluateAll((nodes) =>
        nodes.map((node) => {
          const name = node.querySelector<HTMLElement>('.br-library-topic-name')!;
          const chevron = node.querySelector(':scope > svg')!;
          const preview = node.querySelector<HTMLElement>('.br-library-preview')!;
          const scroller = node.closest<HTMLElement>('.br-library-scroll')!;
          return {
            height: node.getBoundingClientRect().height,
            whole:
              name.scrollWidth <= name.clientWidth &&
              name.getBoundingClientRect().right <= chevron.getBoundingClientRect().left,
            preview: getComputedStyle(preview).visibility === 'visible',
            fits: scroller.scrollWidth <= scroller.clientWidth,
          };
        })
      );
      expect(rows).toHaveLength(13);
      for (const row of rows)
        expect(row, String(width)).toEqual({
          height: 36,
          whole: true,
          preview: previews,
          fits: true,
        });
      await page.close();
    }
  }, 60_000);

  it('moves nothing after its first paint, and eases in only what the person opens', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1280);
    const animation = (selector: string) =>
      page
        .locator(selector)
        .first()
        .evaluate((node) => getComputedStyle(node).animationName);
    expect(await animation('.br-library-local')).toBe('none');
    await page.locator('.br-library-topic').first().click();
    expect(await animation('.br-library-topic-rows:not([hidden])')).not.toBe('none');
    expect(await animation('.br-library-local')).toBe('none');
    await page.close();
  }, 60_000);

  it('keeps a long group in view when it is folded from its foot', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1280);
    await page.getByRole('button', { name: 'Show all 40' }).click();
    const fewer = page.getByRole('button', { name: 'Show fewer' });
    await fewer.scrollIntoViewIfNeeded();
    await fewer.click();
    const control = page.getByRole('button', { name: 'Show all 40' });
    await expect
      .poll(async () => {
        const box = await control.boundingBox();
        return !!box && box.y > 44 && box.y + box.height < 800;
      })
      .toBe(true);
    await page.close();
  }, 60_000);

  it('lands a link on the row of its skill, inside the topic that holds it', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1280, 'skill:geospatial-science');
    await page.getByRole('dialog', { name: 'Geospatial Science' }).waitFor();
    const row = page.locator('[data-library-id="market:geospatial-science"]');
    await expect
      .poll(async () => {
        const box = await row.boundingBox();
        return !!box && box.y > 44 && box.y + box.height < 800;
      })
      .toBe(true);
    await page.close();
  }, 60_000);
});
