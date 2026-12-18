// @vitest-environment node
/**
 * The letters of a menu, pressed and measured in Chromium under the app's whole stylesheet.
 *
 * jsdom moves no focus of its own and lays nothing out, so what depends on either is here: a press
 * right after the mouse opened the menu, the letter that must not land in the field its action
 * opens, one right edge for every letter, the other side in a right-to-left page, and no letters
 * on a screen with no pointer that hovers.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type BrowserContextOptions, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import {
  DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuItem,
  DropdownMenuTrigger, DropdownMenuSub, DropdownMenuSubTrigger, DropdownMenuSubContent,
} from './dropdown-menu';
import { RowContextMenu } from './row-actions';
import { Copy } from '../icons/app-icons';

function App() {
  const [log, setLog] = React.useState([]);
  const [renaming, setRenaming] = React.useState(false);
  const ran = (what) => () => setLog((all) => [...all, what]);
  return (
    <div style={{ padding: 24, display: 'grid', gap: 24, width: 320, justifyItems: 'start' }}>
      <output id="log">{log.join(' ')}</output>
      {renaming && <input id="name" autoFocus defaultValue="" />}
      <DropdownMenu dir={document.documentElement.dir}>
        <DropdownMenuTrigger id="trigger">Chat actions</DropdownMenuTrigger>
        <DropdownMenuContent style={{ width: 260 }}>
          <DropdownMenuItem data-testid="rename" action="rename" onSelect={() => setRenaming(true)}>
            Rename
          </DropdownMenuItem>
          <DropdownMenuItem data-testid="copy" action="copy" onSelect={ran('copy')}>
            <Copy aria-hidden />
            <span className="min-w-0 flex-1 truncate">Copy a name too long for one line of this menu</span>
          </DropdownMenuItem>
          <DropdownMenuCheckboxItem data-testid="private" action="publicity" checked>
            Include private terms…
          </DropdownMenuCheckboxItem>
          <DropdownMenuSub>
            <DropdownMenuSubTrigger data-testid="support" action="support">Copy for support</DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
              <DropdownMenuItem data-testid="copy-id" action="copy-id" onSelect={ran('copy-id')}>Copy ID</DropdownMenuItem>
              <DropdownMenuItem action="copy" onSelect={ran('sub-copy')}>Copy details</DropdownMenuItem>
            </DropdownMenuSubContent>
          </DropdownMenuSub>
          <DropdownMenuItem data-testid="delete" action="delete" variant="destructive" onSelect={ran('delete')}>
            Delete…
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <RowContextMenu
        items={[
          { label: 'Rename', action: 'rename', onSelect: () => setRenaming(true), testId: 'ctx-rename' },
          { label: 'Delete…', action: 'delete', onSelect: ran('ctx-delete'), testId: 'ctx-delete' },
        ]}
      >
        <div id="row" tabIndex={0} style={{ height: 40 }}>Row</div>
      </RowContextMenu>
    </div>
  );
}
createRoot(document.getElementById('root')!).render(<App />);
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

describe('menu letters in Chromium', () => {
  let browser: Browser | null = null;
  let page = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the menu letter tests.');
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
    const script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    const css = compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }]));
    page = `<head><style>${css}</style></head><body><div id="root"></div><script>${script.replace(
      /<\/script/g,
      '<\\/script'
    )}</script></body>`;
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(dir: 'ltr' | 'rtl' = 'ltr', context: BrowserContextOptions = {}) {
    const tab = await browser!.newPage({ viewport: { width: 700, height: 600 }, ...context });
    await tab.setContent(`<!doctype html><html dir="${dir}">${page}</html>`);
    await tab.waitForSelector('#trigger');
    return tab;
  }

  const log = (tab: Page) => tab.textContent('#log');
  const focused = (tab: Page) =>
    tab.evaluate(() => document.activeElement?.getAttribute('data-testid') ?? null);

  it('runs an item right after the mouse opened the menu, and puts focus back on the button', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.click('#trigger');
      // No wait for the menu: the press comes as fast as a person can make it.
      await tab.keyboard.press('Backspace');
      await expect.poll(() => log(tab)).toBe('delete');
      await tab.waitForSelector('[role="menu"]', { state: 'detached' });
      expect(await tab.evaluate(() => document.activeElement?.id)).toBe('trigger');
    } finally {
      await tab.close();
    }
  });

  it.each([
    ['the button', (tab: Page) => tab.click('#trigger')],
    ['a right-click', (tab: Page) => tab.click('#row', { button: 'right' })],
  ])('keeps the letter out of the name field it opens, from %s', async (_name, openMenu) => {
    if (!browser) return;
    const tab = await open();
    try {
      await openMenu(tab);
      await tab.waitForSelector('[role="menu"]');
      await tab.keyboard.press('r');
      await tab.waitForSelector('#name');
      expect(await tab.inputValue('#name')).toBe('');
      // Not blind: the field takes the next press.
      await tab.focus('#name');
      await tab.keyboard.press('r');
      expect(await tab.inputValue('#name')).toBe('r');
    } finally {
      await tab.close();
    }
  });

  it('opens a submenu by its letter, which then has the letters', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.click('#trigger');
      await tab.waitForSelector('[data-testid="support"]');
      await tab.keyboard.press('o');
      await expect.poll(() => focused(tab)).toBe('copy-id');
      await tab.keyboard.press('c');
      await expect.poll(() => log(tab)).toBe('sub-copy');
    } finally {
      await tab.close();
    }
  });

  /** Each letter and its item, by test id. */
  const hints = (tab: Page) =>
    tab.evaluate(() =>
      ['rename', 'copy', 'private', 'delete'].map((id) => {
        const item = document.querySelector(`[data-testid="${id}"]`)!;
        const hint = item.querySelector('[data-slot="menu-key"]')!;
        const { left, right } = hint.getBoundingClientRect();
        const box = item.getBoundingClientRect();
        return {
          left,
          right,
          width: right - left,
          itemLeft: box.left,
          itemRight: box.right,
          overflow: item.scrollWidth - item.clientWidth,
          color: getComputedStyle(hint).color,
        };
      })
    );

  it('draws every letter on one edge, inside the row', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.click('#trigger');
      await tab.waitForSelector('[data-testid="rename"]');
      await tab.waitForTimeout(400);
      const all = await hints(tab);
      for (const hint of all) {
        expect(hint.width).toBeGreaterThan(0);
        expect(Math.abs(hint.right - all[0].right)).toBeLessThanOrEqual(0.5);
        expect(hint.itemRight - hint.right).toBeGreaterThanOrEqual(8);
        expect(hint.itemRight - hint.right).toBeLessThanOrEqual(16);
        expect(hint.overflow).toBeLessThanOrEqual(0);
      }
    } finally {
      await tab.close();
    }
  });

  it('draws them on the left of a right-to-left page', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open('rtl');
    try {
      await tab.click('#trigger');
      await tab.waitForSelector('[data-testid="rename"]');
      await tab.waitForTimeout(400);
      const all = await hints(tab);
      for (const hint of all) {
        expect(Math.abs(hint.left - all[0].left)).toBeLessThanOrEqual(0.5);
        expect(hint.left - hint.itemLeft).toBeLessThanOrEqual(16);
      }
    } finally {
      await tab.close();
    }
  });

  it('draws none where no pointer hovers, and the key still works', async (ctx) => {
    if (!browser) return ctx.skip();
    const context = await browser.newContext({
      viewport: { width: 700, height: 600 },
      hasTouch: true,
      isMobile: true,
    });
    const tab = await context.newPage();
    try {
      await tab.setContent(`<!doctype html><html>${page}</html>`);
      // The instrument: this page is a touch screen.
      expect(
        await tab.evaluate(() => matchMedia('(hover: none) and (pointer: coarse)').matches)
      ).toBe(true);
      await tab.tap('#trigger');
      await tab.waitForSelector('[data-testid="rename"]');
      expect((await hints(tab)).map(({ width }) => width)).toEqual([0, 0, 0, 0]);
      await tab.keyboard.press('Backspace');
      await expect.poll(() => log(tab)).toBe('delete');
    } finally {
      await context.close();
    }
  });
});
