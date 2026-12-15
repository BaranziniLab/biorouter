// @vitest-environment node
/**
 * The Models page's own parts, laid out by Chromium (models page design PR 2, "Browser test"):
 * the Decision models rows (each with its status chip, its Check and the line naming where its
 * key goes, and from PR 6 the Clef rows: a Download row and a row whose files do not match), the
 * readout card a chip opens, and Check all's popover under a 44px page band.
 *
 * jsdom lays nothing out and runs no CSS, so this bundles the REAL `DecisionModelsSection`,
 * `CheckAllPopover` and `ModelStatusChip` with esbuild (`models.css` and the footer card's
 * stylesheet included), compiles `styles/main.css` with Tailwind over the bundle's classes, runs
 * the result through the Text size scaling the renderer's build applies
 * (`vite-plugins/fontScale.mjs`), and measures:
 *
 * - a row is the list row recipe: a transparent 1px bottom border, no resting line (fills before
 *   lines);
 * - a chip's card previews on a hover after 300ms and leaves with the pointer, and a click keeps
 *   it (hover peeks, click pins);
 * - at the narrowest window the app allows (721px, the sidebar an overlay) nothing on the page is
 *   wider than its column, a long address and its warning line included, at every Text size;
 * - every row's status chip starts on one edge and every Check ends on one, the provider rows'
 *   (`ProviderCard`) and the speech models' (`SpeechModelSection`) included, whatever the chip
 *   says and whatever actions a row has, and a hover or a focus that reveals those actions moves
 *   nothing on the row, its text included;
 * - the tab strip, the headings, the rows' text, their controls and the ghost words (Check, Set up,
 *   Install…) share one left and one right edge;
 * - a name is never cut and a description wraps to a second line before it is, because what a
 *   hover reveals takes no room at rest;
 * - Check all's popover opens below the 44px band and never over it, and on a short window it
 *   fits the room below and scrolls.
 *
 * Only `DecisionModelInstall` and the dictation status (which read the daemon) are stand-ins. Set
 * `MODELS_PAGE_SHOTS_DIR` to save a screenshot of each width and Text size there.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { fontScale } from '../../../vite-plugins/fontScale.mjs';
import { FONT_SIZE_SCALE, FONT_SIZES } from '../../hooks/useFontSize';
import { FOOTER_CARD_OPEN_DELAY_MS } from '../bottom_menu/useFooterCard';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const MAIN_CSS = readFileSync(resolve(STYLES, 'main.css'), 'utf8');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));
const SHOTS = process.env.MODELS_PAGE_SHOTS_DIR;

/** The narrowest window the app allows (`WINDOW_MIN_WIDTH`), where the sidebar is an overlay. */
const WINDOW_FLOOR = 721;
/** The page band (`--chrome-height`). */
const BAND = 44;

const stubDaemon: Plugin = {
  name: 'stub-daemon-modules',
  setup(builder) {
    builder.onResolve({ filter: /(^|\/)DecisionModelInstall$/ }, () => ({
      path: 'install',
      namespace: 'daemon-stub',
    }));
    builder.onLoad({ filter: /.*/, namespace: 'daemon-stub' }, () => ({
      contents: `export function DecisionModelInstall() { return <p>Install form</p>; }`,
      loader: 'tsx',
      resolveDir: here,
    }));
  },
};

/**
 * Two installed decision models, one on its default address and one behind a long proxy address
 * that is not the default, an installed Clef model whose files do not match their pins, a Clef
 * model that is not downloaded and hardly fits (its Download row), and a chat provider row that
 * is not set up; the band holds Check all. Over them, the catalog's tab strip and a provider row in
 * every state, with a `⋯` menu and without one, as the catalog draws them in its `page` mode (two
 * not set up, which have **Set up** and no slot). Under them, two installed
 * speech models, the one in use and one whose row also holds **Use**.
 */
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../ui/Tooltip';
import DecisionModelsSection from './DecisionModelsSection';
import { CheckAllPopover } from './CheckAllPopover';
import { llamaServerStore } from '../settings/models/llamaServerStore';
import { ProviderCard } from '../settings/providers/subcomponents/ProviderCard';
import { resetDictationStoreForTests } from '../dictation/dictationStore';
import SpeechModelSection from '../settings/models/SpeechModelSection';
import { Tabs, TabsList, TabsTrigger } from '../ui/tabs';
import { ModelRowSlot } from './ModelRowControls';

const allowed = { allowed: true, reason: null };
const speech = (id, display_name, bytes) => ({
  id, display_name, bytes, installed: true, location: 'user', superseded: false,
  suitability: 'suitable', recommended: false,
});
const speechStatus = {
  engine: { compiled: true, state: 'ready', backend: 'metal', device: 'Apple M4 Max', threads: 8, missing_cpu_features: [], rss_bytes: null },
  models: [
    speech('whisper-large-v3-turbo-q5_0', 'Whisper large-v3-turbo (q5_0)', 574041195),
    speech('whisper-small.en-q8_0', 'Whisper small.en (q8_0)', 264477561),
  ],
  active_model: 'whisper-large-v3-turbo-q5_0',
  language: 'en', install: allowed, install_job: null,
  policy: {
    managed: false, enabled: allowed, capture: allowed, install: allowed, external_engine: allowed,
    dictionary: allowed, agent_writes: allowed, allowed_models: null,
  },
  limits: { max_seconds: 600, max_chunk_bytes: 524288, max_streams: 4 },
  queue: { streams: 0, segments: 0 },
  account: 'ana', host: 'this-mac', models_dir: '/Users/ana/.local/share/biorouter/dictation/models',
};
resetDictationStoreForTests({ status: async () => ({ ok: true, status: 200, data: speechStatus }) });
const speechRow = (model) => ({
  id: 'speech/' + model, display_name: model, local: true, state: 'works', tier: 'private',
  target: { kind: 'speech', model },
});

const clef = {
  description: '', totalBytes: 1, downloadedBytes: 0, readsImages: true, maxImages: 4,
  window: 16384, fileWarning: null,
};
llamaServerStore.applyStatus({
  sidecar: {}, catalog: [], system: {},
  decision: {
    sidecar: { state: 'stopped', model: null, port: null, downloading: false, detail: null, build: 'b12977' },
    catalog: [
      {
        ...clef, name: 'clef-27b', displayName: 'Clef 27B', downloadSize: '20.2 GB',
        files: 'downloaded', suitabilityStatus: 'suitable', suitabilityMessage: 'Fits this computer.',
        fileWarning:
          'Clef-Q4_K_M.gguf does not match the published file, so Biorouter will not use it. Use Download again in Models › Decision models to replace it.',
      },
      {
        ...clef, name: 'clef-flash-9b', displayName: 'Clef-Flash 9B', downloadSize: '7.4 GB',
        files: 'not_downloaded', suitabilityStatus: 'below_minimum',
        suitabilityMessage: 'Needs 48 GiB beside the local chat model; this computer has 16 GiB.',
      },
    ],
  },
});

const checked = new Date(Date.now() - 5 * 60_000).toISOString();
const rows = [
  {
    id: 'decision/baseten_decision/tev1',
    display_name: 'TEV1 on Baseten',
    local: false,
    state: 'limited',
    tier: 'public',
    target: { kind: 'decision', provider: 'baseten_decision', model: 'tev1' },
    destination: { default: { kind: 'default' }, host: 'inference.baseten.co', key_names: ['BASETEN_API_KEY'] },
    last_check: {
      checked_at: checked,
      started_at: checked,
      outcome: 'warning',
      target: { kind: 'decision', provider: 'baseten_decision', model: 'tev1' },
      fix: 'Choose a decision model that answers in the expected format.',
      steps: [
        { name: 'Key', outcome: 'passed', sentence: 'The key was accepted.', elapsed_ms: 80 },
        { name: 'Verdict', outcome: 'warning', sentence: 'It answered, but slowly.', elapsed_ms: 3100 },
      ],
    },
  },
  {
    id: 'decision/baseten_decision/a-decision-model-with-a-rather-long-name-for-its-row',
    display_name: 'A decision model with a rather long name for its row, to see it wrap',
    local: false,
    state: 'needs_attention',
    tier: 'public',
    target: { kind: 'decision', provider: 'baseten_decision', model: 'long' },
    destination: {
      default: { kind: 'not_default', default_host: 'inference.baseten.co' },
      host: 'a-very-long-subdomain-of-a-research-proxy-for-a-laboratory-that-names-its-hosts-in-full.department.example-university.edu:8443',
      key_names: ['BASETEN_API_KEY'],
      note:
        'Sends your key to a-very-long-subdomain-of-a-research-proxy-for-a-laboratory-that-names-its-hosts-in-full.department.example-university.edu:8443, not inference.baseten.co.',
    },
  },
  {
    id: 'decision/llamacpp_decision/clef-27b',
    display_name: 'Clef 27B',
    local: true,
    state: 'not_checked',
    tier: 'private',
    target: { kind: 'decision', provider: 'llamacpp_decision', model: 'clef-27b' },
  },
];
const chatRow = {
  id: 'chat/groq', display_name: 'Groq', local: false, state: 'not_set_up', tier: 'public',
  target: { kind: 'chat', provider: 'groq', model: null },
};

const providerRows = [
  ['anthropic', 'Anthropic', 'works', true],
  ['openai', 'OpenAI', 'needs_attention', true],
  ['baseten', 'Baseten', 'limited', true],
  ['google', 'Google Gemini', 'checking', true],
  ['zai', 'z.ai', 'not_checked', false],
  ['venice', 'Venice.ai', 'not_set_up', false],
  ['sagemaker_tgi', 'Amazon SageMaker TGI, with a name about as long as any provider has', 'not_set_up', true],
].map(([name, display, state, menu]) => ({
  menu: menu ? [{ label: 'Add another account', onSelect: () => {} }] : undefined,
  provider: {
    name, is_configured: state !== 'not_set_up', provider_type: 'Builtin',
    metadata: { name, display_name: display, description: display === 'Anthropic' ? 'Claude models' : 'Models from ' + display + ', which hosts them for you, and a sentence more than one line of any row can hold', config_keys: [], known_models: [], default_model: '', model_doc_link: '' },
  },
  row: {
    id: 'chat/' + name, display_name: display, local: false, state, tier: 'public',
    target: { kind: 'chat', provider: name, model: null },
  },
}));

function App() {
  const [confirming, setConfirming] = React.useState(null);
  return (
    <AppTooltipProvider>
      <div
        data-testid="band"
        className="h-chrome flex items-center justify-end border-b px-6"
        style={{ position: 'sticky', top: 0, zIndex: 1, background: 'var(--background-default)' }}
      >
        <CheckAllPopover rows={[...rows, chatRow]} onCheck={() => {}} />
      </div>
      <div data-testid="column" className="px-6 pb-5">
        <Tabs defaultValue="local">
          <TabsList className="br-provider-tabs" aria-label="Provider groups">
            <TabsTrigger value="local">Local</TabsTrigger>
            <TabsTrigger value="public">Public</TabsTrigger>
          </TabsList>
        </Tabs>
        <div className="biorouter-settings-list br-provider-catalog br-rows-flat">
          {providerRows.map(({ provider, row, menu }) => (
            <ProviderCard
              key={provider.name}
              provider={provider}
              onConfigure={() => {}}
              onLaunch={() => {}}
              isOnboarding={false}
              menu={menu}
              hideConfigured
              pageSlot={
                row.state === 'not_set_up' ? undefined : <ModelRowSlot row={row} onCheck={() => {}} />
              }
            />
          ))}
        </div>
        <DecisionModelsSection
          rows={rows}
          progressFor={() => undefined}
          onCheck={(row) => setConfirming(row.destination && row.destination.note ? row.id : null)}
          confirming={confirming}
          onConfirm={() => setConfirming(null)}
          onCancelConfirm={() => setConfirming(null)}
          onInstalled={() => {}}
        />
        <SpeechModelSection
          rowSlot={(model) => <ModelRowSlot row={speechRow(model)} onCheck={() => {}} />}
        />
      </div>
    </AppTooltipProvider>
  );
}

createRoot(document.getElementById('root')).render(<App />);
`;

async function bundle(): Promise<{ script: string; css: string }> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    // Only names the outputs (nothing is written): the component stylesheets come back as CSS.
    outdir: resolve(here, '.models-page-bundle'),
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    define: {
      'process.env.NODE_ENV': '"production"',
      'import.meta.env': JSON.stringify({ MODE: 'production', DEV: false, PROD: true }),
    },
    loader: {
      '.css': 'css',
      '.svg': 'dataurl',
      '.png': 'dataurl',
      '.woff': 'empty',
      '.woff2': 'empty',
      '.ttf': 'empty',
    },
    logLevel: 'silent',
    plugins: [stubDaemon],
  });
  const script = out.outputFiles.find((f) => f.path.endsWith('.js'))!.text;
  const components = out.outputFiles.find((f) => f.path.endsWith('.css'))?.text ?? '';
  if (!components.includes('.br-provider-line') || !components.includes('.br-check-all-popover')) {
    throw new Error('the bundle carried no models.css: the page parts would be unstyled');
  }
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(MAIN_CSS, { base: STYLES, onDependency() {} });
  const tailwind = compiler.build(
    new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
  );
  // main.css first and the component sheets after, the order the renderer loads them in, through
  // the Text size scaling the renderer's own build applies.
  const sheet = await postcss([fontScale()]).process(tailwind + components, { from: undefined });
  return { script, css: sheet.css };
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

const TEV1 = 'decision/baseten_decision/tev1';
const LONG = 'decision/baseten_decision/a-decision-model-with-a-rather-long-name-for-its-row';
const SPEECH = 'speech/whisper-small.en-q8_0';
const chip = (id: string) => `[data-testid="model-chip-${id}"]`;
const card = (id: string) => `[data-testid="model-readout-${id}"]`;

describe('the Models page parts in a real layout engine', () => {
  let browser: Browser | null = null;
  let page = { script: '', css: '' };

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the Models page geometry cases.');
      return;
    }
    page = await bundle();
  }, 240_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function load(width = 1000, height = 720, scale = 1): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width, height } });
    // The open keyframes move and scale a surface; measure the layout, not the motion.
    await tab.emulateMedia({ reducedMotion: 'reduce' });
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(error.message));
    await tab.setContent(
      `<!doctype html><html style="--app-font-scale: ${scale}">` +
        `<head><style>${page.css}</style></head>` +
        `<body style="margin:0;background:var(--background-default)"><div id="root"></div>` +
        `<script>${page.script}</script></body></html>`
    );
    await tab.waitForSelector(chip(TEV1));
    await tab.waitForSelector(chip(SPEECH));
    expect(errors, 'the page renders without an error').toEqual([]);
    return tab;
  }

  it('draws each row as the list row recipe: a transparent 1px bottom border', async () => {
    if (!browser) return;
    const tab = await load();
    try {
      const rows = await tab.$$eval('.br-models-row', (nodes) =>
        nodes.map((node) => {
          const style = getComputedStyle(node);
          return {
            width: style.borderBottomWidth,
            color: style.borderBottomColor,
            top: style.borderTopWidth,
          };
        })
      );
      // The two Baseten rows, the installed Clef row and Clef-Flash's Download row.
      expect(rows).toHaveLength(4);
      for (const row of rows) {
        expect(row.width).toBe('1px');
        expect(row.color).toBe('rgba(0, 0, 0, 0)');
        expect(row.top).toBe('0px');
      }
    } finally {
      await tab.close();
    }
  });

  it('previews a chip’s card on a hover after 300ms, and keeps it on a click', async () => {
    if (!browser) return;
    const tab = await load();
    try {
      await tab.hover(chip(TEV1));
      await tab.waitForTimeout(FOOTER_CARD_OPEN_DELAY_MS / 3);
      expect(await tab.$(card(TEV1)), 'no card before the hover delay').toBeNull();
      await tab.waitForSelector(card(TEV1), { timeout: FOOTER_CARD_OPEN_DELAY_MS * 4 });
      expect(
        await tab.$$eval(`${card(TEV1)} [data-testid="model-check-step"]`, (n) => n.length)
      ).toBe(2);
      // A preview leaves with the pointer.
      await tab.mouse.move(5, 600);
      await tab.waitForSelector(card(TEV1), { state: 'detached', timeout: 2000 });

      // A click keeps it, wherever the pointer goes after.
      await tab.click(chip(TEV1));
      await tab.waitForSelector(card(TEV1));
      await tab.mouse.move(5, 600);
      await tab.waitForTimeout(FOOTER_CARD_OPEN_DELAY_MS * 2);
      expect(await tab.$(card(TEV1)), 'a clicked card stays').not.toBeNull();
    } finally {
      await tab.close();
    }
  });

  for (const size of FONT_SIZES) {
    it(`keeps every part inside its column at the ${WINDOW_FLOOR}px window floor, ${size} Text size`, async () => {
      if (!browser) return;
      const tab = await load(WINDOW_FLOOR, 900, FONT_SIZE_SCALE[size]);
      try {
        // The warning row's confirm too: it is the widest thing a row can grow.
        await tab.click(`[data-testid="model-check-${LONG}"]`);
        await tab.waitForSelector(`[data-testid="model-confirm-${LONG}"]`);
        if (SHOTS) {
          await tab.screenshot({ path: resolve(SHOTS, `models-page-${size}.png`), fullPage: true });
        }
        const reading = await tab.evaluate(() => {
          const column = document.querySelector('[data-testid="column"]')!.getBoundingClientRect();
          const inside =
            column.right -
            parseFloat(
              getComputedStyle(document.querySelector('[data-testid="column"]')!).paddingRight
            );
          const root = document.querySelector('[data-testid="column"]')!;
          const outside = Array.from(root.querySelectorAll('*'))
            .map((node) => ({ node, r: node.getBoundingClientRect() }))
            .filter(({ r }) => r.width > 0 && r.right > inside + 0.5)
            .map(
              ({ node, r }) =>
                `${node.tagName.toLowerCase()}.${(node as HTMLElement).className} ${r.right}`
            );
          // A box can hold its width while its text runs past it (a long host that does not
          // wrap): measure the text itself, each text node's own extent, skipping what is only
          // read aloud.
          const spilled: string[] = [];
          const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
          for (let text = walker.nextNode(); text; text = walker.nextNode()) {
            if (!text.textContent?.trim() || text.parentElement?.closest('.sr-only')) continue;
            const range = document.createRange();
            range.selectNodeContents(text);
            const r = range.getBoundingClientRect();
            if (r.width > 0 && r.right > inside + 0.5) {
              spilled.push(`${text.textContent.trim().slice(0, 40)} ${r.right}`);
            }
          }
          return {
            scroll: document.documentElement.scrollWidth,
            client: document.documentElement.clientWidth,
            outside,
            spilled,
          };
        });
        expect(reading.scroll, 'the page does not scroll sideways').toBeLessThanOrEqual(
          reading.client
        );
        expect(reading.outside, 'nothing reaches past the column').toEqual([]);
        expect(reading.spilled, 'no text runs past the column').toEqual([]);
      } finally {
        await tab.close();
      }
    });
  }

  for (const size of FONT_SIZES) {
    it(`lines up every chip and every Check, and a hover moves nothing, ${size} Text size`, async () => {
      if (!browser) return;
      for (const width of [WINDOW_FLOOR, 1000]) {
        const tab = await load(width, 1200, FONT_SIZE_SCALE[size]);
        try {
          const columns = () =>
            tab.evaluate(() => {
              const round = (n: number) => Math.round(n * 2) / 2;
              const rect = (node: Element) => node.getBoundingClientRect();
              return Array.from(document.querySelectorAll('.br-model-row-slot')).map((slot) => {
                const [chip, check] = Array.from(slot.children);
                return {
                  chip: round(rect(chip).left),
                  chipEnd: rect(chip).right,
                  check: check ? round(rect(check).left) : null,
                  end: check ? round(rect(check).right) : null,
                };
              });
            });
          // Everything a row shows, by where it is: a hover may change paint and nothing else.
          const places = (name: string) =>
            tab.$eval(`[data-testid="provider-card-${name}"]`, (row) =>
              [row, ...Array.from(row.querySelectorAll('p, button, .br-status-pill'))].map(
                (node) => {
                  const { x, y, width, height } = node.getBoundingClientRect();
                  return [x, y, width, height].map((n) => Math.round(n * 10) / 10).join(' ');
                }
              )
            );
          const rest = await columns();
          // Five set-up provider rows, three decision rows and two speech rows; the one being
          // checked has no Check.
          expect(rest).toHaveLength(10);
          expect(rest.filter((row) => row.check !== null)).toHaveLength(9);
          expect(new Set(rest.map((row) => row.chip)).size, 'one edge for the chips').toBe(1);
          expect(
            new Set(rest.flatMap((row) => row.end ?? [])).size,
            'one edge for the Checks'
          ).toBe(1);
          for (const row of rest) {
            if (row.check !== null) expect(row.chipEnd).toBeLessThanOrEqual(row.check);
          }

          for (const name of ['openai', 'zai', 'sagemaker_tgi']) {
            const actions = `[data-testid="provider-card-${name}"] .br-row-actions-slot`;
            await tab.mouse.move(5, 5);
            const before = await places(name);
            await tab.hover(`[data-testid="provider-description-${name}"]`);
            await tab.waitForFunction((selector) => {
              const buttons = Array.from(document.querySelectorAll(`${selector} button`));
              return (
                buttons.length > 0 &&
                buttons.every((button) => button.checkVisibility({ opacityProperty: true }))
              );
            }, actions);
            // The row's wash fades in; read the paint once it has.
            await tab.waitForTimeout(200);
            expect(await columns(), `a hover on ${name} moves no column`).toEqual(rest);
            expect(await places(name), `a hover on ${name} moves nothing on it`).toEqual(before);
            const revealed = await tab.$eval(`${actions} .br-row-actions`, (node) => {
              const box = node.getBoundingClientRect();
              const fill = getComputedStyle(node).backgroundColor;
              const row = getComputedStyle(
                node.closest('.biorouter-settings-row')!
              ).backgroundColor;
              return { right: box.right, width: box.width, fill, row };
            });
            expect(revealed.width, 'the actions are drawn').toBeGreaterThan(20);
            // They cover the text under them, on the row's own paint.
            expect(revealed.fill, 'the actions stand on the row').toBe(revealed.row);
            const end =
              name === 'sagemaker_tgi'
                ? await tab.$eval(
                    `[data-testid="provider-set-up-${name}"]`,
                    (node) => node.getBoundingClientRect().left
                  )
                : rest[0].chip;
            expect(revealed.right, 'the actions stop short of what is at rest').toBeLessThanOrEqual(
              end
            );
          }
        } finally {
          await tab.close();
        }
      }
    });
  }

  for (const size of FONT_SIZES) {
    it(`ends every word, control and line on one edge, and cuts no name, ${size} Text size`, async () => {
      if (!browser) return;
      for (const width of [WINDOW_FLOOR, 1000]) {
        const tab = await load(width, 1200, FONT_SIZE_SCALE[size]);
        try {
          const g = await tab.evaluate(() => {
            /** Where the words are, not the box that pads them. */
            const ink = (node: Element) => {
              const range = document.createRange();
              range.selectNodeContents(node);
              return range.getBoundingClientRect();
            };
            const all = (selector: string) => Array.from(document.querySelectorAll(selector));
            const buttons = (...words: string[]) =>
              all('button').filter((node) => words.includes(node.textContent!.trim()));
            const strip = document.querySelector('[role="tablist"]')!.getBoundingClientRect();
            const names = all('[data-testid^="provider-card-"] p:first-child');
            const texts = all('.br-provider-description__text') as HTMLElement[];
            const line = parseFloat(getComputedStyle(texts[0]).lineHeight);
            const note = document.querySelector('[data-testid="speech-privacy-line"]')!;
            return {
              strip: [strip.left, strip.right],
              lefts: [
                ...names,
                ...texts,
                ...all('h2'),
                ...all('.br-models-row__name'),
                ...all('[data-testid^="speech-model-whisper"] .br-setting-row-label'),
                note,
              ].map((node) => ink(node).left),
              // Filled controls end on the edge with their box: the folder, language, speed rows.
              controls: buttons('Rescan', 'Test speed', 'Edit your dictionary').map(
                (node) => node.getBoundingClientRect().right
              ),
              checks: buttons('Check').map((node) => ink(node).right),
              setUps: buttons('Set up').map((node) => ink(node).right),
              // One look for the two words of the last column: height, padding, ink and weight.
              looks: buttons('Check', 'Set up').map((node) => {
                const style = getComputedStyle(node);
                return [
                  node.getBoundingClientRect().height,
                  style.paddingInline,
                  style.color,
                  style.fontSize,
                  style.fontWeight,
                ].join(' ');
              }),
              install: buttons('Install…').map((node) => ink(node).right),
              cutNames: names
                .filter((node) => node.scrollWidth > node.clientWidth)
                .map((node) => node.textContent),
              lines: texts.map((node) => Math.round(node.clientHeight / line)),
            };
          });
          const near = (value: number, edge: number, what: string) =>
            expect(Math.abs(value - edge), `${what}: ${value} against ${edge}`).toBeLessThan(0.5);
          const [left, right] = g.strip;
          expect(g.lefts.length).toBeGreaterThan(20);
          g.lefts.forEach((value) => near(value, left, `${width}px, a left edge`));
          expect(g.controls).toHaveLength(3);
          g.controls.forEach((value) => near(value, right, `${width}px, a filled control`));
          expect(g.checks).toHaveLength(9);
          expect(g.setUps).toHaveLength(2);
          expect(new Set(g.looks).size, 'Check and Set up look alike').toBe(1);
          expect(g.install).toHaveLength(1);
          for (const value of [...g.checks, ...g.setUps, ...g.install]) {
            near(value, right, `${width}px, a ghost word's end`);
          }
          if (width >= 900) expect(g.cutNames, 'no name is cut').toEqual([]);
          // A short line stays one line; a long one takes the second, and never a third.
          expect(new Set(g.lines)).toEqual(new Set([1, 2]));
        } finally {
          await tab.close();
        }
      }
    });
  }

  it('opens Check all below the 44px band, and fits a short window by scrolling', async () => {
    if (!browser) return;
    for (const height of [720, 360]) {
      const tab = await load(WINDOW_FLOOR, height);
      try {
        const band = await tab.$eval(
          '[data-testid="band"]',
          (n) => n.getBoundingClientRect().height
        );
        expect(band).toBe(BAND);
        const trigger = await tab.$eval('[data-testid="models-check-all"]', (button) => {
          const sample = document.createElement('span');
          sample.style.cssText =
            'position:absolute;height:var(--control-sm);background:var(--br-control-ground,var(--background-fill))';
          button.appendChild(sample);
          const appearance = (element: Element) => {
            const style = getComputedStyle(element);
            return [style.height, style.backgroundColor];
          };
          const result = { button: appearance(button), neutral: appearance(sample) };
          sample.remove();
          return result;
        });
        expect(trigger.button).toEqual(trigger.neutral);
        await tab.click('[data-testid="models-check-all"]');
        await tab.waitForSelector('[data-testid="models-check-all-popover"]');
        // Radix renders the surface off screen for one frame, then places it: wait for the place.
        await tab.waitForFunction(() => {
          const node = document.querySelector('[data-testid="models-check-all-popover"]');
          return node !== null && node.getBoundingClientRect().top >= 0;
        });
        await tab.waitForTimeout(100);
        const box = await tab.$eval('[data-testid="models-check-all-popover"]', (n) => {
          const r = n.getBoundingClientRect();
          return {
            top: r.top,
            bottom: r.bottom,
            left: r.left,
            right: r.right,
            scrolls: n.scrollHeight > n.clientHeight,
          };
        });
        expect(box.top, `the popover clears the band at ${height}px`).toBeGreaterThanOrEqual(BAND);
        expect(box.bottom).toBeLessThanOrEqual(height);
        expect(box.left).toBeGreaterThanOrEqual(0);
        expect(box.right).toBeLessThanOrEqual(WINDOW_FLOOR);
        if (height === 360) expect(box.scrolls, 'a short window scrolls the list').toBe(true);
      } finally {
        await tab.close();
      }
    }
  });
});
