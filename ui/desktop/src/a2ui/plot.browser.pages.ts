/**
 * The pages of the plots, as Rust writes them, and the dry run each is held to. No browser here:
 * `plot.browser.kit.ts` draws these.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import {
  figureCore,
  type FigureStyle,
} from '../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../../..');
const FIGURE = resolve(ROOT, 'crates/biorouter-mcp/src/autovisualiser/figure');
const lib = (name: string) => readFileSync(resolve(FIGURE, name), 'utf8').trim();
const font = (name: string) =>
  readFileSync(resolve(ROOT, `ui/desktop/public/fonts/files/${name}.woff2`)).toString('base64');

/** JSON that is safe inside a script element, as Rust's `js_data` writes it. */
export const json = (value: unknown) =>
  JSON.stringify(value ?? null)
    .replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');
/** A module's text as the page runs it: the same transform `common.rs` applies. */
const plain = (text: string, name: string) => text.replace(`export const ${name}`, `const ${name}`);

export interface Case {
  name: string;
  data: { title?: string; caption?: string; script?: string };
  receipt: string;
}
interface Dry {
  drawn: boolean;
  problems: string[];
  widths?: { width: number; text: string; said: string[] }[];
}
type Run = (script: string, names: string[], values: unknown[]) => void;

export const CASES = JSON.parse(lib('plot-cases.json')) as Case[];

// The dry run, as `plotKit.test.ts` runs it: the font's own widths at the page's text sizes.
const S = JSON.parse(lib('figure-style.json')) as FigureStyle;
const FW = JSON.parse(lib('font-widths.json')) as {
  unitsPerEm: number;
  missing: number;
  widths: Record<string, number>;
};
const C = figureCore(
  S,
  (text: string, size: number) =>
    ([...String(text)].reduce((sum, c) => sum + (FW.widths[c] ?? FW.missing), 0) * size) /
    FW.unitsPerEm
);
const { plotKit } = (await import(
  /* @vite-ignore */ pathToFileURL(resolve(FIGURE, 'plot.mjs')).href
)) as {
  plotKit: (
    C: unknown,
    S: FigureStyle,
    LW: unknown
  ) => { dry(data: unknown, run: Run, options: { L: unknown }): Dry };
};
export const kit = plotKit(C, S, JSON.parse(lib('look-words.json')));
const SHADOW = ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource', 'importScripts'];
export const run: Run = (script, names, values) => {
  const code = `(function(${SHADOW.join(',')}){return function(${names.join(',')}){"use strict";\n${script}\n}})()`;
  const body = new vm.Script(code, { filename: 'figure-script.js' }).runInThisContext() as (
    ...args: unknown[]
  ) => void;
  body(...values);
};
export const L = C.look('parchment', 'light');

const FACES = ['normal', 'italic']
  .map(
    (style) =>
      `@font-face{font-family:"Schibsted Grotesk";font-style:${style};font-weight:400 900;` +
      `src:url(data:font/woff2;base64,${font(`schibsted-grotesk-latin-wght-${style}`)}) format("woff2")}`
  )
  .join('');
/** The figure page every figure runs: the style, the look words, the core, the look layer, the page side and its css. */
const FIGURE_RUNTIME = [
  `window.__BR_VIZ_STYLE__=${json(S)};`,
  `window.__BR_VIZ_LOOK_WORDS__=${json(JSON.parse(lib('look-words.json')))};`,
  plain(lib('figure-core.mjs'), 'figureCore'),
  plain(lib('look.mjs'), 'lookLayer'),
  lib('figure.js'),
  `document.head.append(Object.assign(document.createElement('style'),{textContent:${json(lib('figure.css'))}}));`,
].join('\n');
/** The figure page with the plot kit and its page side after it, as the plot template has them. */
const RUNTIME = [
  FIGURE_RUNTIME,
  plain(lib('plot.mjs'), 'plotKit'),
  plain(lib('plot-page.js'), 'plotPage'),
].join('\n');
const PLOT_ADAPTERS = Object.fromEntries(
  Object.entries(JSON.parse(lib('look-adapters.json')) as Record<string, unknown>).filter(
    ([kind]) => kind.startsWith('plot.')
  )
);
const POLICY =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; " +
  "font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'";

/**
 * One plot's document. It is drawn in the side panel's place, whose text sizes step with the width
 * as the dry run's do (18 px at 760, 15 at 360); in a chat every width draws at 15.
 */
export const documentOf = (data: Case['data'], mode: 'light' | 'dark', look?: unknown) =>
  `<!doctype html><html lang="en"><head><meta charset="utf-8">` +
  `<meta http-equiv="Content-Security-Policy" content="${POLICY}"><style>${FACES}</style><script>` +
  `window.__BR_VIZ_HOST_THEME__='${mode}';window.__BR_VIZ_HOST_FAMILY__='parchment';` +
  `window.__BR_VIZ_HOST_PLACE__='panel';window.__BR_VIZ_TEXT__=${json({ caption: data.caption })};` +
  // A look is read through the plot's own entries in look-adapters.json, as the Rust side gives them.
  (look
    ? `window.__BR_VIZ_LOOK_ADAPTERS__=${json(PLOT_ADAPTERS)};window.__BR_VIZ_LOOK__=${json(look)};`
    : `window.__BR_VIZ_LOOK_ADAPTERS__={};`) +
  `\n${RUNTIME}</script></head>` +
  `<body><main class="fig"><div id="figure"></div></main>` +
  `<script>BioRouterViz.guard(()=>plotPage(document.getElementById('figure'),${json(data)}));</script>` +
  `</body></html>`;

/** A custom figure's document, as Rust fills `custom_template.html`: in a chat, where every width draws at 15 px. */
export const customDocumentOf = (
  data: { title?: string; caption?: string; html: string; script: string },
  mode: 'light' | 'dark'
) =>
  readFileSync(resolve(FIGURE, '../templates/custom_template.html'), 'utf8')
    .replace(
      '{{ASSETS}}',
      () =>
        `<meta http-equiv="Content-Security-Policy" content="${POLICY}"><style>${FACES}</style>` +
        `<script>window.__BR_VIZ_HOST_THEME__='${mode}';window.__BR_VIZ_HOST_FAMILY__='parchment';` +
        `window.__BR_VIZ_HOST_PLACE__='chat';</script>`
    )
    .replace(
      '{{FIGURE}}',
      () =>
        `window.__BR_VIZ_TEXT__=${json({ title: data.title, caption: data.caption })};` +
        `window.__BR_VIZ_LOOK_ADAPTERS__={};\n${FIGURE_RUNTIME}`
    )
    .replace('{{CUSTOM_DATA}}', () => json({ html: data.html, script: data.script }));
