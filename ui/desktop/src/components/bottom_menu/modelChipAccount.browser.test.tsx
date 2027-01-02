// @vitest-environment node
/**
 * The model chip of a chat on a named account ("model · Lab"), laid out by Chromium (provider
 * accounts design, "Browser"): at the narrowest composer the app ships (a 304px card in a 360px
 * pane) and at Home's narrowest (673px), a model name too long for the chip is cut with an
 * ellipsis, while the account's name after it stays whole and the chip stays on the footer line,
 * with the effort level and Multiplex after the model's name too.
 *
 * jsdom lays nothing out, so this bundles the REAL `ComposerFooter` and `ModelsBottomBar` with
 * esbuild (their component stylesheets included), compiles `styles/main.css` with Tailwind over
 * the bundle's classes, and measures. Only the modules that read the daemon are stand-ins: the
 * config and model contexts and the model switch dialog.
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

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const MAIN_CSS = readFileSync(resolve(STYLES, 'main.css'), 'utf8');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

/** A model id no family names, so its name is as long as its id. */
const MODEL = 'a-research-deployment-of-a-model-with-a-rather-long-name';
const ACCOUNT = 'claude_code@lab';
const ACCOUNT_NAME = 'Wet Lab Two';
/** The narrowest composer card (a 360px pane), and Home's at the 721px window floor. */
const WIDTHS = [304, 673] as const;

const STUBS: Record<string, string> = {
  config: `
    const providers = [
      {
        name: '${ACCOUNT}',
        account_name: '${ACCOUNT_NAME}',
        is_configured: true,
        provider_type: 'Builtin',
        metadata: { name: '${ACCOUNT}', display_name: 'Claude Code (${ACCOUNT_NAME})', tier: 'public', runs_locally: false },
        affiliation: null,
        resolved_tier: 'public',
      },
    ];
    const config = { read: async () => '', getProviders: async () => providers, providersList: providers };
    export function useConfig() { return config; }
    export function usePrivacyTiersEnabled() { return true; }
    export function usePrivacyTiersRecord() { return null; }
  `,
  model: `
    const value = {
      currentModel: '${MODEL}',
      currentProvider: '${ACCOUNT}',
      getCurrentModelAndProviderForDisplay: async () => ({ model: '${MODEL}', provider: 'Claude Code (${ACCOUNT_NAME})' }),
      getCurrentModelDisplayName: async () => '${MODEL}',
      getCurrentProviderDisplayName: async () => 'Claude Code (${ACCOUNT_NAME})',
    };
    export function useModelAndProvider() { return value; }
  `,
  dialogs: `
    export function SwitchModelModal() { return null; }
  `,
};

const stubDaemon: Plugin = {
  name: 'stub-daemon-modules',
  setup(builder) {
    const route: Array<[RegExp, keyof typeof STUBS]> = [
      [/(^|\/)ConfigContext$/, 'config'],
      [/(^|\/)ModelAndProviderContext$/, 'model'],
      [/^\.\.\/subcomponents\/SwitchModelModal$/, 'dialogs'],
    ];
    builder.onResolve({ filter: /.*/ }, (args) => {
      const hit = route.find(([filter]) => filter.test(args.path));
      return hit ? { path: hit[1], namespace: 'daemon-stub' } : undefined;
    });
    builder.onLoad({ filter: /.*/, namespace: 'daemon-stub' }, ({ path }) => ({
      contents: STUBS[path],
      loader: 'tsx',
      resolveDir: here,
    }));
  },
};

/** Home's footer line: the working folder on the left, the model chip on the right. */
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../ui/Tooltip';
import { ComposerFooter } from './ComposerFooter';
import ModelsBottomBar from '../settings/models/bottom_bar/ModelsBottomBar';
import { setReasoningEffort } from '../../store/reasoningEffort';
import '../composer/composer.css';

const words = (window as unknown as { __words: boolean }).__words;
if (words) setReasoningEffort('draft:chip-account', 'deep');
const skillCatalog = {
  contexts: [{ context: { id: 'multiplex' }, entry: { name: 'multiplex', enabled: words } }],
} as never;
const width = (window as unknown as { __width: number }).__width;

function App() {
  return (
    <AppTooltipProvider>
      <div data-testid="composer" style={{ position: 'fixed', left: 24, bottom: 64, width }}>
        <ComposerFooter
          sessionId={null}
          workingDir="/Users/someone/Desktop/a-research-project-folder"
          workingDirLocked={false}
          onWorkingDirChange={() => {}}
          className="br-composer-footer"
          model={
            <div className="br-footline__model">
              <ModelsBottomBar
                sessionId={null}
                setView={() => {}}
                reasoningScope="draft:chip-account"
                skillCatalog={skillCatalog}
                hideAlertPopover
              />
            </div>
          }
        />
      </div>
    </AppTooltipProvider>
  );
}

createRoot(document.getElementById('root')!).render(<App />);
`;

async function bundle(): Promise<{ script: string; css: string }> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    // Only names the outputs (nothing is written): the component stylesheets come back as CSS.
    outdir: resolve(here, '.model-chip-account-bundle'),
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
  if (!components.includes('.br-picker-chip__account') || !components.includes('.br-footline')) {
    throw new Error(
      'the bundle carried no pickers.css or composer.css: the chip would be unstyled'
    );
  }
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(MAIN_CSS, { base: STYLES, onDependency() {} });
  const tailwind = compiler.build(
    new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
  );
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

const CHIP = '[data-testid="model-chip"]';
const CHIP_ACCOUNT = '[data-testid="model-chip-account"]';

describe('the model chip of a chat on a named account', () => {
  let browser: Browser | null = null;
  let page = { script: '', css: '' };

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the model chip account cases.');
      return;
    }
    page = await bundle();
  }, 240_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function load(width: number, words: boolean): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 1000, height: 600 } });
    await tab.emulateMedia({ reducedMotion: 'reduce' });
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(error.message));
    await tab.setContent(
      `<!doctype html><html style="--app-font-scale: 1">` +
        `<head><style>${page.css}</style></head>` +
        `<body style="margin:0;background:var(--background-default)"><div id="root"></div>` +
        `<script>window.__width = ${width}; window.__words = ${words};</script>` +
        `<script>${page.script}</script></body></html>`
    );
    await tab.waitForSelector(CHIP_ACCOUNT);
    expect(errors, 'the page renders without an error').toEqual([]);
    return tab;
  }

  const cases = WIDTHS.flatMap((width) => [false, true].map((words) => ({ width, words })));
  for (const { width, words } of cases) {
    it(`cuts the model's name before the account's at a ${width}px composer${words ? ', Deep and Multiplex on' : ''}`, async () => {
      if (!browser) return;
      const tab = await load(width, words);
      try {
        const reading = await tab.evaluate(
          ({ chip, account }) => {
            const rect = (node: Element) => {
              const r = node.getBoundingClientRect();
              return { left: r.left, right: r.right, width: r.width, height: r.height };
            };
            const chipNode = document.querySelector(chip)!;
            const name = chipNode.querySelector('.br-picker-chip__name') as HTMLElement;
            const accountNode = document.querySelector(account) as HTMLElement;
            const footer = document.querySelector('[data-testid="composer-footer"]')!;
            return {
              chip: rect(chipNode),
              footer: rect(footer),
              composer: rect(document.querySelector('[data-testid="composer"]')!),
              accountText: accountNode.textContent,
              accountRect: rect(accountNode),
              accountCut: accountNode.scrollWidth > accountNode.clientWidth + 0.5,
              nameText: name.textContent ?? '',
              nameCut: name.scrollWidth > name.clientWidth + 1,
              nameEllipsis: getComputedStyle(name).textOverflow,
              label: chipNode.getAttribute('aria-label') ?? '',
            };
          },
          { chip: CHIP, account: CHIP_ACCOUNT }
        );
        expect(reading.composer.width).toBe(width);
        expect(reading.accountText).toBe(` · ${ACCOUNT_NAME}`);
        expect(reading.accountCut, 'the account keeps its whole name').toBe(false);
        expect(reading.nameText.endsWith(' · Deep · Multiplex')).toBe(words);
        expect(reading.footer.height, 'one footer line').toBeLessThan(2 * reading.chip.height);
        expect(reading.nameCut, 'the model’s name gives way first').toBe(true);
        expect(reading.nameEllipsis).toBe('ellipsis');
        expect(reading.accountRect.right, 'the account is inside the chip').toBeLessThanOrEqual(
          reading.chip.right + 0.5
        );
        expect(reading.chip.right, 'the chip stays on the footer line').toBeLessThanOrEqual(
          reading.footer.right + 0.5
        );
        expect(reading.chip.left).toBeGreaterThanOrEqual(reading.footer.left - 0.5);
        expect(reading.label, 'the spoken label names the account too').toContain(
          ` · ${ACCOUNT_NAME}`
        );
      } finally {
        await tab.close();
      }
    });
  }
});
