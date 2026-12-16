// @vitest-environment node
/**
 * The side panel's strip and its one bar, laid out in a real engine on the real stylesheet
 * (panel.md 7 to 9, 13.3): one row for every kind at 360, 520 and 900px, what folds into the `⋯`
 * and in which order, a switch that comes after the bar is on screen, and hints that never hang
 * over a website, which is painted above everything the window draws.
 *
 * The real `PanelTabStrip`, `PanelBar` and `LocationField` are bundled with esbuild, and `main.css`
 * is compiled by Tailwind with the classes the bundle uses.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../../package.json'));

const LONG_FILE = 'differential-expression-by-donor-and-region.csv';

const ENTRY = `
import * as React from 'react';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../../ui/Tooltip';
import { AppTooltipLayer } from '../../ui/AppTooltipLayer';
import { FileText, Globe } from '../../icons/app-icons';
import { LocationField } from './LocationField';
import { PanelBar } from './PanelBar';
import { PanelTabStrip } from './PanelTabStrip';

const nothing = () => {};
const navigation = {
  canGoBack: true, canGoForward: true, isLoading: false,
  back: nothing, forward: nothing, reload: nothing, stop: nothing,
};
const view = (...labels) => ({
  value: labels[0], onChange: nothing, options: labels.map((label) => ({ value: label, label })),
});
const copy = { label: 'Copy text', action: 'copy', run: async () => true };
const more = [{ id: 'reveal', action: 'reveal', label: 'Reveal in Finder', run: nothing }];
const tree = { shown: false, toggle: nothing, paneId: 'tree' };
const path = (...parts) => ({ kind: 'path', parts });
const FILE = { tree, history: true, reload: true };
const KINDS = {
  code: { ...FILE, spec: { copy, more }, text: path('study', 'R', 'volcano.R') },
  markdown: { ...FILE, spec: { view: view('Preview', 'Raw'), copy, more }, text: path('study', 'report.md') },
  table: { ...FILE, spec: { view: view('Table', 'Raw'), copy, more }, text: path('study', 'results', '${LONG_FILE}') },
  image: { ...FILE, spec: { view: view('Fit', '1:1'), copy, more }, text: path('study', 'volcano.png') },
  document: { ...FILE, spec: { more }, text: path('study', 'paper.pdf') },
  folder: { ...FILE, spec: { more }, text: path('study') },
  binary: { ...FILE, spec: { more }, area: null, text: path('study', 'reads.bam') },
  website: { tree: null, history: true, reload: true, spec: { copy, more }, text: { kind: 'address', host: 'pubmed.ncbi.nlm.nih.gov', path: '/39000000/figures/a-long-address' } },
  app: { tree: null, history: false, reload: true, spec: { more }, text: { kind: 'named' } },
  figure: { tree: null, history: false, reload: true, spec: { copy, more }, text: { kind: 'named' } },
  decisions: { tree: null, history: false, reload: false, area: null, spec: { more }, text: { kind: 'named' } },
  // Two files side by side in one folder, one with a short name.
  notes: { ...FILE, spec: { copy, more }, text: path('home', 'paneltest', 'notes.md') },
  picture: { ...FILE, spec: { copy, more }, text: path('home', 'paneltest', 'pic.png') },
};
const AREA = { active: false, unavailable: null, toggle: nothing };

let set = nothing;
window.show = (next) => flushSync(() => set((now) => ({ ...now, ...next })));

function App() {
  const [{ kind, width, editing, bare, update }, setState] = React.useState({ kind: 'code', width: 520 });
  set = setState;
  const { text, spec, area = AREA, ...parts } = KINDS[kind];
  const input = React.useRef(null);
  const field = {
    editing: Boolean(editing), text: '/work/' + kind, typed: null, website: false, refused: null,
    inputRef: input, list: { current: null }, activeRow: null, setActiveRow: nothing, listId: 'l',
    edit: () => true, leave: nothing, change: nothing, onKeyDown: nothing, onBlur: nothing,
    openWebsite: nothing, go: nothing,
  };
  const tabs = [
    { id: 'a', name: '${LONG_FILE}', hover: '/Users/ana/study/results/of/the/second/run/${LONG_FILE}', icon: FileText, hidden: true },
    { id: 'b', name: 'UCSF', hover: 'https://www.ucsf.edu/research/neurology/multiple-sclerosis/trials?phase=2&status=recruiting', icon: Globe, hidden: false },
  ];
  return (
    <AppTooltipProvider>
      <AppTooltipLayer />
      <aside className="br-preview-panel relative flex flex-col" style={{ position: 'fixed', top: 0, right: 0, width, height: 600 }} data-panel-open="true">
        <PanelTabStrip
          tabState={{ tabs, activeTabId: 'a' }}
          measures={{ tabListRef: { current: null }, showTabOverflowMenu: false, tabListScrolled: { start: false, end: false } }}
          pointer={{ activeTabButtonRef: { current: null }, draggedTabId: null, dragOverTabId: null, beginTabPointerDrag: nothing, activateTabFromPointer: nothing }}
          activateTab={nothing} closeTab={nothing} onNewTab={nothing} onHide={nothing}
          previewContentId="content" folded={false} actions={null}
        />
        <PanelBar
          name="A tab" {...parts} navigation={navigation}
          isEditing={Boolean(editing)}
          location={<LocationField field={field} text={text} full={text.kind === 'title' ? null : '/Users/ana/study/results/of/the/second/run/and/the/third/' + kind} isStart={false} placeholder="" />}
          spec={bare ? null : spec}
          update={update ? { label: 'Update', hint: 'The file changed', disabled: false, run: nothing } : null}
          area={area} agent={{ hidden: false, toggle: nothing }}
        />
        <div id="content" style={{ flex: 1 }} />
      </aside>
    </AppTooltipProvider>
  );
}
createRoot(document.getElementById('root')).render(<App />);
`;

const KINDS = [
  'code',
  'markdown',
  'table',
  'image',
  'document',
  'folder',
  'binary',
  'website',
  'app',
  'figure',
  'decisions',
] as const;
type Kind = (typeof KINDS)[number];
/** Two files of one folder, drawn alike. */
const NEIGHBORS = ['notes', 'picture'] as const;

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

interface Show {
  kind?: Kind | (typeof NEIGHBORS)[number];
  width?: number;
  editing?: boolean;
  /** The content has not declared its part of the bar yet. */
  bare?: boolean;
  update?: boolean;
}

describe('the side panel’s bar, laid out', () => {
  let browser: Browser | null = null;
  let page: Page;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the side panel bar tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'jsx', resolveDir: here, sourcefile: 'entry.jsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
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
      readFileSync(resolve(here, '../preview-panel.css'), 'utf8');
    page = await browser.newPage({ viewport: { width: 960, height: 640 } });
    await page.setContent(
      `<!doctype html><html class="light"><head><style>${css}</style></head><body style="margin:0"><div id="root"></div></body></html>`
    );
    await page.addScriptTag({ content: script });
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  const show = async (next: Show) => {
    await page.evaluate(
      (state) => (window as unknown as { show(next: unknown): void }).show(state),
      { editing: false, bare: false, update: false, ...next }
    );
    // The bar answers a change of its width on the next frame.
    await page.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
    );
  };

  const read = () =>
    page.evaluate(() => {
      const bar = document.querySelector('.br-panel-bar')!;
      const frame = bar.getBoundingClientRect();
      const controls = [...bar.querySelectorAll('button, input, [data-testid="panel-location"]')]
        .filter((control) => control.getClientRects().length > 0)
        .map((control) => {
          const box = control.getBoundingClientRect();
          return {
            id: control.getAttribute('data-testid') ?? '',
            isSwitch: control.closest('[data-testid="artifact-view-switch"]') !== null,
            left: box.left - frame.left,
            right: box.right - frame.left,
            width: box.width,
            height: box.height,
            middle: box.top + box.height / 2 - frame.top,
          };
        });
      const has = (id: string) => bar.querySelector(`[data-testid="${id}"]`) !== null;
      const name = bar.querySelector<HTMLElement>('.br-panel-location__name');
      const folders = bar.querySelector<HTMLElement>('.br-panel-location__folders');
      const location = bar.querySelector('[data-testid="panel-location"]')?.getBoundingClientRect();
      const rest = folders?.querySelector<HTMLElement>('.br-panel-location__rest');
      const cut = (box: HTMLElement | null | undefined) =>
        !!box && box.scrollWidth > box.clientWidth + 0.5;
      return {
        height: frame.height,
        width: frame.width,
        scrolls: bar.scrollWidth > bar.clientWidth,
        controls,
        area: has('panel-area'),
        view: has('artifact-view-switch'),
        copy: has('artifact-copy'),
        update: has('artifact-update'),
        more: has('artifact-more-actions'),
        location: location?.width ?? 0,
        name: name && {
          width: name.getBoundingClientRect().width,
          shown:
            location !== undefined &&
            name.getBoundingClientRect().top >= location.top - 1 &&
            name.getBoundingClientRect().bottom <= location.bottom + 1,
        },
        foldersShown:
          folders !== null &&
          location !== undefined &&
          folders.getBoundingClientRect().top < location.bottom - 2 &&
          folders.getBoundingClientRect().bottom > location.top + 2,
        /** The folders are cut short, and how much of them is still read. */
        foldersCut: cut(rest),
        foldersRead: rest?.getBoundingClientRect().width ?? 0,
        nameCut: cut(name),
      };
    });

  it.for(KINDS.flatMap((kind) => [360, 520, 900].map((width) => ({ kind, width }))))(
    '$kind at $width: one 36px row with nothing cut and room for the place',
    async ({ kind, width }, ctx) => {
      if (!browser) return ctx.skip();
      await show({ kind, width });
      const bar = await read();
      expect(bar.height).toBe(36);
      expect(bar.scrolls).toBe(false);
      expect(bar.more).toBe(true);
      expect(bar.location).toBeGreaterThanOrEqual(150);
      const order = [...bar.controls].sort((a, b) => a.left - b.left);
      for (const [index, control] of order.entries()) {
        expect(control.left).toBeGreaterThanOrEqual(8);
        expect(control.right).toBeLessThanOrEqual(bar.width - 8 + 0.5);
        // One row: every middle is the bar's, give or take the hairline under it.
        expect(Math.abs(control.middle - 18)).toBeLessThanOrEqual(1);
        if (index > 0) expect(control.left).toBeGreaterThanOrEqual(order[index - 1].right - 0.5);
        if (control.isSwitch || control.id === 'panel-location') continue;
        expect([control.width, control.height]).toEqual([28, 28]);
      }
    }
  );

  it.for([
    { size: 'Standard', scale: 1.07, place: 136 },
    { size: 'Large', scale: 1.15, place: 119 },
  ])('holds the same at 360 at $size text, and cuts nothing', async ({ scale, place }, ctx) => {
    if (!browser) return ctx.skip();
    // What vite-plugins/fontScale.mjs writes for the bar: its buttons, gaps and ends.
    const larger = await page.addStyleTag({
      content: `:root { --control-sm: ${28 * scale}px; }
        .br-panel-bar { gap: ${8 * scale}px; padding-inline: ${8 * scale}px; }
        .br-panel-bar__group { gap: ${2 * scale}px; }`,
    });
    try {
      await show({ kind: 'code', width: 360 });
      const bar = await read();
      expect(bar).toMatchObject({ copy: true, area: false, more: true, scrolls: false });
      expect(bar.location).toBeGreaterThanOrEqual(place);
      for (const control of bar.controls) expect(control.right).toBeLessThanOrEqual(352);
    } finally {
      await larger.evaluate((style) => (style as HTMLElement).remove());
    }
  });

  it('folds the area, then the switch, then Copy, and keeps the ⋯', async (ctx) => {
    if (!browser) return ctx.skip();
    const seen: string[] = [];
    for (let width = 560; width >= 320; width -= 8) {
      await show({ kind: 'markdown', width });
      const { area, view, copy, more } = await read();
      expect(more).toBe(true);
      const parts = [area && 'area', view && 'view', copy && 'copy'].filter(Boolean).join(' ');
      if (seen[seen.length - 1] !== parts) seen.push(parts);
    }
    expect(seen).toEqual(['area view copy', 'view copy', 'copy', '']);
  });

  it('puts what folded into the ⋯, first', async (ctx) => {
    if (!browser) return ctx.skip();
    await show({ kind: 'table', width: 340 });
    await page.getByTestId('artifact-more-actions').click();
    const words = await page
      .locator('[role="menuitemradio"], [role="menuitem"]')
      .evaluateAll((items) => items.map((item) => item.firstChild?.textContent));
    expect(words).toEqual([
      'Table',
      'Raw',
      'Copy text',
      'Select an area',
      'Reveal in Finder',
      'Hide from the agent',
    ]);
    await page.keyboard.press('Escape');
    await page.locator('[role="menu"]').waitFor({ state: 'detached' });
  });

  it('draws the switch of a content that is read after the bar is on screen', async (ctx) => {
    if (!browser) return ctx.skip();
    // A page of its own: a switch that was measured once is known from then on.
    const fresh = page;
    page = await browser.newPage({ viewport: { width: 960, height: 640 } });
    try {
      await page.setContent(
        `<!doctype html><html class="light"><head><style>${css}</style></head><body style="margin:0"><div id="root"></div></body></html>`
      );
      await page.addScriptTag({ content: script });
      await show({ kind: 'markdown', width: 520, bare: true });
      expect((await read()).view).toBe(false);
      await show({ kind: 'markdown', width: 520 });
      expect((await read()).view).toBe(true);
      // Where it has no room it goes into the menu at once.
      await show({ kind: 'image', width: 360, bare: true });
      await show({ kind: 'image', width: 360 });
      expect(await read()).toMatchObject({ view: false, scrolls: false });
    } finally {
      await page.close();
      page = fresh;
    }
  });

  it('gives an update its place and folds around it', async (ctx) => {
    if (!browser) return ctx.skip();
    await show({ kind: 'markdown', width: 520, update: true });
    const bar = await read();
    expect(bar).toMatchObject({ update: true, scrolls: false, area: false });
    expect(bar.location).toBeGreaterThanOrEqual(150);
  });

  it('a place being typed has the room up to the bar’s end', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const width of [360, 520]) {
      await show({ kind: 'table', width });
      const rest = (await read()).controls.find(({ id }) => id === 'panel-location')!;
      await show({ kind: 'table', width, editing: true });
      const bar = await read();
      const input = bar.controls.find(({ id }) => id === 'panel-location-input')!;
      expect(input.left).toBe(rest.left);
      expect(input.right).toBe(bar.width - 8);
      expect(bar.more).toBe(false);
    }
  });

  it('the folders give way before the name, and go when only a stub would be left', async (ctx) => {
    if (!browser) return ctx.skip();
    await show({ kind: 'code', width: 520 });
    const wide = await read();
    expect(wide).toMatchObject({ foldersShown: true, name: { shown: true } });
    await show({ kind: 'table', width: 360 });
    const narrow = await read();
    expect(narrow.name?.shown).toBe(true);
    expect(narrow.foldersShown).toBe(false);
  });

  it('shows the folders whole or with room to be read, never as a stub, whatever the name', async (ctx) => {
    if (!browser) return ctx.skip();
    // A short name ('pic.png') used to leave just the room for a stub of the folders ("hom… /")
    // where a longer one ('notes.md') left the name alone, so two files of one folder read apart.
    for (let width = 340; width <= 900; width += 10) {
      for (const kind of NEIGHBORS) {
        await show({ kind, width });
        const bar = await read();
        expect(bar.name?.shown, `${kind} at ${width}`).toBe(true);
        expect(bar.nameCut, `${kind} at ${width}`).toBe(false);
        // Six letters of a folder at the least: "home / pa…", never "hom…".
        if (bar.foldersShown && bar.foldersCut)
          expect(bar.foldersRead, `${kind} at ${width}`).toBeGreaterThanOrEqual(6 * 14);
      }
    }
    // At the panel's usual width both files read as their names alone, as every kind does.
    for (const kind of NEIGHBORS) {
      await show({ kind, width: 370 });
      expect((await read()).foldersShown, kind).toBe(false);
    }
  });

  it('no hint of the strip or the bar reaches the content under them', async (ctx) => {
    if (!browser) return ctx.skip();
    await show({ kind: 'website', width: 520 });
    const bottom = await page.evaluate(
      () => document.querySelector('.br-panel-bar')!.getBoundingClientRect().bottom
    );
    const titled = page.locator(
      '.br-tabstrip [data-biorouter-tooltip], .br-panel-bar button:not(:disabled)'
    );
    const count = await titled.count();
    expect(count).toBeGreaterThan(8);
    for (let index = 0; index < count; index += 1) {
      await page.mouse.move(10, 620, { steps: 4 });
      await page.locator('[data-slot="tooltip-content"]').waitFor({ state: 'detached' });
      const control = (await titled.nth(index).boundingBox())!;
      // In steps: a tab's × takes the pointer once the pointer is on its tab.
      await page.mouse.move(control.x + control.width / 2, control.y + control.height / 2, {
        steps: 4,
      });
      const tip = page.locator('[data-slot="tooltip-content"]').last();
      await tip.waitFor();
      const box = (await tip.boundingBox())!;
      expect(box.y + box.height).toBeLessThanOrEqual(bottom);
      expect(box.y).toBeGreaterThanOrEqual(0);
    }
    await page.mouse.move(10, 620);
  }, 60_000);
});
