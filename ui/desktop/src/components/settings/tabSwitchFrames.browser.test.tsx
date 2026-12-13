// @vitest-environment node
/**
 * Settings now mounts its rows together. Reopen it in Chromium and sample the real controls
 * on every DOM commit and animation frame. With daemon and main process reads 600 ms late,
 * only the stored answer can fill the first 400 ms. A cold start must hold unknown values
 * blank and disabled. Privacy has a separate seed from the app's initial config snapshot.
 *
 * The controls under test, their shared provider, the Advanced disclosure and the Settings
 * scroller are real. Stub unrelated rows, served copy and the two processes. Mutations that
 * discard each seed make sure this sampler detects a flash even on a fast renderer.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const MAIN_CSS = readFileSync(resolve(here, '../../styles/main.css'), 'utf8');
const SETTINGS_CSS = readFileSync(resolve(here, 'settings.css'), 'utf8');

const TOKEN_NAMES = [
  '--chrome-height',
  '--control-md',
  '--control-sm',
  '--radius-full',
  '--shape-control',
  '--radius-element',
  '--radius-inner',
  '--dur-fast-min',
  '--dur-fast',
  '--dur-fast-max',
  '--dur-med-min',
  '--ease-out',
  '--ease-spring',
  '--row-height',
  '--radius-md',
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

/** Tailwind's preflight and the few utilities the sampled boxes depend on. */
const PREFLIGHT = `
*, *::before, *::after { box-sizing: border-box; }
body { margin: 0; font-family: Arial, sans-serif; font-size: 14px; line-height: 20px; }
button { margin: 0; padding: 0; border: 0; background: none; font: inherit; color: inherit; }
h1, h2, h3, p { margin: 0; font-size: inherit; font-weight: inherit; }
svg { display: block; }
button svg { width: 16px; height: 16px; flex: none; }
.sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden;
  clip: rect(0, 0, 0, 0); white-space: nowrap; border-width: 0; }
.flex { display: flex; } .flex-col { flex-direction: column; } .inline-flex { display: inline-flex; }
.flex-1 { flex: 1 1 0%; } .min-h-0 { min-height: 0; } .min-w-0 { min-width: 0; }
.items-center { align-items: center; } .justify-between { justify-content: space-between; }
.gap-2 { gap: 8px; } .relative { position: relative; } .truncate { overflow: hidden; white-space: nowrap; }
.h-control-sm { height: var(--control-sm); } .w-36 { width: 144px; } .w-20 { width: 80px; }
.px-6 { padding-inline: 24px; } .py-5 { padding-block: 20px; } .pb-8 { padding-bottom: 32px; }
.biorouter-settings-list { display: flex; flex-direction: column; }
.biorouter-settings-section { padding-block: 14px; }
.biorouter-settings-section-header { margin-bottom: 8px; }
:root { --control-track-off: #ebebe8; --background-accent: #b85a32; --border-control: #86847f;
  --background-default: #fff; --background-fill: #f4f4f2; --background-fill-strong: #eaeae6;
  --text-on-accent: #fff; --text-muted: #666; --text-default: #111;
  --text-subtle: #777; --text-danger: #b00020; --background-muted: #f2f2f0;
  --border-focus: #555; --background-focus: #ddd; --shadow-raised: 0 1px 2px rgb(0 0 0 / 0.1);
  --inset-hairline: inset 0 0 0 1px #ddd; --overlay-hover: rgb(0 0 0 / 0.05);
  --border-subtle: #ccc; --sidebar: #f7f7f5; --accent-bar: #c4452d; --control-lg: 36px; }
#viewport { width: 900px; height: 900px; display: flex; flex-direction: column; }
`;

/** What the real components import that a bare page cannot serve. */
const STUBS: Array<{ filter: RegExp; contents: string }> = [
  {
    filter: /\/ConfigContext$/,
    contents: `
      // The daemon, 600 ms late (a page sets __daemonDelayMs), answering from __config, and the
      // app's config cache (__configCache), which the app loaded when it started.
      const api = {
        read: async (key) => {
          await new Promise((done) => setTimeout(done, window.__daemonDelayMs || 0));
          return (window.__config || {})[key];
        },
        upsert: async () => {},
        get config() {
          return window.__configCache;
        },
      };
      export const useConfig = () => api;
    `,
  },
  { filter: /\/ChatSettingsSection$/, contents: `export default () => null;` },
  { filter: /\/BrowserSettingsSection$/, contents: `export default () => null;` },
  { filter: /\/FeedbackLinks$/, contents: `export default () => null;` },
  { filter: /\/BioRouterHintsSection$/, contents: `export const ProjectHintsRow = () => null;` },
  { filter: /\/useServeUpdate$/, contents: `export const useServeUpdate = () => ({ view: {} });` },
  { filter: /\/ConfigSettings$/, contents: `export default () => null;` },
  { filter: /\/UpdateSection$/, contents: `export default () => null;` },
  { filter: /\/UsageSection$/, contents: `export default () => null;` },
  { filter: /\/usage\/loadUsage$/, contents: `export const warmUsageSnapshot = () => {};` },
  { filter: /\/ResetPanel$/, contents: `export default () => null;` },
  { filter: /\/FontSizeSelector$/, contents: `export default () => null;` },
  { filter: /\/ThemeSelector$/, contents: `export default () => null;` },
  { filter: /\/ThemeFamilySelector$/, contents: `export default () => null;` },
  { filter: /\/PermissionRulesModal$/, contents: `export default () => null;` },
  {
    // The Privacy panel's served statement is not fetched here: no copy, so it renders nothing.
    filter: /\/disclosureCopy$/,
    contents: `
      export const readDisclosureAcknowledgement = async () => null;
      export const useDisclosure = () => ({ copy: null });
      export const disclosureTitle = () => '';
    `,
  },
];

/** A defect a mutated bundle puts back into one source file (relative to this one). Must match, or throw. */
type Mutation = { file: string; from: string; to: string };

/** Controls that ignore the last answer. */
const NO_SEED: Mutation = {
  file: 'lastKnown.ts',
  from: 'useState<T | undefined>(() => recall<T>(key))',
  to: 'useState<T | undefined>(undefined)',
};

/** The Privacy panel before ruling 27: its switch ignores the config cache and waits for the daemon. */
const NO_CACHE_SEED: Mutation = {
  file: 'privacy/PrivacyPanel.tsx',
  from: 'cachedSwitch === undefined ? null : privacyTiersEnabledFromConfig(cachedSwitch)',
  to: 'null',
};

function stubPlugin(mutation?: Mutation): Plugin {
  return {
    name: 'stubs',
    setup(b) {
      for (const { filter, contents } of STUBS) {
        b.onResolve({ filter }, (args) =>
          args.importer.includes('/settings/') || args.importer.includes('/privacy/')
            ? { path: args.path, namespace: 'stub', pluginData: contents }
            : undefined
        );
      }
      b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({
        contents: args.pluginData as string,
        loader: 'js',
        resolveDir: here,
      }));
      // The stylesheets are added to the page by hand.
      b.onLoad({ filter: /\.css$/ }, () => ({ contents: '', loader: 'js' }));
      if (mutation) {
        let hit = false;
        const path = resolve(here, mutation.file);
        b.onLoad({ filter: /\.tsx?$/ }, (args) => {
          if (args.path !== path) return undefined;
          const source = readFileSync(path, 'utf8');
          if (!source.includes(mutation.from)) throw new Error('the mutation matches nothing');
          hit = true;
          return {
            contents: source.replace(mutation.from, mutation.to),
            loader: path.endsWith('.tsx') ? 'tsx' : 'ts',
          };
        });
        b.onEnd(() => {
          if (!hit) throw new Error('the mutated module was never loaded');
        });
      }
    },
  };
}

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import SettingsView from './SettingsView';

function Harness() {
  const [options, setOptions] = React.useState(null);
  return (
    <div id="viewport">
      {options ? (
        <SettingsView onClose={() => setOptions(null)} setView={() => {}} viewOptions={options} />
      ) : (
        <>
          <button onClick={() => setOptions({})}>Open settings</button>
          <button onClick={() => setOptions({ section: 'maxTurns' })}>Open max turns</button>
        </>
      )}
    </div>
  );
}
createRoot(document.getElementById('root')!).render(<Harness />);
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

async function bundle(mutation?: Mutation): Promise<string> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    plugins: [stubPlugin(mutation)],
    define: { 'process.env.NODE_ENV': '"production"' },
    logLevel: 'silent',
  });
  return out.outputFiles[0].text;
}

/**
 * What the page's two kinds of answer are, set before the app mounts. The main process holds its
 * settings and answers 600 ms late with what it holds when it answers, so a write the person made
 * is what a later read returns, as it is in the app.
 */
const SETUP = `
  window.__daemonDelayMs = 600;
  window.__config = { BIOROUTER_MODE: 'approve', BIOROUTER_MAX_TURNS: 25, WORKSPACE_ANNOUNCE_ONLY: true,
    BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS: true, BIOROUTER_PRIVACY_TIERS: 'on' };
  // The app loaded GET /config when it started; a page that sets __emptyConfigCache has not yet.
  window.__configCache = window.__emptyConfigCache ? {} : { ...window.__config };
  const held = { menuBar: false, dock: true, wakelock: false, spellcheck: false };
  const late = (key) => async () => {
    await new Promise((done) => setTimeout(done, 600));
    return held[key];
  };
  const store = (key) => async (value) => { held[key] = value; return true; };
  window.electron = {
    platform: 'darwin',
    getSettings: async () => ({}),
    getMenuBarIconState: late('menuBar'),
    getDockIconState: late('dock'),
    getWakelockState: late('wakelock'),
    getSpellcheckState: late('spellcheck'),
    setMenuBarIcon: store('menuBar'), setDockIcon: store('dock'),
    setWakelock: store('wakelock'), setSpellcheck: store('spellcheck'),
    openNotificationsSettings: async () => {},
  };
  window.appConfig = { get: () => undefined };
`;

/** Samples the controls in every commit and every frame from a click on. */
const PROBE = `
  window.__probe = { commits: [], frames: [], on: false };
  const label = (el) => {
    const ids = (el.getAttribute('aria-labelledby') || '').split(' ').filter(Boolean);
    return ids.map((id) => (document.getElementById(id) || {}).textContent || '').join(' ').trim();
  };
  const select = (id) => {
    const trigger = document.querySelector('[data-testid="' + id + '"]');
    return trigger ? {
      text: trigger.textContent.trim(),
      disabled: trigger.disabled,
      busy: trigger.getAttribute('aria-busy'),
    } : null;
  };
  const sample = () => {
    return {
      mounted: Boolean(document.querySelector('.br-settings-page')),
      mode: select('approval-mode-trigger'),
      turns: select('max-turns-trigger'),
      automaticTabs: select('automatic-tabs-trigger'),
      switches: [...document.querySelectorAll('[data-slot="switch"]')].map((el) => ({
        name: label(el), pending: el.hasAttribute('data-pending'),
        hidden: getComputedStyle(el).visibility === 'hidden' || Boolean(el.closest('[inert]')),
        checked: el.getAttribute('aria-checked'),
        disabled: el.disabled,
      })),
    };
  };
  new MutationObserver(() => { if (window.__probe.on) window.__probe.commits.push(sample()); })
    .observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
  const tick = () => { if (window.__probe.on) window.__probe.frames.push(sample()); requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
`;

type Switch = {
  name: string;
  pending: boolean;
  hidden: boolean;
  checked: string | null;
  disabled: boolean;
};
type Select = { text: string; disabled: boolean; busy: string | null };
type Sample = {
  mounted: boolean;
  mode: Select | null;
  turns: Select | null;
  automaticTabs: Select | null;
  switches: Switch[];
};
type Recording = { commits: Sample[]; frames: Sample[] };

/** A switch is on screen at rest: painted, answering, and not waiting for a value. */
const atRest = (control: Switch) => !control.pending && !control.hidden && !control.disabled;

const SWITCHES: Array<[string, string]> = [
  ['Show costs', 'true'],
  ['Spellcheck', 'false'],
  ['Privacy tiers', 'true'],
  ['Show in menu bar', 'false'],
  ['Show in Dock', 'true'],
  ['Prevent sleep while running', 'false'],
  ['Use external server', 'false'],
];

describe('the first frames of Settings in a real browser (V4-R7-2)', () => {
  let browser: Browser | null = null;
  let script = '';
  let noSeedScript = '';
  let noCacheSeedScript = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found (Playwright’s or Google Chrome): skipping the Settings frames.'
      );
      return;
    }
    script = await bundle();
    noSeedScript = await bundle(NO_SEED);
    noCacheSeedScript = await bundle(NO_CACHE_SEED);
    css = PREFLIGHT + readTokens() + primitiveBlocks() + SETTINGS_CSS;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(bundleScript = script, { emptyCache = false } = {}): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 900, height: 900 } });
    await tab.setContent(
      `<!doctype html><html><head><style>${css}</style></head><body><div id="root"></div></body></html>`
    );
    if (emptyCache) await tab.addScriptTag({ content: 'window.__emptyConfigCache = true;' });
    await tab.addScriptTag({ content: SETUP });
    await tab.addScriptTag({ content: PROBE });
    await tab.addScriptTag({ content: bundleScript });
    await tab.getByRole('button', { name: 'Open settings' }).waitFor();
    return tab;
  }

  async function closeSettings(tab: Page) {
    await tab.keyboard.press('Escape');
    await tab.getByRole('button', { name: 'Open settings' }).waitFor();
  }

  async function warm(tab: Page) {
    await tab.getByRole('button', { name: 'Open settings' }).click();
    await tab.getByTestId('automatic-tabs-trigger').getByText('Never').waitFor();
    await tab.getByRole('switch', { name: 'Prevent sleep while running' }).waitFor();
    await tab.waitForFunction(() => !document.querySelector('[data-pending], [aria-busy="true"]'));
    await closeSettings(tab);
  }

  /** Open with Advanced expanded so the sampler sees even its last switch at first paint. */
  async function visit(tab: Page): Promise<Recording> {
    await tab.evaluate(() => {
      const probe = (window as unknown as { __probe: Recording & { on: boolean } }).__probe;
      probe.commits = [];
      probe.frames = [];
      probe.on = true;
    });
    await tab.getByRole('button', { name: 'Open max turns' }).click();
    await tab.waitForTimeout(400);
    const recording = await tab.evaluate(() => {
      const probe = (window as unknown as { __probe: Recording & { on: boolean } }).__probe;
      probe.on = false;
      const mounted = (samples: Sample[]) => {
        const first = samples.findIndex((sample) => sample.mounted);
        return first < 0 ? [] : samples.slice(first);
      };
      return { commits: mounted(probe.commits), frames: mounted(probe.frames) };
    });
    expect(recording.commits.length).toBeGreaterThan(0);
    expect(recording.frames.length).toBeGreaterThan(5);
    return recording;
  }

  it('paints saved values on every commit and frame of two return visits', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await warm(tab);
      for (let round = 0; round < 2; round++) {
        const { commits, frames } = await visit(tab);
        for (const sample of [...commits, ...frames]) {
          expect(sample.mode).toEqual({ text: 'Manual', disabled: false, busy: null });
          expect(sample.turns).toEqual({ text: '25', disabled: false, busy: null });
          expect(sample.automaticTabs).toEqual({ text: 'Never', disabled: false, busy: null });
          expect(sample.switches).toHaveLength(SWITCHES.length);
          for (const [name, checked] of SWITCHES) {
            const control = sample.switches.find((candidate) => candidate.name === name);
            expect(control, name).toBeDefined();
            expect(atRest(control!), `${name} held or hidden: ${JSON.stringify(control)}`).toBe(
              true
            );
            expect(control!.checked, name).toBe(checked);
          }
        }
        await closeSettings(tab);
      }
    } finally {
      await tab.close();
    }
  });

  it('keeps focus on the disclosure and collapsed controls out of reach', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.getByRole('button', { name: 'Open settings' }).click();
      const button = tab.locator('[aria-controls="settings-advanced-body"]');
      const body = tab.locator('#settings-advanced-body');
      const turns = tab.getByTestId('max-turns-trigger');
      await tab.waitForFunction(
        () => document.querySelector('[data-testid="max-turns-trigger"]')?.textContent === '25'
      );
      const checkDisclosure = async (expanded: boolean) => {
        expect(await button.getAttribute('aria-label')).toBe(
          expanded ? 'Hide advanced settings' : 'Show advanced settings'
        );
        expect(await button.getAttribute('aria-expanded')).toBe(String(expanded));
        expect(await body.getAttribute('aria-hidden')).toBe(String(!expanded));
        expect(await body.evaluate((el) => el.hasAttribute('inert'))).toBe(!expanded);
        expect(await button.evaluate((el) => el === document.activeElement)).toBe(true);
        await turns.evaluate((el) => el.focus());
        expect(await turns.evaluate((el) => el === document.activeElement)).toBe(expanded);
        await button.focus();
      };
      await button.focus();
      await checkDisclosure(false);
      await tab.keyboard.press('Enter');
      await checkDisclosure(true);
      await tab.keyboard.press('Space');
      await checkDisclosure(false);
    } finally {
      await tab.close();
    }
  });

  it('reopens with the change the person made', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      await tab.getByRole('button', { name: 'Open settings' }).click();
      const toggle = tab.getByRole('switch', { name: 'Prevent sleep while running' });
      await toggle.click();
      expect(await toggle.getAttribute('aria-checked')).toBe('true');
      await closeSettings(tab);
      const { commits, frames } = await visit(tab);
      for (const sample of [...commits, ...frames]) {
        const sleep = sample.switches.find(
          (control) => control.name === 'Prevent sleep while running'
        );
        expect(sleep && atRest(sleep)).toBe(true);
        expect(sleep!.checked).toBe('true');
      }
    } finally {
      await tab.close();
    }
  });

  it('holds unread controls on a cold start and paints Privacy from the cache', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open();
    try {
      const { commits, frames } = await visit(tab);
      for (const sample of [...commits, ...frames]) {
        for (const select of [sample.mode, sample.turns, sample.automaticTabs]) {
          expect(select).toEqual({ text: '', busy: 'true', disabled: true });
        }
        const held = sample.switches.filter((control) => control.pending);
        expect(held.map((control) => control.name).sort()).toEqual(
          ['Prevent sleep while running', 'Show in Dock', 'Show in menu bar', 'Spellcheck'].sort()
        );
        expect(held.every((control) => control.hidden && control.disabled)).toBe(true);
        const privacy = sample.switches.find((control) => control.name === 'Privacy tiers');
        expect(privacy && atRest(privacy)).toBe(true);
        expect(privacy!.checked).toBe('true');
      }
    } finally {
      await tab.close();
    }
  });

  it('the instrument: an empty config cache holds the Privacy tiers switch unpainted until the daemon answers', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(script, { emptyCache: true });
    try {
      const app = await visit(tab);
      for (const sample of [...app.commits, ...app.frames]) {
        const privacy = sample.switches.find((control) => control.name === 'Privacy tiers');
        expect(privacy, 'the Privacy tiers switch holds its place').toBeDefined();
        expect(privacy!.pending && privacy!.hidden, JSON.stringify(privacy)).toBe(true);
      }
      // The panel's own read still runs, and the switch shows what the daemon says.
      const toggle = tab.getByRole('switch', { name: 'Privacy tiers' });
      await toggle.waitFor({ timeout: 2000 });
      expect(await toggle.getAttribute('aria-checked')).toBe('true');
      expect(await toggle.getAttribute('data-pending')).toBeNull();
    } finally {
      await tab.close();
    }
  });

  it('the instrument: a Privacy panel that ignores the config cache is held on every visit', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(noCacheSeedScript);
    try {
      for (const round of ['first', 'second']) {
        const app = await visit(tab);
        const privacy = app.commits[0].switches.find((control) => control.name === 'Privacy tiers');
        expect(privacy?.pending, `${round} visit: ${JSON.stringify(privacy)}`).toBe(true);
        await closeSettings(tab);
      }
    } finally {
      await tab.close();
    }
  });

  it('the instrument: controls that ignore the last answer are held on a later visit too', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(noSeedScript);
    try {
      await warm(tab);
      const { commits } = await visit(tab);
      const first = commits[0];
      expect(first.mode!.busy).toBe('true');
      expect(first.turns!.disabled).toBe(true);
      expect(first.automaticTabs!.busy).toBe('true');
      expect(first.switches.some((control) => control.pending)).toBe(true);
    } finally {
      await tab.close();
    }
  });
});
