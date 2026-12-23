/**
 * The browser the plots are drawn in, and the check that runs over every case. That check takes
 * most of the time, so the `plotCases*` files share it: each asks for its part, and
 * `figureParts.test.ts` holds the parts to the whole list.
 */
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, describe, expect, it } from 'vitest';
import { partOf } from '../test/parts';
import { CASES, documentOf, kit, L, run } from './plot.browser.pages';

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
export const browser = await launchChromium();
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

export const HOST = 'http://plot.test/';

/** Fonts in, and four frames for the page's own measure and redraw. */
export const settle = (page: Page) =>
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

/** One part of the cases, each drawn in both modes at both widths and held to its receipt. */
export const plotCases = (part: number, parts: number) =>
  describe.skipIf(!browser)('plots drawn by the page', () => {
    it.each(partOf(CASES, part, parts).map((c) => [c.name, c] as const))(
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
  });
