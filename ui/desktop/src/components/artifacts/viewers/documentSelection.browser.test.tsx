// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import JSZip from 'jszip';
import { chromium, type Browser, type LaunchOptions, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

/**
 * Text in an Office document can be selected, asked about and copied (panel.md 22), measured in a
 * real Chromium with the real converters, the real `DocumentPreview` and the real menu, against
 * files written here. A workbook, and a table a notebook's cell wrote, is a frame of its own, so its
 * selection comes over the frame's channel; Word and PowerPoint are drawn in the app's page. A PDF's text layer has a file of its own
 * (`pdfTextLayer.browser.test.tsx`); here is the drag that starts beside its words.
 *
 * With nothing selected, a right press picks the word under the pointer, in these and in a text
 * file, and the system's menu never opens.
 *
 * Nothing reaches the network or a port, and Copy goes to a stand-in, never the clipboard.
 */
const HERE = dirname(fileURLToPath(import.meta.url));
const DESKTOP = join(HERE, '../../../..');
const HOST = 'http://document-preview.test/';

const XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';
const PACKAGE = 'http://schemas.openxmlformats.org/package/2006';
const OFFICE = 'http://schemas.openxmlformats.org/officeDocument/2006';
const types = (parts: Record<string, string>) =>
  `${XML}<Types xmlns="${PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>${Object.entries(
    parts
  )
    .map(([part, type]) => `<Override PartName="${part}" ContentType="${type}"/>`)
    .join('')}</Types>`;
const rels = (targets: [string, string][]) =>
  `${XML}<Relationships xmlns="${PACKAGE}/relationships">${targets
    .map(
      ([type, target], index) =>
        `<Relationship Id="rId${index + 1}" Type="${OFFICE}/relationships/${type}" Target="${target}"/>`
    )
    .join('')}</Relationships>`;

async function workbook(): Promise<string> {
  const zip = new JSZip();
  const main = 'application/vnd.openxmlformats-officedocument.spreadsheetml';
  zip.file(
    '[Content_Types].xml',
    types({
      '/xl/workbook.xml': `${main}.sheet.main+xml`,
      '/xl/worksheets/sheet1.xml': `${main}.worksheet+xml`,
    })
  );
  zip.file('_rels/.rels', rels([['officeDocument', 'xl/workbook.xml']]));
  zip.file(
    'xl/workbook.xml',
    `${XML}<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="${OFFICE}/relationships"><sheets><sheet name="Counts" sheetId="1" r:id="rId1"/></sheets></workbook>`
  );
  zip.file('xl/_rels/workbook.xml.rels', rels([['worksheet', 'worksheets/sheet1.xml']]));
  const cell = (at: string, text: string) =>
    `<c r="${at}" t="inlineStr"><is><t>${text}</t></is></c>`;
  zip.file(
    'xl/worksheets/sheet1.xml',
    `${XML}<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetData><row r="1">${cell('A1', 'Gene')}${cell('B1', 'Tissue')}</row><row r="2">${cell('A2', 'APOE')}${cell('B2', 'Liver')}</row></sheetData></worksheet>`
  );
  return zip.generateAsync({ type: 'base64' });
}

async function wordDocument(): Promise<string> {
  const zip = new JSZip();
  zip.file(
    '[Content_Types].xml',
    types({
      '/word/document.xml':
        'application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml',
    })
  );
  zip.file('_rels/.rels', rels([['officeDocument', 'word/document.xml']]));
  const paragraph = (text: string) => `<w:p><w:r><w:t>${text}</w:t></w:r></w:p>`;
  zip.file(
    'word/document.xml',
    `${XML}<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>${paragraph('Carriers were older at onset.')}${paragraph('The effect held in both cohorts.')}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr></w:body></w:document>`
  );
  return zip.generateAsync({ type: 'base64' });
}

/** A DataFrame the way pandas writes it, with markup that would run if it were let. */
const notebook = () =>
  Buffer.from(
    JSON.stringify({
      cells: [
        {
          cell_type: 'code',
          source: ['df.head()'],
          outputs: [
            {
              output_type: 'execute_result',
              data: {
                'text/html': [
                  '<table border="1" class="dataframe"><tbody>',
                  '<tr><th>0</th><td>APOE</td><td>Liver</td></tr>',
                  '<tr><th>1</th><td>GFAP</td><td>Brain</td></tr></tbody></table>',
                  '<script>document.body.dataset.ran = "script"</script>',
                  '<img src="x" onerror="document.body.dataset.ran = this.tagName">',
                  '<noscript><p title="</noscript><img src=x onerror=document.body.dataset.ran=1>"></p></noscript>',
                ],
              },
            },
          ],
        },
      ],
    })
  ).toString('base64');

/** The sample deck of the panel's harness: shapes, text and a chart. */
const deck = () =>
  readFileSync(join(DESKTOP, '.artifact-harness/sample-presentation.pptx.b64'), 'utf8').replace(
    /\s/g,
    ''
  );

/** One page with one line of Helvetica, 60pt in from the left edge. */
function pdf(line: string): string {
  const text = `BT /F1 14 Tf 60 150 Td (${line}) Tj ET`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    `<< /Length ${text.length} >>\nstream\n${text}\nendstream`,
  ];
  let body = '%PDF-1.4\n';
  const offsets = objects.map((object, index) => {
    const at = body.length;
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return at;
  });
  const table = offsets.map((at) => `${String(at).padStart(10, '0')} 00000 n \n`).join('');
  return Buffer.from(
    `${body}xref\n0 6\n0000000000 65535 f \n${table}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n${body.length}\n%%EOF\n`
  ).toString('base64');
}

const entry = `
import { useRef } from 'react';
import { createRoot } from 'react-dom/client';
import { QuotedTextSelection, useTextSelection } from '../../QuotedTextSelection';
import { AppTooltipProvider } from '../../ui/Tooltip';
import { onQuotedText } from '../../../utils/quotedText';
import DocumentPreview from '../DocumentPreview';
import NotebookPreview from '../NotebookPreview';
import { TextFilePreview } from './TextFile';

window.__quotes = [];
window.__copied = [];
window.__pressed = [];
window.addEventListener('contextmenu', (event) => window.__pressed.push(event), true);
window.electron = { copySelectedText: async (text) => void window.__copied.push(text), on() {}, off() {} };
onQuotedText('session-1', (quote) => window.__quotes.push(quote), () => document.getElementById('composer'));

const { format, data } = window.__file;
const bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
const title = 'report.' + format;
const text = ['ipynb', 'md', 'csv', 'r'].includes(format);
const file = text ? {
  kind: 'text', title, path: '/work/' + title, mimeType: 'text/plain',
  text: new TextDecoder().decode(bytes), size: bytes.length, found: true,
} : {
  kind: 'document', format, title, path: '/work/' + title,
  mimeType: 'application/octet-stream', data: bytes.buffer, size: bytes.length, found: true,
};

function Panel() {
  const ref = useRef(null);
  const selection = useTextSelection(ref, 'report');
  return (
    <QuotedTextSelection
      source={{ sessionId: 'session-1', title, locator: file.path }}
      selection={selection}
      sourceKey="report"
    >
      <div ref={ref} id="body" className="body" data-preview-open="true"
        data-selected={typeof selection.text === 'string' ? selection.text : ''}>
        <div data-preview-layer="current" className="h-full">
          {format === 'ipynb'
            ? <NotebookPreview file={file} resolvedTheme="light" />
            : text ? <TextFilePreview file={file} resolvedTheme="light" />
            : <DocumentPreview file={file} resolvedTheme="light" isResizing={false} />}
        </div>
      </div>
    </QuotedTextSelection>
  );
}
createRoot(document.getElementById('root')).render(<AppTooltipProvider><Panel /></AppTooltipProvider>);
`;

// Nothing in the app is selectable until a rule says so (main.css's base layer).
const CSS = `
  *, *::before, *::after { box-sizing: border-box; }
  body { margin: 0; user-select: none; font: 14px sans-serif; }
  .body { height: 600px; width: 560px; }
  .h-full { height: 100%; } .w-full { width: 100%; } .min-h-full { min-height: 100%; }
  .overflow-auto { overflow: auto; } .relative { position: relative; } .absolute { position: absolute; }
  .inset-0 { inset: 0; } .flex { display: flex; } .flex-col { flex-direction: column; }
  .items-center { align-items: center; } .justify-center { justify-content: center; }
  .mx-auto { margin-inline: auto; } .p-4 { padding: 16px; } iframe { border: 0; display: block; }
  [role='menu'] { background: #fff; border: 1px solid #ccc; } [role='menuitem'] { padding: 4px 8px; }
  ${[
    readFileSync(join(HERE, '../preview-panel.css'), 'utf8'),
    readFileSync(join(HERE, 'viewers.css'), 'utf8'),
  ].join('\n')}
`;

/** main.css's rules these viewers lean on: what may be selected, and how a page sits in its box. */
const MAIN_RULES = (() => {
  const main = readFileSync(join(DESKTOP, 'src/styles/main.css'), 'utf8');
  return [
    /(?:^|\n)([^{}]*?)\{[^{}]*user-select:\s*text[^{}]*\}/g,
    /(?:^|\n)\.artifact-(?:docx|pptx|document)[^{}]*\{[^{}]*\}/g,
  ]
    .flatMap((rules) => [...main.matchAll(rules)].map(([rule]) => rule))
    .join('\n');
})();

const emptyAssets: Plugin = {
  name: 'empty-assets',
  setup(plugin) {
    plugin.onResolve({ filter: /\?/ }, (args) => ({ path: args.path, namespace: 'empty' }));
    plugin.onLoad({ filter: /.*/, namespace: 'empty' }, () => ({
      contents: 'export default ""',
      loader: 'js',
    }));
  },
};

let browser: Browser | undefined;
let bundle = '';

/** The first Chromium this machine has. */
async function launch(options: LaunchOptions = {}): Promise<Browser | undefined> {
  for (const channel of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch({ ...channel, ...options });
    } catch {
      // Try the next installed browser.
    }
  }
  return undefined;
}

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
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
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
  format: string,
  data: string,
  width = 560,
  { css = '', from = browser } = {}
): Promise<Page> {
  const page = await from!.newPage({ viewport: { width: 640, height: 720 } });
  await page.route('**/*', (route) => {
    const url = route.request().url();
    if (url === HOST) {
      return route.fulfill({
        contentType: 'text/html',
        body: `<!doctype html><style>${CSS}${MAIN_RULES}</style><div id="root"></div><textarea id="composer"></textarea>`,
      });
    }
    // pdf.js's own worker and fonts, from this folder.
    const path =
      url === `${HOST}pdfWorker.ts`
        ? 'node_modules/pdfjs-dist/legacy/build/pdf.worker.min.mjs'
        : url.startsWith(`${HOST}pdfjs/`) && `public/${url.slice(HOST.length)}`;
    if (!path) return route.abort();
    const contentType = path.endsWith('.mjs') ? 'text/javascript' : 'application/octet-stream';
    return route.fulfill({ contentType, body: readFileSync(join(DESKTOP, path)) });
  });
  await page.goto(HOST);
  await page.evaluate((file) => void Object.assign(window, { __file: file }), { format, data });
  await page.addStyleTag({ content: `.body { width: ${width}px; }${css}` });
  await page.addScriptTag({ content: bundle, type: 'module' });
  return page;
}

interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Drags with the mouse from the start of one piece of text to the end of another. */
async function drag(page: Page, from: Box, to: Box) {
  const start = { x: from.x + 1, y: from.y + from.height / 2 };
  const end = { x: to.x + to.width - 1, y: to.y + to.height / 2 };
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  for (let step = 1; step <= 12; step++) {
    await page.mouse.move(
      start.x + ((end.x - start.x) * step) / 12,
      start.y + ((end.y - start.y) * step) / 12
    );
  }
  await page.mouse.up();
}

const words = (text: string) => text.replace(/\s+/g, ' ').trim();
const selected = async (page: Page) =>
  words((await page.locator('#body').getAttribute('data-selected')) ?? '');

async function choose(page: Page, at: Box, label: string) {
  const item = page.getByRole('menuitem', { name: label });
  // On a busy machine the page may still be closing the last menu and miss the first click.
  await expect
    .poll(
      async () => {
        if (await item.count()) return true;
        await page.mouse.click(at.x + 4, at.y + at.height / 2, { button: 'right' });
        return item.isVisible();
      },
      { timeout: 20_000, interval: 400 }
    )
    .toBe(true);
  await item.click();
  await expect.poll(() => page.getByRole('menu').count()).toBe(0);
}

/** Both of the menu's items, on the text that is selected now. */
async function askAndCopy(page: Page, at: Box, text: string, locator: string) {
  await expect.poll(() => selected(page), { timeout: 10_000 }).toBe(text);
  await choose(page, at, 'Ask about it');
  const quotes = await page.evaluate(
    () => (window as unknown as { __quotes: { text: string; source: object }[] }).__quotes
  );
  expect(quotes).toHaveLength(1);
  expect(words(quotes[0].text)).toBe(text);
  expect(quotes[0].source).toMatchObject({ locator });
  await choose(page, at, 'Copy');
  const copied = await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied);
  expect(copied.map(words)).toEqual([text]);
}

describe('text in an Office document', () => {
  it('is selected, asked about and copied in a workbook’s cells', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('xlsx', await workbook());
    try {
      const cells = page.frameLocator('iframe[name="biorouter-artifact-preview"]');
      const gene = cells.getByText('APOE');
      await gene.waitFor({ timeout: 30_000 });
      const from = (await gene.boundingBox())!;
      const to = (await cells.getByText('Liver').boundingBox())!;
      await drag(page, from, to);
      await expect.poll(() => selected(page), { timeout: 10_000 }).toMatch(/^APOE\b.*Liver$/);
      await askAndCopy(page, from, await selected(page), '/work/report.xlsx');
    } finally {
      await page.close();
    }
  }, 120_000);

  it('is selected, asked about and copied in a table a notebook’s cell wrote', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('ipynb', notebook());
    try {
      const output = page.frameLocator('iframe[name="biorouter-artifact-preview"]');
      const gene = output.getByText('APOE');
      await gene.waitFor({ timeout: 30_000 });
      // Its frame is as tall as the table, so nothing in it scrolls.
      await expect
        .poll(() =>
          output
            .locator('html')
            .evaluate((root) => [root.scrollHeight - root.clientHeight, root.clientHeight > 40])
        )
        .toEqual([0, true]);
      const from = (await gene.boundingBox())!;
      const to = (await output.getByText('Liver').boundingBox())!;
      await drag(page, from, to);
      await expect.poll(() => selected(page), { timeout: 10_000 }).toMatch(/^APOE\b.*Liver$/);
      await askAndCopy(page, from, await selected(page), '/work/report.ipynb');
      expect(await output.locator('body').getAttribute('data-ran')).toBeNull();
    } finally {
      await page.close();
    }
  }, 120_000);

  it('is selected, asked about and copied in a Word document', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('docx', await wordDocument());
    try {
      const first = page.getByText('Carriers were older at onset.');
      await first.waitFor({ timeout: 30_000 });
      const from = (await first.boundingBox())!;
      const to = (await page.getByText('The effect held in both cohorts.').boundingBox())!;
      await drag(page, from, to);
      await askAndCopy(
        page,
        from,
        'Carriers were older at onset. The effect held in both cohorts.',
        '/work/report.docx'
      );
    } finally {
      await page.close();
    }
  }, 120_000);

  // The person starts a little to the left of the line, as on paper.
  it('is selected by a drag that starts in the margin of a PDF page', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('pdf', pdf('Carriers were older at onset.'));
    try {
      const line = page.locator('.textLayer > span').first();
      await line.waitFor({ timeout: 30_000 });
      const box = (await line.boundingBox())!;
      const margin = { ...box, x: box.x - 40, width: 10 };
      await drag(page, margin, box);
      await expect.poll(() => selected(page)).toMatch(/^Carriers were older at onset\.?$/);
    } finally {
      await page.close();
    }
  }, 120_000);

  // pptx-renderer draws a slide's words as text in the app's page. A chart of a slide is a canvas:
  // its words are a picture, and Select an area is the way to them.
  it('is selected, asked about and copied on a slide', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('pptx', deck());
    try {
      await page.locator('.artifact-pptx-preview[data-rendered="true"]').waitFor({
        timeout: 60_000,
      });
      const text = await page.evaluate(() => {
        const slide = document.querySelector('[data-slide-index]')!;
        const walk = document.createTreeWalker(slide, NodeFilter.SHOW_TEXT);
        while (walk.nextNode()) {
          const value = walk.currentNode.textContent?.trim() ?? '';
          if (value.length > 6) return value;
        }
        return '';
      });
      expect(text).not.toBe('');
      const line = page.locator('[data-slide-index]').first().getByText(text).first();
      const box = (await line.boundingBox())!;
      await drag(page, box, box);
      await askAndCopy(page, box, words(text), '/work/report.pptx');
    } finally {
      await page.close();
    }
  }, 120_000);
});

describe('a right press with nothing selected', () => {
  const base64 = (text: string) => Buffer.from(text).toString('base64');
  const files: [string, string | (() => string | Promise<string>), string, string][] = [
    ['docx', wordDocument, 'Carriers were older at onset.', 'Carriers'],
    ['pdf', () => pdf('Carriers were older at onset.'), 'Carriers were older', 'Carriers'],
    ['xlsx', workbook, 'APOE', 'APOE'],
    ['ipynb', notebook, 'GFAP', 'GFAP'],
    ['md', base64('# Onset\n\nCarriers were older at onset.'), 'Carriers were older', 'Carriers'],
    ['csv', base64('Gene,Tissue\nAPOE,Liver'), 'APOE', 'APOE'],
    ['r', base64('# Carriers were older\nsummary(fit)'), 'Carriers were older', 'Carriers'],
  ];
  it.for(files)(
    'picks its word: %s',
    { timeout: 120_000 },
    async ([format, data, line, word], ctx) => {
      if (!browser) return ctx.skip();
      const page = await open(format, typeof data === 'string' ? data : await data());
      try {
        const framed = format === 'xlsx' || format === 'ipynb';
        const at = (
          framed ? page.frameLocator('iframe[name="biorouter-artifact-preview"]') : page
        ).getByText(line);
        await at.first().waitFor({ timeout: 30_000 });
        const box = (await at.first().boundingBox())!;
        // The word's own place: the line of a script starts with its number and a mark.
        const dx = await at.first().evaluate((element, needle) => {
          const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
          while (walker.nextNode()) {
            const from = walker.currentNode.textContent!.indexOf(needle);
            if (from < 0) continue;
            const range = document.createRange();
            range.setStart(walker.currentNode, from);
            range.setEnd(walker.currentNode, from + needle.length);
            const rect = range.getBoundingClientRect();
            return rect.left + rect.width / 2 - element.getBoundingClientRect().left;
          }
          throw new Error(`no ${needle}`);
        }, word);
        const point = { x: box.x + dx, y: box.y + box.height / 2 };
        await page.mouse.click(point.x, point.y, { button: 'right' });
        await page.getByRole('menuitem', { name: 'Copy' }).click();
        await expect.poll(() => page.getByRole('menu').count()).toBe(0);
        expect(
          await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
        ).toEqual([word]);

        // Under the last line: no menu, and not the system's.
        if (framed) return;
        await page.evaluate(() => getSelection()!.removeAllRanges());
        const body = (await page.locator('#body').boundingBox())!;
        await page.mouse.click(body.x + 20, body.y + body.height - 8, { button: 'right' });
        expect(await page.getByRole('menu').count()).toBe(0);
        expect(
          await page.evaluate(() =>
            (window as unknown as { __pressed: Event[] }).__pressed.map(
              ({ defaultPrevented }) => defaultPrevented
            )
          )
        ).toEqual([true, true]);
      } finally {
        await page.close();
      }
    }
  );

  it('asks about a word of a PDF with its page', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('pdf', pdf('Carriers were older at onset.'));
    try {
      const line = page.locator('.textLayer > span').first();
      await line.waitFor({ timeout: 30_000 });
      await line.click({ button: 'right', position: { x: 6, y: 6 } });
      await page.getByRole('menuitem', { name: 'Ask about it' }).click();
      const quotes = () =>
        page.evaluate(() => (window as unknown as { __quotes: object[] }).__quotes);
      await expect
        .poll(quotes)
        .toMatchObject([{ text: 'Carriers', source: { locator: '/work/report.pdf, page 1' } }]);
    } finally {
      await page.close();
    }
  }, 120_000);
});

// A page drawn to the width of a narrow panel has type nobody reads (a Letter page at 360px draws
// 11pt at 6px), so every document zooms, and all of a page wider than the panel can be scrolled to.
//
// Where the scrollbars are classic, as on Windows and Linux, the page scrolls to its end too: the
// scrollers keep a scrollbar's gutter on both edges (main.css), which Chromium leaves out of how far
// a box scrolls sideways, and the page's last pixels stayed under the scrollbar or past the panel
// (`pageEndRoom`). Classic scrollbars are forced here, so a Mac sees what Linux does; and once more in
// a browser that draws them, as the app does, where a headless one hides them.
describe('a document in a narrow panel', () => {
  const documents: [string, () => string | Promise<string>, string, string][] = [
    ['docx', wordDocument, '.docx-wrapper > section.docx', 'section.docx p'],
    ['pdf', () => pdf('Carriers were older at onset.'), '.br-pdf-page', '.textLayer > span'],
    ['pptx', deck, '[data-slide-index]', '[data-slide-index] span'],
  ];
  const CLASSIC =
    '.artifact-document-scroll::-webkit-scrollbar { width: 15px; height: 15px; background: #eee; }' +
    '.artifact-document-scroll::-webkit-scrollbar-thumb { background: #888; }';
  const scrollbars = ['its own scrollbars', 'classic scrollbars', 'classic scrollbars, drawn'];
  // A panel is seldom a whole number of pixels wide.
  const PANEL = 360.5;
  // The name reads its first two.
  const cases = documents.flatMap(([format, ...rest]) =>
    scrollbars.map((bars) => [format, bars, ...rest] as const)
  );

  let drawing: Browser | undefined;
  beforeAll(async () => {
    if (browser) drawing = await launch({ ignoreDefaultArgs: ['--hide-scrollbars'] });
  }, 120_000);
  afterAll(async () => {
    await drawing?.close();
  });

  it.for(cases)('is read larger: %s, with %s', { timeout: 120_000 }, async (document, ctx) => {
    const [format, bars, data, pageAt, textAt] = document;
    const from = bars.endsWith('drawn') ? drawing : browser;
    if (!from) return ctx.skip();
    const css = bars === 'its own scrollbars' ? '' : CLASSIC;
    const page = await open(format, await data(), PANEL, { css, from });
    try {
      const sheet = page.locator(pageAt).first();
      const text = page.locator(textAt).first();
      await text.waitFor({ timeout: 60_000 });
      const scroller = page.getByRole('region');
      const width = async () => (await sheet.boundingBox())!.width;
      const sideways = () => scroller.evaluate((box) => box.scrollWidth - box.clientWidth);
      // Drawn to the panel at first, with nothing to scroll sideways.
      await expect.poll(width, { timeout: 20_000 }).toBeLessThanOrEqual(PANEL);
      expect(await sideways()).toBe(0);
      const fitted = await width();
      const small = (await text.boundingBox())!.height;

      await scroller.focus();
      for (let press = 0; press < 4; press++) await page.keyboard.press('+');
      await expect(
        page.getByRole('group', { name: 'Preview zoom' }).textContent()
      ).resolves.toContain('200%');
      await expect.poll(async () => Math.round(((await width()) / fitted) * 10)).toBe(20);
      await expect
        .poll(async () => (await text.boundingBox())!.height / small)
        .toBeGreaterThan(1.8);

      // From the first letter of a line to its last: scrolled to either end, the page is in the
      // view, the scroller less the gutter on each of its edges, with the air at its start kept at
      // its end.
      const air = async (to: 'start' | 'end') => {
        const view = await scroller.evaluate((box: HTMLElement, end) => {
          box.scrollLeft = end ? box.scrollWidth : 0;
          const left = box.getBoundingClientRect().left + (box.offsetWidth - box.clientWidth) / 2;
          return { left, right: left + box.clientWidth };
        }, to === 'end');
        const box = (await sheet.boundingBox())!;
        return to === 'end' ? view.right - (box.x + box.width) : box.x - view.left;
      };
      const start = await air('start');
      expect(start).toBeGreaterThanOrEqual(0);
      expect(await air('end')).toBeGreaterThanOrEqual(start - 0.5);

      await page.keyboard.press('0');
      await expect.poll(width).toBeCloseTo(fitted, 0);
      expect(await page.getByRole('group', { name: 'Preview zoom' }).count()).toBe(0);
      expect(await sideways()).toBe(0);
    } finally {
      await page.close();
    }
  });
});
