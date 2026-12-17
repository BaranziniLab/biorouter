// @vitest-environment node
/**
 * A custom view inherits the house style, drawn and measured in Chromium.
 *
 * The page runs the model's own HTML, CSS and script (`custom_template.html`). Its scripts run in a
 * function of their own, so a name such as `top` never meets the window's; and what the view drew is
 * fitted to the house style: its colors, grays, ground, font and smallest text, never its marks or
 * places. A look the person chose wins over all of it.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const MCP = resolve(dirname(fileURLToPath(import.meta.url)), '../../../../crates/biorouter-mcp');
const read = (path: string) =>
  readFileSync(resolve(MCP, 'src/autovisualiser', path), 'utf8').trim();

/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
const json = (value: unknown) =>
  JSON.stringify(value)
    .replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');

const STYLE = JSON.parse(read('figure/figure-style.json'));
const RUNTIME = [
  `window.__BR_VIZ_STYLE__=${json(STYLE)};`,
  `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(read('figure/look-words.json')))};`,
  read('figure/figure-core.mjs').replace('export const figureCore', 'const figureCore'),
  read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
  read('figure/figure.js'),
  `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(read('figure/figure.css'))}}));`,
].join('\n');
const TEMPLATE = read('templates/custom_template.html');
const CUSTOM_FRAME = /const CUSTOM_FRAME: &str = "([^"]*)";/.exec(read('tools_custom.rs'))![1];
const LIBRARY = (name: string) => `<script>${read(`templates/assets/${name}`)}</script>`;

type Parts = { html: string; css?: string; script?: string };
type Host = { mode?: 'light' | 'dark'; look?: unknown; libraries?: string[] };

/** The page Rust writes for one view, with the person's theme and look as the app sets them. */
const documentOf = (parts: Parts, title: string, { mode = 'light', look, libraries = [] }: Host) =>
  TEMPLATE.replace(
    '{{ASSETS}}',
    () =>
      `<script>window.__BR_VIZ_HOST_THEME__='${mode}';window.__BR_VIZ_HOST_PLACE__='chat';${
        look ? `window.__BR_VIZ_HOST_LOOK__=${json([look])};` : ''
      }</script>${libraries.map(LIBRARY).join('')}`
  )
    .replace('{{FIGURE}}', () => `window.__BR_VIZ_TEXT__=${json({ title })};\n${RUNTIME}`)
    .replace(/\{\{TITLE\}\}/g, () => title)
    .replace('{{CUSTOM_FRAME}}', () => CUSTOM_FRAME)
    .replace('{{CUSTOM_DATA}}', () => json(parts));

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch({ ...options, args: ['--disable-gpu'] });
    } catch {
      // try the next build
    }
  }
  return null;
};

const HOST = 'http://figure.test/';
const browser = await launchChromium();
if (!browser) {
  console.warn(
    'No Playwright Chromium build found, so the custom view tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}

/** The house colors the page draws with, in a mode. */
const house = (mode: 'light' | 'dark') => {
  const family = STYLE.families?.parchment?.[mode] ?? {};
  return { series: STYLE.modes[mode].series as string[], ...STYLE.modes[mode], ...family };
};
const rgb = (hex: string) =>
  `rgb(${[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(', ')})`;

describe.skipIf(!browser)('a custom view inherits the house style', () => {
  let page: Page;
  let html = '';
  let errors: string[] = [];
  beforeAll(async () => {
    page = await browser!.newPage({ viewport: { width: 760, height: 560 } });
    await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
    page.on('pageerror', (error) => errors.push(error.message));
  }, 120_000);
  afterAll(async () => {
    await page?.close();
    await browser?.close();
  }, 120_000);

  const open = async (parts: Parts, host: Host = {}, width = 760, title = 'A view') => {
    errors = [];
    html = documentOf(parts, title, host);
    await page.setViewportSize({ width, height: 560 });
    await page.goto(HOST);
    await page.evaluate(async () => {
      await document.fonts.ready;
      for (let i = 0; i < 4; i += 1) await new Promise((next) => requestAnimationFrame(next));
      await new Promise((next) => setTimeout(next, 150));
    });
  };
  const note = () => page.evaluate(() => document.querySelector('.fig-note')?.textContent ?? '');
  const styleOf = (selector: string, property: string) =>
    page.evaluate(
      ([at, name]) =>
        [...document.querySelectorAll(at)].map((node) =>
          getComputedStyle(node).getPropertyValue(name)
        ),
      [selector, property]
    );

  it('runs a script whose names the window already has', async () => {
    await open({
      html:
        '<svg id="own" viewBox="0 0 400 100" width="100%"></svg>' +
        '<script>const top = 10; let parent = { x: 1 }; var name = "lane";</script>',
      script:
        'const top = 20, left = 30, length = 3, self = "me", status = "ok", parent = null;\n' +
        'const svg = document.getElementById("own");\n' +
        'for (let i = 0; i < length; i++) { const r = document.createElementNS("http://www.w3.org/2000/svg", "rect");\n' +
        '  r.setAttribute("x", left + i * 60); r.setAttribute("y", top); r.setAttribute("width", 40); r.setAttribute("height", 40);\n' +
        '  r.setAttribute("fill", "var(--fig-series-1)"); svg.append(r); }\n' +
        'window.drawn = [top, status, self, typeof window.top];',
    });
    expect(errors).toEqual([]);
    expect(await note()).toBe('');
    expect(await page.locator('#own rect').count()).toBe(3);
    // The window keeps its own `top`, so the page's messages to the app still go out.
    expect(await page.evaluate(() => (window as unknown as { drawn: unknown }).drawn)).toEqual([
      20,
      'ok',
      'me',
      'object',
    ]);
  });

  it('lends a top-level name to a handler and to a later script', async () => {
    await open({
      html:
        '<button id="go" onclick="press()">Go</button><p id="out"></p>' +
        '<script>/*br-names:shared,press,count*/const shared = 41; let count = 0; function press() { count += 1; out.textContent = String(count); }</script>',
      script: '/*br-names:later*/const later = shared + 1; out.textContent = String(later);',
    });
    expect(errors).toEqual([]);
    expect(await page.locator('#out').textContent()).toBe('42');
    await page.locator('#go').click();
    await page.locator('#go').click();
    expect(await page.locator('#out').textContent()).toBe('2');
  });

  it('keeps a strict script strict and a script error plain', async () => {
    await open({
      html: '<p id="out"></p>',
      script: '"use strict";\nout.textContent = String((function () { return this; })());',
    });
    expect(await page.locator('#out').textContent()).toBe('undefined');
    await open({ html: '<div id="plot"></div>', script: 'const x = 1;\nmissingCall();' });
    expect(errors.join(' ')).toMatch(/missingCall is not defined/);
  });

  it('maps its own colors to the house series in the order it used them', async () => {
    const light = house('light');
    await open({
      html:
        '<svg id="own" viewBox="0 0 400 140" width="100%">' +
        '<rect class="m" x="0" width="40" height="40" fill="#e41a1c"/>' +
        '<rect class="m" x="50" width="40" height="40" fill="#377eb8"/>' +
        '<rect class="m" x="100" width="40" height="40" fill="#e41a1c"/>' +
        '<rect class="m" x="150" width="40" height="40" style="fill: rgb(77, 175, 74)"/>' +
        '<line x1="0" y1="80" x2="400" y2="80" stroke="#377eb8"/>' +
        '<text id="t" x="0" y="120" fill="#333">Label</text></svg>' +
        '<div id="key"><span class="swatch" style="background:#377eb8;width:12px;height:12px;display:inline-block"></span> B</div>' +
        '<div id="bar"></div>',
      css: '#key { color: #6b7280 }',
      script:
        'const V = BioRouterViz, svg = document.getElementById("own");\n' +
        'V.bar(svg, 300, 40, 340, 0, "#e41a1c");',
    });
    expect(errors).toEqual([]);
    const fills = await styleOf('#own rect.m', 'fill');
    expect(fills).toEqual([
      rgb(light.series[0]),
      rgb(light.series[1]),
      rgb(light.series[0]),
      rgb(light.series[2]),
    ]);
    expect(await styleOf('#own line', 'stroke')).toEqual([rgb(light.series[1])]);
    expect(await styleOf('.swatch', 'background-color')).toEqual([rgb(light.series[1])]);
    expect(await styleOf('#t', 'fill')).toEqual([rgb(light.ink)]);
    expect(await styleOf('#key', 'color')).toEqual([rgb(light.muted)]);
    // A helper the script handed its own red draws with the series color the red became.
    const bar = await page.evaluate(() => {
      const V = (
        window as unknown as {
          BioRouterViz: { body: (c: string) => { fill: string }; style: { series: string[] } };
        }
      ).BioRouterViz;
      const drawn = [...document.querySelectorAll('#own > :not(.m):not(line):not(text)')];
      return {
        drawn: drawn.map((node) => node.getAttribute('fill')),
        body: V.body(V.style.series[0]).fill,
      };
    });
    expect(bar.drawn).toContain(bar.body);
  });

  it('reads a slate as a gray, a tint as its color, and a muted color as a color of its own', async () => {
    const light = house('light');
    await open({
      html:
        '<svg id="own" viewBox="0 0 400 140" width="100%">' +
        '<rect id="pale" x="0" width="40" height="40" fill="#dbeafe"/>' +
        '<rect id="blue" x="50" width="40" height="40" fill="#3b82f6"/>' +
        '<rect id="muted" x="100" width="40" height="40" fill="#5b7a99"/>' +
        '<line id="axis" x1="0" y1="80" x2="400" y2="80" stroke="#64748b"/>' +
        '<text id="tick" x="0" y="120" fill="#475569">Tick</text></svg>' +
        '<p id="note" style="color:#64748b">A quiet note</p>',
    });
    const seen = await page.evaluate(() => {
      const of = (at: string) => getComputedStyle(document.querySelector(at)!);
      return {
        pale: of('#pale').fill,
        blue: of('#blue').fill,
        muted: of('#muted').fill,
        axis: of('#axis').stroke,
        tick: of('#tick').fill,
        note: of('#note').color,
      };
    });
    // The pale blue is the blue's tint: one series color, lighter; the muted steel is a second color.
    expect(seen.blue).toBe(rgb(light.series[0]));
    expect(seen.pale).not.toBe(seen.blue);
    expect(seen.muted).toBe(rgb(light.series[1]));
    // Slate lines and words take the house inks, not a series color.
    expect(light.series.map(rgb)).not.toContain(seen.axis);
    expect(light.series.map(rgb)).not.toContain(seen.tick);
    expect(light.series.map(rgb)).not.toContain(seen.note);
    expect(seen.note).toBe(rgb(light.muted));
  });

  it('hides a line of its own that says the title again, as a script prints one', async () => {
    await open(
      {
        html: '<div id="root"></div>',
        script:
          'const head = root.appendChild(document.createElement("div"));\n' +
          'head.innerHTML = \'<div class="chart-title">Oncoprint: 8 genes across 20 samples</div><div class="chart-sub">Example data</div>\';\n' +
          'root.appendChild(document.createElementNS("http://www.w3.org/2000/svg", "svg"));',
      },
      {},
      760,
      'Oncoprint: 8 genes across 20 samples'
    );
    const shown = await page.evaluate(() => ({
      title: getComputedStyle(document.querySelector('.chart-title')!).display,
      sub: getComputedStyle(document.querySelector('.chart-sub')!).display,
    }));
    expect(shown).toEqual({ title: 'none', sub: 'block' });
  });

  it('hides a heading that says the title in other words, and keeps one that says something new', async () => {
    const heat = Array.from(
      { length: 6 },
      (_, i) =>
        `<rect x="${i * 40}" y="60" width="40" height="40" fill="rgb(${200 - i * 30}, ${80 + i * 10}, 90)"/>`
    ).join('');
    await open(
      {
        html:
          '<svg id="own" viewBox="0 0 620 300" width="100%">' +
          '<text id="head" x="0" y="22" font-size="18" font-weight="650">Clustered expression heatmap</text>' +
          '<text id="sub" x="0" y="44" font-size="12" fill="#6b7280">Plausible example data: z-scored expression</text>' +
          `${heat}</svg>`,
      },
      {},
      760,
      'Clustered heatmap of 15 genes by 12 samples'
    );
    const drawn = await page.evaluate(() => ({
      head: getComputedStyle(document.querySelector('#head')!).display,
      sub: getComputedStyle(document.querySelector('#sub')!).display,
      lifted: document.querySelector('main.fig > h1 + p.fig-sub')?.textContent ?? null,
    }));
    // The drawing's own title is hidden, and the line under it is printed under the page's title.
    expect(drawn).toEqual({
      head: 'none',
      sub: 'none',
      lifted: 'Plausible example data: z-scored expression',
    });

    // An HTML heading that says it again in other words.
    await open(
      {
        html: '<div><h3 id="h">Normal distribution, mean μ = 0</h3><p>Move the slider.</p><svg></svg></div>',
      },
      {},
      760,
      'Normal distribution with adjustable standard deviation'
    );
    expect(await styleOf('#h', 'display')).toEqual(['none']);

    // Something new, and a row of panel names, stay.
    await open(
      {
        html:
          '<div><h3 id="h">Tumor growth in mice by dose and week</h3><svg id="own" viewBox="0 0 600 200" width="100%">' +
          ['Tumor growth A', 'Tumor growth B', 'Tumor growth C']
            .map((t, i) => `<text class="p" x="${i * 200}" y="20" font-weight="700">${t}</text>`)
            .join('') +
          '</svg></div>',
      },
      {},
      760,
      'Tumor growth by treatment'
    );
    expect(
      (await styleOf('#h, #own .p', 'display')).filter((shown) => shown !== 'none')
    ).toHaveLength(4);
    expect(await page.locator('p.fig-sub').count()).toBe(0);
  });

  it("keeps the band of the page's title and subtitle clear of the drawing's own words", async () => {
    // As inset-zoom-s1 drew it: its own title and a long line under it, which ran into the panels' names.
    await open(
      {
        html:
          '<div style="width:100%;max-width:1080px"><svg id="own" viewBox="0 0 1020 360" style="width:100%">' +
          '<text x="510" y="24" text-anchor="middle" font-size="18" font-weight="700">Noisy signal over 1,000 time points for three sensors</text>' +
          '<text id="sub" x="510" y="43" text-anchor="middle" font-size="12" fill="var(--br-text-muted)">Synthetic deterministic example data; first panel includes an inset zoom for time 400–450.</text>' +
          [204, 510, 816]
            .map(
              (x, i) =>
                `<text class="panel" x="${x}" y="45" text-anchor="middle" font-size="14" font-weight="650">Sensor ${i + 1}</text>` +
                `<rect x="${x - 146}" y="58" width="292" height="210" fill="none" stroke="#ccc"/>`
            )
            .join('') +
          '</svg></div>',
      },
      {},
      760,
      'Noisy signal over 1,000 time points for three sensors'
    );
    const boxes = await page.evaluate(() => {
      const box = (node: Element) => node.getBoundingClientRect();
      const meets = (a: DOMRect, b: DOMRect) =>
        a.right > b.left && a.left < b.right && a.bottom > b.top && a.top < b.bottom;
      const band = [
        document.querySelector('main.fig > h1')!,
        document.querySelector('p.fig-sub')!,
      ].map(box);
      const words = [...document.querySelectorAll('#own text')]
        .filter((node) => getComputedStyle(node).display !== 'none')
        .map(box);
      return {
        lifted: document.querySelector('p.fig-sub')?.textContent,
        clear:
          words.every((w) => band.every((b) => !meets(w, b))) &&
          words.every((w, i) => words.every((v, j) => i === j || !meets(w, v))),
      };
    });
    expect(boxes).toEqual({
      lifted:
        'Synthetic deterministic example data; first panel includes an inset zoom for time 400–450.',
      clear: true,
    });
  });

  it('keeps a ramp a ramp in both modes, white words on its dark cells and all', async () => {
    const stops = [
      [237, 244, 251],
      [184, 215, 239],
      [106, 174, 214],
      [43, 108, 158],
    ];
    const at = (t: number) => {
      const p = Math.min(2, Math.floor(t * 3)),
        f = t * 3 - p;
      return `rgb(${[0, 1, 2].map((i) => Math.round(stops[p][i] + (stops[p + 1][i] - stops[p][i]) * f)).join(', ')})`;
    };
    const cells = Array.from({ length: 24 }, (_, i) => i / 23);
    const parts = {
      html:
        '<div id="plate" style="display:grid;grid-template-columns:repeat(12,40px);gap:4px">' +
        cells
          .map(
            (t) =>
              `<div class="well" style="height:40px;border-radius:50%;display:flex;align-items:center;justify-content:center;font-size:11px;background:${at(t)};color:${t > 0.62 ? 'white' : 'var(--fig-ink)'}">${Math.round(18000 + t * 17000)}</div>`
          )
          .join('') +
        '</div><svg id="heat" viewBox="0 0 400 40" width="400">' +
        [1, 2, 3, 4, 5]
          .map((n) => `<rect x="${(n - 1) * 80}" width="80" height="40" fill="var(--heat-${n})"/>`)
          .join('') +
        '</svg>',
    };
    for (const mode of ['light', 'dark'] as const) {
      await open(parts, { mode });
      const ink = rgb(house(mode).ink);
      const seen = await page.evaluate(() => {
        const lum = (c: string) => {
          const [r, g, b] = (c.match(/[\d.]+/g) ?? []).slice(0, 3).map((v) => {
            const s = +v / 255;
            return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
          });
          return 0.2126 * r + 0.7152 * g + 0.0722 * b;
        };
        const contrast = (a: string, b: string) => {
          const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
          return (x + 0.05) / (y + 0.05);
        };
        const wells = [...document.querySelectorAll('.well')].map((node) => getComputedStyle(node));
        return {
          wells: wells.map((s) => s.backgroundColor),
          words: Math.min(...wells.map((s) => contrast(s.color, s.backgroundColor))),
          heat: [...document.querySelectorAll('#heat rect')].map(
            (node) => getComputedStyle(node).fill
          ),
          heatLight: [...document.querySelectorAll('#heat rect')].map((node) =>
            lum(getComputedStyle(node).fill)
          ),
        };
      });
      // The cells keep the colors the view gave them, pale end included, and every number reads on its cell.
      expect(seen.wells).toEqual(cells.map(at));
      expect(seen.words).toBeGreaterThanOrEqual(3);
      // A ramp's steps the view never defined take the house ramp, in order, and never the ink.
      expect(seen.heat).not.toContain(ink);
      expect(new Set(seen.heat).size).toBe(5);
      const light = seen.heatLight;
      expect(
        light.every((l, i) => i === 0 || l < light[i - 1]) ||
          light.every((l, i) => i === 0 || l > light[i - 1])
      ).toBe(true);
    }
  });

  it('keeps the neutral middle of a diverging scale with its scale, and the ground the ground', async () => {
    // Blue through a plain near-white to red, as a z-score heatmap is drawn, on a white ground of its own.
    const blue = [69, 117, 180],
      red = [215, 48, 39],
      mid = [247, 247, 247];
    const mix = (a: number[], t: number) => a.map((v, i) => Math.round(v + (mid[i] - v) * t));
    const fills = [
      ...[0, 0.25, 0.5, 0.75].map((t) => mix(blue, t)),
      mid,
      mid,
      ...[0.75, 0.5, 0.25, 0].map((t) => mix(red, t)),
    ].map((c) => `rgb(${c.join(', ')})`);
    const parts = {
      html:
        '<svg id="heat" viewBox="0 0 400 80" width="400"><rect id="back" width="400" height="80" fill="#ffffff"/>' +
        fills
          .map(
            (fill, i) =>
              `<rect class="cell" x="${i * 40}" y="20" width="40" height="40" fill="${fill}"/>`
          )
          .join('') +
        '</svg>',
    };
    for (const mode of ['light', 'dark'] as const) {
      await open(parts, { mode });
      // Every cell keeps its color in both modes, the plain middle ones too.
      expect(await styleOf('#heat .cell', 'fill')).toEqual(fills);
      if (mode === 'dark')
        expect(await styleOf('#back', 'fill')).not.toEqual(['rgb(255, 255, 255)']);
    }
  });

  it('raises small words only as far as their box holds them, and says what the frame cuts', async () => {
    const heard: string[] = [];
    const wrapper = 'http://figure.test/host';
    await page.route(wrapper, (route) =>
      route.fulfill({
        contentType: 'text/html',
        body: '<body style="margin:0"><iframe id="f" src="/" style="border:0;width:360px;height:520px"></iframe></body>',
      })
    );
    await page.exposeFunction('heardFlaw', (text: string) => heard.push(text));
    html = documentOf(
      {
        html:
          '<div id="plate" style="display:grid;grid-template-columns:28px repeat(12,30px);gap:3px">' +
          '<div></div>' +
          Array.from(
            { length: 12 },
            () =>
              '<div class="well" style="height:34px;display:flex;align-items:center;justify-content:center;font-size:9px;overflow:hidden">18420</div>'
          ).join('') +
          '</div><p id="free" style="font-size:9px">A note with room</p>',
      },
      'Plate',
      {}
    );
    await page.setViewportSize({ width: 360, height: 560 });
    await page.addInitScript(() => {
      addEventListener('message', (event) => {
        const data = event.data as { type?: string; payload?: { message?: string } };
        if (data?.type === 'biorouter-viz-render-error')
          (window as unknown as { heardFlaw: (t: string) => void }).heardFlaw(
            String(data.payload?.message)
          );
      });
    });
    await page.goto(wrapper);
    const frame = page.frame({ url: HOST })!;
    await frame.waitForFunction(() => document.fonts.status === 'loaded');
    await page.waitForTimeout(1900);
    const seen = await frame.evaluate(() => {
      const well = document.querySelector('.well') as HTMLElement;
      return {
        well: parseFloat(getComputedStyle(well).fontSize),
        spills: well.scrollWidth > well.clientWidth + 1,
        free: parseFloat(getComputedStyle(document.querySelector('#free')!).fontSize),
      };
    });
    // The numbers grow only while they stay inside their wells; the free line is raised to 12 px.
    expect(seen.spills).toBe(false);
    expect(seen.well).toBeGreaterThanOrEqual(9);
    expect(seen.well).toBeLessThan(12);
    expect(seen.free).toBe(12);
    // Wells past the frame's right edge are cut, and the chat hears of it.
    expect(heard.join(' ')).toMatch(
      /parts of the view lie past the frame's right edge and are cut/
    );
    await page.unroute(wrapper);
  });

  it('leaves a scale as it is', async () => {
    const ramp = ['#440154', '#3b528b', '#21918c', '#5ec962', '#fde725', '#2c728e', '#472d7b'];
    await open({
      html:
        '<svg id="own" viewBox="0 0 400 100" width="100%"><defs><linearGradient id="g">' +
        ['#fff5eb', '#fdae6b', '#e6550d', '#a63603']
          .map((c, i) => `<stop offset="${i / 3}" stop-color="${c}"/>`)
          .join('') +
        '</linearGradient></defs>' +
        ramp
          .map((c, i) => `<rect class="m" x="${i * 50}" width="40" height="40" fill="${c}"/>`)
          .join('') +
        '<rect y="60" width="400" height="20" fill="url(#g)"/></svg>',
    });
    expect(await styleOf('#own rect.m', 'fill')).toEqual(ramp.map(rgb));
    expect(await styleOf('#own stop', 'stop-color')).toEqual(
      ['#fff5eb', '#fdae6b', '#e6550d', '#a63603'].map(rgb)
    );
  });

  it('takes the house ground and inks in dark mode, never dark on dark', async () => {
    const dark = house('dark');
    const parts = {
      html:
        '<div class="wrap"><svg id="own" viewBox="0 0 400 200" width="100%" style="background:#ffffff;border-radius:10px">' +
        '<rect id="ground" width="100%" height="100%" fill="white"/>' +
        '<rect id="panel" x="20" y="20" width="200" height="120" rx="14" fill="var(--br-surface)" stroke="var(--br-border)"/>' +
        '<text id="ink" x="30" y="60" fill="#111827">Dark words</text>' +
        '<text id="quiet" x="30" y="90" fill="#6b7280">Quiet words</text>' +
        '<text id="named" x="30" y="120" style="fill: var(--br-text)">Named words</text>' +
        '<line id="grid" x1="0" x2="400" y1="160" y2="160" stroke="#e5e7eb"/></svg></div>',
      css: ':root { color: #172033 } .wrap { background: #fff; border-radius: 16px; box-shadow: 0 4px 12px rgba(0,0,0,.2) }',
    };
    await open(parts, { mode: 'dark' });
    expect(errors).toEqual([]);
    const seen = await page.evaluate(() => {
      const of = (at: string) => getComputedStyle(document.querySelector(at)!);
      return {
        svg: [of('#own').backgroundColor, of('#own').borderRadius],
        wrap: [of('.wrap').backgroundColor, of('.wrap').boxShadow],
        ground: of('#ground').fill,
        ink: of('#ink').fill,
        quiet: of('#quiet').fill,
        named: of('#named').fill,
        panel: of('#panel').fill,
        border: of('#panel').stroke,
        grid: of('#grid').stroke,
        title: of('main.fig > h1').color,
      };
    });
    expect(seen.svg).toEqual(['rgba(0, 0, 0, 0)', '0px']);
    expect(seen.wrap).toEqual(['rgba(0, 0, 0, 0)', 'none']);
    expect(seen.ground).toBe('rgba(0, 0, 0, 0)');
    expect(seen.ink).toBe(rgb(dark.ink));
    expect(seen.quiet).toBe(rgb(dark.muted));
    expect(seen.named).toBe(rgb(dark.ink));
    expect(seen.panel).toBe(rgb(dark.ground));
    expect(seen.border).toBe(rgb(dark.hairline));
    expect(seen.grid).toBe(rgb(dark.hairline));
    // The view's own root color does not reach the page's title.
    expect(seen.title).toBe(rgb(dark.ink));
  });

  it('keeps a word at its size where a raise would run it further off the drawing or onto a mark', async () => {
    await open(
      {
        html:
          '<svg id="own" viewBox="0 0 760 200" width="100%">' +
          '<text id="edge" x="640" y="40" font-size="14">Model A (AUC 0.91)</text>' +
          '<text id="key" x="58" y="105" font-size="15">Model B</text>' +
          '<rect x="128" y="88" width="30" height="24" fill="#3b82f6"/>' +
          '<text id="free" x="300" y="160" font-size="13">Room to grow</text></svg>',
      },
      {},
      360
    );
    const size = await page.evaluate(() => {
      const of = (at: string) => parseFloat(getComputedStyle(document.querySelector(at)!).fontSize);
      const key = document.querySelector('#key')!.getBoundingClientRect(),
        mark = document.querySelector('#own rect')!.getBoundingClientRect();
      const full = 12 / (document.querySelector('#own') as SVGSVGElement).getScreenCTM()!.a;
      return {
        edge: of('#edge'),
        key: of('#key'),
        clear: key.right < mark.left,
        full,
        free: of('#free'),
      };
    });
    // Already past the edge at its own size, so it stays there.
    expect(size.edge).toBe(14);
    // Raised only as far as it stays off the mark beside it.
    expect(size.clear).toBe(true);
    expect(size.key).toBeLessThan(size.full);
    // Words of another size have room, so they are raised.
    expect(size.free).toBeGreaterThan(13);
  });

  it('raises small text to 12 px where it has room, in the house font', async () => {
    await open(
      {
        html:
          '<svg id="own" viewBox="0 0 1200 300" width="100%" font-family="Arial">' +
          '<text id="small" x="20" y="100" font-size="10">Exon 1</text>' +
          '<text id="code" x="20" y="200" font-size="10" font-family="ui-monospace, monospace">ACGT</text></svg>' +
          '<p id="tiny" style="font-size: 9px; font-family: Inter, sans-serif">A small note</p>',
      },
      {},
      360
    );
    const seen = await page.evaluate(() => {
      const probe = document.body.appendChild(document.createElement('span'));
      probe.style.fontFamily = 'var(--fig-font)';
      const font = getComputedStyle(probe).fontFamily;
      const onScreen = (at: string) => {
        const node = document.querySelector(at) as SVGTextElement;
        return parseFloat(getComputedStyle(node).fontSize) * node.getScreenCTM()!.a;
      };
      return {
        small: onScreen('#small'),
        tiny: parseFloat(getComputedStyle(document.querySelector('#tiny')!).fontSize),
        font: [
          getComputedStyle(document.querySelector('#small')!).fontFamily === font,
          getComputedStyle(document.querySelector('#tiny')!).fontFamily === font,
        ],
        code: getComputedStyle(document.querySelector('#code')!).fontFamily,
      };
    });
    expect(seen.small).toBeGreaterThanOrEqual(11.7);
    expect(seen.tiny).toBe(12);
    expect(seen.font).toEqual([true, true]);
    expect(seen.code).toBe('ui-monospace, monospace');
  });

  it("lets the person's look win over the house mapping", async () => {
    const parts = {
      html:
        '<svg id="own" viewBox="0 0 400 100" width="100%"><rect class="m" width="40" height="40" fill="#e41a1c"/></svg>' +
        '<p id="tiny" style="font-size: 9px">A small note</p>',
    };
    await open(parts, { look: { palette: ['#AA3377'], text: 'x0.8' } });
    expect(await styleOf('#own rect.m', 'fill')).toEqual(['rgb(170, 51, 119)']);
    // A smaller text the person asked for lowers the floor the page raises to.
    const tiny = parseFloat((await styleOf('#tiny', 'font-size'))[0]);
    expect(tiny).toBeLessThan(12);
    expect(tiny).toBeGreaterThanOrEqual(9.6);
  });

  it('leaves what the kit drew as the kit drew it', async () => {
    const example = [...read('figure/custom-guide.md').matchAll(/^Example of bars: (.*)$/gm)].map(
      ([, data]) => JSON.parse(data)
    )[0];
    await open(example, { mode: 'dark' }, 760, example.title);
    expect(await note()).toBe('');
    const touched = await page.evaluate(
      () =>
        [...document.querySelectorAll('#figure *')].filter((node) =>
          /!important/.test((node as HTMLElement).style?.cssText ?? '')
        ).length
    );
    expect(touched).toBe(0);
  });

  it("maps a chart's dataset colors", async () => {
    await open(
      {
        html: '<canvas id="c" width="400" height="200"></canvas>',
        script:
          'window.chart = new Chart(c, { type: "bar", data: { labels: ["A", "B"], datasets: [' +
          '{ label: "One", data: [1, 2], backgroundColor: "#e41a1c" }, { label: "Two", data: [2, 1], backgroundColor: ["#377eb8", "#377eb8"] }] } });',
      },
      { libraries: ['chart.min.js'] }
    );
    const light = house('light');
    const colors = await page.evaluate(() =>
      (
        window as unknown as { chart: { data: { datasets: { backgroundColor: unknown }[] } } }
      ).chart.data.datasets.map((set) => set.backgroundColor)
    );
    expect(colors).toEqual([light.series[0], [light.series[1], light.series[1]]]);
  });
});
