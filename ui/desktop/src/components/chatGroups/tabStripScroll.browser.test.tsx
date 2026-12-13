// @vitest-environment node
/**
 * The chat tab strip scrolls, and a scroll stays where it was put (vision V1-R5-1, the strip's
 * D-32 ladder: shrink, then scroll, then the ▾).
 *
 * The strip is `overflow-x: auto`, but every scroll was pulled back to the offset that shows the
 * active tab within a frame or two. The strip's own scroll re-renders it (the scrolled-edge flags
 * flip in `useTabStripScrolledEdges`), and `ChatTabStrip` revealed the active tab on EVERY render,
 * so the reveal undid the scroll that caused the render: 10 tabs read back scrollLeft 451 50 ms
 * after being set to 0, and a strip 34px too wide shook between its two ends for as long as the
 * wheel ran. jsdom lays nothing out and fires no scroll for a write to `scrollLeft`, so the
 * real strip is bundled with esbuild, `styles/main.css` is compiled by Tailwind with the classes
 * the bundle uses (plus `chat-tabs.css`, which the strip imports), and Chromium scrolls it.
 */
import type { Page } from 'playwright';
import { describe, expect, it } from 'vitest';
import { STRIP, installStripBrowser } from './tabStrip.browser.fixture';

describe('a chat tab strip that overflows scrolls, and the scroll holds (V1-R5-1)', () => {
  const { open, available, settle } = installStripBrowser();

  const geometry = (page: Page) =>
    page.evaluate((s) => {
      const strip = document.querySelector<HTMLElement>(s)!;
      return {
        scrollLeft: strip.scrollLeft,
        overflow: strip.scrollWidth - strip.clientWidth,
        start: strip.hasAttribute('data-scrolled-start'),
        end: strip.hasAttribute('data-scrolled-end'),
      };
    }, STRIP);

  /** The strip's scrollLeft at every painted frame for `ms`, and how many scroll events fired. */
  const sample = (page: Page, ms: number) =>
    page.evaluate(
      ([s, duration]) =>
        new Promise<{ frames: number[]; scrolls: number }>((done) => {
          const strip = document.querySelector<HTMLElement>(s as string)!;
          const frames: number[] = [];
          let scrolls = 0;
          const onScroll = () => (scrolls += 1);
          strip.addEventListener('scroll', onScroll);
          const end = performance.now() + (duration as number);
          const tick = () => {
            frames.push(Math.round(strip.scrollLeft));
            if (performance.now() < end) requestAnimationFrame(tick);
            else {
              strip.removeEventListener('scroll', onScroll);
              done({ frames, scrolls });
            }
          };
          requestAnimationFrame(tick);
        }),
      [STRIP, ms] as const
    );

  /** Is the tab fully inside the strip's visible box? */
  const inView = (page: Page, tabId: string) =>
    page.evaluate(
      ([s, id]) => {
        const strip = document.querySelector<HTMLElement>(s)!.getBoundingClientRect();
        const tab = document.querySelector(`[data-tab-id="${id}"]`)!.getBoundingClientRect();
        return tab.left >= strip.left + 7.5 && tab.right <= strip.right + 0.5;
      },
      [STRIP, tabId] as const
    );

  /** Ignore the clipped leading 8px when counting visible tabs. Probe the
   * inset itself to catch a hit target leaking in from the previous tab. */
  const visible = (page: Page) =>
    page.locator(STRIP).evaluate((el) => {
      const { left, right, top } = el.getBoundingClientRect();
      const tabs = Array.from(el.querySelectorAll<HTMLElement>('[data-tab-id]'));
      const boxes = tabs
        .map((tab) => ({ id: tab.dataset.tabId, box: tab.getBoundingClientRect() }))
        .filter(({ box }) => box.right > left + 8 && box.left < right);
      return {
        ids: boxes.map(({ id }) => id),
        leftGap: boxes[0].box.left - left,
        rightGap: right - boxes[boxes.length - 1].box.right,
        clippedHit: Boolean(
          document.elementFromPoint(left + 1, top + 20)?.closest('[data-tab-id]')
        ),
        mask: getComputedStyle(el).maskImage,
        snap: getComputedStyle(el).scrollSnapType,
        padding: getComputedStyle(el).scrollPaddingInlineStart,
      };
    });

  it('reveals a whole tab at either edge on keyboard navigation, with no clipped neighbor', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(15, 830);
    try {
      const check = async (first: number) => {
        expect(await visible(page)).toEqual({
          ids: Array.from({ length: 5 }, (_, i) => 'tab-' + (first + i)),
          leftGap: 8,
          rightGap: 0,
          clippedHit: false,
          mask: 'none',
          snap: 'x mandatory',
          padding: '8px',
        });
      };
      await check(10);
      for (const [index, key, first, selected] of [
        [10, 'ArrowLeft', 9, 9],
        [13, 'ArrowRight', 10, 14],
      ] as const) {
        const tab = page.locator(`[data-tab-id="tab-${index}"] [role=tab]`);
        await tab.click();
        await tab.press(key);
        await settle(page);
        await check(first);
        expect(await page.locator('[role=tab][aria-selected=true]:focus').count()).toBe(1);
        expect(
          await page.locator('[data-active=true][data-tab-id]').getAttribute('data-tab-id')
        ).toBe('tab-' + selected);
      }
    } finally {
      await page.close();
    }
  });

  it('keeps the first visible index when the pitch changes and the active tab still fits', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(15, 830);
    try {
      await page.locator(STRIP).evaluate((el) => {
        el.scrollLeft = 4 * 150 + 22;
      });
      await settle(page);
      expect((await geometry(page)).scrollLeft).toBe(4 * 150);
      await page.locator('[data-tab-id="tab-6"] [role=tab]').click();
      await page.evaluate(() =>
        document.documentElement.style.setProperty('--band-width', '860px')
      );
      await settle(page);
      expect((await geometry(page)).scrollLeft).toBe(4 * 156);
      expect((await visible(page)).ids).toEqual(['tab-4', 'tab-5', 'tab-6', 'tab-7', 'tab-8']);
    } finally {
      await page.close();
    }
  });

  it('the last selected tab ends flush with the scroll box', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(15, 830);
    try {
      await page.evaluate((s) => (document.querySelector<HTMLElement>(s)!.scrollLeft = 0), STRIP);
      await settle(page);
      await page.evaluate(() =>
        (window as unknown as { __select: (id: string) => void }).__select('tab-13')
      );
      await settle(page);
      await page.evaluate(() =>
        (window as unknown as { __select: (id: string) => void }).__select('tab-14')
      );
      await settle(page);
      const { scrollLeft, overflow } = await geometry(page);
      expect(scrollLeft).toBe(overflow);
      expect((await visible(page)).rightGap).toBe(0);
      expect((await geometry(page)).end).toBe(false);
      expect(await inView(page, 'tab-14')).toBe(true);
    } finally {
      await page.close();
    }
  });

  it('reveals the active tab on open, then holds a scroll set on the strip', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(10, 1100);
    try {
      const opened = await geometry(page);
      expect(opened.overflow, '10 tabs overflow a 1100px band').toBeGreaterThan(200);
      expect(opened.scrollLeft, 'the last (active) tab is revealed').toBe(opened.overflow);
      expect(await inView(page, 'tab-9')).toBe(true);

      await page.evaluate((s) => (document.querySelector<HTMLElement>(s)!.scrollLeft = 0), STRIP);
      const { frames } = await sample(page, 400);
      expect(new Set(frames), 'every painted frame is at the scroll that was set').toEqual(
        new Set([0])
      );
      const after = await geometry(page);
      // The edge flags flipped, so the strip DID re-render on its own scroll; the scroll held.
      expect(after).toMatchObject({ scrollLeft: 0, start: false, end: true });
      expect(await inView(page, 'tab-0')).toBe(true);
    } finally {
      await page.close();
    }
  });

  it('scrolls with the wheel and stays put', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(10, 1100);
    try {
      const box = (await page.locator(STRIP).boundingBox())!;
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      const before = (await geometry(page)).scrollLeft;
      for (let i = 0; i < 6; i += 1) {
        await page.mouse.wheel(-60, 0);
        await page.waitForTimeout(60);
      }
      await settle(page, 300);
      const scrolled = (await geometry(page)).scrollLeft;
      expect(scrolled, 'six ticks of -60px moved the strip left').toBeLessThan(before - 200);
      const { frames } = await sample(page, 400);
      expect(await visible(page)).toMatchObject({ leftGap: 8, rightGap: 0, clippedHit: false });
      expect(new Set(frames), 'and it stays where the wheel left it').toEqual(new Set([scrolled]));
    } finally {
      await page.close();
    }
  });

  it('does not shake when the overflow is small', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(7, 700);
    try {
      // One pixel short of fitting seven tabs. The last page now differs
      // from the first by exactly one tab plus the 4px gap.
      await page.evaluate(() =>
        document.documentElement.style.setProperty('--band-width', '1027px')
      );
      await settle(page);
      const small = await geometry(page);
      expect(small.overflow).toBe(157);
      expect(small.scrollLeft, 'the active tab is revealed after the resize').toBe(small.overflow);

      const box = (await page.locator(STRIP).boundingBox())!;
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      for (let i = 0; i < 3; i += 1) {
        await page.mouse.wheel(-85, 0);
        await page.waitForTimeout(120);
      }
      await settle(page, 300);
      const { frames, scrolls } = await sample(page, 800);
      expect(new Set(frames), 'one offset, held: no frame at the other end').toEqual(new Set([0]));
      expect(scrolls, 'no scroll events once the wheel stopped').toBe(0);
    } finally {
      await page.close();
    }
  });

  it('a parent re-render keeps the scroll; selecting a hidden tab still reveals it', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(10, 1100);
    try {
      await page.evaluate((s) => (document.querySelector<HTMLElement>(s)!.scrollLeft = 0), STRIP);
      await settle(page);
      for (let i = 0; i < 3; i += 1) {
        await page.evaluate(() => (window as unknown as { __rerender: () => void }).__rerender());
        await settle(page, 50);
      }
      expect((await geometry(page)).scrollLeft, 'a re-render that moves no tab').toBe(0);

      await page.evaluate(() =>
        (window as unknown as { __select: (id: string) => void }).__select('tab-8')
      );
      await settle(page);
      expect(await inView(page, 'tab-8'), 'another tab made active is revealed').toBe(true);
      expect((await geometry(page)).scrollLeft).toBeGreaterThan(0);
    } finally {
      await page.close();
    }
  });
});
