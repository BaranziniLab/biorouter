// @vitest-environment node
/**
 * The HTML figures, drawn and measured in Chromium.
 *
 * Every template that contains `{{FIGURE}}` is drawn from the example a Rust test renders too
 * (`crates/biorouter-mcp/tests/fixtures/figures/<kind>.json`), at three widths, two text sizes and
 * both modes. A template rewritten later is picked up here by itself. Then the look layer: a figure
 * with no look is the default to the pixel, and a look changes what it says it changes. The rest
 * checks the shared page script: words from Rust, keyboard, zoom, the messages it sends and its one
 * error.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const MCP = resolve(dirname(fileURLToPath(import.meta.url)), '../../../../crates/biorouter-mcp');
const read = (path: string) =>
  readFileSync(resolve(MCP, 'src/autovisualiser', path), 'utf8').trim();
const library = (name: string) => `<script>${read(`templates/assets/${name}`)}</script>`;

/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
const json = (value: unknown) =>
  JSON.stringify(value)
    .replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');
/** What the page's own data is substituted after must not read as a placeholder. */
const unbraced = (text: string) => text.replace(/\{\{/g, '{\\u007b');

const ADAPTERS = JSON.parse(read('figure/look-adapters.json')) as Record<string, unknown>;
/** A kind's adapter entries: its own, and its types' (`chart.bar`, `chart.line` ...). */
const adaptersOf = (kind: string) =>
  Object.fromEntries(
    Object.entries(ADAPTERS).filter(([name]) => name === kind || name.startsWith(kind + '.'))
  );

const CSS = `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(read('figure/figure.css'))}}));`;
const STYLE = `window.__BR_VIZ_STYLE__=${json(JSON.parse(read('figure/figure-style.json')))};`;
const CORE = read('figure/figure-core.mjs').replace('export const figureCore', 'const figureCore');
const PAGE = read('figure/figure.js');
/**
 * The same script Rust puts in place of `{{FIGURE}}` for every figure: the style, the look words,
 * the core, the look layer, the page side and its css, in that order.
 */
const RUNTIME = [
  STYLE,
  `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(read('figure/look-words.json')))};`,
  CORE,
  read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
  PAGE,
  CSS,
].join('\n');
/** The runtime as it was before the look layer, which a figure with no look must still match. */
const BEFORE = [STYLE, CORE, PAGE, CSS].join('\n');

/** What one figure's `{{FIGURE}}` becomes: its words, its kind's adapter entries, its look. */
const figureScript = (kind: string, words: Words, look?: unknown, runtime = RUNTIME) =>
  [
    `window.__BR_VIZ_TEXT__=${unbraced(json(words))};`,
    runtime === RUNTIME && `window.__BR_VIZ_LOOK_ADAPTERS__=${unbraced(json(adaptersOf(kind)))};`,
    runtime === RUNTIME && look !== undefined && `window.__BR_VIZ_LOOK__=${unbraced(json(look))};`,
    runtime,
  ]
    .filter(Boolean)
    .join('\n');

const DIAGRAMS = [
  'class_diagram',
  'er_diagram',
  'flowchart',
  'gantt',
  'mermaid',
  'mindmap',
  'sequence',
  'state_diagram',
];

type Example = { kind: string; template: string; data: unknown; page: unknown };

/** The examples whose template already draws with the shared script. */
const EXAMPLES: Example[] = readdirSync(resolve(MCP, 'tests/fixtures/figures'))
  .map((file) => file.replace(/\.json$/, ''))
  .map((kind) => {
    const { data, page } = JSON.parse(
      readFileSync(resolve(MCP, `tests/fixtures/figures/${kind}.json`), 'utf8')
    );
    const name = DIAGRAMS.includes(kind)
      ? 'mermaid'
      : kind === 'calendar_heatmap'
        ? 'calendar'
        : kind;
    return { kind, data, page: page ?? data, template: read(`templates/${name}_template.html`) };
  })
  .filter(({ template }) => template.includes('{{FIGURE}}'));

/** Only what the template calls: Mermaid alone is 3.5 MB. */
const librariesOf = ({ kind, template }: Example) => {
  if (kind === 'custom') return '';
  const found = [];
  if (/\bd3\./.test(template)) found.push('d3.min.js');
  if (/\bd3\.sankey/.test(template)) found.push('d3.sankey.min.js');
  if (/\bmermaid\./.test(template)) found.push('mermaid.min.js');
  if (!/\bofflineMap\(/.test(template)) return found.map(library).join('');
  return [
    `<style>${read('templates/assets/leaflet.min.css')}</style>`,
    ...found.map(library),
    library('leaflet.min.js'),
    library('leaflet.markercluster.min.js'),
    `<script>const offlineLand = ${read('templates/assets/ne_110m_land.geojson')};\n${read('templates/_map.js')}</script>`,
  ].join('');
};

type Host = {
  mode?: 'light' | 'dark';
  scale?: number;
  place?: 'chat' | 'panel' | 'page';
  family?: string;
  inReport?: boolean;
  /** Quick looks by name, or the person's own look as an object. */
  look?: unknown[];
};
type Words = { title?: string; caption?: string };

/** What the app writes ahead of a figure's own document. */
const hostScript = ({ mode, scale, place, family, inReport, look }: Host) =>
  `<script>${[
    mode && `window.__BR_VIZ_HOST_THEME__='${mode}'`,
    scale && `window.__BR_VIZ_HOST_SCALE__=${scale}`,
    place && `window.__BR_VIZ_HOST_PLACE__='${place}'`,
    family && `window.__BR_VIZ_HOST_FAMILY__='${family}'`,
    inReport && `window.__BR_VIZ_IN_REPORT__=true`,
    look && `window.__BR_VIZ_HOST_LOOK__=${json(look)}`,
  ]
    .filter(Boolean)
    .join(';')}</script>`;

/** Title and caption as Rust gives them: a subtitle starts the caption. */
const wordsOf = (data: unknown): Words => {
  const { title, subtitle, caption } = (data ?? {}) as Words & { subtitle?: string };
  const said = [subtitle && caption && !/[.!?:;,]$/.test(subtitle) ? `${subtitle}.` : subtitle];
  return { title, caption: [...said, caption].filter(Boolean).join(' ') || undefined };
};

const documentOf = (example: Example, host: Host, look?: unknown, runtime = RUNTIME) => {
  const words = wordsOf(example.data);
  return example.template
    .replace('{{ASSETS}}', () => hostScript(host) + librariesOf(example))
    .replace('{{FIGURE}}', () => figureScript(example.kind, words, look, runtime))
    .replace(/\{\{TITLE\}\}/g, () => words.title ?? 'Figure')
    .replace(/\{\{[A-Z]+_(?:DATA|CODE)\}\}/, () => json(example.page));
};

/** A page with its own body script, for the checks of the shared script itself. */
const pageOf = (
  script: string,
  host: Host = {},
  words: Words = {},
  {
    kind = 'custom',
    look,
    runtime = RUNTIME,
  }: { kind?: string; look?: unknown; runtime?: string } = {}
) =>
  `<!doctype html><html><head>${hostScript(host)}<script>${figureScript(kind, words, look, runtime)}</script></head><body><main></main><script>${script}</script></body></html>`;

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      // Drawn on the CPU: the GPU smooths the same edge one of two ways, and this file compares pixels.
      return await chromium.launch({ ...options, args: ['--disable-gpu'] });
    } catch {
      // try the next build
    }
  }
  return null;
};

/** What is wrong with a drawn figure, in words. */
const faults = (page: Page) =>
  page.evaluate(() => {
    const found: string[] = [];
    const note = document.querySelector('.fig-note');
    if (note) found.push(`error note: ${note.textContent}`);
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth) found.push(`scrolls sideways to ${root.scrollWidth}`);

    const outer = (node: Element) => {
      let svg = node.closest('svg');
      while (svg?.parentElement?.closest('svg')) svg = svg.parentElement.closest('svg');
      return svg!.getBoundingClientRect();
    };
    const shown = (node: Element) =>
      !!node.textContent?.trim() && getComputedStyle(node).visibility !== 'hidden';
    for (const text of [...document.querySelectorAll('.fig svg text')].filter(shown)) {
      const [box, svg] = [text.getBoundingClientRect(), outer(text)];
      const out = Math.max(
        svg.left - box.left,
        box.right - svg.right,
        svg.top - box.top,
        box.bottom - svg.bottom
      );
      const size = parseFloat(getComputedStyle(text).fontSize);
      // A line box is taller than the letters in it, by about a fifth of the size at each edge.
      if (out > size * 0.2)
        found.push(`"${text.textContent}" leaves the drawing by ${Math.round(out)}px`);
      if (size < 12) found.push(`"${text.textContent}" is ${size}px`);
    }

    // The axes are the one group of words a reader can also find in the data table.
    for (const group of document.querySelectorAll('.fig-plot > svg > g[aria-hidden]')) {
      const labels = [...group.querySelectorAll('text')].filter(shown);
      const sizes = new Set(labels.map((label) => getComputedStyle(label).fontSize));
      if (sizes.size > 1) found.push(`axis text in ${[...sizes].join(' and ')}`);
      const boxes = labels.map((label) => label.getBoundingClientRect());
      boxes.forEach((a, i) =>
        boxes.slice(i + 1).forEach((b, k) => {
          const across = Math.min(a.right, b.right) - Math.max(a.left, b.left);
          const down = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
          if (across > 1 && down > a.height * 0.35)
            found.push(`"${labels[i].textContent}" meets "${labels[i + k + 1].textContent}"`);
        })
      );
    }

    const body = document.querySelector('.fig-plot, .fig-time, .fig-diagram, #figure');
    if (!body || body.getBoundingClientRect().height < 40) found.push('nothing was drawn');
    return found;
  });

/** Where the frame checks pretend to live. Nothing is ever asked of the network. */
const HOST = 'http://figure.test/';

const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the figure tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
afterAll(async () => {
  await browser?.close();
}, 120_000);

type Show = (html: string) => Promise<unknown>;
/**
 * One page that shows one document after another. They are loaded from an address answered here,
 * not with `setContent`: that keeps the last document's globals, and Chrome 158 crashes when such
 * a page holds a frame.
 */
const stage = async (width = 760): Promise<[Page, Show]> => {
  const page = await browser!.newPage({ viewport: { width, height: 560 } });
  let html = '';
  await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
  return [
    page,
    (next) => {
      html = next;
      return page.goto(HOST);
    },
  ];
};

const settle = (page: Page | Frame) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    for (let i = 0; i < 4; i += 1) await new Promise((next) => requestAnimationFrame(next));
  });

/** Errors a page threw or logged, collected from now on. */
const errorsOf = (page: Page) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  return errors;
};

describe.skipIf(!browser)('HTML figures', () => {
  it('include the two templates that started the new style', () => {
    expect(EXAMPLES.map(({ kind }) => kind)).toEqual(
      expect.arrayContaining(['custom', 'timeline'])
    );
  });

  describe.each(EXAMPLES)('$kind', (example) => {
    it.each([
      ['light', 1],
      ['light', 1.15],
      ['dark', 1],
      ['dark', 1.15],
    ] as const)(
      'fits at every width in %s at scale %s',
      async (mode, scale) => {
        const page = await browser!.newPage({ viewport: { width: 760, height: 900 } });
        try {
          await page.setContent(documentOf(example, { mode, scale, place: 'chat' }));
          for (const width of [760, 360, 1100]) {
            await page.setViewportSize({ width, height: 900 });
            await settle(page);
            expect(await faults(page), `${width}px`).toEqual([]);
          }
          const said = await page.evaluate(() => ({
            title: document.querySelector('h1')?.textContent,
            titles: document.querySelectorAll('h1').length,
            caption: document.querySelector('.fig > p')?.textContent,
            dark: getComputedStyle(document.documentElement).colorScheme,
          }));
          const words = wordsOf(example.data);
          expect(said.title).toBe(words.title);
          expect(said.titles).toBe(words.title ? 1 : 0);
          expect(said.caption).toBe(words.caption);
          expect(said.dark).toBe(mode);
        } finally {
          await page.close();
        }
      },
      120_000
    );
  });
});

type Drawing = { kind: string; payload: unknown; script: string };
/**
 * Drawings as a redrawn template writes them: each names its kind and payload once with `useLook`,
 * gives every mark its payload index `i`, and between them they reach every helper a template draws
 * with (a key, names along an axis, bars, points named beside them, thresholds, line ends, an area).
 */
const DRAWINGS: Record<string, Drawing> = {
  bar: {
    kind: 'chart.bar',
    payload: {
      type: 'bar',
      title: 'Participants by group',
      xAxisLabel: 'Group',
      yAxisLabel: 'Participants (%)',
      labels: ['Healthy', 'Relapsing', 'Progressive'],
      datasets: [
        { label: 'Baseline', data: [12, 30, 18] },
        { label: 'Two years', data: [16, 41, 9] },
      ],
    },
    script: `const V = BioRouterViz, M = V.marks, look = V.useLook('chart.bar', P), sets = P.datasets, color = V.colors(sets.map((d) => d.label));
      V.figure(document.querySelector('main'), { title: P.title, caption: 'Made-up counts.',
        key: sets.map((d, k) => ({ name: d.label, group: d.label, color: color[k], mark: 'bar' })),
        data: { columns: [P.xAxisLabel, ...sets.map((d) => d.label)], rows: P.labels.map((l, j) => [l, ...sets.map((d) => d.data[j])]) },
        draw(svg, s) {
          const a = V.axes(svg, { ...s, x: { names: P.labels }, y: { domain: V.domain(sets.flatMap((d) => d.data), true), title: P.yAxisLabel } });
          const w = Math.min(M.barMax, (a.band * look.gap(M.bar) - M.barGap) / 2), marks = [];
          P.labels.forEach((name, j) => sets.forEach((d, k) => {
            const i = k * P.labels.length + j, st = look.style('bar', i, { color: color[k] }), x0 = a.x(j) - w - M.barGap / 2 + k * (w + M.barGap), y0 = a.y(d.data[j]);
            const el = V.bar(svg, x0, y0, x0 + w, a.plot.bottom - M.areaEdge / 2, color[k], { 'data-s': k, look: st });
            if (el) marks.push({ x: x0 + w / 2, y: y0, box: [x0, y0, x0 + w, a.plot.bottom], el, s: k, value: d.data[j] + '%', name: name + ', ' + d.label.toLowerCase() });
          }));
          return marks;
        } });`,
  },
  line: {
    kind: 'chart.line',
    payload: {
      type: 'line',
      title: 'Weight change by arm',
      xAxisLabel: 'Time (Weeks)',
      yAxisLabel: 'Change (kg)',
      labels: ['0', '4', '8', '12'],
      datasets: [
        { label: 'Placebo', data: [0, -0.4, -0.6, -0.7] },
        { label: '1.0 mg', data: [0, -2, -3.4, -4] },
      ],
    },
    script: `const V = BioRouterViz, look = V.useLook('chart.line', P), x = P.labels.map(Number), sets = P.datasets, color = V.colors(sets.map((d) => d.label));
      V.figure(document.querySelector('main'), { title: P.title, direct: true,
        key: sets.map((d, k) => ({ name: d.label, group: d.label, color: color[k], mark: 'line' })),
        draw(svg, s) {
          const a = V.axes(svg, { ...s, right: V.ends() ? 16 + Math.max(...sets.map((d) => V.measure(d.label, s.size))) : 0, x: { domain: [0, 12], values: x, title: P.xAxisLabel }, y: { domain: [-5, 0], title: P.yAxisLabel } });
          const at = (d) => d.data.map((y, j) => a.x(x[j]) + ' ' + a.y(y)).join('L');
          V.region(svg, 'M' + at(sets[1]) + 'L' + a.x(12) + ' ' + a.y(0) + 'L' + a.x(0) + ' ' + a.y(0) + 'Z', color[1]);
          const marks = [];
          sets.forEach((d, k) => {
            const st = look.style('line', k, { color: color[k], width: V.marks.line });
            if (st.hidden) return;
            V.el(svg, 'path', { 'data-s': k, d: 'M' + at(d), fill: 'none', stroke: V.lineOf(st.color), 'stroke-width': st.width, 'stroke-dasharray': st.dash });
            d.data.forEach((y, j) => marks.push({ x: a.x(x[j]), y: a.y(y), r: 3, s: k, value: y + ' kg', name: d.label + ', week ' + x[j] }));
          });
          V.endLabels(svg, sets.map((d, k) => ({ name: d.label, s: k, i: k, y: a.y(d.data[3]), color: color[k] })), { plot: a.plot, size: s.size });
          return marks;
        } });`,
  },
  volcano: {
    kind: 'volcano',
    payload: {
      title: 'Genes that changed',
      fcThreshold: 1,
      pThreshold: 1.301,
      points: [
        { label: 'TP53', log2fc: -1.4, negLog10P: 2.6 },
        { label: 'MYC', log2fc: 2.2, negLog10P: 8.1 },
        { label: 'GAPDH', log2fc: 0.1, negLog10P: 0.2 },
        { label: 'EGFR', log2fc: 1.6, negLog10P: 3.3 },
        { label: 'TP63', log2fc: -0.4, negLog10P: 0.9 },
        { label: 'BRCA1', log2fc: -2.5, negLog10P: 11.2 },
      ],
    },
    script: `const V = BioRouterViz, look = V.useLook('volcano', P), fc = P.fcThreshold, pt = P.pThreshold;
      const names = ['Up', 'Down', 'Not significant'], hue = look.colors(names, ['up', 'down', 'other']);
      const side = (q) => (q.negLog10P > pt && q.log2fc >= fc ? 0 : q.negLog10P > pt && q.log2fc <= -fc ? 1 : 2);
      V.figure(document.querySelector('main'), { title: P.title, select: 'xy', caption: 'Dashed lines mark a twofold change and P = 0.05.',
        key: names.map((name, k) => ({ name, group: name, color: hue[k] })),
        data: { columns: ['Gene', 'log2 Fold Change', '-log10 P'], rows: P.points.map((q) => [q.label, q.log2fc, q.negLog10P]) },
        draw(svg, s) {
          const a = V.axes(svg, { ...s, x: { domain: [-3, 3], title: 'log2 Fold Change' }, y: { domain: [0, 12], title: '-log10 P' } });
          const rules = [V.rule(svg, a.x(-fc), a.plot.top, a.x(-fc), a.plot.bottom), V.rule(svg, a.x(fc), a.plot.top, a.x(fc), a.plot.bottom), V.rule(svg, a.plot.left, a.y(pt), a.plot.right, a.y(pt))];
          const marks = V.points(svg, P.points.map((q, i) => ({ i, x: a.x(q.log2fc), y: a.y(q.negLog10P), s: side(q), color: hue[side(q)], rank: q.negLog10P, value: q.label, name: q.label })));
          V.nameMarks(svg, marks.filter((m) => m.s < 2).sort((p, q) => q.rank - p.rank), marks, { size: s.size, plot: a.plot, rules });
          return marks;
        } });`,
  },
};
const drawingOf = (name: string, host: Host, look?: unknown, runtime = RUNTIME) => {
  const { kind, payload, script } = DRAWINGS[name];
  return pageOf(`const P = ${json(payload)};\n${script}`, host, {}, { kind, look, runtime });
};

describe.skipIf(!browser)('a figure with no look', () => {
  /** The page's pixels, with no reading shown and nothing focused. */
  const shoot = async (html: string, width: number) => {
    // Taller than any figure here: growing the window for a long page can leave old pixels in the shot.
    const page = await browser!.newPage({ viewport: { width, height: 1600 } });
    const errors = errorsOf(page);
    try {
      await page.setContent(html);
      await settle(page);
      return { png: await page.screenshot({ fullPage: true }), errors };
    } finally {
      await page.close();
    }
  };
  const cases = [
    ...EXAMPLES.map((example) => ({
      name: example.kind,
      draw: (look: unknown, runtime: string, host: Host) =>
        documentOf(example, host, look, runtime),
    })),
    ...Object.keys(DRAWINGS).map((name) => ({
      name,
      draw: (look: unknown, runtime: string, host: Host) => drawingOf(name, host, look, runtime),
    })),
  ];
  it.each(
    cases.flatMap((c) => (['light', 'dark'] as const).map((mode) => [c.name, mode, c] as const))
  )(
    '%s in %s is drawn as it was before the look layer',
    async (_name, mode, { draw }) => {
      const host: Host = { mode, place: 'chat', scale: 1.07, family: 'alma-mater' };
      for (const width of [360, 760]) {
        const before = await shoot(draw(undefined, BEFORE, host), width);
        expect(before.errors).toEqual([]);
        // No look, an empty look and a look that is not one all leave the default.
        for (const look of [undefined, {}, '{"color": "green"']) {
          const after = await shoot(draw(look, RUNTIME, host), width);
          const at = `look ${JSON.stringify(look)} at ${width}px`;
          expect(after.errors, at).toEqual([]);
          expect(after.png.equals(before.png), at).toBe(true);
        }
      }
    },
    120_000
  );
});

describe.skipIf(!browser)('the default look', () => {
  it('is the one that was approved', async () => {
    const [page, show] = await stage();
    try {
      await show(drawingOf('bar', { mode: 'light', place: 'chat' }));
      await settle(page);
      const drawn = await page.evaluate(() => {
        const svg = document.querySelector('.fig-plot > svg')!;
        const of = (node: Element, ...names: string[]) => names.map((n) => node.getAttribute(n));
        const title = getComputedStyle(document.querySelector('h1')!);
        return {
          text: [
            ...new Set([...svg.querySelectorAll('text')].map((t) => t.getAttribute('font-size'))),
          ],
          axes: [...svg.querySelectorAll('g[aria-hidden] line, g[aria-hidden] path')].map((l) =>
            of(l, 'stroke', 'stroke-width').join(' ')
          ),
          bars: [...svg.querySelectorAll('rect')].map((bar) => of(bar, 'fill', 'stroke').join(' ')),
          title: [title.fontSize, title.fontWeight],
          ground: getComputedStyle(document.body).backgroundColor,
        };
      });
      // Two axis lines, four ticks up the side and three names along the bottom, with no grid.
      // The bars are the quiet blue and terracotta, each with an edge of its own hue.
      expect(drawn).toEqual({
        text: ['18'],
        axes: Array(9).fill('#2a2520 1.5'),
        bars: Array(3).fill(['#6592BC #435E77', '#CD8860 #86573A']).flat(),
        title: ['18px', '600'],
        ground: 'rgba(0, 0, 0, 0)',
      });
    } finally {
      await page.close();
    }
  });
});

describe.skipIf(!browser)('a figure with a look', () => {
  let page: Page;
  let show: Show;
  let errors: string[];
  beforeAll(async () => {
    [page, show] = await stage();
    errors = errorsOf(page);
  }, 120_000);
  afterAll(async () => {
    await page?.close();
  }, 120_000);
  const open = async (name: string, look?: unknown, host: Host = {}) => {
    errors.length = 0;
    await show(drawingOf(name, { place: 'chat', ...host }, look));
    await settle(page);
  };
  /** The points as drawn, without the sliver of ground that sets a singled-out mark apart. */
  const dots = () =>
    page.evaluate(() => {
      const ground = document.documentElement.style.getPropertyValue('--fig-ground');
      return [...document.querySelectorAll('.fig-plot > svg circle')]
        .map((node) => ({
          fill: node.getAttribute('fill'),
          r: Number(node.getAttribute('r') ?? 0),
        }))
        .filter(({ fill }) => fill !== ground);
    });

  it('colors and sizes the mark a rule names, and leaves the rest', async () => {
    await open('volcano');
    const plain = await dots();
    await open('volcano', { rules: [{ marks: 'MYC', color: 'navy', size: 'larger' }] });
    const looked = await dots();
    expect(looked).toHaveLength(plain.length);
    expect(new Set(looked.map(({ fill }) => fill)).size).toBeGreaterThan(
      new Set(plain.map(({ fill }) => fill)).size
    );
    expect(Math.max(...looked.map(({ r }) => r))).toBeGreaterThan(
      Math.max(...plain.map(({ r }) => r))
    );
    expect(errors).toEqual([]);
    expect(await faults(page)).toEqual([]);
  });

  it('puts the key under the plot when asked', async () => {
    await open('bar', { legend: 'bottom' });
    expect(await page.locator('.fig-key[data-at="bottom"]').count()).toBe(1);
    expect(
      await page.evaluate(
        () =>
          document.querySelector('.fig-key')!.getBoundingClientRect().top >
          document.querySelector('.fig-plot')!.getBoundingClientRect().bottom - 1
      )
    ).toBe(true);
    expect(errors).toEqual([]);
    expect(await faults(page)).toEqual([]);
  });

  it('makes the text larger and keeps it inside a narrower figure', async () => {
    const size = () =>
      page.evaluate(() =>
        Number(document.querySelector('.fig-plot text')!.getAttribute('font-size'))
      );
    await open('line');
    const plain = await size();
    await open('line', { text: 'x1.5', width: 'half' });
    expect(await size()).toBeGreaterThan(plain);
    expect(errors).toEqual([]);
    expect(await faults(page)).toEqual([]);
  });

  it('says in the figure what a look hides', async () => {
    await open('volcano', { rules: [{ marks: 'GAPDH', hidden: true }] });
    expect(await page.locator('.fig-look-note').textContent()).toBe(
      "1 mark is hidden at the reader's request."
    );
    expect(errors).toEqual([]);
  });

  it("takes a person's quick look only by the style's own names", async () => {
    const fills = async () => (await dots()).map(({ fill }) => fill).join();
    await open('volcano');
    const plain = await fills();
    await open('volcano', undefined, { look: ['other'] });
    expect(await fills()).not.toBe(plain);
    await open('volcano', undefined, { look: ['not a quick look'] });
    expect(await fills()).toBe(plain);
    expect(errors).toEqual([]);
  });
});

describe.skipIf(!browser)('the script every figure shares', () => {
  const PLOT = `const { figure, axes, points, style } = BioRouterViz;
    figure(document.querySelector('main'), { zoom: true, draw(svg, { width, height, size }) {
      const a = axes(svg, { width, height, size, x: { domain: [0, 10], title: 'A' }, y: { domain: [0, 10], title: 'B' } });
      return points(svg, [[2, 3], [5, 5], [8, 9]].map(([x, y]) =>
        ({ x: a.x(x), y: a.y(y), color: style.series[0], text: x + ' ' + y })));
    } });`;

  let page: Page;
  let show: Show;
  beforeAll(async () => {
    [page, show] = await stage();
  }, 120_000);
  afterAll(async () => {
    await page?.close();
  }, 120_000);

  type Message = { type?: string; v?: number; text?: string; payload?: { height?: number } };
  /** Open a document in the frame every figure lives in, and collect what it posts. */
  const open = async (source: string) => {
    await show(`<!doctype html><meta charset="utf-8"><body>
      <iframe name="figure" sandbox="allow-scripts" style="width:700px;height:500px;border:0"></iframe>
      <script>window.got = []; addEventListener('message', (event) => got.push(event.data));
      document.querySelector('iframe').srcdoc = ${json(source)};</script></body>`);
    const frame = page.frame('figure')!;
    await frame.waitForFunction(
      () => 'BioRouterViz' in window && document.readyState !== 'loading'
    );
    await settle(frame);
    await page.waitForTimeout(60);
    const messages = () => page.evaluate(() => (window as unknown as { got: Message[] }).got);
    return { frame, messages };
  };

  it('prints the words from Rust and sizes its text by the app', async () => {
    const { frame, messages } = await open(
      pageOf(PLOT, { scale: 1.15, inReport: true }, { title: 'From Rust', caption: 'Said once' })
    );
    expect(
      await frame.evaluate(() => [
        document.querySelector('h1')!.textContent,
        document.querySelector('.fig > p')!.textContent,
        document.querySelector('text')!.getAttribute('font-size'),
      ])
    ).toEqual(['From Rust', 'Said once', '20.7']);
    const heights = (await messages()).filter(({ type }) => type === 'ui-size-change');
    expect(heights[heights.length - 1]?.payload?.height).toBeGreaterThan(300);
  });

  it('moves between marks and zooms from the keyboard, with the ring on its mark', async () => {
    const { frame } = await open(pageOf(PLOT));
    const ring = () =>
      frame.evaluate(() => {
        const centre = (node: Element) => {
          const box = node.getBoundingClientRect();
          return [box.left + box.width / 2, box.top + box.height / 2];
        };
        const [x, y] = centre(document.querySelector('.fig-ring')!);
        const [cx, cy] = centre(document.querySelectorAll('circle')[1]);
        return {
          x,
          off: Math.hypot(x - cx, y - cy),
          view: document.querySelector<SVGSVGElement>('.fig-plot > svg')!.viewBox.baseVal.width,
          says: document.querySelector('.fig-read')!.textContent,
        };
      });
    await frame.focus('.fig-plot > svg');
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowRight');
    const before = await ring();
    expect(before.says).toBe('5 5');
    expect(before.off).toBeLessThan(1);
    await page.keyboard.press('+');
    const closer = await ring();
    expect(closer.view).toBeLessThan(before.view);
    expect(closer.off).toBeLessThan(1);
    await page.keyboard.press('-');
    expect((await ring()).view).toBeCloseTo(before.view);
    await page.keyboard.press('+');
    await page.keyboard.press('0');
    // Zero draws the whole plot again, with no reading, and the keys stay on it.
    expect(
      await frame.evaluate(() => {
        const svg = document.querySelector<SVGSVGElement>('.fig-plot > svg')!;
        const read = document.querySelector<HTMLElement>('.fig-read')!;
        return [svg.viewBox.baseVal.width, read.hidden, document.activeElement === svg];
      })
    ).toEqual([before.view, true, true]);
  });

  it('says once that it failed, and asks through the message box', async () => {
    const { frame, messages } = await open(
      pageOf(`BioRouterViz.guard(() => { throw new Error('bad row'); });
        BioRouterViz.fail('Again'); BioRouterViz.ask('Why?');`)
    );
    expect(
      await frame.evaluate(() =>
        [...document.querySelectorAll('.fig-note')].map((note) =>
          [...note.children].map((part) => part.textContent)
        )
      )
    ).toEqual([['This figure could not be drawn.', 'bad row']]);
    const got = await messages();
    expect(got.filter(({ type }) => type === 'biorouter-viz-render-error')).toHaveLength(1);
    expect(got).toContainEqual({ type: 'biorouter-artifact-draft', v: 1, text: 'Why?' });
  });

  it('reports its height to an application and a report, never to the chat', async () => {
    const told = async (host: Host) => {
      const { frame, messages } = await open(pageOf(PLOT, host));
      const gutter = await frame.evaluate(() => getComputedStyle(document.body).paddingTop);
      return [(await messages()).some(({ type }) => type === 'ui-size-change'), gutter];
    };
    expect(await told({})).toEqual([true, '0px']);
    expect(await told({ place: 'chat' })).toEqual([false, '8px']);
    expect(await told({ place: 'chat', inReport: true })).toEqual([true, '0px']);
    expect(await told({ place: 'page' })).toEqual([false, '24px']);
  });

  it('makes room for long names and a long axis title on a narrow screen', async () => {
    const names = ['Cytokine signalling in the immune system', 'Glycolysis'];
    names.push('Oxygen dependent proline hydroxylation of HIF alpha', ...names, ...names);
    try {
      await page.setViewportSize({ width: 360, height: 560 });
      await show(
        pageOf(
          `BioRouterViz.figure(document.querySelector('main'), { draw(svg, size) {
            BioRouterViz.axes(svg, { ...size, y: { names: ${json(names)} },
              x: { domain: [0, 8], title: 'Adjusted significance of the enrichment (-log10 P)' } });
          } })`,
          { scale: 1.15 }
        )
      );
      await settle(page);
      expect(await faults(page)).toEqual([]);
    } finally {
      await page.setViewportSize({ width: 760, height: 560 });
    }
  });

  it('is checked by rules that notice a bad drawing', async () => {
    await show(
      pageOf(`BioRouterViz.figure(document.querySelector('main'), { draw(svg) {
        const axis = BioRouterViz.el(svg, 'g', { 'aria-hidden': 'true' });
        BioRouterViz.write(axis, 'Placebo', { x: 10, y: 40, 'font-size': 14 });
        BioRouterViz.write(axis, 'Low dose', { x: 30, y: 40, 'font-size': 14 });
        BioRouterViz.write(axis, 'n = 3', { x: 200, y: 40, 'font-size': 11 });
        BioRouterViz.write(svg, 'Cut off', { x: 700, y: 80, 'font-size': 14 });
        return [];
      } });
      document.querySelector('main').append(
        Object.assign(document.createElement('div'), { style: 'width: 900px; height: 4px' }));`)
    );
    await settle(page);
    const found = (await faults(page)).join('\n');
    expect(found).toContain('"Placebo" meets "Low dose"');
    expect(found).toContain('"Cut off" leaves the drawing');
    expect(found).toContain('"n = 3" is 11px');
    expect(found).toContain('axis text in 14px and 11px');
    expect(found).toContain('scrolls sideways');
  });

  it('gives a custom view every color and the font by name', async () => {
    const { frame } = await open(pageOf(PLOT));
    const missing = await frame.evaluate(() =>
      [
        ...['ground', 'ink', 'muted', 'hairline', 'fill', 'other', 'up', 'down', 'font'],
        ...[1, 2, 3, 4, 5, 6].map((n) => `series-${n}`),
      ].filter((name) => !document.documentElement.style.getPropertyValue(`--fig-${name}`))
    );
    expect(missing).toEqual([]);
  });
});

describe.skipIf(!browser)('a timeline', () => {
  it('wraps long periods and long words on a narrow screen', async () => {
    const [page, show] = await stage();
    try {
      await page.setViewportSize({ width: 360, height: 560 });
      const timeline = EXAMPLES.find(({ kind }) => kind === 'timeline')!;
      const periods = [
        { period: 'Screening and enrolment (weeks 1 to 12)', events: ['First participant'] },
        { period: 'Treatment', events: ['Methylenetetrahydrofolatereductase'.repeat(3)] },
      ];
      await show(documentOf({ ...timeline, page: { periods } }, { place: 'chat' }));
      await settle(page);
      expect(await faults(page)).toEqual([]);
      const line = await page.evaluate(() => {
        const [first, last] = [...document.querySelectorAll('dd')];
        const ends = getComputedStyle(first, '::after');
        return [first.getBoundingClientRect().bottom - parseFloat(ends.bottom), last.offsetTop];
      });
      // The line runs on to the last dot.
      expect(line[0]).toBeGreaterThan(line[1]);
    } finally {
      await page.close();
    }
  }, 120_000);
});

describe.skipIf(!browser)('a custom view', () => {
  const custom = EXAMPLES.find(({ kind }) => kind === 'custom')!;
  let page: Page;
  let show: Show;
  beforeAll(async () => {
    [page, show] = await stage();
  }, 120_000);
  const open = async (parts: Record<string, string>, data: Words = {}, look?: unknown) => {
    await show(documentOf({ ...custom, data, page: parts }, { place: 'chat' }, look));
    await settle(page);
  };
  afterAll(async () => {
    await page?.close();
  }, 120_000);

  it("draws the guide's own example", async () => {
    const example = /^Example `data`: (.*)$/m.exec(read('figure/custom-guide.md'))![1];
    const data = JSON.parse(example);
    await open(data, data);
    expect(await faults(page)).toEqual([]);
    expect(await page.locator('circle').count()).toBe(3);
    expect(await page.locator('h1').allTextContents()).toEqual([data.title]);
  });

  it("follows a look through the guide's own words", async () => {
    // The guide's look paragraph, as a model would write it.
    const script = `const V = BioRouterViz, look = V.useLook('custom'), rows = [['TP53', 1, 0.2], ['MYC', 4, 0.5], ['EGFR', 8, 0.9]];
      look.use('point', rows.map(([name, x, y]) => ({ name, group: 'Genes', v: { x, y } })));
      V.figure(plot, { draw(svg, s) {
        const a = V.axes(svg, { ...s, x: { domain: [0, 10], title: 'Dose (mg)' }, y: { domain: [0, 1], title: 'Response (Fraction)' } });
        return V.points(svg, rows.map(([name, x, y], i) => ({ x: a.x(x), y: a.y(y), color: V.style.series[0], value: y + '', name, i })));
      } });`;
    await open(
      { html: '<div id="plot"></div>', script },
      {},
      {
        rules: [{ marks: 'MYC', color: 'navy', size: 'larger' }],
      }
    );
    expect(await faults(page)).toEqual([]);
    const fills = await page.evaluate(() =>
      [...document.querySelectorAll('.fig-plot circle, .fig-plot path')].map((node) =>
        node.getAttribute('fill')
      )
    );
    expect(new Set(fills.filter(Boolean)).size).toBeGreaterThan(1);
  });

  it('runs its scripts in order, after its styles, and drops what cannot load', async () => {
    await open({
      css: '#box { width: 120px; height: 60px }',
      html: `<div id="box"></div><script src="https://example.com/d3.js"></script>
        <link rel="stylesheet" href="https://example.com/a.css"><iframe src="about:blank"></iframe>
        <script>window.seen = ['markup', box.offsetWidth];</script>`,
      script: `window.seen.push('script'); box.textContent = window.seen.join(' ');`,
    });
    expect(await page.locator('#box').textContent()).toBe('markup 120 script');
    expect(await page.locator('iframe, link, script[src]').count()).toBe(0);
  });

  it('says so when its script fails or draws nothing', async () => {
    await open({ html: '<div></div>', script: `missing.call();` });
    expect(await page.locator('.fig-note').allTextContents()).toEqual([
      'This figure could not be drawn.missing is not defined',
    ]);
    await open({ html: '<div></div>' }, { title: 'Empty' });
    await page.locator('.fig-note').waitFor();
    expect(await page.locator('.fig-note').allTextContents()).toEqual(['Nothing was drawn.']);
  });
});
