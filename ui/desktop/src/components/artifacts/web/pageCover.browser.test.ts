// @vitest-environment node
/**
 * Nothing is drawn under a page or cut by it (panel.md 13.5), in a real browser: jsdom lays nothing
 * out, so it cannot tell a menu that lies over the page from one that does not.
 *
 * Electron's `WebContentsView` is played by `#native`: a box outside `body`, above everything in the
 * window, at the bounds and the visibility main is told. The menu, the tooltip and the dialog are
 * the app's own, the toasts are react-toastify's under `shell.css`, and the picture is a data URL.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { ToastContainer, toast } from 'react-toastify';
import { Dialog, DialogContent, DialogTitle } from '../../ui/dialog';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
  DropdownMenuSub, DropdownMenuSubContent, DropdownMenuSubTrigger,
} from '../../ui/dropdown-menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import * as cover from './pageCover';

const w = window as any;
w.log = [];
w.stillDelay = 0;
w.stillFails = false;
const native = document.createElement('div');
native.id = 'native';
native.style.cssText = 'position:fixed;z-index:2147483647;background:rgb(200,0,0);display:none';
document.documentElement.append(native);
const picture = () => {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 8;
  const ink = canvas.getContext('2d')!;
  ink.fillStyle = 'rgb(0, 0, 200)';
  ink.fillRect(0, 0, 8, 8);
  return canvas.toDataURL('image/png');
};
w.electron = {
  embeddedBrowser: {
    setVisible: async (_viewId: string, visible: boolean) => {
      // What stands in the slot at the moment main hides or shows the page.
      const still = document.querySelector('[data-br-page-still]') as HTMLImageElement | null;
      w.log.push((visible ? 'show' : 'hide') + (still?.complete ? '+still' : ''));
      native.style.display = visible ? 'block' : 'none';
    },
    still: async () => {
      w.log.push('still');
      await new Promise((done) => setTimeout(done, w.stillDelay));
      return w.stillFails
        ? null
        : { dataUrl: picture(), url: 'https://a.test/', sourceRevision: '7', width: 8, height: 8 };
    },
  },
};
w.cover = cover;
w.toast = toast;

function App() {
  const slot = React.useRef<HTMLDivElement>(null);
  const [dialog, setDialog] = React.useState(false);
  const [toasts, setToasts] = React.useState(true);
  w.setDialog = setDialog;
  w.setToasts = setToasts;
  w.mountSlot = () => {
    const element = slot.current!;
    w.slot = cover.showPageIn({
      viewId: 'p1',
      element,
      place: () => {
        const box = element.getBoundingClientRect();
        Object.assign(native.style, {
          left: box.left + 'px', top: box.top + 'px',
          width: box.width + 'px', height: box.height + 'px',
        });
      },
    });
  };
  return (
    <div className="biorouter-shell" data-testid="shell">
      <div data-slot="sidebar" data-state="expanded">
        <div data-slot="sidebar-container" id="column" />
      </div>
      <div id="chat">
        <DropdownMenu>
          <DropdownMenuTrigger>Chat menu</DropdownMenuTrigger>
          <DropdownMenuContent align="start"><DropdownMenuItem>Rename</DropdownMenuItem></DropdownMenuContent>
        </DropdownMenu>
      </div>
      <div id="panel">
        <div id="bar">
          <Tooltip>
            <TooltipTrigger>Reload</TooltipTrigger>
            <TooltipContent side="bottom">Reload the page</TooltipContent>
          </Tooltip>
          <DropdownMenu>
            <DropdownMenuTrigger>More</DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onSelect={() => w.log.push('find')}>Find in page</DropdownMenuItem>
              <DropdownMenuSub>
                <DropdownMenuSubTrigger>Zoom</DropdownMenuSubTrigger>
                <DropdownMenuSubContent><DropdownMenuItem>Zoom in</DropdownMenuItem></DropdownMenuSubContent>
              </DropdownMenuSub>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        <div id="slot" className="br-page-slot" ref={slot} />
      </div>
      <Dialog open={dialog} onOpenChange={setDialog}>
        <DialogContent><DialogTitle>Import from Chrome</DialogTitle><button>Import</button></DialogContent>
      </Dialog>
      {toasts && (
        <ToastContainer
          position="top-right"
          style={{ top: 'var(--toast-inset-top)', width: 280 }}
          autoClose={false}
        />
      )}
    </div>
  );
}
createRoot(document.getElementById('root')!).render(<App />);
`;

const CSS = `
* { box-sizing: border-box; }
html, body { margin: 0; height: 100%; background: #fff; }
:root { --background-default: #fff; --background-fill: #f4f4f2; --panel-left: 640px; }
.biorouter-shell { padding: 0 !important; background: none !important; }
#column { position: fixed; left: 0; top: 0; width: 0; height: 100%; }
body.biorouter-sidebar-compact #column { width: 300px; background: #eee; }
#chat { position: fixed; left: 20px; top: 20px; }
#panel { position: fixed; left: var(--panel-left); right: 0; top: 0; bottom: 0; display: flex; flex-direction: column; }
#bar { height: 40px; flex: none; display: flex; justify-content: space-between; }
[role="menu"], [role="dialog"] { background: #fff; padding: 8px; min-width: 160px; }
[role="dialog"] { position: fixed; left: 300px; top: 200px; width: 600px; height: 200px; }
[role="menuitem"] { height: 28px; }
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

let browser: Browser | null = null;
let script = '';
let page: Page;

/* eslint-disable @typescript-eslint/no-explicit-any -- the page's own globals, set by ENTRY */
const log = () => page.evaluate(() => (window as any).log as string[]);
const forget = () =>
  page.evaluate(() => {
    (window as any).log.length = 0;
  });
const nativeShown = () =>
  page.evaluate(() => document.getElementById('native')!.style.display === 'block');
const stillThere = () => page.locator('[data-br-page-still]').count();
const covered = () => page.waitForFunction(() => (window as any).cover.isPageCovered('p1'));
const uncovered = () =>
  page.waitForFunction(
    () =>
      !(window as any).cover.isPageCovered('p1') && !document.querySelector('[data-br-page-still]')
  );
/** What a press at the middle of `selector` would reach. */
const reachable = (selector: string) =>
  page.evaluate((query) => {
    const target = document.querySelector(query)!;
    const box = target.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    return !!hit && (target === hit || target.contains(hit));
  }, selector);

beforeAll(async () => {
  const bundle = await build({
    stdin: { contents: ENTRY, resolveDir: here, loader: 'tsx' },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    loader: { '.css': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
    logLevel: 'silent',
  });
  script = bundle.outputFiles[0].text;
  browser = await launchChromium();
}, 60_000);

afterAll(async () => {
  await browser?.close();
});

beforeEach(async (context) => {
  if (!browser) {
    context.skip();
    return;
  }
  page = await browser.newPage({ viewport: { width: 1100, height: 700 } });
  const shell = readFileSync(join(here, '../../Layout/shell.css'), 'utf8');
  const web = readFileSync(join(here, 'web.css'), 'utf8');
  await page.setContent(
    `<!doctype html><html><head><style>${shell}\n${web}\n${CSS}</style></head><body><div id="root"></div></body></html>`
  );
  await page.addScriptTag({ content: script });
  await page.waitForSelector('#slot');
  await page.evaluate(() => (window as any).mountSlot());
});

afterEach(async () => {
  await page?.close();
});

describe('pageCover', () => {
  it('shows the page where its slot is', async () => {
    expect(await nativeShown()).toBe(true);
    expect(await page.locator('#native').boundingBox()).toEqual(
      await page.locator('#slot').boundingBox()
    );
    expect(await log()).toEqual(['show']);
  });

  it('puts the picture in the page’s place before the page goes, and drops it after it is back', async () => {
    await forget();
    await page.getByText('More').click();
    await covered();
    // The picture first, then the page.
    expect(await log()).toEqual(['still', 'hide+still']);
    expect(await nativeShown()).toBe(false);
    const still = page.locator('[data-br-page-still]');
    expect(await still.boundingBox()).toEqual(await page.locator('#slot').boundingBox());
    expect(await page.evaluate(() => (window as any).cover.whenPageCovered('p1'))).toMatchObject({
      url: 'https://a.test/',
      sourceRevision: '7',
    });
    expect(await reachable('[role="menuitem"]')).toBe(true);

    await page.getByRole('menuitem', { name: 'Find in page' }).click();
    await uncovered();
    expect(await log()).toEqual(['still', 'hide+still', 'find', 'show+still']);
    expect(await nativeShown()).toBe(true);
    expect(await page.evaluate(() => (window as any).cover.whenPageCovered('p1'))).toBeNull();
  });

  it('leaves the page alone for a menu that does not reach it', async () => {
    await forget();
    await page.getByText('Chat menu').click();
    await page.waitForSelector('[role="menu"]');
    await page.waitForTimeout(250);
    expect(await log()).toEqual([]);
    expect(await nativeShown()).toBe(true);
  });

  it('a tooltip never takes the page away', async () => {
    await forget();
    await page.getByText('Reload').hover();
    await page.waitForSelector('[data-slot="tooltip-content"]');
    await page.waitForTimeout(250);
    expect(await log()).toEqual([]);
  });

  it('a dialog can be used over the page, and the page is back when it closes', async () => {
    await page.evaluate(() => (window as any).setDialog(true));
    await covered();
    expect(await nativeShown()).toBe(false);
    expect(await reachable('[role="dialog"] button')).toBe(true);
    // A menu over the dialog, and gone: the dialog still needs the place.
    await page.evaluate(() => {
      const extra = document.createElement('div');
      extra.id = 'extra';
      extra.style.cssText = 'position:fixed;left:700px;top:100px;width:200px;height:200px';
      document.body.append(extra);
    });
    await page.evaluate(() => document.getElementById('extra')!.remove());
    await page.waitForTimeout(200);
    expect(await nativeShown()).toBe(false);
    await page.evaluate(() => (window as any).setDialog(false));
    await uncovered();
    expect(await nativeShown()).toBe(true);
  });

  it('a menu that opens beside the page and then grows over it takes its place', async () => {
    await page.evaluate(() => {
      const menu = document.createElement('div');
      menu.id = 'grows';
      menu.style.cssText = 'position:fixed;left:400px;top:100px;width:200px;height:200px';
      document.body.append(menu);
    });
    await page.waitForTimeout(200);
    expect(await nativeShown()).toBe(true);
    await page.evaluate(() => {
      document.getElementById('grows')!.style.width = '400px';
    });
    await covered();
    expect(await nativeShown()).toBe(false);
  });

  it('shows paper when the picture takes too long, and never draws a late one over the page', async () => {
    await page.evaluate(() => {
      (window as any).stillDelay = 600;
    });
    await forget();
    const release = await page.evaluateHandle(() => (window as any).cover.coverPage('resize'));
    await covered();
    expect(await log()).toEqual(['still', 'hide']);
    expect(await stillThere()).toBe(0);
    expect(
      await page.evaluate(() => getComputedStyle(document.getElementById('slot')!).backgroundColor)
    ).toBe('rgb(255, 255, 255)');
    await release.evaluate((give: () => void) => give());
    await uncovered();
    await page.waitForTimeout(600);
    expect(await stillThere()).toBe(0);
    expect(await nativeShown()).toBe(true);
  });

  it('shows paper where no picture can be taken', async () => {
    await page.evaluate(() => {
      (window as any).stillFails = true;
    });
    const answer = await page.evaluate(async () => {
      const { cover } = window as any;
      (window as any).give = cover.coverPage('area');
      return cover.whenPageCovered('p1');
    });
    expect(answer).toBeNull();
    expect(await nativeShown()).toBe(false);
    expect(await stillThere()).toBe(0);
  });

  it('an area selection waits for the picture, and the page comes back when every holder let go', async () => {
    const answer = await page.evaluate(async () => {
      const { cover } = window as any;
      (window as any).area = cover.coverPage('area');
      (window as any).resize = cover.coverPage('resize');
      return cover.whenPageCovered('p1');
    });
    expect(answer).toMatchObject({ url: 'https://a.test/', sourceRevision: '7' });
    await page.evaluate(() => (window as any).resize());
    await page.waitForTimeout(200);
    expect(await nativeShown()).toBe(false);
    await page.evaluate(async () => {
      (window as any).area();
      await (window as any).cover.whenPageShown('p1');
    });
    expect(await nativeShown()).toBe(true);
    await uncovered();
  });

  it('a quick open and close leaves the page shown and no picture', async () => {
    await page.evaluate(() => {
      (window as any).stillDelay = 40;
      for (let turn = 0; turn < 4; turn += 1) (window as any).cover.coverPage('resize')();
    });
    await page.evaluate(() => (window as any).cover.whenPageShown('p1'));
    await page.waitForTimeout(300);
    expect(await nativeShown()).toBe(true);
    expect(await stillThere()).toBe(0);
  });

  it('keeps the picture’s scale while the panel is dragged: the slot clips it', async () => {
    await page.evaluate(async () => {
      (window as any).give = (window as any).cover.coverPage('resize');
      await (window as any).cover.whenPageCovered('p1');
      document.documentElement.style.setProperty('--panel-left', '800px');
      (window as any).slot.moved();
    });
    const still = await page.locator('[data-br-page-still]').boundingBox();
    expect(still?.width).toBe(460);
    expect(still?.x).toBe(800);
    expect((await page.locator('#slot').boundingBox())?.width).toBe(300);
    expect(await nativeShown()).toBe(false);
    await page.evaluate(() => (window as any).give());
    await uncovered();
    // Shown again where the slot is now.
    expect(await page.locator('#native').boundingBox()).toEqual(
      await page.locator('#slot').boundingBox()
    );
  });

  it('the conversations column over a narrow window takes the page’s place', async () => {
    await page.evaluate(() => {
      document.documentElement.style.setProperty('--panel-left', '200px');
      (window as any).slot.moved();
    });
    await uncovered();
    expect(await nativeShown()).toBe(true);
    await page.evaluate(() => document.body.classList.add('biorouter-sidebar-compact'));
    await covered();
    expect(await nativeShown()).toBe(false);
    await page.evaluate(() => {
      document.querySelector('[data-slot="sidebar"]')!.setAttribute('data-state', 'collapsed');
    });
    await uncovered();
    expect(await nativeShown()).toBe(true);
  });

  it('stands toasts over the chat, left of the page, and back in the corner after it', async () => {
    await page.evaluate(() => (window as any).toast('Saved'));
    const toast = page.locator('.Toastify__toast');
    await toast.waitFor();
    await page.waitForTimeout(900);
    const slot = (await page.locator('#slot').boundingBox())!;
    const beside = (await toast.boundingBox())!;
    expect(beside.x).toBeGreaterThanOrEqual(0);
    expect(beside.x + beside.width).toBeLessThanOrEqual(slot.x - 16 + 1);
    expect(await nativeShown()).toBe(true);

    await page.evaluate(() => (window as any).slot.release());
    const corner = (await toast.boundingBox())!;
    expect(corner.x + corner.width).toBeGreaterThan(1100 - 40);
    expect(
      await page.evaluate(() =>
        document.documentElement.style.getPropertyValue('--toast-page-inset')
      )
    ).toBe('');
  });

  it('lets a toast take the page’s place where there is no room beside it', async () => {
    await page.evaluate(() => {
      document.documentElement.style.setProperty('--panel-left', '200px');
      (window as any).slot.moved();
      (window as any).toast('Saved');
    });
    await covered();
    expect(await nativeShown()).toBe(false);
    await page.evaluate(() => (window as any).toast.dismiss());
    await uncovered();
    expect(await nativeShown()).toBe(true);
  });

  it('stops for a page that left the panel: nothing shows it again', async () => {
    await page.evaluate(async () => {
      (window as any).give = (window as any).cover.coverPage('resize');
      await (window as any).cover.whenPageCovered('p1');
      (window as any).slot.release();
    });
    await forget();
    await page.evaluate(() => (window as any).give());
    await page.waitForTimeout(200);
    expect(await log()).toEqual([]);
    expect(await stillThere()).toBe(0);
  });
});
