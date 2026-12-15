// @vitest-environment node
/**
 * Tables, code, cards and forms as an answer shows them, measured in Chromium with the app's own
 * stylesheet: in a phone's width and in the chat's, in light and dark. They have to read as the
 * prose around them, so prose stands beside them on the page and is measured too.
 */
import { createRequire } from 'node:module';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../vite-plugins/fontScale.mjs';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const require = createRequire(import.meta.url);
const HOST = 'http://table.test/';

type Part = { id?: string; component: string; [field: string]: unknown };
const text = (id: string, words: string) => ({ id, component: 'Text', text: words });

const VIEWS: Record<string, Part[]> = {
  table: [
    {
      component: 'DataFrameViewer',
      title: 'Hemoglobin by Dose',
      caption: 'Mean change from the first visit to week 24, in g/dL.',
      columns: ['Arm', 'People', 'Change', 'Interval'],
      rows: [
        ['Placebo', 111, 0.12, '0.02 to 0.22'],
        ['25 mg', 888, -0.7, '0.58 to 0.82'],
        ['100 mg', 130, null, '1.86 to 2.14'],
      ],
    },
  ],
  long: [
    {
      component: 'DataFrameViewer',
      title: 'Every Arm',
      columns: ['Arm', 'People', 'Finding', 'Hemoglobin (g/dL)', 'Phase', 'Site'],
      rows: Array.from({ length: 80 }, (_, i) => [
        'Roxadustat ' + 25 * (1 + (i % 4)) + ' mg',
        40 + ((i * 37) % 61),
        i % 3 ? 'No change' : 'Hemoglobin rose in the first weeks and then held to week 24.',
        10 + (i % 7) / 4,
        'Phase ' + (2 + (i % 2)),
        ['Lhasa', 'La Paz'][i % 2],
      ]),
    },
  ],
  code: [
    {
      component: 'CodePreview',
      title: 'Filter by Frequency',
      language: 'python',
      code:
        'import pandas as pd\n' +
        'keep = frame[(seen >= floor) & (seen <= 1 - floor)]  # '.repeat(3),
    },
  ],
  form: [
    {
      component: 'ParameterForm',
      title: 'Settings for the Model',
      fields: [
        { name: 'rate', label: 'False discovery rate', type: 'number', value: 0.05 },
        { name: 'design', label: 'Design', type: 'select', options: ['Paired', 'Unpaired'] },
      ],
    },
  ],
  parts: [
    { component: 'Column', children: ['notice', 'card', 'go'] },
    { id: 'notice', component: 'Notice', text: 'Three samples have no age.' },
    { id: 'card', component: 'Card', child: 'inside' },
    { id: 'inside', component: 'Column', children: ['words', 'note', 'field', 'code', 'inner'] },
    text('words', 'The cohort has 412 people from three sites.'),
    { id: 'note', component: 'Notice', text: 'Relatedness comes from the genotypes.' },
    { id: 'field', component: 'TextField', label: 'Name of the cohort', value: 'Puno' },
    { id: 'code', component: 'CodePreview', language: 'r', code: 'table(arm)' },
    { id: 'inner', component: 'Card', child: 'last' },
    text('last', 'Two sites share a center.'),
    { id: 'go', component: 'Button', child: 'say', action: { event: { name: 'go' } } },
    text('say', 'Start the alignment.'),
  ],
};

const ENTRY = `
  import { createRoot } from 'react-dom/client';
  import DelimitedTable from './components/artifacts/DelimitedTable';
  import MarkdownContent from './components/MarkdownContent';
  import { AskPaneContext, AskStateContext, createAskPane } from './a2ui/askPane';
  import { FigurePlaceContext } from './a2ui/figurePlace';
  import { CATALOG_ID } from './a2ui/protocol';
  import { SurfaceView } from './a2ui/SurfaceView';
  import { ThemeProvider } from './contexts/ThemeContext';
  import { applyFontSize, loadFontSize } from './hooks/useFontSize';
  const root = createRoot(document.getElementById('root'));
  let turn = 0;
  const pane = createAskPane(() => ({}));
  applyFontSize(loadFontSize());
  window.show = (parts, place) => {
    const components = new Map(parts.map((part) => [part.id ?? 'root', { id: 'root', ...part }]));
    root.render(
      <ThemeProvider key={++turn}>
        <MarkdownContent content="The words of the answer stand around it." />
        <FigurePlaceContext.Provider value={place}>
          <AskPaneContext.Provider value={pane}>
            <AskStateContext.Provider value="open">
              <SurfaceView onPrompt={() => true}
                surface={{ surfaceId: 's', catalogId: CATALOG_ID, dataModel: {}, components }} />
            </AskStateContext.Provider>
          </AskPaneContext.Provider>
        </FigurePlaceContext.Provider>
      </ThemeProvider>
    );
  };
  window.write = (words, rows) =>
    root.render(
      <ThemeProvider>
        <MarkdownContent variant="chat" content={words} />
        <div className="br-paper"><DelimitedTable rows={rows} maxRows={500} /></div>
      </ThemeProvider>
    );
`;

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: SRC, loader: 'tsx' },
    bundle: true,
    write: false,
    outdir: '/out',
    format: 'iife',
    jsx: 'automatic',
    define: {
      'process.env.NODE_ENV': '"test"',
      'process.env.ALPHA': 'false',
      'import.meta.env': '{}',
    },
    external: ['*.woff2', '*.woff', '*.ttf'],
    loader: { '.svg': 'dataurl', '.png': 'dataurl', '.woff2': 'empty' },
    logLevel: 'silent',
  });
  const made = (end: string) => out.outputFiles.find((f) => f.path.endsWith(end))?.text ?? '';
  // Tailwind resolves from `src/styles`, as `vite.renderer.config.mts` runs it.
  const { compile } = await import(require.resolve('@tailwindcss/node'));
  const { Scanner } = require('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(SRC, 'styles/main.css'), 'utf8'), {
    base: resolve(SRC, 'styles'),
    onDependency() {},
  });
  const classes = new Scanner({}).scanFiles([{ content: made('.js'), extension: 'html' }]);
  const css = compiler.build(classes) + made('.css');
  return {
    js: made('.js'),
    css: (await postcss([fontScale()]).process(css, { from: undefined })).css,
  };
}

type Mode = 'light' | 'dark';
type Shown = { width?: number; mode?: Mode; size?: 'small' | 'large'; place?: 'chat' | 'panel' };
type Stage = Window & {
  show: (parts: Part[], place: string) => void;
  write: (words: string, rows: string[][]) => void;
};

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch({ ...options, args: ['--disable-gpu'] });
    } catch {
      // try the next build
    }
  }
  return null;
};

const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the table and form layout tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let files = { js: '', css: '' };
const open: Page[] = [];
beforeAll(async () => {
  if (browser) files = await bundle();
}, 120_000);
afterAll(() => browser?.close());

/** The app's page with nothing on it yet, as wide as asked. */
async function stage({ width = 360, mode = 'light', size = 'small' }: Shown = {}) {
  await open.pop()?.close();
  const page = await browser!.newPage({ viewport: { width, height: 800 }, colorScheme: mode });
  open.push(page);
  const faults: string[] = [];
  page.on('pageerror', (error) => faults.push(String(error)));
  await page.route(HOST + '**', (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/app.js')
      return route.fulfill({ body: files.js, contentType: 'text/javascript' });
    if (path === '/app.css') return route.fulfill({ body: files.css, contentType: 'text/css' });
    const font = resolve(SRC, '../public' + path);
    if (path.startsWith('/fonts/') && existsSync(font))
      return route.fulfill({
        body: readFileSync(font),
        contentType: path.endsWith('.css') ? 'text/css' : 'font/woff2',
      });
    return route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html data-theme="parchment" class="${mode}"><head>
        <link rel="stylesheet" href="/app.css"><link rel="stylesheet" href="/fonts/Field.css">
        <style>html, body { height: auto; overflow: auto } #root { max-width: 760px;
          margin: 0 auto; padding: 16px; box-sizing: content-box }
          @media (max-width: 800px) { #root { box-sizing: border-box } }</style></head>
        <body><script>localStorage.setItem('theme', '${mode}');
          localStorage.setItem('use_system_theme', 'false');
          localStorage.setItem('biorouter:text-size', '${size}');
          localStorage.setItem('theme_family', 'parchment')</script>
        <div id="root"></div><script src="/app.js"></script></body></html>`,
    });
  });
  await page.goto(HOST);
  return { page, faults };
}

/** One view between the words of an answer. */
async function show(view: string, { place = 'chat', ...shown }: Shown = {}) {
  const { page, faults } = await stage(shown);
  await page.evaluate(
    ([parts, at]) => (window as unknown as Stage).show(parts as Part[], at as string),
    [VIEWS[view], place] as const
  );
  await page.waitForSelector('.br-a2ui');
  await page.evaluate(() => document.fonts.ready);
  expect(faults).toEqual([]);
  return page;
}

const type = (page: Page, selector: string) =>
  page
    .locator(selector)
    .first()
    .evaluate((element) => {
      const { fontSize, fontFamily, fontWeight, color } = getComputedStyle(element);
      return { size: parseFloat(fontSize), face: fontFamily, weight: fontWeight, color };
    });

/** Words that run out of the column, and buttons a finger would miss. */
const faults = (page: Page) =>
  page.evaluate(() => {
    const found: string[] = [];
    const root = document.getElementById('root')!;
    const column = root.getBoundingClientRect();
    if (document.documentElement.scrollWidth > innerWidth) found.push('the page scrolls sideways');
    for (const part of root.querySelectorAll('.br-a2ui *')) {
      const box = part.getBoundingClientRect();
      const name = part.tagName.toLowerCase() + ' ' + part.textContent!.slice(0, 20);
      const scrolls = part.closest('.br-data-tools__scroll');
      if (!scrolls && box.right > column.right + 0.5) found.push(name + ' leaves the column');
      // The app's own segments fill their track, which is the 28px control.
      if (part.matches('button:not(.br-segmented-item)') && box.width && box.height < 27.5)
        found.push(name + ' is ' + box.height + ' high');
    }
    return found;
  });

describe.skipIf(!browser).each([
  [360, 'light'],
  [360, 'dark'],
  [900, 'light'],
  [900, 'dark'],
] as const)('at %i px in %s', (width, mode) => {
  it('shows a table in the type of the words around it, with no box and its numbers on one edge', async () => {
    const page = await show('table', { width, mode });
    const prose = await type(page, 'p');
    const name = await type(page, 'tbody td');
    expect(name).toEqual(prose);
    expect(prose.size).toBe(15);
    expect((await type(page, 'thead button')).weight).toBe('600');
    const title = await type(page, 'h3');
    expect(title).toEqual({ ...prose, size: width > 480 + 32 ? 18 : 15, weight: '600' });
    const caption = await type(page, '.br-figure-caption');
    expect(caption.size).toBe(15);
    expect(caption.color).not.toBe(prose.color);

    const drawn = await page.evaluate(() => {
      const frame = document.querySelector('.br-figure-block')!;
      const style = getComputedStyle(frame);
      const left = (selector: string) => {
        const range = document.createRange();
        range.selectNodeContents(document.querySelector(selector)!);
        return Math.round(range.getBoundingClientRect().left);
      };
      const column = [...document.querySelectorAll('tr')].map((row) => {
        const cell = row.cells[1];
        const words = document.createRange();
        words.selectNodeContents(cell.querySelector('button')?.firstChild ?? cell);
        const { right, width: wide } = words.getBoundingClientRect();
        return { right: Math.round(right), wide: wide.toFixed(1) };
      });
      const lines = [...document.querySelectorAll('tbody tr')].map(
        (row) => getComputedStyle(row.querySelector('td')!).borderBottomColor !== 'rgba(0, 0, 0, 0)'
      );
      return {
        frame: [style.borderTopWidth, style.paddingLeft, style.backgroundColor],
        edges: [left('p'), left('h3'), left('thead button'), left('tbody td')],
        column,
        lines,
      };
    });
    expect(drawn.frame).toEqual(['0px', '0px', 'rgba(0, 0, 0, 0)']);
    expect(new Set(drawn.edges).size, String(drawn.edges)).toBe(1);
    expect(new Set(drawn.column.map((cell) => cell.right)).size).toBe(1);
    // 111 is as wide as 888.
    expect(drawn.column[1].wide).toBe(drawn.column[2].wide);
    expect(drawn.lines).toEqual([true, true, false]);
    expect(await faults(page)).toEqual([]);
  });

  it('keeps a wide table inside its own scroller and says there is more of it', async () => {
    const page = await show('long', { width, mode });
    const scroller = page.locator('.br-data-tools__scroll');
    const { across, ...rest } = await scroller.evaluate((element) => ({
      across: element.scrollWidth > element.clientWidth,
      down: element.scrollHeight > element.clientHeight,
      keeps: getComputedStyle(element).overflowX,
      masked: getComputedStyle(element).maskImage !== 'none',
    }));
    expect(across).toBe(width < 900);
    expect(rest).toEqual({ down: false, keeps: 'auto', masked: across });
    // A person with a keyboard can reach what is out of sight, and passes by when nothing is.
    expect(await scroller.getAttribute('tabindex')).toBe(across ? '0' : null);
    expect(await page.locator('tbody tr').count()).toBe(12);
    expect(await faults(page)).toEqual([]);
    await page.getByRole('button', { name: 'Select rows' }).click();
    await page.getByRole('checkbox', { name: 'Select row 2', exact: true }).check();
    expect(await faults(page)).toEqual([]);
  });

  it.each(['code', 'form', 'parts'])('keeps a view with %s in the column', async (view) => {
    const page = await show(view, { width, mode });
    expect(await faults(page)).toEqual([]);
  });
});

describe.skipIf(!browser)('a view in an answer', () => {
  it('never draws a box in a box', async () => {
    const boxes = (page: Page) =>
      page.evaluate(() => {
        const ground = (element: Element) => {
          const { backgroundColor, borderTopColor, borderTopWidth } = getComputedStyle(element);
          const filled = backgroundColor !== 'rgba(0, 0, 0, 0)';
          const edged = borderTopWidth !== '0px' && borderTopColor !== 'rgba(0, 0, 0, 0)';
          return (filled || edged) && !element.matches('button, input, select, textarea, th, td');
        };
        return [...document.querySelectorAll('.br-a2ui *')]
          .filter((element) => ground(element) && !element.closest('button, label, thead, hr'))
          .map((element) => {
            let depth = 0;
            for (let e: Element | null = element; e; e = e.parentElement)
              if (e.matches('.br-a2ui *') && ground(e)) depth++;
            return depth;
          });
      });
    for (const view of ['table', 'long']) expect(await boxes(await show(view))).toEqual([]);
    expect(await boxes(await show('code'))).toEqual([1]);
    // The notice and the card: what stands inside the card has no ground of its own.
    const page = await show('parts');
    expect(await boxes(page)).toEqual([1, 1]);
    const grounds = await page.evaluate(() => {
      const of = (selector: string) =>
        getComputedStyle(document.querySelector(selector)!).backgroundColor;
      return { card: of('.br-a2ui-card'), field: of('.br-a2ui-card textarea') };
    });
    expect(grounds.field).not.toBe(grounds.card);
  });

  it('wraps a long line of code and keeps every character of it', async () => {
    const page = await show('code');
    const block = page.getByRole('region', { name: 'Code' });
    const shown = await block.evaluate((element) => ({
      across: element.scrollWidth - element.clientWidth,
      high: element.getBoundingClientRect().height,
      said: element.textContent,
    }));
    expect(shown.across).toBe(0);
    expect(shown.high).toBeGreaterThan(80);
    expect(shown.said).toBe(VIEWS.code[0].code);
  });

  it('keeps the names of the columns in sight while 50 rows scroll in the side panel', async () => {
    const page = await show('long', { width: 480, place: 'panel' });
    expect(await page.locator('tbody tr').count()).toBe(50);
    const scroller = page.locator('.br-data-tools__scroll');
    const gap = () =>
      page.evaluate(() => {
        const top = (selector: string) =>
          document.querySelector(selector)!.getBoundingClientRect().top;
        return Math.round(top('thead') - top('.br-data-tools__scroll'));
      });
    expect(await gap()).toBe(0);
    await scroller.evaluate((element) => element.scrollTo(0, 700));
    expect(await scroller.evaluate((element) => element.scrollTop)).toBe(700);
    const header = page.getByRole('button', { name: 'People' });
    const { x, y } = (await header.boundingBox())!;
    const over = await page.evaluate(
      ([left, top]) => document.elementFromPoint(left + 4, top + 12)?.textContent,
      [x, y]
    );
    expect(over).toBe('People');
    const opaque = await page
      .locator('thead th')
      .first()
      .evaluate((cell) => getComputedStyle(cell).backgroundColor);
    expect(opaque).toMatch(/^rgb\(/);
  });

  it('moves the focus edge from cell to cell and sorts from the keyboard', async () => {
    const page = await show('table', { width: 900 });
    await page.getByRole('button', { name: 'Arm' }).focus();
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('Enter');
    const people = () =>
      page
        .locator('tbody tr td:nth-child(2)')
        .evaluateAll((cells) => cells.map((c) => c.textContent));
    expect(await people()).toEqual(['111', '130', '888']);
    const arrow = page.locator('th[aria-sort] svg');
    expect(await arrow.evaluate((mark) => getComputedStyle(mark).opacity)).toBe('1');
    // The mark stands in the gap between two names and covers neither.
    const clear = await arrow.evaluate((mark) => {
      const box = mark.getBoundingClientRect();
      const before = document.createRange();
      before.selectNodeContents(document.querySelector('thead button')!.firstChild!);
      const own = document.createRange();
      own.selectNodeContents(mark.parentElement!.firstChild!);
      return (
        box.left >= before.getBoundingClientRect().right &&
        box.right <= own.getBoundingClientRect().left + 0.5
      );
    });
    expect(clear).toBe(true);
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await page.keyboard.press('ArrowDown');
    const focused = await page.evaluate(() => {
      const cell = document.activeElement!;
      const { outlineStyle, outlineWidth } = getComputedStyle(cell);
      return [cell.textContent, outlineStyle, outlineWidth];
    });
    expect(focused).toEqual(['100 mg', 'solid', '2px']);
  });
});

describe.skipIf(!browser)('a table written in the answer, and a CSV in the panel', () => {
  const rows = [
    ['Gene', 'Chr', 'Beta', 'SE', 'P', 'N'],
    ['APOE', '19', '1.12', '0.04', '2e-9', '412'],
    ['TREM2', '6', '0.87', '0.11', '4e-6', '398'],
    ['BIN1', '2', '0.17', '0.02', '1e-8', '405'],
  ];
  const line = (cells: string[]) => `| ${cells.join(' | ')} |`;
  const words = [
    'The words of the answer stand around it.',
    '',
    line(rows[0]),
    '| :--- | ---: | ---: | ---: | ---: | ---: |',
    ...rows.slice(1).map(line),
  ].join('\n');
  const write = async (shown: Shown) => {
    const { page } = await stage(shown);
    await page.evaluate(([said, table]) => (window as unknown as Stage).write(said, table), [
      words,
      rows,
    ] as const);
    await page.waitForSelector('.br-paper-table');
    await page.evaluate(() => document.fonts.ready);
    return page;
  };

  it.each(['.biorouter-markdown', '.br-paper'])(
    'keeps the sort arrow of %s out of sight until it is wanted',
    async (where) => {
      const page = await write({ width: 900 });
      const seen = () =>
        page
          .locator(`${where} .br-table-sort`)
          .evaluateAll((arrows) =>
            arrows.flatMap((arrow, at) => (getComputedStyle(arrow).opacity === '1' ? [at] : []))
          );
      expect(await seen()).toEqual([]);
      const header = page.locator(`${where} th`, { hasText: 'Beta' });
      const numbers = page.locator(`${where} td`, { hasText: '1.12' });
      const edge = async () => (await numbers.boundingBox())!.x;
      const before = await edge();
      await header.hover();
      expect(await seen()).toEqual([2]);

      // It stands in the gap, over neither its own name nor the one before it.
      const clear = await header.evaluate((cell) => {
        const words = (element: Element) => {
          const range = document.createRange();
          range.selectNodeContents(element.querySelector('.br-table-head')!.firstChild!);
          return range.getBoundingClientRect();
        };
        const arrow = cell.querySelector('svg')!.getBoundingClientRect();
        return (
          arrow.left >= words(cell.previousElementSibling!).right && arrow.right <= words(cell).left
        );
      });
      expect(clear).toBe(true);

      await header.getByRole('button').click();
      await page.mouse.move(5, 790);
      expect(await seen()).toEqual([2]);
      await header.getByRole('button').press('Enter');
      await header.getByRole('button').press('Enter');
      // At the keyboard, with nothing sorted.
      expect(await header.getAttribute('aria-sort')).toBeNull();
      expect(await seen()).toEqual([2]);
      await page.evaluate(() => (document.activeElement as HTMLElement).blur());
      expect(await seen()).toEqual([]);
      expect(await edge()).toBe(before);
    }
  );

  it.each(['small', 'large'] as const)(
    'reads as the words around it, six short columns in a phone’s width, at the %s text size',
    async (size) => {
      const page = await write({ width: 360, size });
      const [prose, cell, head] = await Promise.all(
        ['.biorouter-markdown p', '.biorouter-markdown td', '.biorouter-markdown th'].map((part) =>
          type(page, part)
        )
      );
      expect(cell.size).toBe(prose.size);
      expect(head.size).toBeLessThan(prose.size);
      expect(head.size).toBeGreaterThan(prose.size * 0.9);
      await page.screenshot({});
      const scroller = page.locator('.br-md-table-scroll');
      expect(await scroller.evaluate((box) => box.scrollWidth - box.clientWidth)).toBe(0);
    }
  );
});
