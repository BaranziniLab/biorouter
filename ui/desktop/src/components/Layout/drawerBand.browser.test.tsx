// @vitest-environment node
/**
 * The page band in a narrow `biorouter serve` browser, where the sidebar is a drawer (#575).
 *
 * Under 930px a browser swaps the sidebar for a drawer: a sheet portalled over the page, so no
 * collapsed sidebar sits beside the inset and the reserve rule every band keys on
 * (`[data-slot='sidebar'][data-state='collapsed']`) never matched there. The two floating
 * titlebar controls (sidebar toggle and new window) stay in place at the band's left end, and at
 * a phone's 390px the Skills band's title and count sat under them (#575's live check). The
 * wrapper now says it is a drawer (`data-sidebar-drawer`, set by `SidebarProvider` from the same
 * `isMobile` that picks the drawer), and the band takes the same reserve.
 *
 * The real `PageHeader`, `FilterInput` and `Button` are rendered to markup, the whole `main.css`
 * is compiled by Tailwind with the classes that markup uses, and Chromium lays it out inside the
 * drawer wrapper at a phone's width, a tablet's, and the widest drawer.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { renderToStaticMarkup } from 'react-dom/server';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { Plus, Upload } from '../icons/app-icons';
import { EXTENSIONS_COPY } from '../extensions/copy';
import { SKILLS_COPY } from '../skills/copy';
import { workflowsCopy } from '../workflows/copy';
import { Button } from '../ui/button';
import { FilterInput } from '../ui/filter-input';
import { PageHeader, PageHeaderAction } from './PageHeader';
import { getTitlebarControlReserve } from './TitlebarControls';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

/** The serve browser's shim answers `linux` for the platform, so the reserve is the plain one. */
const RESERVE = getTitlebarControlReserve(false);
/**
 * 360px (the narrowest common phone) to 929px (`useIsMobile` turns false at 930px, so this is
 * the widest drawer), with 390px, #575's own width, among them.
 */
const WIDTHS = [360, 375, 390, 414, 600, 768, 929];
/** The filter's floor in a full drawer band (`main.css`, "THE DRAWER TAKES THE SAME RESERVE"). */
const FILTER_FLOOR = 56;

/**
 * A band as `SkillsView`, `ExtensionsView` and `WorkflowsView` render it: the title and its help,
 * a three-digit count where the view has one, the filter, and the primary (Workflows adds its
 * Import action between them).
 */
function band({
  title,
  info,
  count,
  filterLabel,
  importLabel,
  add,
}: {
  title: string;
  info: string;
  count?: number;
  filterLabel: string;
  importLabel?: string;
  add: string;
}): string {
  return renderToStaticMarkup(
    <PageHeader
      title={title}
      info={info}
      adornment={count}
      actions={
        <>
          <FilterInput value="" onValueChange={() => undefined} label={filterLabel} />
          {importLabel ? (
            <PageHeaderAction icon={Upload} label={importLabel} onClick={() => undefined} />
          ) : null}
          <Button>
            <Plus aria-hidden />
            {add}
          </Button>
        </>
      }
    />
  );
}

const BANDS = {
  skills: band({
    title: SKILLS_COPY.title,
    info: SKILLS_COPY.info,
    count: 132,
    filterLabel: SKILLS_COPY.filterLabel,
    add: SKILLS_COPY.add,
  }),
  extensions: band({
    title: EXTENSIONS_COPY.title,
    info: EXTENSIONS_COPY.info,
    count: 132,
    filterLabel: EXTENSIONS_COPY.filterLabel,
    add: EXTENSIONS_COPY.add,
  }),
  workflows: band({
    title: workflowsCopy.title,
    info: workflowsCopy.info,
    filterLabel: workflowsCopy.filterLabel,
    importLabel: workflowsCopy.importWorkflow,
    add: workflowsCopy.newWorkflow,
  }),
};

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

describe('the page band in a browser drawer (#575)', () => {
  let browser: Browser | null = null;
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the drawer band tests.');
      return;
    }
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    css = compiler.build(
      new Scanner({}).scanFiles(
        Object.values(BANDS).map((content) => ({ content, extension: 'html' }))
      )
    );
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /**
   * The app shell as a narrow browser lays it out: the wrapper, AppLayout's box carrying the
   * reserve, and the inset. The drawer itself is portalled to `<body>` and closed, so nothing
   * sits beside the inset. `drawer: false` is the same shell as it was before the wrapper said
   * so, which is how every drawer looked until #575's fix.
   */
  async function open(html: string, width: number, { drawer = true } = {}): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width, height: 300 } });
    await tab.setContent(
      `<!doctype html><html class="light"><head><style>${css}</style></head><body style="margin:0">
        <div data-slot="sidebar-wrapper" ${drawer ? 'data-sidebar-drawer=""' : ''} style="display:flex">
          <div style="display:flex;flex:1 1 auto;min-width:0;--biorouter-titlebar-control-reserve:${RESERVE}px">
            <main data-slot="sidebar-inset" style="flex:1 1 auto;min-width:0;display:flex;flex-direction:column">
              ${html}
            </main>
          </div>
        </div>
      </body></html>`
    );
    return tab;
  }

  const read = (tab: Page) =>
    tab.evaluate(() => {
      const box = (el: Element) => {
        const r = el.getBoundingClientRect();
        return { left: r.left, right: r.right, width: r.width };
      };
      const bar = document.querySelector('.biorouter-page-header-bar')!;
      const h1 = bar.querySelector('h1')!;
      const count = bar.querySelector('.biorouter-page-header-adornment');
      // Every visible piece of the band, left to right: the help glyph's whole hit box (it
      // hangs 5px past its layout box by design), the count, the filter, any icon action and
      // the primary. None may overlap the next, and the last must end inside the bar.
      const pieces = [
        bar.querySelector('.biorouter-page-header-title .br-info-tip')!,
        ...(count ? [count] : []),
        ...bar.querySelector('.biorouter-page-header-actions')!.children,
      ].map(box);
      return {
        pageOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
        bar: box(bar),
        barOverflow: bar.scrollWidth - bar.clientWidth,
        title: box(bar.querySelector('.biorouter-page-header-title')!),
        titleWhole: h1.scrollWidth <= h1.clientWidth,
        pieces,
        filter: box(bar.querySelector('[data-slot="filter-input"]')!),
      };
    });

  type Reading = Awaited<ReturnType<typeof read>>;

  function expectNothingOverlaps(m: Reading, what: string) {
    for (let i = 1; i < m.pieces.length; i++) {
      expect(
        m.pieces[i].left,
        `${what}: piece ${i} starts after piece ${i - 1}`
      ).toBeGreaterThanOrEqual(m.pieces[i - 1].right - 0.5);
    }
    expect(m.pieces[m.pieces.length - 1].right, `${what}: ends inside the bar`).toBeLessThanOrEqual(
      m.bar.right + 0.5
    );
    expect(m.barOverflow, `${what}: nothing runs past the bar`).toBeLessThanOrEqual(0);
    expect(m.pageOverflow, `${what}: no sideways scroll`).toBeLessThanOrEqual(0);
  }

  it('keeps every band clear of the titlebar controls, from a phone to the widest drawer', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [name, html] of Object.entries(BANDS)) {
      for (const width of WIDTHS) {
        const what = `${name} at ${width}px`;
        const tab = await open(html, width);
        try {
          const m = await read(tab);
          // The reserve is a margin, as beside a collapsed sidebar: the drag rect starts after
          // it, and so does the title.
          expect(m.bar.left, `${what}: the reserve is in force`).toBe(RESERVE);
          expect(m.title.left, `${what}: the title clears the controls`).toBeGreaterThanOrEqual(
            RESERVE
          );
          expectNothingOverlaps(m, what);
          expect(m.filter.width, `${what}: the filter keeps its floor`).toBeGreaterThanOrEqual(
            FILTER_FLOOR - 0.5
          );
        } finally {
          await tab.close();
        }
      }
    }
  });

  /** The controls give way only when the band is full: with room, nothing changes size. */
  it('leaves the filter and the title whole where the band has room', async (ctx) => {
    if (!browser) return ctx.skip();
    for (const [name, html] of Object.entries(BANDS)) {
      const roomy = await open(html, 929);
      const plain = await open(html, 929, { drawer: false });
      try {
        const m = await read(roomy);
        const before = await read(plain);
        expect(m.titleWhole, `${name}: the title is whole`).toBe(true);
        expect(m.filter.width, `${name}: the filter keeps its width`).toBeCloseTo(
          before.filter.width,
          1
        );
      } finally {
        await roomy.close();
        await plain.close();
      }
    }
  });

  /**
   * The instrument: the same shell without the wrapper's word is the drawer as it was, and at a
   * phone's 390px it reads #575's defect (the Skills title under the controls) and the overflow
   * Extensions and Workflows already had. A test that cannot fail says nothing.
   */
  it('reads the old overlap and overflow without the drawer rule', async (ctx) => {
    if (!browser) return ctx.skip();
    const skills = await open(BANDS.skills, 390, { drawer: false });
    const workflows = await open(BANDS.workflows, 360, { drawer: false });
    try {
      const m = await read(skills);
      expect(m.title.left).toBeLessThan(RESERVE);
      expect(m.pieces[1].left, 'the count sat under the controls').toBeLessThan(RESERVE);
      expect((await read(workflows)).pageOverflow).toBeGreaterThan(0);
    } finally {
      await skills.close();
      await workflows.close();
    }
  });
});
