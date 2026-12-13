// @vitest-environment node
/**
 * Measure the document tabs on the production stylesheet in Chromium.
 *
 * jsdom runs no CSS, so a component test can only read class names. The claims here are about
 * paint: an inactive tab is plain text on its band, the pointer gives it the ghost hover, the
 * selected tab uses the pressed fill and a separate underline, and the
 * steps can be SEEN in dark (the old ladder rose toward `--background-default`, which in dark is
 * #1b1b19 on a #171716 band, so its hover measured 1.02:1). `styles/main.css` is compiled by
 * Tailwind with the classes this markup uses, `chat-tabs.css` is appended as Vite would, and the
 * three strips are drawn with the classes their components render (the close and new-tab classes
 * are imported from the module both strips use). Colours are compared with probes that paint the
 * token itself, so a token value can change without this file changing.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { MENU_ROW_CLASS_NAME, MENU_SURFACE_CLASS_NAME } from '../ui/dropdown-menu';
import { TAB_CLOSE_CLASS, TAB_NEW_CLASS } from './tabClasses';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

const tab = (id: string, title: string, active: boolean) =>
  `<div class="br-tab group" id="${id}"${active ? ' data-active="true"' : ''}>` +
  `<button type="button" role="tab" class="flex min-w-0 flex-1 items-center gap-2 bg-transparent text-left">` +
  `<span class="br-tab__label">${title}</span></button>` +
  `<button type="button" class="${TAB_CLOSE_CLASS}" id="${id}-close" aria-label="Close">x</button>` +
  `</div>`;

/** The chat header band holds the list and a fixed trailing action. */
const chatBand = (prefix: string, groupActive: boolean) =>
  `<div class="br-chat-header flex h-chrome items-center" style="width:900px">` +
  `<div class="br-tabstrip br-tabstrip--inline" id="${prefix}-strip"` +
  `${groupActive ? '' : ' data-group-active="false"'} style="height:100%;flex:1">` +
  tab(`${prefix}-active`, 'Literature review', true) +
  tab(`${prefix}-idle`, 'Cohort query', false) +
  tab(`${prefix}-other`, 'Methods draft', false) +
  `</div><div class="br-tabstrip__end"><button type="button" class="${TAB_NEW_CLASS}" id="${prefix}-new">+</button></div>` +
  `</div>`;

/** The preview has its own scrolling child and keeps independent fade masks. */
const previewStrip =
  `<div data-br-panel-artifact class="br-tabstrip h-chrome" style="width:900px">` +
  `<div id="preview-strip" class="br-tabstrip__scroll flex min-w-0 flex-1 items-center gap-1">` +
  tab('preview-active', 'figure.html', true) +
  tab('preview-idle', 'results.csv', false) +
  `</div><button type="button" class="br-tabstrip__overflow" id="preview-more">v</button></div>`;

/** The terminal dock's strip, on the surface, over the terminal ground. */
const dockStrip =
  `<div class="flex flex-col border-t border-border-subtle bg-background-default" style="width:900px">` +
  `<div class="br-tabstrip br-tabstrip--sm h-10"><div class="flex min-w-0 flex-1 items-center">` +
  tab('dock-active', 'biorouter', true) +
  tab('dock-idle', 'biorouter 2', false) +
  `</div></div><div class="bg-background-muted" style="height:24px"></div></div>`;

/** The overflow ▾ menu with its filter (from eight tabs), on the shared menu recipe. */
const overflowMenu =
  `<div class="${MENU_SURFACE_CLASS_NAME} br-tabstrip__menu w-56" id="menu">` +
  `<div class="br-tabstrip__menu-filter"><svg class="br-tabstrip__menu-filter-icon" id="filter-icon"></svg>` +
  `<input class="br-tabstrip__menu-filter-field" id="filter-field" placeholder="Filter tabs"></div>` +
  `<div class="${MENU_ROW_CLASS_NAME}" role="menuitem"><svg class="h-4 w-4" id="row-icon"></svg>` +
  `<span class="min-w-0 flex-1 truncate" id="row-label">Cohort query</span></div></div>`;

const MARKUP =
  `<div style="display:grid;gap:16px;padding:16px">` +
  chatBand('chat', true) +
  chatBand('unfocused', false) +
  previewStrip +
  dockStrip +
  overflowMenu +
  `</div>`;

const STRIPS = ['chat', 'preview', 'dock'] as const;

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // try the next build
    }
  }
  return null;
};

/** sRGB channels on 0..255 (gamma encoded, not rounded) and alpha on 0..1. */
type Rgba = [number, number, number, number];

/** OKLab to gamma-encoded sRGB on 0..255 (Ottosson's matrices, the sRGB transfer curve). */
const oklabToSrgb = (L: number, a: number, b: number): [number, number, number] => {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const linear = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ];
  return linear.map((v) => {
    const c = Math.min(1, Math.max(0, v));
    return 255 * (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);
  }) as [number, number, number];
};

/**
 * A computed colour as the engine serialises it: `rgb()`/`rgba()` for a plain colour,
 * `oklab(L a b / α)` for the hover ink, a `color-mix(in oklab, …)`, and `color(srgb …)` for the
 * engine's own conversion of that ink (the check in the hover test). Any other shape throws, so
 * a token that starts computing to a new syntax fails here by name instead of measuring nonsense.
 */
const parseColour = (value: string): Rgba => {
  const num = (s: string, percentOf = 1) =>
    s.endsWith('%') ? (parseFloat(s) / 100) * percentOf : s === 'none' ? 0 : parseFloat(s);
  const rgb = /^rgba?\(([^)]+)\)$/.exec(value);
  if (rgb) {
    const [r, g, b, a = '1'] = rgb[1].split(/[\s,/]+/).filter(Boolean);
    return [num(r, 255), num(g, 255), num(b, 255), num(a)];
  }
  const srgb = /^color\(srgb ([^)]+)\)$/.exec(value);
  if (srgb) {
    const [r, g, b, a = '1'] = srgb[1].split(/[\s/]+/).filter(Boolean);
    return [255 * num(r), 255 * num(g), 255 * num(b), num(a)];
  }
  const oklab = /^oklab\(([^)]+)\)$/.exec(value);
  if (oklab) {
    const [L, a, b, alpha = '1'] = oklab[1].split(/[\s/]+/).filter(Boolean);
    return [...oklabToSrgb(num(L), num(a, 0.4), num(b, 0.4)), num(alpha)];
  }
  throw new Error(`tabFill: no parser for the computed colour ${JSON.stringify(value)}`);
};

/**
 * `top` composited over `under` (source-over), computed in float in gamma-encoded sRGB, the
 * space browsers blend in. Computed rather than painted on a canvas and read back, because
 * 8-bit raster rounding depends on the canvas backend. Keep both translucent
 * layers when measuring close-button hover on a selected tab.
 */
const over = (top: string, under: string | Rgba): Rgba => {
  const [tr, tg, tb, ta] = parseColour(top);
  const [ur, ug, ub, ua] = typeof under === 'string' ? parseColour(under) : under;
  const alpha = ta + ua * (1 - ta);
  if (alpha === 0) return [0, 0, 0, 0];
  const mix = (t: number, u: number) => (t * ta + u * ua * (1 - ta)) / alpha;
  return [mix(tr, ur), mix(tg, ug), mix(tb, ub), alpha];
};
const luminance = ([r, g, b]: Rgba) => {
  const lin = (c: number) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
};
const ratio = (a: Rgba, b: Rgba) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

describe('document tab selection and interaction states', () => {
  let browser: Browser | null = null;
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the tab fill tests.');
      return;
    }
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    css =
      compiler.build(new Scanner({}).scanFiles([{ content: MARKUP, extension: 'html' }])) +
      '\n' +
      readFileSync(resolve(here, 'chat-tabs.css'), 'utf8') +
      '\n' +
      readFileSync(resolve(here, '../artifacts/preview-panel.css'), 'utf8');
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /**
   * Wait until every finite animation and transition on the page has ended, so a
   * measurement reads the tab at rest. A fixed 250 ms was not enough at a load
   * average of 168: the selected tab's settle had not run yet, and the tab measured
   * 0.97 of its 32px.
   */
  const settle = (page: Page) =>
    page.evaluate(() =>
      Promise.all(
        document
          .getAnimations()
          .filter((a) => Number.isFinite(a.effect?.getComputedTiming().endTime))
          .map((a) => a.finished.catch(() => undefined))
      ).then(() => undefined)
    );

  async function open(
    mode: 'light' | 'dark',
    forcedColors = false,
    family = 'parchment'
  ): Promise<Page> {
    const page = await browser!.newPage({ viewport: { width: 960, height: 400 } });
    if (forcedColors) await page.emulateMedia({ forcedColors: 'active' });
    await page.setContent(
      `<!doctype html><html data-theme="${family}" class="${mode === 'dark' ? 'dark' : ''}"><head><style>${css}</style></head>` +
        `<body style="margin:0;background:var(--background-default)">${MARKUP}</body></html>`
    );
    await settle(page);
    return page;
  }

  /** The computed colour a probe inside `within` paints for `value`. */
  const paint = (page: Page, value: string, within = 'body') =>
    page.evaluate(
      ([v, w]) => {
        const probe = document.createElement('div');
        probe.style.backgroundColor = v;
        document.querySelector(w)!.append(probe);
        const out = getComputedStyle(probe).backgroundColor;
        probe.remove();
        return out;
      },
      [value, within] as const
    );

  const look = (page: Page, selector: string) =>
    page.evaluate((s) => {
      const el = document.querySelector(s)!;
      const cs = getComputedStyle(el);
      const mark = getComputedStyle(el, '::before');
      const box = el.getBoundingClientRect();
      return {
        ground: cs.backgroundColor,
        image: cs.backgroundImage,
        color: cs.color,
        edgeWidths: [
          cs.borderTopWidth,
          cs.borderRightWidth,
          cs.borderBottomWidth,
          cs.borderLeftWidth,
        ],
        opacity: cs.opacity,
        pointerEvents: cs.pointerEvents,
        outline: [cs.outlineStyle, cs.outlineWidth, cs.outlineOffset],
        radius: cs.borderTopLeftRadius,
        weight: cs.fontWeight,
        shadow: cs.boxShadow,
        before: mark.content,
        markColor: mark.backgroundColor,
        markGeometry: [mark.left, mark.right, mark.bottom, mark.height, mark.borderRadius],
        drop: getComputedStyle(el, '::after').content,
        height: box.height,
        width: box.width,
      };
    }, selector);

  /** The band a strip's tabs sit on, as painted. */
  const band = (page: Page, strip: (typeof STRIPS)[number]) =>
    page.evaluate((s) => {
      const tabEl = document.getElementById(`${s}-idle`)!;
      let el: HTMLElement | null = tabEl.parentElement;
      while (el) {
        const bg = getComputedStyle(el).backgroundColor;
        if (!/rgba\(.*,\s*0\)$/.test(bg) && bg !== 'transparent') return bg;
        el = el.parentElement;
      }
      return getComputedStyle(document.body).backgroundColor;
    }, strip);

  it('keeps 32px borderless tabs with 4px corners, a single focused mark and an independent drag caret', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        for (const strip of [...STRIPS, 'unfocused']) {
          for (const which of ['active', 'idle']) {
            const id = '#' + strip + '-' + which;
            const t = await look(page, id);
            expect(t.edgeWidths).toEqual(['0px', '0px', '0px', '0px']);
            if (strip !== 'unfocused' || which !== 'active') expect(t.shadow).toBe('none');
            expect(t.height).toBe(32);
            expect(t.radius).toBe('4px');
            expect(t.weight).toBe('400');
            expect(t.image).toBe('none');
            expect(t.before).toBe(strip !== 'unfocused' && which === 'active' ? '""' : 'none');
            expect(await look(page, id + '-close')).toMatchObject({
              width: 20,
              height: 20,
              opacity: '0',
              pointerEvents: 'none',
              radius: '2px',
            });
          }
        }
        await page
          .locator('#chat-active')
          .evaluate((el) => el.setAttribute('data-dropbefore', 'true'));
        expect(await look(page, '#chat-active')).toMatchObject({ before: '""', drop: '""' });
      } finally {
        await page.close();
      }
    }
  });

  it('uses readable labels and an inset ink underline over the pressed fill in every family', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const family of ['parchment', 'alma-mater', 'roche-limit']) {
      for (const mode of ['light', 'dark'] as const) {
        const page = await open(mode, false, family);
        try {
          const clear = await paint(page, 'transparent');
          const pressed = await paint(page, 'var(--overlay-pressed)');
          const ink = await paint(page, 'var(--text-default)');
          const muted = await paint(page, 'var(--text-muted)');
          const mark = family === 'alma-mater' ? await paint(page, 'var(--accent-bar)') : ink;
          for (const strip of STRIPS) {
            const idle = await look(page, `#${strip}-idle`);
            const active = await look(page, `#${strip}-active`);
            const ground = await band(page, strip);
            expect(idle.ground).toBe(clear);
            expect(idle.color).toBe(muted);
            expect(active.ground).toBe(pressed);
            expect(active.color).toBe(ink);
            expect(active.markColor).toBe(mark);
            expect(active.markGeometry).toEqual(['8px', '8px', '0px', '2px', '0px']);
            const selected = over(active.ground, ground);
            expect(ratio(selected, parseColour(ground))).toBeGreaterThanOrEqual(1.08);
            expect(ratio(parseColour(active.markColor), selected)).toBeGreaterThanOrEqual(3);
            expect(ratio(parseColour(active.color), selected)).toBeGreaterThanOrEqual(4.5);
            expect(ratio(parseColour(idle.color), parseColour(ground))).toBeGreaterThanOrEqual(4.5);
          }
        } finally {
          await page.close();
        }
      }
    }
  });

  it('gives a hovered tab a fill that can be seen in both modes, short of the selected step', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        const hover = await paint(page, 'var(--overlay-hover)');
        const selected = await paint(page, 'var(--overlay-pressed)');
        // over() converts the hover ink itself, so it must agree with the engine's own
        // conversion of it to sRGB (a computed value, so no raster rounding enters).
        const engine = parseColour(
          await paint(page, 'color-mix(in srgb, var(--overlay-hover) 100%, transparent 0%)')
        );
        parseColour(hover).forEach((c, i) =>
          expect(
            Math.abs(c - engine[i]),
            `${mode}: the hover ink, channel ${i}, as the engine converts it`
          ).toBeLessThan(i < 3 ? 0.5 : 0.001)
        );
        for (const strip of STRIPS) {
          await page.hover(`#${strip}-idle`);
          await settle(page);
          const t = await look(page, `#${strip}-idle`);
          const ground = await band(page, strip);
          expect(t.ground, `${mode} ${strip}: the ghost hover`).toBe(hover);
          expect(
            ratio(over(t.ground, ground), over(ground, ground)),
            `${mode} ${strip}: the hover is visible on the band (the old ladder was 1.02:1 in dark)`
          ).toBeGreaterThanOrEqual(1.04);
          expect(
            ratio(over(t.ground, ground), over(selected, ground)),
            `${mode} ${strip}: a hovered tab does not read as the selected one`
          ).toBeGreaterThanOrEqual(1.02);
          expect(t.color).toBe(await paint(page, 'var(--text-default)'));
          await page.mouse.down();
          await settle(page);
          expect((await look(page, `#${strip}-idle`)).ground).toBe(selected);
          await page.mouse.up();
          // The close control shows on hover and is a further step on the hovered tab.
          const close = `#${strip}-idle-close`;
          expect(await page.$eval(close, (el) => getComputedStyle(el).opacity)).toBe('1');
          await page.hover(close);
          await settle(page);
          const x = await look(page, close);
          expect(x.ground, `${mode} ${strip}: the close hover`).toBe(hover);
          await page.mouse.move(950, 390);
        }
        // On the selected fill too: the close hover is a step, not the fill again.
        await page.hover('#chat-active');
        await settle(page);
        expect((await look(page, '#chat-active')).ground).toBe(selected);
        await page.hover('#chat-active-close');
        await settle(page);
        const activeFill = over(selected, await band(page, 'chat'));
        const x = await look(page, '#chat-active-close');
        expect(
          ratio(over(x.ground, activeFill), activeFill),
          `${mode}: the close hover on the selected fill`
        ).toBeGreaterThanOrEqual(1.04);
      } finally {
        await page.close();
      }
    }
  });

  it('outlines an unfocused selection and only fills it on hover', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        const t = await look(page, '#unfocused-active');
        expect(t.ground).toBe(await paint(page, 'transparent'));
        expect(t.shadow).toContain(await paint(page, 'var(--border-strong)'));
        expect(t.shadow).toContain('0px 0px 0px 1px');
        expect(t.shadow).toContain('inset');
        expect(t.before).toBe('none');
        expect(t.color).toBe(await paint(page, 'var(--text-default)'));
        expect(t.image).toBe('none');
        expect(t.weight).toBe('400');
        await page.hover('#unfocused-active');
        await settle(page);
        expect((await look(page, '#unfocused-active')).ground).toBe(
          await paint(page, 'var(--overlay-hover)')
        );
      } finally {
        await page.close();
      }
    }
  });

  it('hovers New chat on the shared hover fill', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        const hover = await paint(page, 'var(--overlay-hover)');
        await page.hover('#chat-new');
        await settle(page);
        expect((await look(page, '#chat-new')).ground, `${mode} #chat-new`).toBe(hover);
      } finally {
        await page.close();
      }
    }
  });

  /**
   * Hover peeks, click pins (H4). The ▾ opens a menu, so a hover is the ghost hover and only an
   * open menu holds the fill step; both used to be the fill, so a hovered ▾ read as an open one.
   * "Open" is `aria-expanded`, which the menu trigger sets (and a wrapping tooltip cannot
   * overwrite, as it does `data-state`).
   */
  it('hovers the ▾ with the ghost hover and holds the fill step only while its menu is open', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        const clear = await paint(page, 'transparent');
        const hover = await paint(page, 'var(--overlay-hover)');
        const strong = await paint(page, 'var(--background-fill-strong)');
        const ground = await band(page, 'preview');
        expect((await look(page, '#preview-more')).ground, `${mode}: at rest`).toBe(clear);

        await page.hover('#preview-more');
        await settle(page);
        const hovered = (await look(page, '#preview-more')).ground;
        expect(hovered, `${mode}: the ghost hover`).toBe(hover);
        expect(
          ratio(over(hovered, ground), over(strong, ground)),
          `${mode}: a hovered ▾ does not read as an open one`
        ).toBeGreaterThanOrEqual(1.02);

        await page.$eval('#preview-more', (el) => el.setAttribute('aria-expanded', 'true'));
        await settle(page);
        expect((await look(page, '#preview-more')).ground, `${mode}: open, pointer on it`).toBe(
          strong
        );
        await page.mouse.move(950, 390);
        await settle(page);
        expect((await look(page, '#preview-more')).ground, `${mode}: open, pointer away`).toBe(
          strong
        );

        await page.$eval('#preview-more', (el) => el.setAttribute('aria-expanded', 'false'));
        await settle(page);
        expect((await look(page, '#preview-more')).ground, `${mode}: closed again`).toBe(clear);
      } finally {
        await page.close();
      }
    }
  });

  it('keeps edge fades on preview tabs alone', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('light');
    try {
      const mask = (attrs: string[], id = 'preview-strip') =>
        page.evaluate(
          ({ names, id }) => {
            const strip = document.getElementById(id)!;
            for (const name of ['data-scrolled-start', 'data-scrolled-end']) {
              strip.removeAttribute(name);
            }
            for (const name of names) strip.setAttribute(name, '');
            return getComputedStyle(strip).maskImage;
          },
          { names: attrs, id }
        );
      for (const attrs of [
        [],
        ['data-scrolled-start'],
        ['data-scrolled-end'],
        ['data-scrolled-start', 'data-scrolled-end'],
      ]) {
        expect(await mask(attrs, 'chat-strip')).toBe('none');
      }
      expect(await mask([]), 'a strip that fits has no mask').toBe('none');
      expect(await mask(['data-scrolled-end'])).toMatch(
        /^linear-gradient\(to left, rgba\(0, 0, 0, 0\)/
      );
      expect(await mask(['data-scrolled-start'])).toMatch(
        /^linear-gradient\(to right, rgba\(0, 0, 0, 0\)/
      );
      const both = await mask(['data-scrolled-start', 'data-scrolled-end']);
      expect(both).toMatch(/32px/);
      expect(both).toMatch(/calc\(100% - 32px\)/);
    } finally {
      await page.close();
    }
  });

  it('starts the overflow menu’s filter glyph and text on the rows’ glyph and label edges', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open('light');
    try {
      const x = await page.evaluate(() => {
        const left = (id: string) => document.getElementById(id)!.getBoundingClientRect().left;
        return {
          filterIcon: left('filter-icon'),
          rowIcon: left('row-icon'),
          filterText: left('filter-field'),
          rowText: left('row-label'),
        };
      });
      // At 12px of padding both sat 4px left of the rows.
      expect(x.filterIcon).toBeCloseTo(x.rowIcon, 0);
      expect(x.filterText).toBeCloseTo(x.rowText, 0);
    } finally {
      await page.close();
    }
  });

  it('rings the whole tab on keyboard focus, reveals close and keeps pointer clicks ringless', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const page = await open(mode);
      try {
        const ring = (id: string) =>
          page.evaluate((s) => {
            const pill = getComputedStyle(document.getElementById(s)!);
            const button = getComputedStyle(document.querySelector(`#${s} > [role='tab']`)!);
            return {
              pill: [pill.outlineStyle, pill.outlineWidth, pill.outlineOffset],
              button: button.outlineStyle,
            };
          }, id);
        await page.keyboard.press('Tab');
        expect(
          await page.evaluate(() => document.activeElement?.closest('.br-tab')?.id),
          'Tab reaches the first tab’s label button'
        ).toBe('chat-active');
        const focused = await ring('chat-active');
        await settle(page);
        expect(await look(page, '#chat-active-close')).toMatchObject({
          opacity: '1',
          pointerEvents: 'auto',
        });
        expect(focused.pill, `${mode} keyboard focus rings the pill`).toEqual([
          'solid',
          '2px',
          '-2px',
        ]);
        expect(focused.button, `${mode} the label button draws no ring of its own`).toBe('none');
        await page.keyboard.press('Tab');
        expect(await page.evaluate(() => document.activeElement?.id)).toBe('chat-active-close');
        await page.click('#chat-idle > [role="tab"]');
        await page.waitForTimeout(100);
        expect((await ring('chat-idle')).pill[0], `${mode} no ring after a click`).toBe('none');
        expect((await ring('chat-active')).pill[0]).toBe('none');
      } finally {
        await page.close();
      }
    }
  });

  it('keeps the selected mark in Highlight and outlines an unfocused selection in forced colors', async (ctx) => {
    if (!browser) return ctx.skip();
    const rest = await open('light');
    const forced = await open('light', true);
    try {
      const highlight = await forced.evaluate(() => {
        const probe = document.createElement('div');
        probe.style.forcedColorAdjust = 'none';
        probe.style.backgroundColor = 'Highlight';
        document.body.append(probe);
        return getComputedStyle(probe).backgroundColor;
      });
      for (const family of ['parchment', 'alma-mater', 'roche-limit']) {
        await forced.evaluate((id) => {
          document.documentElement.dataset.theme = id;
        }, family);
        await rest.evaluate((id) => {
          document.documentElement.dataset.theme = id;
        }, family);
        for (const strip of STRIPS) {
          const idle = await look(forced, `#${strip}-idle`);
          const active = await look(forced, `#${strip}-active`);
          expect(idle.before).toBe('none');
          expect(active.before).toBe('""');
          expect(active.markColor).toBe(highlight);
          const before = await look(rest, `#${strip}-active`);
          expect([active.width, active.height]).toEqual([before.width, before.height]);
        }
        expect((await look(forced, '#unfocused-active')).outline).toEqual(['solid', '1px', '-1px']);
      }
    } finally {
      await rest.close();
      await forced.close();
    }
  });
});
