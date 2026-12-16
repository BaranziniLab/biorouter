// @vitest-environment node
/**
 * Plots drawn by the page in Chromium.
 *
 * Every case in `plot-cases.json` is drawn by `plot-page.js` over the shared figure page, light and
 * dark, at 760 and 360 px, with the bundled font. What the page says it drew must be what the dry run
 * said at that width (the receipt the model read), and every problem the page finds must be in the
 * receipt. Then the drawing itself: no word cut at the edge, no two flat words on each other, no
 * place that is not a number, and no error. `plotKit.test.ts` checks the same cases with no DOM.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, describe, expect, it } from 'vitest';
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
const json = (value: unknown) =>
  JSON.stringify(value ?? null)
    .replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');
/** A module's text as the page runs it: the same transform `common.rs` applies. */
const plain = (text: string, name: string) => text.replace(`export const ${name}`, `const ${name}`);

interface Case {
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

const CASES = JSON.parse(lib('plot-cases.json')) as Case[];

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
const kit = plotKit(C, S, JSON.parse(lib('look-words.json')));
const SHADOW = ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource', 'importScripts'];
const run: Run = (script, names, values) => {
  const code = `(function(${SHADOW.join(',')}){return function(${names.join(',')}){"use strict";\n${script}\n}})()`;
  const body = new vm.Script(code, { filename: 'figure-script.js' }).runInThisContext() as (
    ...args: unknown[]
  ) => void;
  body(...values);
};
const L = C.look('parchment', 'light');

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
const documentOf = (data: Case['data'], mode: 'light' | 'dark', look?: unknown) =>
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
const customDocumentOf = (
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
    'No Playwright Chromium build found, so the plot tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
afterAll(async () => {
  await browser?.close();
}, 120_000);

const HOST = 'http://plot.test/';

/** Fonts in, and four frames for the page's own measure and redraw. */
const settle = (page: Page) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    for (let i = 0; i < 4; i += 1) await new Promise((next) => requestAnimationFrame(next));
  });

/** What the page said, and what is wrong with its drawing, in words. */
const reading = (page: Page) =>
  page.evaluate(() => {
    const faults: string[] = [];
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth) faults.push(`scrolls sideways to ${root.scrollWidth}`);
    const svg = document.querySelector('.fig-plot > svg');
    const note = document.querySelector('.fig-note');
    const view = window as unknown as { __told?: string; __said?: string[] };
    // The words `figure()` moved inside the frame because they ran past its edge.
    const movedIn = (
      (svg as (SVGSVGElement & { moved?: { text: string }[] }) | null)?.moved ?? []
    ).map((m) => m.text);
    if (svg) {
      const edge = svg.getBoundingClientRect();
      const words = [...svg.querySelectorAll('text')]
        .filter(
          (t) =>
            !!t.textContent?.trim() &&
            !t.closest('[aria-hidden=true][data-off]') &&
            getComputedStyle(t).opacity !== '0' &&
            getComputedStyle(t).visibility !== 'hidden'
        )
        .map((t) => ({
          text: t.textContent!,
          box: t.getBoundingClientRect(),
          // A turned word's box is its whole em box on its side; only flat words are compared.
          flat: !/rotate/.test(t.getAttribute('transform') ?? ''),
        }));
      // A flat word's box is its letters across: past the frame by more than a pixel and a half, a letter is cut.
      for (const { text, box, flat } of words)
        if (box.left < edge.left - (flat ? 1.5 : 4) || box.right > edge.right + (flat ? 1.5 : 4))
          faults.push(`cut: ${text}`);
      words.forEach((a, i) =>
        words.slice(0, i).forEach((b) => {
          if (!a.flat || !b.flat) return;
          // A line box is taller than its letters: 3 px of it at the top and the bottom is air.
          if (
            a.box.left < b.box.right - 1 &&
            a.box.right > b.box.left + 1 &&
            a.box.top + 3 < b.box.bottom - 3 &&
            a.box.bottom - 3 > b.box.top + 3
          )
            faults.push(`touch: "${a.text}" "${b.text}"`);
        })
      );
      const places = '[d*="NaN"],[x*="NaN"],[y*="NaN"],[cx*="NaN"],[cy*="NaN"],[width*="NaN"]';
      if (svg.querySelector(places)) faults.push('a place that is not a number');
    }
    return {
      faults,
      movedIn,
      told: view.__told ?? null,
      said: view.__said ?? [],
      note: note
        ? [
            note.querySelector('strong')?.textContent ?? '',
            note.querySelector('span')?.textContent ?? '',
          ]
        : null,
    };
  });

/** A receipt less its problems: "Drawn: 4 bars, 5 points." and its controls. */
const head = (text: string, said: string[]) =>
  said.length ? text.slice(0, text.length - said.join(' ').length - 1) : text;

/**
 * The page measures its words with the browser's own font, the dry run with the font's table, and
 * the two differ by a fraction of a pixel ("Scan: stable" is 102.05 px in Chrome, 101.86 px by the
 * table, at 18 px). A name on the edge of room can then have a place in one and not the other.
 * Such a sentence is allowed when the receipt says the same of the same items at its other width:
 * the model was told those names may read on hover. Anything else the page finds must be in it.
 * No case needs it now: C6a's name at 760 px, once put down to this, came from the dry run placing
 * names at 15 px where the panel draws 18 (the scene now carries its size).
 */
const namedElsewhere = (said: string, problems: string[]) => {
  const parts = (sentence: string) => {
    const found = /^(?:At \d+px )?(.*?): (.*)\.$/.exec(sentence);
    // "1 name ... reads" and "2 names ... read" are one kind of sentence.
    const kind = found?.[1].replace(/\d+/g, '#').replace(/(\w)s\b/g, '$1');
    return found ? { kind, items: found[2].split(', ') } : null;
  };
  const page = parts(said);
  return (
    !!page &&
    problems.some((problem) => {
      const told = parts(problem);
      // A list cut short ("GENE6, GENE8 and 16 more") stands for every name it leaves out.
      const cut = !!told && /and \d+ more$/.test(told.items[told.items.length - 1]);
      return (
        !!told &&
        told.kind === page.kind &&
        page.items.every((item) => cut || told.items.includes(item))
      );
    })
  );
};
/** The sentences the page said and the receipt did not, each allowed by `namedElsewhere`. */
const moved: string[] = [];
afterAll(() => {
  if (moved.length)
    console.info(
      `Said by the page at one width, by the receipt at the other:\n${moved.join('\n')}`
    );
});

describe.skipIf(!browser)('plots drawn by the page', () => {
  it.each(CASES.map((c) => [c.name, c] as const))(
    '%s says and draws what its receipt says',
    async (_name, c) => {
      const dry = kit.dry(c.data, run, { L });
      for (const mode of ['light', 'dark'] as const) {
        const page = await browser!.newPage({ viewport: { width: 776, height: 600 } });
        const errors: string[] = [];
        page.on('pageerror', (error) => errors.push(error.message));
        page.on('console', (message) => {
          if (message.type() === 'error') errors.push(message.text());
        });
        try {
          const html = documentOf(c.data, mode);
          await page.route(HOST, (route) =>
            route.fulfill({ contentType: 'text/html', body: html })
          );
          await page.goto(HOST);
          for (const width of [760, 360]) {
            // The figure's own column is the page less its 8 px margins.
            await page.setViewportSize({ width: width + 16, height: 600 });
            await settle(page);
            const at = `${mode} ${width}px`;
            const seen = await reading(page);
            expect(errors, at).toEqual([]);
            if (!dry.drawn && !dry.widths) {
              // Refused before anything was placed: the page shows the receipt's own sentence.
              expect(seen.note, at).not.toBeNull();
              expect(c.receipt.startsWith(seen.note!.join(' ')), at).toBe(true);
              continue;
            }
            const want = dry.widths!.find((w) => w.width === width)!;
            // What was drawn is counted the same: the words before the problems.
            expect(head(seen.told ?? '', seen.said), at).toBe(head(want.text, want.said));
            for (const said of seen.said)
              if (!dry.problems.includes(said)) {
                expect(namedElsewhere(said, dry.problems), `${at}: ${said}`).toBe(true);
                moved.push(`${c.name} ${at}: ${said}`);
              }
            // Two words the receipt names as touching are the case's own flaw (C2a keeps one on purpose).
            const faults = seen.faults.filter((fault) => {
              const pair = /^touch: (".*") (".*")$/.exec(fault);
              return !pair || !(c.receipt.includes(pair[1]) && c.receipt.includes(pair[2]));
            });
            expect(faults, at).toEqual([]);
            // A word moved inside the frame is one the receipt said runs past an edge.
            for (const text of seen.movedIn)
              expect(c.receipt, `${at}: ${text}`).toContain(`"${text}" runs past`);
          }
        } finally {
          await page.close();
        }
      }
    },
    90_000
  );

  // The page asks the plot's own scene whether the names fit at the ends, at each width; with a key
  // drawn whenever they do not, a line is never left without its name.
  it.each([
    ['end-names-wide', 760, []],
    ['end-names-wide', 360, ['Weekly dose, then monthly', 'Biweekly dose, then monthly']],
    ['end-name-on-points', 760, ['Treated', 'Control']],
    ['end-name-on-points', 360, ['Treated', 'Control']],
  ] as const)('%s at %spx draws a key of %j', async (name, width, keyed) => {
    const c = CASES.find((one) => one.name === name)!;
    const page = await browser!.newPage({ viewport: { width: width + 16, height: 600 } });
    try {
      const html = documentOf(c.data, 'light');
      await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
      await page.goto(HOST);
      await settle(page);
      const shown = await page.evaluate(() => ({
        key: [...document.querySelectorAll('.fig-key li, .fig-key [data-name], .fig-key span')]
          .map((node) => node.textContent?.trim() ?? '')
          .filter(Boolean),
        keys: document.querySelectorAll('.fig-key').length,
        words: [...document.querySelectorAll('.fig-plot > svg text')].map((t) => t.textContent),
      }));
      expect(shown.keys).toBe(keyed.length ? 1 : 0);
      for (const line of keyed) expect(shown.key.join(' | ')).toContain(line);
      const ends = keyed.length ? [] : ['Weekly dose, then monthly', 'Biweekly dose, then monthly'];
      for (const line of ends) expect(shown.words).toContain(line);
    } finally {
      await page.close();
    }
  });

  /** One case drawn in light and dark at both widths, with its look or without, and read by `see`. */
  const drawn = async <T>(name: string, withLook: boolean, see: () => T) => {
    const c = CASES.find((one) => one.name === name)! as Case & { data: { look?: unknown } };
    const out: { at: string; seen: T }[] = [];
    for (const mode of ['light', 'dark'] as const) {
      const page = await browser!.newPage({ viewport: { width: 776, height: 600 } });
      try {
        const html = documentOf(c.data, mode, withLook ? c.data.look : undefined);
        await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
        await page.goto(HOST);
        for (const width of [760, 360]) {
          await page.setViewportSize({ width: width + 16, height: 600 });
          await settle(page);
          out.push({ at: `${mode} ${width}px`, seen: await page.evaluate(see) });
        }
      } finally {
        await page.close();
      }
    }
    return out;
  };

  it('fades the points a layer gives an opacity', async () => {
    const seen = await drawn('opacity-on-a-crowd', false, () =>
      [...document.querySelectorAll('.fig-plot > svg circle[data-s]')].map((c) =>
        c.getAttribute('opacity')
      )
    );
    for (const { at, seen: opacities } of seen) {
      expect(opacities.length, at).toBe(80);
      expect(new Set(opacities), at).toEqual(new Set(['0.45']));
    }
  });

  it('draws a look\'s grid, and takes the numbers off the bars for labels "none"', async () => {
    const hair = () =>
      [...document.querySelectorAll('.fig-plot > svg path')].filter(
        (p) =>
          /^M[\d.]+ [\d.]+[HV][\d.]+$/.test(p.getAttribute('d') ?? '') &&
          p.getAttribute('stroke-width') === '1'
      ).length;
    const plain = await drawn('look-grid-on-points', false, hair),
      grid = await drawn('look-grid-on-points', true, hair);
    for (const [i, { at, seen }] of grid.entries())
      expect(seen, at).toBeGreaterThan(plain[i].seen + 4);
    const values = () =>
      [...document.querySelectorAll('.fig-plot > svg text')].map((t) => t.textContent);
    for (const { at, seen } of await drawn('look-labels-none-on-bars', false, values))
      expect(seen, at).toContain('30.8');
    for (const { at, seen } of await drawn('look-labels-none-on-bars', true, values))
      expect(seen, at).not.toContain('30.8');
  });

  /** Each word of the plot's drawing that runs past its frame, and the words `figure()` moved inside it. */
  const pastTheFrame = () => {
    const svg = document.querySelector('.fig-plot > svg') as SVGSVGElement & {
      moved?: { text: string }[];
    };
    const edge = svg.getBoundingClientRect();
    return {
      past: [...svg.querySelectorAll('text')]
        .filter((t) => {
          // A turned word's box is its em box on its side, wider than its letters; only flat words are compared.
          const box = t.getBoundingClientRect(),
            flat = Math.abs(t.getCTM()?.b ?? 0) < 1e-3;
          return flat && box.width && (box.right > edge.right + 0.5 || box.left < edge.left - 0.5);
        })
        .map((t) => t.textContent),
      moved: (svg.moved ?? []).map((m) => m.text),
    };
  };

  it('names lines that end together whole at their ends, at every width', async () => {
    // Moved apart, the names start 16 px past the plot: the kit keeps that room beside it.
    for (const { at, seen } of await drawn('names-at-ends-that-meet', false, pastTheFrame))
      expect(seen, at).toEqual({ past: [], moved: [] });
  });

  it('says at each width what the receipt says of the names that read on hover', async () => {
    // At 760 px the panel draws 18 px, and one of C6a's names has no free place at that size.
    const want = kit.dry(CASES.find((one) => one.name === 'C6a')!.data, run, { L });
    const said = await drawn('C6a', false, () => (window as { __said?: string[] }).__said ?? []);
    for (const { at, seen } of said)
      expect(seen, at).toEqual(want.widths!.find((w) => at.endsWith(` ${w.width}px`))!.said);
    expect(said.find(({ at }) => at === 'light 760px')!.seen).toEqual([
      'At 760px 1 name had no free place and reads on hover: Scan: stable.',
    ]);
  });
});

describe.skipIf(!browser)('a custom figure drawn by the page', () => {
  /** A survival plot that writes each arm's name 6 px past the plot's right edge, where `axes` left no room. */
  const ends = (names: [string, string]) => ({
    title: 'Treatment keeps more patients event free',
    caption: 'Kaplan-Meier estimate, 120 patients a group.',
    html: '<div id="plot"></div>',
    script: `const V = BioRouterViz, plot = document.getElementById('plot');
const months = [0, 6, 12, 18, 24], arms = [[${json(names[0])}, [1, 0.86, 0.74, 0.66, 0.6]], [${json(names[1])}, [1, 0.78, 0.58, 0.46, 0.38]]];
V.figure(plot, {
  height: 300,
  draw(svg, size) {
    const a = V.axes(svg, { ...size, x: { domain: [0, 24], title: 'Time (Months)' }, y: { domain: [0, 1], title: 'Event free (Share)' } });
    const color = V.colors(arms.map(([n]) => n));
    arms.forEach(([name, s], i) => V.el(svg, 'path', { d: months.map((m, j) => (j ? 'L' : 'M') + a.x(m) + ' ' + a.y(s[j])).join(''), stroke: V.lineOf(color[i]), 'stroke-width': 2, fill: 'none', 'data-s': i }));
    arms.forEach(([name, s], i) => V.write(svg, name, { x: a.plot.right + 6, y: a.y(s.at(-1)) + size.size * 0.35, 'font-size': size.size, fill: V.lineOf(color[i]) }));
    return arms.flatMap(([name, s], i) => months.map((m, j) => ({ x: a.x(m), y: a.y(s[j]), r: 3, s: i, value: Math.round(s[j] * 100) + '%', name: name + ', month ' + m })));
  },
});`,
  });
  /** The figure at a width: the words past its frame, the words moved inside, and what the page told the chat. */
  const shown = async (data: ReturnType<typeof ends>, mode: 'light' | 'dark', width: number) => {
    const page = await browser!.newPage({ viewport: { width: width + 16, height: 600 } });
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));
    try {
      const html = customDocumentOf(data, mode);
      await page.route(HOST, (route) => route.fulfill({ contentType: 'text/html', body: html }));
      await page.goto(HOST);
      // The page's own check runs 1.5 s after it draws; what it would send the chat is kept here.
      await page.evaluate(() => {
        const told: string[] = [];
        const viz = (window as unknown as { BioRouterViz: { flaw: (...said: string[]) => void } })
          .BioRouterViz;
        viz.flaw = (...said) => told.push(said.filter(Boolean).join(' | '));
        (window as unknown as { __flaws: string[] }).__flaws = told;
      });
      await page.waitForTimeout(1800);
      const seen = await page.evaluate(() => {
        const svg = document.querySelector('#figure svg') as SVGSVGElement & {
          moved?: { text: string }[];
        };
        const edge = svg.getBoundingClientRect();
        return {
          past: [...svg.querySelectorAll('text')]
            .filter((t) => {
              const box = t.getBoundingClientRect(),
                flat = Math.abs(t.getCTM()?.b ?? 0) < 1e-3;
              return (
                flat && box.width && (box.right > edge.right + 0.5 || box.left < edge.left - 0.5)
              );
            })
            .map((t) => t.textContent),
          moved: (svg.moved ?? []).map((m) => m.text),
          flaws: (window as unknown as { __flaws: string[] }).__flaws,
        };
      });
      return { ...seen, errors };
    } finally {
      await page.close();
    }
  };

  it('gives names written past the plot the room they need, at every width', async () => {
    for (const mode of ['light', 'dark'] as const)
      for (const width of [760, 360])
        expect(
          await shown(ends(['Treatment', 'Control']), mode, width),
          `${mode} ${width}px`
        ).toEqual({
          past: [],
          moved: [],
          flaws: [],
          errors: [],
        });
  });

  it('moves names too long for that room inside the drawing, and says which', async () => {
    const long = ends(['Treatment at the high dose', 'Control at the usual dose']);
    for (const mode of ['light', 'dark'] as const) {
      const seen = await shown(long, mode, 360);
      expect(seen.past, mode).toEqual([]);
      expect(seen.moved, mode).toEqual(['Treatment at the high dose', 'Control at the usual dose']);
      expect(seen.flaws, mode).toHaveLength(1);
      expect(seen.flaws[0], mode).toMatch(
        /^At 360px "Treatment at the high dose" and "Control at the usual dose" ran past the right edge of the drawing and were moved inside it; leave them room, as V\.axes\(svg, \{\.\.\.s, right: \d+, x, y\}\)\./
      );
      expect(seen.errors, mode).toEqual([]);
      // Wide enough, the same names have their room.
      expect(await shown(long, mode, 760), `${mode} 760px`).toMatchObject({
        past: [],
        moved: [],
        flaws: [],
      });
    }
  });
});
