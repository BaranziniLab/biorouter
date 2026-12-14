// @vitest-environment node
import { readFileSync } from 'node:fs';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { wrapArtifactForBrowser } from './artifactSecurity';
import { withPreviewSizeReporting } from './previewSize';

const fromTemplates = (name: string) =>
  readFileSync(
    new URL(
      '../../../../crates/biorouter-mcp/src/autovisualiser/templates/' + name,
      import.meta.url
    ),
    'utf8'
  );

const gesture = 'af51'.repeat(8);
const origin = 'http://127.0.0.1:49152/preview';
const content = `<html><head></head><body>
  <p>Only the selected words</p>
  <input type="password" value="private">
  <svg width="140" height="90"><rect width="140" height="90" /></svg>
  <div class="tooltip" style="opacity:0;white-space:pre-line">Test group
Score 12</div>
  <script>
    document.querySelector('rect').onmouseenter = () => document.querySelector('.tooltip').style.opacity=1;
    document.querySelector('rect').onmouseleave = () => document.querySelector('.tooltip').style.opacity=0;
  </script></body></html>`;

function report(panel: string) {
  const index = JSON.stringify({
    title: 'Quarterly',
    sections: [{ panels: [{ title: 'Trend', index: 0, assets: [] }] }],
  });
  // Match tools_dashboard.rs: the embedded panel carries a comment, and the
  // dashboard matches it using a JS-safe string literal in its hydration script.
  const placeholder = '<!--AUTOVIS_ASSETS-->';
  // Keep real pointer targets at known offsets inside the opaque child frame.
  const layout =
    '<style>body,p{margin:0}p{line-height:24px}input{display:block;height:24px;box-sizing:border-box}svg{display:block}</style>';
  const child = panel.replace('</head>', layout + placeholder + '</head>');
  return fromTemplates('dashboard_template.html')
    .replace("'{{ASSET_PLACEHOLDER}}'", JSON.stringify(placeholder).replace('<', '\\u003c'))
    .replace('{{TITLE}}', 'Quarterly')
    .replace('{{COMMON}}', () => fromTemplates('_common.js'))
    .replace('{{ASSET_STORE}}', '')
    .replace(
      '{{PANEL_STORE}}',
      '<script type="text/plain" id="autovis-panel-0">' +
        Buffer.from(child).toString('base64') +
        '</script>'
    )
    .replace('{{DASHBOARD_DATA}}', index);
}

async function preview(browser: Browser, html: string) {
  const body = wrapArtifactForBrowser(withPreviewSizeReporting(html, '', gesture));
  const page = await browser.newPage({ viewport: { width: 900, height: 650 } });
  page.on('pageerror', (error) => {
    process.stderr.write('Preview error: ' + error.message + '\n');
  });
  page.on('console', (message) => {
    if (
      message.type() === 'error' &&
      !message.text().startsWith("Unrecognized Content-Security-Policy directive 'navigate-to'")
    ) {
      process.stderr.write('Preview console: ' + message.text().slice(0, 300) + '\n');
    }
  });
  await page.route('**/*', (route) =>
    route.request().url() === origin
      ? route.fulfill({ contentType: 'text/html; charset=utf-8', body })
      : route.abort()
  );
  await page.goto(origin);
  page.setDefaultTimeout(3500);
  await page.evaluate(() => {
    const frame = document.querySelector('iframe')!;
    window.addEventListener('message', (event) => {
      if (
        event.source !== frame.contentWindow ||
        event.data?.type !== 'biorouter-preview-text-selection'
      )
        return;
      const item = document.createElement('output');
      item.dataset.kind = event.data.menu ? 'menu' : 'selection';
      item.textContent = JSON.stringify(event.data);
      document.body.append(item);
    });
  });
  return page;
}

async function dashboardPanel(page: Page) {
  const report = page.frameLocator('iframe');
  expect(await report.locator('title').first().textContent()).toBe('Quarterly');
  const panel = report.locator('figure.panel iframe');
  try {
    // The template defers srcdoc until the panel intersects the viewport.
    await panel.scrollIntoViewIfNeeded();
    expect(await panel.getAttribute('sandbox')).toBe('allow-scripts');
    await expect.poll(() => panel.getAttribute('srcdoc')).toBeTruthy();
    expect(await report.locator('figure.panel iframe[srcdoc]').count()).toBe(1);
    // Chromium can paint a nested sandbox without exposing that child in
    // Playwright's frame tree. Drive the visible panel from its outer box.
    await report.locator('.panel-skeleton').waitFor({ state: 'detached' });
    expect(await panel.getAttribute('srcdoc')).toContain('<p>Only the selected words</p>');
    const box = await panel.boundingBox();
    if (!box) throw new Error('Dashboard panel is not visible');
    return box;
  } catch (error) {
    const state = await report.locator('body').evaluate(() => ({
      ready: document.readyState,
      titles: document.querySelectorAll('.panel-title').length,
      panels: Array.from(document.querySelectorAll('iframe'), (frame) => frame.srcdoc.length),
      runtime: 'BioRouterViz' in window,
      template: !!document.getElementById('autovis-panel-0'),
    }));
    process.stderr.write('Dashboard hydration failed: ' + JSON.stringify(state) + '\n');
    throw error;
  }
}

async function menus(page: Page) {
  return (await page.locator('output[data-kind="menu"]').allTextContents()).map((item) =>
    JSON.parse(item)
  );
}

describe('HTML preview context actions', () => {
  let browser: Browser | undefined;
  beforeAll(async () => {
    for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
      try {
        browser = await chromium.launch(options);
        return;
      } catch {
        // Try another local browser build.
      }
    }
  });
  afterAll(async () => {
    await browser?.close();
  });

  it('keeps the marker out of a guest-readable document and falls back for an earlier script', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(browser, content);
    try {
      const body = page.frameLocator('iframe').locator('body');
      expect(
        await body.evaluate((element) => element.ownerDocument.documentElement.outerHTML)
      ).not.toContain(gesture);
      const earlier = '<script>document.title="First"</script>' + content;
      expect(withPreviewSizeReporting(earlier, '', gesture)).not.toContain(gesture);
    } finally {
      await page.close();
    }
  });

  for (const kind of ['direct', 'dashboard', 'fallback']) {
    it(`binds an ordinary preview selection to its ${kind} document`, async (ctx) => {
      if (!browser) return ctx.skip();
      const html =
        kind === 'dashboard'
          ? report(content)
          : kind === 'fallback'
            ? '<script>document.title="First"</script>' + content
            : content;
      const page = await preview(browser, html);
      try {
        if (kind === 'dashboard') {
          const panel = await dashboardPanel(page);
          await page.mouse.dblclick(panel.x + 12, panel.y + 12);
        } else {
          await page
            .frameLocator('iframe')
            .locator('p')
            .dblclick({ position: { x: 12, y: 6 } });
        }
        const item = page
          .locator('output[data-kind="selection"]')
          .filter({ hasText: 'Only' })
          .first();
        const selection = JSON.parse((await item.textContent())!);
        expect(selection.text).toBe('Only');
        expect(selection.gesture).toBe(kind === 'fallback' ? undefined : gesture);
        expect(await menus(page)).toEqual([]);
      } finally {
        await page.close();
      }
    });
  }

  it('offers just the selected text for a trusted menu gesture and ignores password fields', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(browser, content);
    try {
      const frame = page.frameLocator('iframe');
      await frame.locator('p').dblclick({ position: { x: 12, y: 6 } });
      await frame.locator('p').dispatchEvent('contextmenu');
      await frame.locator('p').click({ button: 'right', position: { x: 12, y: 6 } });
      await expect
        .poll(() => menus(page))
        .toMatchObject([
          {
            gesture,
            text: 'Only',
            length: 4,
            menu: { x: expect.any(Number), y: expect.any(Number) },
          },
        ]);
      await frame.locator('input').selectText();
      await frame.locator('input').click({ button: 'right' });
      expect(await menus(page)).toHaveLength(1);
    } finally {
      await page.close();
    }
  });

  it('relays a visible SVG tooltip from a generated dashboard under the real sandbox policy', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(browser, report(content));
    try {
      const panel = await dashboardPanel(page);
      const x = panel.x + 140 / 2;
      const y = panel.y + 24 + 24 + 90 / 2;
      await page.mouse.move(x, y);
      await page.mouse.click(x, y, { button: 'right' });
      await expect
        .poll(() => menus(page))
        .toMatchObject([{ gesture, text: 'Test group\nScore 12' }]);
      const { menu } = (await menus(page))[0];
      const outer = await page.locator('iframe').boundingBox();
      expect(Math.abs(menu.x - (x - outer!.x))).toBeLessThan(4);
      expect(Math.abs(menu.y - (y - outer!.y))).toBeLessThan(4);
    } finally {
      await page.close();
    }
  });

  it('reports the visible Chart.js label and value without collecting its other rows', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(
      browser,
      `<html><head><script>${fromTemplates('assets/chart.min.js')}</script></head><body>
      <canvas width="540" height="310"></canvas>
      <script>
        const chart = new Chart(document.querySelector('canvas'),{
          type:'bar',data:{labels:['North','South'],datasets:[{label:'Visits',data:[12,19]}]},
          options:{responsive:false,animation:false}
        });
        const point = chart.getDatasetMeta(0).data[0].getCenterPoint();
        document.querySelector('canvas').dataset.point=JSON.stringify(point);
      </script></body></html>`
    );
    try {
      const chart = page.frameLocator('iframe').locator('canvas[data-point]');
      const position = JSON.parse((await chart.getAttribute('data-point'))!);
      await chart.hover({ position });
      await chart.click({ button: 'right', position });
      await expect.poll(() => menus(page)).toMatchObject([{ gesture, text: 'North\nVisits: 12' }]);
    } finally {
      await page.close();
    }
  });
});
