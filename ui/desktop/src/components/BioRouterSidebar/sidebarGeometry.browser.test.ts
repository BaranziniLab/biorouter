// @vitest-environment node
/** Measure the authored column and chat rules against desktop typography in Chromium. */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const SIDEBAR_CSS = resolve(here, 'sidebar.css');
const MAIN_CSS = resolve(here, '../../styles/main.css');

/** The tokens the geometry reads. Their values come from main.css, so a token change is caught. */
const TOKEN_NAMES = [
  '--chrome-height',
  '--control-md',
  '--control-sm',
  '--shape-control',
  '--shape-inner',
  '--icon-row',
  '--radius-element',
  '--radius-inner',
  '--text-secondary',
  '--text-secondary--line-height',
  '--text-supporting',
  '--text-supporting--line-height',
  '--dur-fast-min',
  '--dur-fast',
  '--dur-fast-max',
  '--dur-slow',
  '--ease-out',
];

function readTokens(css: string): string {
  const lines = TOKEN_NAMES.map((name) => {
    const match = css.match(new RegExp(`${name.replace(/-/g, '\\-')}:\\s*([^;]+);`));
    if (!match) throw new Error(`main.css does not declare ${name}`);
    return `  ${name}: ${match[1].trim()};`;
  });
  return `:root {\n${lines.join('\n')}\n}`;
}

/** WS-ICONS' 16px slot for every chat glyph, read from main.css rather than restated. */
function readChatKindIconRule(css: string): string {
  const match = css.match(/\.br-chat-kind-icon\s*\{[^}]*\}/);
  if (!match) throw new Error('main.css has no .br-chat-kind-icon rule');
  return match[0];
}

/** Tailwind's preflight, the parts the layout depends on. */
const PREFLIGHT = `
*, *::before, *::after { box-sizing: border-box; }
body { margin: 0; font-family: Arial, sans-serif; }
button { margin: 0; padding: 0; border: 0; background: none; font: inherit; color: inherit; }
ul { margin: 0; padding: 0; }
svg { display: block; }
:root { --overlay-hover: #eee; --overlay-pressed: #e6e6e6; --sidebar-icon: #333;
  --sidebar-border: #ccc; --accent-bar: #e8603c; --text-muted: #666; --text-default: #111;
  --text-subtle: #777; --background-focus: #ddd; --border-focus: #555; --border-subtle: #ccc;
  --background-default: #fff; }
`;

const navRow = (id: string, label: string, extra = '') =>
  `<li><button type="button" class="br-nav-row" id="${id}"${extra}>` +
  `<svg class="br-nav-row-icon" id="${id}-icon" viewBox="0 0 16 16"></svg>` +
  `<span class="br-nav-row-label" id="${id}-label">${label}</span></button></li>`;

const chatRow = (id: string, title: string, active = false, itemAttrs = '') =>
  `<li class="br-chat-row-item"${itemAttrs}>` +
  `<button type="button" class="br-nav-row br-chat-row" id="${id}"${active ? ' aria-current="page"' : ''}>` +
  `<svg class="br-chat-kind-icon" id="${id}-glyph" viewBox="0 0 16 16"></svg>` +
  `<span class="br-nav-row-label" id="${id}-label">${title}</span>` +
  `<span class="br-chat-row-trailing" id="${id}-trailing"><span class="br-chat-row-ring"></span></span>` +
  `</button>` +
  `<button type="button" class="br-chat-row-more" id="${id}-more" style="width:24px;height:24px"></button>` +
  `</li>`;

function page(css: string, width: number): string {
  return (
    '<!doctype html><html><head><style>' +
    css +
    '</style></head><body>' +
    `<div id="conversations-column" style="display:flex;flex-direction:column;width:${width}px;height:760px">` +
    '<div class="br-sidebar-brand" id="brand"><div class="br-sidebar-view-slot">' +
    '<button type="button" class="br-sidebar-view" id="view"><svg></svg><span>Date · Last activity</span></button>' +
    '</div></div>' +
    '<div class="br-nav-group"><ul class="br-nav-list" id="nav">' +
    navRow('newchat', 'New chat') +
    '</ul></div>' +
    '<div class="br-sidebar-chats">' +
    '<div class="br-sidebar-chats-scroll" id="scroll"><div class="br-sidebar-chat-groups">' +
    '<section class="br-sidebar-group"><p class="br-sidebar-bucket" id="bucket">Today</p>' +
    '<ul class="br-nav-list">' +
    chatRow(
      'chat1',
      'Cohort pull for the IRB amendment with a title long enough to truncate',
      true
    ) +
    chatRow('chat2', 'Volcano plot') +
    chatRow('chat3', 'Crew · #general') +
    // A row being renamed: the same 32px box, the glyph, then the 24px input.
    '<li class="br-chat-row-item"><div class="br-nav-row br-chat-row" data-editing="true" id="editing">' +
    '<svg class="br-chat-kind-icon" id="editing-glyph" viewBox="0 0 16 16"></svg>' +
    '<input class="br-chat-row-rename-input" id="editing-input" value="Volcano plot">' +
    '<span class="br-chat-row-trailing"></span></div></li>' +
    '</ul></section>' +
    // A folder group's header (Group by Folder): chevron and name.
    '<section class="br-sidebar-group"><div class="br-sidebar-folder" id="folder">' +
    '<button type="button" class="br-sidebar-folder-toggle" id="folder-toggle" aria-expanded="true">' +
    '<svg class="br-nav-chevron" id="folder-chevron" viewBox="0 0 16 16"></svg>' +
    '<span class="br-nav-row-label" id="folder-label">project</span></button>' +
    '<div class="br-sidebar-actions"><button type="button" style="width:24px;height:24px"></button></div>' +
    '</div><ul class="br-nav-list">' +
    chatRow('chat4', 'Figure 3 draft') +
    // A row whose menu is open keeps its hover ground; "Show more" sits in the label column.
    chatRow('chat5', 'Row with its menu open', false, ' data-menu-open') +
    '<li><button type="button" class="br-nav-row br-sidebar-quiet-row" id="more" aria-expanded="false">' +
    '<span class="br-nav-row-label" id="more-label">Show more</span></button></li>' +
    '</ul></section></div></div></div>' +
    '<div class="br-sidebar-footer" id="footer"><ul class="br-nav-list">' +
    navRow('settings', 'Settings') +
    '</ul></div>' +
    '</div></body></html>'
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

const EPSILON = 0.5;
const near = (actual: number, expected: number, what: string) =>
  expect(Math.abs(actual - expected), `${what}: ${actual} vs ${expected}`).toBeLessThanOrEqual(
    EPSILON
  );

type Box = {
  top: number;
  bottom: number;
  left: number;
  right: number;
  width: number;
  height: number;
};

describe('the app sidebar in a real layout engine', () => {
  let browser: Browser | null = null;
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found (Playwright’s or Google Chrome) — skipping the sidebar geometry ' +
          'tests. Run `npx playwright install chromium` to enable them.'
      );
    }
    const main = readFileSync(MAIN_CSS, 'utf8');
    css = [
      readTokens(main),
      PREFLIGHT,
      readChatKindIconRule(main),
      readFileSync(SIDEBAR_CSS, 'utf8'),
      readFileSync(resolve(here, '../Layout/shell.css'), 'utf8'),
    ].join('\n');
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(width: number): Promise<Page> {
    const tab = await browser!.newPage({
      viewport: { width: 1440, height: 900 },
      reducedMotion: 'reduce',
    });
    await tab.setContent(page(css, width));
    return tab;
  }

  const boxes = (tab: Page, ids: string[]) =>
    tab.evaluate((list) => {
      const out: Record<string, Box> = {};
      for (const id of list) {
        const r = document.getElementById(id)!.getBoundingClientRect();
        out[id] = {
          top: r.top,
          bottom: r.bottom,
          left: r.left,
          right: r.right,
          width: r.width,
          height: r.height,
        };
      }
      return out;
    }, ids);

  for (const width of [216, 260, 360]) {
    it(`draws 32px rows on a 34px pitch, icons at x=10 and labels at x=36, at ${width}px`, async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await open(width);
      const rows = ['newchat', 'chat1', 'chat2', 'chat3', 'settings'];
      const icons = ['newchat-icon', 'chat1-glyph', 'chat2-glyph', 'settings-icon'];
      const labels = ['newchat-label', 'chat1-label', 'chat2-label', 'settings-label'];
      const b = await boxes(tab, [
        ...rows,
        ...icons,
        ...labels,
        'chat1-trailing',
        'chat1-more',
        'brand',
        'bucket',
        'view',
      ]);

      for (const id of rows) {
        near(b[id].height, 32, `${id} height`);
        near(b[id].left, 0, `${id} left edge`);
        near(b[id].right, width - 10, `${id} right edge`);
      }
      near(b.chat2.top - b.chat1.top, 34, 'chat pitch');
      near(b.chat3.top - b.chat2.top, 34, 'chat pitch');

      for (const icon of icons) {
        near(b[icon].left, 10, `${icon} x`);
        near(b[icon].width, 16, `${icon} width`);
      }
      for (const label of labels) near(b[label].left, 36, `${label} x`);
      near(b['chat1-trailing'].right, width - 20, 'trailing slot right');
      near(b['chat1-label'].right, width - 20, 'title runs underneath the action slot');
      expect(
        await tab.locator('#chat1-label').evaluate((label) => getComputedStyle(label).maskImage)
      ).toContain('linear-gradient');
      near(
        b['chat1-more'].left + b['chat1-more'].width / 2,
        b['chat1-trailing'].left + b['chat1-trailing'].width / 2,
        '⋯ centre x'
      );
      near(b['chat1-more'].top - b.chat1.top, 4, '⋯ top inset');
      near(b.brand.top, 0, 'brand top');
      near(b.brand.height, 44, 'brand height');
      near(b.view.right, width - 14, 'view end');
      near(b.view.top, 8, 'view top');
      near(b.view.height, 28, 'view height');
      near(b.newchat.top, 50, 'new chat top');
      near(b.bucket.top, 94, 'bucket top');
      near(b.bucket.height, 28, 'bucket height');
      near(b.chat1.top, 122, 'first chat top');
      const bucketText = await tab.evaluate(() => {
        const range = document.createRange();
        range.selectNodeContents(document.getElementById('bucket')!);
        return range.getBoundingClientRect().left;
      });
      near(bucketText, 36, 'bucket label text x');
      await tab.close();
    });
  }

  it('renames in place with no layout shift', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(260);
    const b = await boxes(tab, ['chat3', 'editing', 'editing-glyph', 'editing-input']);
    near(b.editing.height, 32, 'editing row height');
    near(b.editing.top - b.chat3.top, 34, 'pitch into the editing row');
    near(b['editing-glyph'].left, 10, 'editing glyph x');
    near(b['editing-input'].height, 24, 'input height');
    near(b['editing-input'].top - b.editing.top, 4, 'input centred in the row');
    const textX = await tab.evaluate(() => {
      const input = document.getElementById('editing-input')!;
      const style = getComputedStyle(input);
      return (
        input.getBoundingClientRect().left +
        parseFloat(style.borderLeftWidth) +
        parseFloat(style.paddingLeft)
      );
    });
    near(textX, 36, 'typed text x');
    const fontSize = await tab.evaluate(
      () => getComputedStyle(document.getElementById('editing-input')!).fontSize
    );
    expect(fontSize).toBe('14px');
    await tab.close();
  });

  /** A folder group's header (Group by Folder) is a 28px row on the same columns. */
  it('draws a folder header as a 28px row: chevron at x=12, label at x=36', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(260);
    const b = await boxes(tab, [
      'folder',
      'folder-chevron',
      'folder-label',
      'chat4',
      'chat4-glyph',
    ]);
    near(b.folder.height, 28, 'folder header height');
    near(b.folder.left, 0, 'folder header left');
    near(b.folder.right, 250, 'folder header right');
    near(b['folder-chevron'].left, 12, 'chevron x');
    near(b['folder-chevron'].width, 12, 'chevron width');
    near(b['folder-label'].left, 36, 'folder name x');
    near(b.chat4.top - b.folder.bottom, 0, 'header to first row');
    near(b['chat4-glyph'].left, 10, 'folder chat glyph x');
    await tab.close();
  });

  it('keeps the list height when a gap replaces chat rows and a paging line', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(260);
    const heights = await tab.evaluate(() => {
      const ul = document.querySelector<HTMLElement>('#folder + ul')!;
      const before = ul.getBoundingClientRect().height;
      ul.parentElement!.dataset.pageGap = '';
      ul.innerHTML = '<li class="br-chat-row-gap" style="--br-gap-lines: 3"></li>';
      return { before, after: ul.getBoundingClientRect().height };
    });
    near(heights.before, 96, 'two chat pitches and a paging line');
    near(heights.after, heights.before, 'virtual page height');
    await tab.close();
  });

  it('puts Show more on the label column and keeps a menu-open row lit', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(260);
    const b = await boxes(tab, ['more', 'chat4', 'chat5']);
    near(b.more.height, 28, 'Show more row height');
    const labelX = await tab.evaluate(() => {
      const range = document.createRange();
      range.selectNodeContents(document.getElementById('more-label')!);
      return range.getBoundingClientRect().left;
    });
    near(labelX, 36, 'Show more label x');
    const grounds = await tab.evaluate(() => {
      const ground = (id: string) => getComputedStyle(document.getElementById(id)!).backgroundColor;
      return { open: ground('chat5'), rest: ground('chat4') };
    });
    // --overlay-hover in the page's own stand-in tokens is #eee; a row at rest is transparent.
    expect(grounds.open).toBe('rgb(238, 238, 238)');
    expect(grounds.rest).toBe('rgba(0, 0, 0, 0)');
    await tab.close();
  });

  it('uses a 2px ink rail, changing to accent in Alma Mater', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(260);
    const rail = await tab.evaluate(() => {
      const style = getComputedStyle(document.getElementById('chat1')!, '::before');
      const other = getComputedStyle(document.getElementById('chat2')!, '::before');
      return {
        width: style.width,
        top: style.top,
        bottom: style.bottom,
        background: style.backgroundColor,
        otherContent: other.content,
        fontSize: getComputedStyle(document.getElementById('chat1')!).fontSize,
      };
    });
    expect(rail).toMatchObject({ width: '2px', top: '7px', bottom: '7px' });
    expect(rail.background).toBe('rgb(17, 17, 17)');
    const accent = await tab.evaluate(() => {
      document.documentElement.dataset.theme = 'alma-mater';
      return getComputedStyle(document.getElementById('chat1')!, '::before').backgroundColor;
    });
    expect(accent).toBe('rgb(232, 96, 60)');
    expect(rail.otherContent).toBe('none');
    expect(rail.fontSize).toBe('14px');
    await tab.close();
  });
});
