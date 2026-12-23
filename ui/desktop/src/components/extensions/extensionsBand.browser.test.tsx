// @vitest-environment node
/**
 * The Extensions page band beside the Mac titlebar controls. The search field gives up space
 * before the title does, so "Extensions" is never cut short at a window the app allows.
 *
 * The real page, the New chats switch and the whole `main.css` are laid out in Chromium at every
 * Text size, because the clip showed only in the packaged app at 800px.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import postcss from 'postcss';
import { chromium, type Browser } from 'playwright';
import { renderToStaticMarkup } from 'react-dom/server';
import { MemoryRouter } from 'react-router-dom';
import { expect, it, vi } from 'vitest';

import { fontScale } from '../../../vite-plugins/fontScale.mjs';
import { FONT_SIZE_SCALE } from '../../hooks/useFontSize';
import { getTitlebarControlReserve } from '../Layout/TitlebarControls';
import { LibraryPage } from '../library';
import { CapabilityDefault } from '../settings/capabilities/CapabilitiesSection';
import { EXTENSIONS_COPY } from './copy';

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ extensionsList: [] }),
  usePrivacyTiersEnabled: () => true,
}));

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const DESKTOP = resolve(here, '../../..');
const requireFromDesktop = createRequire(resolve(DESKTOP, 'package.json'));

/** The typefaces the app ships. A fallback font's widths would decide the test instead. */
const FONTS = readFileSync(resolve(DESKTOP, 'public/fonts/Field.css'), 'utf8').replace(
  /url\(\.\/(files\/[^)]+)\)/g,
  (_, file: string) => {
    const data = readFileSync(resolve(DESKTOP, 'public/fonts', file)).toString('base64');
    return `url(data:font/woff2;base64,${data})`;
  }
);

/** The window's floor, either side of the width that drops a label, and the last without a rail. */
const WIDTHS = [721, 739, 740, 800, 814];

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

it('keeps the whole title at every Text size', async (ctx) => {
  const browser = await launch();
  if (!browser) return ctx.skip();
  try {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <LibraryPage
          kind="extension"
          items={[]}
          info={EXTENSIONS_COPY.info}
          filterLabel={EXTENSIONS_COPY.filterLabel}
          headerActions={<CapabilityDefault capability="extensionmanager" />}
          onCreate={() => undefined}
          addActions={[]}
          pageActions={[{ label: 'Check for updates', action: null, onSelect: () => undefined }]}
        />
      </MemoryRouter>
    );
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    const css =
      FONTS +
      compiler.build(new Scanner({}).scanFiles([{ content: html, extension: 'html' }])) +
      readFileSync(resolve(here, '../Layout/shell.css'), 'utf8') +
      readFileSync(resolve(here, '../library/library.css'), 'utf8');
    const sheet = await postcss([fontScale()]).process(css, { from: undefined });
    const page = await browser.newPage();
    await page.setContent(
      `<!doctype html><html class="light"><head><style>${sheet.css}</style></head><body style="margin:0">
        <div class="biorouter-shell" data-rail="hidden" style="display:flex;--biorouter-titlebar-control-reserve:${getTitlebarControlReserve(true)}px">
          <main data-slot="sidebar-inset" style="flex:1 1 auto;min-width:0">${html}</main>
        </div></body></html>`
    );
    await page.evaluate(() => document.fonts.ready);
    for (const [size, scale] of Object.entries(FONT_SIZE_SCALE)) {
      for (const width of WIDTHS) {
        await page.setViewportSize({ width, height: 600 });
        const band = await page.evaluate((value) => {
          document.documentElement.style.setProperty('--app-font-scale', String(value));
          const bar = document.querySelector('.biorouter-page-header-bar')!;
          const title = bar.querySelector('h1')!;
          return {
            clipped: title.scrollWidth - title.clientWidth,
            overflow: bar.scrollWidth - bar.clientWidth,
            search: bar.querySelector('.br-library-search')!.getBoundingClientRect().width,
          };
        }, scale);
        const what = `${size} at ${width}px`;
        expect(band.clipped, `${what}: the title is whole`).toBeLessThanOrEqual(0);
        expect(band.overflow, `${what}: nothing runs past the band`).toBeLessThanOrEqual(0);
        expect(band.search, `${what}: the search field stays usable`).toBeGreaterThan(80);
      }
    }
  } finally {
    await browser.close();
  }
}, 180_000);
