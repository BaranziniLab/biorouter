/** @vitest-environment node */
/**
 * Two things keep a sheet's or a notebook output's own markup from running in a frame that lets
 * Biorouter's script run: the frame's policy (`buildFrameDocument` with `inert`), and the cleaning
 * (`inertHtml`, `inertMarkup`). Markup read, written as text and read again by the frame can come to
 * life in between, which only a browser shows, so each trick is drawn in a real frame, once as it
 * came and once behind each of the two alone. Either must hold by itself.
 */
import { readFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser } from '@playwright/test';
import { build, type Plugin } from 'esbuild';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const HOST = 'http://inert-html.test/';
const RUN = "parent.postMessage('RAN','*')";
const IMG = `<img src=x onerror=${RUN}>`;

const TRICKS: Record<string, string> = {
  handler: `<img src=x onerror="${RUN}">`,
  script: `<script>${RUN}</script>`,
  toggled: `<details open ontoggle="${RUN}">x</details>`,
  animated: `<svg><animate onbegin="${RUN}" attributeName="x" dur="1s"/></svg>`,
  // Text to one reader and markup to the other.
  noscript: `<noscript><p title="</noscript>${IMG}"></p></noscript>`,
  noembed: `<noembed><p title="</noembed>${IMG}"></p></noembed>`,
  noframes: `<noframes><p title="</noframes>${IMG}"></p></noframes>`,
  xmp: `<xmp><p title="</xmp>${IMG}"></p></xmp>`,
  plaintext: `<svg><plaintext>${IMG}`,
  'a style in a drawing': `<svg><style>${IMG}</style></svg>`,
  'a style closed in a title': `<svg></p><style><a id="</style>${IMG}">`,
  'a style in a description': `<svg><desc><style><a title="</style>${IMG}"></a></style></desc></svg>`,
  'a title in a drawing': `<svg><title><style><p title="</style>${IMG}">`,
  'a comment that ends early': `<!-->${IMG}-->`,
  'a comment closed by a bang': `<!-- --!>${IMG} -->`,
  'forms in math': `<form><math><mtext></form><form><mglyph><style></math>${IMG}`,
  'a comment in math': `<math><mtext><table><mglyph><style><!--</style><img title="--&gt;&lt;img src=1 onerror=${RUN}&gt;">`,
  template: `<template>${IMG}</template>`,
  'a script link': `<a href="javascript:${RUN}">x</a>`,
  // The page's own tags, which a frame's policy is written beside.
  'a tag closed in a value': `<html data-x=">"><script>${RUN}</script>`,
};
// What a table moves out of itself changes which language its neighbours are read in, so a style is
// words in the first reading and markup in the second.
for (const text of ['mtext', 'mi', 'mo', 'mn', 'ms']) {
  for (const own of ['mglyph', 'malignmark']) {
    TRICKS[`${own} in ${text}`] = `<math><${text}><table><${own}><style>${IMG}`;
    TRICKS[`${own} in ${text}, nested`] =
      `<math><${text}><table><${own}><style><math><${text}><table><${own}><style>${IMG}`;
  }
}
for (const inside of ['foreignObject', 'desc', 'title']) {
  TRICKS[`a table in ${inside}`] = `<svg><${inside}><table><svg><style>${IMG}`;
  TRICKS[`math in ${inside}`] =
    `<svg><${inside}><math><mtext><table><mglyph><style>${IMG}</style></${inside}></svg>`;
}

const launch = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // try the next build
    }
  }
  return null;
};

const inlineAssets: Plugin = {
  name: 'inline-assets',
  setup(api) {
    api.onResolve({ filter: /\?url&inline$/ }, ({ path, resolveDir }) => ({
      path: resolve(resolveDir, path.replace(/\?.*$/, '')),
      namespace: 'inline',
    }));
    api.onLoad({ filter: /.*/, namespace: 'inline' }, async ({ path }) => ({
      contents: await readFile(path),
      loader: 'dataurl',
    }));
  },
};

describe('markup a document brought with it', () => {
  let browser: Browser | null = null;
  let script = '';

  beforeAll(async () => {
    browser = await launch();
    if (!browser) {
      // This is the proof that the two frames are safe, so it may not pass by not running.
      if (process.env.CI) throw new Error('No Chromium found for the inert markup tests.');
      return console.warn('No Chromium found: skipping the inert markup tests.');
    }
    const bundle = await build({
      stdin: {
        contents: `import { inertHtml, inertMarkup } from './inertHtml';
          import { buildFrameDocument } from './frameDocument';
          const LOOSE = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:";
          const page = (inside) => '<!doctype html><html><head><meta charset="utf-8"></head><body><div class="output">' + inside + '</div></body></html>';
          const loose = (html) => html.replace('<head>', '<head><meta http-equiv="Content-Security-Policy" content="' + LOOSE + '">');
          const look = { mode: 'light', family: 'parchment', scale: 1, place: 'panel' };
          window.drawn = {
            'as it came': (source) => loose(page(source)),
            'the policy alone': (source) => buildFrameDocument({ html: page(source), host: look, inert: true }).srcDoc,
            'the cleaning alone': (source) => {
              const own = inertHtml(source);
              return loose(inertMarkup(inertHtml(page(own.head.innerHTML + own.body.innerHTML))));
            },
          };`,
        loader: 'tsx',
        resolveDir: dirname(fileURLToPath(import.meta.url)),
      },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      define: { 'process.env.NODE_ENV': '"test"' },
      plugins: [inlineAssets],
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 60_000);

  it('runs nothing in the frame it is drawn in', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await browser.newPage();
    try {
      await page.route('**/*', (route) =>
        route.request().url() === HOST
          ? route.fulfill({ contentType: 'text/html', body: '<!doctype html><body></body>' })
          : route.abort()
      );
      await page.goto(HOST);
      await page.addScriptTag({ content: script });
      const drawn = (how: string) =>
        page.evaluate(
          async ([tricks, way]) => {
            const host = window as unknown as {
              drawn: Record<string, (source: string) => string>;
            };
            const ran = new Set<string>();
            const reported = new Set<string>();
            await Promise.all(
              Object.entries(tricks).map(
                ([name, source]) =>
                  new Promise<void>((done) => {
                    const frame = document.createElement('iframe');
                    frame.setAttribute('sandbox', 'allow-scripts allow-downloads');
                    window.addEventListener('message', (event) => {
                      if (event.source !== frame.contentWindow) return;
                      if (event.data === 'RAN') ran.add(name);
                      if (event.data?.type === 'biorouter-preview-size') reported.add(name);
                    });
                    // What was drawn has had its turn: a broken picture's error, a toggle, a first tick.
                    frame.onload = () => setTimeout(done, 500);
                    frame.srcdoc = host.drawn[way](source);
                    document.body.append(frame);
                  })
              )
            );
            document.body.replaceChildren();
            return { ran: [...ran].sort(), reported: reported.size };
          },
          [TRICKS, how] as const
        );
      // The instrument: these do run where nothing is taken out.
      expect((await drawn('as it came')).ran).toEqual(
        expect.arrayContaining(['handler', 'script', 'noscript', 'xmp', 'a style in a drawing'])
      );
      // And what Biorouter writes into the frame does, so its text can be asked about and copied.
      expect(await drawn('the policy alone')).toEqual({
        ran: [],
        reported: Object.keys(TRICKS).length,
      });
      expect((await drawn('the cleaning alone')).ran).toEqual([]);
    } finally {
      await page.close();
    }
  }, 120_000);
});
