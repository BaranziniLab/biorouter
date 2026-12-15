// @vitest-environment node
/**
 * The app sidebar under the whole stylesheet, in a real layout engine: fills before lines (owner
 * message 13, R-27, design.md 9.11).
 *
 * `sidebarGeometry.browser.test.ts` measures the authored rows on stand-in markup. This file paints
 * the REAL `AppSidebar` (and `TitlebarControls`) bundled with esbuild, with `styles/main.css`
 * compiled by Tailwind from the classes the bundle uses plus the authored `sidebar.css`, in light
 * and dark, and asserts what the fill rules promise there:
 *
 * - the docked column has no divider and no resting outlines;
 * - rows rest clear and light with the sidebar's own fill steps;
 * - a trigger keeps its place while its menu is open (the ⋯ stays on its lit row, "View options"
 *   stays pressed on the strong fill), read by `aria-expanded`, because the tooltip wrapped around
 *   each trigger overwrites `data-state`;
 * - the rename editor's edge is a real border, so forced colours keep it;
 * - Crew's neutral count badge steps to the page ground on a lit row instead of vanishing into it;
 * - the titlebar controls hover on the strong fill;
 * - the column is a recessed ground (`.br-ground-recessed`): a filled control placed on it rests on
 *   the strong step, while a Note in the footer still steps its own buttons back to the page;
 * - a menu the pointer opened (a row's ⋯, View options) rings no row, and its first key brings the
 *   ring back (WS-PRIMITIVES-3, the fix for WS-SIDEBAR-2).
 *
 * Colours are compared with probes that paint the token itself, so a token value can change
 * without this file changing. Set `SIDEBAR_SHOTS_DIR` to also save light and dark screenshots.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { fontScale } from '../../../vite-plugins/fontScale.mjs';
import { windowButtonPosition } from '../../utils/windowButtons';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const SHOTS = process.env.SIDEBAR_SHOTS_DIR;
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));
const ORIGIN = 'http://sidebar.test';

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { ChatProvider } from '../../contexts/ChatContext';
import {
  useSidebar, SidebarInset, SidebarMenu, SidebarMenuButton, SidebarMenuItem, SidebarProvider,
} from '../ui/sidebar';
import { Badge } from '../ui/badge';
import { TitlebarControls } from '../Layout/TitlebarControls';
import AppSidebar from './AppSidebar';

// The Crew row as AppSidebar draws it with an unread count, at rest and current, on the sidebar's
// ground. (The real count needs a live Crew connection; the row's markup and classes are the same.)
function CrewRows() {
  return (
    <div id="crew-rows" className="bg-sidebar" style={{ width: 288, padding: 8, marginTop: 120 }}>
      <SidebarMenu className="br-nav-list">
        {['rest', 'current'].map((key) => (
          <SidebarMenuItem key={key}>
            <SidebarMenuButton
              id={'crew-' + key}
              className="br-nav-row"
              isActive={key === 'current'}
              aria-current={key === 'current' ? 'page' : undefined}
            >
              <svg className="br-nav-row-icon" viewBox="0 0 16 16" />
              <span className="br-nav-row-label">Crew</span>
              <Badge id={'badge-' + key} tone="neutral" className="br-nav-row-badge tabular-nums">3</Badge>
            </SidebarMenuButton>
          </SidebarMenuItem>
        ))}
      </SidebarMenu>
    </div>
  );
}

function Shell() {
  const { showRail } = useSidebar();
  const [chat, setChat] = React.useState<any>({ sessionId: 's2', name: 'Survival analysis', messages: [], workflow: null });
  return (
    <ChatProvider chat={chat} setChat={setChat}>
      <div className="biorouter-shell relative flex w-full" data-rail={showRail ? 'visible' : 'hidden'}>
        <TitlebarControls hidden={false} isMacOS />
        <AppSidebar onSelectSession={() => {}} currentPath="/pair" />
        <SidebarInset>
          <CrewRows />
        </SidebarInset>
      </div>
    </ChatProvider>
  );
}

createRoot(document.getElementById('root')!).render(
  <MemoryRouter initialEntries={['/pair?resumeSessionId=s2']}>
    <SidebarProvider>
      <Shell />
    </SidebarProvider>
  </MemoryRouter>
);
`;

/**
 * The window globals the real sidebar reads (the preload bridge and the app config). `daemon` is
 * what the main process says about the shared daemon: 'lost' shows the footer's notice.
 */
const stubs = (daemon: 'attached' | 'lost', platform = 'darwin') => `
window.electron = {
  platform: '${platform}',
  getUserActionKey: async () => 'test-key',
  createChatWindow: () => {},
  copyConversationId: async () => {},
  onUpdaterEvent: () => () => {},
  getUpdateState: async () => null,
  getDaemonConnection: async () => '${daemon}',
  onDaemonConnection: () => () => {},
  on: () => {},
  off: () => {},
};
window.appConfig = { get: (key) => (key === 'BIOROUTER_HOME_DIR' ? '/Users/me' : undefined) };
`;

const HOUR = 3_600_000;

/**
 * The newest instant for a fixture of chats spread over `span` ms that keeps every one of them on
 * one local calendar day: now, unless less than `span` has passed since midnight, then the minute
 * before it. A date-grouped view then holds the whole fixture under one heading at any hour (Today,
 * or Yesterday in the first hours of the day), and all of it moves to the next heading together
 * if midnight passes while the test runs. Built back from now alone, a fixture straddled midnight
 * in those hours, and a view that sorts inside each date group sorted Today's part on its own
 * (gate final 2: Sort by Name put "Chat 001" first at 00:14, not the whole list's "Chat 000").
 */
function oneDayEnd(span: number, now = Date.now()): number {
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  return now - midnight >= span ? now : midnight - 60_000;
}

function sessions() {
  const now = Date.now();
  const row = (i: number, ago: number, name: string, extra: Record<string, unknown> = {}) => ({
    id: `s${i}`,
    name,
    created_at: new Date(now - ago - 2 * HOUR).toISOString(),
    updated_at: new Date(now - ago).toISOString(),
    working_dir: '/Users/me/projects/cohort',
    message_count: 6,
    user_set_name: true,
    privacy_tier: 'public',
    ...extra,
  });
  return [
    row(1, 0.2 * HOUR, 'Which connections in the knowledge graph lead to better care?', {
      privacy_tier: 'private',
    }),
    row(2, 1 * HOUR, 'Survival analysis'),
    row(3, 2 * HOUR, 'Plot cohort survival (branch 2)', { diverged_from: 's2' }),
    row(4, 3 * HOUR, 'Volcano plot'),
    row(5, 26 * HOUR, 'Refactor the OMOP query helper'),
    row(6, 27 * HOUR, 'Nightly dedupe', { session_type: 'scheduled' }),
    row(7, 80 * HOUR, 'Draft the methods section'),
  ];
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

describe('the app sidebar under the whole stylesheet (R-27)', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the sidebar fill tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: {
        'process.env.NODE_ENV': '"production"',
        'process.env.ALPHA': 'false',
        'process.env.BIOROUTER_TUNNEL': 'true',
        // A production build: no development badge beside the wordmark.
        'import.meta.env': JSON.stringify({ MODE: 'production', DEV: false, PROD: true }),
      },
      loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    // The app imports the authored sidebar stylesheet from AppSidebar and RecentChats; the bundle
    // drops CSS imports, so it is appended here exactly as the app's bundler appends it.
    css =
      compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }])) +
      '\n' +
      readFileSync(resolve(here, 'sidebar.css'), 'utf8') +
      readFileSync(resolve(here, 'rail.css'), 'utf8') +
      readFileSync(resolve(here, '../Layout/shell.css'), 'utf8');
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  let scaled: Promise<string> | null = null;
  const scaledCss = () =>
    (scaled ??= postcss([fontScale()])
      .process(css, { from: undefined })
      .then((result) => result.css));

  /**
   * `list` swaps the chat list the daemon serves (`serve` answers each `/sessions/sidebar` URL,
   * and may take its time), the window size, and a script run before the app's own (`init`), for
   * the cases that watch the list itself rather than its paint. `scale` sets the Text size
   * preference's `--app-font-scale` and serves the stylesheet through the app's own font-scale
   * plugin, as the app's bundler does.
   */
  async function open(
    mode: 'light' | 'dark',
    forcedColors = false,
    daemon: 'attached' | 'lost' = 'attached',
    list: {
      serve?: (url: string) => unknown;
      height?: number;
      width?: number;
      init?: string;
      scale?: number;
      fixedTime?: number;
      platform?: 'darwin' | 'linux';
    } = {}
  ): Promise<Page> {
    const tab = await browser!.newPage({
      viewport: { width: list.width ?? 1200, height: list.height ?? 900 },
    });
    if (list.fixedTime !== undefined) await tab.clock.setFixedTime(list.fixedTime);
    if (forcedColors) await tab.emulateMedia({ forcedColors: 'active' });
    if (list.init) await tab.addInitScript(list.init);
    const html =
      `<!doctype html><html class="${mode === 'dark' ? 'dark' : ''}"` +
      (list.scale ? ` style="--app-font-scale: ${list.scale}"` : '') +
      `><head><style>${list.scale ? await scaledCss() : css}</style></head>` +
      `<body class="${(list.width ?? 1200) < 1170 ? 'biorouter-sidebar-compact' : ''}" style="margin:0"><div id="root"></div>` +
      `<script>${stubs(daemon, list.platform)}</script><script>${script.replace(/<\/script/gi, '<\\/script')}</script>` +
      `</body></html>`;
    await tab.route(`${ORIGIN}/**`, async (route) => {
      const url = route.request().url();
      if (url === `${ORIGIN}/`) {
        await route.fulfill({ status: 200, contentType: 'text/html', body: html });
      } else if (url.includes('/sessions/sidebar')) {
        await route.fulfill({
          status: 200,
          contentType: 'application/json',
          body: JSON.stringify(
            (await list.serve?.(url)) ?? {
              sessions: sessions(),
              has_more: false,
              next_cursor: null,
            }
          ),
        });
      } else {
        await route.fulfill({ status: 200, contentType: 'application/json', body: '{}' });
      }
    });
    await tab.goto(`${ORIGIN}/`);
    await tab.waitForSelector('[data-testid="recent-chat-s4"]', { timeout: 20_000 });
    // Let every colour transition settle before reading a colour.
    await tab.waitForTimeout(400);
    return tab;
  }

  /** The computed colour a probe inside `within` paints for `value` (a token, in that place). */
  const paint = (tab: Page, value: string, within = '[data-slot="sidebar-container"]') =>
    tab.evaluate(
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
  const ground = (tab: Page, selector: string) =>
    tab.evaluate((s) => getComputedStyle(document.querySelector(s)!).backgroundColor, selector);
  const settle = (tab: Page) => tab.waitForTimeout(250);
  const away = (tab: Page) => tab.mouse.move(1190, 890);

  /**
   * Every visible line the sidebar draws, by the element's test id or class. A line is a border
   * side with width and a colour that is not transparent, or a box-shadow.
   */
  const lines = (tab: Page) =>
    tab.evaluate(() => {
      const root = document.querySelector('[data-slot="sidebar-container"]')!;
      const clear = (c: string) => c === 'transparent' || /rgba\(.*,\s*0\)$/.test(c);
      const name = (el: Element) =>
        el.getAttribute('data-testid') ??
        el.getAttribute('data-slot') ??
        (el.getAttribute('class') ?? el.tagName).split(' ').slice(0, 2).join(' ');
      const out: string[] = [];
      for (const el of [root, ...root.querySelectorAll('*')]) {
        const cs = getComputedStyle(el);
        for (const side of ['Top', 'Right', 'Bottom', 'Left'] as const) {
          const width = parseFloat(cs.getPropertyValue(`border-${side.toLowerCase()}-width`));
          const style = cs.getPropertyValue(`border-${side.toLowerCase()}-style`);
          const color = cs.getPropertyValue(`border-${side.toLowerCase()}-color`);
          if (width > 0 && style !== 'none' && !clear(color)) out.push(`${name(el)}: ${side}`);
        }
        if (cs.boxShadow !== 'none') out.push(`${name(el)}: shadow`);
      }
      return out.sort();
    });

  it('keeps rail, dock, compact overlay and floor coordinates in CSS pixels', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [width, preference, expected] of [
      [1280, 216, 216],
      [1280, 260, 260],
      [1280, 360, 360],
      [1170, 360, 260],
      [1169, 360, 270],
      [815, 216, 270],
      [814, 260, 270],
      [721, 360, 270],
    ] as const) {
      const tab = await open('light', false, 'attached', {
        width,
        height: 800,
        init: `localStorage.setItem('biorouter:sidebar-width', '${preference}')`,
      });
      try {
        const rail = width >= 815;
        const docked = width >= 1170;
        const x = rail ? 84 : 0;
        const y = rail ? 10 : 0;
        const panelStart = x + (docked ? expected : 0);
        const column = tab.locator('#conversations-column');
        expect(await column.boundingBox(), `column at ${width}`).toEqual({
          x,
          y,
          width: expected,
          height: 800 - 2 * y,
        });
        expect(
          await tab.locator('[data-slot="sidebar-inset"]').boundingBox(),
          `panel at ${width}`
        ).toEqual({
          x: panelStart,
          y,
          width: width - panelStart - y,
          height: 800 - 2 * y,
        });
        expect(await tab.getByRole('img', { name: 'Biorouter', exact: true }).count()).toBe(1);
        expect(await tab.locator('[data-sidebar="trigger"]').count()).toBe(1);
        expect(await tab.locator('[data-slot="sidebar-resize-handle"]').isVisible()).toBe(docked);
        expect(await tab.locator('nav.shell-rail').count()).toBe(rail ? 1 : 0);
        expect(await tab.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
        const trigger = (await tab.getByTestId('sidebar-view-options').boundingBox())!;
        expect(trigger.height).toBe(28);
        expect(trigger.y).toBe(y + 8);
        expect(trigger.x + trigger.width).toBe(x + expected - 14);
        const action = await column
          .getByRole('button', { name: 'New chat', exact: true })
          .boundingBox();
        expect(action).toEqual({
          x: x + (docked ? 0 : 10),
          y: y + (rail ? 50 : 84),
          width: expected - (docked ? 10 : 20),
          height: 32,
        });
      } finally {
        await tab.close();
      }
    }
  }, 120_000);

  it('starts the rail below the macOS window buttons and keeps it full height elsewhere', async (ctx) => {
    if (!browser) return ctx.skip();
    // The group as macOS 26 draws it: three 14px circles, 23px apart.
    const buttons = (width: number) => ({ ...windowButtonPosition(width), width: 60, height: 14 });
    const middle = (box: { x: number; y: number; width: number; height: number }) => [
      box.x + box.width / 2,
      box.y + box.height / 2,
    ];
    const tops = (tab: Page) =>
      tab
        .locator('nav.shell-rail button.shell-btn')
        .evaluateAll((items) => items.map((item) => item.getBoundingClientRect().top));
    for (const [width, height] of [
      [1440, 1000],
      [1170, 769],
      [815, 705],
    ] as const) {
      const size = `${width}×${height}`;
      const mac = await open('light', false, 'attached', { width, height });
      const linux = await open('light', false, 'attached', { width, height, platform: 'linux' });
      try {
        const rail = (await mac.locator('nav.shell-rail').boundingBox())!;
        expect(rail, size).toEqual({ x: 10, y: 54, width: 64, height: height - 64 });
        const group = buttons(width);
        expect(middle(group), size).toEqual([middle(rail)[0], 10 + 44 / 2]);
        expect(group.y + group.height, size).toBeLessThan(rail.y);

        // The mark stays inside the shorter card.
        const mark = (await mac.locator('.shell-mark').boundingBox())!;
        expect(mark.y, size).toBeGreaterThanOrEqual(rail.y + 6);
        expect(mark.y + mark.height, size).toBeLessThanOrEqual((await tops(mac))[0]);

        // A development build's dot (this bundle is a release, so it is stood in for, on the
        // badge's own classes): 8px, in the card's top corner, clear of what the mark draws.
        for (const tab of [mac, linux]) {
          const { dot, card, ink } = await tab.locator('nav.shell-rail').evaluate((nav) => {
            const badge = document.createElement('div');
            badge.className = 'w-3 h-3 rounded-full';
            badge.dataset.testid = 'environment-badge';
            nav.append(badge);
            const rect = (node: Element) => node.getBoundingClientRect();
            const shapes = Array.from(nav.querySelectorAll('.shell-mark *'))
              .map(rect)
              .filter((r) => r.width > 0 && r.height > 0);
            const out = {
              dot: rect(badge),
              card: rect(nav),
              ink: Math.max(...shapes.map((r) => r.right)),
            };
            badge.remove();
            return out;
          });
          expect([dot.width, dot.height], size).toEqual([8, 8]);
          expect([card.right - dot.right, dot.top - card.top], size).toEqual([6, 6]);
          expect(Number.isFinite(ink), size).toBe(true);
          expect(dot.left - ink, size).toBeGreaterThanOrEqual(4);
        }

        // All of the canvas above the card moves the window, up to the conversations column.
        const strip = await mac.locator('nav.shell-rail').evaluate((nav) => {
          const before = getComputedStyle(nav, '::before');
          const box = nav.getBoundingClientRect();
          return {
            region: before.getPropertyValue('-webkit-app-region').trim(),
            left: box.left + parseFloat(before.left),
            right: box.right - parseFloat(before.right),
            top: box.top - parseFloat(before.height),
            bottom: box.bottom - parseFloat(before.bottom),
          };
        });
        expect(strip, size).toEqual({ region: 'drag', left: 0, right: 84, top: 0, bottom: 54 });

        expect(await linux.locator('nav.shell-rail').boundingBox(), `linux ${size}`).toEqual({
          x: 10,
          y: 10,
          width: 64,
          height: height - 20,
        });
        expect(
          await linux
            .locator('nav.shell-rail')
            .evaluate((nav) => getComputedStyle(nav, '::before').content),
          `linux ${size}`
        ).toBe('none');
        // Lowering the card moves no target, so one set of height breakpoints serves both.
        expect(await tops(mac), size).toEqual(await tops(linux));
      } finally {
        await mac.close();
        await linux.close();
      }
    }

    const narrow = await open('light', false, 'attached', { width: 814, height: 700 });
    try {
      const toggle = (await narrow.getByTestId('titlebar-sidebar-toggle').boundingBox())!;
      const group = buttons(814);
      expect(middle(group)[1]).toBe(middle(toggle)[1]);
      expect(group.x + group.width).toBeLessThan(toggle.x);
    } finally {
      await narrow.close();
    }
  }, 60_000);

  it('keeps every rail target clickable across simultaneous width and height changes', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open('light', false, 'attached', { width: 1200, height: 800 });
    const rail = tab.locator('nav.shell-rail');
    try {
      // Re-render the rail after the provider installs its width listener.
      // The next resize changes the width limit and folds the rail together.
      await tab.getByTestId('titlebar-sidebar-toggle').click();
      for (const [width, height, mode] of [
        [1024, 700, 'folded'],
        [1280, 800, 'normal'],
        [1024, 700, 'folded'],
        [815, 770, 'normal'],
        [815, 769, 'compact'],
        [815, 706, 'compact'],
        [815, 705, 'folded'],
        [815, 700, 'folded'],
        [814, 700, 'hidden'],
        [800, 700, 'hidden'],
        [815, 800, 'normal'],
      ] as const) {
        await tab.setViewportSize({ width, height });
        await tab.evaluate(
          () =>
            new Promise<void>((done) =>
              requestAnimationFrame(() => requestAnimationFrame(() => done()))
            )
        );
        const size = width + '×' + height;
        if (mode === 'hidden') {
          expect(await rail.count(), size).toBe(0);
          expect(await tab.getByTestId('titlebar-sidebar-toggle').isVisible(), size).toBe(true);
          continue;
        }
        expect(await rail.getAttribute('data-mode'), size).toBe(mode);
        const buttons = await rail.locator('button.shell-btn').evaluateAll((items) =>
          items.map((button) => {
            const box = button.getBoundingClientRect();
            const hits = [box.left + 5, box.left + box.width / 2, box.right - 5].every((x) =>
              [box.top + 5, box.top + box.height / 2, box.bottom - 5].every((y) =>
                button.contains(document.elementFromPoint(x, y))
              )
            );
            return {
              label: button.getAttribute('aria-label'),
              group: button.getAttribute('data-group'),
              hits,
            };
          })
        );
        expect(
          buttons.filter((button) => !button.hits),
          size
        ).toEqual([]);
        expect(
          buttons.map((button) => button.group),
          size
        ).toEqual([
          ...Array(4).fill('primary'),
          ...Array(mode === 'folded' ? 1 : 8).fill('components'),
          'settings',
          'toggle',
        ]);
        if (mode === 'folded') {
          await rail.getByRole('button', { name: /^Components/ }).click();
          const destinations = tab.getByRole('menuitem');
          await destinations.last().hover();
          expect(await destinations.count(), size).toBe(8);
          expect(
            await destinations.evaluateAll((items) =>
              items.every((item) => {
                const { x, y, width, height } = item.getBoundingClientRect();
                return item.contains(document.elementFromPoint(x + width / 2, y + height / 2));
              })
            ),
            size
          ).toBe(true);
        }
        await tab.getByTestId('sidebar-models-button').click({ timeout: 3000 });
        await tab.getByRole('menu').waitFor({ state: 'hidden', timeout: 3000 });
      }
    } finally {
      await tab.close();
    }
  }, 60_000);

  it('keeps the docked column free of additional lines', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      try {
        expect(await lines(tab), `${mode}: the column's lines`).toEqual([]);
        // Hovering a row and the view button adds a fill, never a line.
        await tab.hover('[data-testid="recent-chat-s4"]');
        await settle(tab);
        await tab.hover('[data-testid="sidebar-view-options"]');
        await settle(tab);
        expect((await lines(tab)).length, `${mode}: hover draws no line`).toBe(0);
      } finally {
        await tab.close();
      }
    }
  });

  it('rests rows clear and lights them with the sidebar’s fill steps', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      try {
        const clear = 'rgba(0, 0, 0, 0)';
        expect(await ground(tab, '[data-testid="recent-chat-s4"]')).toBe(clear);
        expect(await ground(tab, '[data-testid="recent-chat-s2"]'), `${mode} current row`).toBe(
          await paint(tab, 'var(--shell-active)')
        );
        await tab.hover('[data-testid="recent-chat-s4"]');
        await settle(tab);
        expect(await ground(tab, '[data-testid="recent-chat-s4"]'), `${mode} hovered row`).toBe(
          await paint(tab, 'var(--shell-hover)')
        );
      } finally {
        await tab.close();
      }
    }
  });

  it('keeps a row’s ⋯ on screen while its menu is open, and View options pressed', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      try {
        // The row's ⋯: the pointer leaves the row for the menu; the ⋯ must not vanish under it.
        await tab.hover('[data-testid="recent-chat-s4"]');
        await settle(tab);
        await tab.click('[data-testid="recent-chat-more-s4"]');
        await tab.getByRole('menuitem', { name: 'Diverge' }).hover();
        await settle(tab);
        const more = await tab.evaluate(() => {
          const button = document.querySelector('[data-testid="recent-chat-more-s4"]')!;
          const item = button.closest('.br-chat-row-item')!;
          return {
            expanded: button.getAttribute('aria-expanded'),
            opacity: getComputedStyle(button).opacity,
            trailing: getComputedStyle(item.querySelector('.br-chat-row-trailing')!).opacity,
          };
        });
        expect(more, `${mode}: ⋯ with its menu open`).toEqual({
          expanded: 'true',
          opacity: '1',
          trailing: '0',
        });
        expect(await ground(tab, '[data-testid="recent-chat-s4"]'), `${mode} lit row`).toBe(
          await paint(tab, 'var(--shell-hover)')
        );
        // ...and the ⋯ itself pressed on the strong fill, one step past its lit row, as every
        // trigger whose menu a click opened (H4). It rested clear on the lit row.
        expect(
          await ground(tab, '[data-testid="recent-chat-more-s4"]'),
          `${mode}: the ⋯ pressed while its menu is open`
        ).toBe(await paint(tab, 'var(--background-fill-strong)'));
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, `sidebar-more-open-${mode}.png`),
            clip: { x: 0, y: 200, width: 520, height: 320 },
          });
        }
        await tab.keyboard.press('Escape');
        await settle(tab);

        // View options: pressed on the strong fill while its menu is open, clear once it closes.
        const view = '[data-testid="sidebar-view-options"]';
        await tab.click(view);
        await away(tab);
        await settle(tab);
        expect(await ground(tab, view), `${mode}: View options pressed`).toBe(
          await paint(tab, 'var(--shell-active)')
        );
        // Closed with a key, focus comes back to it and shows...
        await tab.keyboard.press('Escape');
        await tab.waitForTimeout(600);
        expect(await ground(tab, view), `${mode}: View options focused by a key close`).toBe(
          'rgba(0, 0, 0, 0)'
        );
        // ...and once focus moves on, it rests clear again.
        await tab.mouse.click(1190, 890);
        await settle(tab);
        expect(await ground(tab, view), `${mode}: View options at rest`).toBe('rgba(0, 0, 0, 0)');
      } finally {
        await tab.close();
      }
    }
  });

  it('edges the rename editor with a real border on the page ground, kept in forced colours', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const forced of [false, true]) {
      const tab = await open('light', forced);
      try {
        await tab.focus('[data-testid="recent-chat-s4"]');
        await tab.keyboard.press('F2');
        const input = tab.getByRole('textbox', { name: /Rename chat/ });
        await input.waitFor();
        const editor = await input.evaluate((el) => {
          const cs = getComputedStyle(el);
          const row = el.closest('.br-chat-row')!.getBoundingClientRect();
          const box = el.getBoundingClientRect();
          return {
            width: cs.borderTopWidth,
            style: cs.borderTopStyle,
            color: cs.borderTopColor,
            shadow: cs.boxShadow,
            ground: cs.backgroundColor,
            textX: box.left + parseFloat(cs.borderLeftWidth) + parseFloat(cs.paddingLeft),
            height: box.height,
            inset: box.top - row.top,
          };
        });
        expect(editor.width).toBe('1px');
        expect(editor.style).toBe('solid');
        expect(editor.shadow).toBe('none');
        expect(editor.color).not.toBe('rgba(0, 0, 0, 0)');
        if (!forced) {
          expect(editor.color).toBe(await paint(tab, 'var(--border-focus)'));
          expect(editor.ground).toBe(await paint(tab, 'var(--background-default)'));
          if (SHOTS) {
            await tab.screenshot({
              path: resolve(SHOTS, 'sidebar-rename-light.png'),
              clip: { x: 0, y: 200, width: 320, height: 200 },
            });
          }
        }
        // No layout shift: the 24px editor sits 4px into the 32px row, text on the label column.
        expect(editor.height).toBe(24);
        expect(editor.inset).toBe(4);
        expect(Math.abs(editor.textX - 120)).toBeLessThanOrEqual(0.5);
      } finally {
        await tab.close();
      }
    }
  });

  it('steps Crew’s count badge to the page ground on a lit row, so it never vanishes into it', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      try {
        const strong = await paint(tab, 'var(--background-fill-strong)', '#crew-rows');
        const page = await paint(tab, 'var(--background-default)', '#crew-rows');
        expect(await ground(tab, '#badge-rest'), `${mode}: at rest`).toBe(strong);
        expect(await ground(tab, '#badge-current'), `${mode}: on the current row`).toBe(page);
        expect(await ground(tab, '#badge-current')).not.toBe(await ground(tab, '#crew-current'));
        await tab.hover('#crew-rest');
        await settle(tab);
        expect(await ground(tab, '#badge-rest'), `${mode}: on a hovered row`).toBe(page);
        if (SHOTS) {
          await tab
            .locator('#crew-rows')
            .screenshot({ path: resolve(SHOTS, `crew-badge-${mode}.png`) });
        }
      } finally {
        await tab.close();
      }
    }
  });

  it('floats a row’s hover card 8px clear of the pane divider, not on it', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open('light');
    try {
      await tab.hover('[data-testid="recent-chat-s1"]');
      // Radix renders the content twice inside the card (the text and a hidden copy for the
      // tooltip role); either one finds the card.
      await tab
        .locator('[data-side] [data-testid="recent-chat-summary-s1"]')
        .first()
        .waitFor({ timeout: 5_000 });
      await tab.waitForTimeout(300);
      const gap = await tab.evaluate(() => {
        const card = document
          .querySelector('[data-side] [data-testid="recent-chat-summary-s1"]')!
          .closest('[data-side]')!
          .getBoundingClientRect();
        const column = document
          .querySelector('[data-slot="sidebar-container"]')!
          .getBoundingClientRect();
        return card.left - column.right;
      });
      expect(Math.abs(gap - 8), `card to divider: ${gap}`).toBeLessThanOrEqual(0.5);
      if (SHOTS) {
        await tab.screenshot({
          path: resolve(SHOTS, 'sidebar-hover-card-light.png'),
          clip: { x: 0, y: 200, width: 700, height: 200 },
        });
      }
    } finally {
      await tab.close();
    }
  });

  it('keeps the floor toggle reachable over the open column', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode, false, 'attached', { width: 721 });
      try {
        const toggle = tab.getByTestId('titlebar-sidebar-toggle');
        expect(await toggle.boundingBox()).toEqual({ x: 76, y: 8, width: 28, height: 28 });
        expect(await tab.getByTestId('titlebar-new-window').count()).toBe(0);
        await toggle.hover();
        await settle(tab);
        expect(await ground(tab, '[data-testid="titlebar-sidebar-toggle"]')).toBe(
          await paint(tab, 'var(--background-fill-strong)')
        );
        await toggle.click();
        expect(await toggle.getAttribute('aria-pressed')).toBe('false');
      } finally {
        await tab.close();
      }
    }
  });

  it('is a recessed ground: a filled control on it rests on the strong step, a Note still steps its buttons back', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode, false, 'lost');
      try {
        await tab.waitForSelector('[data-testid="daemon-restart-notice"]');
        await settle(tab);
        const inner = '[data-slot="sidebar-inner"]';
        const strong = await paint(tab, 'var(--background-fill-strong)', inner);
        const rest = await paint(tab, 'var(--background-fill)', inner);
        const page = await paint(tab, 'var(--background-default)', inner);
        // A filled control placed straight on the column (a probe with the shared rest class).
        const probe = () =>
          tab.evaluate((selector) => {
            const el = document.createElement('div');
            el.className = 'br-fill-rest';
            document.querySelector(selector)!.append(el);
            const colour = getComputedStyle(el).backgroundColor;
            el.remove();
            return colour;
          }, inner);
        expect(await probe(), `${mode}: a filled control on the column`).toBe(strong);
        // The instrument can fail: without the class the same probe rests on the page's rest fill,
        // which is 1.03:1 off the sidebar and draws almost nothing.
        await tab.evaluate((selector) => {
          document.querySelector(selector)!.classList.remove('br-ground-recessed');
        }, inner);
        expect(await probe(), `${mode}: the same probe off the recessed ground`).toBe(rest);
        await tab.evaluate((selector) => {
          document.querySelector(selector)!.classList.add('br-ground-recessed');
        }, inner);
        // The footer's Note is a filled box: its secondary button rests on the page ground, not
        // on a fill beside the Note's own.
        const retry = tab.getByRole('button', { name: 'Try again' });
        expect(await retry.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe(page);
        expect(strong).not.toBe(page);
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, `sidebar-daemon-notice-${mode}.png`),
            clip: { x: 0, y: 640, width: 320, height: 260 },
          });
        }
      } finally {
        await tab.close();
      }
    }
  });

  it('rings no row in a menu the pointer opened, and the first key brings the ring back', async (ctx) => {
    if (!browser) return ctx.skip();
    const active = (tab: Page) =>
      tab.evaluate(() => {
        const el = document.activeElement as HTMLElement;
        return {
          role: el.getAttribute('role'),
          label: (el.textContent ?? '').trim(),
          surface: el.closest('[data-menu-input]')?.getAttribute('data-menu-input') ?? null,
          shadow: getComputedStyle(el).boxShadow,
        };
      });
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      // A step that never finds its target fails by name, not by the test's own timeout.
      tab.setDefaultTimeout(8_000);
      try {
        // A chat row's menu: click the ⋯, point at Diverge.
        await tab.hover('[data-testid="recent-chat-s4"]');
        await settle(tab);
        await tab.click('[data-testid="recent-chat-more-s4"]');
        await tab.getByRole('menuitem', { name: 'Diverge' }).hover();
        await settle(tab);
        const pointed = await active(tab);
        expect(pointed, `${mode}: pointed-at row in the row menu`).toMatchObject({
          role: 'menuitem',
          // The label, then its letter.
          label: 'DivergeD',
          surface: 'pointer',
          shadow: 'none',
        });
        await tab.keyboard.press('ArrowDown');
        await settle(tab);
        const keyed = await active(tab);
        expect(keyed.surface, `${mode}: the menu is now driven by keys`).toBe('key');
        expect(keyed.shadow, `${mode}: the focused row rings again`).toMatch(/inset/);
        await tab.keyboard.press('Escape');
        await settle(tab);

        await tab.click('[data-testid="sidebar-view-options"]');
        await tab.getByRole('menuitemradio').first().hover();
        await settle(tab);
        expect(await active(tab), `${mode}: pointed-at radio row`).toMatchObject({
          role: 'menuitemradio',
          surface: 'pointer',
          shadow: 'none',
        });
        await tab.keyboard.press('ArrowDown');
        await settle(tab);
        const radio = await active(tab);
        expect(radio.role).toBe('menuitemradio');
        expect(radio.shadow, `${mode}: the radio row rings on a key`).toMatch(/inset/);
      } finally {
        await tab.close();
      }
    }
  });

  /**
   * Vision V1-R8-1: Delete chosen with the pointer, then the dialog closed. Escape (or Cancel
   * pressed with a key) left focus on `<body>`, so the next Tab began at "Toggle sidebar". It now
   * goes back to the control the menu came from, ringed; a pointer Cancel leaves it alone, so no
   * row keeps its ⋯ pinned once the pointer has gone.
   */
  it('gives focus back to the row after a pointer Delete is dismissed with a key, and not after a click', async (ctx) => {
    if (!browser) return ctx.skip();
    const focus = (tab: Page) =>
      tab.evaluate(() => {
        const el = document.activeElement as HTMLElement;
        return {
          testId: el?.getAttribute('data-testid') ?? el?.tagName ?? null,
          ringed: el ? el.matches(':focus-visible') : false,
        };
      });
    const moreShown = (tab: Page) =>
      tab.evaluate(
        () =>
          getComputedStyle(document.querySelector('[data-testid="recent-chat-more-s4"]')!).opacity
      );
    const askDelete = async (tab: Page, from: 'right-click' | 'more') => {
      if (from === 'right-click') {
        await tab.click('[data-testid="recent-chat-s4"]', { button: 'right' });
      } else {
        await tab.hover('[data-testid="recent-chat-s4"]');
        await settle(tab);
        await tab.click('[data-testid="recent-chat-more-s4"]');
      }
      await tab.getByRole('menuitem', { name: 'Delete chat…' }).click();
      await tab.getByRole('dialog').waitFor();
      await settle(tab);
    };
    const dialogGone = async (tab: Page) => {
      await tab.getByRole('dialog').waitFor({ state: 'detached' });
      await tab.waitForTimeout(400);
    };
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      tab.setDefaultTimeout(8_000);
      try {
        // Right-click, Delete chat…, Escape: the row, with its ring, and the next Tab stays in it.
        await askDelete(tab, 'right-click');
        await tab.keyboard.press('Escape');
        await dialogGone(tab);
        expect(await focus(tab), `${mode}: right-click, Escape`).toEqual({
          testId: 'recent-chat-s4',
          ringed: true,
        });
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, `sidebar-delete-escape-${mode}.png`),
            clip: { x: 0, y: 120, width: 360, height: 300 },
          });
        }
        await tab.keyboard.press('Tab');
        expect((await focus(tab)).testId, `${mode}: the next Tab`).toBe('recent-chat-more-s4');

        // The row's ⋯, Delete chat…, then Cancel pressed with a key: back on the ⋯.
        await tab.mouse.click(1190, 890);
        await askDelete(tab, 'more');
        const onCancel = () => tab.evaluate(() => document.activeElement?.textContent?.trim());
        for (let step = 0; step < 4 && (await onCancel()) !== 'Cancel'; step += 1) {
          await tab.keyboard.press('Tab');
        }
        expect(await onCancel(), `${mode}: keys reach Cancel`).toBe('Cancel');
        await tab.keyboard.press('Enter');
        await dialogGone(tab);
        expect(await focus(tab), `${mode}: ⋯, Cancel by key`).toEqual({
          testId: 'recent-chat-more-s4',
          ringed: true,
        });

        // Cancel clicked: focus is left alone, and the ⋯ goes once the pointer leaves the row.
        await tab.mouse.click(1190, 890);
        await askDelete(tab, 'right-click');
        await tab.getByRole('button', { name: 'Cancel' }).click();
        await dialogGone(tab);
        await away(tab);
        await settle(tab);
        expect((await focus(tab)).testId, `${mode}: right-click, Cancel clicked`).toBe('BODY');
        expect(await moreShown(tab), `${mode}: no ⋯ pinned after a click`).toBe('0');
      } finally {
        await tab.close();
      }
    }
  });

  /**
   * WS-TOKENS-10 (vision V1-R2-5): a nav row is one ink. Its icon wears `--sidebar-icon`, the
   * muted label ink, at rest, and the label's own ink once the row is lit; the icon used to stay
   * muted beside a default-ink label on hover and on the current row.
   */
  it('uses muted icons at rest and full ink on hover in the floor menu', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode, false, 'attached', { width: 721 });
      try {
        const inks = (rowSelector: string) =>
          tab.evaluate((selector) => {
            const row = document.querySelector(selector);
            const ink = (part: string) => {
              const el = row?.querySelector(part);
              return el ? getComputedStyle(el).color : `${selector} has no ${part}`;
            };
            return {
              icon: ink('.br-nav-row-icon, .br-nav-chevron'),
              label: ink('.br-nav-row-label'),
            };
          }, rowSelector);
        const muted = await paint(tab, 'var(--text-muted)');
        const ink = await paint(tab, 'var(--text-default)');
        const home = '[data-testid="sidebar-home-button"]';

        await away(tab);
        await settle(tab);
        expect(await inks(home), `${mode}: at rest`).toEqual({ icon: muted, label: ink });
        for (const row of [home, '[data-testid="sidebar-components-disclosure"]']) {
          await tab.hover(row);
          await settle(tab);
          expect(await inks(row), `${mode}: ${row} hovered`).toEqual({ icon: ink, label: ink });
        }
        // The current row: the harness's Crew row drawn current (AppSidebar's own markup).
        await away(tab);
        await settle(tab);
        expect(await inks('#crew-current'), `${mode}: current row`).toEqual({
          icon: ink,
          label: ink,
        });
      } finally {
        await tab.close();
      }
    }
  });

  /**
   * Vision round 2, the list itself under a real layout and real pointer events (jsdom has
   * neither, so the unit tests stand in a ResizeObserver and fire pointer events by hand).
   */
  describe('the list in a real engine (vision round 2)', () => {
    const scrollBox = (tab: Page) =>
      tab.evaluate(() => {
        const el = document.querySelector('[data-testid="recent-chat-scroll"]')!;
        return {
          client: el.clientHeight,
          scroll: el.scrollHeight,
          rows: el.querySelectorAll('[data-row^="chat:"]').length,
        };
      });

    it('reads the next page when its box grows past the rows it holds (V1-R2-1)', async (ctx) => {
      if (!browser) return ctx.skip();
      const TOTAL = 60;
      const now = oneDayEnd((TOTAL - 1) * 60_000);
      const requested: URLSearchParams[] = [];
      // The default view pages by 10 from an opaque cursor, as the daemon does.
      const serve = (url: string) => {
        const query = new URL(url).searchParams;
        requested.push(query);
        if (query.get('origin') === 'acp') {
          return { sessions: [], total: 0, has_more: false, next_cursor: null };
        }
        const from = Number(query.get('cursor') ?? 0);
        const limit = Number(query.get('limit') ?? 10);
        const rows = Array.from({ length: Math.min(limit, TOTAL - from) }, (_, i) => ({
          id: `s${from + i + 1}`,
          name: `Chat ${from + i + 1}`,
          created_at: new Date(now - (from + i) * 60_000).toISOString(),
          updated_at: new Date(now - (from + i) * 60_000).toISOString(),
          working_dir: '/Users/me/projects/cohort',
          message_count: 2,
          user_set_name: true,
          privacy_tier: 'public',
        }));
        const next = from + rows.length;
        return {
          sessions: rows,
          total: TOTAL,
          has_more: next < TOTAL,
          next_cursor: next < TOTAL ? String(next) : null,
        };
      };
      const tab = await open('light', false, 'attached', { serve, height: 420 });
      try {
        await settle(tab);
        const short = await scrollBox(tab);
        expect(short.scroll, 'ten rows overflow the short list').toBeGreaterThan(short.client);
        expect(requested.map((q) => q.get('origin')).sort()).toEqual(['acp', 'regular']);
        expect(requested.every((q) => !q.has('cursor'))).toBe(true);

        // The window grows: the same ten rows now leave room, and nothing scrolls.
        await tab.setViewportSize({ width: 1200, height: 1400 });
        await expect
          .poll(
            () => requested.some((q) => q.get('origin') === 'regular' && q.get('cursor') === '10'),
            { timeout: 5_000 }
          )
          .toBe(true);
        expect(requested.filter((q) => q.get('origin') === 'acp')).toHaveLength(1);
        await expect
          .poll(
            async () => {
              const box = await scrollBox(tab);
              return box.scroll > box.client || box.rows === TOTAL;
            },
            { timeout: 5_000 }
          )
          .toBe(true);
      } finally {
        await tab.close();
      }
    });

    it('moves a renamed chat to the top at once while the pointer rests on the list (V1-R2-4)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await open('light');
      try {
        const order = () =>
          tab.evaluate(() =>
            [
              ...document.querySelectorAll(
                '[data-testid="recent-chat-scroll"] [data-row^="chat:"]'
              ),
            ].map((el) => el.getAttribute('data-row'))
          );
        expect((await order())[0]).toBe('chat:s1');

        // The usual way: right-click, Rename, type, Enter, with the pointer still on the list.
        await tab.click('[data-testid="recent-chat-s7"]', { button: 'right' });
        await tab.getByRole('menuitem', { name: /^Rename/ }).click();
        const input = tab.getByRole('textbox', { name: /Rename chat/ });
        await input.waitFor();
        await tab.hover('[data-testid="recent-chat-s3"]');
        await input.fill('Methods draft');
        await input.press('Enter');

        await expect.poll(async () => (await order())[0], { timeout: 2_000 }).toBe('chat:s7');
        const after = await tab.evaluate(() => ({
          hovered: document.querySelector('[data-testid="recent-chat-scroll"]')!.matches(':hover'),
          focused: document.activeElement?.getAttribute('data-row'),
        }));
        expect(after).toEqual({ hovered: true, focused: 'chat:s7' });
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, 'sidebar-renamed-moves-light.png'),
            clip: { x: 0, y: 0, width: 600, height: 700 },
          });
        }
      } finally {
        await tab.close();
      }
    });

    /**
     * `total` chats, newest first, under Group by None (line N of the list is chat `s{N + 1}`), or
     * under Group by Folder with `perFolder` chats in each folder, the folders in the same order,
     * or under `groupBy` when it is given (Date puts every chat under one heading, `oneDayEnd`).
     */
    const openLongList = (
      total: number,
      options: { scale?: number; perFolder?: number; groupBy?: 'date'; fixedTime?: number } = {}
    ) => {
      const now = oneDayEnd((total - 1) * 1_000, options.fixedTime);
      const all = Array.from({ length: total }, (_, i) => ({
        id: `s${i + 1}`,
        name: `Chat ${i + 1}`,
        created_at: new Date(now - i * 1_000).toISOString(),
        updated_at: new Date(now - i * 1_000).toISOString(),
        working_dir: options.perFolder
          ? `/Users/me/projects/p${Math.floor(i / options.perFolder)}`
          : '/Users/me/projects/cohort',
        message_count: 2,
        user_set_name: true,
        privacy_tier: 'public',
      }));
      const serve = (url: string) => {
        const query = new URL(url).searchParams;
        const from = Number(query.get('cursor') ?? 0);
        const rows = all.slice(from, from + Number(query.get('limit') ?? 10));
        const next = from + rows.length;
        return {
          sessions: rows,
          has_more: next < total,
          next_cursor: next < total ? String(next) : null,
        };
      };
      const stored = JSON.stringify({
        v: 1,
        groupBy: options.groupBy ?? (options.perFolder ? 'folder' : 'none'),
        sortBy: 'activity',
      });
      return open('light', false, 'attached', {
        serve,
        scale: options.scale,
        fixedTime: options.fixedTime,
        init: `localStorage.setItem('biorouter:sidebar-chat-view', ${JSON.stringify(stored)});`,
      });
    };

    /** Scroll to the end until every chat is in reach, then to `fraction` of the way down. */
    const scrollLongList = async (tab: Page, fraction: number) => {
      let height = 0;
      for (let i = 0; i < 20; i++) {
        const next = await tab.evaluate(() => {
          const el = document.querySelector('[data-testid="recent-chat-scroll"]')!;
          el.scrollTop = el.scrollHeight;
          return el.scrollHeight;
        });
        await tab.waitForTimeout(100);
        if (next === height) break;
        height = next;
      }
      await tab.evaluate((f) => {
        const el = document.querySelector('[data-testid="recent-chat-scroll"]')!;
        el.scrollTop = el.scrollHeight * f;
      }, fraction);
      await tab.waitForTimeout(200);
    };

    /**
     * What the list draws: rows and the lines the placeholders stand for, the list's height, the
     * line pitch averaged over the rows in view, every visible row not on its own line (more than
     * a pixel off line N × `pitch`, where it sits with every row drawn), and the placeholders in
     * view.
     */
    const readLongList = (tab: Page, expectedPitch = 34) =>
      tab.evaluate((pitch) => {
        const scroll = document.querySelector('[data-testid="recent-chat-scroll"]')!;
        const box = scroll.getBoundingClientRect();
        const list = scroll.querySelector('ul')!;
        const listTop = list.getBoundingClientRect().top;
        const rows = [...list.querySelectorAll<HTMLElement>('button[data-row^="chat:"]')];
        const lineOf = (row: Element) =>
          Number(row.getAttribute('data-row')!.slice('chat:s'.length)) - 1;
        const visible = rows.filter((row) => {
          const rect = row.getBoundingClientRect();
          return rect.bottom > box.top && rect.top < box.bottom;
        });
        const first = visible[0];
        const last = visible[visible.length - 1];
        const gaps = [...list.querySelectorAll<HTMLElement>('.br-chat-row-gap')];
        return {
          drawn: rows.length,
          lines:
            rows.length +
            gaps.reduce(
              (sum, gap) => sum + Number(gap.style.getPropertyValue('--br-gap-lines')),
              0
            ),
          listHeight: list.getBoundingClientRect().height,
          rowHeight: first?.getBoundingClientRect().height ?? NaN,
          pitch:
            visible.length < 2
              ? NaN
              : (last.getBoundingClientRect().top - first.getBoundingClientRect().top) /
                (lineOf(last) - lineOf(first)),
          visible: visible.length,
          misplaced: visible
            .map((row) => {
              const top = row.getBoundingClientRect().top - listTop;
              return Math.abs(top - lineOf(row) * pitch) <= 1
                ? null
                : `${row.getAttribute('data-row')}@${top.toFixed(1)}`;
            })
            .filter(Boolean),
          gapsInView: gaps.filter((gap) => {
            const rect = gap.getBoundingClientRect();
            return rect.bottom > box.top && rect.top < box.bottom;
          }).length,
        };
      }, expectedPitch);

    /**
     * Vision V1-R2-2, round 4 (R-28). The list grew as it was scrolled and never shrank: after a
     * scroll to its end every chat was a mounted row, and with 5,542 drawn a right-click took
     * about 2.2 s, most of it restyling them. Now only the lines near the viewport are rows; the
     * rest are placeholders, and every row must still sit exactly where it would with all of them
     * drawn: line N of the list at N × 34px (a 32px row and the list's 2px), and the list exactly
     * as tall as its lines. Home still reaches the first chat, and the right-click menu is not
     * modal, so it leaves <body> alone.
     */
    it('draws only the rows near the viewport, each where it would be (V1-R2-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const TOTAL = 400;
      const tab = await openLongList(TOTAL);
      try {
        await scrollLongList(tab, 0.5);
        const state = await readLongList(tab);
        expect(state.lines, 'every chat is in reach').toBe(TOTAL);
        expect(state.pitch).toBe(34);
        expect(state.listHeight, 'the list is as tall as its lines').toBe(TOTAL * 34 - 2);
        expect(state.visible).toBeGreaterThan(10);
        expect(state.misplaced, 'every visible row on its own line').toEqual([]);
        expect(state.gapsInView, 'no placeholder shows').toBe(0);
        expect(state.drawn, 'only the rows near the viewport are drawn').toBeLessThan(80);

        // The right-click menu opens on a visible row and leaves <body> alone.
        const target = await tab.evaluate(() => {
          const scroll = document.querySelector('[data-testid="recent-chat-scroll"]')!;
          const box = scroll.getBoundingClientRect();
          const row = [...scroll.querySelectorAll('button[data-row^="chat:"]')].find(
            (el) => el.getBoundingClientRect().top > box.top + 100
          )!;
          return row.getAttribute('data-testid')!;
        });
        await tab.click(`[data-testid="${target}"]`, { button: 'right' });
        await tab.getByRole('menuitem', { name: /^Rename/ }).waitFor();
        expect(await tab.evaluate(() => document.body.style.pointerEvents)).toBe('');
        await tab.keyboard.press('Escape');
        await tab.getByRole('menu').waitFor({ state: 'detached' });

        // Home from a row in the middle reaches the first chat.
        await tab.focus(`[data-testid="${target}"]`);
        await tab.keyboard.press('Home');
        await expect
          .poll(() => tab.evaluate(() => document.activeElement?.getAttribute('data-row')))
          .toBe('chat:s1');
      } finally {
        await tab.close();
      }
    });

    /**
     * The same list under the Large text preference (`--app-font-scale` 1.15): the rows and the
     * list's 2px scale with the type (`vite-plugins/fontScale.mjs`), so a line is 39.1px.
     * Read at 34px, the lines in view came out 15% too far down the list, so from the middle on
     * the view showed placeholder where rows should be; and a placeholder that kept its 2px
     * unscaled drifted from the rows it stands for.
     */
    it('keeps the rows near the viewport drawn under Large text (V1-R2-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const TOTAL = 400;
      const tab = await openLongList(TOTAL, { scale: 1.15 });
      try {
        for (const fraction of [0.5, 0.9]) {
          await scrollLongList(tab, fraction);
          const pitch = (32 + 2) * 1.15;
          const state = await readLongList(tab, pitch);
          expect(state.lines, 'every chat is in reach').toBe(TOTAL);
          expect(state.visible, `${fraction}: rows in view`).toBeGreaterThan(10);
          expect(state.pitch, 'a line scales with the type').toBeCloseTo(39.1, 1);
          expect(state.gapsInView, `${fraction}: no placeholder shows`).toBe(0);
          expect(state.misplaced, `${fraction}: every visible row on its own line`).toEqual([]);
          expect(
            Math.abs(state.listHeight - (TOTAL * pitch - 2.3)),
            'the list is as tall as its lines'
          ).toBeLessThanOrEqual(1);
        }
      } finally {
        await tab.close();
      }
    });

    const focusedRow = (tab: Page) =>
      tab.evaluate(() => document.activeElement?.getAttribute('data-row') ?? null);
    const scrollListTo = async (tab: Page, fraction: number) => {
      await tab.evaluate((f) => {
        const el = document.querySelector('[data-testid="recent-chat-scroll"]')!;
        el.scrollTop = el.scrollHeight * f;
      }, fraction);
      await tab.waitForTimeout(200);
    };

    /**
     * What the person reaches is unchanged by drawing only the rows near the viewport (V1-R2-2,
     * round 4), with the list scrolled away under them by the wheel:
     * - ArrowDown on the focused row goes to the line below it, not to the first row drawn far
     *   down the list (the list comes back to the row first, as moving focus there would);
     * - the single Tab stop is still the current chat, wherever the list is scrolled;
     * - a row's ⋯ menu opened with the pointer stays open, its row drawn, as the list scrolls.
     */
    it('keeps the keyboard and the ⋯ menu where they were while the list scrolls (V1-R2-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openLongList(400);
      try {
        await scrollLongList(tab, 0);
        await tab.focus('[data-testid="recent-chat-s5"]');
        await scrollListTo(tab, 0.5);
        expect(await focusedRow(tab), 'focus stays on its row').toBe('chat:s5');
        await tab.keyboard.press('ArrowDown');
        expect(await focusedRow(tab), 'ArrowDown reaches the next line').toBe('chat:s6');
        await scrollListTo(tab, 0.5);
        await tab.keyboard.press('ArrowUp');
        expect(await focusedRow(tab), 'ArrowUp reaches the line above').toBe('chat:s5');

        // Tabbing into the list lands on the current chat (s2), however far the list scrolled.
        await scrollListTo(tab, 0.5);
        await tab.focus('[data-testid="sidebar-view-options"]');
        for (let i = 0; i < 6; i++) {
          await tab.keyboard.press('Tab');
          const inList = await tab.evaluate(
            () => !!document.activeElement?.closest('[data-testid="recent-chat-scroll"]')
          );
          if (inList) break;
        }
        expect(await focusedRow(tab), 'the Tab stop is the current chat').toBe('chat:s2');

        // A ⋯ menu the pointer opened survives the list scrolling away from its row.
        await tab.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
        await scrollListTo(tab, 0);
        await tab.hover('[data-testid="recent-chat-s4"]');
        await tab.click('[data-testid="recent-chat-more-s4"]');
        await tab.getByRole('menuitem', { name: /^Rename/ }).waitFor();
        await scrollListTo(tab, 0.5);
        expect(await tab.getByRole('menu').count(), 'the menu is still open').toBe(1);
        expect(await tab.locator('[data-testid="recent-chat-s4"]').count(), 'its row').toBe(1);
        await tab.keyboard.press('Escape');
      } finally {
        await tab.close();
      }
    });

    /**
     * Vision V1-R5-2. Neither row menu is modal, so a modal one's body restyle is not paid (R-28),
     * but then the list answered under the menu: three wheel turns scrolled it 599px and left the
     * menu beside other chats, another row lit and drew its hover card over the menu, and the
     * press that closed the menu opened the chat it landed on. The list is modal itself now, for
     * both openers: it does not scroll, no other row lights or opens its card, the first Escape
     * closes the menu, and a press on another row only closes it. Once the menu is gone the list
     * scrolls and lights again.
     */
    it('holds the list still under an open row menu, and a press on it opens nothing (V1-R5-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openLongList(120);
      const list = '[data-testid="recent-chat-scroll"]';
      const row = (id: string) => `[data-testid="recent-chat-${id}"]`;
      const scrollTop = () => tab.evaluate((l) => document.querySelector(l)!.scrollTop, list);
      const current = () =>
        tab.evaluate(
          (l) => document.querySelector(`${l} [aria-current="page"]`)?.getAttribute('data-row'),
          list
        );
      const cards = () => tab.locator('[data-testid^="recent-chat-summary-"]').count();
      const openMenu = async (opener: 'right-click' | '⋯') => {
        if (opener === 'right-click') {
          await tab.click(row('s4'), { button: 'right' });
        } else {
          await tab.hover(row('s4'));
          await tab.click('[data-testid="recent-chat-more-s4"]');
        }
        await tab.getByRole('menuitem', { name: /^Rename/ }).waitFor();
        // Past the menu's entrance (it zooms in from 95%).
        await settle(tab);
      };
      try {
        await scrollLongList(tab, 0);
        expect(await current()).toBe('chat:s2');
        // The end-aligned ⋯ menu covers most of the 260px column. Aim below
        // both menus, so the pointer tests the list's dismissal behaviour.
        const otherRow = row('s16');
        const other = (await tab.locator(otherRow).boundingBox())!;
        const onOther = { x: other.x + 40, y: other.y + other.height / 2 };

        for (const opener of ['right-click', '⋯'] as const) {
          await openMenu(opener);
          const rowBefore = await tab.locator(row('s4')).boundingBox();
          const menuBefore = await tab.getByRole('menu').boundingBox();

          expect(
            await tab.evaluate(
              ({ x, y, list }) =>
                document.querySelector(list)?.contains(document.elementFromPoint(x, y)),
              { ...onOther, list }
            ),
            `${opener}: the pointer is over the list, clear of the menu`
          ).toBe(true);

          // The wheel over the list scrolls nothing: the menu stays beside its row.
          await tab.mouse.move(onOther.x, onOther.y);
          for (let i = 0; i < 3; i++) {
            await tab.mouse.wheel(0, 300);
            await tab.waitForTimeout(60);
          }
          await settle(tab);
          expect(await scrollTop(), `${opener}: the list did not scroll`).toBe(0);
          expect(await tab.locator(row('s4')).boundingBox(), `${opener}: its row`).toEqual(
            rowBefore
          );
          expect(await tab.getByRole('menu').boundingBox(), `${opener}: the menu`).toEqual(
            menuBefore
          );

          // Another row under the pointer neither lights nor opens its card (past its 700ms).
          await tab.waitForTimeout(1_000);
          expect(await ground(tab, otherRow), `${opener}: the other row rests`).toBe(
            'rgba(0, 0, 0, 0)'
          );
          expect(await cards(), `${opener}: no hover card`).toBe(0);
          // The row the menu is about stays lit.
          expect(await ground(tab, row('s4')), `${opener}: its row lit`).toBe(
            await paint(tab, 'var(--shell-hover)')
          );

          // A press on another row closes the menu, and opens nothing.
          await tab.mouse.click(onOther.x, onOther.y);
          await tab.getByRole('menu').waitFor({ state: 'detached' });
          await settle(tab);
          expect(await current(), `${opener}: the current chat is unchanged`).toBe('chat:s2');
        }

        // The first Escape closes the menu, with the pointer resting on another row.
        await openMenu('right-click');
        await tab.mouse.move(onOther.x, onOther.y);
        await tab.waitForTimeout(1_000);
        await tab.keyboard.press('Escape');
        await tab.getByRole('menu').waitFor({ state: 'detached', timeout: 2_000 });

        // With no menu, the list is live again: the row under the pointer lights, the wheel
        // scrolls, and a click opens the chat.
        await tab.mouse.move(onOther.x, onOther.y + 1);
        await settle(tab);
        expect(await ground(tab, otherRow), 'the row lights again').toBe(
          await paint(tab, 'var(--shell-hover)')
        );
        await tab.mouse.click(onOther.x, onOther.y);
        await expect.poll(current, { timeout: 2_000 }).toBe('chat:s16');
        await tab.mouse.wheel(0, 300);
        await expect.poll(scrollTop, { timeout: 2_000 }).toBeGreaterThan(0);
      } finally {
        await tab.close();
      }
    });

    /**
     * Group by Folder: a focused folder header and a focused "Show more" are lines too. Folded into
     * a placeholder when the list scrolls away, they dropped focus to the page; they are kept drawn
     * like a focused row, and ArrowDown from the header still reaches the folder's first chat.
     */
    it('keeps a focused folder header or Show more drawn while the list scrolls (V1-R2-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openLongList(420, { perFolder: 7 });
      // A folder group's key is `folder:<path>`; its header's row is `folder:<key>`.
      const header = 'folder:folder:/Users/me/projects/p1';
      const more = 'more:folder:/Users/me/projects/p1';
      try {
        await scrollLongList(tab, 0);
        await tab.waitForSelector(`[data-row="${header}"]`);
        await tab.focus(`[data-row="${header}"]`);
        await scrollListTo(tab, 0.5);
        expect(await focusedRow(tab), 'the header keeps focus').toBe(header);
        await tab.keyboard.press('ArrowDown');
        expect(await focusedRow(tab), 'ArrowDown reaches its first chat').toBe('chat:s8');

        await scrollListTo(tab, 0);
        await tab.focus(`[data-row="${more}"]`);
        await scrollListTo(tab, 0.5);
        expect(await focusedRow(tab), 'Show more keeps focus').toBe(more);
      } finally {
        await tab.close();
      }
    });

    /**
     * Vision V1-R5-3. Enter on a folder's "Show more" left keyboard focus out of view: the toggle,
     * now "Show less" below every chat it showed, lay past the lines drawn so far and unmounted
     * (focus fell to <body>), or it was drawn far below the visible list, which did not scroll.
     * From the keyboard, focus now goes to the first chat it showed, on the line "Show more" held,
     * and ArrowDown goes on from there. "Show less" from the keyboard keeps focus on the toggle and
     * brings it into view wherever the collapse moved it. A pointer click moves no focus to a row
     * (a focused row shows its ⋯).
     */
    it('keeps keyboard focus in view across a folder’s Show more and Show less (V1-R5-3)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openLongList(400, { perFolder: 100 });
      const list = '[data-testid="recent-chat-scroll"]';
      const toggleKey = (p: string) => `more:folder:/Users/me/projects/${p}`;
      const toggle = (p: string) => `[data-row="${toggleKey(p)}"]`;
      const inView = (selector: string) =>
        tab.evaluate(
          ([l, s]) => {
            const box = document.querySelector(l)!.getBoundingClientRect();
            const el = document.querySelector(s);
            if (!el) return 'not drawn';
            const at = el.getBoundingClientRect();
            return at.top >= box.top && at.bottom <= box.bottom
              ? 'in view'
              : `out of view: ${Math.round(at.top)} in ${Math.round(box.top)}..${Math.round(box.bottom)}`;
          },
          [list, selector] as const
        );
      try {
        await scrollLongList(tab, 0);
        // Long folders below p0, for the collapse further down: p3, p2 and p1 opened with the
        // pointer, from the bottom up, so each toggle is still where it was when it is clicked.
        for (const p of ['p3', 'p2', 'p1']) {
          await tab.click(toggle(p));
          await settle(tab);
          expect((await focusedRow(tab)) ?? 'none', `${p}: a click focuses no chat`).not.toMatch(
            /^chat:/
          );
        }
        await scrollListTo(tab, 0);

        // Show more, from the keyboard.
        const before = (await tab.locator(toggle('p0')).boundingBox())!;
        await tab.focus(toggle('p0'));
        await tab.keyboard.press('Enter');
        await expect.poll(() => focusedRow(tab), { timeout: 2_000 }).toBe('chat:s6');
        const first = (await tab.locator('[data-row="chat:s6"]').boundingBox())!;
        expect(
          Math.abs(first.y - before.y),
          'the first chat shown sits on the line Show more held'
        ).toBeLessThanOrEqual(1);
        expect(await inView('[data-row="chat:s6"]')).toBe('in view');
        expect(
          await tab.evaluate(() => document.activeElement!.matches(':focus-visible')),
          'its focus shows'
        ).toBe(true);
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, 'sidebar-folder-show-more-key-light.png'),
            clip: { x: 0, y: 0, width: 320, height: 900 },
          });
        }
        await tab.keyboard.press('ArrowDown');
        expect(await focusedRow(tab), 'ArrowDown goes on from it').toBe('chat:s7');

        // Show less, from the keyboard, at the end of p0's hundred chats in the middle of the list.
        // Chromium's scroll anchoring happens to pull this collapse back to the top here (it
        // anchored on a row below and the shift ran past 0); it is a heuristic, not something the
        // list can count on, so it is switched off and the list must bring the toggle into view.
        await scrollLongList(tab, 0);
        await tab.evaluate((l) => {
          const el = document.querySelector<HTMLElement>(l)!;
          el.style.overflowAnchor = 'none';
          el.scrollTop = 101 * 34 - el.clientHeight / 2;
        }, list);
        await tab.waitForTimeout(200);
        expect(await inView(toggle('p0'))).toBe('in view');
        expect(await tab.locator(toggle('p0')).textContent()).toBe('Show less');
        await tab.focus(toggle('p0'));
        await tab.keyboard.press('Space');
        await expect
          .poll(() => tab.locator(toggle('p0')).textContent(), { timeout: 2_000 })
          .toBe('Show more');
        expect(await focusedRow(tab), 'focus stays on the toggle').toBe(toggleKey('p0'));
        expect(await inView(toggle('p0')), 'and the toggle is in view').toBe('in view');
      } finally {
        await tab.close();
      }
    });

    /**
     * The pixels of `clip` (page coordinates, whole pixels), one array of [r, g, b] per pixel row:
     * a mask is paint, so only a screenshot says what it did.
     */
    const pixelRows = async (
      tab: Page,
      clip: { x: number; y: number; width: number; height: number }
    ) => {
      const shot = await tab.screenshot({ clip });
      return tab.evaluate(
        async ([b64, width, height]) => {
          const img = new Image();
          img.src = 'data:image/png;base64,' + b64;
          await img.decode();
          const canvas = document.createElement('canvas');
          canvas.width = width;
          canvas.height = height;
          const g = canvas.getContext('2d')!;
          g.drawImage(img, 0, 0);
          const data = g.getImageData(0, 0, width, height).data;
          return Array.from({ length: height }, (_, y) =>
            Array.from({ length: width }, (_, x) => {
              const i = (y * width + x) * 4;
              return [data[i], data[i + 1], data[i + 2]];
            })
          );
        },
        [shot.toString('base64'), clip.width, clip.height] as const
      );
    };
    /** How far a pixel row strays from its own last pixel (the ground beside the label's text). */
    const inkOf = (row: number[][]) => {
      const ground = row[row.length - 1];
      return Math.max(...row.map((px) => Math.max(...px.map((c, i) => Math.abs(c - ground[i])))));
    };

    /**
     * Vision V1-R4-2. The list faded only its bottom edge, so a little way down the "Today" label
     * was cut in half under the Chats header: a hard edge through its letters. Once scrolled, the
     * top edge fades too, with the app's scroll-edge fade (Settings' `--scroll-fade-clear` clear,
     * then up to `--scroll-fade-top`): the pixel row at the cut carries no ink. At rest nothing at
     * the top is faded, and scrolled back to the top the fade goes.
     */
    it('fades the list’s top edge once it is scrolled, and only then (V1-R4-2)', async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await openLongList(120, {
        groupBy: 'date',
        fixedTime: new Date(2026, 0, 15, 12).getTime(),
      });
      const list = '[data-testid="recent-chat-scroll"]';
      const scrolled = () =>
        tab.evaluate((l) => document.querySelector(l)!.getAttribute('data-scrolled'), list);
      const unmasked = (off: boolean) =>
        tab.evaluate(
          ([l, o]) => {
            const el = document.querySelector<HTMLElement>(l)!;
            el.style.maskImage = o ? 'none' : '';
            el.style.setProperty('-webkit-mask-image', o ? 'none' : '');
          },
          [list, off] as const
        );
      try {
        await away(tab);
        await settle(tab);
        const at = await tab.evaluate((l) => {
          const el = document.querySelector(l)!;
          const label = el.querySelector('.br-sidebar-bucket')!;
          const range = document.createRange();
          range.selectNodeContents(label);
          const text = range.getBoundingClientRect();
          const box = el.getBoundingClientRect();
          return {
            label: label.textContent,
            top: box.top,
            left: box.left,
            width: box.width,
            textTop: text.top - box.top,
            textHeight: text.height,
            textLeft: text.left,
            textRight: text.right,
          };
        }, list);
        expect(at.label).toBe('Today');

        // At rest: no fade at the top, so the band is what it is with no mask at all.
        expect(await scrolled(), 'at rest').toBeNull();
        const band = {
          x: Math.ceil(at.left),
          y: Math.ceil(at.top),
          width: Math.floor(at.width) - 1,
          height: 12,
        };
        const rest = await tab.screenshot({ clip: band });
        await unmasked(true);
        const restBare = await tab.screenshot({ clip: band });
        await unmasked(false);
        expect(rest.equals(restBare), 'nothing at the top is faded at rest').toBe(true);

        // Scrolled so the list's top edge runs through the middle of "Today".
        await tab.evaluate(
          ([l, y]) => {
            document.querySelector(l)!.scrollTop = y;
          },
          [list, Math.round(at.textTop + at.textHeight / 2)] as const
        );
        await expect.poll(scrolled, { timeout: 2_000 }).toBe('true');
        await settle(tab);
        const cut = {
          x: Math.floor(at.textLeft) - 2,
          y: Math.ceil(at.top),
          width: Math.ceil(at.textRight - at.textLeft) + 16,
          height: 1,
        };
        await unmasked(true);
        const bare = inkOf((await pixelRows(tab, cut))[0]);
        await unmasked(false);
        const faded = inkOf((await pixelRows(tab, cut))[0]);
        expect(bare, 'unfaded, the cut runs through the letters').toBeGreaterThan(20);
        expect(faded, 'faded, the cut carries no ink').toBeLessThanOrEqual(3);
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, 'sidebar-top-fade-light.png'),
            clip: { x: 0, y: Math.max(0, Math.floor(at.top) - 60), width: 320, height: 140 },
          });
        }

        // Back at the top, the fade goes.
        await tab.evaluate((l) => {
          document.querySelector(l)!.scrollTop = 0;
        }, list);
        await expect.poll(scrolled, { timeout: 2_000 }).toBeNull();
      } finally {
        await tab.close();
      }
    });

    /**
     * Vision V1-R3-3. A view that sorts or groups the whole list was drawn from the part already
     * read (the first page, or the ten rows the default view had paged in), and reordered when the
     * rest landed 0.2 to 0.4 s later, under a resting pointer. Every order the list paints, frame
     * by frame, must now be the complete arrangement, or the default one before a switch.
     */
    it('paints a view that needs every chat only once its read has landed (V1-R3-3)', async (ctx) => {
      if (!browser) return ctx.skip();
      const TOTAL = 120;
      // The default view groups by date: every chat on one day, so Sort by Name sorts all of them.
      const now = oneDayEnd((TOTAL - 1) * 60_000);
      // Names out of activity order (37 is prime to 120), so no part of the list sorts by name
      // into the start of the whole list's name order: that starts "Chat 000", the oldest chat.
      const all = Array.from({ length: TOTAL }, (_, i) => ({
        id: `s${i + 1}`,
        name: `Chat ${String(((i + 1) * 37) % TOTAL).padStart(3, '0')}`,
        created_at: new Date(now - i * 60_000).toISOString(),
        updated_at: new Date(now - i * 60_000).toISOString(),
        working_dir: '/Users/me/projects/cohort',
        message_count: 2,
        user_set_name: true,
        privacy_tier: 'public',
      }));
      const byName = [...all]
        .sort((left, right) => left.name.localeCompare(right.name))
        .map((row) => `chat:${row.id}`);
      const byActivity = all.map((row) => `chat:${row.id}`);
      // The daemon pages from an opaque cursor; the rest of a full read takes a while.
      const serve = async (url: string) => {
        const query = new URL(url).searchParams;
        const from = Number(query.get('cursor') ?? 0);
        const limit = Number(query.get('limit') ?? 10);
        if (from > 0 && limit > 50) await new Promise((done) => setTimeout(done, 600));
        const rows = all.slice(from, from + limit);
        const next = from + rows.length;
        return {
          sessions: rows,
          has_more: next < TOTAL,
          next_cursor: next < TOTAL ? String(next) : null,
        };
      };
      // Every distinct order of drawn rows, sampled each frame from before the app starts.
      const recorder = (stored: string | null) => `
        ${stored ? `localStorage.setItem('biorouter:sidebar-chat-view', ${JSON.stringify(stored)});` : ''}
        window.__orders = [];
        (function tick() {
          const rows = Array.from(
            document.querySelectorAll('[data-testid="recent-chat-scroll"] [data-row^="chat:"]'),
            (el) => el.getAttribute('data-row')
          );
          const last = window.__orders[window.__orders.length - 1];
          if (!last || last.join() !== rows.join()) window.__orders.push(rows);
          requestAnimationFrame(tick);
        })();
      `;
      const painted = (tab: Page) =>
        tab.evaluate(() =>
          (window as unknown as { __orders: string[][] }).__orders.filter((o) => o.length > 0)
        );
      const startsOf = (whole: string[]) => (order: string[]) =>
        order.every((id, index) => whole[index] === id);
      const topRow = async (tab: Page) => {
        const orders = await painted(tab);
        return orders[orders.length - 1]?.[0];
      };

      // A reload with None / Name stored.
      const stored = JSON.stringify({ v: 1, groupBy: 'none', sortBy: 'name' });
      let tab = await open('light', false, 'attached', { serve, init: recorder(stored) });
      try {
        await expect.poll(() => topRow(tab)).toBe(byName[0]);
        const orders = await painted(tab);
        expect
          .soft(
            orders.filter((order) => !startsOf(byName)(order)),
            'every order painted on the reload is the complete name order'
          )
          .toEqual([]);
      } finally {
        await tab.close();
      }

      // The default view, then Sort by Name through the real menu.
      tab = await open('light', false, 'attached', { serve, init: recorder(null) });
      tab.setDefaultTimeout(8_000);
      try {
        await tab.click('[data-testid="sidebar-view-options"]');
        await tab.getByRole('menuitemradio', { name: 'Name' }).click();
        await tab.waitForSelector('[data-testid="recent-chat-loading"]');
        await expect.poll(() => topRow(tab), { timeout: 5_000 }).toBe(byName[0]);
        const orders = await painted(tab);
        const firstNamed = orders.findIndex((order) => order[0] !== byActivity[0]);
        expect
          .soft(
            orders.slice(0, firstNamed).filter((order) => !startsOf(byActivity)(order)),
            'before the read lands, the default order'
          )
          .toEqual([]);
        expect
          .soft(
            orders.slice(firstNamed).filter((order) => !startsOf(byName)(order)),
            'after it, only the complete name order'
          )
          .toEqual([]);
      } finally {
        await tab.close();
      }
    });
  });

  /**
   * The glyph column says what each chat is, so no row may leave it blank. An ordinary public
   * chat once did (its bubble was `visibility: hidden`), and a list of them read as untyped.
   */
  for (const mode of ['light', 'dark'] as const) {
    it(`draws a kind glyph on every row in ${mode}, an ordinary public chat included`, async (ctx) => {
      if (!browser) return ctx.skip();
      const kinds: Array<[string, Record<string, unknown>]> = [
        ['chat', {}],
        ['acp', { acp: { client: 'Explorer' } }],
        ['crew', { working_dir: '/Users/me/data/crew/tasks' }],
        ['branch', { diverged_from: 's1' }],
        ['subagent', { parent_session_id: 's1' }],
        ['app', { name: 'app:variant-browser' }],
        ['scheduled', { session_type: 'scheduled' }],
        ['workflow', { origin: 'workflow' }],
        ['terminal', { session_type: 'terminal' }],
      ];
      const listed = kinds.flatMap(([kind, extra], i) =>
        (['public', 'private'] as const).map((tier, j) => ({
          ...sessions()[0],
          id: `s${i * 2 + j + 1}`,
          name: `A ${kind} titled by a person`,
          ...extra,
          privacy_tier: tier,
        }))
      );
      const tab = await open(mode, false, 'attached', {
        height: 1000,
        serve: () => ({ sessions: listed, has_more: false, next_cursor: null }),
      });
      try {
        const drawn = await tab.evaluate(() =>
          [...document.querySelectorAll<SVGSVGElement>('.br-chat-row .br-chat-kind-icon')].map(
            (svg) => {
              const style = getComputedStyle(svg);
              const box = svg.getBoundingClientRect();
              return [
                svg.getAttribute('data-testid')!.replace('recent-chat-glyph-', ''),
                svg.getAttribute('data-chat-kind'),
                svg.getAttribute('data-privacy'),
                style.visibility,
                style.opacity,
                box.width,
                box.height,
              ].join(' ');
            }
          )
        );
        expect(drawn.sort()).toEqual(
          listed
            .map(
              ({ id, privacy_tier }, at) =>
                `${id} ${kinds[Math.floor(at / 2)][0]} ${privacy_tier} visible 1 16 16`
            )
            .sort()
        );
        if (SHOTS) {
          await tab.screenshot({
            path: resolve(SHOTS, `sidebar-chat-kinds-${mode}.png`),
            clip: { x: 0, y: 0, width: 360, height: 1000 },
          });
        }
      } finally {
        await tab.close();
      }
    }, 60_000);
  }

  it('saves screenshots when asked', async (ctx) => {
    if (!browser || !SHOTS) return ctx.skip();
    for (const mode of ['light', 'dark'] as const) {
      const tab = await open(mode);
      try {
        await tab.screenshot({
          path: resolve(SHOTS, `sidebar-${mode}.png`),
          clip: { x: 0, y: 0, width: 600, height: 700 },
        });
        await tab.click('[data-testid="sidebar-view-options"]');
        await away(tab);
        await settle(tab);
        await tab.screenshot({
          path: resolve(SHOTS, `sidebar-view-open-${mode}.png`),
          clip: { x: 0, y: 200, width: 520, height: 260 },
        });
      } finally {
        await tab.close();
      }
    }
  });
});
