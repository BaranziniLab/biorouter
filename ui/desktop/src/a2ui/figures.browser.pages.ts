/**
 * The pages of the HTML figures, as Rust writes them, and the two long lists of drawings that
 * several files check between them. No browser here: `figures.browser.kit.ts` draws these.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const MCP = resolve(
  dirname(fileURLToPath(import.meta.url)),
  '../../../../crates/biorouter-mcp'
);
export const read = (path: string) =>
  readFileSync(resolve(MCP, 'src/autovisualiser', path), 'utf8').trim();
export const library = (name: string) => `<script>${read(`templates/assets/${name}`)}</script>`;

/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
export const json = (value: unknown) =>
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
export const RUNTIME = [
  STYLE,
  `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(read('figure/look-words.json')))};`,
  CORE,
  read('figure/look.mjs').replace('export const lookLayer', 'const lookLayer'),
  PAGE,
  CSS,
].join('\n');
/** The runtime as it was before the look layer, which a figure with no look must still match. */
export const BEFORE = [STYLE, CORE, PAGE, CSS].join('\n');

/** What one figure's `{{FIGURE}}` becomes: its words, its kind's adapter entries, its look. */
export const figureScript = (kind: string, words: Words, look?: unknown, runtime = RUNTIME) =>
  [
    `window.__BR_VIZ_TEXT__=${unbraced(json(words))};`,
    runtime === RUNTIME && `window.__BR_VIZ_LOOK_ADAPTERS__=${unbraced(json(adaptersOf(kind)))};`,
    runtime === RUNTIME && look !== undefined && `window.__BR_VIZ_LOOK__=${unbraced(json(look))};`,
    runtime,
  ]
    .filter(Boolean)
    .join('\n');

export const DIAGRAMS = [
  'class_diagram',
  'er_diagram',
  'flowchart',
  'gantt',
  'mermaid',
  'mindmap',
  'sequence',
  'state_diagram',
];

export type Example = {
  name: string;
  kind: string;
  template: string;
  data: unknown;
  page: unknown;
};

/** The examples whose template already draws with the shared script. */
export const EXAMPLES: Example[] = readdirSync(resolve(MCP, 'tests/fixtures/figures'))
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
export const librariesOf = ({ kind, template }: Example) => {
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

export type Host = {
  mode?: 'light' | 'dark';
  scale?: number;
  place?: 'chat' | 'panel' | 'page';
  family?: string;
  inReport?: boolean;
  /** Quick looks by name, or the person's own look as an object. */
  look?: unknown[];
};
export type Words = { title?: string; caption?: string };

/** What the app writes ahead of a figure's own document. */
export const hostScript = ({ mode, scale, place, family, inReport, look }: Host) =>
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
export const wordsOf = (data: unknown): Words => {
  const { title, subtitle, caption } = (data ?? {}) as Words & { subtitle?: string };
  const said = [subtitle && caption && !/[.!?:;,]$/.test(subtitle) ? `${subtitle}.` : subtitle];
  return { title, caption: [...said, caption].filter(Boolean).join(' ') || undefined };
};

/** The frame a custom view draws in, as Rust puts it after the view's own styles (`CUSTOM_FRAME`). */
const CUSTOM_FRAME = /const CUSTOM_FRAME: &str = "([^"]*)";/.exec(read('tools_custom.rs'))![1];

export const documentOf = (example: Example, host: Host, look?: unknown, runtime = RUNTIME) => {
  const words = wordsOf(example.data);
  return example.template
    .replace('{{ASSETS}}', () => hostScript(host) + librariesOf(example))
    .replace('{{FIGURE}}', () => figureScript(example.kind, words, look, runtime))
    .replace(/\{\{TITLE\}\}/g, () => words.title ?? 'Figure')
    .replace('{{CUSTOM_FRAME}}', () => CUSTOM_FRAME)
    .replace(/\{\{[A-Z]+_(?:DATA|CODE)\}\}/, () => json(example.page));
};

/** A page with its own body script, for the checks of the shared script itself. */
export const pageOf = (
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

type Drawing = { kind: string; payload: unknown; script: string };
/**
 * Drawings as a redrawn template writes them: each names its kind and payload once with `useLook`,
 * gives every mark its payload index `i`, and between them they reach every helper a template draws
 * with (a key, names along an axis, bars, points named beside them, thresholds, line ends, an area).
 */
export const DRAWINGS: Record<string, Drawing> = {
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
export const drawingOf = (name: string, host: Host, look?: unknown, runtime = RUNTIME) => {
  const { kind, payload, script } = DRAWINGS[name];
  return pageOf(`const P = ${json(payload)};\n${script}`, host, {}, { kind, look, runtime });
};

/** Every example, the Mermaid ones first: each loads 3.5 MB, so the files take turns at them. */
export const FIT_CASES = [
  ...EXAMPLES.filter(({ kind }) => DIAGRAMS.includes(kind)),
  ...EXAMPLES.filter(({ kind }) => !DIAGRAMS.includes(kind)),
];

/** Every example and every drawing, light and dark, in the same order. */
export const NO_LOOK_CASES = [
  ...FIT_CASES.map((example) => ({
    name: example.name,
    draw: (look: unknown, runtime: string, host: Host) => documentOf(example, host, look, runtime),
  })),
  ...Object.keys(DRAWINGS).map((name) => ({
    name,
    draw: (look: unknown, runtime: string, host: Host) => drawingOf(name, host, look, runtime),
  })),
].flatMap((one) => (['light', 'dark'] as const).map((mode) => ({ ...one, mode })));
