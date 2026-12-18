// @vitest-environment node
/**
 * Whether a figure actually runs inside the standalone wrapper page — the
 * artifact window, "open in browser", and the headless renderer's blob: tab.
 *
 * jsdom cannot answer this: it neither evaluates CSP nor implements the
 * inheritance rule that caused the bug (a `srcdoc` document enforces its
 * parent's policy list as well as its own). The figure is a real CDN-mode
 * `render_mermaid` document restored by the same bundled code as production.
 */
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { prepareArtifactHtml } from './offlineArtifact';
import {
  ARTIFACT_WRAPPER_CSP,
  injectArtifactBrowserCsp,
  wrapArtifactForBrowser,
} from './artifactSecurity';

const here = dirname(fileURLToPath(import.meta.url));
const CDN_FIXTURE = resolve(here, '__fixtures__/autovis-mermaid-cdn.html');

/** The policy this page carried before the fix, kept as a negative control. */
const PRE_FIX_WRAPPER_CSP = "default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'";

/** Launch whichever Chromium build this machine downloaded (full or headless shell). */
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

describe('a figure inside the standalone wrapper page', () => {
  let browser: Browser | null = null;
  let figure = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      // Say so out loud: a silently skipped browser test reads as a passing one.
      console.warn(
        'No Playwright Chromium build found — skipping the wrapper CSP tests. ' +
          'Run `npx playwright install chromium` to enable them.'
      );
    }
    figure = await prepareArtifactHtml(readFileSync(CDN_FIXTURE, 'utf-8'));
  }, 120_000);

  // An explicit budget: tearing down a browser that parsed 3.3 MB of library
  // three times has overrun the suite's default 30 s hook timeout on a loaded
  // machine, which fails the file after every test in it has passed.
  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  const openWrapped = async (wrapperCsp: string) => {
    const page = await browser!.newPage();
    const requests: string[] = [];
    // Served from an origin, not `setContent` on about:blank, where installed
    // Chrome closes on a sandboxed srcdoc frame. The app opens a file.
    const address = 'http://artifact-wrapper.test/';
    await page.route(/^https?:/, (route) => {
      const url = route.request().url();
      if (url === address) {
        return route.fulfill({
          contentType: 'text/html',
          body: wrapArtifactForBrowser(figure).replace(ARTIFACT_WRAPPER_CSP, wrapperCsp),
        });
      }
      requests.push(url);
      return route.abort();
    });
    await page.goto(address, { waitUntil: 'load' });
    expect(requests).toEqual([]);
    return page;
  };

  /** The figure runs in a sandboxed, opaque-origin frame; reach it as a frame. */
  const guestOf = (page: Awaited<ReturnType<typeof openWrapped>>) => {
    const guest = page.frames().find((f) => f !== page.mainFrame());
    if (!guest) throw new Error('the wrapper did not create its preview frame');
    return guest;
  };

  it('runs its scripts and draws the diagram', async (ctx) => {
    if (!browser) return ctx.skip();

    const page = await openWrapped(ARTIFACT_WRAPPER_CSP);
    try {
      await expect
        .poll(
          () =>
            guestOf(page).evaluate(
              () => typeof (window as unknown as Record<string, unknown>).mermaid
            ),
          { timeout: 15_000 }
        )
        .toBe('object');
      await guestOf(page).waitForSelector('#mermaidTarget svg', { timeout: 15_000 });
      expect(await guestOf(page).locator('[role="alert"]').count()).toBe(0);
    } finally {
      await page.close();
    }
  }, 60_000);

  it('renders a data: image, which script-src alone does not restore', async (ctx) => {
    if (!browser) return ctx.skip();

    // Measured while diagnosing this: adding only `script-src` to the wrapper
    // left `default-src 'none'` governing images, so a figure that embeds its
    // own assets stayed broken in a way that looks like a different bug.
    const page = await openWrapped(ARTIFACT_WRAPPER_CSP);
    try {
      const decoded = await guestOf(page).evaluate(async () => {
        const img = document.createElement('img');
        img.src = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
        document.body.appendChild(img);
        await new Promise((done) => {
          img.onload = done;
          img.onerror = done;
        });
        return img.naturalWidth;
      });

      expect(decoded).toBe(1);
    } finally {
      await page.close();
    }
  }, 60_000);

  it('ran nothing at all under the policy this page used to carry', async (ctx) => {
    if (!browser) return ctx.skip();

    // The shipped defect, kept as a negative control: the guest inherits the
    // wrapper's `default-src 'none'`, so not even the figure's own error card
    // appears — which is why the surface failed silently.
    const page = await openWrapped(PRE_FIX_WRAPPER_CSP);
    try {
      await page.waitForTimeout(2_000);
      const guest = guestOf(page);
      expect(
        await guest.evaluate(() => typeof (window as unknown as Record<string, unknown>).mermaid)
      ).toBe('undefined');
      expect(await guest.locator('#mermaidTarget svg').count()).toBe(0);
      expect(await guest.locator('[role="alert"]').count()).toBe(0);
    } finally {
      await page.close();
    }
  }, 60_000);

  // Whatever a document's first tags look like, the policy holds before its own script runs.
  it('lets no document reach the network from its frame', async (ctx) => {
    if (!browser) return ctx.skip();

    const reached: string[] = [];
    const server = createServer((request, response) => {
      const name = request.url?.slice(1) ?? '';
      if (name && name !== 'favicon.ico') reached.push(name);
      response.setHeader('content-type', 'text/html').end('<!doctype html><body></body>');
    });
    await new Promise<void>((listening) => server.listen(0, '127.0.0.1', listening));
    const address = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
    const ask = (name: string) => `<script>new Image().src='${address}${name}'</script>`;
    const documents: [string, string][] = [
      ['plain', `<!doctype html><html><head>${ask('plain')}</head></html>`],
      ['double', `<!doctype html><html data-x=">"><head>${ask('double')}</head></html>`],
      ['single', `<html title='>'><body>${ask('single')}</body></html>`],
      ['head', `<html><head data-x=">">${ask('head')}</head></html>`],
      ['stray', `<html a"b><head>${ask('stray')}</head><p title="x">`],
      ['custom', `<html-view>${ask('custom')}</html-view>`],
      ['headline', `<html><head-line>${ask('headline')}</head-line></html>`],
      ['space', `\u00a0<!doctype html><html><head>${ask('space')}</head></html>`],
      ['mark', `\uFEFF<!doctype html><html><head>${ask('mark')}</head></html>`],
    ];
    const page = await browser.newPage();
    try {
      await page.goto(address);
      const draw = (sources: string[]) =>
        page.evaluate(
          (all) =>
            Promise.all(
              all.map(
                (source) =>
                  new Promise<void>((done) => {
                    const frame = document.createElement('iframe');
                    frame.setAttribute('sandbox', 'allow-scripts allow-downloads');
                    frame.onload = () => setTimeout(done, 300);
                    frame.srcdoc = source;
                    document.body.append(frame);
                  })
              )
            ).then(() => undefined),
          sources
        );
      // The instrument: each of them asks when no policy is there.
      await draw(documents.map(([, html]) => html));
      expect([...reached].sort()).toEqual(documents.map(([name]) => name).sort());
      reached.length = 0;
      await draw(documents.map(([, html]) => injectArtifactBrowserCsp(html)));
      expect(reached).toEqual([]);
    } finally {
      await page.close();
      server.close();
      server.closeAllConnections();
    }
  }, 60_000);
});
