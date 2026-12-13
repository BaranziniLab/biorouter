// @vitest-environment node
/**
 * The model rows, measured in a real layout engine (codex simplicity redesign, spec 3.13 and 5.7).
 * They were Settings' Models tab; the default model rows (now the Models page's In use
 * section), the local models and the speech models moved to the Models page unchanged (models page
 * design PR 2), and the danger zone stayed in Settings. They are measured here as the tab laid them
 * out, one section under the next, because their geometry did not move with them.
 *
 * jsdom lays nothing out and runs no CSS, so a component test can only say "this class is on this
 * node". The acceptance numbers for the rows are geometry: every Default model and Danger zone row
 * is one 40px line, a local model is two lines and 56px (a name over one facts line), the Local
 * models header stays the 24px every section header is (the 28px refresh button reaches into the
 * row padding instead of growing it), every trailing control (Change…, Reset…, Install and
 * "Installed") shares one right edge with the hover `⋯` hidden until the row is pointed at, to the
 * left of Install and without moving anything beside it.
 *
 * It also holds the two focus rules of the info dialog that only a real browser can show, because
 * jsdom has no `:focus-visible` and runs no focus trap against a closing menu: a keyboard pick of
 * View info gives focus back to the row's `⋯` on Escape (V4-03), and a right-click and mouse pick
 * opens it with focus on a body that draws no ring (V4-04).
 *
 * The real sections are bundled with esbuild (the daemon, config, toast and Ollama
 * dependencies stubbed), rendered by React in Chromium, and styled by the authored
 * `@ws WS-PRIMITIVES` blocks of `styles/main.css` plus `models.css`, with the token values read
 * from that file. Tailwind is not run, so only the utilities the measured boxes depend on are
 * written out below.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { withEveryApiExport } from '../../../test/browserApiStub';

const here = dirname(fileURLToPath(import.meta.url));
const MAIN_CSS = readFileSync(resolve(here, '../../../styles/main.css'), 'utf8');
const MODELS_CSS = readFileSync(resolve(here, 'models.css'), 'utf8');
const SPEECH_CSS = readFileSync(resolve(here, 'speechModels.css'), 'utf8');

const TOKEN_NAMES = [
  '--control-md',
  '--control-sm',
  '--radius-full',
  '--radius-element',
  '--radius-inner',
  '--dur-fast-min',
  '--dur-fast',
  '--dur-fast-max',
  '--ease-out',
  '--ease-spring',
  '--row-height',
  '--radius-md',
  '--font-mono',
];

/** The first declaration of each token in main.css, so a token change reaches this test. */
function readTokens(): string {
  const lines = TOKEN_NAMES.map((name) => {
    const match = MAIN_CSS.match(new RegExp(`\\n\\s*${name.replace(/-/g, '\\-')}:\\s*([^;]+);`));
    if (!match) throw new Error(`main.css does not declare ${name}`);
    return `  ${name}: ${match[1].trim()};`;
  });
  return `:root {\n${lines.join('\n')}\n}`;
}

/** Every `@ws WS-PRIMITIVES` block of main.css, in file order. */
function primitiveBlocks(): string {
  const out: string[] = [];
  const re =
    /\/\* @ws WS-PRIMITIVES begin: ([^*]+?) \*\/([\s\S]*?)\/\* @ws WS-PRIMITIVES end: \1 \*\//g;
  for (const match of MAIN_CSS.matchAll(re)) out.push(match[2]);
  if (out.length === 0) throw new Error('main.css has no @ws WS-PRIMITIVES block');
  return out.join('\n');
}

/** Tailwind's preflight, the roles and the few utilities the measured boxes use. */
const PREFLIGHT = `
*, *::before, *::after { box-sizing: border-box; }
body { margin: 0; font-family: Arial, sans-serif; font-size: 14px; line-height: 20px; }
button { margin: 0; padding: 0; border: 0; background: none; font: inherit; color: inherit; }
h2, h3, p { margin: 0; font-size: inherit; font-weight: inherit; }
svg { display: block; }
button svg { width: 16px; height: 16px; flex: none; }
.sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden;
  clip: rect(0, 0, 0, 0); white-space: nowrap; border-width: 0; }
.text-label { font-size: 14px; line-height: 20px; font-weight: 500; }
.text-secondary { font-size: 13px; line-height: 18px; }
.text-supporting, .text-caps { font-size: 12px; line-height: 16px; }
.tabular-nums { font-variant-numeric: tabular-nums; }
.flex { display: flex; } .inline-flex { display: inline-flex; } .items-center { align-items: center; }
.items-start { align-items: flex-start; } .justify-center { justify-content: center; }
.flex-1 { flex: 1 1 0%; } .min-w-0 { min-width: 0; } .shrink-0 { flex-shrink: 0; }
.gap-1\\.5 { gap: 6px; } .gap-2 { gap: 8px; } .whitespace-nowrap { white-space: nowrap; }
.px-3 { padding-inline: 12px; } .p-0 { padding: 0; } .mt-3 { margin-top: 12px; }
.rounded-element { border-radius: 8px; }
.h-control-sm { height: var(--control-sm); } .w-control-sm { width: var(--control-sm); }
.h-4 { height: 16px; } .h-5 { height: 20px; } .h-3 { height: 12px; } .w-40 { width: 160px; }
.w-56 { width: 224px; } .biorouter-settings-list { display: flex; flex-direction: column; }
.biorouter-settings-section-header { margin-bottom: 8px; }
.biorouter-settings-section { padding-block: 14px; }
.br-switch { flex: none; }
:root { --control-track-off: #ebebe8; --background-accent: #b85a32; --border-control: #86847f;
  --background-default: #fff; --text-on-accent: #fff; --text-muted: #666; --text-default: #111;
  --text-subtle: #777; --text-danger: #b00020; --background-muted: #f2f2f0;
  --border-focus: #555; --background-focus: #ddd; --control-sm: 28px;
  --shadow-raised: 0 1px 2px rgb(0 0 0 / 0.1); --inset-hairline: inset 0 0 0 1px #ddd;
  --overlay-hover: rgb(0 0 0 / 0.05); --border-subtle: #ccc; }
`;

/** What `import` specifiers the real components reach for that a page cannot serve. */
const STATUS = {
  sidecar: { state: 'stopped', warmed: false, build: 'b1', detail: null, model: null },
  catalog: [
    ['gemma4', 'Gemma 4 E4B', true, 'suitable', 'Fast, ~4B active parameters'],
    ['gemma4-12b', 'Gemma 4 12B', false, 'above_recommendation', 'Fast, dense 12B, quick to load'],
    ['gemma4-31b', 'Gemma 4 31B', false, 'suitable', 'Moderate, dense 31B'],
  ].map(([name, display, installed, fit, speed]) => ({
    name,
    display_name: display,
    family: 'Gemma 4',
    ollama_name: `${name}:latest`,
    official_url: 'https://ollama.com',
    hf_spec: `google/${name}:Q4_0`,
    download_size: '9.6 GB',
    description: 'A model',
    min_gpu_memory_gib: 16,
    recommended_gpu_memory_gib: 16,
    context_limit: 131072,
    active_params_b: 4,
    speed_hint: speed,
    is_default: false,
    downloaded: installed,
    download_status: installed ? 'downloaded' : 'not_downloaded',
    download_source: installed ? 'ollama' : 'none',
    fallback_downloaded: false,
    fallback_download_status: 'not_downloaded',
    model_path: null,
    suitable: fit === 'suitable',
    suitability_status: fit,
    suitability_message: 'Recommended.',
  })),
  system: {
    os: 'macos',
    total_memory_gib: 64,
    accelerator_memory_gib: 48,
    accelerator_memory_kind: 'apple_unified',
    default_context_size: 131072,
    model_cache_dir: '/models',
    model_cache_layout: 'ollama',
  },
};

/**
 * The dictation status Speech models reads (DD-66): turbo installed and in use, small.en not
 * installed, at the folder a Mac account really has. The status store, the capture module, the
 * dictation session and the model routes are stubbed, so the page makes no request and opens no
 * device.
 */
const ALLOWED = { allowed: true, reason: null };
const DICTATION_STATUS = {
  engine: {
    compiled: true,
    state: 'stopped',
    backend: 'metal',
    device: 'Apple M4 Max',
    threads: 8,
    missing_cpu_features: [],
    rss_bytes: null,
  },
  models: [
    {
      id: 'whisper-large-v3-turbo-q5_0',
      display_name: 'Whisper large-v3-turbo (q5_0)',
      installed: true,
      bytes: 574041195,
      location: 'user',
      superseded: false,
      suitability: 'recommended',
      recommended: true,
    },
    {
      id: 'whisper-small.en-q8_0',
      display_name: 'Whisper small.en (q8_0)',
      installed: false,
      bytes: 264477561,
      location: null,
      superseded: false,
      suitability: 'suitable',
      recommended: false,
    },
  ],
  active_model: 'whisper-large-v3-turbo-q5_0',
  language: 'en',
  install: ALLOWED,
  install_job: null,
  policy: {
    managed: false,
    enabled: ALLOWED,
    capture: ALLOWED,
    install: ALLOWED,
    external_engine: ALLOWED,
    dictionary: ALLOWED,
    agent_writes: ALLOWED,
    allowed_models: null,
  },
  limits: { max_seconds: 600, max_chunk_bytes: 65536, max_streams: 4 },
  queue: { streams: 0, segments: 0 },
  account: 'wgu',
  host: 'mac',
  models_dir: '/Users/wgu/.local/share/biorouter/dictation/models',
};

const STUBS: Array<{ filter: RegExp; contents: string }> = [
  {
    filter: /\/dictation\/dictationStore$/,
    contents: `
      const status = ${JSON.stringify(DICTATION_STATUS)};
      const snapshot = { load: 'loaded', status, micStatus: 'granted' };
      export const useDictationStatus = () => snapshot;
      export const getDictationStatusSnapshot = () => snapshot;
      export const refreshDictationStatus = async () => status;
      export const noteDictationInterest = () => {};
      export const readDictationViewer = () =>
        ({ noiseReduction: false, showButton: true, ackHosts: [], policyOffHint: false });
      export const writeDictationViewer = () => {};
      export const remoteOldValues = () => ({});
      export const dictationDaemonPlace = () => ({ kind: 'this-computer' });
      export const hasUsableModel = (s) =>
        !!s.active_model && s.models.some((m) => m.id === s.active_model && m.installed);
    `,
  },
  {
    filter: /\/dictation\/capture$/,
    contents: `export const startCapture = async () => { throw new Error('no microphone here'); };`,
  },
  {
    // Test speed's hold while this window dictates: nothing dictates on this page.
    filter: /\/dictation\/dictationSession$/,
    contents: `
      export const isDictationRunning = () => false;
      export const subscribeDictationRunning = () => () => {};
    `,
  },
  {
    filter: /\/dictation\/dictationApi$/,
    contents: `
      const answer = async () => ({ ok: true, status: 200, data: {} });
      export const dictationModelsApi = {
        install: answer, cancel: answer, remove: answer, select: answer, rescan: answer, bench: answer,
      };
    `,
  },
  {
    filter: /\/ConfigContext$/,
    contents: `
      // The provider list the app already holds when a person opens Settings.
      const providersList = [{ name: 'versa_azure', metadata: { display_name: 'Versa Azure' } }];
      const api = {
        read: async () => '',
        remove: async () => {},
        getProviders: async () => providersList,
        providersList,
      };
      export const useConfig = () => api;
    `,
  },
  {
    filter: /\/ModelAndProviderContext$/,
    contents: `
      // The daemon's two config reads. A page sets __daemonDelayMs to make them slow, so a value
      // that is on screen before they answer can only have come from what the app already held.
      const answerLate = (text) => async () => {
        await new Promise((done) => setTimeout(done, window.__daemonDelayMs || 0));
        return text;
      };
      const value = {
        getCurrentModelDisplayName: answerLate('gpt-5.6-sol'),
        getCurrentProviderDisplayName: answerLate('Versa Azure'),
        currentModel: 'gpt-5.6-sol',
        currentProvider: 'versa_azure',
      };
      export const UNKNOWN_PROVIDER_MSG = 'unknown';
      export const UNKNOWN_PROVIDER_TITLE = 'unknown';
      export const useModelAndProvider = () => value;
    `,
  },
  { filter: /\/SwitchModelModal$/, contents: `export const SwitchModelModal = () => null;` },
  {
    filter: /\/api$/,
    contents: withEveryApiExport(`
      const status = ${JSON.stringify(STATUS)};
      export const llamacppStatus = async () => ({ data: status });
      export const llamacppEnsure = async () => ({ data: status });
      export const llamacppWarmup = async () => ({ data: { output: 'ok', sidecar: status.sidecar } });
      export const llamacppDelete = async () => ({ data: { deleted_fallback_cache: false, status } });
      export const getDictationHistorySettings = async () => ({ response: { ok: false, status: 404 } });
      export const changeDictationHistorySettings = async () => ({ response: { ok: false, status: 404 } });
    `),
  },
  {
    filter: /\/toasts$/,
    contents: `
      export const toastError = () => {};
      export const toastService = { error() {}, success() {} };
    `,
  },
  {
    filter: /\/ollamaDetection$/,
    contents: `
      export const checkOllamaStatus = async () => ({ isRunning: false });
      export const deleteOllamaModel = async () => false;
      export const getOllamaSetup = async () => ({ host: 'http://127.0.0.1:11434', reachable: false });
      export const ollamaTagsForModelFile = async () => [];
      export const pullOllamaModel = async () => ({ ok: false, error: 'stub' });
    `,
  },
];

const stubPlugin: Plugin = {
  name: 'stubs',
  setup(b) {
    for (const { filter, contents } of STUBS) {
      b.onResolve({ filter }, (args) =>
        // Only the specifiers the components under test import; the stub files do not exist.
        args.importer.includes('/settings/') ||
        args.importer.includes('/privacy/') ||
        args.importer.includes('/components/models/')
          ? { path: args.path, namespace: 'stub', pluginData: contents }
          : undefined
      );
    }
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({
      contents: args.pluginData as string,
      loader: 'js',
    }));
    // The stylesheets are added to the page by hand.
    b.onLoad({ filter: /\.css$/ }, () => ({ contents: '', loader: 'js' }));
  },
};

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import InUseSection from '../../models/InUseSection';
import LocalModelInventory from './LocalModelInventory';
import SpeechModelSection from './SpeechModelSection';
import ResetProviderSection from '../reset_provider/ResetProviderSection';
import { SettingSection } from '../../ui/setting-row';

// The desktop bridge the Speech models folder row asks for its Show in Finder.
(window as unknown as { electron: object }).electron = {
  platform: 'darwin',
  dictationShowModelsFolder: async () => true,
};

createRoot(document.getElementById('root')!).render(
  <div style={{ width: 712, padding: 16 }}>
    <section id="models">
      <InUseSection setView={() => {}} />
      <LocalModelInventory />
      <SpeechModelSection />
      <SettingSection id="settings-models-danger-zone" title="Danger zone">
        <ResetProviderSection setView={() => {}} />
      </SettingSection>
    </section>
  </div>
);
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

const EPSILON = 0.5;
const near = (actual: number, expected: number, what: string) =>
  expect(Math.abs(actual - expected), `${what}: ${actual} vs ${expected}`).toBeLessThanOrEqual(
    EPSILON
  );

describe('the model rows in a real layout engine (spec 3.13, 5.7)', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found (Playwright’s or Google Chrome): skipping the row geometry.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      plugins: [stubPlugin],
      define: { 'process.env.NODE_ENV': '"production"' },
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
    css = PREFLIGHT + readTokens() + primitiveBlocks() + MODELS_CSS + SPEECH_CSS;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 800, height: 1000 } });
    await tab.setContent(
      `<!doctype html><html><head><style>${css}</style></head><body><div id="root"></div></body></html>`
    );
    await tab.addScriptTag({ content: script });
    // The inventory loads asynchronously: wait for a model row and the model's value.
    await tab.waitForSelector('[data-testid^="local-model-"]');
    await tab.waitForSelector('.br-setting-row-value');
    await tab.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
    );
    return tab;
  }

  const rowsOf = (tab: Page, section: string) =>
    tab.evaluate((id) => {
      return [...document.querySelectorAll(`#${id} .biorouter-settings-row`)].map((row) => ({
        label: row.querySelector('.br-setting-row-label')?.textContent?.trim() ?? '',
        height: row.getBoundingClientRect().height,
      }));
    }, section);

  it('draws the New chats row’s value in the first commit and every frame after it, never a skeleton bar (V4-R7-1)', async (ctx) => {
    if (!browser) return ctx.skip();
    // A tab switch mounts the section at once, and the daemon's two config reads land 100 to
    // 250 ms later. Here they land 600 ms later, so everything before that is the app's own.
    const tab = await browser.newPage({ viewport: { width: 800, height: 1000 } });
    type Sample = { at: number; hasRow: boolean; text: string | null; pulse: boolean };
    type Probe = { commits: Sample[]; frames: Sample[] };
    try {
      await tab.setContent(
        `<!doctype html><html><head><style>${css}</style></head><body><div id="root"></div></body></html>`
      );
      // Installed before the section mounts. Two views of the same row: `commits` samples the DOM
      // at the end of every task that changed it (a MutationObserver callback), so no state React
      // committed is skipped, and `frames` samples it in every animation frame, the state about to
      // be painted. A skeleton that a quick re-render replaced before the next frame would hide
      // from `frames` on a fast machine and show on a loaded one, so `commits` is the stricter
      // view and `frames` is the one a person sees.
      await tab.addScriptTag({
        content: `
          window.__daemonDelayMs = 600;
          const probe = { commits: [], frames: [] };
          window.__probe = probe;
          const sample = () => {
            const row = document.querySelector('#settings-default-model .br-setting-row-value');
            return {
              at: performance.now(),
              hasRow: Boolean(row),
              text: row ? row.textContent : null,
              pulse: Boolean(document.querySelector('#settings-default-model .animate-pulse')),
            };
          };
          new MutationObserver(() => probe.commits.push(sample())).observe(document.body, {
            subtree: true, childList: true, characterData: true, attributes: true,
          });
          const tick = () => {
            probe.frames.push(sample());
            if (probe.frames.length < 400) requestAnimationFrame(tick);
          };
          requestAnimationFrame(tick);
        `,
      });
      await tab.addScriptTag({ content: script });
      // Long enough for the daemon's answers (600 ms) to land and the row to settle after them.
      await tab.waitForFunction(() => {
        const { frames } = (window as unknown as { __probe: Probe }).__probe;
        const first = frames.find((frame) => frame.hasRow);
        return Boolean(first) && frames[frames.length - 1].at - first!.at > 900;
      });
      const probe = await tab.evaluate(() => (window as unknown as { __probe: Probe }).__probe);
      const WORDS = 'GPT-5.6 Sol · Versa Azure';

      // The first commit that has the New chats row already holds the words and no skeleton.
      const commits = probe.commits.slice(probe.commits.findIndex((sample) => sample.hasRow));
      expect(commits.length).toBeGreaterThan(0);
      expect(commits[0].pulse, 'a skeleton in the first commit').toBe(false);
      expect(commits[0].text).toBe(WORDS);
      // Neither does any later commit, including the ones either side of the daemon answering.
      for (const sample of commits) {
        expect(sample.pulse).toBe(false);
        expect(sample.text).toBe(WORDS);
      }

      // And so does every frame painted from the first one with the row.
      const frames = probe.frames.slice(probe.frames.findIndex((sample) => sample.hasRow));
      expect(frames.length).toBeGreaterThan(20);
      for (const sample of frames) {
        expect(sample.pulse).toBe(false);
        expect(sample.text).toBe(WORDS);
      }
    } finally {
      await tab.close();
    }
  });

  it('draws the New chats, Default worker model, Crew tasks and Reset rows as one 40px line each', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const model = await rowsOf(tab, 'settings-default-model');
      // The default worker model (subagents) and Crew tasks (Crew design OW-11) sit under the
      // model new chats start on, which each follows until a model of its own is chosen.
      // No Providers row: the Models page's Chat models section is the provider catalog itself.
      expect(model.map((row) => row.label)).toEqual([
        'New chats',
        'Default worker model',
        'Crew tasks',
      ]);
      for (const row of model) near(row.height, 40, `${row.label} row`);
      const danger = await rowsOf(tab, 'settings-models-danger-zone');
      expect(danger.map((row) => row.label)).toEqual(['Reset provider and model']);
      near(danger[0].height, 40, 'Reset row');
    } finally {
      await tab.close();
    }
  });

  it('draws a local model as a name over one facts line, 56px, and nothing taller', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const m = await tab.evaluate(() =>
        [...document.querySelectorAll('[data-testid^="local-model-"]')].map((row) => {
          const rect = (el: Element | null) => el!.getBoundingClientRect();
          const name = row.querySelector('.br-setting-row-label')!;
          const facts = name.closest('.br-setting-row-text')!.lastElementChild!;
          return {
            height: rect(row).height,
            nameBottom: rect(name).bottom,
            factsTop: rect(facts).top,
            factsHeight: rect(facts).height,
          };
        })
      );
      expect(m).toHaveLength(3);
      for (const row of m) {
        near(row.height, 56, 'model row');
        // The facts line is one 16px line directly under the name's 20px line.
        near(row.factsHeight, 16, 'facts line');
        near(row.factsTop, row.nameBottom, 'facts under the name');
      }
    } finally {
      await tab.close();
    }
  });

  it('draws Speech models on the shared geometry: 56px model rows, 40px setting rows, one right edge (DD-66)', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.waitForSelector('[data-testid^="speech-model-whisper"]');
      const g = await tab.evaluate(() => {
        const rect = (el: Element | null) => el!.getBoundingClientRect().toJSON();
        const section = document.getElementById('settings-dictation')!;
        const order = [...document.querySelectorAll('#models > section')].map((s) => s.id);
        const models = [...section.querySelectorAll('[data-testid^="speech-model-whisper"]')].map(
          (row) => {
            const name = row.querySelector('.br-setting-row-label')!;
            const facts = name.closest('.br-setting-row-text')!.lastElementChild!;
            const install = row.querySelector('button[aria-label^="Install "]');
            const menu = row.querySelector('button[aria-label^="More actions"]');
            return {
              height: rect(row).height,
              nameBottom: rect(name).bottom,
              factsTop: rect(facts).top,
              factsHeight: rect(facts).height,
              install: install ? rect(install) : null,
              menu: menu ? rect(menu) : null,
              menuOpacity: menu
                ? Number(getComputedStyle(menu.closest('.br-row-actions')!).opacity)
                : null,
              meta: row.querySelector('.br-row-actions-meta')?.textContent?.trim() ?? null,
            };
          }
        );
        const settingRow = (id: string) => {
          const row = section.querySelector(`[data-testid="${id}"]`)!;
          const buttons = [...row.querySelectorAll('.br-setting-row-control button')];
          const status = row.querySelector('.br-setting-row-status');
          return {
            height: rect(row).height,
            lastButton: rect(buttons[buttons.length - 1]),
            statusHeight: status ? rect(status).height : 0,
          };
        };
        const change = rect(
          document.querySelector('#settings-default-model button[aria-label="Switch models"]')
        );
        return {
          order,
          privacy: section.querySelector('[data-testid="speech-privacy-line"]')?.textContent,
          models,
          folder: settingRow('speech-model-folder'),
          language: settingRow('speech-language'),
          microphone: settingRow('speech-microphone'),
          speed: settingRow('speech-speed'),
          change,
        };
      });
      expect(g.order).toEqual([
        'settings-default-model',
        'settings-local-models',
        'settings-dictation',
        'settings-models-danger-zone',
      ]);
      expect(g.privacy).toBe(
        'Speech is transcribed by Biorouter on this computer. Audio is not saved.'
      );
      expect(g.models).toHaveLength(2);
      for (const row of g.models) {
        // A name over one facts line, as a local model is.
        near(row.height, 56, 'speech model row');
        near(row.factsHeight, 16, 'speech facts line');
        near(row.factsTop, row.nameBottom, 'facts under the name');
      }
      const [turbo, small] = g.models;
      // The model in use says so at rest; its ⋯ is hidden until the row is pointed at.
      expect(turbo.meta).toBe('In use');
      expect(turbo.menuOpacity).toBe(0);
      near(turbo.menu!.right, g.change.right, 'the ⋯ against Change…');
      // Install ends on the shared right edge.
      near(small.install!.right, g.change.right, 'Install against Change…');
      // One-line rows are 40px; the folder row is that plus its second line, the path.
      for (const [what, row] of [
        ['Language', g.language],
        ['Microphone', g.microphone],
        ['Speed', g.speed],
      ] as const) {
        near(row.height, 40, `${what} row`);
        near(row.lastButton.right, g.change.right, `${what} control against Change…`);
      }
      expect(g.folder.statusHeight).toBeGreaterThanOrEqual(16);
      near(g.folder.height, 40 + g.folder.statusHeight, 'Model folder row');
      near(g.folder.lastButton.right, g.change.right, 'Rescan against Change…');
    } finally {
      await tab.close();
    }
  });

  it('keeps the Local models header at 24px with the count and refresh at its end', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const h = await tab.evaluate(() => {
        const section = document.getElementById('settings-local-models')!;
        const rect = (el: Element | null) => el!.getBoundingClientRect();
        const header = section.querySelector('.br-setting-section-header')!;
        const rowRight = rect(section.querySelector('.biorouter-settings-row')).right;
        return {
          header: rect(header).height,
          refresh: rect(header.querySelector('.br-local-models-refresh')),
          count: rect(header.querySelector('.tabular-nums')),
          headerRight: rect(header).right,
          rowRight,
        };
      });
      // The 28px refresh button reaches into the row padding rather than growing the header.
      near(h.header, 24, 'Local models header');
      near(h.refresh.width, 28, 'refresh button');
      expect(h.count.right).toBeLessThanOrEqual(h.refresh.left + EPSILON);
      // It ends 12px in from the list, with every row's own content.
      near(h.refresh.right, h.rowRight - 12, 'refresh against the row content edge');
    } finally {
      await tab.close();
    }
  });

  /** What holds focus, and whether the browser would draw a keyboard ring on it. */
  const focusOf = (tab: Page) =>
    tab.evaluate(() => {
      const el = document.activeElement;
      return {
        tag: el?.tagName ?? null,
        label: el?.getAttribute('aria-label') ?? el?.textContent?.trim().slice(0, 40) ?? null,
        focusVisible: el ? el.matches(':focus-visible') : false,
        // The browser's own ring is `outline: auto`; the app's (D-15) is not loaded in this page,
        // so what is asserted is that nothing draws one.
        outlineStyle: el ? getComputedStyle(el).outlineStyle : null,
        insideDialog: Boolean(el?.closest('[role="dialog"]')),
        isInfoBody: Boolean(el?.classList.contains('br-local-info-body')),
      };
    });

  /**
   * Focus moves a tick after the DOM does: Radix mounts the dialog and moves focus inside it from
   * an effect, and on close its FocusScope restores focus in a `setTimeout(0)` once the dialog has
   * unmounted. Playwright's `waitFor` sees the node arrive or leave and returns at once, so a
   * `document.activeElement` read straight after it can land before the move and see the page's
   * fallback element (measured under load: the page's own first block, "Default model"). So focus
   * is waited FOR, never sampled once.
   *
   * `focusReaches` waits (up to FOCUS_WAIT_MS) until the focused element carries `label`, and
   * `focusIsOnInfoBody` until the dialog's body holds it. Neither throws on a timeout and neither
   * asserts: the caller's own `expect` still reads `focusOf` afterwards, so a focus that never
   * arrives fails there with the element that really held it, not with a bare timeout.
   */
  const FOCUS_WAIT_MS = 10_000;
  const focusReaches = (tab: Page, label: string) =>
    tab
      .waitForFunction(
        (want) => document.activeElement?.getAttribute('aria-label') === want,
        label,
        {
          timeout: FOCUS_WAIT_MS,
        }
      )
      .catch(() => undefined);
  const focusIsOnInfoBody = (tab: Page) =>
    tab
      .waitForFunction(
        () => document.activeElement?.classList.contains('br-local-info-body'),
        null,
        {
          timeout: FOCUS_WAIT_MS,
        }
      )
      .catch(() => undefined);
  /**
   * For the case where focus must END on `<body>`, which no condition can wait for: `<body>` is also
   * what it reads before the restore runs, so a single read would pass whether or not a restore
   * then moves it. This returns only after Radix's `setTimeout(0)` has fired (a timer queued two
   * frames later runs behind it), so the read that follows sees where focus really settled.
   */
  const pastFocusRestore = (tab: Page) =>
    tab.evaluate(
      () =>
        new Promise<void>((done) =>
          requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 0)))
        )
    );

  it('opens a model’s info from its ⋯ by keyboard and gives focus back to that ⋯ on Escape (V4-03)', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const more = '[data-testid="local-model-gemma4"] button[aria-label^="More actions"]';
      await tab.focus(more);
      await tab.keyboard.press('Enter');
      await tab.getByRole('menuitem', { name: 'View info' }).waitFor();
      await tab.keyboard.press('Enter');
      await tab.getByRole('dialog').waitFor();
      await tab.keyboard.press('Escape');
      await tab.getByRole('dialog').waitFor({ state: 'detached' });
      await focusReaches(tab, 'More actions for Gemma 4 E4B');
      const after = await focusOf(tab);
      // Not <body>: a keyboard user keeps their place in the list.
      expect(after.label).toBe('More actions for Gemma 4 E4B');
      expect(after.focusVisible).toBe(true);
    } finally {
      await tab.close();
    }
  });

  it('opens the info from a right-click and a mouse click without a focus ring anywhere (V4-04)', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.locator('[data-testid="local-model-gemma4"]').click({ button: 'right' });
      await tab.getByRole('menuitem', { name: 'View info' }).click();
      await tab.getByRole('dialog').waitFor();
      await focusIsOnInfoBody(tab);
      const opened = await focusOf(tab);
      // Chromium gives `:focus-visible` to every script focus after this menu path (measured:
      // the dialog box, the Close button and a bare div all match), so the control it used to land
      // on, the Official URL, wore the ring. Focus now starts on the dialog's own body, which
      // draws none.
      expect(opened.isInfoBody).toBe(true);
      expect(opened.outlineStyle).toBe('none');
      // The footer's Close (the dialog's own × shares the name and comes last).
      await tab.getByRole('button', { name: 'Close', exact: true }).first().click();
      await tab.getByRole('dialog').waitFor({ state: 'detached' });
      await pastFocusRestore(tab);
      const closed = await focusOf(tab);
      // Closed with the pointer: no control is given focus (and so none wears a ring).
      expect(closed.tag).toBe('BODY');
    } finally {
      await tab.close();
    }
  });

  it('puts every trailing control on one right edge, the hover ⋯ to the left of Install, and moves nothing on hover', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const measure = () =>
        tab.evaluate(() => {
          const rect = (el: Element | null) => el!.getBoundingClientRect().toJSON();
          const rows = [...document.querySelectorAll('[data-testid^="local-model-"]')];
          const change = document.querySelector(
            '#settings-default-model button[aria-label="Switch models"]'
          )!;
          const reset = document.querySelector(
            '#settings-models-danger-zone .br-setting-row-control button'
          )!;
          return {
            change: rect(change),
            reset: rect(reset),
            installs: rows
              .map((row) => row.querySelector('button[aria-label^="Install "]'))
              .filter(Boolean)
              .map((button) => rect(button)),
            menus: rows.map((row) => {
              const button = row.querySelector('button[aria-label^="More actions"]')!;
              const meta = row.querySelector('.br-row-actions-meta');
              return {
                box: rect(button),
                installBox: (() => {
                  const install = row.querySelector('button[aria-label^="Install "]');
                  return install ? rect(install) : null;
                })(),
                opacity: Number(getComputedStyle(button.closest('.br-row-actions')!).opacity),
                // An installed row's quiet status; the ⋯ takes its cell over on hover.
                meta: meta
                  ? { box: rect(meta), opacity: Number(getComputedStyle(meta).opacity) }
                  : null,
              };
            }),
          };
        });

      const before = await measure();
      // Two of the three models are not installed.
      expect(before.installs).toHaveLength(2);
      // V4-25: Install ends on the same right edge as Change… and Reset… (it used to stop 32px
      // short, because the hidden ⋯ held the last 32px of the row).
      for (const install of before.installs) {
        near(install.right, before.change.right, 'Install against Change…');
      }
      near(before.reset.right, before.change.right, 'Reset… against Change…');
      // The ⋯ is hidden at rest, on the Change… edge for an installed row, and to the LEFT of
      // Install for one that is not.
      for (const menu of before.menus) {
        expect(menu.opacity).toBe(0);
        if (menu.installBox) {
          expect(menu.box.right).toBeLessThanOrEqual(menu.installBox.left + EPSILON);
        } else {
          near(menu.box.right, before.change.right, 'the ⋯ against the Change… button');
        }
      }

      // Only the installed model says "Installed", on the same right edge as the ⋯ and the buttons.
      expect(before.menus[0].meta).not.toBeNull();
      expect(before.menus[1].meta).toBeNull();
      near(before.menus[0].meta!.box.right, before.change.right, 'Installed against Change…');
      expect(before.menus[0].meta!.opacity).toBe(1);

      await tab.locator('[data-testid="local-model-gemma4"]').hover();
      await tab.waitForTimeout(250);
      const installedHover = await measure();
      expect(installedHover.menus[0].meta!.opacity).toBe(0);
      expect(installedHover.menus[0].opacity).toBe(1);

      await tab.locator('[data-testid="local-model-gemma4-12b"]').hover();
      await tab.waitForTimeout(250);
      const after = await measure();
      expect(after.menus[1].opacity).toBe(1);
      expect(after.menus[0].opacity).toBe(0);
      // Revealing the ⋯ moves no box: opacity only.
      near(after.installs[0].left, before.installs[0].left, 'Install button after hover');
      near(after.installs[0].right, before.installs[0].right, 'Install button edge after hover');
      near(after.menus[1].box.left, before.menus[1].box.left, '⋯ after hover');
    } finally {
      await tab.close();
    }
  });
});
