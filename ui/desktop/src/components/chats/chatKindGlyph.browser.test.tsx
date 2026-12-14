// @vitest-environment node
/**
 * The chat glyphs, painted in a real engine with the real `main.css`.
 *
 * jsdom computes no colour and no box, so `ChatKindIcon.test.tsx` can only
 * assert that the rules exist. This file checks what they do: the lock badge
 * of a private glyph uses its body's ink, an ACP chat retains its distinct
 * plug with and without that badge, and the glyph takes the 16px row slot even when
 * a caller still passes a 14px size class. A second test paints the document
 * tab strip: the active tab's glyph follows the tab's ink (and the unfocused
 * group's muted ink), and a tier nobody has read is dimmed while a private
 * glyph under the master switch's "off" draws no badge.
 *
 * Tailwind does not run here, so the three utilities the glyph carries are
 * written out below inside `@layer utilities`, where Tailwind puts them. That
 * matters: the authored rules are unlayered and must beat a layered utility,
 * which is the claim being measured.
 *
 * Set `WS_ICONS_SHOT_DIR` to also write a contact sheet of every kind, public
 * and private, in each family and mode.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { renderToStaticMarkup } from 'react-dom/server';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';

vi.mock('../ConfigContext', () => ({ usePrivacyTiersEnabled: () => true }));

import { ChatKindIcon } from './ChatKindIcon';
import { Clock, Info, Skill } from '../icons/app-icons';
import type { ChatKindSource } from './chatKind';

const here = dirname(fileURLToPath(import.meta.url));
// A browser ignores Tailwind's `@theme` at-rule, and the palette scale
// (`--color-coral-600`, which Parchment's `--text-accent` points at) lives in
// one, so it is replayed as plain `:root` declarations the way Tailwind emits it.
const MAIN_CSS = readFileSync(join(here, '../../styles/main.css'), 'utf8')
  .replace(
    "@import '../components/icons/app-icons.css';",
    readFileSync(join(here, '../icons/app-icons.css'), 'utf8')
  )
  .replace(/@theme(?:\s+inline)?\s*\{/g, ':root {');
const UTILITIES = `@layer utilities {
  .text-text-muted { color: var(--text-muted); }
  .text-text-default { color: var(--text-default); }
  .h-3\\.5 { height: 0.875rem; }
  .w-3\\.5 { width: 0.875rem; }
}
body { margin: 0; padding: 16px; background: var(--background-default); color: var(--text-default);
  font: 13px/18px Arial, sans-serif; }
.row { display: flex; align-items: center; gap: 8px; height: 28px; padding: 0 8px; }
.row[data-active] { background: var(--sidebar-active); }
.probe-accent { color: var(--text-accent); }
.probe-muted { color: var(--text-muted); }
.probe-default { color: var(--text-default); }
.sheet { display: grid; grid-template-columns: repeat(2, 220px); gap: 0 16px; }`;

const KINDS: Array<[string, ChatKindSource]> = [
  ['Chat', { name: 'Cohort query' }],
  ['ACP chat', { name: 'Renamed', acp: { client: 'Explorer' } }],
  ['Crew task', { name: 'Crew · #methods · Plot', working_dir: '/x/crew/tasks' }],
  ['Sub-agent', { name: 'Worker', session_type: 'sub_agent' }],
  ['Branch', { name: 'Fork', diverged_from: 's0' }],
  ['Application', { name: 'app:spec-002' }],
  ['Scheduled run', { name: 'Nightly', session_type: 'scheduled' }],
  ['Terminal', { name: 'zsh', session_type: 'terminal' }],
];

function sheet(): string {
  const rows = KINDS.flatMap(([label, session], i) =>
    (['public', 'private'] as const).map(
      (tier) =>
        `<div class="row"${i === 0 ? ' data-active' : ''}>${renderToStaticMarkup(
          <ChatKindIcon
            session={session}
            tier={tier}
            testId={`${label}-${tier}`}
            isActive={i === 0}
            // A caller that still passes the old 14px box: the slot must win.
            className="h-3.5 w-3.5"
          />
        )}<span>${label}${tier === 'private' ? ', private' : ''}</span></div>`
    )
  );
  return `<div class="sheet">${rows.join('')}</div>
    <span class="probe-accent">a</span><span class="probe-muted">m</span><span class="probe-default">d</span>`;
}

const html = (family: string, dark: boolean) =>
  `<!doctype html><html data-theme="${family}"${dark ? ' class="dark"' : ''}><head><meta charset="utf-8">` +
  `<style>${MAIN_CSS}</style><style>${UTILITIES}</style></head><body>${sheet()}</body></html>`;

/** Three chat tabs as the strip draws them: selected, at rest, and selected in
 * an unfocused group. The glyph sits inside the tab's inner button, as it does
 * in `ChatTabStrip`; the button gets Tailwind preflight's `color: inherit`. */
function tabsHtml(family: string, dark: boolean): string {
  const tab = (id: string, active: boolean, tier: 'public' | 'private') =>
    `<div class="br-tab" data-tab="${id}"${active ? ' data-active="true"' : ''}><button class="inner">${renderToStaticMarkup(
      <ChatKindIcon session={{ name: 'Cohort query' }} tier={tier} className="h-4 w-4" />
    )}<span class="title">${id}</span></button></div>`;
  return (
    `<!doctype html><html data-theme="${family}"${dark ? ' class="dark"' : ''}><head><meta charset="utf-8">` +
    `<style>${MAIN_CSS}</style><style>${UTILITIES}
      button.inner { color: inherit; font: inherit; background: none; border: 0; padding: 0;
        display: flex; align-items: center; gap: 8px; }
      .br-tab { color: var(--text-muted); }
    </style></head><body>` +
    `<div class="br-tabstrip">${tab('active', true, 'private')}${tab('rest', false, 'private')}</div>` +
    `<div class="br-tabstrip" data-group-active="false">${tab('unfocused', true, 'public')}</div>` +
    `<span class="probe-accent">a</span><span class="probe-muted">m</span></body></html>`
  );
}

/** One glyph per tier state: read as public, not yet read, read as private. */
function statesHtml(family: string, dark: boolean): string {
  const glyph = (id: string, tier?: 'public' | 'private') =>
    renderToStaticMarkup(
      <ChatKindIcon
        session={{ name: 'Cohort query' }}
        tier={tier}
        testId={id}
        className="h-4 w-4"
      />
    );
  return (
    `<!doctype html><html data-theme="${family}"${dark ? ' class="dark"' : ''}><head><meta charset="utf-8">` +
    `<style>${MAIN_CSS}</style><style>${UTILITIES}</style></head><body>` +
    `${glyph('public', 'public')}${glyph('unknown')}${glyph('private', 'private')}</body></html>`
  );
}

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

interface Paint {
  accent: string;
  muted: string;
  ink: string;
  glyphs: Array<{
    id: string;
    width: number;
    height: number;
    body: string;
    badge: string | null;
    plug: boolean;
    label: string | null;
  }>;
}

const paint = (page: Page): Promise<Paint> =>
  page.evaluate(() => {
    const color = (sel: string) => getComputedStyle(document.querySelector(sel)!).color;
    return {
      accent: color('.probe-accent'),
      muted: color('.probe-muted'),
      ink: color('.probe-default'),
      glyphs: [...document.querySelectorAll<SVGSVGElement>('svg.br-chat-kind-icon')].map((svg) => {
        const rect = svg.getBoundingClientRect();
        const badge = svg.querySelector('.br-icon-lock-badge rect');
        // The body's first drawn element: the nested base glyph when badged.
        const body = svg.querySelector(
          'g[mask] svg > :not(defs), :scope > path, :scope > rect, :scope > circle, :scope > line, :scope > polyline'
        );
        return {
          id: svg.getAttribute('data-testid') ?? '',
          width: rect.width,
          height: rect.height,
          body: body ? getComputedStyle(body).stroke : '',
          badge: badge ? getComputedStyle(badge).stroke : null,
          plug: !!body?.closest('svg.lucide-plug'),
          label: svg.getAttribute('aria-label'),
        };
      }),
    };
  });

describe('chat glyphs in a real engine', () => {
  let browser: Browser | null = null;

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found: skipping the chat glyph paint tests. ' +
          'Run `npx playwright install chromium` to enable them.'
      );
    }
  }, 60_000);

  afterAll(async () => {
    await browser?.close();
  });

  it('keeps line weight at every size without changing the mask or chart geometry', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await browser.newPage();
    try {
      const sample = renderToStaticMarkup(
        <>
          <Info size={14} />
          <Clock size={18} />
          <div className="br-empty-tile">
            <Skill />
          </div>
          <ChatKindIcon session={{ name: 'Cohort query' }} tier="private" />
          <svg viewBox="0 0 24 24" width="24" height="24">
            <circle id="data" cx="12" cy="12" r="10" strokeWidth={2} />
          </svg>
        </>
      );
      await page.setContent(`<!doctype html><style>${MAIN_CSS}</style>${sample}`);
      const marks = await page.evaluate(() => {
        const read = (selector: string) => {
          const style = getComputedStyle(document.querySelector(selector)!);
          return [style.strokeWidth, style.vectorEffect];
        };
        // The nested SVG is a viewport in the mask's 24-unit coordinate
        // system. Only the outer SVGs are boxes in the document's CSS layout.
        const base = document.querySelector<SVGSVGElement>('g[mask] svg')!;
        const transform = base.getScreenCTM()!;
        return {
          sizes: [...document.querySelectorAll('svg')]
            .filter((svg) => !svg.ownerSVGElement)
            .map((svg) => {
              const { width, height } = svg.getBoundingClientRect();
              return [width, height];
            }),
          viewport: [base.width.baseVal.value, base.height.baseVal.value],
          drawn: [base.width.baseVal.value * transform.a, base.height.baseVal.value * transform.d],
          strokes: [
            '.br-icon-info rect',
            '.lucide-clock circle',
            '.br-icon-skill path',
            'g[mask] svg path',
            '.br-icon-lock-badge rect',
          ].map(read),
          mask: read('mask rect'),
          chart: read('#data'),
        };
      });
      expect(marks.sizes).toEqual([16, 18, 20, 16, 24].map((size) => [size, size]));
      expect(marks.viewport).toEqual([24, 24]);
      for (const extent of marks.drawn) expect(extent).toBeCloseTo(16, 3);
      for (const stroke of marks.strokes) expect(stroke).toEqual(['1.25px', 'non-scaling-stroke']);
      expect(marks.mask).toEqual(['1.5px', 'none']);
      expect(marks.chart).toEqual(['2px', 'none']);
    } finally {
      await page.close();
    }
  });

  for (const family of ['parchment', 'alma-mater', 'roche-limit']) {
    for (const dark of [false, true]) {
      it(`${family} ${dark ? 'dark' : 'light'}: badge and body in the row ink, 16px`, async () => {
        if (!browser) return;
        const dir = process.env.WS_ICONS_SHOT_DIR;
        const page = await browser.newPage({
          viewport: { width: 520, height: 280 },
          deviceScaleFactor: dir ? 2 : 1,
        });
        try {
          await page.setContent(html(family, dark), { waitUntil: 'load' });
          const result = await paint(page);
          expect(result.glyphs).toHaveLength(KINDS.length * 2);
          // The accent must differ from the muted ink, or the check proves nothing.
          expect(result.accent).not.toBe(result.muted);
          for (const glyph of result.glyphs) {
            expect([glyph.width, glyph.height], glyph.id).toEqual([16, 16]);
            const acp = glyph.id.startsWith('ACP chat-');
            expect(glyph.plug, glyph.id).toBe(acp);
            if (acp) {
              expect(glyph.label, glyph.id).toBe(
                glyph.id.endsWith('-private') ? 'ACP chat, private' : 'ACP chat'
              );
            }
            const active = glyph.id.startsWith('Chat-');
            expect(glyph.body, glyph.id).toBe(active ? result.ink : result.muted);
            if (glyph.id.endsWith('-private')) {
              expect(glyph.badge, glyph.id).toBe(glyph.body);
            } else {
              expect(glyph.badge, glyph.id).toBeNull();
            }
          }
          if (dir) {
            await page.screenshot({
              path: join(dir, `chat-kinds-${family}-${dark ? 'dark' : 'light'}.png`),
            });
          }
        } finally {
          await page.close();
        }
      }, 30_000);
    }
  }
  /**
   * The strip's "active row". The tab family sets `color` on `.br-tab`, and the
   * glyph's own `text-text-muted` utility would pin it muted beside a
   * default-ink title; `.br-tab[data-active='true'] .br-chat-kind-icon` hands
   * the tab's ink back. Measured on all three families, both modes, and on an
   * unfocused group where the selected tab retains its default ink.
   */
  for (const family of ['parchment', 'alma-mater', 'roche-limit']) {
    for (const dark of [false, true]) {
      it(`${family} ${dark ? 'dark' : 'light'}: a tab glyph follows the tab's ink`, async () => {
        if (!browser) return;
        const page = await browser.newPage({ viewport: { width: 520, height: 200 } });
        try {
          await page.setContent(tabsHtml(family, dark), { waitUntil: 'load' });
          const ink = await page.evaluate(() => {
            const read = (id: string) => {
              const tab = document.querySelector<HTMLElement>(`[data-tab="${id}"]`)!;
              const svg = tab.querySelector<SVGSVGElement>('svg.br-chat-kind-icon')!;
              const badge = svg.querySelector('.br-icon-lock-badge rect');
              return {
                glyph: getComputedStyle(svg).color,
                title: getComputedStyle(tab.querySelector('.title')!).color,
                badge: badge ? getComputedStyle(badge).stroke : null,
              };
            };
            return {
              active: read('active'),
              rest: read('rest'),
              unfocused: read('unfocused'),
              muted: getComputedStyle(document.querySelector('.probe-muted')!).color,
              accent: getComputedStyle(document.querySelector('.probe-accent')!).color,
            };
          });
          // Active, focused strip: glyph and title share one ink, and it is not the muted one.
          expect(ink.active.glyph).toBe(ink.active.title);
          expect(ink.active.glyph).not.toBe(ink.muted);
          // A tab at rest keeps the muted body.
          expect(ink.rest.glyph).toBe(ink.muted);
          // The unfocused group loses the underline while retaining legible text.
          expect(ink.unfocused.title).toBe(ink.active.title);
          expect(ink.unfocused.glyph).toBe(ink.active.glyph);
          expect(ink.active.badge).toBe(ink.active.glyph);
          expect(ink.rest.badge).toBe(ink.rest.glyph);
        } finally {
          await page.close();
        }
      }, 30_000);
    }
  }

  it('dims a tier nobody has read and draws no badge for it', async () => {
    if (!browser) return;
    const page = await browser.newPage({ viewport: { width: 520, height: 120 } });
    try {
      await page.setContent(statesHtml('parchment', false), { waitUntil: 'load' });
      const states = await page.evaluate(() =>
        [...document.querySelectorAll<SVGSVGElement>('svg.br-chat-kind-icon')].map((svg) => ({
          id: svg.getAttribute('data-testid') ?? '',
          opacity: getComputedStyle(svg).opacity,
          badge: svg.querySelector('.br-icon-lock-badge') !== null,
        }))
      );
      expect(states).toEqual([
        { id: 'public', opacity: '1', badge: false },
        { id: 'unknown', opacity: '0.4', badge: false },
        { id: 'private', opacity: '1', badge: true },
      ]);
    } finally {
      await page.close();
    }
  }, 30_000);
});
