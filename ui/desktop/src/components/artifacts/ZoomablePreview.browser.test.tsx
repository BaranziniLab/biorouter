// @vitest-environment node
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser } from 'playwright';
import { expect, it } from 'vitest';
import { injectArtifactBrowserCsp } from '../../utils/artifactSecurity';
import { PREVIEW_COPY } from './copy';

const host = 'http://zoom-preview.test/';
const report = injectArtifactBrowserCsp(`<!doctype html><html><head>
  <style>
    body { margin: 0; width: 600px; height: 450px; }
    input { position: absolute; left: 512px; top: 392px; width: 32px; height: 32px; margin: 0; }
  </style></head><body>
  <input type="checkbox" aria-label="Include observations"></body></html>`);

const entry = `
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../ui/Tooltip';
import { PreviewBar, PreviewBarScope } from './PreviewBar';
import { ZoomablePreview } from './ZoomablePreview';

createRoot(document.getElementById('root')).render(
  <AppTooltipProvider>
    <PreviewBarScope>
      <PreviewBar name="Report" />
      <div style={{ width: 320, height: 240 }}>
        <ZoomablePreview>
          <iframe className="h-full w-full" sandbox="allow-scripts allow-downloads"
            srcDoc={${JSON.stringify(report)}} />
        </ZoomablePreview>
      </div>
    </PreviewBarScope>
  </AppTooltipProvider>
);
`;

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

it('reveals more of a wide sandboxed report in a narrow panel and keeps its controls live', async (ctx) => {
  const browser = await launch();
  if (!browser) return ctx.skip();
  try {
    const bundle = await build({
      stdin: {
        contents: entry,
        loader: 'tsx',
        resolveDir: dirname(fileURLToPath(import.meta.url)),
      },
      bundle: true,
      write: false,
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
      loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
      logLevel: 'silent',
    });
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    // A real page origin keeps sandboxed srcdoc separate from Chromium's initial about:blank.
    await page.route('**/*', (route) =>
      route.request().url() === host
        ? route.fulfill({
            contentType: 'text/html',
            body: `<!doctype html><style>
              iframe { display: block; border: 0; }
              .w-full { width: 100%; } .h-full { height: 100%; } .overflow-auto { overflow: auto; }
            </style><div id="root"></div>`,
          })
        : route.abort()
    );
    await page.goto(host);
    await page.addScriptTag({ content: bundle.outputFiles[0].text });
    const viewport = page.getByRole('region', { name: PREVIEW_COPY.zoomViewport });
    const field = page.frameLocator('iframe').getByRole('checkbox');
    const innerSize = () => field.evaluate(() => [window.innerWidth, window.innerHeight]);
    const zoom = (name: string) => page.getByRole('button', { name, exact: true }).click();
    expect(await innerSize()).toEqual([320, 240]);
    await zoom(PREVIEW_COPY.zoomOut);
    // The frame's layout width at 75% is fractional and innerWidth is integral.
    const [width, height] = await innerSize();
    expect(Math.abs(width - 320 / 0.75)).toBeLessThan(1);
    expect(height).toBe(320);
    await zoom(PREVIEW_COPY.zoomOut);
    await expect.poll(innerSize).toEqual([640, 480]);
    const outerScroll = () => viewport.evaluate((box) => [box.scrollLeft, box.scrollTop]);
    await viewport.evaluate((box) => {
      box.scrollLeft = box.scrollTop = 20;
    });
    expect(await outerScroll()).toEqual([0, 0]);
    const bounds = (await viewport.boundingBox())!;
    expect(await page.locator('iframe').boundingBox()).toEqual(bounds);
    // Chrome can report the new frame size before its compositor routes pointer events
    // through the updated transform. Probe the painted center without scrolling or clicking.
    const x = bounds.x + 264;
    const y = bounds.y + 204;
    await expect
      .poll(
        async () => {
          await page.mouse.move(x - 1, y);
          await page.mouse.move(x, y);
          return field.evaluate((input) => input.matches(':hover'));
        },
        { timeout: 5_000 }
      )
      .toBe(true);
    await page.mouse.click(x, y);
    await expect.poll(() => field.isChecked()).toBe(true);
    expect(await field.evaluate(() => [window.scrollX, window.scrollY])).toEqual([0, 0]);
    await zoom(PREVIEW_COPY.resetZoom);
    await zoom(PREVIEW_COPY.zoomIn);
    const geometry = await viewport.evaluate((box) => ({
      visible: [box.clientWidth, box.clientHeight],
      total: [box.scrollWidth, box.scrollHeight],
    }));
    expect(await innerSize()).toEqual(geometry.visible);
    expect(geometry.total).toEqual(geometry.visible.map((size) => Math.round(size * 1.25)));
    await zoom(PREVIEW_COPY.resetZoom);
    expect(await outerScroll()).toEqual([0, 0]);
    expect(await field.isChecked()).toBe(true);
  } finally {
    await browser.close();
  }
}, 120_000);
