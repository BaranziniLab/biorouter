// @vitest-environment node
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { injectArtifactBrowserCsp } from '../../utils/artifactSecurity';
import { withPreviewSizeReporting } from '../../utils/previewSize';
import { renderedHtmlInstall } from './renderedHtmlReview';

const HOST_URL = 'http://preview-host.test/';
let browser: Browser | null = null;

async function launchChromium(): Promise<Browser | null> {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch({ ...options, ignoreDefaultArgs: ['--hide-scrollbars'] });
    } catch {
      // Try the next build.
    }
  }
  return null;
}

beforeAll(async () => {
  browser = await launchChromium();
  if (!browser) {
    console.warn(
      'No Playwright Chromium build or system Chrome found. Skipping rendered layout tests.'
    );
  }
}, 120_000);

afterAll(async () => {
  await browser?.close();
}, 120_000);

async function readPreview(page: Page, documentHtml: string) {
  // Chrome 158 can crash when a sandboxed srcdoc is added to the initial about:blank.
  await page.route('**/*', (route) =>
    route.request().url() === HOST_URL
      ? route.fulfill({
          contentType: 'text/html',
          body: '<!doctype html><html><body></body></html>',
        })
      : route.abort()
  );
  await page.goto(HOST_URL);

  const html = injectArtifactBrowserCsp(
    withPreviewSizeReporting(documentHtml, renderedHtmlInstall('test-document'))
  );
  return page.evaluate(async (srcdoc) => {
    const frame = document.createElement('iframe');
    frame.sandbox.add('allow-scripts', 'allow-downloads');
    frame.style.cssText = 'width: 300px; height: 200px';
    frame.srcdoc = srcdoc;
    const loaded = new Promise<void>((resolve) => frame.addEventListener('load', () => resolve()));
    document.body.append(frame);
    await loaded;
    return new Promise<{ text: string; truncated: boolean; sizes: number[]; origin: string }>(
      (resolve, reject) => {
        const prefix = 'biorouter-preview-rendered-text:test-request:test-document:';
        const timeout = setTimeout(() => reject(new Error('rendered read timed out')), 2_000);
        window.addEventListener('message', (event) => {
          if (
            event.source !== frame.contentWindow ||
            typeof event.data !== 'string' ||
            !event.data.startsWith(prefix)
          ) {
            return;
          }
          clearTimeout(timeout);
          const end = event.data.indexOf('\n', prefix.length);
          const [truncation, ...sizes] = event.data
            .slice(prefix.length, end)
            .split(',')
            .map(Number);
          resolve({
            text: event.data.slice(end + 1),
            truncated: truncation === 1,
            sizes,
            origin: event.origin,
          });
        });
        frame.contentWindow?.postMessage(
          { type: 'biorouter-preview-read-rendered', requestId: 'test-request', maxChars: 500 },
          '*'
        );
      }
    );
  }, html);
}

it('reads rendered text and layout from an opaque HTML preview', async (ctx) => {
  if (!browser) return ctx.skip();
  const page = await browser.newPage();
  try {
    const message = await readPreview(
      page,
      `<!doctype html><html><head><title>Source title</title>
      <style>.masked { display: none } body { margin: 0 }</style></head>
      <body><p>Visible report</p><p class="masked">Masked text</p>
      <div style="width: 900px; height: 600px"></div>
      <script>document.body.append('Script-rendered text')</script></body></html>`
    );
    expect(message.origin).toBe('null');
    expect(message.text).toContain('Visible report');
    expect(message.text).toContain('Script-rendered text');
    expect(message.text).not.toMatch(/Masked text|Source title|document\.body/);
    const [viewportWidth, viewportHeight, scrollWidth, scrollHeight] = message.sizes;
    expect(viewportWidth).toBeGreaterThan(0);
    expect(scrollWidth).toBeGreaterThan(viewportWidth);
    expect(scrollHeight).toBeGreaterThan(viewportHeight);
  } finally {
    await page.close();
  }
});

it.for([
  {
    style: 'body { display: contents } .masked { display: none }',
    body: 'Direct body text <p>Visible child</p><p class="masked">Masked child</p>',
    visible: ['Direct body text', 'Visible child'],
    masked: /Masked child/,
  },
  {
    style: 'body { visibility: hidden } .shown { visibility: visible }',
    body: 'Masked body <p>Masked child</p><div><span class="shown">Visible override</span></div>',
    visible: ['Visible override'],
    masked: /Masked body|Masked child/,
  },
  {
    style: 'body { display: none }',
    body: 'Masked body <p>Masked child</p>',
    visible: [],
    masked: /Masked body|Masked child/,
  },
])('honors rendered text masking with $style', async ({ style, body, visible, masked }, ctx) => {
  if (!browser) return ctx.skip();
  const page = await browser.newPage();
  try {
    const { text } = await readPreview(
      page,
      `<!doctype html><html><head><style>${style}</style></head><body>${body}</body></html>`
    );
    for (const fragment of visible) expect(text).toContain(fragment);
    expect(text).not.toMatch(masked);
  } finally {
    await page.close();
  }
});

it('bounds fallback text and signals truncation', async (ctx) => {
  if (!browser) return ctx.skip();
  const page = await browser.newPage();
  try {
    const { text, truncated } = await readPreview(
      page,
      `<!doctype html><html><body style="display: contents">${'x'.repeat(600)}</body></html>`
    );
    expect(text).toBe('x'.repeat(500));
    expect(truncated).toBe(true);
  } finally {
    await page.close();
  }
});
