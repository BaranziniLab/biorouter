// @vitest-environment node
/**
 * Hit-test the real controls. A New chat button inside the scroller once slid
 * behind the overflow trigger when the active tab was at the far end.
 */
import type { Page } from 'playwright';
import { describe, expect, it } from 'vitest';
import { STRIP, installStripBrowser } from './tabStrip.browser.fixture';

describe('whole chat tabs and fixed controls', () => {
  const { open, available, settle } = installStripBrowser();

  const probe = (page: Page) =>
    page.evaluate((selector) => {
      const strip = document.querySelector<HTMLElement>(selector)!;
      const list = strip.getBoundingClientRect();
      const control = (id: string) => {
        const el = document.querySelector(`[data-testid="${id}"]`);
        if (!el) return null;
        const { left, right, top, width, height } = el.getBoundingClientRect();
        return {
          left,
          right,
          width,
          height,
          sibling: !strip.contains(el),
          hit: [1, width / 2, width - 1].every((x) =>
            el.contains(document.elementFromPoint(left + x, top + height / 2))
          ),
        };
      };
      const tabs = Array.from(strip.querySelectorAll('[data-tab-id]'), (el) =>
        el.getBoundingClientRect()
      );
      const visible = tabs.filter((box) => box.right > list.left + 8 && box.left < list.right);
      return {
        widths: [...new Set(tabs.map((box) => box.width))],
        visible: visible.length,
        startGap: visible[0].left - list.left,
        endGap: list.right - visible[visible.length - 1].right,
        right: list.right,
        scrollLeft: strip.scrollLeft,
        overflow: strip.scrollWidth - strip.clientWidth,
        more: control('chat-tab-overflow-trigger'),
        create: control('chat-tab-new'),
      };
    }, STRIP);

  it('keeps the overflow menu and New chat clickable beside either end of the list', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(9, 640);
    try {
      for (const index of [8, 0, 8]) {
        const p = await probe(page);
        expect(p.overflow).toBeGreaterThan(0);
        expect(p.scrollLeft).toBe(index === 0 ? 0 : p.overflow);
        expect(p.startGap).toBe(8);
        expect(p.endGap).toBe(0);
        for (const button of [p.more, p.create]) {
          expect(button).toMatchObject({ hit: true, sibling: true, width: 28, height: 28 });
        }
        expect(p.more!.left - p.right).toBe(8);
        expect(p.create!.left - p.more!.right).toBe(4);
        await page.getByTestId('chat-tab-new').click();
        expect(await page.evaluate(() => Reflect.get(window, '__created'))).toBe(true);
        await page.evaluate(() => Reflect.set(window, '__created', false));

        const target = index === 0 ? 8 : 0;
        await page.getByTestId('chat-tab-overflow-trigger').click();
        const filter = page.getByTestId('chat-tab-overflow-filter');
        await filter.fill('title ' + target);
        await page.getByTestId('chat-tab-overflow-item-tab-' + target).waitFor();
        await filter.press('Enter');
        await page.getByTestId('chat-tab-overflow-menu').waitFor({ state: 'detached' });
        await settle(page);
        expect(
          await page.locator('[data-active=true][data-tab-id]').getAttribute('data-tab-id')
        ).toBe('tab-' + target);
      }
    } finally {
      await page.close();
    }
  });

  it('replaces the running dot with a clickable close button without moving the label', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(3, 468);
    try {
      const first = page.locator('[data-tab-id="tab-0"]');
      const read = () =>
        first.evaluate((el) => {
          const row = el.getBoundingClientRect();
          const close = el.querySelector<HTMLElement>('.br-tab__close')!;
          const box = close.getBoundingClientRect();
          const x = box.left + box.width / 2;
          const y = box.top + box.height / 2;
          const dot = el.querySelector('.br-tab__dot');
          const pulse = dot?.getBoundingClientRect();
          const label = el.querySelector('.br-tab__label')!;
          return {
            label: label.getBoundingClientRect().width,
            mask: getComputedStyle(label).maskImage,
            hit: close.contains(document.elementFromPoint(x, y)),
            close: [box.width, box.height, row.right - box.right, y - row.top],
            center: pulse && [pulse.left + pulse.width / 2 - x, pulse.top + pulse.height / 2 - y],
            opacity: dot && getComputedStyle(dot).opacity,
          };
        });
      const rest = await read();
      expect(rest).toMatchObject({ label: 92, mask: 'none', hit: false, close: [20, 20, 8, 16] });
      await page.evaluate(() => (window as unknown as { __rerender: () => void }).__rerender());
      await page.getByTestId('chat-tab-running-tab-0').waitFor();
      const busy = await read();
      expect(busy).toMatchObject({ label: rest.label, hit: false, center: [0, 0], opacity: '1' });
      expect(busy.mask).toMatch(/22px.*34px/);
      await first.hover();
      await settle(page);
      expect(await read()).toMatchObject({
        label: rest.label,
        mask: busy.mask,
        hit: true,
        opacity: '0',
      });
      await page.getByTestId('chat-tab-close-tab-0').click();
      expect(await page.evaluate(() => Reflect.get(window, '__closed'))).toBe('tab-0');
      expect(
        await page.locator('[data-tab-id=tab-2] [role=tab]').getAttribute('aria-selected')
      ).toBe('true');
    } finally {
      await page.close();
    }
  });

  it('shows the full title on keyboard focus until it clears the close slot', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(1, 800);
    try {
      const label = page.locator('.br-tab__label');
      const measured = await label.evaluate((el) => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return { text: range.getBoundingClientRect().width, box: el.getBoundingClientRect().width };
      });
      expect(measured.box).toBe(196);
      // The label starts after 52px of fixed chrome and 44px of icon and
      // padding. Allow half a pixel of rounding at the 22px close slot.
      const firstFit = 96 + Math.ceil(measured.text + 22 - 0.5);
      expect(firstFit).toBeLessThanOrEqual(292);
      const resize = async (width: number) => {
        await page.evaluate(
          (w) => document.documentElement.style.setProperty('--band-width', w + 'px'),
          width
        );
        await settle(page);
      };
      await resize(firstFit - 1);
      await page.keyboard.press('Tab');
      const tooltip = page.locator('[data-slot="tooltip-content"]');
      await tooltip.waitFor({ state: 'visible' });
      expect(await tooltip.getAttribute('data-side')).toBe('bottom');
      expect(await tooltip.textContent()).toContain(await label.textContent());
      await resize(firstFit);
      await tooltip.waitFor({ state: 'detached' });
      expect(await page.locator('[role=tab]:focus').count()).toBe(1);
    } finally {
      await page.close();
    }
  });

  it('recovers the chevron space at the exact three-tab threshold in both resize directions', async (ctx) => {
    if (!available()) return ctx.skip();
    // 8 outer + 8 inner + 3 * 136 + 2 * 4 + 8 + 28 = 468.
    const page = await open(3, 467);
    try {
      const list = await page.locator(STRIP).elementHandle();
      for (const width of [467, 468, 469, 468, 467]) {
        await page.evaluate(
          (w) => document.documentElement.style.setProperty('--band-width', w + 'px'),
          width
        );
        await settle(page);
        const p = await probe(page);
        const overflow = width < 468;
        expect(p.visible).toBe(overflow ? 2 : 3);
        expect(p.widths).toEqual([overflow ? 189 : 136]);
        expect(p.startGap).toBe(8);
        expect(p.endGap).toBe(0);
        expect(p.scrollLeft).toBe(overflow ? 193 : 0);
        expect(Boolean(p.more)).toBe(overflow);
        expect(p.create!.left - p.right).toBe(overflow ? 40 : 8);
        expect(p.create!.right).toBeLessThanOrEqual(width);
        expect(await list!.evaluate((el) => el.isConnected)).toBe(true);
      }
    } finally {
      await page.close();
    }
  });

  it('keeps a single tab beside New chat below the floor and stops growing at 240', async (ctx) => {
    if (!available()) return ctx.skip();
    const page = await open(1, 158);
    try {
      for (const [width, tabWidth] of [
        [158, 106],
        [800, 240],
      ]) {
        await page.evaluate(
          (w) => document.documentElement.style.setProperty('--band-width', w + 'px'),
          width
        );
        await settle(page);
        const p = await probe(page);
        expect(p).toMatchObject({ more: null, visible: 1, widths: [tabWidth], overflow: 0 });
        expect(p.create!.left - p.right).toBe(8);
        expect(p.create!.hit).toBe(true);
      }
    } finally {
      await page.close();
    }
  });
});
