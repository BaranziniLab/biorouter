// @vitest-environment node
/**
 * A toast in the corner never covers an action on the page under it (final smoke, 2026-10-12).
 *
 * On the Extensions page at 1440 the sticky "1 of 2 extensions loaded" report sat at 1144,44 to
 * 1424,146, over the load-failure notice's actions: the right 32px of "Copy error" (1086 to 1176)
 * and all of the dismiss mark. The stack has nowhere to go there that covers nothing (under the
 * notice is the list's first switch, left of the actions is the error), so the notice's actions
 * step left, out from under the stack, on the title's row and no closer to the title than 8px
 * (`toastClearance.ts`, `data-toast-aside`). Nothing else on the page moves or rewraps, and the
 * error keeps wrapping before the actions' column, clear of the stack.
 *
 * Exercise the current Extensions search layout, where the notice can sit
 * directly below the band. Load the real shell, library and notice styling,
 * group report, Toastify stack and App's clearance watcher in Chromium.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import postcss from 'postcss';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../vite-plugins/fontScale.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

const ERROR =
  "invalid config: Failed to fetch secret 'CLINICAL_RECORDS_USERNAME' from config: " +
  'Configuration value not found: CLINICAL_RECORDS_USERNAME';

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { ToastContainer, toast } from 'react-toastify';
import { SIDEBAR_COMPACT_WIDTH, SIDEBAR_RAIL_MIN_WIDTH } from '../Layout/yieldLadder';
import { SIDEBAR_DEFAULT_WIDTH } from '../ui/sidebarWidth';
import { ExtensionLoadFailureNotice } from '../extensions/ExtensionLoadFailureNotice';
import { GroupedExtensionLoadingToast } from '../GroupedExtensionLoadingToast';
import { recordExtensionLoadResults } from '../../utils/extensionLoadFailures';
import { TOAST_SURFACE_CLASS_NAME } from './NotificationSurface';
import { watchToastClearance } from './toastClearance';

const long = document.documentElement.hasAttribute('data-long-name');
recordExtensionLoadResults([{
  name: long ? 'clinical_research_data_warehouse_'.repeat(6) + 'connector' : 'bioroffice',
  success: false,
  error: ${JSON.stringify(ERROR)}.repeat(long ? 3 : 1),
}]);

function Harness() {
  React.useEffect(() => watchToastClearance(), []);
  return (
    <MemoryRouter>
      <div className="biorouter-shell relative flex w-full min-w-0 flex-1"
        data-rail={innerWidth >= SIDEBAR_RAIL_MIN_WIDTH ? 'visible' : 'hidden'}>
        {innerWidth >= SIDEBAR_COMPACT_WIDTH && (
          <div data-slot="sidebar" style={{ width: SIDEBAR_DEFAULT_WIDTH }} />
        )}
        <div data-slot="sidebar-inset" className="relative flex min-w-0 flex-1 flex-col">
          <div className="br-library">
            <div className="br-library-band" style={{ height: 'var(--chrome-height)' }} />
            <div className="br-library-scroll">
              <div className="br-library-measure">
                <section className="br-library-part" aria-label="Search results">
                  <ExtensionLoadFailureNotice onAskBiorouter={() => {}} />
                  <div id="first-row" style={{ height: 40 }}>Crew</div>
                </section>
              </div>
            </div>
          </div>
        </div>
      </div>
      <ToastContainer
        aria-label="Toast notifications"
        toastClassName={() => TOAST_SURFACE_CLASS_NAME}
        style={{
          '--toastify-z-index': 'var(--z-toast)',
          top: 'var(--toast-inset-top)',
          width: 'fit-content',
          minWidth: 'var(--toast-clear-width, 280px)',
          maxWidth: 'var(--toast-clear-width, min(420px, calc(100vw - 32px)))',
        } as React.CSSProperties}
        position="top-right"
        newestOnTop={false}
        closeOnClick={false}
        hideProgressBar
        icon={false}
      />
    </MemoryRouter>
  );
}

createRoot(document.getElementById('root')!).render(<Harness />);
const w = window as unknown as Record<string, unknown>;
w.__toast = () =>
  toast(
    <GroupedExtensionLoadingToast
      extensions={[
        { name: 'crew', status: 'success' },
        { name: 'bioroffice', status: 'error', error: 'invalid config' },
      ]}
      totalCount={2}
      isComplete
    />,
    { autoClose: false, toastId: 'extension-load' }
  );
w.__dismiss = () => toast.dismiss('extension-load');
`;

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

type Box = { left: number; top: number; right: number; bottom: number };
type Action = Box & { trailing: boolean; name: string; reachable: boolean; hit: string };

const TOAST = '.Toastify__toast-container > *';
const NOTICE = '[data-testid="extension-load-failures"] [role="alert"]';

const overlaps = (a: Box, b: Box) =>
  a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;

describe('a toast in the corner leaves the actions of the page under it reachable', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the toast and in-page action tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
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
    css =
      compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }])) +
      '\n' +
      readFileSync(requireFromDesktop.resolve('react-toastify/dist/ReactToastify.css'), 'utf8') +
      '\n' +
      readFileSync(resolve(here, '../Layout/shell.css'), 'utf8') +
      '\n' +
      readFileSync(resolve(here, '../library/library.css'), 'utf8') +
      '\n' +
      readFileSync(resolve(here, '../extensions/extension-notice.css'), 'utf8');
    css = (await postcss([fontScale()]).process(css, { from: undefined })).css;
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(width: number, largeLongName = false): Promise<Page> {
    const page = await browser!.newPage({ viewport: { width, height: 900 } });
    const appearance = largeLongName ? ' data-long-name style="--app-font-scale: 1.15"' : '';
    await page.setContent(
      `<!doctype html><html class="light"${appearance}><head><style>${css}</style></head>` +
        `<body style="margin:0;background:var(--background-default)"><div id="root"></div></body></html>`
    );
    await page.addScriptTag({ content: script });
    await page.waitForSelector(NOTICE);
    return page;
  }

  /** Two frames, every finite animation finished, and a pause. */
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

  const call = (page: Page, fn: '__toast' | '__dismiss') =>
    page.evaluate((name) => (window as unknown as Record<string, () => void>)[name](), fn);

  const box = (page: Page, selector: string): Promise<Box> =>
    page.evaluate((s) => {
      const r = document.querySelector(s)!.getBoundingClientRect();
      return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    }, selector);

  /** Each of the notice's buttons: its box, and whether its centre and both ends take the pointer. */
  const actions = (page: Page): Promise<Action[]> =>
    page.evaluate((notice) => {
      return [...document.querySelectorAll(`${notice} button`)].map((el) => {
        const r = el.getBoundingClientRect();
        const y = r.top + r.height / 2;
        const probes = [r.left + 2, r.left + r.width / 2, r.right - 2].map((x) =>
          document.elementFromPoint(x, y)
        );
        const miss = probes.find((hit) => !hit || !(hit === el || el.contains(hit)));
        // The shown label only: Copy error keeps "Copied" in its cell, hidden, to hold its width.
        const shown = [...el.querySelectorAll('span')].find(
          (s) => !s.closest('[aria-hidden="true"]') && s.children.length === 0
        );
        return {
          trailing: !!el.closest('[data-toast-aside]'),
          name: el.getAttribute('aria-label') ?? shown?.textContent ?? el.textContent ?? '',
          left: r.left,
          top: r.top,
          right: r.right,
          bottom: r.bottom,
          reachable: miss === undefined,
          hit: miss ? miss.outerHTML.slice(0, 80) : '',
        };
      });
    }, NOTICE);

  it('at rest the notice reads as the Extensions page draws it, its actions at the trailing edge (1440)', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1440);
    try {
      await settle(page);
      const notice = await box(page, NOTICE);
      // The 960px library is centred in the panel from 344 to 1430. Its
      // first row follows a 10px shell inset, 44px band and 24px of headroom.
      expect(notice.left).toBeCloseTo(407, 0);
      expect(notice.top).toBeCloseTo(78, 0);
      expect(notice.right).toBeCloseTo(1367, 0);
      const all = await actions(page);
      // A long error can also give the Note a separate Show more button.
      const trailing = all.filter((a) => a.trailing);
      expect(trailing.map((a) => a.name)).toEqual(['Ask Biorouter', 'Copy error', 'Dismiss']);
      // The dismiss mark ends at the note's 12px inner edge, and the error wraps 8px before the
      // actions' column, as it did beside the Note's action slot.
      expect(trailing[2].right).toBeCloseTo(notice.right - 12, 0);
      const error = await box(page, `${NOTICE} .br-ext-notice-error`);
      expect(error.right).toBeCloseTo(trailing[0].left - 8, 0);
      for (const a of all) expect(a.reachable, `${a.name} hit ${a.hit}`).toBe(true);
    } finally {
      await page.close();
    }
  });

  it('a sticky toast arrives: every action of the notice stays clear of it, and nothing below moves (1440)', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1440);
    try {
      await settle(page);
      const noticeBefore = await box(page, NOTICE);
      const rowBefore = await box(page, '#first-row');

      await call(page, '__toast');
      await page.waitForSelector(TOAST);
      await settle(page, 300);
      const toast = await box(page, TOAST);
      // The stack keeps its corner: nothing in the corner is a surface it steps around.
      expect(toast.top).toBeCloseTo(66, 0);
      expect(toast.right).toBeCloseTo(1414, 0);
      expect(overlaps(toast, noticeBefore), 'the toast does sit over the notice').toBe(true);

      for (const a of await actions(page)) {
        expect(a.reachable, `${a.name} hit ${a.hit}`).toBe(true);
        expect(overlaps(a, toast), `${a.name} under the toast`).toBe(false);
        // 16px clear of the stack, the gap it keeps beside the summary popover.
        expect(a.right).toBeLessThanOrEqual(toast.left - 16 + 0.5);
      }
      // The notice, its height and the row under it stay where they were: only the actions moved.
      expect(await box(page, NOTICE)).toEqual(noticeBefore);
      expect(await box(page, '#first-row')).toEqual(rowBefore);
      // The name and the error stay clear of the stack too: the error wraps before the actions'
      // column, as it did in the Note's action slot, and the actions stop short of the name.
      const name = await box(page, `${NOTICE} .br-ext-notice-name`);
      const error = await box(page, `${NOTICE} .br-ext-notice-error`);
      expect(overlaps(error, toast), 'the error under the toast').toBe(false);
      expect(overlaps(name, toast), 'the name under the toast').toBe(false);
      const [first] = await actions(page);
      expect(first.left).toBeGreaterThanOrEqual(name.right + 8 - 0.5);
    } finally {
      await page.close();
    }
  });

  it('the toast goes: the actions return to the trailing edge, but not from under a pointer resting on them', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1440);
    try {
      await settle(page);
      const rest = await actions(page);
      await call(page, '__toast');
      await page.waitForSelector(TOAST);
      await settle(page, 300);
      const stepped = await actions(page);
      expect(stepped[1].right).toBeLessThan(rest[1].right - 1);

      // A pointer on Copy error holds the actions where they are when the toast goes.
      const copy = stepped[1];
      await page.mouse.move((copy.left + copy.right) / 2, (copy.top + copy.bottom) / 2);
      await call(page, '__dismiss');
      await page.waitForSelector(TOAST, { state: 'detached' });
      await settle(page, 300);
      expect((await actions(page))[1]).toMatchObject({ left: copy.left, right: copy.right });

      // Away from them, they go back to the trailing edge.
      await page.mouse.move(400, 600);
      await settle(page, 300);
      const back = await actions(page);
      for (let i = 0; i < rest.length; i++) {
        expect(back[i].left).toBeCloseTo(rest[i].left, 0);
        expect(back[i].right).toBeCloseTo(rest[i].right, 0);
      }
    } finally {
      await page.close();
    }
  });

  it('with the conversation column folded the actions stay reachable beside a standing toast (1048)', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(1048);
    try {
      await call(page, '__toast');
      await page.waitForSelector(TOAST);
      await settle(page, 300);
      const toast = await box(page, TOAST);
      for (const a of await actions(page)) {
        expect(a.reachable, `${a.name} hit ${a.hit}`).toBe(true);
        expect(overlaps(a, toast), `${a.name} under the toast`).toBe(false);
      }
    } finally {
      await page.close();
    }
  });

  it('at the 721px floor the visible text and actions fit beside the actual toast, then reset', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(721);
    try {
      await settle(page);
      const before = await box(page, NOTICE);
      const row = await box(page, '#first-row');
      await call(page, '__toast');
      await page.waitForSelector(TOAST);
      await settle(page, 300);
      const toast = await box(page, TOAST);
      expect(toast.top).toBeCloseTo(56, 0);
      expect(toast.right).toBeCloseTo(705, 0);
      expect(overlaps(toast, before)).toBe(true);
      const name = await box(page, `${NOTICE} .br-ext-notice-name`);
      const error = await box(page, `${NOTICE} .br-ext-notice-error`);
      const group = await box(page, `${NOTICE} [data-toast-aside]`);
      expect(group.top).toBeGreaterThanOrEqual(name.bottom);
      expect(error.top).toBeGreaterThanOrEqual(group.bottom);
      for (const region of [name, error, group])
        expect(region.right).toBeLessThanOrEqual(toast.left - 16 + 0.5);
      const all = await actions(page);
      expect(all.filter((a) => a.trailing).map((a) => a.name)).toEqual([
        'Ask Biorouter',
        'Copy error',
        'Dismiss',
      ]);
      for (const a of all) {
        expect(a.reachable, `${a.name} hit ${a.hit}`).toBe(true);
        expect(overlaps(a, toast), a.name).toBe(false);
      }

      await call(page, '__dismiss');
      await page.waitForSelector(TOAST, { state: 'detached' });
      await settle(page, 300);
      expect(await box(page, NOTICE)).toEqual(before);
      expect(await box(page, '#first-row')).toEqual(row);
    } finally {
      await page.close();
    }
  });

  it('keeps recovery actions above Show more with a wrapping name and Large text at 721px', async (ctx) => {
    if (!browser) return ctx.skip();
    const page = await open(721, true);
    try {
      await settle(page);
      const before = await box(page, NOTICE);
      const title = page.locator(`${NOTICE} .br-ext-notice-name`);
      expect(await title.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeCloseTo(
        14 * 1.15,
        1
      );
      await call(page, '__toast');
      await page.waitForSelector(TOAST);
      await settle(page, 300);
      const clamp = page.locator(`${NOTICE} .biorouter-note-clamp`);
      const buttons = page.locator(`${NOTICE} [data-toast-aside] button`);
      const more = page.getByRole('button', { name: 'Show more', exact: true });
      const toast = await box(page, TOAST);
      const folded = await box(page, NOTICE);
      const preview = await clamp.evaluate((el) => {
        const { top, bottom } = el.getBoundingClientRect();
        const fade = parseFloat(getComputedStyle(el, '::after').height);
        return { top, fadeTop: bottom - fade };
      });
      const all = await actions(page);
      const recovery = all.filter((a) => a.trailing);
      expect(recovery.map((a) => a.name)).toEqual(['Ask Biorouter', 'Copy error', 'Dismiss']);
      // Exercise a title tall enough to have hidden the controls under the old fixed clamp.
      expect(recovery[0].bottom - preview.top).toBeGreaterThan(132);
      expect(await more.getAttribute('aria-expanded')).toBe('false');
      for (const action of all) {
        expect(action.reachable, `${action.name} hit ${action.hit}`).toBe(true);
        expect(overlaps(action, toast), action.name).toBe(false);
        if (action.trailing) expect(action.bottom).toBeLessThanOrEqual(preview.fadeTop);
      }
      for (let i = 0; i < recovery.length; i++) {
        await page.keyboard.press('Tab');
        expect(await buttons.nth(i).evaluate((el) => el === document.activeElement)).toBe(true);
        expect(await more.getAttribute('aria-expanded')).toBe('false');
      }
      await page.keyboard.press('Tab');
      expect(await more.evaluate((el) => el === document.activeElement)).toBe(true);

      await page.setViewportSize({ width: 940, height: 900 });
      await settle(page);
      expect((await box(page, NOTICE)).bottom).toBeLessThan(folded.bottom);
      await page.setViewportSize({ width: 721, height: 900 });
      await settle(page);
      expect(await box(page, NOTICE)).toEqual(folded);
      expect(await actions(page)).toEqual(all);
      await call(page, '__dismiss');
      await page.waitForSelector(TOAST, { state: 'detached' });
      await settle(page, 300);
      expect(await box(page, NOTICE)).toEqual(before);
    } finally {
      await page.close();
    }
  });
});
