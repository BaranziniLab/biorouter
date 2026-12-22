/**
 * The browser the HTML figures are drawn in, what is wrong with a drawing, and the two checks that
 * run over every figure. Those two take most of the time, so several files share each list: a
 * `figuresFit*` or `figuresNoLook*` file asks for its part. `figureParts.test.ts` holds the parts
 * to the whole list.
 */
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, describe, expect, it } from 'vitest';
import { partOf } from '../test/parts';
import {
  BEFORE,
  documentOf,
  FIT_CASES,
  type Host,
  NO_LOOK_CASES,
  RUNTIME,
  wordsOf,
} from './figures.browser.pages';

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
export const drawingFaults = (page: Page) =>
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
export const faults = async (page: Page) => [
  ...(await drawingFaults(page)),
  ...(await wordFaults(page)),
];

/** Where the frame checks pretend to live. Nothing is ever asked of the network. */
export const HOST = 'http://figure.test/';

export const browser = await launchChromium();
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

export type Show = (html: string) => Promise<unknown>;
/**
 * One page that shows one document after another. They are loaded from an address answered here,
 * not with `setContent`: that keeps the last document's globals, and Chrome 158 crashes when such
 * a page holds a frame.
 */
export const stage = async (width = 760): Promise<[Page, Show]> => {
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

export const settle = (page: Page | Frame) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    for (let i = 0; i < 4; i += 1) await new Promise((next) => requestAnimationFrame(next));
  });

/** Errors a page threw or logged, collected from now on. */
export const errorsOf = (page: Page) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  return errors;
};

/** One part of the examples, each at three widths, two text sizes and both modes. */
export const figuresFit = (part: number, parts: number) =>
  describe.skipIf(!browser)('HTML figures', () => {
    describe.each(partOf(FIT_CASES, part, parts))('$name', (example) => {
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

/** One part of the figures and drawings, each compared to the pixel with itself before looks. */
export const figuresNoLook = (part: number, parts: number) =>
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
    it.each(partOf(NO_LOOK_CASES, part, parts).map((c) => [c.name, c.mode, c] as const))(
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
