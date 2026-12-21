// @vitest-environment node
/**
 * Whole answers that ask something, or that a person can adjust, drawn in Chromium from the text a
 * model writes and with the app's own stylesheet. The block itself is measured in
 * `ask/ask.browser.test.tsx`; this is how it stands among the words, the figures and the questions of
 * a running turn, and what a drag does. `ASK_SHOTS_DIR=<folder>` also writes a picture of each one.
 */
import { createRequire } from 'node:module';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../vite-plugins/fontScale.mjs';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const require = createRequire(import.meta.url);
const HOST = 'http://answer.test/';
const SHOTS = process.env.ASK_SHOTS_DIR;

// --- the answers ------------------------------------------------------------------------------

const view = (source: string) => `<a2ui>\n${source}\n</a2ui>`;
const wave = (n: number, seed: number) =>
  Array.from({ length: n }, (_, i) => Math.sin(i * 12.9898 + seed * 78.233) * 43758.5453).map(
    (v) => v - Math.floor(v)
  );
const GENES = ['HMOX2', 'VEGFA', 'EPAS1', 'EGLN1', 'ANKRD37', 'PDK1', 'CA9', 'LOX', 'BNIP3', 'ADM'];
/** As many genes as asked: most do nothing, and the named ones change most. */
const genes = (count: number) => {
  const [a, b] = [wave(count, 3), wave(count, 8)];
  return a.map((v, i) => {
    const named = i < GENES.length;
    const side = b[i] > 0.5 ? 1 : -1;
    return {
      label: GENES[i] ?? `G${i}`,
      log2FoldChange: Number((named ? side * (0.9 + v * 2.2) : (v - 0.5) * 3).toFixed(3)),
      pValue: named ? Number(`1e-${4 + i}`) : Number((10 ** -(b[i] ** 3 * 3)).toPrecision(3)),
    };
  });
};
const volcano = (count: number) =>
  view(`$/fc = 1
$/p = 0.05
root = Column([plot, adjust])
plot = VolcanoPlot(title="Placenta at 4,300 m against sea level", caption="Paired samples, 14 people.", points=${JSON.stringify(genes(count))}, foldChangeThreshold=$/fc, pThreshold=$/p)
adjust = Controls([{name:"fc", label:"Fold change", type:"number", value:$/fc, min:0, max:3, step:0.1}, {name:"p", label:"P below", type:"choice", value:$/p, options:[0.05,0.01,0.001], closed:true}])`);

const EVERY_FIELD = `root = Form("Figure for the paper", [
{name:"look", label:"Look", type:"choice", closed:true, value:"Boxes", options:[{label:"Bars", sketch:"bar"},{label:"Boxes", sketch:"box"},{label:"Points", sketch:"scatter"}]},
{name:"p", label:"Significance level", type:"choice", closed:true, value:0.05, options:[0.05,0.01,0.001]},
{name:"as", label:"Save as", type:"choice", many:true, closed:true, options:["PDF","PNG","SVG"], value:["PDF"]},
{name:"w", label:"Width", type:"number", value:7, min:3, max:12, step:0.5, unit:"in"},
{name:"age", label:"Age at sampling", type:"number", value:[18,65], min:0, max:90, unit:"years"},
{name:"top", label:"Genes to name", type:"number", value:10, min:0},
{name:"keep", label:"Keep paired samples together", type:"boolean", value:true},
{name:"from", label:"Samples from", type:"date", value:"2026-11-02"},
{name:"to", label:"Save to", type:"file", folder:true, value:"~/Downloads/placenta"},
{name:"run", label:"Run name", type:"text"},
{name:"stress", label:"What should it stress?", type:"text", long:true},
{name:"title", label:"Title", type:"text", more:true}])`;

const LEAD = 'Two samples have sex markers that do not match the sheet, S07 and S11.';
const SWAP = view(
  `root = Question("S07 and S11 have each other's sex markers. What should I do?", [{label:"Swap their labels", note:"Both then match the sample sheet"}, {label:"Leave both out", note:"The model keeps 14 samples"}, "Keep them as they are"], value="Swap their labels")`
);

type Scene = {
  /** An answer, as the model wrote it, or a question a tool asked while it waits. */
  text?: string;
  request?: Record<string, unknown>;
  state?: 'open' | 'soon' | 'waiting' | 'closed';
};
const waiting = (surface: Record<string, unknown>[], message: string) => ({
  actionType: 'elicitation',
  id: 'wait',
  message,
  requested_schema: { type: 'object', properties: {} },
  surface: [
    {
      version: '1.0',
      createSurface: { surfaceId: 'w', catalogId: 'biorouter:science:v1', components: surface },
    },
  ],
});

const SCENES: Record<string, Scene> = {
  question: { text: `${LEAD}\n\n${SWAP}` },
  several: {
    text: `The table is ready.\n\n${view('root = Question("Export it as what?", ["CSV table","PDF figure","R script"], value=["CSV table"], many=true)')}`,
  },
  closed: { text: `${LEAD}\n\n${SWAP}`, state: 'closed' },
  form: { text: `I can draw it now. These are the settings I would use.\n\n${view(EVERY_FIELD)}` },
  table: {
    text: `Five files match.\n\n${view('root = Form("Which files should I download?", [{name:"files", label:"Files", type:"table", columns:["File","Size","Added"], rows:[["NA12878_chr20.vcf.gz","41 MB","2026-11-02"],["NA12891_chr20.vcf.gz","39 MB","2026-11-02"],["HG002_chr20.vcf.gz","44 MB","2026-11-09"],["HG003_chr20.vcf.gz","43 MB","2026-11-09"]], value:["NA12878_chr20.vcf.gz","HG002_chr20.vcf.gz"]}])')}`,
  },
  fix: {
    text: `I read these from the labels.\n\n${view('root = Form("Check the dates", [{name:"dates", label:"Dates", type:"table", columns:["Sample","Collected","Site"], rows:[["S07","2026-03-14","Cerro de Pasco"],["S11","2026-03-17","Cerro de Pasco"],["S12","2026-04-02","Lima"]], edit:["Collected"]}])')}`,
  },
  free: {
    text: `The model is fitted.\n\n${view('root = Form("What should the summary stress?", [{name:"words", label:"Words", type:"text", long:true}])')}`,
  },
  file: {
    text: `Four figures are ready.\n\n${view('root = Form("Where should I save the figures?", [{name:"to", label:"Save to", type:"file", folder:true, value:"~/Downloads/placenta"}])')}`,
  },
  date: {
    text: `The label is torn.\n\n${view('root = Form("When was S11 collected?", [{name:"on", label:"Collected", type:"date", value:"2026-03-17"}])')}`,
  },
  number: {
    text: `The scan has 40 slices.\n\n${view('root = Form("How many reads should a sample need?", [{name:"reads", label:"Reads", type:"number", value:5, min:0, max:20, unit:"M"}])')}`,
  },
  switch: {
    text: `Fourteen people have both samples.\n\n${view('root = Form("One setting before I run it", [{name:"paired", label:"Keep paired samples together", type:"boolean", value:true}])')}`,
  },
  // What a chat stored before questions had parts of their own.
  older: {
    text: `Choose the cohort.\n\n${view('root = Column([name, group, flag])\nname = TextField("Study name", "July cohort")\ngroup = ChoicePicker("Group", [{label:"Control", value:"c"},{label:"Treatment", value:"t"}], "t")\nflag = CheckBox("Compare groups", true)')}`,
  },
  decision: {
    text: `Both fit.\n\n${view('root = Decision("Which wording should the notice use?", [{label:"Short and direct", value:"short"},{label:"Long, with the dates", value:"long"}])')}`,
  },
  waiting: {
    state: 'waiting',
    request: waiting(
      [
        {
          id: 'root',
          component: 'Question',
          question: 'Delete the old counts before I write the new ones?',
          options: [
            { label: 'Delete them', note: '12 files, 340 MB' },
            'Keep them in a folder named old',
          ],
        },
      ],
      'Delete the old counts?'
    ),
  },
  waitingForm: {
    state: 'waiting',
    request: waiting(
      [
        {
          id: 'root',
          component: 'Form',
          title: 'Before I run the model',
          fields: [
            { name: 'fdr', label: 'FDR', type: 'choice', options: [0.05, 0.1], value: 0.05 },
            { name: 'cores', label: 'Cores', type: 'number', min: 1, max: 12, value: 8 },
            { name: 'batch', label: 'Batch in the model', type: 'boolean', value: true },
          ],
        },
      ],
      'Before I run the model'
    ),
  },
  server: {
    state: 'waiting',
    request: {
      actionType: 'elicitation',
      id: 'pull',
      message: 'Open a pull request?',
      server: 'github',
      requested_schema: {
        type: 'object',
        properties: {
          title: { type: 'string', title: 'Title' },
          base: { type: 'string', title: 'Into', enum: ['main', 'next'], default: 'main' },
          draft: { type: 'boolean', title: 'As a draft', default: true },
        },
        required: ['title'],
      },
    },
  },
  figure: { text: `Ten genes change most.\n\n${volcano(240)}\n\nHMOX2 leads them.` },
};

// --- the page ---------------------------------------------------------------------------------

const ENTRY = `
  import { createRoot } from 'react-dom/client';
  import { A2UIAnswer } from './a2ui/Answer';
  import { AskPaneContext, AskStateContext, createAskPane } from './a2ui/askPane';
  import ElicitationRequest from './components/ElicitationRequest';
  import MarkdownContent from './components/MarkdownContent';
  import { ThemeProvider } from './contexts/ThemeContext';
  window.sent = [];
  const tell = (kind) => async (...args) => { window.sent.push([kind, ...args]); return kind === 'answer' ? 'taken' : true; };
  const prompt = (words, event, mode) => { window.sent.push([mode ?? 'ask', words]); return true; };
  const pane = createAskPane(() => ({ prompt, answerWaiting: tell('answer'), steer: tell('steer'), draft: () => true }));
  pane.seat.current = { isFree: () => false, isEmpty: () => true, focus() {} };
  const root = createRoot(document.getElementById('root'));
  let turn = 0;
  window.show = ({ text, request, state = 'open' }) =>
    root.render(
      <ThemeProvider key={++turn}>
        <AskPaneContext.Provider value={pane}>
          <AskStateContext.Provider value={state}>
            <main className="biorouter-message-content text-body">
              {request
                ? <><MarkdownContent variant="chat" content="I am writing the new counts now." /><ElicitationRequest request={request} onPrompt={prompt} /></>
                : <A2UIAnswer text={text} viewKey="m" onPrompt={state === 'closed' ? undefined : prompt}
                    onOpenArtifact={() => {}} renderText={(words) => <MarkdownContent variant="chat" content={words} />} />}
            </main>
          </AskStateContext.Provider>
        </AskPaneContext.Provider>
      </ThemeProvider>
    );
`;
type Stage = Window & { sent: unknown[][]; show(scene: Scene): void };

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: SRC, loader: 'tsx' },
    bundle: true,
    write: false,
    outdir: '/out',
    format: 'iife',
    jsx: 'automatic',
    define: {
      'process.env.NODE_ENV': '"production"',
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
    'No Playwright Chromium build found, so the answers that ask are not measured. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let app = { js: '', css: '' };
beforeAll(async () => {
  if (browser) app = await bundle();
  if (SHOTS) mkdirSync(SHOTS, { recursive: true });
}, 120_000);
afterAll(() => browser?.close());

type Family = 'parchment' | 'alma-mater' | 'roche-limit';
interface Look {
  family?: Family;
  mode?: 'light' | 'dark';
  width?: number;
  size?: 'small' | 'standard' | 'large';
}

/** The app's page with the gutters of a chat and nothing on it yet. */
async function stage({
  family = 'parchment',
  mode = 'light',
  width = 792,
  size = 'small',
}: Look = {}) {
  const page = await browser!.newPage({
    viewport: { width, height: 800 },
    deviceScaleFactor: SHOTS ? 2 : 1,
    colorScheme: mode,
  });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  await page.route(HOST + '**', (route) => {
    const path = new URL(route.request().url()).pathname;
    const own = resolve(SRC, '../public' + path);
    if (path === '/app.js') return route.fulfill({ body: app.js, contentType: 'text/javascript' });
    if (path === '/app.css') return route.fulfill({ body: app.css, contentType: 'text/css' });
    if (path.startsWith('/fonts/') && existsSync(own))
      return route.fulfill({
        body: readFileSync(own),
        contentType: path.endsWith('.css') ? 'text/css' : 'font/woff2',
      });
    if (path !== '/') return route.fulfill({ status: 404 });
    const stored = {
      theme: mode,
      use_system_theme: 'false',
      theme_family: family,
      'biorouter:text-size': size,
    };
    return route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html data-theme="${family}" class="${mode}"><head><meta charset="utf-8">
        <link rel="stylesheet" href="/fonts/Field.css"><link rel="stylesheet" href="/app.css">
        <style>html,body{height:auto;overflow:visible;background:var(--background-canvas)}body{margin:0}
          main{max-width:760px;margin:0 auto;padding:16px;box-sizing:content-box}
          @media (max-width:791px){main{box-sizing:border-box}}</style></head>
        <body><script>for(const [k,v] of Object.entries(${JSON.stringify(stored)}))localStorage.setItem(k,v)</script>
        <div id="root"></div><script src="/app.js"></script></body></html>`,
    });
  });
  await page.goto(HOST);
  return {
    page,
    errors,
    async show(name: string, scene = SCENES[name]) {
      await page.evaluate((it) => (window as unknown as Stage).show(it), scene);
      await page.waitForSelector('.br-a2ui');
      await page.evaluate(async () => {
        await document.fonts.ready;
        await Promise.allSettled(document.getAnimations().map((motion) => motion.finished));
      });
      if (SHOTS)
        await page.screenshot({
          path: resolve(SHOTS, `${name}_${width}_${family}_${mode}_${size}.png`),
          fullPage: true,
        });
    },
  };
}
const sent = (page: Page) => page.evaluate(() => (window as unknown as Stage).sent);

/** Words out of the column or over each other, a target too small, a block off the edge of the prose. */
const faults = (page: Page) =>
  page.evaluate(() => {
    const found: string[] = [];
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth) found.push(`the page is ${root.scrollWidth}px wide`);
    const main = document.querySelector('main')!.getBoundingClientRect();
    const prose = document.querySelector('main p')!.getBoundingClientRect();
    const name = (node: Element) =>
      `${node.tagName.toLowerCase()} "${(node.getAttribute('aria-label') ?? node.textContent)!.slice(0, 30)}"`;
    const inside = 'tr, svg *, .sr-only, .sr-only *, .br-slider *, option';
    for (const node of document.querySelectorAll('.br-a2ui *')) {
      if (node.matches(inside) || !node.checkVisibility({ visibilityProperty: true })) continue;
      const box = node.getBoundingClientRect();
      if (!box.width || node.closest('.br-ask-table-scroll table')) continue;
      // A key, a row of buttons and a slider start 8px out, so what is seen of them is on the edge.
      if (box.left < main.left + 7 || box.right > main.right - 7)
        found.push(`${name(node)} leaves the column`);
      const small = node.matches('button:not(.br-segmented-item), textarea') && box.height < 27.5;
      if (small) found.push(`${name(node)} is ${box.height}px high`);
    }
    const asks = document.querySelector('.br-ask');
    if (asks) {
      const box = asks.getBoundingClientRect();
      if (Math.abs(box.left - prose.left) > 1) found.push(`a question starts at ${box.left}px`);
      const gap = box.top - prose.bottom;
      if (gap < 24 || gap > 40) found.push(`a question stands ${gap}px under the words`);
    }
    return found;
  });

describe.skipIf(!browser)('an answer that asks', () => {
  const looks: Look[] = [
    ...(['parchment', 'alma-mater', 'roche-limit'] as const).flatMap((family) =>
      (['light', 'dark'] as const).map((mode) => ({ family, mode }))
    ),
    { width: 360 },
    { width: 320 },
    { width: 360, mode: 'dark', size: 'large' },
    { width: 320, size: 'large' },
    { size: 'large' },
  ];
  it.each(looks)(
    'stands with the words around it: %o',
    async (look) => {
      const { page, errors, show } = await stage(look);
      const found: Record<string, string[]> = {};
      for (const name of Object.keys(SCENES)) {
        await show(name);
        const wrong = await faults(page);
        if (wrong.length) found[name] = wrong;
      }
      await page.close();
      expect(found).toEqual({});
      expect(errors).toEqual([]);
    },
    120_000
  );

  it('draws a stored question, an old form and a waiting one as the same part', async () => {
    const { page, show } = await stage();
    for (const name of ['question', 'older', 'waiting', 'server']) {
      await show(name);
      expect(await page.locator('.br-ask').count(), name).toBe(1);
      expect(await page.getByRole('button', { name: 'Send' }).count(), name).toBe(1);
      if (name === 'older') {
        const send = page.getByRole('button', { name: 'Send' });
        expect(await send.isDisabled()).toBe(true);
        await page.getByRole('button', { name: 'Confirm suggested values' }).click();
        expect(await send.isEnabled()).toBe(true);
      }
    }
    // Two short answers are buttons, in a stored decision too.
    await show('decision');
    expect(await page.locator('.br-ask').count()).toBe(1);
    expect(await page.getByRole('button', { name: 'Short and direct' }).isVisible()).toBe(true);
    await page.close();
  });
});

describe.skipIf(!browser)('a threshold under a figure', () => {
  const plot = (page: Page) =>
    page.evaluate(() => ({
      key: [...document.querySelectorAll('.br-figure__key button')].map((b) => b.textContent),
      genes: [...document.querySelectorAll('.br-figure text[data-m]')].map((t) => t.textContent),
      ticks: [...document.querySelectorAll('.br-figure [data-tick]')].map((t) =>
        [t.textContent, t.getAttribute('x'), t.getAttribute('y')].join()
      ),
      rules: [...document.querySelectorAll('.br-figure line[stroke-dasharray]')].map((l) =>
        Number(l.getAttribute('x1'))
      ),
      height: document.querySelector('.br-a2ui')!.getBoundingClientRect().height,
    }));
  /** Drags the first control's thumb this share of its track, in small steps, and times each frame. */
  async function drag(page: Page, share: number) {
    const slider = page.getByRole('group', { name: 'Figure controls' }).getByRole('slider');
    const thumb = (await slider.boundingBox())!;
    const track = (await page.locator('.br-ask-controls .br-slider').boundingBox())!;
    const y = thumb.y + thumb.height / 2;
    await page.mouse.move(thumb.x + thumb.width / 2, y);
    await page.mouse.down();
    await page.evaluate(() => {
      const frames: number[] = [];
      let last = performance.now();
      const tick = () => {
        const now = performance.now();
        frames.push(now - last);
        last = now;
        (window as unknown as { on: number }).on = requestAnimationFrame(tick);
      };
      (window as unknown as { frames: number[] }).frames = frames;
      tick();
    });
    const from = thumb.x + thumb.width / 2;
    for (let i = 1; i <= 24; i++) await page.mouse.move(from + (track.width * share * i) / 24, y);
    await page.mouse.up();
    await page.waitForTimeout(250);
    return page.evaluate(() => {
      const { on, frames } = window as unknown as { on: number; frames: number[] };
      cancelAnimationFrame(on);
      return frames.slice(1).sort((a, b) => a - b);
    });
  }

  it.each([792, 360])(
    'moves the line, the counts and the names as it is dragged, and sends nothing (%i px)',
    async (width) => {
      const { page, errors, show } = await stage({ width });
      await show('figure');
      const before = await plot(page);
      expect(before.key[0]).toMatch(/^Up, \d+$/);
      expect(before.genes.length).toBeGreaterThan(3);
      await drag(page, 0.35);
      const after = await plot(page);
      if (SHOTS)
        await page.screenshot({ path: resolve(SHOTS, `moved_${width}.png`), fullPage: true });
      expect(after.key).toHaveLength(before.key.length);
      expect(after.key).not.toEqual(before.key);
      expect(after.genes.length).toBeLessThan(before.genes.length);
      expect(after.rules).not.toEqual(before.rules);
      // The eye compares two states of one picture: its axes stand, and so does the page around it.
      expect(after.ticks).toEqual(before.ticks);
      expect(after.height).toBe(before.height);
      expect(await sent(page)).toEqual([]);
      expect(errors).toEqual([]);

      await page.getByRole('button', { name: 'Use these values' }).click();
      const [[mode, words]] = await sent(page);
      expect(mode).toBe('submit');
      expect(words).toMatch(
        /^Use these values in “Placenta at 4,300 m against sea level”\nFold change: \d(\.\d)?\nP below: 0\.05$/
      );
      await page.close();
    },
    60_000
  );

  it('follows the pointer with 5,000 points', async () => {
    const { page, show } = await stage();
    await show('many genes', { text: `Every gene.\n\n${volcano(5000)}` });
    const frames = await drag(page, 0.35);
    const middle = frames[Math.floor(frames.length / 2)];
    if (SHOTS) writeFileSync(resolve(SHOTS, 'frames.json'), JSON.stringify(frames.map(Math.round)));
    // The thumb moves with the pointer and the plot behind it, so no frame holds the hand up.
    expect(middle).toBeLessThan(60);
    await page.close();
  }, 60_000);
});
