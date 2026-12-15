// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

/**
 * A PDF's text is selectable (panel.md 22): pdf.js's `TextLayer` over each page
 * canvas, built and freed with the canvas. Measured in a real Chromium with the
 * real pdf.js, the real `DocumentPreview` and the real quote menu, against a PDF
 * written here. jsdom lays nothing out, so DocumentPreview.test.tsx can only see
 * that a layer is built and freed; this file selects text in one.
 *
 * Nothing reaches the network or a port: the page, the worker and pdf.js's
 * fonts are served from routes, and the clipboard is never touched.
 */
const HERE = dirname(fileURLToPath(import.meta.url));
const DESKTOP = join(HERE, '../../..');
const HOST = 'http://pdf-preview.test/';

/** A PDF of `pages` pages, each with two lines of Helvetica naming its page. */
function writePdf(pages: number, width: number, height: number): Uint8Array {
  const objects: string[] = [];
  const font = 3;
  objects[1] = '<< /Type /Catalog /Pages 2 0 R >>';
  const kids: string[] = [];
  for (let page = 0; page < pages; page++) {
    const pageId = 4 + page * 2;
    const contentId = pageId + 1;
    kids.push(`${pageId} 0 R`);
    const text =
      `BT /F1 14 Tf 36 ${height - 48} Td (Page ${page + 1} opens with alpha.) Tj ` +
      `0 -24 Td (Page ${page + 1} closes with omega.) Tj ET`;
    objects[pageId] =
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${width} ${height}] ` +
      `/Resources << /Font << /F1 ${font} 0 R >> >> /Contents ${contentId} 0 R >>`;
    objects[contentId] = `<< /Length ${text.length} >>\nstream\n${text}\nendstream`;
  }
  objects[2] = `<< /Type /Pages /Kids [${kids.join(' ')}] /Count ${pages} >>`;
  objects[font] = '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>';
  let pdf = '%PDF-1.4\n';
  const offsets: number[] = [];
  for (let id = 1; id < objects.length; id++) {
    offsets[id] = pdf.length;
    pdf += `${id} 0 obj\n${objects[id]}\nendobj\n`;
  }
  const xref = pdf.length;
  pdf += `xref\n0 ${objects.length}\n0000000000 65535 f \n`;
  for (let id = 1; id < objects.length; id++) {
    pdf += `${String(offsets[id]).padStart(10, '0')} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${objects.length} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return new TextEncoder().encode(pdf);
}

const entry = `
import { useRef } from 'react';
import { createRoot } from 'react-dom/client';
import { QuotedTextSelection, useTextSelection } from '../QuotedTextSelection';
import { onQuotedText } from '../../utils/quotedText';
import DocumentPreview from './DocumentPreview';

const quotes = [];
window.__quotes = quotes;
onQuotedText('session-1', (quote) => quotes.push(quote), () => document.getElementById('composer'));

const bytes = Uint8Array.from(atob(window.__pdf), (c) => c.charCodeAt(0));
const file = {
  kind: 'document', format: 'pdf', title: 'report.pdf', path: '/work/report.pdf',
  mimeType: 'application/pdf', data: bytes.buffer, size: bytes.length, found: true,
};

function Panel() {
  const ref = useRef(null);
  const selection = useTextSelection(ref, 'report');
  return (
    <QuotedTextSelection
      source={{ sessionId: 'session-1', title: 'report.pdf', locator: '/work/report.pdf' }}
      selection={selection}
      sourceKey="report"
    >
      <div ref={ref} id="body" className="body" data-selected={selection.text}>
        <DocumentPreview file={file} resolvedTheme="light" isResizing={false} />
      </div>
    </QuotedTextSelection>
  );
}
createRoot(document.getElementById('root')).render(<Panel />);
`;

// The app's rules this surface leans on: nothing is selectable until a rule
// says so (main.css's base layer), the selection colour, and the few
// utilities the preview's boxes carry.
const APP_CSS = `
  *, *::before, *::after { box-sizing: border-box; }
  :root { --selection-hue: #cf6d47; --selection-alpha: 24%; --border-subtle: #ddd; }
  body { margin: 0; user-select: none; font: 14px sans-serif; }
  .body { height: 600px; width: 520px; }
  .h-full { height: 100%; } .min-h-0 { min-height: 0; } .flex-1 { flex: 1 1 0%; }
  .flex { display: flex; } .flex-col { flex-direction: column; } .w-full { width: 100%; }
  .shrink-0 { flex-shrink: 0; } .justify-center { justify-content: center; }
  .items-center { align-items: center; } .gap-4 { gap: 16px; } .p-4 { padding: 16px; }
  .mx-auto { margin-inline: auto; } .overflow-auto { overflow: auto; }
  .relative { position: relative; } .hidden { display: none; } .bg-white { background: #fff; }
  .artifact-document-scroll { position: relative; }
  [role='menu'] { background: #fff; border: 1px solid #ccc; }
  [role='menuitem'] { padding: 4px 8px; }
`;

const PANEL_CSS = readFileSync(join(HERE, 'preview-panel.css'), 'utf8');

const emptyAssets: Plugin = {
  name: 'empty-assets',
  setup(plugin) {
    plugin.onResolve({ filter: /\?url/ }, (args) => ({
      path: args.path,
      namespace: 'empty',
    }));
    plugin.onLoad({ filter: /.*/, namespace: 'empty' }, () => ({
      contents: 'export default ""',
      loader: 'js',
    }));
  },
};

async function launch(): Promise<Browser | undefined> {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // Try the next installed browser.
    }
  }
  return undefined;
}

let browser: Browser | undefined;
let bundle = '';

beforeAll(async () => {
  browser = await launch();
  if (!browser) return;
  const result = await build({
    stdin: { contents: entry, loader: 'tsx', resolveDir: HERE },
    bundle: true,
    write: false,
    format: 'esm',
    jsx: 'automatic',
    platform: 'browser',
    define: { 'process.env.NODE_ENV': '"production"' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    plugins: [emptyAssets],
    logLevel: 'silent',
  });
  bundle = result.outputFiles[0].text;
}, 120_000);

afterAll(async () => {
  await browser?.close();
});

async function open(
  pdf: Uint8Array,
  options: { chromium?: string; deviceScaleFactor?: number } = {}
): Promise<Page> {
  const page = await browser!.newPage({
    viewport: { width: 640, height: 720 },
    deviceScaleFactor: options.deviceScaleFactor,
  });
  if (options.chromium) {
    // pdf.js's selection helper moves its end marker in a Chromium before 148,
    // which is what Electron 39 (Chromium 142) runs.
    await page.addInitScript((version) => {
      Object.defineProperty(navigator, 'userAgentData', {
        get: () => ({ brands: [{ brand: 'Chromium', version }] }),
      });
    }, options.chromium);
  }
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.href === HOST) {
      return route.fulfill({
        contentType: 'text/html',
        body: `<!doctype html><style>${APP_CSS}${PANEL_CSS}</style>
          <div id="root"></div><textarea id="composer"></textarea>`,
      });
    }
    if (url.pathname === '/pdfWorker.ts') {
      return route.fulfill({
        contentType: 'text/javascript',
        body: readFileSync(
          join(DESKTOP, 'node_modules/pdfjs-dist/legacy/build/pdf.worker.min.mjs'),
          'utf8'
        ),
      });
    }
    if (url.pathname.startsWith('/pdfjs/')) {
      try {
        return route.fulfill({
          body: readFileSync(join(DESKTOP, 'public', url.pathname)),
        });
      } catch {
        return route.fulfill({ status: 404 });
      }
    }
    return route.abort();
  });
  await page.goto(HOST);
  await page.evaluate((data) => {
    (window as unknown as { __pdf: string }).__pdf = data;
  }, Buffer.from(pdf).toString('base64'));
  await page.addScriptTag({ content: bundle, type: 'module' });
  return page;
}

const spansOn = (page: Page, number: number) =>
  page.locator(`[data-pdf-page="${number}"] .textLayer > span`);

/** Drags with the mouse from the start of one span to the end of another. */
async function drag(page: Page, from: { x: number; y: number }, to: { x: number; y: number }) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  for (let step = 1; step <= 12; step++) {
    await page.mouse.move(
      from.x + ((to.x - from.x) * step) / 12,
      from.y + ((to.y - from.y) * step) / 12
    );
  }
  await page.mouse.up();
}

/**
 * Scrolls to a page again until it is drawn: an undrawn page stands at a
 * placeholder height, so the pages above it grow as they are drawn.
 */
const show = (page: Page, number: number) =>
  expect
    .poll(
      async () => {
        await page
          .locator(`[data-pdf-page="${number}"]`)
          .evaluate((figure) => figure.scrollIntoView());
        return spansOn(page, number).count();
      },
      { timeout: 20_000 }
    )
    .toBeGreaterThan(1);

const selectedText = (page: Page) => page.evaluate(() => getSelection()!.toString());

type Quote = { text: string; source: { title: string; locator?: string } };

/** Right-clicks the selected text, chooses Ask about it, and reads what the composer was given. */
async function ask(page: Page, at: { x: number; y: number }): Promise<Quote> {
  const quotes = () => page.evaluate(() => (window as unknown as { __quotes: Quote[] }).__quotes);
  const before = (await quotes()).length;
  // Chromium says the selection changed at its next frame, later than a scripted click.
  const read = () => page.locator('#body').getAttribute('data-selected');
  await expect.poll(async () => (await read()) === (await selectedText(page))).toBe(true);
  await page.mouse.click(at.x, at.y, { button: 'right' });
  await page.getByRole('menuitem', { name: 'Ask about it' }).click();
  // The page takes no clicks until the menu has gone.
  await expect.poll(() => page.getByRole('menu').count()).toBe(0);
  const after = await quotes();
  expect(after).toHaveLength(before + 1);
  return after[before];
}

const canvasWidth = (page: Page, number: number) =>
  page
    .locator(`[data-pdf-page="${number}"] canvas`)
    .evaluate((canvas: HTMLCanvasElement) => canvas.width);

// pdf.js's selection helper moves its end marker in a Chromium before 148.
const CHROMIUMS: [string, string | undefined][] = [
  ['this Chromium', undefined],
  ['Electron 39’s Chromium (142)', '142'],
];

describe('the PDF text layer', () => {
  it.for(CHROMIUMS)(
    'selects across two pages in %s and asks about it with the page in the locator',
    { timeout: 120_000 },
    async ([, version], ctx) => {
      if (!browser) return ctx.skip();
      const page = await open(writePdf(2, 400, 200), { chromium: version });
      try {
        await expect.poll(() => spansOn(page, 2).count(), { timeout: 20_000 }).toBeGreaterThan(1);
        await expect.poll(() => spansOn(page, 1).count()).toBeGreaterThan(1);
        // The text is laid where the page drew it, in transparent ink.
        const first = spansOn(page, 1).filter({
          hasText: 'Page 1 opens with alpha.',
        });
        const last = spansOn(page, 2).filter({
          hasText: 'Page 2 closes with omega.',
        });
        expect(await first.evaluate((span) => getComputedStyle(span).color)).toBe(
          'rgba(0, 0, 0, 0)'
        );
        const canvasBox = (await page.locator('[data-pdf-page="1"] canvas').boundingBox())!;
        const layerBox = (await page.locator('[data-pdf-page="1"] .textLayer').boundingBox())!;
        expect(layerBox).toEqual(canvasBox);
        const start = (await first.boundingBox())!;
        expect(start.x).toBeGreaterThan(canvasBox.x + 10);
        expect(start.y).toBeGreaterThan(canvasBox.y + 10);
        expect(start.y).toBeLessThan(canvasBox.y + 80);

        const end = (await last.boundingBox())!;
        await drag(
          page,
          { x: start.x + 1, y: start.y + start.height / 2 },
          { x: end.x + end.width - 1, y: end.y + end.height / 2 }
        );
        const selected = await selectedText(page);
        expect(selected).toContain('Page 1 opens with alpha.');
        expect(selected).toContain('Page 1 closes with omega.');
        expect(selected).toContain('Page 2 opens with alpha.');
        expect(selected).toContain('Page 2 closes with omega');
        // The selection shows in the app's colour, and the ink stays transparent.
        expect(
          await first.evaluate((span) => getComputedStyle(span, '::selection').backgroundColor)
        ).toMatch(/^color\(srgb|^rgba\(207, 109, 71/);

        // The menu's Ask about it takes the selection to the composer.
        const quote = await ask(page, { x: end.x + end.width / 2, y: end.y + end.height / 2 });
        expect(quote.text).toContain('Page 1 opens with alpha.');
        expect(quote.text).toContain('Page 2 closes with omega');
        expect(quote.source.title).toBe('report.pdf');
        expect(quote.source.locator).toBe('/work/report.pdf, pages 1 to 2');
      } finally {
        await page.close();
      }
    }
  );

  it.for(CHROMIUMS)(
    'says the one page a quote is from in %s',
    { timeout: 120_000 },
    async ([, version], ctx) => {
      if (!browser) return ctx.skip();
      const page = await open(writePdf(3, 400, 200), { chromium: version });
      try {
        await show(page, 3);
        await show(page, 1);
        // A word in the middle of a page.
        const opens = (await spansOn(page, 2).first().boundingBox())!;
        const word = { x: opens.x + 4, y: opens.y + opens.height / 2 };
        await page.mouse.dblclick(word.x, word.y);
        expect((await selectedText(page)).trim()).toBe('Page');
        expect((await ask(page, word)).source.locator).toBe('/work/report.pdf, page 2');

        // A triple click takes a page's last line and nothing of the page after it.
        for (const number of [1, 3]) {
          await show(page, number);
          const closes = (await spansOn(page, number).last().boundingBox())!;
          const line = { x: closes.x + closes.width / 2, y: closes.y + closes.height / 2 };
          await page.mouse.click(line.x, line.y, { clickCount: 3 });
          const quote = await ask(page, line);
          expect(quote.text.trim()).toBe(`Page ${number} closes with omega.`);
          expect(quote.source.locator).toBe(`/work/report.pdf, page ${number}`);
        }

        // So does a drag that stops at the next page's first letter, though the
        // browser ends that selection in the next page.
        await show(page, 1);
        const closes = (await spansOn(page, 1).last().boundingBox())!;
        const next = (await spansOn(page, 2).first().boundingBox())!;
        const start = { x: closes.x + 1, y: closes.y + closes.height / 2 };
        await drag(page, start, { x: next.x + 1, y: next.y + next.height / 2 });
        expect(
          await page.evaluate(() => {
            const { endContainer } = getSelection()!.getRangeAt(0);
            const end = endContainer instanceof Element ? endContainer : endContainer.parentElement;
            return end?.closest<HTMLElement>('[data-pdf-page]')?.dataset.pdfPage;
          })
        ).toBe('2');
        const quote = await ask(page, { x: closes.x + closes.width / 2, y: start.y });
        expect(quote.text.trim()).toBe('Page 1 closes with omega.');
        expect(quote.source.locator).toBe('/work/report.pdf, page 1');
      } finally {
        await page.close();
      }
    }
  );

  it('frees a page’s text with its canvas past the 700px window, and keeps the text a selection ends on', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(writePdf(12, 400, 600));
    try {
      await expect.poll(() => spansOn(page, 1).count(), { timeout: 20_000 }).toBeGreaterThan(1);
      // Far below the window: never drawn, no text.
      expect(await spansOn(page, 12).count()).toBe(0);

      await show(page, 12);
      // Within 700px of the view a page is drawn before it shows: page 11 is
      // above page 12, and page 10 is a page further.
      expect(await spansOn(page, 11).count()).toBeGreaterThan(1);
      await expect.poll(() => spansOn(page, 1).count()).toBe(0);
      expect(await canvasWidth(page, 1)).toBe(0);
      // The page keeps its place while freed, so the scroll does not jump.
      expect((await page.locator('[data-pdf-page="1"]').boundingBox())!.height).toBeGreaterThan(
        400
      );

      // Back at the top it is drawn again, and a selection ending on it holds it.
      await show(page, 1);
      await spansOn(page, 1)
        .first()
        .evaluate((span) => getSelection()!.selectAllChildren(span));
      await show(page, 12);
      await expect.poll(() => spansOn(page, 6).count()).toBe(0);
      await page.waitForTimeout(300);
      expect(await spansOn(page, 1).count()).toBeGreaterThan(1);
      expect(await selectedText(page)).toContain('Page 1 opens');
      // Its words, not its picture.
      expect(await canvasWidth(page, 1)).toBe(0);
      // Letting go of the selection frees it.
      await page.evaluate(() => getSelection()!.removeAllRanges());
      await expect.poll(() => spansOn(page, 1).count()).toBe(0);
    } finally {
      await page.close();
    }
  }, 120_000);

  // A freed page's text leaves the document, and a range that runs over it goes
  // on without it: no mark, no error, only fewer words in the quote. So the
  // selection keeps the text of every page it covers, and the pictures go.
  it.for(CHROMIUMS)(
    'keeps the text of every page between the two ends of a selection in %s',
    { timeout: 120_000 },
    async ([, version], ctx) => {
      if (!browser) return ctx.skip();
      const page = await open(writePdf(14, 400, 600), { chromium: version });
      try {
        await show(page, 1);
        const alpha = spansOn(page, 1).filter({ hasText: 'Page 1 opens with alpha.' });
        const start = (await alpha.boundingBox())!;
        // A click sets the anchor partway along the first line.
        await page.mouse.click(start.x + start.width / 2, start.y + start.height / 2);
        await show(page, 12);
        const omega = spansOn(page, 12).filter({ hasText: 'Page 12 closes with omega.' });
        // Shift and a click, eleven pages on. Again if the pages above were still
        // growing to their drawn height, which moves the line from under the pointer.
        await expect
          .poll(
            async () => {
              const end = (await omega.boundingBox())!;
              await page.keyboard.down('Shift');
              await page.mouse.click(end.x + end.width - 1, end.y + end.height / 2);
              await page.keyboard.up('Shift');
              return (await selectedText(page)).match(/closes with omega/g)?.length;
            },
            { timeout: 20_000 }
          )
          .toBe(12);
        const text = await selectedText(page);
        // It starts where the click was, not at the top of the page.
        expect(text).not.toContain('Page 1 opens');
        expect(text.trimStart()).toMatch(/^\S* ?with alpha\./);
        expect(text).toContain('Page 1 closes with omega.');
        for (let number = 2; number <= 11; number++) {
          expect(text).toContain(`Page ${number} opens with alpha.`);
          expect(text).toContain(`Page ${number} closes with omega.`);
        }
        expect(text).toContain('Page 12 closes with omega');
        expect(text).not.toContain('Page 13');
        // Their pictures stay freed: only their words are needed.
        expect(await canvasWidth(page, 1)).toBe(0);
        expect(await canvasWidth(page, 6)).toBe(0);

        // Scrolling on drops none of it, and the quote carries all of it.
        await show(page, 14);
        await page.waitForTimeout(300);
        expect(await selectedText(page)).toBe(text);
        await show(page, 12);
        const line = (await omega.boundingBox())!;
        const quote = await ask(page, { x: line.x + line.width / 2, y: line.y + line.height / 2 });
        expect(quote.text).toBe(text);
        expect(quote.source.locator).toBe('/work/report.pdf, pages 1 to 12');

        // Letting go frees every page away from the view.
        await page.evaluate(() => getSelection()!.removeAllRanges());
        await expect.poll(() => spansOn(page, 6).count()).toBe(0);
        await expect.poll(() => spansOn(page, 1).count()).toBe(0);
      } finally {
        await page.close();
      }
    }
  );

  it('keeps a selection while the panel is made narrower', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(writePdf(3, 400, 300));
    try {
      await show(page, 2);
      await show(page, 1);
      await page.evaluate(() => {
        const text = (number: number) =>
          document.querySelectorAll(`[data-pdf-page="${number}"] .textLayer > span`)[1].firstChild!;
        getSelection()!.setBaseAndExtent(text(1), 5, text(2), 8);
      });
      const before = await selectedText(page);
      expect(before).toMatch(/^1 closes with omega\.[\s\S]*Page 2 c$/);
      await page.evaluate(() => (document.getElementById('body')!.style.width = '400px'));
      await expect
        .poll(async () => (await page.locator('[data-pdf-page="1"] canvas').boundingBox())!.width)
        .toBe(368);
      await page.waitForTimeout(300);
      expect(await selectedText(page)).toBe(before);
      // The same spans, laid over the page at its new size.
      const canvasBox = (await page.locator('[data-pdf-page="1"] canvas').boundingBox())!;
      expect(await page.locator('[data-pdf-page="1"] .textLayer').boundingBox()).toEqual(canvasBox);
      const line = (await spansOn(page, 1).first().boundingBox())!;
      expect(line.x - canvasBox.x).toBeCloseTo((36 / 400) * canvasBox.width, 0);
    } finally {
      await page.close();
    }
  }, 120_000);

  // A large page on a dense screen asks for more dots than one canvas may hold.
  it('draws a page at its largest zoom, its words over it', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(writePdf(1, 400, 600), { deviceScaleFactor: 2 });
    try {
      await expect.poll(() => spansOn(page, 1).count(), { timeout: 20_000 }).toBeGreaterThan(1);
      await page.evaluate(() => (document.getElementById('body')!.style.width = '1000px'));
      await page.getByRole('region', { name: 'report.pdf PDF preview' }).focus();
      for (let press = 0; press < 12; press++) await page.keyboard.press('+');
      const canvas = page.locator('[data-pdf-page="1"] canvas');
      await expect.poll(async () => (await canvas.boundingBox())!.width).toBe((1000 - 32) * 4);
      await expect
        .poll(() => canvas.getAttribute('data-rendered'), { timeout: 30_000 })
        .toBe('true');
      expect(await page.getByText('Could not render page 1').count()).toBe(0);
      expect(
        await canvas.evaluate((drawn: HTMLCanvasElement) => drawn.width * drawn.height)
      ).toBeLessThanOrEqual(32_000_000);
      const box = (await canvas.boundingBox())!;
      const line = (await spansOn(page, 1).first().boundingBox())!;
      expect(line.x - box.x).toBeCloseTo((36 / 400) * box.width, 0);
    } finally {
      await page.close();
    }
  }, 120_000);
});
