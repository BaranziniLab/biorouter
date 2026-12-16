// @vitest-environment node
/**
 * The charts an answer draws itself, drawn and measured in Chromium with the app's own stylesheet.
 *
 * jsdom has no layout, so `Charts.test.tsx` and its neighbours check what a chart says and this file
 * checks what it looks like: every kind at three widths, two text sizes and both modes, the same
 * faults `figures.browser.test.ts` looks for in the HTML figures. Then one set of numbers is drawn
 * both ways and compared word for word and color for color, because a person cannot tell which of the
 * two they are looking at. Last the keyboard, the closer look in the side panel, and a look.
 */
import { createRequire } from 'node:module';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const MCP = resolve(SRC, '../../../crates/biorouter-mcp');
const require = createRequire(import.meta.url);
const HOST = 'http://chart.test/';

// --- the same numbers for both ways of drawing them -------------------------------------------

const wave = (n: number, seed = 0) =>
  Array.from({ length: n }, (_, i) => Math.sin(i * 12.9898 + seed * 78.233) * 43758.5453).map(
    (v) => v - Math.floor(v)
  );
const round = (v: number) => Number(v.toFixed(3));

const DOSES = ['0 mg', '25 mg', '50 mg', '100 mg', '200 mg'];
const WEEKS = [
  { label: 'Week 12', data: [8, 19, 34, 52, 58] },
  { label: 'Week 24', data: [6, 17, 36, 57, 66] },
];
const HOURS = [0, 2, 4, 8, 12, 24];
const CYTOKINES = [
  { label: 'IL-6', data: [1, 14, 38, 61, 52, 30] },
  { label: 'TNF', data: [1, 42, 47, 29, 17, 8] },
  { label: 'IL-10', data: [1, 2, 5, 11, 18, 27] },
];
const CLOUDS = ['Progressive disease', 'Other'].map((label, g) => {
  const [a, b] = [wave(60, g + 1), wave(60, g + 5)];
  return {
    label,
    data: a.map((v, i) => ({ x: round(3 + g + v * 2.5), y: round(b[i] * 2 - g - v * 0.5) })),
  };
});
const NAMED = ['EPAS1', 'EGLN1', 'PPARA', 'VEGFA', 'EPO', 'CA9'];
const GENES = wave(240, 3).map((v, i) => {
  const named = i < NAMED.length;
  const log2fc = round(named ? (i % 2 ? 1 : -1) * (1.6 + v * 2) : (v - 0.5) * 2.4);
  return {
    label: NAMED[i] ?? 'G' + i,
    log2fc,
    // Exact powers, so both ways of giving a P value name one height.
    negLog10P: named ? 4 + i : round(wave(240, 8)[i] * 1.2),
  };
});

const fixture = (kind: string) =>
  JSON.parse(readFileSync(resolve(MCP, `tests/fixtures/figures/${kind}.json`), 'utf8')).data;

type Native = { component: string; [field: string]: unknown };
type Pair = { native: Native; kind: string; data: Record<string, unknown>; look?: unknown };
/** Twelve groups with long names, as a live check asked for them. */
const LONG = [
  'high-dose untreated cohort',
  'low-dose treated cohort',
  'placebo-controlled baseline cohort',
  'extended follow-up responder cohort',
  'early-onset non-responder cohort',
  'late-onset combination therapy cohort',
  'pediatric standard-of-care cohort',
  'elderly reduced-dose cohort',
  'high-risk adjuvant therapy cohort',
  'low-risk observation-only cohort',
  'crossover rescue therapy cohort',
  'maintenance-phase long-term cohort',
].map((d, i) => `Group ${i + 1} ${d}`);
const SCORES = LONG.map((_, x) => 8 + ((x * 7) % 11));
/** Ten series, as many as the palette has colors. */
const GREEK = [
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
const SITES = ['Site A', 'Site B', 'Site C'];
const siteScores = (k: number) => SITES.map((_, j) => 20 + ((k * 7 + j * 11) % 30) + k);
const DAYS = [0, 2, 4, 6, 8, 10, 12];
const dayScores = (k: number) =>
  DAYS.map((_, i) => 10 + k * 6 + i * (2 + (k % 3)) + ((i * (k + 3)) % 5));
const MANY: Record<string, Pair> = {
  'ten bars': {
    native: {
      component: 'BarChart',
      yTitle: 'Score',
      points: GREEK.flatMap((s, k) =>
        siteScores(k).map((y, x) => ({ x, y, label: SITES[x], series: s }))
      ),
    },
    kind: 'chart',
    data: {
      type: 'bar',
      labels: SITES,
      datasets: GREEK.map((label, k) => ({ label, data: siteScores(k) })),
      yAxisLabel: 'Score',
    },
  },
  'eight lines': {
    native: {
      component: 'LineChart',
      xTitle: 'Day',
      yTitle: 'Score',
      points: GREEK.slice(0, 8).flatMap((s, k) =>
        dayScores(k).map((y, i) => ({ x: DAYS[i], y, series: s }))
      ),
    },
    kind: 'chart',
    data: {
      type: 'line',
      datasets: GREEK.slice(0, 8).map((label, k) => ({
        label,
        data: dayScores(k).map((y, i) => ({ x: DAYS[i], y })),
      })),
      xAxisLabel: 'Day',
      yAxisLabel: 'Score',
    },
  },
};
const PAIRS: Record<string, Pair> = {
  bar: {
    native: {
      component: 'BarChart',
      yTitle: 'Responders (%)',
      points: WEEKS.flatMap((s) =>
        s.data.map((y, x) => ({ x, y, label: DOSES[x], series: s.label }))
      ),
    },
    kind: 'chart',
    data: { type: 'bar', labels: DOSES, datasets: WEEKS, yAxisLabel: 'Responders (%)' },
  },
  line: {
    native: {
      component: 'LineChart',
      xTitle: 'Time (Hours)',
      yTitle: 'Fold Change',
      points: CYTOKINES.flatMap((s) => s.data.map((y, i) => ({ x: HOURS[i], y, series: s.label }))),
    },
    kind: 'chart',
    data: {
      type: 'line',
      datasets: CYTOKINES.map((s) => ({ ...s, data: s.data.map((y, i) => ({ x: HOURS[i], y })) })),
      xAxisLabel: 'Time (Hours)',
      yAxisLabel: 'Fold Change',
    },
  },
  scatter: {
    native: {
      component: 'ScatterPlot',
      xTitle: 'Neurofilament Light (log2 pg/mL)',
      yTitle: 'Brain Volume (Z Score)',
      points: CLOUDS.flatMap((s) => s.data.map((p) => ({ ...p, series: s.label }))),
    },
    kind: 'chart',
    data: {
      type: 'scatter',
      datasets: CLOUDS,
      xAxisLabel: 'Neurofilament Light (log2 pg/mL)',
      yAxisLabel: 'Brain Volume (Z Score)',
    },
  },
  volcano: {
    native: {
      component: 'VolcanoPlot',
      points: GENES.map((g) => ({
        label: g.label,
        log2FoldChange: g.log2fc,
        pValue: 10 ** -g.negLog10P,
      })),
    },
    kind: 'volcano',
    data: { points: GENES },
  },
  histogram: {
    native: { component: 'Histogram', xTitle: 'Age (Years)', values: fixture('histogram').values },
    kind: 'histogram',
    data: { xAxisLabel: 'Age (Years)', values: fixture('histogram').values },
  },
  'survival curve': {
    native: {
      component: 'KaplanMeierPlot',
      xTitle: 'Time (Months)',
      series: fixture('kaplan_meier').groups,
    },
    kind: 'kaplan_meier',
    data: { xAxisLabel: 'Time (Months)', groups: fixture('kaplan_meier').groups },
  },
  'heat map': {
    native: {
      component: 'Heatmap',
      rows: fixture('heatmap').yLabels,
      columns: fixture('heatmap').xLabels,
      values: fixture('heatmap').values,
    },
    kind: 'heatmap',
    data: {
      xLabels: fixture('heatmap').xLabels,
      yLabels: fixture('heatmap').yLabels,
      values: fixture('heatmap').values,
    },
  },
  long: {
    native: {
      component: 'BarChart',
      yTitle: 'Score',
      points: LONG.map((label, x) => ({ x, y: SCORES[x], label })),
    },
    kind: 'chart',
    data: {
      type: 'bar',
      labels: LONG,
      datasets: [{ label: 'Score', data: SCORES }],
      yAxisLabel: 'Score',
    },
  },
};

const steps = ['Placental samples', 'RNA extraction', 'Quality control', 'Alignment', 'Report'];

/** Every native kind, with data that fills it. */
const DOZEN = Array.from({ length: 12 }, (_, i) => 'Group ' + (i + 1));
const KINDS: Record<string, Native> = {
  ...Object.fromEntries(Object.entries(PAIRS).map(([name, pair]) => [name, pair.native])),
  dozen: {
    component: 'BarChart',
    yTitle: 'Score',
    points: DOZEN.map((label, x) => ({ x, y: 8 + ((x * 7) % 11), label })),
  },
  manhattan: {
    component: 'ManhattanPlot',
    points: fixture('manhattan').points.map(
      (p: { chrom: string; pos: number; negLog10P: number }, i: number) => ({
        label: 'rs' + (i + 1000),
        chromosome: p.chrom,
        position: p.pos,
        pValue: 10 ** -p.negLog10P,
      })
    ),
  },
  network: {
    component: 'NetworkGraph',
    nodes: fixture('network').nodes.map((n: { id: string }) => ({ label: n.id, ...n })),
    edges: fixture('network').links.map((l: { source: string; target: string; value: number }) => ({
      source: l.source,
      target: l.target,
      weight: l.value,
    })),
  },
  pipeline: {
    component: 'PipelineGraph',
    nodes: steps.map((label, i) => ({ id: 's' + i, label })),
    edges: [
      ...steps.slice(1).map((_, i) => ({ source: 's' + i, target: 's' + (i + 1) })),
      { source: 's2', target: 's1', label: 'Repeat' },
    ],
  },
};

// --- the page ---------------------------------------------------------------------------------

const ENTRY = `
  import { createRoot } from 'react-dom/client';
  import { ScientificView } from './a2ui/ScientificView';
  import { FigurePlaceContext } from './a2ui/figurePlace';
  import { FigureLookContext } from './a2ui/science/figureStyle';
  import { ThemeProvider } from './contexts/ThemeContext';
  const root = createRoot(document.getElementById('root'));
  let turn = 0;
  window.asked = [];
  window.show = (component, { place = 'chat', look = [] } = {}) =>
    root.render(
      <ThemeProvider key={++turn}>
        <FigurePlaceContext.Provider value={place}>
          <FigureLookContext.Provider value={look}>
            <ScientificView item={{ id: 'x', title: 'A figure', ...component }}
              draft={(...question) => { window.asked.push(question); return true; }} />
          </FigureLookContext.Provider>
        </FigurePlaceContext.Provider>
      </ThemeProvider>
    );
`;

type Shown = { place?: 'chat' | 'panel'; look?: readonly string[] };
type Host = { mode?: 'light' | 'dark'; scale?: 1 | 1.07 | 1.15; family?: string; width?: number };
declare global {
  interface Window {
    asked: unknown[];
    show: (component: Native, shown?: Shown) => void;
  }
}

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: SRC, loader: 'tsx' },
    bundle: true,
    write: false,
    outdir: '/out',
    format: 'iife',
    jsx: 'automatic',
    define: {
      'process.env.NODE_ENV': '"test"',
      'process.env.ALPHA': 'false',
      'import.meta.env': '{}',
    },
    external: ['*.woff2'],
    loader: { '.svg': 'dataurl', '.png': 'dataurl', '.woff2': 'empty' },
    logLevel: 'silent',
  });
  const text = (end: string) => out.outputFiles.find((f) => f.path.endsWith(end))?.text ?? '';
  // Tailwind resolves from `src/styles`, as `vite.renderer.config.mts` runs it.
  const { compile } = await import(require.resolve('@tailwindcss/node'));
  const { Scanner } = require('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(SRC, 'styles/main.css'), 'utf8'), {
    base: resolve(SRC, 'styles'),
    onDependency() {},
  });
  const classes = new Scanner({}).scanFiles([{ content: text('.js'), extension: 'html' }]);
  return { js: text('.js'), css: compiler.build(classes) + text('.css') };
}

const read = (path: string) =>
  readFileSync(resolve(MCP, 'src/autovisualiser', path), 'utf8').trim();
/** The ground of the chat area, which is not the page's own (shell.css). */
const CANVAS = readFileSync(resolve(SRC, 'components/Layout/shell.css'), 'utf8').match(
  /> \[data-slot='sidebar-inset'\] \{[^}]*--background-canvas:\s*([^;]+);/
)![1];
const json = (value: unknown) => JSON.stringify(value).replace(/</g, '\\u003c');

/** The HTML figure of the same data, as the server puts it together. */
function htmlFigure({ kind, data, look }: Pair, { mode, scale, family }: Required<Host>) {
  const adapters = Object.entries(JSON.parse(read('figure/look-adapters.json')));
  const own = adapters.filter(([name]) => name === kind || name.startsWith(kind + '.'));
  const script = [
    'window.__BR_VIZ_TEXT__={}',
    ...(look === undefined ? [] : [`window.__BR_VIZ_LOOK__=${json(look)}`]),
    `window.__BR_VIZ_LOOK_ADAPTERS__=${json(Object.fromEntries(own))}`,
    `window.__BR_VIZ_STYLE__=${json(JSON.parse(read('figure/figure-style.json')))}`,
    `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(read('figure/look-words.json')))}`,
    read('figure/figure-core.mjs').replace('export const figureCore', 'const figureCore'),
    read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
    read('figure/figure.js'),
    `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(read('figure/figure.css'))}}))`,
  ].join(';\n');
  const host = `<link rel="stylesheet" href="${HOST}fonts/Field.css"><script>window.__BR_VIZ_HOST_THEME__='${mode}';window.__BR_VIZ_HOST_SCALE__=${scale};window.__BR_VIZ_HOST_PLACE__='chat';window.__BR_VIZ_HOST_FAMILY__='${family}'</script>`;
  const template = read(`templates/${kind}_template.html`);
  const d3 = /\bd3\./.test(template)
    ? `<script>${read('templates/assets/d3.min.js')}</script>`
    : '';
  return template
    .replace('{{ASSETS}}', () => host + d3)
    .replace('{{FIGURE}}', () => script)
    .replace(/\{\{[A-Z]+_(?:DATA|CODE)\}\}/g, () => json(data));
}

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

const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the native chart tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let app = { js: '', css: '' };
beforeAll(async () => {
  if (browser) app = await bundle();
}, 120_000);
afterAll(async () => {
  await browser?.close();
}, 120_000);

const settle = (page: Page) =>
  page.evaluate(async () => {
    const frame = () => new Promise((next) => requestAnimationFrame(next));
    for (let i = 0; i < 4; i += 1) await frame();
    await document.fonts.ready;
    for (let i = 0; i < 4; i += 1) await frame();
  });

const SIZES = { 1: 'small', 1.07: 'standard', 1.15: 'large' } as const;

/** A page in the app's own colors and type, with the errors it logs. */
async function stage(host: Host = {}) {
  const { mode = 'light', scale = 1.07, family = 'parchment', width = 760 } = host;
  const page = await browser!.newPage({ viewport: { width, height: 800 } });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  let figure = '';
  await page.route(HOST + '**', (route) => {
    const { pathname } = new URL(route.request().url());
    const own = resolve(SRC, '../public' + pathname);
    if (pathname.startsWith('/fonts/') && existsSync(own))
      return route.fulfill({
        body: readFileSync(own),
        contentType: own.endsWith('.css') ? 'text/css' : 'font/woff2',
      });
    if (pathname === '/app.js')
      return route.fulfill({ body: app.js, contentType: 'text/javascript' });
    if (pathname === '/app.css') return route.fulfill({ body: app.css, contentType: 'text/css' });
    if (pathname === '/figure') return route.fulfill({ body: figure, contentType: 'text/html' });
    if (pathname !== '/') return route.fulfill({ status: 404 });
    // The frame of today's answer is not the chart's own: step 3 of the plan takes it away.
    return route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html data-theme="${family}" class="${mode}" data-font-size="${SIZES[scale]}" style="--app-font-scale:${scale}">
        <head><meta charset="utf-8"><link rel="stylesheet" href="/fonts/Field.css"><link rel="stylesheet" href="/app.css">
        <style>:root:root:root{--background-canvas:${CANVAS}}html,body{height:auto;overflow:visible;background:var(--background-canvas)}body{margin:0;padding:8px}</style></head>
        <body><script>for(const [k,v] of Object.entries(${json({
          theme: mode,
          use_system_theme: 'false',
          theme_family: family,
          'biorouter:text-size': SIZES[scale],
        })}))localStorage.setItem(k,v)</script><div id="root"></div><script src="/app.js"></script></body></html>`,
    });
  });
  await page.goto(HOST);
  return {
    page,
    errors,
    async show(component: Native, shown?: Shown) {
      await page.evaluate(([c, s]) => window.show(c, s), [component, shown] as const);
      await page.waitForSelector('.br-figure__plot > svg');
      await settle(page);
    },
    /** The HTML figure of the same data, its drawing as wide as the native one. */
    async html(pair: Pair, drawing: number) {
      figure = htmlFigure(pair, { mode, scale, family, width });
      for (const at of [width, 0]) {
        const own = at
          ? 0
          : await page.evaluate(
              () => document.querySelector('.fig-plot > svg')!.getBoundingClientRect().width
            );
        await page.setViewportSize({ width: at || width + Math.round(drawing - own), height: 800 });
        await page.goto(HOST + 'figure');
        await settle(page);
      }
    },
  };
}

const PLOT = '.br-figure__plot > svg';

/** What is wrong with a drawn chart, in words. */
const faults = (page: Page) =>
  page.evaluate((plot) => {
    const found: string[] = [];
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth) found.push(`scrolls sideways to ${root.scrollWidth}`);
    const svg = document.querySelector(plot)!;
    const stage = svg.getBoundingClientRect();
    if (stage.height < 40) found.push(`the drawing is ${stage.height}px tall`);
    const shown = (node: Element) =>
      !!node.textContent?.trim() && getComputedStyle(node).opacity !== '0';
    const words = [
      ...[...svg.querySelectorAll('text')].filter(shown),
      // The names at the ends of lines are words on the plot; the buttons over them have none.
      ...document.querySelectorAll('.br-figure__key button'),
    ].map((node) => {
      const size = parseFloat(getComputedStyle(node).fontSize);
      const box = node.getBoundingClientRect();
      // A line box is taller than the letters in it, by about a fifth of the size at each edge.
      const [x, y] = box.height > box.width ? [size * 0.2, 0] : [0, size * 0.2];
      return {
        said: node.textContent!,
        size,
        left: box.left + x,
        right: box.right - x,
        top: box.top + y,
        bottom: box.bottom - y,
        drawn: svg.contains(node),
      };
    });
    for (const w of words) {
      const out = Math.max(
        stage.left - w.left,
        w.right - stage.right,
        stage.top - w.top,
        w.bottom - stage.bottom
      );
      if (w.drawn && out > 1) found.push(`"${w.said}" leaves the drawing by ${Math.round(out)}px`);
      if (w.size < 12) found.push(`"${w.said}" is ${w.size}px`);
    }
    words.forEach((a, i) =>
      words.slice(i + 1).forEach((b) => {
        const across = Math.min(a.right, b.right) - Math.max(a.left, b.left);
        const down = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
        // A slanted name's box covers more than its letters.
        const slanted = [a, b].some((w) => w.bottom - w.top > w.size * 2.2);
        if (!slanted && across > 1 && down > 1) found.push(`"${a.said}" meets "${b.said}"`);
      })
    );
    return found;
  }, PLOT);

/** Each word of a drawing with its place, size and color, and the color of everything drawn. */
const drawing = (page: Page, selector: string) =>
  page.evaluate((plot) => {
    const svg = document.querySelector(plot)!;
    const from = svg.getBoundingClientRect();
    const key = [...document.querySelectorAll('.br-figure__key button, .fig-key button')];
    const hex = (color: string) => color.replace(/\s/g, '');
    const colors: Record<string, number> = {};
    for (const node of svg.querySelectorAll('[data-s], [data-m], rect')) {
      if (node.tagName === 'text' || node.tagName === 'g') continue;
      const { fill, stroke } = getComputedStyle(node);
      for (const paint of new Set([fill, stroke])) {
        if (paint === 'none' || /, 0\)$/.test(paint)) continue;
        colors[hex(paint)] = (colors[hex(paint)] ?? 0) + 1;
      }
    }
    return {
      wide: from.width,
      high: Math.round(from.height),
      words: [...svg.querySelectorAll('text')]
        .filter((t) => t.textContent!.trim())
        .map((t) => {
          const box = t.getBoundingClientRect();
          const { fontSize, fill } = getComputedStyle(t);
          return {
            said: t.textContent!,
            x: box.left - from.left,
            y: box.top - from.top,
            look: `${parseFloat(fontSize).toFixed(1)}px ${hex(fill)}`,
          };
        })
        .sort((a, b) => a.said.localeCompare(b.said) || a.x - b.x || a.y - b.y),
      names: key.map((b) => {
        const { fontSize, color } = getComputedStyle(b);
        return `${b.textContent} ${parseFloat(fontSize).toFixed(1)}px ${hex(color)}`;
      }),
      colors,
    };
  }, selector);

describe.skipIf(!browser)('native charts', () => {
  it.each([
    ['light', 1],
    ['light', 1.15],
    ['dark', 1],
    ['dark', 1.15],
  ] as const)(
    'fit at every width in %s at scale %s',
    async (mode, scale) => {
      const { page, show, errors } = await stage({ mode, scale });
      try {
        const wrong: string[] = [];
        for (const [name, component] of Object.entries(KINDS)) {
          await show(component);
          for (const width of [760, 360, 1100]) {
            await page.setViewportSize({ width, height: 800 });
            await settle(page);
            for (const fault of await faults(page)) wrong.push(`${name} at ${width}px: ${fault}`);
          }
        }
        expect(wrong).toEqual([]);
        expect(errors).toEqual([]);
      } finally {
        await page.close();
      }
    },
    180_000
  );

  it('name every one of a dozen bars, turned where they do not fit', async () => {
    const { page, show, errors } = await stage({});
    try {
      await show(KINDS.dozen);
      for (const width of [360, 760, 1100]) {
        await page.setViewportSize({ width, height: 800 });
        await settle(page);
        const drawn = await page.evaluate((plot) => {
          const ticks = [...document.querySelectorAll(`${plot} text[data-tick="x"]`)];
          return {
            names: ticks.map((t) => t.textContent).join(' '),
            turned: ticks.some((t) => /rotate/.test(t.getAttribute('transform') ?? '')),
          };
        }, PLOT);
        expect(drawn.names, `${width}px`).toBe(DOZEN.join(' '));
        if (width === 360) expect(drawn.turned).toBe(true);
        expect(await faults(page), `${width}px`).toEqual([]);
      }
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);

  // A live check: twelve groups with long names lay their bars on their side, each name four lines tall at a phone's
  // width, so the answer cut the figure after five of them; and nothing could stand the bars up.
  it.each(['light', 'dark'] as const)(
    'keep a dozen long names beside their bars short enough to show whole, and stand them up when asked, in %s',
    async (mode) => {
      const { page, show, html, errors } = await stage({ mode });
      // The names under the bars, or every word of the drawing in order, where a name beside a bar is its lines.
      const names = (plot: string, under: boolean) =>
        page.evaluate(
          ([plot, under]) =>
            [...document.querySelectorAll(`${plot} text${under ? '[data-tick="x"]' : ''}`)]
              .map((t) => t.textContent)
              .join(' '),
          [plot, under] as const
        );
      const beside = async (plot: string) => {
        const said = await names(plot, false);
        return LONG.filter((name) => !said.includes(name));
      };
      // The height of everything the answer shows: an HTML figure taller than 720px is cut (liveFrames.ts).
      const tall = (box: string) =>
        page.evaluate((box) => document.querySelector(box)!.getBoundingClientRect().height, box);
      const { long } = PAIRS;
      try {
        for (const width of [360, 760]) {
          await page.setViewportSize({ width, height: 800 });
          await show(long.native);
          expect(await beside(PLOT), `${width}px`).toEqual([]);
          expect(await names(PLOT, true), `${width}px`).not.toContain('Group');
          expect(await tall('.br-figure'), `${width}px`).toBeLessThanOrEqual(720);
          expect(await faults(page), `${width}px`).toEqual([]);
          const own = await drawing(page, PLOT);
          await html(long, own.wide);
          expect(await beside('.fig-plot > svg'), `${width}px`).toEqual([]);
          expect(await names('.fig-plot > svg', true), `${width}px`).not.toContain('Group');
          expect(await tall('body'), `${width}px`).toBeLessThanOrEqual(720);
          await page.goto(HOST);
          // Upright, from the chart's own field or a look in words: the names turn under the bars.
          for (const asked of [{ bars: 'upright' }, { look: { bars: 'vertical' } }]) {
            await page.setViewportSize({ width, height: 800 });
            await show({ ...long.native, ...asked });
            expect(await names(PLOT, true), `${width}px ${JSON.stringify(asked)}`).toBe(
              LONG.join(' ')
            );
            expect(await faults(page), `${width}px ${JSON.stringify(asked)}`).toEqual([]);
          }
          const wide = (await drawing(page, PLOT)).wide;
          await html({ ...long, look: 'make the bars vertical' }, wide);
          expect(await names('.fig-plot > svg', true), `${width}px`).toBe(LONG.join(' '));
          await page.goto(HOST);
        }
        expect(errors).toEqual([]);
      } finally {
        await page.close();
      }
    },
    120_000
  );

  it('lead a name moved off its curve from where the curve ends', async () => {
    const { page, show, errors } = await stage({});
    const arm = (label: string, rate: number) => {
      const points = [{ time: 0, survival: 1 }];
      for (let t = 2, s = 1; t <= 48; t += t < 10 ? 2 : 6) {
        s *= 1 - rate * (t < 10 ? 0.8 : 1);
        points.push({ time: t, survival: Number(s.toFixed(3)) });
      }
      return { label, points };
    };
    const series = [
      arm('Placebo (n=212)', 0.09),
      arm('Anti-PD-1 (n=208)', 0.06),
      arm('Combo (n=150)', 0.045),
      arm('Chemo (n=190)', 0.08),
    ];
    // Lines whose ends are close, so their names move apart, and that stop a little short of the longest.
    const close = [10, 10.4, 10.8, 11.2].map((top, s) => ({ label: `Line ${s + 1}`, top, s }));
    const lines = close.flatMap(({ label, top, s }) =>
      Array.from({ length: 10 }, (_, i) => ({
        x: i * 5 - (i === 9 ? s * 0.5 : 0),
        y: (top * i) / 9,
        series: label,
      }))
    );
    const leaders = () =>
      page.evaluate((plot) => {
        const svg = document.querySelector(plot)!;
        return [...svg.querySelectorAll<SVGPathElement>('path[data-leader]')].map((leader) => {
          const [x, y] = leader.getAttribute('d')!.slice(1).split('L')[0].split(' ').map(Number);
          const own = [
            ...svg.querySelectorAll<SVGPathElement>(
              `path[data-s="${leader.dataset.s}"]:not([data-leader])`
            ),
          ].sort((p, q) => q.getTotalLength() - p.getTotalLength())[0];
          const end = own.getPointAtLength(own.getTotalLength());
          return { x, y, end: [end.x, end.y] };
        });
      }, PLOT);
    try {
      await page.setViewportSize({ width: 760, height: 800 });
      for (const component of [
        { component: 'KaplanMeierPlot', xTitle: 'Time (Months)', series },
        { component: 'LineChart', xTitle: 'Day', yTitle: 'Score', points: lines },
      ]) {
        await show(component);
        await settle(page);
        const drawn = await leaders();
        expect(drawn.length, component.component).toBeGreaterThan(0);
        for (const { x, y, end } of drawn) {
          expect(
            Math.abs(x - (end[0] + 3)),
            `${component.component} from the end across`
          ).toBeLessThan(1.5);
          expect(Math.abs(y - end[1]), `${component.component} from the end up`).toBeLessThan(1.5);
        }
      }
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);

  it('keep their words apart when the reader asks for larger text', async () => {
    const { page, show, errors } = await stage({ scale: 1.15, width: 360 });
    try {
      const wrong: string[] = [];
      for (const [name, component] of Object.entries(KINDS)) {
        await show(component, { look: ['larger'] });
        for (const fault of await faults(page)) wrong.push(`${name}: ${fault}`);
      }
      expect(wrong).toEqual([]);
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);

  it.each(
    Object.entries(PAIRS).flatMap(([name, pair]) =>
      (['light', 'dark'] as const).map((mode) => [name, mode, pair] as const)
    )
  )(
    'draw a %s in %s as the HTML figure of the same data',
    async (_name, mode, pair) => {
      const { page, show, html } = await stage({ mode });
      try {
        await show(pair.native);
        const own = await drawing(page, PLOT);
        await html(pair, own.wide);
        const other = await drawing(page, '.fig-plot > svg');
        const said = (d: typeof own) => d.words.map((w) => `${w.said} ${w.look}`);
        expect(other.wide).toBeCloseTo(own.wide, 0);
        expect(said(own)).toEqual(said(other));
        own.words.forEach((w, i) => {
          const [dx, dy] = [w.x - other.words[i].x, w.y - other.words[i].y].map(Math.abs);
          expect(Math.max(dx, dy), `${w.said} moved`).toBeLessThan(2);
        });
        expect(own.names).toEqual(other.names);
        expect(own.colors).toEqual(other.colors);
        expect(Math.abs(own.high - other.high)).toBeLessThan(2);
      } finally {
        await page.close();
      }
    },
    60_000
  );

  // Live check, 2026-12-15: Eta and Theta, the seventh and eighth, were one gray.
  it.each(['light', 'dark'] as const)(
    'give each of ten bars and eight lines its own color, as the HTML figure does, in %s',
    async (mode) => {
      const paints = (plot: string) =>
        [
          ...new Set(
            [...document.querySelectorAll(`${plot} [data-s], ${plot} [data-m]`)].map((node) => {
              const { fill, stroke } = getComputedStyle(node);
              return node.tagName === 'path' && fill === 'none' ? stroke : fill;
            })
          ),
        ].sort();
      for (const [name, n] of [
        ['ten bars', 10],
        ['eight lines', 8],
      ] as const) {
        const { page, show, html } = await stage({ mode });
        try {
          await show(MANY[name].native);
          const own = await page.evaluate(paints, PLOT);
          await html(MANY[name], (await drawing(page, PLOT)).wide);
          const other = await page.evaluate(paints, '.fig-plot > svg');
          expect(own.length, `${name}, native`).toBe(n);
          expect(other, `${name}, HTML`).toEqual(own);
        } finally {
          await page.close();
        }
      }
    },
    60_000
  );

  it.each(['parchment', 'alma-mater', 'roche-limit'])(
    'take their colors from the %s theme, light and dark',
    async (family) => {
      for (const mode of ['light', 'dark'] as const) {
        const { page, show } = await stage({ family, mode });
        try {
          await show(KINDS.bar);
          const { ink, text, series, ground, behind } = await page.evaluate((plot) => {
            const at = (selector: string) => getComputedStyle(document.querySelector(selector)!);
            const probe = document.body.appendChild(document.createElement('i'));
            const as = (color: string) => {
              probe.style.color = color;
              return getComputedStyle(probe).color;
            };
            return {
              ink: at(`${plot} text`).fill,
              text: as('var(--text-default)'),
              series: new Set(
                [...document.querySelectorAll(`${plot} [data-m]`)].map(
                  (m) => getComputedStyle(m).fill
                )
              ).size,
              ground:
                as('var(--fig-ground)') && as(at('.br-figure').getPropertyValue('--fig-ground')),
              behind: as('var(--background-canvas)'),
            };
          }, PLOT);
          expect(ink, mode).toBe(text);
          expect(ground, mode).toBe(behind);
          expect(series, mode).toBe(2);
        } finally {
          await page.close();
        }
      }
    },
    60_000
  );

  it('are one Tab stop each, read with the arrows and let go with Escape', async () => {
    const { page, show, errors } = await stage();
    try {
      for (const [name, component] of Object.entries(KINDS)) {
        await show(component);
        await page.locator(PLOT).focus();
        const start = await page.evaluate((plot) => {
          const svg = document.querySelector(plot)!;
          const { backgroundColor, outlineStyle } = getComputedStyle(svg);
          return {
            backgroundColor,
            outlineStyle,
            stops: svg.querySelectorAll('[tabindex]').length,
            scroll: scrollY,
          };
        }, PLOT);
        // Focus is an edge round the plot, never a fill behind it.
        expect(start, name).toMatchObject({ backgroundColor: 'rgba(0, 0, 0, 0)', stops: 0 });
        const said = () => page.locator(PLOT).getAttribute('aria-valuetext');
        expect(await said(), name).toBe('No mark chosen');
        await page.keyboard.press('ArrowRight');
        const first = await said();
        expect(first, name).not.toBe('No mark chosen');
        await page.keyboard.press('ArrowRight');
        await page.keyboard.press('ArrowRight');
        expect(await said(), name).not.toBe(first);
        await page.keyboard.press('Enter');
        // The readout stands inside the plot it reads, at every kind.
        const outside = await page.evaluate((plot) => {
          const box = document.querySelector('.br-figure__read')!.getBoundingClientRect();
          const own = document.querySelector(plot)!.getBoundingClientRect();
          return Math.max(own.left - box.left, box.right - own.right);
        }, PLOT);
        expect(outside, name).toBeLessThanOrEqual(8);
        await page.getByRole('button', { name: 'Ask about this' }).click();
        expect(await page.evaluate(() => window.asked.splice(0).length), name).toBe(1);
        await page.locator(PLOT).focus();
        await page.keyboard.press('Escape');
        expect(await said(), name).toBe('No mark chosen');
        expect(await page.getByRole('button', { name: 'Ask about this' }).count(), name).toBe(0);
      }
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);

  it('read under the pointer and keep what is clicked', async () => {
    const { page, show } = await stage();
    try {
      await show(KINDS.bar);
      const bar = (await page.locator(`${PLOT} [data-m]`).nth(2).boundingBox())!;
      const readout = page.locator('.br-figure__read');
      expect(await readout.count()).toBe(0);
      await page.mouse.move(bar.x + bar.width / 2, bar.y + bar.height / 2);
      expect(await readout.textContent()).toContain('25 mg, Week 12');
      await page.mouse.move(bar.x, 4);
      await expect.poll(() => readout.count()).toBe(0);
      await page.mouse.click(bar.x + bar.width / 2, bar.y + bar.height / 2);
      await page.mouse.move(bar.x, 4);
      expect(await readout.textContent()).toContain('Ask about this');
    } finally {
      await page.close();
    }
  }, 60_000);

  it('look closer at a diagram in the side panel only, and bring what is read into view', async () => {
    const { page, show } = await stage({ width: 560 });
    const zoomIn = page.getByRole('button', { name: 'Zoom in' });
    try {
      for (const name of ['network', 'pipeline']) {
        await show(KINDS[name]);
        expect(await zoomIn.count(), name).toBe(0);
        await show(KINDS[name], { place: 'panel' });
        for (let i = 0; i < 6; i += 1) await zoomIn.click({ force: true });
        const marks = Number(await page.locator(PLOT).getAttribute('aria-valuemax'));
        await page.locator(PLOT).focus();
        for (let i = 0; i < marks; i += 1) {
          await page.keyboard.press('ArrowRight');
          await settle(page);
          const seen = await page.evaluate((plot) => {
            const view = document.querySelector('.br-plot-viewport')!.getBoundingClientRect();
            const now = document.querySelector(plot)!.getAttribute('aria-valuetext');
            const ring = document.querySelector('.br-figure__ring, [data-read]');
            if (!ring) return `nothing marks ${now}`;
            const box = ring.getBoundingClientRect();
            const [x, y] = [box.left + box.width / 2, box.top + box.height / 2];
            return x >= view.left && x <= view.right && y >= view.top && y <= view.bottom
              ? ''
              : `${now} is out of view`;
          }, PLOT);
          expect(seen, name).toBe('');
        }
      }
    } finally {
      await page.close();
    }
  }, 120_000);

  it('are the default to the pixel without a look, and change only what a look names', async () => {
    const { page, show } = await stage();
    const picture = async (name: string, look?: unknown) => {
      await show({ ...KINDS[name], ...(look === undefined ? {} : { look }) });
      return (await page.locator(PLOT).screenshot()).toString('base64');
    };
    const colors = async () => (await drawing(page, PLOT)).colors;
    try {
      for (const name of Object.keys(KINDS)) {
        const before = await picture(name);
        expect((await picture(name, {})) === before, name).toBe(true);
      }
      await picture('volcano');
      const before = await colors();
      await picture('volcano', { rules: [{ marks: { label: 'EPAS1' }, color: 'green' }] });
      const after = await colors();
      const changed = [...new Set([...Object.keys(before), ...Object.keys(after)])].filter(
        (color) => before[color] !== after[color]
      );
      // One gene left the color of its group for a color of its own, and its edge with it.
      expect(changed.length).toBeGreaterThanOrEqual(2);
      const counts = changed.map((c) => Math.abs((after[c] ?? 0) - (before[c] ?? 0)));
      expect(Math.max(...counts)).toBeLessThanOrEqual(2);
    } finally {
      await page.close();
    }
  }, 120_000);

  // Past the tenth a line is gray, so each takes a dash its neighbors do not have: a solid gray line beside another
  // is two series no one can tell apart.
  it.each(['light', 'dark'] as const)(
    'give each gray line past the tenth a dash of its own, in %s',
    async (mode) => {
      const { page, show, errors } = await stage({ mode });
      const names = [...LONG, 'rescue cohort after relapse'];
      const points = names.flatMap((series, k) =>
        [0, 1, 2, 3].map((x) => ({ x, y: 10 + k + x * (1 + k / 8), series }))
      );
      try {
        for (const width of [760, 360]) {
          await page.setViewportSize({ width, height: 900 });
          await show({ component: 'LineChart', title: 'Cohorts', points });
          await settle(page);
          const drawn = await page.evaluate((plot) => {
            const dash = (s: number) =>
              document
                .querySelector(`${plot} path[data-s="${s}"]`)
                ?.getAttribute('stroke-dasharray') ?? '';
            const keys = [...document.querySelectorAll('.br-figure__key button svg line')];
            return {
              lines: [9, 10, 11, 12].map(dash),
              keys: keys.slice(9, 13).map((l) => l.getAttribute('stroke-dasharray') ?? ''),
            };
          }, PLOT);
          const [tenth, ...gray] = drawn.lines;
          expect(gray.every(Boolean), `${width}: ${drawn.lines}`).toBe(true);
          for (const [k, dash] of gray.entries())
            expect(dash, `${width}: line ${k + 11}`).not.toBe(k ? gray[k - 1] : tenth);
          expect(drawn.keys, `${width}`).toEqual(drawn.lines);
          expect(await faults(page), `${width}px`).toEqual([]);
        }
        expect(errors).toEqual([]);
      } finally {
        await page.close();
      }
    },
    120_000
  );

  it('keep a survival curve on its own scale, and name lines in the key when time runs backwards', async () => {
    const { page, show, errors } = await stage();
    const picture = async (name: string, look?: unknown) => {
      await show({ ...KINDS[name], ...(look === undefined ? {} : { look }) });
      return (await page.locator(PLOT).screenshot()).toString('base64');
    };
    const words = () =>
      page.evaluate((plot) => {
        const said = (nodes: Iterable<Element>) => [...nodes].map((node) => node.textContent);
        return {
          plot: said(document.querySelectorAll(`${plot} text`)),
          key: said(document.querySelectorAll('.br-figure__key button')),
        };
      }, PLOT);
    try {
      const plain = await picture('survival curve');
      for (const look of [{ y: { log: true } }, { x: { log: true } }])
        expect((await picture('survival curve', look)) === plain, JSON.stringify(look)).toBe(true);
      for (const name of ['survival curve', 'line']) {
        await show(KINDS[name]);
        const ends = await words();
        expect(ends.key, name).toEqual([]);
        await show({ ...KINDS[name], look: { x: { reverse: true } } });
        const backwards = await words();
        expect(backwards.key.length, name).toBeGreaterThan(1);
        for (const series of backwards.key) {
          expect(ends.plot, name).toContain(series);
          expect(backwards.plot, name).not.toContain(series);
        }
        expect(await faults(page), name).toEqual([]);
      }
      expect(errors).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);
});
