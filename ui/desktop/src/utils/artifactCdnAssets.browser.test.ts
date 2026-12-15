// @vitest-environment node
/**
 * The end-to-end question no jsdom test can answer: after the desktop rewriter
 * and the artifact CSP, does the Mermaid library actually become available to
 * the figure, and does a diagram appear?
 *
 * Everything here is real except the network: the document is a genuine CDN-mode
 * `render_mermaid` output (also checked by the Rust contract test), the rewriter
 * is the one `main.ts` calls, the CSP is the one `ArtifactViewer` injects, and
 * the library is the vendored copy the offline path inlines. Requests to the
 * CDN are aborted so the run is hermetic — which is also the honest simulation,
 * since the artifact CSP forbids them in production anyway.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type BrowserServer } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { prepareArtifactHtml } from './offlineArtifact';
import { injectArtifactBrowserCsp } from './artifactSecurity';

const here = dirname(fileURLToPath(import.meta.url));
const CDN_FIXTURE = resolve(here, '__fixtures__/autovis-mermaid-cdn.html');

/**
 * Every step of teardown gets this long, and no longer.
 *
 * ⚠ Chosen so the WHOLE hook — disconnect, close, kill, reap — is strictly
 * bounded well under `HOOK_TIMEOUT_MS` (30s). Three steps at 5s is 15s worst
 * case, which leaves the runner's own limit as a backstop rather than as the
 * thing that fires.
 */
const TEARDOWN_STEP_MS = 5_000;

/** Resolve `true` if `work` settled within `ms`, `false` if it ran out of time. */
const settledWithin = async (work: Promise<unknown>, ms: number): Promise<boolean> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const expired = new Promise<false>((resolve) => {
    timer = setTimeout(() => resolve(false), ms);
    // Never hold the loop open on account of the watchdog itself.
    (timer as unknown as { unref?: () => void }).unref?.();
  });
  try {
    // A rejected close is still a settled one: the point here is elapsed time,
    // and a browser that refused to close is handled by the caller's next step.
    return (
      (await Promise.race([
        work.then(
          () => true,
          () => true
        ),
        expired,
      ])) !== false
    );
  } finally {
    if (timer) clearTimeout(timer);
  }
};

/**
 * Launch whichever Chromium build this machine downloaded. Playwright's default
 * is the headless shell, which is a *separate* download from full Chromium, so
 * a tree that only has one of the two must not be reported as "no browser".
 *
 * ⚠ **`launchServer` + `connect`, not `launch`, and the reason is teardown.**
 * A `Browser` from `chromium.launch()` exposes no handle on the Chromium
 * process, so `browser.close()` is the ONLY way to end it — and when that call
 * is slow there is nothing left to do but wait for it. Under load it is slow:
 * with the machine saturated, `close()` blocked past the 30s hook limit while
 * both tests had already passed, so the file failed with ZERO failing tests and
 * `npm run test:run` exited 1 for a reason no test name could explain. A
 * `BrowserServer` hands back `process()`, which makes the last resort a SIGKILL
 * instead of an unbounded await.
 */
const launchChromium = async (): Promise<{ server: BrowserServer; browser: Browser } | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    let server: BrowserServer | null = null;
    try {
      server = await chromium.launchServer(options);
      return { server, browser: await chromium.connect(server.wsEndpoint()) };
    } catch {
      // Launched but could not be connected to: end it here rather than leaking
      // a Chromium for the next option to sit beside.
      if (server) await settledWithin(server.close(), TEARDOWN_STEP_MS);
      // try the next build
    }
  }
  return null;
};

describe('a CDN-mode Mermaid figure in a real browser', () => {
  let browser: Browser | null = null;
  let server: BrowserServer | null = null;

  beforeAll(async () => {
    // Launched ONCE. A second launch would strand the first browser with no
    // handle left to close it by.
    if (browser) return;
    const launched = await launchChromium();
    browser = launched?.browser ?? null;
    server = launched?.server ?? null;
    if (!browser) {
      // Say so out loud: a silently skipped browser test reads as a passing one.
      console.warn(
        'No Playwright Chromium build found — skipping the artifact CSP tests. ' +
          'Run `npx playwright install chromium` to enable them.'
      );
    }
  }, 120_000);

  /**
   * Bounded, and closed exactly once.
   *
   * The handles are nulled BEFORE anything is awaited, so a re-entered hook
   * cannot start a second shutdown of the same browser — and so a later
   * `browser` read cannot hand a test a connection that is being torn down.
   */
  afterAll(async () => {
    const connection = browser;
    const launched = server;
    browser = null;
    server = null;

    if (connection) await settledWithin(connection.close(), TEARDOWN_STEP_MS);
    if (!launched) return;

    if (await settledWithin(launched.close(), TEARDOWN_STEP_MS)) return;

    // Still up. Stop asking.
    launched.process().kill('SIGKILL');
    await settledWithin(launched.close(), TEARDOWN_STEP_MS);
  });

  /** Render a prepared artifact document under the real artifact CSP. */
  const open = async (html: string) => {
    const page = await browser!.newPage();
    // Nothing may reach the network: the artifact CSP blocks it in production,
    // and a test that quietly downloaded 3.5 MB would be measuring the CDN.
    const requests: string[] = [];
    await page.route(/^https?:/, (route) => {
      requests.push(route.request().url());
      return route.abort();
    });
    await page.setContent(injectArtifactBrowserCsp(html), { waitUntil: 'load' });
    expect(requests).toEqual([]);
    return page;
  };

  it('defines window.mermaid and draws the diagram', async (ctx) => {
    // Playwright's browsers are a separate download (`npx playwright install
    // chromium`). Skipping beats a red suite on a machine that has not fetched
    // them; the Rust contract test guards the wiring unconditionally.
    if (!browser) return ctx.skip();
    const prepared = await prepareArtifactHtml(readFileSync(CDN_FIXTURE, 'utf-8'));

    // The browser assertions come first deliberately: what this guards is "the
    // library never becomes available in the renderer", so that is what a
    // regression should report — not a string match on the document.
    const page = await open(prepared);
    try {
      await expect
        .poll(
          () => page.evaluate(() => typeof (window as unknown as Record<string, unknown>).mermaid),
          { timeout: 15_000 }
        )
        .toBe('object');
      await page.waitForSelector('#mermaidTarget svg', { timeout: 15_000 });
      expect(await page.locator('#mermaidTarget svg').count()).toBe(1);
      expect(await page.locator('[role="alert"]').count()).toBe(0);
    } finally {
      await page.close();
    }
    expect(prepared).not.toContain('cdn.jsdelivr.net');
  }, 60_000);

  it('restores a saved Leaflet viewport with bundled land geometry and no tile provider', async (ctx) => {
    if (!browser) return ctx.skip();
    const prepared = await prepareArtifactHtml(
      [
        '<!doctype html><html><head>',
        '<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.css"/>',
        '<script src="https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.js"></script>',
        '</head><body><div id="map" style="height:300px;width:420px"></div><script>',
        'const BioRouterViz = {dark:false}; BioRouterViz.colors = {text:"black",muted:"gray"};',
        'const initialLat=16, initialLng=0, initialZoom=2; let map;',
        "map = L.map('map').setView([initialLat, initialLng], initialZoom);",
        "const osmLayer = L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', { maxZoom:18 });",
        'osmLayer.addTo(map); const baseLayers = {Map:osmLayer}; L.control.layers(baseLayers).addTo(map);',
        'document.body.dataset.zoom = String(map.getZoom());',
        'const marker = L.circleMarker([initialLat,initialLng]).addTo(map);',
        'const point = {popup:"<b>Survey 1</b>"}; marker.bindPopup(point.popup); marker.openPopup();',
        '</script></body></html>',
      ].join('\n')
    );
    const page = await open(prepared);
    try {
      expect(await page.locator('body').getAttribute('data-zoom')).toBe('2');
      expect(await page.locator('.leaflet-control-attribution').textContent()).toContain(
        'Natural Earth'
      );
      expect(await page.locator('.leaflet-coast-pane path').count()).toBeGreaterThan(0);
      expect(await page.locator('img.leaflet-tile').count()).toBe(0);
      expect(await page.locator('.leaflet-popup-content').textContent()).toBe('<b>Survey 1</b>');
      expect(await page.locator('.leaflet-popup-content b').count()).toBe(0);
    } finally {
      await page.close();
    }
  }, 60_000);

  it('blocks an unrecognized remote module under the document policy', async (ctx) => {
    if (!browser) return ctx.skip();
    // Only the historical Biorouter import shape can be upgraded.
    const esmImport = readFileSync(CDN_FIXTURE, 'utf-8').replace(
      /<script src="https:\/\/cdn\.jsdelivr\.net\/npm\/mermaid@11\.17\.2\/dist\/mermaid\.min\.js"[^>]*><\/script>/,
      `<script type="module">import mermaid from 'https://example.invalid/mermaid/+esm';window.mermaid=mermaid;</script>`
    );
    expect(esmImport).toContain("+esm'");

    const prepared = await prepareArtifactHtml(esmImport);
    expect(prepared).toContain('+esm');

    const page = await open(prepared);
    try {
      await page.waitForSelector('[role="alert"]', { timeout: 30_000 });
      expect(await page.locator('#mermaidTarget svg').count()).toBe(0);
    } finally {
      await page.close();
    }
  }, 90_000);
});
