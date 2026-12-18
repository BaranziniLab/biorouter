// @vitest-environment node
/**
 * What an answer can ask, drawn and measured in Chromium with the app's own stylesheet.
 *
 * jsdom has no layout, so `AskBlock.test.tsx` checks what the block does and this file checks what it
 * looks like: every kind of input in the three theme families, light and dark, at the width of the
 * chat and at 360 and 320. `ASK_SHOTS_DIR=<folder>` also writes a picture of every scene.
 */
import { createRequire } from 'node:module';
import { existsSync, mkdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { SKETCHES, type Ask, type AskField, type AskState } from './types';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const require = createRequire(import.meta.url);
const HOST = 'http://ask.test/';
const SHOTS = process.env.ASK_SHOTS_DIR;

// --- what is asked ----------------------------------------------------------------------------

const form = (title: string | undefined, ...fields: AskField[]): Ask => ({
  key: title ?? fields[0].name,
  title,
  fields,
  kind: 'form',
});
const question = (label: string, rest: Partial<AskField>): Ask => ({
  key: label,
  fields: [{ name: 'q', label, type: 'choice', required: true, ...rest }],
  kind: 'question',
});

const CONTROL_GROUPS = [
  { label: 'Sea level residents' },
  { label: 'Same people before ascent', note: 'Paired, 14 of 16 have both samples' },
  { label: 'Published GTEx placenta' },
];
const FILES = [
  ['NA12878_chr20.vcf.gz', '41 MB', '2026-11-02'],
  ['NA12891_chr20.vcf.gz', '39 MB', '2026-11-02'],
  ['NA12892_chr20.vcf.gz', '40 MB', '2026-11-02'],
  ['HG002_chr20.vcf.gz', '44 MB', '2026-11-09'],
  ['HG003_chr20.vcf.gz', '43 MB', '2026-11-09'],
];
const LONG = (
  'Placental expression of the hypoxia genes at 4,300 m against sea level in paired samples, ' +
  'with the counts normalized by library size and the batch in the model. '
)
  .repeat(5)
  .slice(0, 600);

type Scene = {
  asks: Array<{ ask: Ask; state?: AskState; skipped?: boolean }>;
  /** The controls under a figure instead. */
  controls?: { fields: AskField[]; values: Record<string, unknown> };
};
const one = (ask: Ask, state: AskState = 'open'): Scene => ({ asks: [{ ask, state }] });

const SCENES: Record<string, Scene> = {
  choices: {
    asks: [
      { ask: question('Which control group?', { options: CONTROL_GROUPS }) },
      {
        ask: question('Which control group is it?', {
          options: CONTROL_GROUPS,
          value: 'Same people before ascent',
        }),
      },
      {
        ask: question('Export as what?', {
          options: ['CSV table', 'PDF figure', 'R script'],
          value: ['CSV table', 'PDF figure'],
          many: true,
        }),
      },
      { ask: question('How should it look?', { options: SKETCHES.map(sketchOption) }) },
      {
        ask: question('Which highlight color?', {
          options: ['Blue', 'Orange', 'Green'].map((label, i) => ({ label, color: i + 1 })),
          value: 'Blue',
          closed: true,
        }),
      },
      {
        ask: {
          ...question('Which tissue?', { options: ['Placenta', 'Cord blood'] }),
          key: 'two',
          fields: [
            { name: 'a', label: 'Which tissue?', type: 'choice', options: ['Placenta', 'Blood'] },
            { name: 'b', label: 'Which site?', type: 'choice', options: ['Puno', 'Lima'] },
          ],
        },
      },
    ],
  },
  fields: {
    asks: [
      {
        ask: form(
          'Every field',
          {
            name: 'direction',
            label: 'Direction',
            type: 'choice',
            options: ['Both', 'Up', 'Down'],
            value: 'Both',
            closed: true,
          },
          {
            name: 'genome',
            label: 'Genome',
            type: 'choice',
            options: ['GRCh38', 'GRCh37', 'T2T', 'mm39', 'mm10', 'rn7', 'danRer11', 'dm6', 'ce11'],
            value: 'GRCh38',
            closed: true,
          },
          {
            name: 'reads',
            label: 'Minimum reads',
            type: 'number',
            min: 0,
            max: 20,
            value: 5,
            unit: 'M',
            help: 'Samples below this are left out.',
          },
          {
            name: 'age',
            label: 'Age at sampling',
            type: 'number',
            min: 0,
            max: 90,
            value: [18, 65],
            unit: 'years',
          },
          { name: 'top', label: 'Genes to name', type: 'number', min: 0, value: 10 },
          { name: 'run', label: 'Run name', type: 'text' },
          { name: 'stress', label: 'What should it stress?', type: 'text', long: true },
          { name: 'from', label: 'Samples from', type: 'date', value: '2026-11-02' },
          { name: 'span', label: 'Window', type: 'date', value: ['2026-11-02', '2026-12-01'] },
          { name: 'sheet', label: 'Sample sheet', type: 'file', value: '~/cohort/samples.csv' },
          { name: 'other', label: 'Second sheet', type: 'file' },
          { name: 'to', label: 'Save to', type: 'file', folder: true, value: '~/Downloads/figs' },
          { name: 'keep', label: 'Keep paired samples together', type: 'boolean', value: true }
        ),
      },
    ],
  },
  form: one(
    form(
      'Hypoxia genes figure',
      {
        name: 'look',
        label: 'Look',
        type: 'choice',
        options: [
          { label: 'Bars', sketch: 'bar' },
          { label: 'Boxes', sketch: 'box' },
          { label: 'Points', sketch: 'scatter' },
        ],
        value: 'Boxes',
        closed: true,
      },
      {
        name: 'level',
        label: 'Significance level',
        type: 'choice',
        options: [0.05, 0.01, 0.001],
        value: 0.05,
        closed: true,
      },
      { name: 'width', label: 'Width', type: 'number', min: 3, max: 12, value: 7, unit: 'in' },
      { name: 'title', label: 'Title', type: 'text', more: true }
    )
  ),
  text: one(form('Summary', { name: 'text', label: 'Text', type: 'text', value: LONG })),
  waiting: one(
    question('S07 and S11 have each other’s sex markers. What should I do?', {
      options: [
        { label: 'Swap their labels', note: 'Both then match the sample sheet' },
        { label: 'Leave both out', note: 'The model keeps 14 samples' },
        { label: 'Keep them as they are' },
      ],
      value: 'Swap their labels',
    }),
    'waiting'
  ),
  soon: one(question('Export as what?', { options: ['CSV table', 'PDF'], many: true }), 'soon'),
  chips: one(
    question('Which patients should I look at next?', {
      options: ['Stage II', 'Stage III', 'All stages, side by side'],
    })
  ),
  server: one(
    {
      ...form(
        'Where should the issue go?',
        { name: 'repo', label: 'Repository', type: 'text', value: 'lab/placenta-rnaseq' },
        {
          name: 'label',
          label: 'Label',
          type: 'choice',
          options: ['bug', 'data', 'none'],
          value: 'data',
          closed: true,
        }
      ),
      server: 'GitHub',
    },
    'waiting'
  ),
  pick: one(
    form('Which files should I download?', {
      name: 'files',
      label: 'Files',
      type: 'table',
      columns: ['File', 'Size', 'Added'],
      rows: FILES,
      value: FILES.slice(0, 3).map(([name]) => name),
    })
  ),
  fix: one(
    form('Check the dates I read from the labels', {
      name: 'dates',
      label: 'Dates',
      type: 'table',
      columns: ['Sample', 'Collected', 'Site'],
      rows: [
        ['S07', '2026-03-14', 'Cerro de Pasco'],
        ['S11', '2026-03-17', 'Cerro de Pasco'],
        ['S12', '2026-04-02', 'Lima'],
      ],
      edit: ['Collected'],
    })
  ),
  many: one(
    form('Which samples should I use?', {
      name: 'samples',
      label: 'Samples',
      type: 'table',
      columns: ['Sample', 'Reads', 'Site'],
      rows: Array.from({ length: 24 }, (_, i) => [
        `S${String(i + 1).padStart(2, '0')}`,
        `${5 + ((i * 7) % 31)}.${i % 10} M`,
        i % 3 ? 'Cerro de Pasco' : 'Lima',
      ]),
      value: ['S20', 'S21'],
    })
  ),
  plan: one(
    question('Go ahead with these steps?', {
      options: [
        { label: 'Check the 12 count files', note: 'Read only, about a minute' },
        { label: 'Leave out samples under 5 million reads', note: 'Two samples: S07 and S11' },
        { label: 'Run DESeq2 with batch in the model' },
        { label: 'Draw the volcano and the top 20 genes' },
      ],
      value: [
        'Check the 12 count files',
        'Leave out samples under 5 million reads',
        'Run DESeq2 with batch in the model',
        'Draw the volcano and the top 20 genes',
      ],
      many: true,
      closed: true,
    })
  ),
  closed: {
    asks: [
      {
        state: 'closed',
        ask: question('Which patients should I look at next?', {
          options: ['Stage II', 'Stage III', 'All stages, side by side'],
        }),
      },
      {
        state: 'closed',
        skipped: true,
        ask: question('Which control group?', { options: CONTROL_GROUPS }),
      },
    ],
  },
  controls: {
    asks: [],
    controls: {
      fields: [
        { name: 'fc', label: 'Fold change', type: 'number', min: 0, max: 3, step: 0.1 },
        { name: 'p', label: 'P below', type: 'choice', options: ['0.05', '0.01', '0.001'] },
        { name: 'names', label: 'Show gene names', type: 'boolean' },
      ],
      values: { fc: 1.5, p: '0.05', names: true },
    },
  },
};

function sketchOption(sketch: (typeof SKETCHES)[number]) {
  return { label: sketch[0].toUpperCase() + sketch.slice(1), sketch };
}

// --- the page ---------------------------------------------------------------------------------

const ENTRY = `
  import { useState } from 'react';
  import { createRoot } from 'react-dom/client';
  import { AskBlock } from './a2ui/ask/AskBlock';
  import { cleanField } from './a2ui/ask/ask';
  import { ControlsRow } from './a2ui/ask/ControlsRow';
  import { ThemeProvider } from './contexts/ThemeContext';
  window.sent = [];
  function Controls({ fields, values: start }) {
    const [values, setValues] = useState(start);
    return <ControlsRow fields={fields} values={values} use={() => window.sent.push(values)}
      change={(name, value) => setValues((was) => ({ ...was, [name]: value }))} />;
  }
  // As a surface's fields are made ready before they are drawn.
  const clean = (ask) => ({ ...ask, fields: ask.fields.map(cleanField) });
  const root = createRoot(document.getElementById('root'));
  let turn = 0;
  window.show = ({ asks, controls }) =>
    root.render(
      <ThemeProvider key={++turn}>
        <main>
          {asks.map(({ ask, state = 'open', skipped }) => (
            <AskBlock key={ask.key} ask={clean(ask)} state={state} skipped={skipped}
              send={(text) => { window.sent.push(text); return true; }}
              draft={(text) => window.sent.push({ draft: text })}
              skip={async () => { window.sent.push('skip'); }} />
          ))}
          {controls && <Controls {...controls} />}
        </main>
      </ThemeProvider>
    );
`;

type Stage = Window & { sent: unknown[]; show(scene: Scene): void };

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
    external: ['*.woff2'],
    loader: { '.svg': 'dataurl', '.png': 'dataurl' },
    logLevel: 'silent',
  });
  const text = (end: string) => out.outputFiles.find((f) => f.path.endsWith(end))?.text ?? '';
  // Tailwind resolves from `src/styles`, as `vite.renderer.config.mts` runs it.
  const { compile } = await import(require.resolve('@tailwindcss/node'));
  const { Scanner } = require('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(SRC, 'styles/main.css'), 'utf8'), {
    base: resolve(SRC, 'styles'),
    onDependency() {},
  });
  const classes = new Scanner({}).scanFiles([{ content: text('.js'), extension: 'html' }]);
  return { js: text('.js'), css: compiler.build(classes) + text('.css') };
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
    'No Playwright Chromium build found, so the ask tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let app = { js: '', css: '' };
beforeAll(async () => {
  if (browser) app = await bundle();
  if (SHOTS) mkdirSync(SHOTS, { recursive: true });
}, 120_000);
afterAll(async () => {
  await browser?.close();
}, 120_000);

const FAMILIES = ['parchment', 'alma-mater', 'roche-limit'] as const;
const MODES = ['light', 'dark'] as const;
type Look = {
  family?: (typeof FAMILIES)[number];
  mode?: (typeof MODES)[number];
  width?: number;
  reduced?: boolean;
};

/** Waits until nothing on the page is moving or changing color. */
const still = (page: Page) =>
  page.evaluate(async () => {
    await Promise.allSettled(document.getAnimations().map((motion) => motion.finished));
  });

/** A page with the gutters of a chat, in the app's own colors and type. */
async function stage({ family = 'parchment', mode = 'light', width = 900, reduced }: Look = {}) {
  const page = await browser!.newPage({
    viewport: { width, height: 700 },
    deviceScaleFactor: SHOTS ? 2 : 1,
    reducedMotion: reduced ? 'reduce' : 'no-preference',
  });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  const stored = {
    theme: mode,
    use_system_theme: 'false',
    theme_family: family,
    'biorouter:text-size': 'standard',
  };
  await page.route(HOST + '**', (route) => {
    const { pathname } = new URL(route.request().url());
    const own = resolve(SRC, '../public' + pathname);
    if (pathname.startsWith('/fonts/') && existsSync(own))
      return route.fulfill({
        body: readFileSync(own),
        contentType: own.endsWith('.css') ? 'text/css' : 'font/woff2',
      });
    if (pathname === '/app.js')
      return route.fulfill({ body: app.js, contentType: 'text/javascript' });
    if (pathname === '/app.css') return route.fulfill({ body: app.css, contentType: 'text/css' });
    if (pathname !== '/') return route.fulfill({ status: 404 });
    return route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html data-theme="${family}" class="${mode}" data-font-size="standard" style="--app-font-scale:1.07">
        <head><meta charset="utf-8"><link rel="stylesheet" href="/fonts/Field.css"><link rel="stylesheet" href="/app.css">
        <style>html,body{height:auto;overflow:visible;background:var(--background-canvas)}body{margin:0}
          main{display:grid;gap:32px;padding:24px;max-width:808px;box-sizing:border-box}
          @media (max-width:560px){main{padding:16px}}</style></head>
        <body><script>for(const [k,v] of Object.entries(${JSON.stringify(stored)}))localStorage.setItem(k,v)</script>
        <div id="root"></div><script src="/app.js"></script></body></html>`,
    });
  });
  await page.goto(HOST);
  return {
    page,
    errors,
    async show(scene: Scene) {
      await page.evaluate((it) => (window as unknown as Stage).show(it), scene);
      await page.waitForSelector('main > *');
      await page.evaluate(() => document.fonts.ready);
      await still(page);
    },
  };
}

// --- what a person would see is wrong ---------------------------------------------------------

const faults = (page: Page) =>
  page.evaluate(() => {
    const found: string[] = [];
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth)
      found.push(`the page scrolls to ${root.scrollWidth}px`);
    const name = (node: Element) =>
      `${node.tagName.toLowerCase()}.${node.getAttribute('class')?.split(' ')[0] ?? ''} "${(
        node.getAttribute('aria-label') ??
        node.textContent ??
        ''
      ).slice(0, 30)}"`;
    const main = document.querySelector('main')!;
    const pad = parseFloat(getComputedStyle(main).paddingLeft);
    const { left, right } = main.getBoundingClientRect();
    const seen = [...main.querySelectorAll('*')].filter(
      (node) =>
        !node.closest('.sr-only, .br-slider, option') &&
        node.checkVisibility({ visibilityProperty: true }) &&
        node.getBoundingClientRect().width > 0
    );
    for (const node of seen) {
      const box = node.getBoundingClientRect();
      const own = node.closest('.br-ask-table-scroll table');
      if (!own && (box.left < left + pad - 1 || box.right > right - pad + 1))
        found.push(`${name(node)} leaves the column`);
    }
    // The target is the box a press lands in: a row for its mark, the whole field for its input.
    const targets =
      '.br-ask-option, .br-ask-look, .br-slider, .br-ask-value, .br-ask-table label input, ' +
      'button, textarea, input:not([type="radio"], [type="checkbox"], .br-ask-value input)';
    for (const node of seen.filter((it) => it.matches(targets))) {
      if (node.closest('.br-ask-option') && node.matches('textarea')) continue;
      // The app's own segments fill their track, which is the 28px control.
      if (node.matches('.br-segmented-item, [role="combobox"]')) continue;
      const { width, height } = node.getBoundingClientRect();
      if (width < 27.5 || height < 27.5)
        found.push(`${name(node)} is ${Math.round(width)} by ${Math.round(height)}`);
    }
    for (const box of document.querySelectorAll('textarea'))
      if (box.scrollHeight > box.clientHeight + 1)
        found.push(`${name(box)} hides ${box.scrollHeight - box.clientHeight}px of its words`);

    // Every word against the ground it stands on.
    const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
    const paint = (colors: string[]) => {
      canvas.clearRect(0, 0, 1, 1);
      for (const color of colors) {
        canvas.fillStyle = color;
        canvas.fillRect(0, 0, 1, 1);
      }
      return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3);
    };
    const light = (rgb: number[]) => {
      const [r, g, b] = rgb.map((v) => {
        const c = v / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const ratio = (ink: string, node: Element) => {
      const grounds: string[] = [];
      for (let at: Element | null = node; at; at = at.parentElement)
        grounds.unshift(getComputedStyle(at).backgroundColor);
      const [a, b] = [light(paint([...grounds, ink])), light(paint(grounds))];
      return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    };
    for (const node of seen) {
      if (node.closest('[disabled]')) continue;
      const words = [...node.childNodes].some((it) => it.nodeType === 3 && it.textContent?.trim());
      if (!words && !node.matches('input, textarea')) continue;
      const got = ratio(getComputedStyle(node).color, node);
      if (got < 4.5) found.push(`${name(node)} has contrast ${got.toFixed(2)}`);
    }
    for (const mark of document.querySelectorAll('.br-ask-mark')) {
      const got = ratio(getComputedStyle(mark).borderTopColor, mark.parentElement!);
      if (got < 3) found.push(`a mark has contrast ${got.toFixed(2)}`);
    }
    return found;
  });

describe.skipIf(!browser)('what an answer asks', () => {
  for (const family of FAMILIES)
    for (const mode of MODES)
      it(`${family}, ${mode}: every scene fits at the chat's width, at 360 and at 320`, async () => {
        const found: Record<string, string[]> = {};
        for (const width of [900, 360, 320]) {
          const { page, errors, show } = await stage({ family, mode, width });
          for (const [name, scene] of Object.entries(SCENES)) {
            await show(scene);
            const wrong = await faults(page);
            if (wrong.length) found[`${name} at ${width}`] = wrong;
            if (SHOTS && width !== 320)
              await page.screenshot({
                path: resolve(SHOTS, `${name}_${width}_${family}_${mode}.png`),
                fullPage: true,
              });
          }
          if (errors.length) found[`errors at ${width}`] = errors;
          await page.close();
        }
        expect(found).toEqual({});
      }, 120_000);

  it('shows where the keyboard is, on every control', async () => {
    const found: Record<string, string[]> = {};
    for (const [family, mode] of [
      ['parchment', 'light'],
      ['alma-mater', 'dark'],
      ['roche-limit', 'dark'],
    ] as const) {
      const { page, show } = await stage({ family, mode, width: 360, reduced: true });
      for (const name of ['choices', 'fields', 'form', 'pick', 'fix', 'chips', 'controls']) {
        await show(SCENES[name]);
        const unseen = await page.evaluate(() => {
          const drawn = (node: Element) =>
            [
              node,
              node.nextElementSibling,
              node.closest('.br-field, .br-ask-look, [class*="control"]'),
            ]
              .map((it) => {
                if (!it) return '';
                const { outlineStyle, outlineWidth, boxShadow, borderTopColor } =
                  getComputedStyle(it);
                return [outlineStyle, outlineWidth, boxShadow, borderTopColor].join(' ');
              })
              .join('|');
          const at = new Map<Element, string>();
          for (const node of document.querySelectorAll('input, textarea, button, [tabindex]'))
            at.set(node, drawn(node));
          Object.assign(window, { drawn, at });
          return [];
        });
        const steps = new Set<string>();
        for (let i = 0; i < 80; i += 1) {
          await page.keyboard.press('Tab');
          const said = await page.evaluate(async () => {
            const { drawn, at } = window as unknown as {
              drawn(node: Element): string;
              at: Map<Element, string>;
            };
            const node = document.activeElement;
            if (!node || node === document.body) return undefined;
            await Promise.allSettled(document.getAnimations().map((motion) => motion.finished));
            const name = `${node.tagName} ${node.getAttribute('aria-label') ?? node.id}`;
            return { name, seen: drawn(node) !== at.get(node) };
          });
          if (!said) break;
          steps.add(said.name);
          if (!said.seen) (unseen as string[]).push(said.name);
        }
        expect(steps.size).toBeGreaterThan(0);
        if (unseen.length) found[`${name}, ${family} ${mode}`] = unseen;
      }
      await page.close();
    }
    expect(found).toEqual({});
  }, 120_000);

  it('turns Something else into a field in place, and shows every word typed in it', async () => {
    const { page, show } = await stage({ width: 360 });
    await show({ asks: [{ ask: question('Which control group?', { options: CONTROL_GROUPS }) }] });
    const send = page.getByRole('button', { name: 'Send' });
    const before = await send.boundingBox();
    await page.getByRole('radio', { name: 'Something else' }).click();
    const box = page.getByRole('textbox', { name: 'Something else' });
    expect(await box.evaluate((node) => node === document.activeElement)).toBe(true);
    expect(Math.round((await box.boundingBox())!.height)).toBe(32);
    expect((await send.boundingBox())!.y).toBeCloseTo(before!.y, 0);
    await page.keyboard.type('The 2019 La Paz cohort, and the Puno one where it has both samples');
    expect((await box.boundingBox())!.height).toBeGreaterThan(50);
    await still(page);
    expect(await faults(page)).toEqual([]);
    await page.keyboard.press('Enter');
    expect(await page.evaluate(() => (window as unknown as Stage).sent)).toEqual([
      'The 2019 La Paz cohort, and the Puno one where it has both samples',
    ]);
    await page.close();
  });

  it('opens More options with a fade, and with none under reduced motion', async () => {
    for (const reduced of [false, true]) {
      const { page, show } = await stage({ width: 360, reduced });
      await show(SCENES.form);
      const moving = await page.evaluate(async () => {
        const button = [...document.querySelectorAll('button')].find((it) =>
          it.textContent!.includes('More options')
        )!;
        button.click();
        await new Promise((next) => requestAnimationFrame(() => requestAnimationFrame(next)));
        return document
          .getAnimations()
          .filter((motion) => motion instanceof window.CSSAnimation)
          .map((motion) => Number(motion.effect!.getComputedTiming().duration));
      });
      expect(moving).toEqual(reduced ? [] : [125]);
      await expect
        .poll(() => page.evaluate(() => document.activeElement?.tagName))
        .toBe('TEXTAREA');
      expect(await page.getByRole('button', { name: 'More options' }).count()).toBe(0);
      await page.close();
    }
  });

  it('picks rows: a press on the row, a run with Shift, the rows found, and the header', async () => {
    const { page, show } = await stage({ width: 900 });
    await show(SCENES.many);
    const row = (name: string) => page.getByRole('row', { name: new RegExp(`^${name}`) });
    await row('S02').getByText('Cerro de Pasco').click();
    await page.getByRole('button', { name: 'Send 3 rows' }).waitFor();
    await row('S05').click({ modifiers: ['Shift'] });
    await page.getByRole('button', { name: 'Send 6 rows' }).waitFor();
    expect(await page.evaluate(() => getSelection()!.toString())).toBe('');

    await page.getByRole('searchbox').fill('lima');
    await page.getByRole('checkbox', { name: 'Pick all rows found' }).click();
    const rows = await page.locator('tbody tr').count();
    expect(rows).toBe(8);
    expect(await page.locator('tbody input:checked').count()).toBe(rows);
    await page.getByRole('searchbox').fill('no such row');
    expect(await page.getByText('No row matches.').isVisible()).toBe(true);
    await page.getByRole('searchbox').fill('');

    // The names stay in sight while the rows scroll under them.
    const scroller = page.locator('.br-ask-table-scroll');
    const header = page.getByRole('columnheader', { name: 'Reads' });
    const top = (await header.boundingBox())!.y;
    await scroller.evaluate((node) => node.scrollTo(0, 300));
    expect((await header.boundingBox())!.y).toBeCloseTo(top, 0);
    await page.close();
  });

  it('scrolls a wide table inside itself, never the page', async () => {
    const { page, show } = await stage({ width: 320 });
    const columns = ['Sample', 'Collected', 'Place', 'Person', 'Protocol'];
    await show(
      one(
        form('Which rows?', {
          name: 'rows',
          label: 'Rows',
          type: 'table',
          columns,
          rows: ['S1', 'S2'].map((id) => [
            id,
            ...columns.slice(1).map((c) => `${c} of the sample`),
          ]),
        })
      )
    );
    const wide = await page.locator('.br-ask-table-scroll').evaluate((node) => ({
      inside: node.scrollWidth > node.clientWidth,
      page: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    }));
    expect(wide).toEqual({ inside: true, page: 0 });
    await page.close();
  });

  it('moves a number with the slider and the field, and the track ends on the edges of the text', async () => {
    const { page, show } = await stage({ width: 900 });
    await show(SCENES.form);
    const exact = page.getByRole('spinbutton', { name: 'Width' });
    const thumb = page.getByRole('slider', { name: 'Width' });
    await thumb.focus();
    await page.keyboard.press('End');
    expect(await exact.inputValue()).toBe('12');
    expect(await thumb.getAttribute('aria-valuetext')).toBe('12 in');
    const edges = await page.evaluate(() => {
      const box = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const [track, text] = [box('.br-slider-track'), box('.br-ask-number')];
      return [track.left - text.left, track.right - text.right].map(Math.round);
    });
    expect(edges).toEqual([0, 0]);

    await exact.fill('42');
    expect(await page.getByText('Enter 3 to 12.').isVisible()).toBe(true);
    expect(await page.getByRole('button', { name: 'Send' }).isDisabled()).toBe(true);
    await exact.blur();
    expect(await exact.inputValue()).toBe('12');
    expect(await page.getByText('Enter 3 to 12.').count()).toBe(0);
    await page.close();
  });

  it('keeps the chosen mark in system colors', async () => {
    const { page, show } = await stage();
    await page.emulateMedia({ forcedColors: 'active' });
    await show(SCENES.plan);
    const grounds = await page
      .locator('.br-ask-mark')
      .evaluateAll((marks) => marks.map((mark) => getComputedStyle(mark).backgroundColor));
    const paper = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    expect(grounds).not.toContain(paper);
    await page.close();
  });
});
