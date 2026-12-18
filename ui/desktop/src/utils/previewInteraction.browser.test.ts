// @vitest-environment node
import { readFileSync } from 'node:fs';
import { chromium, type Browser, type Locator, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { wrapArtifactForBrowser } from './artifactSecurity';
import { withPreviewSizeReporting } from './previewSize';

const MCP = '../../../../crates/biorouter-mcp/';
const read = (path: string) => readFileSync(new URL(MCP + path, import.meta.url), 'utf8');
const figure = (name: string) => read('src/autovisualiser/figure/' + name);
const template = (name: string) => read('src/autovisualiser/templates/' + name);
/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
const json = (value: unknown) => JSON.stringify(value).replace(/</g, '\\u003c');
const base64 = (text: string) => Buffer.from(text).toString('base64');

/** What `{{FIGURE}}` becomes in a figure with no words and no look of its own. */
const RUNTIME = [
  'window.__BR_VIZ_TEXT__={};window.__BR_VIZ_LOOK_ADAPTERS__={};',
  `window.__BR_VIZ_STYLE__=${json(JSON.parse(figure('figure-style.json')))};`,
  `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(figure('look-words.json')))};`,
  figure('figure-core.mjs').replace('export const figureCore', 'const figureCore'),
  figure('look.mjs').replace('export const lookLayer', 'const lookLayer'),
  figure('figure.js'),
  `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(figure('figure.css'))}}));`,
].join('\n');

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

/** The document of one panel: real pointer targets at known offsets, and its height, as a figure's. */
const panelDocument = content
  .replace(
    '</head>',
    '<style>body{margin:0;padding:8px}p{margin:0;line-height:24px}input{display:block;height:24px;box-sizing:border-box}svg{display:block}</style></head>'
  )
  .replace(
    '</body>',
    "<script>parent.postMessage({type:'ui-size-change',payload:{height:250}},'*')</script></body>"
  );
const panelStore = `<script type="text/plain" id="autovis-panel-0">${base64(panelDocument)}</script>`;

/** A report as `tools_dashboard.rs` assembles it. */
const report = template('dashboard_template.html')
  .replace('{{FIGURE}}', () => RUNTIME)
  .replace("'{{ASSET_PLACEHOLDER}}'", () => json('<!--AUTOVIS_ASSETS-->'))
  .replace('{{TITLE}}', 'Quarterly')
  .replace('{{ASSET_STORE}}', '')
  .replace('{{PANEL_STORE}}', () => panelStore)
  .replace('{{DASHBOARD_DATA}}', () =>
    json({
      title: 'Quarterly',
      sections: [{ panels: [{ title: 'Trend', index: 0, assets: [] }] }],
    })
  );

/** A report as chats stored it before every figure drew with one runtime, cut to its panel's lines. */
const storedReport = `<!DOCTYPE html>
<html lang="en">
<head><title>Quarterly</title></head>
<body>
<figure class="panel"><iframe sandbox="allow-scripts" style="width:100%"></iframe></figure>
${panelStore}
<script>
(function () {
  var BioRouterViz = { theme: 'light' };
  var el = document.querySelector('figure.panel iframe');
  function withReportTheme(docHtml) {
    var tag = '<script>window.__BR_VIZ_THEME__=' + JSON.stringify(BioRouterViz.theme) + ';<\\/script>';
    var idx = docHtml.indexOf('<head>');
    return idx === -1 ? tag + docHtml : docHtml.slice(0, idx + 6) + tag + docHtml.slice(idx + 6);
  }
  window.addEventListener('message', function (event) {
    if (event.source === el.contentWindow && event.data.type === 'ui-size-change')
      el.style.height = event.data.payload.height + 'px';
  });
  el.srcdoc = withReportTheme(atob(document.getElementById('autovis-panel-0').textContent));
})();
</script>
</body>
</html>`;
const REPORTS: Record<string, string> = { report, 'stored report': storedReport };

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
  page.setDefaultTimeout(10_000);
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

/** Where a report's panel stands, once its document is in it. */
async function reportPanel(page: Page) {
  const panel = page.frameLocator('iframe').locator('figure iframe');
  // The template builds a panel's document when the panel nears the viewport.
  await panel.scrollIntoViewIfNeeded();
  expect(await panel.getAttribute('sandbox')).toBe('allow-scripts');
  // Chromium can paint a nested sandbox without exposing that child in
  // Playwright's frame tree. Drive the visible panel from its outer box.
  await expect
    .poll(() => panel.evaluate((frame) => frame.style.height), { timeout: 10_000 })
    .toBe('250px');
  return (await panel.boundingBox())!;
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

  const documents = {
    direct: content,
    ...REPORTS,
    fallback: '<script>document.title="First"</script>' + content,
  };
  for (const [kind, html] of Object.entries(documents)) {
    it(`binds an ordinary preview selection to its ${kind} document`, async (ctx) => {
      if (!browser) return ctx.skip();
      const page = await preview(browser, html);
      try {
        if (kind in REPORTS) {
          const panel = await reportPanel(page);
          await page.mouse.dblclick(panel.x + 16, panel.y + 20);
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

  it('picks the word or the link under the pointer with nothing selected, and keeps the system out', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(
      browser,
      '<html><head><style>body{margin:0}p{margin:8px;line-height:24px}</style></head><body>' +
        '<p id="a">Dose rose <b>two</b>fold</p><p id="b"><a href="#x">The register</a></p>' +
        '<p id="own">Their own menu</p><input value="typed"><div style="height:200px"></div>' +
        '<script>window.left = [];' +
        "window.addEventListener('contextmenu', (event) => setTimeout(() => left.push(event.defaultPrevented)));" +
        "own.addEventListener('contextmenu', (event) => event.preventDefault());</script></body></html>"
    );
    try {
      const frame = page.frameLocator('iframe');
      const press = async (selector: string, x: number, y: number) =>
        frame.locator(selector).click({ button: 'right', position: { x, y } });
      const texts = async () => (await menus(page)).map(({ text }) => text);
      await press('#a', 8, 12);
      await expect.poll(texts).toEqual(['Dose']);
      const wide = (await frame.locator('#a b').boundingBox())!;
      await page.mouse.click(wide.x + 6, wide.y + 8, { button: 'right' });
      await expect.poll(texts).toEqual(['Dose', 'twofold']);
      await press('#b', 8, 12);
      await expect.poll(texts).toEqual(['Dose', 'twofold', 'The register']);
      // Empty space, the page's own menu, and a field.
      await press('#a', 400, 12);
      await press('#own', 8, 12);
      await press('input', 8, 8);
      await expect
        .poll(() =>
          frame.locator('body').evaluate(() => (window as unknown as { left: boolean[] }).left)
        )
        .toEqual([true, true, true, true, true, false]);
      expect(await texts()).toHaveLength(3);
      await frame.locator('#b a').focus();
      await page.keyboard.press('Shift+F10');
      await expect.poll(texts).toEqual(['Dose', 'twofold', 'The register', 'The register']);
    } finally {
      await page.close();
    }
  });

  it('takes a cell of one value whole, no symbol alone, and a link whatever is selected', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(
      browser,
      '<html><head><style>body{margin:0}p,td{line-height:24px;padding:0 8px}p{margin:8px 0}</style></head>' +
        '<body><table><tr><td>&lt;0.001</td><td>n.s.</td><td>...</td><td>−0.4 ± 0.1</td>' +
        '<td>fell by half</td></tr></table><p id="dots">...</p>' +
        '<p id="line">Dose rose, as <a href="#x">the register</a> says</p></body></html>'
    );
    try {
      const frame = page.frameLocator('iframe');
      const press = (target: Locator) =>
        target.click({ button: 'right', position: { x: 10, y: 12 } });
      const texts = async () => (await menus(page)).map(({ text }) => text);
      const cells = ['<0.001', 'n.s.', '...', '−0.4 ± 0.1', 'fell by half'];
      for (const text of cells) await press(frame.locator('td', { hasText: text }));
      const read = [...cells.slice(0, 4), 'fell'];
      await expect.poll(texts).toEqual(read);
      await press(frame.locator('#dots'));
      await frame.locator('#line').dblclick({ position: { x: 12, y: 12 } });
      await press(frame.locator('#line a'));
      await expect.poll(texts).toEqual([...read, 'the register']);
    } finally {
      await page.close();
    }
  });

  for (const [kind, html] of Object.entries(REPORTS)) {
    it(`relays a visible SVG tooltip from a ${kind} under the real sandbox policy`, async (ctx) => {
      if (!browser) return ctx.skip();
      const page = await preview(browser, html);
      try {
        const panel = await reportPanel(page);
        const x = panel.x + 8 + 140 / 2;
        const y = panel.y + 8 + 24 + 24 + 90 / 2;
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
  }

  for (const [kind, data, mark, kept, text] of [
    [
      'volcano',
      { points: [{ label: 'TP53', log2fc: 2.4, negLog10P: 2 }] },
      'circle[data-s]',
      '.fig-read b',
      'TP53\nlog2 fold change 2.4, P = 0.01',
    ],
    [
      'chart',
      {
        type: 'line',
        labels: ['Week 0', 'Week 4', 'Week 8'],
        datasets: [
          { label: 'Treated', data: [12, 19, 27] },
          { label: 'Control', data: [11, 12, 14] },
        ],
      },
      'svg',
      'svg',
      'Week 4\nTreated 19\nControl 12',
    ],
    [
      'kaplan_meier',
      {
        groups: ['Treated', 'Control'].map((label, k) => ({
          label,
          points: [
            { time: 0, survival: 1 },
            { time: 10, survival: 0.9 - k * 0.2 },
            { time: 20, survival: 0.8 - k * 0.4 },
          ],
        })),
      },
      'svg',
      'svg',
      'Time 10\nTreated 90%\nControl 70%',
    ],
  ] as const)
    it(`offers what a ${kind} reads out under the pointer, kept or not`, async (ctx) => {
      if (!browser) return ctx.skip();
      const page = await preview(
        browser,
        template(`${kind}_template.html`)
          // As in a live chat, where a kept reading also carries its own action.
          .replace(
            '{{ASSETS}}',
            "<script>window.__BR_VIZ_HOST_PLACE__='chat';window.__BR_VIZ_HOST_ASK__=true</script>"
          )
          .replace('{{FIGURE}}', () => RUNTIME)
          .replace(/\{\{[A-Z_]+_DATA\}\}/, () => json(data))
      );
      try {
        const plot = page.frameLocator('iframe').locator('.fig-plot');
        await plot.locator(mark).first().click({ button: 'right' });
        await plot.locator(mark).first().click({ force: true });
        expect(await plot.locator('.fig-read').innerText()).toMatch(/Ask/);
        await plot.locator(kept).first().click({ button: 'right', force: true });
        await expect.poll(() => menus(page)).toMatchObject([{ text }, { text }]);
      } finally {
        await page.close();
      }
    });

  it('reports the visible Chart.js label and value without collecting its other rows', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await preview(
      browser,
      `<html><head><script>${template('assets/chart.min.js')}</script></head><body>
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
