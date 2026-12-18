// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { ARTIFACT_BROWSER_CSP } from '../../../utils/artifactSecurity';

/**
 * The pictures the model gets of a tab nobody is looking at, made in a real Chromium by the real
 * pdf.js, xlsx-preview and docx-preview (context.md 4.6). jsdom has no canvas and no layout.
 *
 * The copies are then shown as main shows them: under the same policy, in a page where every request
 * but `data:` is refused and counted. Nothing reaches the network, a port or the clipboard.
 */
const HERE = dirname(fileURLToPath(import.meta.url));
const DESKTOP = join(HERE, '../../../..');
const DOCUMENTS = join(DESKTOP, '../../crates/biorouter-mcp/src/webdocuments/tests/data');
const HOST = 'http://panel-picture.test/';

/** Two pages, 200 by 100 points: the first black on its left half, the second on its right. */
function writePdf(): Buffer {
  const pages = ['0 0 100 100 re f', '100 0 100 100 re f'];
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    `<< /Type /Pages /Kids [3 0 R 5 0 R] /Count ${pages.length} >>`,
    ...pages.flatMap((draws, index) => [
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents ${4 + index * 2} 0 R >>`,
      `<< /Length ${draws.length} >>\nstream\n${draws}\nendstream`,
    ]),
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const xref = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  pdf += offsets.map((offset) => `${String(offset).padStart(10, '0')} 00000 n \n`).join('');
  pdf += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(pdf, 'latin1');
}

const entry = `
import { panelCopyDoc, panelPicture } from './panelPicture';
const bytes = (base64) => Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
const how = ({ base64, ...preview }) => ({
  state: {
    kind: 'file',
    preview: {
      title: 'a', path: '/w/a', size: 1, revision: 'rev-1', found: true, ...preview,
      ...(base64 ? { data: bytes(base64).buffer } : {}),
    },
  },
});
// Each kind is a file of its own: a copy is kept by its file and version.
window.copyOf = (preview, at) =>
  panelCopyDoc({ kind: 'file', path: '/w/a.' + (preview.format ?? preview.kind) }, at, how(preview));
window.pictureOf = async (preview, at, points) => {
  const png = await panelPicture({ kind: 'file', path: '/w/a' }, at, how(preview));
  if (!png) return null;
  const image = await createImageBitmap(new Blob([png], { type: 'image/png' }));
  const canvas = new OffscreenCanvas(image.width, image.height);
  const context = canvas.getContext('2d');
  context.drawImage(image, 0, 0);
  return {
    width: image.width,
    height: image.height,
    points: points.map(([x, y]) =>
      [...context.getImageData(x * image.width, y * image.height, 1, 1).data]
    ),
  };
};
window.ready = true;
`;

const bytesOfFonts: Plugin = {
  name: 'bytes-of-fonts',
  setup(plugin) {
    plugin.onResolve({ filter: /\?url/ }, (args) => ({ path: args.path, namespace: 'asset' }));
    plugin.onLoad({ filter: /.*/, namespace: 'asset' }, () => ({
      contents: 'export default "data:font/woff2;base64,"',
      loader: 'js',
    }));
  },
};

type Preview = Record<string, unknown>;
type At = { page?: number; sheet?: string };
interface Pictured {
  width: number;
  height: number;
  points: number[][];
}
interface Hooks {
  ready?: boolean;
  copyOf(
    preview: Preview,
    at: At
  ): Promise<{
    revision: string;
    html: string;
    width: number;
    height: number;
  } | null>;
  pictureOf(preview: Preview, at: At, points: number[][]): Promise<Pictured | null>;
}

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
let host: Page;

beforeAll(async () => {
  browser = await launch();
  if (!browser) {
    console.warn('No Chromium found: skipping the panel picture browser tests.');
    return;
  }
  const result = await build({
    stdin: { contents: entry, loader: 'ts', resolveDir: HERE },
    bundle: true,
    write: false,
    format: 'esm',
    jsx: 'automatic',
    platform: 'browser',
    define: { 'process.env.NODE_ENV': '"production"' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    plugins: [bytesOfFonts],
    logLevel: 'silent',
  });
  host = await browser.newPage();
  await host.route('**/*', async (route) => {
    const { href, pathname } = new URL(route.request().url());
    if (href === HOST) {
      return route.fulfill({ contentType: 'text/html', body: '<!doctype html><body></body>' });
    }
    if (pathname === '/app.js') {
      return route.fulfill({
        contentType: 'text/javascript',
        body: result.outputFiles[0].text,
      });
    }
    if (pathname === '/pdfWorker.ts') {
      return route.fulfill({
        contentType: 'text/javascript',
        body: readFileSync(
          join(DESKTOP, 'node_modules/pdfjs-dist/legacy/build/pdf.worker.min.mjs'),
          'utf8'
        ),
      });
    }
    return route.abort();
  });
  await host.goto(HOST);
  await host.addScriptTag({ url: `${HOST}app.js`, type: 'module' });
  await host.waitForFunction(() => (window as unknown as Hooks).ready);
}, 120_000);

afterAll(async () => {
  await browser?.close();
});

const pictureOf = (preview: Preview, at: At, points: number[][]) =>
  host.evaluate(
    ([p, a, where]) =>
      (window as unknown as Hooks).pictureOf(p as Preview, a as At, where as number[][]),
    [preview, at, points]
  );
const copyOf = async (preview: Preview, at: At = {}) => {
  const doc = await host.evaluate(
    ([p, a]) => (window as unknown as Hooks).copyOf(p as Preview, a as At),
    [preview, at]
  );
  if (!doc) throw new Error('no copy');
  return doc;
};
const office = (name: string, format: string) => ({
  kind: 'document',
  format,
  mimeType: 'x',
  base64: readFileSync(join(DOCUMENTS, name)).toString('base64'),
});

/** Shows a copy the way main does, and counts what it asks for. */
async function show(doc: { html: string; width: number; height: number }) {
  const page = await browser!.newPage({ viewport: { width: doc.width, height: doc.height } });
  const asked: string[] = [];
  await page.route('**/*', (route) => {
    if (route.request().url() === `${HOST}copy`) {
      return route.fulfill({
        contentType: 'text/html',
        headers: { 'content-security-policy': `${ARTIFACT_BROWSER_CSP}; sandbox allow-scripts` },
        body: doc.html,
      });
    }
    asked.push(route.request().url());
    return route.abort();
  });
  await page.goto(`${HOST}copy`);
  return { page, asked };
}

const BLACK = [0, 0, 0, 255];
const WHITE = [255, 255, 255, 255];

describe('a picture made from the file', () => {
  it('is of the page of a PDF that was asked for, and of a page there is', async () => {
    if (!browser) return;
    const pdf = {
      kind: 'document',
      format: 'pdf',
      mimeType: 'application/pdf',
      base64: writePdf().toString('base64'),
    };
    const halves = [
      [0.25, 0.5],
      [0.75, 0.5],
    ];
    expect(await pictureOf(pdf, { page: 1 }, halves)).toEqual({
      width: 1600,
      height: 800,
      points: [BLACK, WHITE],
    });
    expect((await pictureOf(pdf, { page: 2 }, halves))?.points).toEqual([WHITE, BLACK]);
    expect((await pictureOf(pdf, { page: 9 }, halves))?.points).toEqual([WHITE, BLACK]);
    expect(
      await pictureOf({ ...pdf, base64: Buffer.from('not a PDF').toString('base64') }, {}, [])
    ).toBeNull();
  });

  it('of an image is on white, and never wider than 2,000 pixels', async () => {
    if (!browser) return;
    const svg = (attributes: string) =>
      `<svg xmlns="http://www.w3.org/2000/svg" ${attributes}><rect width="50%" height="100%"/></svg>`;
    const image = (attributes: string) => ({
      kind: 'image',
      mimeType: 'image/svg+xml',
      dataUrl: `data:image/svg+xml;base64,${Buffer.from(svg(attributes)).toString('base64')}`,
    });
    const halves = [
      [0.25, 0.5],
      [0.75, 0.5],
    ];
    // Small drawings are made large enough to read.
    expect(await pictureOf(image('width="40" height="20"'), {}, halves)).toEqual({
      width: 1000,
      height: 500,
      points: [BLACK, WHITE],
    });
    expect(await pictureOf(image('width="9000" height="3000"'), {}, [])).toMatchObject({
      width: 1000,
    });
  });
});

describe('a private copy', () => {
  it('of a workbook is the sheet asked for, whole, and asks for nothing', async () => {
    if (!browser) return;
    const doc = await copyOf(office('FinancialSample.xlsx', 'xlsx'));
    expect(doc.revision).toBe('rev-1#');
    const { page, asked } = await show(doc);
    const seen = await page.evaluate(() => ({
      rows: document.querySelectorAll('tr').length,
      text: document.body.innerText,
      scripts: document.querySelectorAll('script, a[href], iframe, form').length,
    }));
    expect(seen.rows).toBeGreaterThan(100);
    expect(seen.text).toContain('Segment');
    expect(seen.scripts).toBe(0);
    expect(asked).toEqual([]);
    await page.close();
  });

  it('of a Word document is its pages of white paper, and asks for nothing', async () => {
    if (!browser) return;
    const doc = await copyOf(office('sample.docx', 'docx'));
    expect(doc).toMatchObject({ revision: 'rev-1', width: 900, height: 1150 });
    const { page, asked } = await show(doc);
    const paper = await page.evaluate(() => {
      const section = document.querySelector('section.docx');
      return {
        words: section?.textContent?.trim().length ?? 0,
        ground: section ? getComputedStyle(section).backgroundColor : '',
        live: document.querySelectorAll('script, a[href], iframe, form').length,
      };
    });
    expect(paper.words).toBeGreaterThan(10);
    expect(paper.ground).toBe('rgb(255, 255, 255)');
    expect(paper.live).toBe(0);
    expect(asked).toEqual([]);
    await page.close();
  });

  it('of an HTML file runs its own code, under the same policy as in the panel', async () => {
    if (!browser) return;
    const doc = await copyOf({
      kind: 'html',
      mimeType: 'text/html',
      text: `<!doctype html><body><p id="out">before</p><img src="https://example.org/track.png">
        <script>document.getElementById('out').textContent = 'drawn by its code'</script></body>`,
    });
    const { page, asked } = await show(doc);
    expect(await page.locator('#out').textContent()).toBe('drawn by its code');
    expect(asked).toEqual([]);
    await page.close();
  });
});
