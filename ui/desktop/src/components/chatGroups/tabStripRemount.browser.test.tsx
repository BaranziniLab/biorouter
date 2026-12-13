// @vitest-environment node
/**
 * A tab switch leaves the chat tab strip where it was (vision V2-R7-1).
 *
 * The shell keys a tab's whole chat on the active tab id, and the strip renders in that chat's
 * header, so every tab switch mounts a NEW strip (see `TabStripMemory`). The group's memory kept
 * the tab offsets and order but not the scroll: each new strip started at scroll 0 and the reveal
 * then carried the active tab to the strip's end. Measured in the running app at 1100x760 with 14
 * tabs scrolled to their end: 'Initial greeting', clicked at 347..483, came to rest at 732..868
 * with the pointer over another tab, so a second click landed on a different chat.
 *
 * jsdom lays nothing out, so the real strip is bundled with esbuild, `styles/main.css` is compiled
 * by Tailwind with the classes the bundle uses (plus `chat-tabs.css`), and Chromium clicks it. The
 * harness remounts the strip on every switch with one shared memory, exactly as the shell does.
 */
import type { Page } from 'playwright';
import { describe, expect, it } from 'vitest';
import { STRIP, installStripBrowser } from './tabStrip.browser.fixture';

describe('a tab switch remounts the strip and leaves it where it was (V2-R7-1)', () => {
  const { open, available } = installStripBrowser({ remount: true });

  /** Two frames, every running animation finished, and a pause. */
  const settle = (page: Page, ms = 150) =>
    page.evaluate(
      (wait) =>
        new Promise<void>((done) =>
          requestAnimationFrame(() =>
            requestAnimationFrame(async () => {
              await Promise.all(
                document
                  .getAnimations()
                  .filter((a) => Number.isFinite(a.effect?.getComputedTiming().endTime ?? 0))
                  .map((a) => a.finished.catch(() => undefined))
              );
              setTimeout(done, wait);
            })
          )
        ),
      ms
    );

  /** Hold on to the strip element now on the page, to tell a remount from a re-render. */
  const holdStrip = (page: Page) =>
    page.evaluate((s) => {
      (window as unknown as { __held: Element }).__held = document.querySelector(s)!;
    }, STRIP);
  const heldIsConnected = (page: Page) =>
    page.evaluate(() => (window as unknown as { __held: Element }).__held.isConnected);

  /**
   * Where a tab is laid out on screen: the strip's box plus its offset less the scroll, which no
   * select or entrance animation (scale, translate) moves.
   */
  const laidOut = (page: Page, tabId: string) =>
    page.evaluate(
      ([s, id]) => {
        const strip = document.querySelector<HTMLElement>(s)!;
        const tab = strip.querySelector<HTMLElement>(`[data-tab-id="${id}"]`)!;
        const left = strip.getBoundingClientRect().left + tab.offsetLeft - strip.scrollLeft;
        return { left, right: left + tab.offsetWidth, scrollLeft: strip.scrollLeft };
      },
      [STRIP, tabId] as const
    );

  /** The tab under a point, as a pointer would hit it. */
  const tabAt = (page: Page, x: number, y: number) =>
    page.evaluate(
      ([px, py]) =>
        (document.elementFromPoint(px, py)?.closest('[data-tab-id]') as HTMLElement | null)?.dataset
          .tabId ?? null,
      [x, y] as const
    );

  /** Whole tabs and their center points in the current scroll position. */
  const clearTabs = (page: Page) =>
    page.evaluate((s) => {
      const el = document.querySelector<HTMLElement>(s)!;
      const strip = el.getBoundingClientRect();
      const out: Array<{ id: string; x: number; y: number }> = [];
      for (const tab of el.querySelectorAll<HTMLElement>('[data-tab-id]')) {
        const box = tab.getBoundingClientRect();
        if (box.left >= strip.left + 7.5 && box.right <= strip.right + 0.5) {
          out.push({
            id: tab.dataset.tabId!,
            x: box.left + box.width / 2,
            y: box.top + box.height / 2,
          });
        }
      }
      return out;
    }, STRIP);

  it('a tab clicked in view stays under the pointer, and so does the next one', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(14, 830);
    try {
      const opened = await laidOut(page, 'tab-13');
      expect(
        opened.scrollLeft,
        '14 tabs overflow an 830px band; opened at its end'
      ).toBeGreaterThan(1000);
      // Test both visible edges, including the previously active last tab.
      for (const pick of ['first', 'last'] as const) {
        const clear = await clearTabs(page);
        const target = pick === 'first' ? clear[0] : clear[clear.length - 1];
        expect(target.id).toBe(pick === 'first' ? 'tab-9' : 'tab-13');
        const before = await laidOut(page, target.id);
        await holdStrip(page);
        await page.mouse.click(target.x, target.y);
        await settle(page);
        expect(await heldIsConnected(page), 'the switch mounted a new strip').toBe(false);
        const after = await laidOut(page, target.id);
        expect(after.scrollLeft, 'the new strip is scrolled where the old one was').toBe(
          before.scrollLeft
        );
        expect(Math.abs(after.left - before.left), `${target.id} did not move`).toBeLessThanOrEqual(
          0.5
        );
        expect(await tabAt(page, target.x, target.y), 'the pointer is still over it').toBe(
          target.id
        );
        expect(
          await page
            .locator(`[data-tab-id="${target.id}"] [role="tab"]`)
            .getAttribute('aria-selected')
        ).toBe('true');
      }
    } finally {
      await page.close();
    }
  });

  it('restores a manual scroll and reveals one preceding tab on a keyboard remount', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(14, 830);
    try {
      await page.locator(STRIP).evaluate((strip) => {
        strip.scrollLeft = 4 * 150 + 30;
      });
      await settle(page);
      const first = (await clearTabs(page))[0];
      expect(first.id).toBe('tab-4');
      await holdStrip(page);
      await page.mouse.click(first.x, first.y);
      await settle(page);
      expect(await heldIsConnected(page)).toBe(false);
      const before = await laidOut(page, first.id);
      expect(before.scrollLeft).toBe(4 * 150);
      expect(await tabAt(page, first.x, first.y)).toBe(first.id);

      await holdStrip(page);
      const button = page.locator('[data-tab-id="tab-4"] [role=tab]');
      await button.focus();
      await page.keyboard.press('ArrowLeft');
      await settle(page);
      expect(await heldIsConnected(page)).toBe(false);
      const after = await laidOut(page, 'tab-3');
      expect(before.scrollLeft - after.scrollLeft).toBe(150);
      expect(after.left).toBe(before.left);
      expect(await tabAt(page, first.x, first.y)).toBe('tab-3');
      expect(await page.locator('[data-tab-id="tab-3"] [aria-selected=true]:focus').count()).toBe(
        1
      );
    } finally {
      await page.close();
    }
  });
});
