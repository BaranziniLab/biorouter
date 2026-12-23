// @vitest-environment node
/**
 * Plots drawn by the page in Chromium.
 *
 * Every case in `plot-cases.json` is drawn by `plot-page.js` over the shared figure page, light and
 * dark, at 760 and 360 px, with the bundled font. What the page says it drew must be what the dry run
 * said at that width (the receipt the model read), and every problem the page finds must be in the
 * receipt. Then the drawing itself: no word cut at the edge, no two flat words on each other, no
 * place that is not a number, and no error. `plotKit.test.ts` checks the same cases with no DOM.
 *
 * That check over every case is in the `plotCases*` files (`plot.browser.kit.ts`). Here is the rest:
 * the names at the ends of lines, looks, and custom figures.
 */
import { describe, expect, it } from 'vitest';
import { browser, HOST, settle } from './plot.browser.kit';
import {
  type Case,
  CASES,
  customDocumentOf,
  documentOf,
  json,
  kit,
  L,
  run,
} from './plot.browser.pages';

describe.skipIf(!browser)('plots drawn by the page', () => {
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
