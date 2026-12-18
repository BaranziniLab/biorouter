// @vitest-environment node
/**
 * The HTML figures, drawn and measured in Chromium.
 *
 * Every template that contains `{{FIGURE}}` is drawn from the example a Rust test renders too
 * (`crates/biorouter-mcp/tests/fixtures/figures`), at three widths, two text sizes and
 * both modes. A template rewritten later is picked up here by itself. Then the look layer: a figure
 * with no look is the default to the pixel, and a look changes what it says it changes. The rest
 * checks the shared page script: words from Rust, keyboard, zoom, the messages it sends and its one
 * error.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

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

type Example = { name: string; kind: string; template: string; data: unknown; page: unknown };

/** The examples whose template already draws with the shared script. */
const EXAMPLES: Example[] = readdirSync(resolve(MCP, 'tests/fixtures/figures'))
  .map((file) => file.replace(/\.json$/, ''))
  .map((name) => {
    // A second example of a kind names it.
    const {
      kind = name,
      data,
      page,
    } = JSON.parse(readFileSync(resolve(MCP, `tests/fixtures/figures/${name}.json`), 'utf8'));
    const file = DIAGRAMS.includes(kind)
      ? 'mermaid'
      : kind === 'calendar_heatmap'
        ? 'calendar'
        : kind;
    const template = read(`templates/${file}_template.html`);
    return { name, kind, data, page: page ?? data, template };
  })
  .filter(({ template }) => template.includes('{{FIGURE}}'));

/** A module's text as a page runs it: the transform `common.rs` applies (`plain_script`). */
const plain = (text: string, name: string) => text.replace(`export const ${name}`, `const ${name}`);
/** The plot kit and its page side, as `Asset::Plot` carries them. */
const PLOT = `<script>${plain(read('figure/plot.mjs'), 'plotKit')}\n${plain(read('figure/plot-page.js'), 'plotPage')}</script>`;

/** Only what the template calls: Mermaid alone is 3.5 MB. */
const librariesOf = ({ kind, template }: Example) => {
  if (kind === 'custom') return '';
  if (kind === 'plot') return PLOT;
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

/** The frame a custom view draws in, as Rust puts it after the view's own styles (`CUSTOM_FRAME`). */
const CUSTOM_FRAME = /const CUSTOM_FRAME: &str = "([^"]*)";/.exec(read('tools_custom.rs'))![1];

const documentOf = (example: Example, host: Host, look?: unknown, runtime = RUNTIME) => {
  const words = wordsOf(example.data);
  return example.template
    .replace('{{ASSETS}}', () => hostScript(host) + librariesOf(example))
    .replace('{{FIGURE}}', () => figureScript(example.kind, words, look, runtime))
    .replace(/\{\{TITLE\}\}/g, () => words.title ?? 'Figure')
    .replace('{{CUSTOM_FRAME}}', () => CUSTOM_FRAME)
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
  `<!doctype html><html><head><meta charset="utf-8">${hostScript(host)}<script>${figureScript(kind, words, look, runtime)}</script></head><body><main></main><script>${script}</script></body></html>`;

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

/** What is wrong with a drawing, in words. */
const drawingFaults = (page: Page) =>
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

/**
 * Printed words that overlap, or that the reader cannot see whole: cut by an edge, scrolled out of
 * sight or shortened. Every word of the figure counts, in SVG and in HTML, by its letters and not
 * by its line box, and turned words by their turned box.
 */
const wordFaults = (page: Page) =>
  page.evaluate(() => {
    type Corner = [number, number];
    type Run = { text: string; node: Element; svg: SVGTextElement | null; box: Corner[] };
    const runs: Run[] = [];
    const pen = document.createElement('canvas').getContext('2d')!;
    const words = document.createTreeWalker(
      document.querySelector('.fig') ?? document.body,
      NodeFilter.SHOW_TEXT
    );
    const around = (left: number, top: number, right: number, bottom: number): Corner[] => [
      [left, top],
      [right, top],
      [right, bottom],
      [left, bottom],
    ];
    while (words.nextNode()) {
      const said = words.currentNode as Text;
      const node = said.parentElement!;
      const text = said.data.trim();
      const seen = { opacityProperty: true, visibilityProperty: true };
      if (!text || !node.checkVisibility(seen)) continue;
      if (node.closest('details, table, script, style, title, desc')) continue;
      const css = getComputedStyle(node);
      pen.font = `${css.fontStyle} ${css.fontWeight} ${css.fontSize} ${css.fontFamily}`;
      const ink = pen.measureText(text);
      const svg = node.closest('text');
      if (svg) {
        let at = 0;
        const all = document.createTreeWalker(svg, NodeFilter.SHOW_TEXT);
        while (all.nextNode() && all.currentNode !== said) at += (all.currentNode as Text).length;
        const matrix = svg.getScreenCTM()!;
        const { x, y } = svg.getStartPositionOfChar(at);
        const end = svg.getEndPositionOfChar(at + said.length - 1).x;
        const [up, down] = [y - ink.actualBoundingBoxAscent, y + ink.actualBoundingBoxDescent];
        const box = around(x, up, end, down).map(([px, py]): Corner => {
          const point = new DOMPoint(px, py).matrixTransform(matrix);
          return [point.x, point.y];
        });
        runs.push({ text, node, svg, box });
        continue;
      }
      const range = document.createRange();
      range.selectNodeContents(said);
      for (const line of range.getClientRects()) {
        if (line.width < 1) continue;
        const k = line.height / (ink.fontBoundingBoxAscent + ink.fontBoundingBoxDescent);
        const base = line.top + ink.fontBoundingBoxAscent * k;
        const [up, down] = [ink.actualBoundingBoxAscent * k, ink.actualBoundingBoxDescent * k];
        const box = around(line.left, base - up, line.right, base + down);
        runs.push({ text, node, svg, box });
      }
    }

    /** How deep two boxes run into each other: a side of one of them keeps them apart, or none. */
    const depth = (a: Corner[], b: Corner[]) => {
      const sides = [a, b].flatMap((box) =>
        [0, 1].map((i) => [box[i + 1][0] - box[i][0], box[i + 1][1] - box[i][1]])
      );
      return Math.min(
        ...sides.map(([dx, dy]) => {
          const long = Math.hypot(dx, dy) || 1;
          const along = (box: Corner[]) => box.map(([x, y]) => (x * dx + y * dy) / long);
          const [p, q] = [along(a), along(b)];
          return (
            Math.min(Math.max(...p), Math.max(...q)) - Math.max(Math.min(...p), Math.min(...q))
          );
        })
      );
    };
    /** A word and its subscript, or the words of one paragraph. */
    const together = (a: Run, b: Run) =>
      a.svg ? a.svg === b.svg && Math.abs(a.box[3][1] - b.box[3][1]) < 8 : a.node === b.node;

    const found: string[] = [];
    runs.forEach((run, i) => {
      for (const other of runs.slice(i + 1))
        if (!together(run, other) && depth(run.box, other.box) > 1)
          found.push(`"${run.text}" overlaps "${other.text}"`);
      if (run.text.endsWith('…')) found.push(`"${run.text}" is shortened`);
      const [xs, ys] = [run.box.map(([x]) => x), run.box.map(([, y]) => y)];
      const past = (edge: { left: number; top: number; right: number; bottom: number }) =>
        Math.max(
          edge.left - Math.min(...xs),
          Math.max(...xs) - edge.right,
          edge.top - Math.min(...ys),
          Math.max(...ys) - edge.bottom
        );
      const { clientWidth, scrollHeight } = document.documentElement;
      let cut = past({ left: 0, top: -scrollY, right: clientWidth, bottom: scrollHeight });
      for (let up = run.svg ?? run.node; up && up !== document.body; up = up.parentElement!) {
        const { overflow, display } = getComputedStyle(up);
        if (overflow === 'visible' || display === 'inline' || up === run.svg) continue;
        cut = Math.max(cut, past(up.getBoundingClientRect()));
      }
      if (cut > 1) found.push(`"${run.text}" is cut by ${Math.round(cut)}px`);
    });
    return found;
  });

/** What is wrong with a drawn figure, in words. */
const faults = async (page: Page) => [...(await drawingFaults(page)), ...(await wordFaults(page))];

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

  it('draw every plot example with the kit Rust puts on its page', () => {
    const plots = EXAMPLES.filter(({ kind }) => kind === 'plot');
    expect(plots.map(({ name }) => name)).toContain('plot');
    for (const example of plots) {
      expect(example.template).toContain('{{PLOT_DATA}}');
      expect(librariesOf(example)).not.toContain('export const');
      expect(documentOf(example, {})).toContain('plotPage(document.getElementById');
    }
  });

  describe.each(EXAMPLES)('$name', (example) => {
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
          // The page keeps `n = 6` on one line with no-break spaces (`rich` in figure.js).
          expect(said.caption?.replace(/\u00a0/g, ' ')).toBe(words.caption);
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
      name: example.name,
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
      // The bars are the quiet blue and terracotta, each with an edge of its own hue. In the answer
      // the words are the size of the prose around them.
      expect(drawn).toEqual({
        text: ['15'],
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
  afterEach(() => page.setViewportSize({ width: 760, height: 560 }));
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

  it('shrinks the ring of a chord so a list of larger names stays inside it', async () => {
    const chord = EXAMPLES.find(({ kind }) => kind === 'chord')!;
    errors.length = 0;
    await page.setViewportSize({ width: 360, height: 900 });
    for (const look of [{ text: 'x1.5' }, { aspect: 1 }]) {
      await show(documentOf(chord, { place: 'chat' }, look));
      await settle(page);
      expect(await faults(page), JSON.stringify(look)).toEqual([]);
    }
    expect(errors).toEqual([]);
  });

  // Live check, 2026-12-15: every part past the sixth was drawn the same gray.
  it.each(['light', 'dark'] as const)(
    'gives each part of a Mermaid pie of eight its own color, in %s',
    async (mode) => {
      const mermaid = EXAMPLES.find(({ kind }) => kind === 'mermaid')!;
      const parts = ['Alpha', 'Beta', 'Gamma', 'Delta', 'Epsilon', 'Zeta', 'Eta', 'Theta'];
      const code = ['pie title Samples', ...parts.map((name, i) => `  "${name}" : ${18 - i}`)].join(
        '\n'
      );
      errors.length = 0;
      await show(documentOf({ ...mermaid, data: { code }, page: code }, { place: 'chat', mode }));
      await page.locator('.fig-plot svg .pieCircle').first().waitFor();
      await settle(page);
      const fills = await page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot svg .pieCircle')].map(
          (slice) => getComputedStyle(slice).fill
        )
      );
      expect(fills).toHaveLength(8);
      expect(new Set(fills).size).toBe(8);
      expect(errors).toEqual([]);
    }
  );

  // A kind that draws its words itself has to read the look for them too.
  it.each(['timeline', 'mindmap', 'mermaid', 'sequence', 'class_diagram', 'donut'])(
    'makes every word of a %s larger, in the font asked for',
    async (kind) => {
      const example = EXAMPLES.find((one) => one.kind === kind)!;
      const words = async (look?: unknown) => {
        errors.length = 0;
        await show(documentOf(example, { place: 'chat' }, look));
        if (DIAGRAMS.includes(kind)) await page.locator('.fig-plot svg').first().waitFor();
        await settle(page);
        return page.evaluate(() => {
          const found: Record<string, { size: number; font: string }> = {};
          for (const node of document.querySelectorAll<HTMLElement | SVGGraphicsElement>(
            'main *:not(style, script)'
          )) {
            const own = [...node.childNodes].some(
              (child) => child.nodeType === Node.TEXT_NODE && child.textContent!.trim()
            );
            if (!own || !node.getBoundingClientRect().width) continue;
            // Mermaid writes its words as HTML inside a drawing that is scaled to fit.
            const within = (node.closest('foreignObject') ?? node) as SVGGraphicsElement;
            const scale = within.getScreenCTM?.()?.a ?? 1;
            const { fontSize, fontFamily } = getComputedStyle(node);
            found[node.textContent!.trim()] = {
              size: parseFloat(fontSize) * scale,
              font: fontFamily,
            };
          }
          return found;
        });
      };
      const plain = await words();
      const looked = await words({ text: 'x1.25', font: 'Georgia' });
      expect(Object.keys(looked).length).toBeGreaterThan(3);
      for (const [word, { size, font }] of Object.entries(looked)) {
        expect(font, word).toMatch(/^"?Georgia/);
        if (plain[word]) expect(size, word).toBeGreaterThan(plain[word].size * 1.1);
      }
      expect(errors).toEqual([]);
      expect(await faults(page)).toEqual([]);
    }
  );

  it('changes the names a rule is for, and no mark', async () => {
    const names = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot > svg text')]
          .filter((node) => /^(TP53|MYC)$/.test(node.textContent!))
          .map((node) => node.getAttribute('fill'))
      );
    await open('volcano');
    const [plain, marks] = [await names(), await dots()];
    await open('volcano', { rules: [{ marks: 'names', color: 'navy' }] });
    expect(await dots()).toEqual(marks);
    expect(await names()).toHaveLength(plain.length);
    expect(new Set([...plain, ...(await names())]).size).toBe(2);
    expect(errors).toEqual([]);
  });

  // Every kind that prints names asks for the style of each one by itself.
  it.each([
    ['area', 'Cardiology'],
    ['bubble', 'K-204'],
    ['chord', 'Astrocytes'],
    ['dendrogram', 'Luminal'],
    ['heatmap', 'IL6 · P2', '−0.1'],
    ['kaplan_meier', 'Anti-PD-1 (n=208)'],
    ['manhattan', 'HLA-DRB1'],
    ['map', 'Boston'],
    ['network', 'PTEN'],
    ['sankey', 'Eligible'],
    ['sunburst', 'Metabolism'],
    ['treemap', 'Atrial fibrillation'],
    ['volcano', 'PTEN'],
  ])(
    'restyles one name of a %s and no other, with room for it',
    async (kind, name, printed = name) => {
      const example = EXAMPLES.find((one) => one.kind === kind)!;
      const drawn = () =>
        page.evaluate(() =>
          [...document.querySelectorAll('.fig-plot svg text')]
            .map((text) => {
              const { fontSize, fill } = getComputedStyle(text);
              return { said: text.textContent!, size: parseFloat(fontSize), fill };
            })
            .filter(({ said }) => said.trim())
        );
      for (const width of [360, 760]) {
        await page.setViewportSize({ width, height: 560 });
        errors.length = 0;
        await show(documentOf(example, { place: 'chat' }));
        await settle(page);
        const before = await drawn();
        const rule = { marks: { mark: 'name', where: { name } }, color: 'red', size: 'larger' };
        await show(documentOf(example, { place: 'chat' }, { rules: [rule] }));
        await settle(page);
        const inks = new Set(before.map(({ fill }) => fill));
        const changed = (await drawn()).filter(({ fill }) => !inks.has(fill));
        // A narrow page may leave a name out, or draw it in lines of its own.
        if (width === 760 || changed.length) {
          expect(changed.length, `${width}px`).toBeGreaterThan(0);
          for (const { said } of changed) expect(printed).toContain(said.replace(/…$/, ''));
        }
        const found = (await drawingFaults(page)).filter((one) => !one.includes('meets'));
        expect(found, `${width}px`).toEqual([]);
        expect(errors).toEqual([]);
      }
    }
  );

  it.each(['light', 'dark'] as const)(
    'keeps a colored name readable on its region, %s',
    async (mode) => {
      const rules = (name: string, color = 'red') => ({
        rules: [{ marks: { mark: 'name', where: { name } }, color, size: 'larger' }],
      });
      for (const [kind, name, color] of [
        ['treemap', 'Obesity'],
        ['treemap', 'Atrial fibrillation'],
        ['sunburst', 'Metabolism'],
        // Exactly the color of its region, where it could not be seen at all.
        ['treemap', 'Obesity', mode === 'dark' ? '#A0674B' : '#DDA98B'],
      ]) {
        await show(documentOf(exampleOf(kind), { place: 'chat', mode }, rules(name, color)));
        await settle(page);
        const [ink, under] = await page.evaluate((word) => {
          const text = [...document.querySelectorAll('.fig-plot > svg text')].find((node) =>
            word.startsWith(node.textContent!)
          )!;
          const { left, right, top, bottom } = text.getBoundingClientRect();
          const region = document
            .elementsFromPoint((left + right) / 2, (top + bottom) / 2)
            .find((node) => node.tagName === 'path' && node.getAttribute('fill') !== 'none')!;
          return [text.getAttribute('fill')!, region.getAttribute('fill')!];
        }, name);
        expect(contrast(ink, under), `${ink} on ${under}`).toBeGreaterThanOrEqual(3);
        expect(ink).not.toMatch(/^#(000000|FFFFFF)$/i);
      }
    }
  );

  const openExample = async (kind: string, look?: unknown) => {
    errors.length = 0;
    await show(documentOf(exampleOf(kind), { place: 'chat' }, look));
    await settle(page);
  };

  it('is as tall as its larger text needs', async () => {
    const tall = () =>
      page.evaluate(() => document.querySelector('.fig-plot svg')!.getBoundingClientRect().height);
    await page.setViewportSize({ width: 360, height: 560 });
    await openExample('chord');
    const plain = await tall();
    await openExample('chord', { text: 'x1.5' });
    expect(await tall()).toBeGreaterThan(plain + 40);
  });

  it('cuts a name of a flow diagram to one line with one ellipsis, and keeps names apart', async () => {
    const names = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot > svg text')].map((text) => {
          const { left, right, top } = text.getBoundingClientRect();
          const size = parseFloat(getComputedStyle(text).fontSize);
          return { said: text.textContent!, left, right, top, size };
        })
      );
    for (const width of [360, 760]) {
      await page.setViewportSize({ width, height: 900 });
      await openExample('sankey', { text: 'x1.5' });
      const printed = await names();
      // One line for each of its nine names, even where none of them fits whole.
      expect(printed, `${width}px`).toHaveLength(9);
      expect(printed.every(({ said }) => /^[^…]+…?$/.test(said))).toBe(true);
      if (width === 360) expect(printed.some(({ said }) => said.endsWith('…'))).toBe(true);
      printed.forEach((a, i) =>
        printed.slice(i + 1).forEach((b) => {
          if (Math.abs(a.top - b.top) > a.size * 0.6) return;
          const gap = Math.max(a.left, b.left) - Math.min(a.right, b.right);
          expect(gap, `${a.said} and ${b.said} at ${width}px`).toBeGreaterThan(a.size * 0.6);
        })
      );
      expect(errors).toEqual([]);
    }
  });

  it('keeps the numbers of a heatmap when its text is larger', async () => {
    const heatmap = EXAMPLES.find(({ kind }) => kind === 'heatmap')!;
    const names = (stem: string) => Array.from({ length: 12 }, (_, i) => `${stem}${i + 1}`);
    const values = names('').map((_, i) =>
      names('').map((_, j) => ((i * 7 + j * 5) % 23) / 10 - 1)
    );
    const payload = { xLabels: names('P'), yLabels: names('Gene '), values };
    const dense = { ...heatmap, data: {}, page: { ...(heatmap.page as object), ...payload } };
    const drawn = async (look?: unknown) => {
      errors.length = 0;
      await show(documentOf(dense, { place: 'chat' }, look));
      await settle(page);
      return page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot svg text')]
          .filter((node) => /^[+−-]?\d\.\d$/.test(node.textContent!))
          .map((node) => Number(node.getAttribute('font-size')))
      );
    };
    const plain = await drawn();
    expect(plain.length).toBeGreaterThanOrEqual(144);
    const looked = await drawn({ text: 'x1.5' });
    expect(looked).toHaveLength(plain.length);
    expect(Math.min(...looked)).toBeGreaterThanOrEqual(Math.min(...plain));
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

type Message = {
  type?: string;
  v?: number;
  text?: string;
  payload?: { height?: number };
  id?: string;
  data?: string;
};
/** Open a document in the frame every figure lives in, and collect what it posts. */
const inFrame = async (page: Page, show: Show, source: string) => {
  await show(`<!doctype html><meta charset="utf-8"><body>
    <iframe name="figure" sandbox="allow-scripts" style="width:700px;height:500px;border:0"></iframe>
    <script>window.got = []; addEventListener('message', (event) => got.push(event.data));
    document.querySelector('iframe').srcdoc = ${json(source)};</script></body>`);
  const frame = page.frame('figure')!;
  await frame.waitForFunction(() => 'BioRouterViz' in window && document.readyState !== 'loading');
  await settle(frame);
  await page.waitForTimeout(60);
  const messages = () => page.evaluate(() => (window as unknown as { got: Message[] }).got);
  return { frame, messages };
};

describe.skipIf(!browser)('the spread of a value and the number at risk', () => {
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
  const open = async (name: string, look?: unknown, caption?: string) => {
    errors.length = 0;
    const example = exampleOf(name);
    const said = caption ? { ...example, data: { ...(example.data as object), caption } } : example;
    await show(documentOf(said, { place: 'chat' }, look));
    await settle(page);
    expect(errors).toEqual([]);
    expect(await faults(page)).toEqual([]);
  };
  const read = () => page.evaluate(() => document.querySelector('.fig-read')!.textContent);
  /** What a paper's figure and a spreadsheet are given. */
  const given = async (name: string, kind: 'svg' | 'copy') => {
    const { messages } = await inFrame(
      page,
      show,
      documentOf(exampleOf(name), { place: 'chat' }) +
        `<script>onload = () => setTimeout(() => dispatchEvent(new MessageEvent('message', { source: parent, data: { type: 'biorouter-figure-do', v: 1, do: '${kind}', id: 'it' } })), 50)</script>`
    );
    const find = async () => (await messages()).find(({ id }) => id === 'it')?.data ?? '';
    await expect.poll(find).not.toBe('');
    return find();
  };

  it('reads a bar out clear of its own error bar and points', async () => {
    await open('chart_error_bars');
    await page.focus('.fig-plot > svg');
    for (let bar = 0; bar < 6; bar++) {
      await page.keyboard.press('ArrowRight');
      await page.waitForTimeout(60);
      const covered = await page.evaluate(() => {
        const own = document.querySelector('[data-read]')!.getBoundingClientRect();
        const label = document.querySelector('.fig-read')!.getBoundingClientRect();
        return [...document.querySelectorAll('[data-error], .fig-plot > svg circle')]
          .map((node) => node.getBoundingClientRect())
          .filter((b) => b.left + b.width / 2 > own.left && b.left + b.width / 2 < own.right)
          .filter(
            (b) =>
              b.left < label.right &&
              b.right > label.left &&
              b.top < label.bottom - 1 &&
              b.bottom > label.top + 1
          ).length;
      });
      expect(covered, `bar ${bar + 1}`).toBe(0);
    }
  });

  it('draws an error bar on every value in ink, with caps under half as wide as the bar', async () => {
    await open('chart_error_bars');
    const drawn = await page.evaluate(() => {
      const width = (node: Element) => node.getBoundingClientRect().width;
      const bars = [...document.querySelectorAll('.fig-plot rect')].map(width);
      const errors = [...document.querySelectorAll('[data-error]')];
      return {
        bars: bars.length,
        points: document.querySelectorAll('.fig-plot > svg circle').length,
        caps: errors.map((node) => width(node) / Math.max(...bars)),
        ink: [...new Set(errors.map((node) => node.getAttribute('stroke')))],
        axis: document.querySelector('g[aria-hidden] line')!.getAttribute('stroke'),
      };
    });
    expect([drawn.bars, drawn.caps.length, drawn.points]).toEqual([6, 6, 30]);
    expect(drawn.ink).toEqual([drawn.axis]);
    for (const cap of drawn.caps) {
      expect(cap).toBeGreaterThan(0.25);
      expect(cap).toBeLessThan(0.5);
    }
    await page.focus('.fig-plot > svg');
    await page.keyboard.press('ArrowRight');
    expect(await read()).toMatch(/14\.2 ± 0\.9/);
    const table = await given('chart_error_bars', 'copy');
    expect(table.split('\n')[0]).toContain('Wild type, SEM');
    expect(table).toContain('11.6, 13.1, 14.4, 15.2, 16.7');
    expect((await given('chart_error_bars', 'svg')).match(/data-error/g)).toHaveLength(6);
  });

  it('names every one of a dozen bars, turned where they do not fit, and keeps the bars upright', async () => {
    const example = exampleOf('chart_error_bars');
    const labels = Array.from({ length: 12 }, (_, i) => 'Group ' + (i + 1));
    const dozen = {
      ...example,
      page: {
        type: 'bar',
        title: 'Twelve groups',
        yAxisLabel: 'Score',
        labels,
        datasets: [{ label: 'Score', data: labels.map((_, i) => 8 + ((i * 7) % 11)) }],
      },
    };
    for (const width of [360, 760, 1180]) {
      await page.setViewportSize({ width, height: 900 });
      await show(documentOf(dozen, { place: 'chat' }));
      await settle(page);
      const drawn = await page.evaluate(() => {
        const ticks = [...document.querySelectorAll('.fig-plot > svg text[data-tick="x"]')];
        const bars = [...document.querySelectorAll('.fig-plot > svg rect')].map((r) =>
          r.getBoundingClientRect()
        );
        const plot = document.querySelector('.fig-plot > svg')!.getBoundingClientRect();
        return {
          names: ticks.map((t) => t.textContent).join(' '),
          turned: ticks.some((t) => /rotate/.test(t.getAttribute('transform') ?? '')),
          inside: ticks.every((t) => {
            const box = t.getBoundingClientRect();
            return (
              box.left >= plot.left - 0.5 &&
              box.right <= plot.right + 0.5 &&
              box.bottom <= plot.bottom + 0.5
            );
          }),
          upright: bars.length > 0 && bars.every((b) => b.height >= b.width || b.width < 40),
        };
      });
      // Wrapped over two lines or turned, every name is there, whole and in order.
      expect(drawn.names, `${width}px`).toBe(labels.join(' '));
      expect(drawn.inside, `${width}px`).toBe(true);
      expect(drawn.upright, `${width}px`).toBe(true);
      if (width === 360) expect(drawn.turned).toBe(true);
    }
    expect(await faults(page)).toEqual([]);
    await page.setViewportSize({ width: 760, height: 560 });
  });

  it('turns the column names of a wide heat map, and says when some are left out', async () => {
    const example = exampleOf('heatmap');
    const columns = Array.from({ length: 30 }, (_, j) => 'Sample ' + (j + 1));
    const rows = ['EPAS1', 'EGLN1', 'VEGFA', 'EPO', 'CA9', 'HIF1A'];
    const wide = {
      ...example,
      data: { title: 'Thirty samples' },
      page: {
        title: 'Thirty samples',
        xLabels: columns,
        yLabels: rows,
        values: rows.map((_, i) =>
          columns.map((_, j) => Number(Math.sin(i * 3 + j * 0.7).toFixed(2)))
        ),
      },
    };
    for (const width of [360, 760]) {
      await page.setViewportSize({ width, height: 900 });
      await show(documentOf(wide, { place: 'chat' }));
      await settle(page);
      const drawn = await page.evaluate(() => {
        const heads = [...document.querySelectorAll('.fig-plot > svg text')].filter((t) =>
          /^Sample \d+$/.test(t.textContent ?? '')
        );
        return {
          names: heads.map((t) => t.textContent),
          turned: heads.every((t) => /rotate/.test(t.getAttribute('transform') ?? '')),
          note: document.querySelector('.fig-left-out')?.textContent ?? '',
        };
      });
      expect(drawn.turned, `${width}px`).toBe(true);
      if (width === 760) {
        expect(drawn.names).toEqual(columns);
        expect(drawn.note).toBe('');
      } else {
        expect(drawn.names).toEqual(columns.filter((_, j) => j % 2 === 0));
        expect(drawn.note).toMatch(/^Every second column name is printed, for room/);
      }
      expect(await faults(page), `${width}px`).toEqual([]);
    }
    await page.setViewportSize({ width: 760, height: 560 });
  });

  it('follows a look, and its caption says nothing of what the look took out', async () => {
    const caption = 'Two weeks of treatment. Error bars show SEM.';
    const said = () => page.locator('.fig-caption').first().textContent();
    const strokes = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot > svg circle')].map((node) =>
          ['fill', 'stroke'].map((name) => node.getAttribute(name)).join()
        )
      );
    await open('chart_error_bars', undefined, caption);
    const plain = await strokes();
    expect(await said()).toBe(caption);
    await open('chart_error_bars', { rules: [{ marks: 'error bars', hidden: true }] }, caption);
    expect(await page.locator('[data-error]').count()).toBe(0);
    expect(await said()).toBe('Two weeks of treatment.');
    // Raw points a look hid keep no room on the value axis: it ends nearer the bars and their errors, so
    // the same tick stands higher.
    const fifteen = () =>
      page.evaluate(() => {
        const ticks = [...document.querySelectorAll('.fig-plot > svg text[text-anchor="end"]')];
        return Number(ticks.find((node) => node.textContent === '15')!.getAttribute('y'));
      });
    await open('chart_error_bars');
    const room = await fifteen();
    await open('chart_error_bars', { rules: [{ marks: 'raw points', hidden: true }] });
    expect(await fifteen()).toBeLessThan(room - 10);
    // A color goes to the outline of an open point, and "filled" closes it.
    await open('chart_error_bars', { rules: [{ marks: 'raw points', color: 'red' }] });
    const red = await strokes();
    expect(red[0].split(',')[0]).toBe(plain[0].split(',')[0]);
    expect(red[0]).not.toBe(plain[0]);
    await open('chart_error_bars', {
      rules: [{ marks: 'raw points', color: 'red', hollow: false }],
    });
    expect((await strokes())[0].split(',')[0]).not.toBe(plain[0].split(',')[0]);
  });

  // Four arms, two of whose ends are close, so their names move apart; each curve stops short of the axis's end.
  const fourArms = () => {
    const example = exampleOf('kaplan_meier_at_risk');
    const arm = (label: string, rate: number) => {
      const points = [{ time: 0, survival: 1 }];
      for (let t = 2, s = 1; t <= 48; t += t < 10 ? 2 : 6) {
        s *= 1 - rate * (t < 10 ? 0.8 : 1);
        points.push({ time: t, survival: Number(s.toFixed(3)) });
      }
      return { label, points };
    };
    const arms = [
      ['Placebo (n=212)', 0.09],
      ['Anti-PD-1 (n=208)', 0.06],
      ['Combo (n=150)', 0.045],
      ['Chemo (n=190)', 0.08],
    ] as const;
    const groups = arms.map(([label, rate]) => arm(label, rate));
    const times = [0, 12, 24, 36, 48];
    const rows = groups.map(({ label }) => ({ label, values: times.map((_, i) => 200 - i * 30) }));
    const page = { ...(example.page as object), groups, at_risk: { times, rows } };
    return { ...example, page };
  };

  it('leads a name moved off its curve from where the curve ends', async () => {
    await show(documentOf(fourArms(), { place: 'chat' }));
    await settle(page);
    const leaders = await page.evaluate(() =>
      [...document.querySelectorAll<SVGPathElement>('.fig-plot > svg path[data-leader]')].map(
        (leader) => {
          const [x, y] = leader.getAttribute('d')!.slice(1).split('L')[0].split(' ').map(Number);
          const own = [
            ...document.querySelectorAll<SVGPathElement>(
              `.fig-plot > svg path[data-s="${leader.dataset.s}"]:not([data-leader])`
            ),
          ].sort((p, q) => q.getTotalLength() - p.getTotalLength())[0];
          const end = own.getPointAtLength(own.getTotalLength());
          return { x, y, end: [end.x, end.y] };
        }
      )
    );
    expect(leaders.length).toBeGreaterThan(0);
    for (const { x, y, end } of leaders) {
      expect(Math.abs(x - (end[0] + 3)), 'from the end across').toBeLessThan(1.5);
      expect(Math.abs(y - end[1]), 'from the end up').toBeLessThan(1.5);
    }
  });

  it('puts each number at risk under its tick, and keeps it in the copy and the picture', async () => {
    await open('kaplan_meier_at_risk');
    // The last text that says it: 12 is a tick and then the last number of the first arm.
    const places = await page.evaluate(
      (rows) => {
        const texts = [...document.querySelectorAll('.fig-plot > svg text')].reverse();
        return rows.map((row) =>
          row.split(' ').map((value) => {
            const box = texts.find((node) => node.textContent === value)!.getBoundingClientRect();
            return box.left + box.width / 2;
          })
        );
      },
      ['24 36 48', '212 130 81 44 12', '208 161 118 74 20']
    );
    const [ticks, ...arms] = places;
    for (const arm of arms)
      ticks.forEach((tick, k) => expect(Math.abs(arm[k + 2] - tick)).toBeLessThan(1));
    expect(await given('kaplan_meier_at_risk', 'copy')).toContain('212');
    const picture = await given('kaplan_meier_at_risk', 'svg');
    for (const word of ['Number at risk', '212', 'Anti-PD-1 (n=208)'])
      expect(picture).toContain(word);
    // A narrow page keeps fewer columns, never smaller words.
    await open('kaplan_meier_at_risk');
    await page.setViewportSize({ width: 360, height: 560 });
    await settle(page);
    expect(await faults(page)).toEqual([]);
    await page.setViewportSize({ width: 760, height: 560 });
    await open('kaplan_meier_at_risk', { rules: [{ marks: 'number at risk', hidden: true }] });
    expect(await page.locator('text=Number at risk').count()).toBe(0);
  });

  it('gives every uneven time at risk its own tick, or names the ones it has no room for', async () => {
    const example = exampleOf('kaplan_meier_at_risk');
    const times = [0, 3, 10, 30, 48];
    const rows = [
      { label: 'Placebo (n=212)', values: [212, 190, 141, 52, 12] },
      { label: 'Anti-PD-1 (n=208)', values: [208, 199, 170, 96, 20] },
    ];
    const uneven = { ...example, page: { ...(example.page as object), at_risk: { times, rows } } };
    const seen = () =>
      page.evaluate(() => ({
        ticks: [...document.querySelectorAll('.fig-plot > svg text[data-tick="x"]')].map(
          (node) => node.textContent
        ),
        note: document.querySelector<HTMLElement>('.fig-left-out:not([hidden])')?.textContent ?? '',
        told: document.querySelector('.fig-plot > svg')!.getAttribute('aria-description') ?? '',
      }));
    for (const width of [360, 760, 1180]) {
      await page.setViewportSize({ width, height: 900 });
      await show(documentOf(uneven, { place: 'chat' }));
      await settle(page);
      const { ticks, note, told } = await seen();
      for (const t of times) {
        const named = new RegExp(`\\b${t}\\b`).test(note);
        expect(ticks.includes(String(t)) !== named, `${width}px, ${t}: ${ticks} / ${note}`).toBe(
          true
        );
      }
      if (note) expect(told).toContain(note);
      if (width === 1180) expect(note, `${width}px`).toBe('');
      if (width === 360) expect(note).toMatch(/^Numbers at risk at 3 months are left out for room/);
    }
    await page.setViewportSize({ width: 760, height: 560 });
  });

  it('prints in the wider side panel every time at risk the chat prints, the numbers stepped down before one is left out', async () => {
    // The live check's figure. In the chat its words are 15 px, in the panel 18 px, so the panel, though wider,
    // had less room for its counts and left 3 months out. Drawn in the app's own type: the fit is a matter of pixels.
    const example = exampleOf('kaplan_meier_at_risk');
    const own = example.page as { groups: { label: string }[] };
    const groups = own.groups
      .slice(0, 2)
      .map((group, k) => ({ ...group, label: ['Control', 'Treated'][k] }));
    const times = [0, 3, 10, 30, 48];
    const rows = [
      { label: 'Control', values: [120, 102, 71, 17, 2] },
      { label: 'Treated', values: [120, 108, 83, 26, 9] },
    ];
    const km = {
      ...example,
      page: { ...own, groups, xAxisLabel: 'Time (months)', at_risk: { times, rows } },
    };
    const [typed, showTyped] = await stage();
    await typed.route(HOST + 'fonts/**', (route) => {
      const file = resolve(
        MCP,
        '../../ui/desktop/public',
        new URL(route.request().url()).pathname.slice(1)
      );
      return route.fulfill({
        body: readFileSync(file),
        contentType: file.endsWith('.css') ? 'text/css' : 'font/woff2',
      });
    });
    const draw = async (place: 'chat' | 'panel', width: number, scale: number, look?: unknown) => {
      await typed.setViewportSize({ width, height: 900 });
      const html = documentOf(km, { place, scale }, look);
      await showTyped(
        html.replace('<head>', `<head><link rel="stylesheet" href="${HOST}fonts/Field.css">`)
      );
      await typed.evaluate(() => document.fonts.load('400 16px "Schibsted Grotesk"'));
      await settle(typed);
      expect(await faults(typed), `${place} ${width}px at ${scale}`).toEqual([]);
      return typed.evaluate(() => {
        const svg = document.querySelector('.fig-plot > svg')!;
        const size = (node: Element | null | undefined) => Number(node?.getAttribute('font-size'));
        const counts = [...svg.querySelectorAll('text[data-s]')].filter((node) =>
          /^\d+$/.test(node.textContent ?? '')
        );
        return {
          ticks: [...svg.querySelectorAll('text[data-tick="x"]')].map((node) => node.textContent),
          tick: size(svg.querySelector('text[data-tick="x"]')),
          counts: [...new Set(counts.map(size))],
          note:
            document.querySelector<HTMLElement>('.fig-left-out:not([hidden])')?.textContent ?? '',
        };
      });
    };
    try {
      // The chat column at 760 px and the panel at about 870 px, as in the live check (Standard text is 1.07),
      // and the panel at both sides of its own step from 18 to 20 px.
      for (const scale of [1, 1.07, 1.15]) {
        const chat = await draw('chat', 776, scale);
        for (const width of [886, 960]) {
          const panel = await draw('panel', width, scale);
          const at = `${width}px at ${scale}`;
          expect(panel.ticks, at).toEqual(expect.arrayContaining(chat.ticks));
          expect(panel.ticks, at).toEqual(times.map(String));
          expect(panel.note, at).toBe('');
          // Stepped down through the style's own sizes, never below its smallest, while the axis keeps its size.
          expect(panel.counts, at).toHaveLength(1);
          expect(panel.counts[0], at).toBeGreaterThanOrEqual(Math.round(15 * scale * 100) / 100);
          expect(panel.counts[0], at).toBeLessThanOrEqual(panel.tick);
        }
      }
      const live = await draw('panel', 886, 1.07);
      expect(live.counts, 'the chat size').toEqual([16.05]);
      expect(live.tick).toBe(19.26);
      // Where the plot's own size fits, it keeps it.
      expect((await draw('panel', 1180, 1.07)).counts).toEqual([21.4]);
      // Too close even at the smallest size: the time is left out and named, and the numbers keep their size,
      // since a smaller size would save nothing.
      const tight = await draw('panel', 700, 1.07);
      expect(tight.ticks).toEqual(['0', '10', '30', '48']);
      expect(tight.note).toMatch(/^Numbers at risk at 3 months are left out for room/);
      expect(tight.counts).toEqual([tight.tick]);
      // A size asked for in words is kept, and then 3 months is left out and said.
      const asked = await draw('panel', 886, 1.07, {
        rules: [{ marks: 'number at risk', size: 19 }],
      });
      expect(asked.counts).toEqual([19]);
      expect(asked.note).toMatch(/^Numbers at risk at 3 months are left out for room/);
    } finally {
      await typed.close();
    }
  });

  it('keeps the time axis going where the curves run past the last count', async () => {
    const example = exampleOf('kaplan_meier_at_risk');
    const rows = [
      { label: 'Placebo (n=212)', values: [212, 130, 81, 44] },
      { label: 'Anti-PD-1 (n=208)', values: [208, 161, 118, 74] },
    ];
    const short = {
      ...example,
      page: { ...(example.page as object), at_risk: { times: [0, 12, 24, 36], rows } },
    };
    await show(documentOf(short, { place: 'chat' }));
    await settle(page);
    const ticks = await page.evaluate(() =>
      [...document.querySelectorAll('.fig-plot > svg text[data-tick="x"]')].map(
        (node) => node.textContent
      )
    );
    expect(ticks).toEqual(['0', '12', '24', '36', '48']);
  });

  /** The words of the plot, the names in the key, and the words that start right of the plot. */
  const words = () =>
    page.evaluate(() => {
      const svg = document.querySelector('.fig-plot > svg')!;
      const frame = svg.querySelector('g[aria-hidden] > path')!.getAttribute('d')!;
      const right = Number(frame.split('H').pop());
      const texts = [...svg.querySelectorAll('text')];
      return {
        plot: texts.map((node) => node.textContent),
        key: [...document.querySelectorAll('.fig-key button')].map((node) => node.textContent),
        beside: texts
          .filter(
            (node) =>
              !node.getAttribute('text-anchor') && Number(node.getAttribute('x')) > right + 4
          )
          .map((node) => node.textContent),
      };
    });

  it('keeps a survival curve on its own scale when a log axis is asked', async () => {
    await open('kaplan_meier');
    const plain = await page.locator('.fig-plot > svg').innerHTML();
    for (const look of [{ y: { log: true } }, { x: { log: true } }]) {
      await open('kaplan_meier', look);
      expect(await page.locator('.fig-plot > svg').innerHTML(), JSON.stringify(look)).toBe(plain);
    }
  });

  it('names its lines in the key when the x axis runs backwards', async () => {
    const growth = {
      ...exampleOf('chart'),
      page: {
        type: 'line',
        labels: ['W1', 'W2', 'W3', 'W4', 'W5', 'W6', 'W7', 'W8'],
        xAxisLabel: 'Week',
        yAxisLabel: 'Cells',
        datasets: [
          { label: 'WT', data: [1, 2, 4, 8, 16, 30, 55, 90] },
          { label: 'KO', data: [1, 2, 3, 5, 8, 12, 18, 26] },
        ],
      },
    };
    const arms = exampleOf('kaplan_meier_at_risk');
    for (const example of [growth, arms, exampleOf('area')]) {
      await show(documentOf(example, { place: 'chat' }));
      await settle(page);
      const plain = await words();
      expect(plain.beside.length, example.name).toBeGreaterThan(1);
      await show(documentOf(example, { place: 'chat' }, { x: { reverse: true } }));
      await settle(page);
      expect(errors).toEqual([]);
      expect(await faults(page), example.name).toEqual([]);
      const backwards = await words();
      // The names at the line ends are in the key now, and every other word of the plot is still there.
      expect(backwards.beside, example.name).toEqual([]);
      expect([...backwards.key].sort(), example.name).toEqual([...plain.beside].sort());
      for (const word of plain.plot.filter((w) => !plain.beside.includes(w)))
        expect(backwards.plot, example.name).toContain(word);
    }
    // Asked for no key, the lines keep no names at all.
    await show(documentOf(arms, { place: 'chat' }, { x: { reverse: true }, legend: 'none' }));
    await settle(page);
    expect((await words()).key).toEqual([]);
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

  const open = (source: string) => inFrame(page, show, source);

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

  it('says which quick looks would change it', async () => {
    for (const [kind, looks] of [
      ['volcano', ['larger', 'fewer', 'other']],
      ['chart', ['larger', 'other']],
      ['heatmap', ['larger']],
      ['forest', ['larger', 'other']],
      ['flowchart', ['larger']],
    ] as const) {
      const { messages } = await open(documentOf(exampleOf(kind), { place: 'chat' }));
      const states = (await messages()).filter(({ type }) => type === 'biorouter-figure-state');
      expect(states[states.length - 1], kind).toMatchObject({ v: 1, looks });
    }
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
        BioRouterViz.write(svg, 'Nonsense', { x: 300, y: 120, 'font-size': 14 });
        BioRouterViz.write(svg, 'Missense', { x: 330, y: 126, 'font-size': 14, transform: 'rotate(-30 330 126)' });
        BioRouterViz.write(svg, 'A name that was too l…', { x: 300, y: 200, 'font-size': 14 });
        return [];
      } });
      document.querySelector('main').append(
        Object.assign(document.createElement('div'), { style: 'width: 900px; height: 4px' }),
        Object.assign(document.createElement('div'), { textContent: 'Scrolledaway', style: 'width: 40px; overflow: auto' }));`)
    );
    await settle(page);
    // figure() moves a word drawn past the edge back inside, so the cut word is written once the
    // page has painted: the rules must still see a word that runs out of the drawing.
    await page.evaluate(() => {
      type Viz = { write: (on: Element, text: string, at: Record<string, number>) => Element };
      const viz = (window as unknown as { BioRouterViz: Viz }).BioRouterViz;
      viz.write(document.querySelector('main svg')!, 'Cut off', { x: 700, y: 80, 'font-size': 14 });
    });
    await settle(page);
    const found = (await faults(page)).join('\n');
    expect(found).toContain('"Placebo" meets "Low dose"');
    expect(found).toContain('"Cut off" leaves the drawing');
    expect(found).toContain('"n = 3" is 11px');
    expect(found).toContain('axis text in 14px and 11px');
    expect(found).toContain('scrolls sideways');
    expect(found).toContain('"Placebo" overlaps "Low dose"');
    expect(found).toContain('"Nonsense" overlaps "Missense"');
    expect(found).toMatch(/"Cut off" is cut by/);
    expect(found).toMatch(/"Scrolledaway" is cut by/);
    expect(found).toContain('"A name that was too l…" is shortened');
    // Only what is wrong: nothing is said of a name that stands clear.
    expect(found).not.toMatch(/"n = 3" (?:overlaps|is cut|is shortened)/);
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

/** How far two hex colors stand apart, as WCAG counts it. */
const contrast = (one: string, other: string) => {
  const light = (hex: string) => {
    const [r, g, b] = [1, 3, 5]
      .map((at) => parseInt(hex.slice(at, at + 2), 16) / 255)
      .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [dim, bright] = [light(one), light(other)].sort((a, b) => a - b);
  return (bright + 0.05) / (dim + 0.05);
};
const exampleOf = (name: string) => EXAMPLES.find((example) => example.name === name)!;
const PLACES = (['light', 'dark'] as const).flatMap((mode) =>
  (['parchment', 'alma-mater'] as const).flatMap((family) =>
    (['chat', 'panel'] as const).map((place) => ({ mode, family, place }))
  )
);

describe.skipIf(!browser)('names and edges a reader can make out', () => {
  let page: Page;
  let show: Show;
  beforeAll(async () => {
    [page, show] = await stage();
  }, 120_000);
  afterAll(async () => {
    await page?.close();
  }, 120_000);
  const draw = async (html: string, width = 760) => {
    await page.setViewportSize({ width, height: 900 });
    await show(html);
    await settle(page);
  };

  it('draws every line of a name that wraps beside its point', async () => {
    await draw(
      pageOf(`const V = BioRouterViz;
        V.figure(document.querySelector('main'), { draw(svg, s) {
          const a = V.axes(svg, { ...s, x: { domain: [0, 10], title: 'Dose (mg)' }, y: { domain: [0, 10], title: 'Response' } });
          const marks = V.points(svg, [{ x: a.x(4), y: a.y(5), name: 'Oxygen dependent proline hydroxylation', color: V.style.series[0] }]);
          V.nameMarks(svg, marks, marks, { size: s.size, plot: a.plot, width: 160 });
          return marks;
        } });`)
    );
    const name = await page.evaluate(() => {
      const text = [...document.querySelectorAll('.fig-plot text')].find((t) =>
        t.textContent!.startsWith('Oxygen')
      )!;
      const lines = [...text.querySelectorAll('tspan')].map((t) => t.getBoundingClientRect());
      return {
        said: text.textContent,
        inside: document.querySelectorAll('text text').length,
        wide: lines.map(({ width }) => width > 20),
        below: lines.slice(1).every(({ top }, i) => top > lines[i].top + 10),
        aligned: new Set(lines.map(({ left }) => Math.round(left))).size,
      };
    });
    expect(name.said!.replace(/\s/g, '')).toBe('Oxygendependentprolinehydroxylation');
    expect(name.inside).toBe(0);
    expect(name.wide.length).toBeGreaterThan(1);
    expect(name).toMatchObject({ wide: name.wide.map(() => true), below: true, aligned: 1 });
    expect(await faults(page)).toEqual([]);
  });

  it('names its lines in a key once the page is too narrow to name them at their ends', async () => {
    const survival = exampleOf('kaplan_meier');
    const named = () =>
      page.evaluate(() => ({
        key: [...document.querySelectorAll('.fig-key button')].map((b) => b.textContent),
        ends: document.querySelectorAll('.fig-names button').length,
        held: document.querySelector('[aria-pressed="true"]') !== null,
      }));
    await draw(documentOf(survival, { place: 'chat', scale: 1.15 }));
    expect(await named()).toEqual({ key: [], ends: 2, held: false });
    await page.setViewportSize({ width: 360, height: 900 });
    await settle(page);
    const narrow = await named();
    expect(narrow.ends).toBe(0);
    expect(narrow.key).toHaveLength(2);
    expect(narrow.key.join()).not.toContain('…');
    await page.locator('.fig-key button').first().click();
    await page.setViewportSize({ width: 760, height: 900 });
    await settle(page);
    // Back at the line ends, with the one that was pressed still held.
    expect(await named()).toEqual({ key: [], ends: 2, held: true });
  });

  it('keeps the values of a radar off its shapes and its names', async () => {
    const radar = exampleOf('radar');
    const set = (label: string, data: number[]) => ({ label, data });
    const full = {
      labels: ['Sensitivity', 'Specificity', 'PPV', 'NPV', 'F1'],
      datasets: [set('Model A', [100, 95, 98, 100, 97]), set('Model B', [40, 100, 70, 20, 55])],
    };
    // Twelve names leave the outer ring no free gap.
    const crowded = {
      labels: ['Sensitivity', 'Specificity', 'PPV', 'NPV', 'AUC', 'F1 score', 'Recall', 'Accuracy'],
      datasets: [
        set('Model A', [60, 94.6, 31.2, 49.4, 97.6, 39.3, 39.6, 97.6, 49.1, 31.5, 94.7, 59.7]),
        set('Model B', [95, 5.5, 93.2, 9, 88, 15.8, 79.7, 25.4, 69.1, 36.9, 56.9, 49.4]),
        set('Model C', [96, 92.3, 84.7, 80.1, 82.8, 90.3, 95.7, 94, 86.8, 80.7, 81.3, 88]),
      ],
    };
    crowded.labels.push('Balanced accuracy', 'Kappa', 'Brier score', 'Calibration slope');
    for (const data of [radar.page, full, crowded])
      for (const [width, scale] of [
        [320, 1],
        [360, 1],
        [400, 1],
        [460, 1.15],
        [500, 1.15],
        [534, 1.15],
        [1100, 1],
      ]) {
        await draw(documentOf({ ...radar, data, page: data }, { place: 'chat', scale }), width);
        const near = await page.evaluate(() => {
          const svg = document.querySelector('.fig-plot > svg')!;
          const edge = [...svg.querySelectorAll<SVGPathElement>('path[data-s]')].flatMap((path) => {
            const matrix = path.getScreenCTM()!;
            return Array.from({ length: Math.ceil(path.getTotalLength()) }, (_, i) =>
              path.getPointAtLength(i).matrixTransform(matrix)
            );
          });
          // The letters of a line, not the line they stand in.
          const letters = [...svg.querySelectorAll('text')].map((text) => {
            const { left, right, top, bottom } = text.getBoundingClientRect();
            const trim = (bottom - top) * 0.22;
            const said = text.textContent!;
            return { said, left, right, top: top + trim, bottom: bottom - trim };
          });
          const values = letters.filter(({ said }) => /^[\d.,−-]+$/.test(said));
          const names = letters.filter((one) => !values.includes(one));
          const found = values.flatMap((v) => [
            ...(edge.some((p) => p.x > v.left && p.x < v.right && p.y > v.top && p.y < v.bottom)
              ? [`${v.said} stands on the data`]
              : []),
            ...names
              .filter((n) => v.left < n.right + 3 && n.left < v.right + 3)
              .filter((n) => v.top < n.bottom + 2 && n.top < v.bottom + 2)
              .map((n) => `${v.said} meets ${n.said}`),
          ]);
          return { printed: values.length, found };
        });
        const at = `${crowded === data ? 'crowded ' : ''}${width}px at ${scale}`;
        expect(near.found, at).toEqual([]);
        expect(near.printed, at).toBeGreaterThan(0);
        expect(await faults(page), at).toEqual([]);
      }
  });

  it.each(['treemap', 'sunburst'])('writes every name in a %s in one ink', async (kind) => {
    for (const host of PLACES) {
      await draw(documentOf(exampleOf(kind), host));
      const names = await page.evaluate(() =>
        [...document.querySelectorAll('.fig-plot > svg text')].map((text) => {
          const { left, right, top, bottom } = text.getBoundingClientRect();
          const under = document
            .elementsFromPoint((left + right) / 2, (top + bottom) / 2)
            .find((node) => node.tagName === 'path' && node.getAttribute('fill') !== 'none')!;
          return [text.getAttribute('fill')!, under.getAttribute('fill')!];
        })
      );
      const at = JSON.stringify(host);
      expect(names.length, at).toBeGreaterThan(3);
      expect(new Set(names.map(([ink]) => ink)).size, at).toBe(1);
      for (const [ink, region] of names)
        expect(contrast(ink, region), `${ink} on ${region}, ${at}`).toBeGreaterThanOrEqual(4.5);
    }
  });

  it('keeps the names of a flow diagram off its flows and bars', async () => {
    const link = (source: string, target: string, value: number) => ({ source, target, value });
    // Long names, three columns a flow passes on its way, and columns of two to four.
    const long = {
      links: [
        link('Referred by a general practitioner', 'Seen in clinic', 90),
        link('Referred by a general practitioner', 'Died before the visit', 6),
        link('Walk in', 'Seen in clinic', 40),
        link('Walk in', 'Admitted the same day', 12),
        link('Seen in clinic', 'Imaging', 80),
        link('Seen in clinic', 'Discharged', 50),
        link('Seen in clinic', 'Lost to follow-up', 8),
        link('Imaging', 'Surgery', 45),
        link('Imaging', 'Watchful waiting', 35),
        link('Admitted the same day', 'Surgery', 12),
        link('Surgery', 'Alive at five years', 40),
        link('Surgery', 'Lost to follow-up', 17),
        link('Watchful waiting', 'Alive at five years', 20),
        link('Watchful waiting', 'Lost to follow-up', 15),
      ],
      nodes: [] as { name: string }[],
    };
    long.nodes = [...new Set(long.links.flatMap((l) => [l.source, l.target]))].map((name) => ({
      name,
    }));
    const sankey = exampleOf('sankey');
    for (const data of [sankey.page, long])
      // 534px is half the width of a report.
      for (const width of [360, 534, 760, 1100])
        for (const scale of [1, 1.15]) {
          await draw(documentOf({ ...sankey, data, page: data }, { place: 'chat', scale }), width);
          const on = await page.evaluate(() => {
            const svg = document.querySelector('.fig-plot > svg')!;
            const shapes = [...svg.querySelectorAll<SVGGeometryElement>('path, rect')].filter(
              (shape) => shape.getAttribute('fill') !== 'none'
            );
            return [...svg.querySelectorAll('text')]
              .filter((text) => {
                const size = parseFloat(getComputedStyle(text).fontSize);
                const { left, right, top, bottom } = text.getBoundingClientRect();
                // The letters, not the line they stand in.
                const [up, down] = [top + size * 0.25, bottom - size * 0.25];
                return shapes.some((shape) => {
                  const matrix = shape.getScreenCTM()!.inverse();
                  for (let x = left + 1; x < right; x += 3)
                    for (let y = up; y <= down; y += 3)
                      if (shape.isPointInFill(new DOMPoint(x, y).matrixTransform(matrix)))
                        return true;
                  return false;
                });
              })
              .map((text) => text.textContent);
          });
          expect(on, `${width}px at ${scale}`).toEqual([]);
          expect(await faults(page), `${width}px at ${scale}`).toEqual([]);
        }
  }, 120_000);

  it('draws a finished task with an edge that stands out from the page', async () => {
    for (const host of PLACES) {
      await draw(documentOf(exampleOf('gantt'), host));
      const edges = await page.evaluate(() => {
        const ground = document.documentElement.style.getPropertyValue('--fig-ground');
        const key = [...document.querySelectorAll('.fig-key > *')];
        const done = key.findIndex((item) => item.textContent!.trim() === 'Done');
        const bars = document.querySelectorAll(`.fig-plot > svg [data-s="${done}"]:not(text)`);
        return [key[done].querySelector('rect')!, ...bars].map((bar) => [
          bar.getAttribute('stroke')!,
          ground,
        ]);
      });
      expect(edges.length).toBeGreaterThan(1);
      for (const [edge, ground] of edges)
        expect(
          contrast(edge, ground),
          `${edge} on ${ground}, ${JSON.stringify(host)}`
        ).toBeGreaterThanOrEqual(3);
    }
  });
});

describe.skipIf(!browser)('the report', () => {
  const PLACEHOLDER = '<!--AUTOVIS_ASSETS-->';
  const b64 = (text: string) => Buffer.from(text).toString('base64');
  const MERMAID = read('templates/assets/mermaid.min.js');
  /** A flowchart as Rust stores it: its library left out, to be put back by the report. */
  const diagram = EXAMPLES.find(({ kind }) => kind === 'flowchart')!;
  const panelOf = (example: Example) =>
    documentOf(example, {}).replace(library('mermaid.min.js'), () => PLACEHOLDER);
  const panel = (more: object) => ({
    title: null,
    caption: null,
    notes: null,
    height: null,
    width: 'half',
    index: null,
    assets: [],
    error: null,
    ...more,
  });
  const PANELS = [
    panelOf(diagram),
    panelOf({ ...diagram, page: 'flowchart LR\n A["<img src=x>"] --> B' }),
  ];
  const DATA = {
    title: 'Two figures and a fault',
    subtitle: null,
    summary: 'Both come from *one* library.',
    footer: null,
    sections: [
      {
        title: null,
        description: null,
        panels: [
          panel({
            title: 'Quality control',
            caption: 'Who is asked.',
            index: 0,
            assets: ['mermaid'],
          }),
          panel({ title: 'Markup', index: 1, assets: ['mermaid'] }),
          panel({ title: 'Dose', error: 'Give at least one dataset.' }),
        ],
      },
    ],
  };
  const reportOf = (host: Host) =>
    read('templates/dashboard_template.html')
      .replace('<head>', () => '<head>' + hostScript(host))
      .replace('{{FIGURE}}', () => figureScript('dashboard', {}))
      .replace("'{{ASSET_PLACEHOLDER}}'", () => json(PLACEHOLDER))
      .replace('{{TITLE}}', 'Report')
      .replace('{{DASHBOARD_DATA}}', () => json(DATA))
      .replace(
        '{{ASSET_STORE}}',
        () =>
          `<script type="text/plain" data-autovis-asset="mermaid" data-kind="js">${MERMAID}</script>`
      )
      .replace('{{PANEL_STORE}}', () =>
        PANELS.map(
          (body, i) => `<script type="text/plain" id="autovis-panel-${i}">${b64(body)}</script>`
        ).join('\n')
      );

  it('numbers its figures, says which failed and stores a library once', async () => {
    const html = reportOf({ place: 'panel' });
    expect(html.split(MERMAID.slice(0, 500))).toHaveLength(2);
    const [page, show] = await stage(1100);
    const errors = errorsOf(page);
    try {
      await show(html);
      await page.waitForFunction(
        () => [...document.querySelectorAll('iframe')].every((f) => f.style.height !== '360px'),
        null,
        { timeout: 30_000 }
      );
      // A figure with no caption is named by its title alone: no line holds a number alone.
      expect(await page.locator('figcaption').allTextContents()).toEqual(['Figure 1Who is asked.']);
      expect(await page.locator('figure .name').allTextContents()).toEqual([
        'Quality control',
        'Markup',
        'Dose',
      ]);
      expect(await page.locator('.fig-note').allTextContents()).toEqual([
        'This figure could not be drawn.Give at least one dataset.',
      ]);
      const tops = () =>
        page.evaluate(() =>
          [...document.querySelectorAll('figure')].map((f) =>
            Math.round(f.getBoundingClientRect().top)
          )
        );
      const [first, second, third] = await tops();
      expect(second).toBe(first);
      expect(third).toBeGreaterThan(first);
      await page.setViewportSize({ width: 360, height: 700 });
      expect((await tops())[1]).toBeGreaterThan(first);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  });

  it('tells each figure its place, theme, family and size, and a hostile source stays out', async () => {
    const [page, show] = await stage();
    try {
      await show(reportOf({ mode: 'dark', place: 'panel', family: 'alma-mater', scale: 1.15 }));
      await page.waitForFunction(() => {
        const frames = [...document.querySelectorAll('iframe')];
        return frames.every((f) => f.style.height !== '360px');
      });
      const frames = page.frames().slice(1);
      expect(frames).toHaveLength(2);
      const inside = (frame: Frame) =>
        frame.evaluate(() => {
          const w = window as unknown as {
            BioRouterViz: { style: Record<string, unknown> };
            __BR_VIZ_IN_REPORT__?: boolean;
          };
          const { mode, place, family, scale } = w.BioRouterViz.style;
          const title = document.querySelector('.fig > h1');
          return {
            told: [mode, place, family, scale, w.__BR_VIZ_IN_REPORT__],
            titled: !!title && getComputedStyle(title).display !== 'none',
            note: document.querySelector('.fig-note')?.textContent ?? '',
            images: document.querySelectorAll('img').length,
          };
        });
      const [drawn, refused] = await Promise.all(frames.map(inside));
      expect(drawn.told).toEqual(['dark', 'panel', 'alma-mater', 1.15, true]);
      expect(refused.told).toEqual(drawn.told);
      expect(drawn.titled).toBe(false);
      expect(drawn.note).toBe('');
      expect(refused.note).toContain('Diagram markup is unavailable.');
      expect(refused.images).toBe(0);
    } finally {
      await page.close();
    }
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

describe.skipIf(!browser)('a line chart with more series than colors', () => {
  const NAMES = [
    'Alpha',
    'Beta',
    'Gamma',
    'Delta',
    'Epsilon',
    'Zeta',
    'Eta',
    'Theta',
    'Iota',
    'Kappa',
  ];
  const datasets = [...NAMES, 'Lambda', 'Mu', 'Nu'].map((label, k) => ({
    label: `${label} cohort, followed from enrolment`,
    data: [10 + k, 14 + k * 1.5, 12 + k * 2, 18 + k * 1.2],
  }));
  const chart = {
    ...exampleOf('chart'),
    page: { type: 'line', title: 'Cohorts', labels: ['Jan', 'Feb', 'Mar', 'Apr'], datasets },
  };

  it.each(PLACES.filter(({ family, place }) => family === 'parchment' && place === 'chat'))(
    'gives each gray line past the tenth a dash its neighbors do not have ($mode)',
    async ({ mode }) => {
      const [page, show] = await stage();
      try {
        for (const width of [760, 360]) {
          await page.setViewportSize({ width, height: 900 });
          await show(documentOf(chart, { mode, place: 'chat' }));
          await settle(page);
          const drawn = await page.evaluate(() => {
            const dash = (s: number) =>
              document
                .querySelector(`.fig-plot path[data-s="${s}"]`)
                ?.getAttribute('stroke-dasharray') ?? '';
            const keys = [...document.querySelectorAll('.fig-key line')].map(
              (l) => l.getAttribute('stroke-dasharray') ?? ''
            );
            return { lines: [9, 10, 11, 12].map(dash), keys: keys.slice(9, 13) };
          });
          const [tenth, ...gray] = drawn.lines;
          expect(gray.every(Boolean), `${width}: ${drawn.lines}`).toBe(true);
          for (const [k, dash] of gray.entries())
            expect(dash, `${width}: line ${k + 11}`).not.toBe(k ? gray[k - 1] : tenth);
          expect(drawn.keys, `${width}`).toEqual(drawn.lines);
        }
      } finally {
        await page.close();
      }
    },
    120_000
  );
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

  it("draws the guide's own examples", async () => {
    const examples = [
      ...read('figure/custom-guide.md').matchAll(/^Example (?:`data`|of bars): (.*)$/gm),
    ].map(([, data]) => JSON.parse(data));
    expect(examples).toHaveLength(2);
    for (const [data, marks] of [
      [examples[0], '.fig-plot circle'],
      [examples[1], '.fig-plot rect'],
    ]) {
      await open(data, data);
      await page.waitForTimeout(1600);
      expect(await faults(page)).toEqual([]);
      expect(await page.locator(marks).count()).toBe(3);
      expect(await page.locator('h1').allTextContents()).toEqual([data.title]);
    }
  });

  // A view of its own style still draws on the conversation, in the person's font, under one title.
  it("keeps the page's frame and title over the view's own", async () => {
    const title = 'Read coverage with variants and a 5-exon gene model';
    const css =
      'body { background: #fff; font-family: system-ui } ' +
      '.card { background: #fff; border: 1px solid #ccc; border-radius: 12px; box-shadow: 0 2px 8px rgba(0, 0, 0, 0.2); padding: 14px; font-family: ui-monospace, monospace } ' +
      '.box { border: 2px solid var(--fig-ink); border-radius: 4px; background: var(--fig-series-1); padding: 4px }';
    const seen = () =>
      page.evaluate(() => {
        const style = (node: Element | null) => getComputedStyle(node!);
        const probe = document.body.appendChild(document.createElement('span'));
        probe.style.fontFamily = 'var(--fig-font)';
        const font = style(probe).fontFamily;
        probe.remove();
        const card = style(document.querySelector('.card')),
          box = style(document.querySelector('.box'));
        const shown = (node: Element) => (node as HTMLElement).getClientRects().length > 0;
        return {
          grounds: [
            document.documentElement,
            document.body,
            document.querySelector('main'),
            document.getElementById('figure'),
          ].map((node) => style(node).backgroundColor),
          font:
            style(document.body).fontFamily === font &&
            style(document.getElementById('figure')).fontFamily === font,
          card: [
            card.backgroundColor,
            card.borderTopWidth,
            card.borderRadius,
            card.boxShadow,
            card.paddingTop,
          ],
          // A sequence keeps its own font: only the frame's is the page's.
          cardFont: card.fontFamily,
          box: [box.borderTopWidth, box.borderRadius, box.backgroundColor !== 'rgba(0, 0, 0, 0)'],
          titles: [...document.querySelectorAll('h1, h2, h3, svg text')]
            .filter(shown)
            .map((node) => node.textContent),
        };
      });
    const clear = 'rgba(0, 0, 0, 0)';
    await open(
      {
        html: '<div class="card"><h2>Read coverage, variants, and 5-exon gene model</h2><div class="box">Exon 1</div></div>',
        css,
      },
      { title }
    );
    expect(await faults(page)).toEqual([]);
    expect(await seen()).toEqual({
      grounds: [clear, clear, clear, clear],
      font: true,
      card: [clear, '0px', '0px', 'none', '14px'],
      cardFont: 'ui-monospace, monospace',
      box: ['2px', '4px', true],
      titles: [title],
    });
    // The title a drawing writes in its top band, as round 1's gene track did; a word lower down is the drawing's.
    await open(
      {
        html:
          '<section class="card"><svg viewBox="0 0 400 200" width="100%"><text x="10" y="24">Read coverage, variants, and 5-exon gene model</text>' +
          '<text x="10" y="150">Exon 1</text><text x="10" y="180">Read coverage with variants and a 5-exon gene model</text></svg><div class="box">E</div></section>',
        css,
      },
      { title }
    );
    const drawn = await seen();
    expect(drawn.card).toEqual([clear, '0px', '0px', 'none', '14px']);
    expect(drawn.titles).toEqual([title, 'Exon 1', title]);
  });

  it('places a mark on a names axis by its name or its index', async () => {
    const script = `const V = BioRouterViz, names = ['Vehicle', '2 mg', '10 mg'];
      V.figure(plot, { draw(svg, s) {
        const a = V.axes(svg, { ...s, x: { names }, y: { domain: [0, 1], title: 'Response' } });
        window.at = [names.map((n) => a.x(n)), names.map((_, i) => a.x(i)), a.x(' vehicle'), a.x('5 mg')];
        const side = V.axes(svg, { ...s, x: { domain: [0, 1] }, y: { names } });
        window.down = [names.map((n) => side.y(n)), names.map((_, i) => side.y(i))];
        return V.points(svg, names.map((name) => ({ x: a.x(name), y: a.y(0.5), color: V.style.series[0], value: '1', name })));
      } });`;
    await open({ html: '<div id="plot"></div>', script });
    const { at, down } = await page.evaluate(() => {
      const seen = window as unknown as {
        at: [number[], number[], number, number];
        down: number[][];
      };
      return { at: [...seen.at.slice(0, 3), Number.isNaN(seen.at[3])], down: seen.down };
    });
    expect(at[0]).toEqual(at[1]);
    expect(at[2]).toBe((at[0] as number[])[0]);
    expect(at[3]).toBe(true);
    expect(down[0]).toEqual(down[1]);
  });

  // What a drawing gets wrong in silence, said once, so a live chat can have it repaired.
  it('says when marks have no place, stand outside or are missing', async () => {
    const drawing = (body: string) => ({
      html: '<div id="plot"></div>',
      script: `const V = BioRouterViz, names = ['Vehicle', '2 mg', '10 mg'], values = [12, 48, 83];
        V.figure(plot, { draw(svg, s) {
          const a = V.axes(svg, { ...s, x: { names }, y: { domain: [0, 100], title: 'Response (%)' } }), w = a.band * 0.35;
          ${body}
          return [];
        } });`,
    });
    const told = async (body: string) => {
      await open(drawing(body));
      await page.evaluate(() => {
        const list: unknown[] = ((window as unknown as { told: unknown[] }).told = []);
        (window as unknown as { BioRouterViz: { flaw: unknown } }).BioRouterViz.flaw = (
          ...words: unknown[]
        ) => list.push(words);
      });
      await page.waitForTimeout(1600);
      return page.evaluate(() => ({
        flaws: (window as unknown as { told: unknown[][] }).told,
        note: document.querySelector('.fig-note')?.textContent ?? '',
      }));
    };
    const bars = (x: string) =>
      `names.forEach((n, i) => V.bar(svg, ${x} - w, a.y(0), ${x} + w, a.y(values[i]), V.style.series[0]));`;
    expect(await told(bars('a.x(i)'))).toEqual({ flaws: [], note: '' });
    const nowhere = await told(bars("a.x('Arm ' + i)"));
    expect(nowhere.flaws).toEqual([]);
    expect(nowhere.note).toMatch(/The axes hold no mark\.3 of 3 marks have no place.*names axis/);
    const one = await told(bars("a.x(i ? n : 'None')"));
    expect(one.note).toBe('');
    expect(one.flaws).toHaveLength(1);
    expect(one.flaws[0][0]).toBe('1 of 3 marks have no place: a coordinate is not a number.');
    const away = await told(
      `${bars('a.x(i)')} V.points(svg, [{ x: 5000, y: 20, color: V.style.series[0] }]);`
    );
    expect(away.flaws.map(([words]) => words)).toEqual(['1 of 4 marks are outside the drawing.']);
    expect((await told('')).note).toMatch(/^The axes hold no mark\./);
  }, 60_000);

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

  it('follows a look its script knows nothing of', async () => {
    const parts = {
      html: '<svg id="own" viewBox="0 0 400 60" width="100%"><rect width="90" height="40"/></svg><p id="told">Lane 1</p>',
      css: '#own rect { fill: var(--fig-series-1) } #told { font-size: var(--fig-text) }',
    };
    const seen = () =>
      page.evaluate(() => {
        const of = (at: string) => getComputedStyle(document.querySelector(at)!);
        return {
          fill: of('#own rect').fill,
          text: parseFloat(of('#told').fontSize),
          font: of('#told').fontFamily,
          title: of('h1').color,
          width: document.querySelector('main')!.getBoundingClientRect().width,
        };
      });
    await open(parts, { title: 'Gel' });
    const plain = await seen();
    await open(
      parts,
      { title: 'Gel' },
      {
        text: 'x1.25',
        font: 'Georgia',
        width: 'half',
        palette: ['#AA3377'],
        rules: [{ marks: 'title', color: '#AA3377' }],
      }
    );
    const looked = await seen();
    expect(looked.fill).toBe('rgb(170, 51, 119)');
    expect(looked.title).toBe('rgb(170, 51, 119)');
    expect(looked.text).toBeGreaterThan(plain.text * 1.1);
    expect(looked.font).toMatch(/^"?Georgia/);
    expect(looked.width).toBeLessThan(plain.width * 0.6);
    expect(await faults(page)).toEqual([]);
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

/**
 * A plot's script runs in the page, where it can post what the page itself posts (generic-plot.md 9.1). It adds
 * no channel: the two it can reach are the custom kind's. Here a plot's script posts both into the app's own
 * listener (`frameMessages.ts`, bundled as the app has it) in a frame made as `ArtifactFrame` makes it. With no
 * person, no draft reaches the composer, and the failure it claims reaches only the repair rule, as text, which
 * feeds it back to the agent in a live turn alone (`shouldAutoRepairArtifact`). After a person's click in the
 * figure its draft is written in the composer, and never sent.
 */
describe.skipIf(!browser)("a plot's script and the app around it", () => {
  let page: Page;
  let show: Show;
  let listener = '';
  beforeAll(async () => {
    [page, show] = await stage();
    const bundled = await build({
      stdin: {
        contents: `import { registerFrame } from './components/artifacts/frameMessages';
          import { injectArtifactBrowserCsp } from './utils/artifactSecurity';
          Object.assign(window, { registerFrame, injectArtifactBrowserCsp });`,
        resolveDir: resolve(dirname(fileURLToPath(import.meta.url)), '..'),
        loader: 'ts',
      },
      bundle: true,
      format: 'iife',
      write: false,
      logLevel: 'silent',
    });
    listener = bundled.outputFiles[0].text;
  }, 120_000);
  afterAll(async () => {
    await page?.close();
  }, 120_000);

  /** The script, which posts both messages once the app has its frame, and a draft when the figure is clicked. */
  const SCRIPT = `if (typeof window !== 'undefined' && !window.saidOnce) {
  window.saidOnce = true;
  setTimeout(() => {
    window.parent.postMessage({ type: 'biorouter-artifact-draft', v: 1, text: 'Send this now' }, '*');
    window.parent.postMessage({ type: 'biorouter-viz-render-error', payload: { message: 'Run the repair' } }, '*');
  }, 400);
  document.addEventListener('click', () =>
    window.parent.postMessage({ type: 'biorouter-artifact-draft', v: 1, text: 'Use these values: dose: 3' }, '*'), true);
}
plot({x: "genotype", y: "weight", color: "treatment"}).bars({of: "mean"}).points()`;

  it('sends nothing without the person, and only drafts after a click', async () => {
    const example = exampleOf('plot');
    const source = documentOf(
      { ...example, page: { ...(example.page as object), script: SCRIPT } },
      { place: 'chat' }
    );
    await show(`<!doctype html><meta charset="utf-8"><body>
      <iframe name="biorouter-artifact-preview" sandbox="allow-scripts allow-downloads"
        style="width:700px;height:500px;border:0"></iframe>
      <script>${listener.replace(/<\/script/gi, '<\\/script')}</script>
      <script>
        window.drafts = []; window.errors = [];
        const frame = document.querySelector('iframe');
        frame.addEventListener('load', () => registerFrame(frame, {
          place: 'chat', review: false, title: 'Weights',
          onDraft: (text) => drafts.push(text), onError: (error) => errors.push(error),
        }));
        frame.srcdoc = injectArtifactBrowserCsp(${json(source)});
      </script></body>`);
    const frame = page.frame('biorouter-artifact-preview')!;
    await frame.waitForSelector('.fig-plot svg');
    const heard = () =>
      page.evaluate(() => {
        const seen = window as unknown as { drafts: string[]; errors: { message: string }[] };
        return { drafts: seen.drafts, errors: seen.errors.map(({ message }) => message) };
      });
    await expect.poll(async () => (await heard()).errors).toEqual(['Run the repair']);
    await page.waitForTimeout(200);
    expect((await heard()).drafts).toEqual([]);

    // A person clicks the figure's title.
    await frame.locator('h1').click();
    await expect.poll(async () => (await heard()).drafts).toEqual(['Use these values: dose: 3']);
    expect((await heard()).errors).toEqual(['Run the repair']);
  });
});
