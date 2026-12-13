// @vitest-environment node
/**
 * A provider's accounts on the Models page, laid out by Chromium (provider accounts design,
 * "Browser"): Claude Code's main account and two more, one of them with a long name, at a 1048px
 * and a 1440px window with the sidebar docked.
 *
 * - every row, its name and its account line stay inside the page's column, and a name that does
 *   not fit is cut with an ellipsis, never drawn past the row;
 * - a row's `⋯` menu opens inside the window and holds the account's actions;
 * - the account's sign-in body (as the account dialog holds it) opens its terminal pane in a
 *   dialog that fits the window, and the pane is started with the account id alone.
 *
 * jsdom lays nothing out, so this bundles the REAL `ProviderCard`, `ProviderRowMenu`,
 * `AccountSignIn` and `AccountSignInTerminal` (xterm included) with esbuild, compiles
 * `styles/main.css` with Tailwind over the bundle's classes, and measures. Only the module that
 * reads the daemon (`codingAgentStatus`) is a stand-in, and `window.electron` is a recording
 * bridge that starts no process. Set `ACCOUNT_ROWS_SHOTS_DIR` to save a screenshot of each width.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { fontScale } from '../../../../vite-plugins/fontScale.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../../styles');
const MAIN_CSS = readFileSync(resolve(STYLES, 'main.css'), 'utf8');
const requireFromDesktop = createRequire(resolve(here, '../../../../package.json'));
const SHOTS = process.env.ACCOUNT_ROWS_SHOTS_DIR;

/** The two windows the design names, with the sidebar docked at its default width. */
const WIDTHS = [1048, 1440] as const;
const SIDEBAR = 288;

const LONG_ACCOUNT = 'claude_code@a-rather-long-account-name-for-one-lab';

const stubDaemon: Plugin = {
  name: 'stub-daemon-modules',
  setup(builder) {
    builder.onResolve({ filter: /^\.\/codingAgentStatus$/ }, () => ({
      path: 'status',
      namespace: 'daemon-stub',
    }));
    builder.onLoad({ filter: /.*/, namespace: 'daemon-stub' }, () => ({
      contents: `
        export async function fetchAccountStatus(account) {
          return { account, provider: 'claude_code', displayName: 'Claude Code', main: false,
            state: 'not_signed_in', loginCommand: '' };
        }
        export async function signOutAccount(account) { return fetchAccountStatus(account); }
      `,
      loader: 'tsx',
      resolveDir: here,
    }));
  },
};

/**
 * What main answers over the bridge: the line it would run, and a pane that prints one line.
 * It records what the renderer asked for, so the test can see only the account id crossed.
 */
const BRIDGE = `
window.__started = [];
const dataListeners = [];
window.appConfig = { get: (key) => (key === 'BIOROUTER_LOCAL_BACKEND' ? true : undefined) };
window.electron = {
  platform: 'darwin',
  accountSignInLine: async (account) => ({
    available: true,
    line: '"/Applications/Biorouter.app/Contents/Resources/bin/biorouter" models profile login ' + account,
  }),
  startAccountSignIn: async (...args) => {
    window.__started.push(args);
    setTimeout(() => dataListeners.forEach((listener) =>
      listener({ sessionId: 'sign-in-1', data: 'Opening your browser to sign in.\\r\\n' })), 30);
    return { success: true, sessionId: 'sign-in-1', line: 'biorouter models profile login' };
  },
  onTerminalData: (listener) => { dataListeners.push(listener); return () => {}; },
  onTerminalExit: () => () => {},
  resizeTerminalSession: async () => {},
  writeTerminalSession: async () => {},
  disposeTerminalSession: async () => {},
};
`;

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../../ui/Tooltip';
import { ReadableContent } from '../../Layout/ReadableContent';
import { ModalShell } from '../../ModalShell';
import { ProviderCard } from './subcomponents/ProviderCard';
import { AccountSignIn, accountStateLine } from '../../onboarding/AccountSignIn';
import { accountSignInCopy } from '../../onboarding/copy';
import '../../models/models.css';

const description =
  'Uses the Claude subscription you are already signed in to, through the claude command.';
const LONG_NAME = 'A rather long account name for one lab';
const accounts = [
  {
    name: 'claude_code',
    display: 'Claude Code (Home)',
    status: {
      account: 'claude_code', provider: 'claude_code', displayName: 'Claude Code (Home)',
      main: true, state: 'signed_in', plan: 'max', loginCommand: '',
      address: 'someone.with.a.rather.long.address@a-department.example-university.edu',
    },
  },
  {
    name: 'claude_code@lab',
    display: 'Claude Code (Lab)',
    status: {
      account: 'claude_code@lab', provider: 'claude_code', displayName: 'Claude Code (Lab)',
      main: false, state: 'signed_in', plan: 'pro', loginCommand: '',
      address: 'someone.with.a.rather.long.address@a-department.example-university.edu',
      sameAccountAs: 'Claude Code (Home)',
    },
  },
  {
    name: '${LONG_ACCOUNT}',
    display: 'Claude Code (' + LONG_NAME + ')',
    status: {
      account: '${LONG_ACCOUNT}', provider: 'claude_code',
      displayName: 'Claude Code (' + LONG_NAME + ')', main: false, state: 'not_signed_in',
      loginCommand: '',
    },
  },
];

function line(status) {
  const state = accountStateLine(status);
  return status.sameAccountAs ? state + ' · ' + accountSignInCopy.sameAccount(status.sameAccountAs) : state;
}

function menu(account) {
  const items = [
    { label: 'Add another account', onSelect: () => {}, testId: 'add-' + account.name },
    { label: 'Rename', onSelect: () => {}, testId: 'rename-' + account.name },
  ];
  if (!account.status.main) {
    items.push({ label: 'Sign out', onSelect: () => {}, testId: 'sign-out-' + account.name });
    items.push({ kind: 'separator' });
    items.push({ label: 'Remove account', destructive: true, onSelect: () => {}, testId: 'remove-' + account.name });
  }
  return items;
}

function App() {
  const [dialog, setDialog] = React.useState(false);
  const long = accounts[2];
  return (
    <AppTooltipProvider>
      <div style={{ display: 'flex', height: '100vh' }}>
        <aside style={{ width: ${SIDEBAR}, flex: 'none' }} className="bg-sidebar" />
        <main style={{ flex: 1, minWidth: 0, overflow: 'auto' }} data-testid="main">
          <ReadableContent size="chat" className="br-page-headroom br-rows-flat px-6 pb-5">
            <div data-testid="column" className="br-models-page pb-8">
              <div className="biorouter-settings-list">
                {accounts.map((account) => (
                  <ProviderCard
                    key={account.name}
                    provider={{
                      name: account.name,
                      is_configured: true,
                      provider_type: 'Builtin',
                      metadata: { name: account.name, display_name: account.display, description, config_keys: [] },
                    }}
                    onConfigure={() => {}}
                    onLaunch={() => {}}
                    isOnboarding={false}
                    summary={line(account.status)}
                    menu={menu(account)}
                  />
                ))}
              </div>
              <button type="button" data-testid="open-account" onClick={() => setDialog(true)}>
                Configure
              </button>
            </div>
          </ReadableContent>
        </main>
      </div>
      {dialog ? (
        <ModalShell open onOpenChange={(open) => { if (!open) setDialog(false); }} size="md"
          purpose="form" scrollBody title={'Edit ' + long.display}>
          <AccountSignIn account={long.name} name={long.display} provider="claude_code"
            initialStatus={long.status} />
        </ModalShell>
      ) : null}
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
    outdir: resolve(here, '.account-rows-bundle'),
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
  if (!components.includes('.br-provider-panel') || !components.includes('.xterm')) {
    throw new Error('the bundle carried no providers.css or xterm.css: the rows would be unstyled');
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

const card = (name: string) => `[data-testid="provider-card-${name}"]`;

describe('a provider’s accounts on the Models page in a real layout engine', () => {
  let browser: Browser | null = null;
  let page = { script: '', css: '' };

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the account row geometry cases.');
      return;
    }
    page = await bundle();
  }, 240_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function load(width: number, height = 800): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width, height } });
    await tab.emulateMedia({ reducedMotion: 'reduce' });
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(error.message));
    await tab.setContent(
      `<!doctype html><html style="--app-font-scale: 1">` +
        `<head><style>${page.css}</style></head>` +
        `<body style="margin:0;background:var(--background-default)"><div id="root"></div>` +
        `<script>${BRIDGE}</script><script>${page.script}</script></body></html>`
    );
    await tab.waitForSelector(card(LONG_ACCOUNT));
    expect(errors, 'the page renders without an error').toEqual([]);
    return tab;
  }

  for (const width of WIDTHS) {
    it(`keeps every account row, name and line inside the column at ${width}px`, async () => {
      if (!browser) return;
      const tab = await load(width);
      try {
        if (SHOTS) {
          await tab.screenshot({ path: resolve(SHOTS, `account-rows-${width}.png`) });
        }
        const reading = await tab.evaluate(() => {
          const column = document.querySelector('[data-testid="column"]')!;
          const box = column.getBoundingClientRect();
          // What a person sees of a text: its own extent, cut at the nearest box that clips it.
          const visibleRight = (node: Node, right: number) => {
            let clip = right;
            for (let el = node.parentElement; el && el !== column; el = el.parentElement) {
              if (getComputedStyle(el).overflowX !== 'visible') {
                clip = Math.min(clip, el.getBoundingClientRect().right);
              }
            }
            return clip;
          };
          const spilled: string[] = [];
          const walker = document.createTreeWalker(column, NodeFilter.SHOW_TEXT);
          for (let text = walker.nextNode(); text; text = walker.nextNode()) {
            if (!text.textContent?.trim() || text.parentElement?.closest('.sr-only')) continue;
            const range = document.createRange();
            range.selectNodeContents(text);
            const r = range.getBoundingClientRect();
            if (r.width > 0 && visibleRight(text, r.right) > box.right + 0.5) {
              spilled.push(`${text.textContent.trim().slice(0, 40)} ${r.right}`);
            }
          }
          const rows = Array.from(
            column.querySelectorAll('[data-testid^="provider-card-"]')
          ) as HTMLElement[];
          const names = rows.map((row) => {
            const name = row.querySelector('p.truncate') as HTMLElement;
            const style = getComputedStyle(name);
            return {
              row: row.dataset.testid,
              rowRight: row.getBoundingClientRect().right,
              nameRight: name.getBoundingClientRect().right,
              cut: name.scrollWidth > name.clientWidth + 1,
              ellipsis: style.textOverflow === 'ellipsis' && style.overflowX === 'hidden',
            };
          });
          return {
            columnRight: box.right,
            columnWidth: box.width,
            scroll: document.documentElement.scrollWidth,
            client: document.documentElement.clientWidth,
            spilled,
            names,
          };
        });
        expect(reading.names).toHaveLength(3);
        expect(reading.scroll, 'the page does not scroll sideways').toBeLessThanOrEqual(
          reading.client
        );
        expect(reading.spilled, 'no text is drawn past the column').toEqual([]);
        for (const name of reading.names) {
          expect(name.rowRight, `${name.row} stays in the column`).toBeLessThanOrEqual(
            reading.columnRight + 0.5
          );
          expect(name.nameRight, `${name.row}'s name stays in its row`).toBeLessThanOrEqual(
            name.rowRight + 0.5
          );
          expect(name.ellipsis, `${name.row}'s name is cut with an ellipsis when it must be`).toBe(
            true
          );
        }
      } finally {
        await tab.close();
      }
    });

    it(`opens an account's ⋯ menu inside the window at ${width}px`, async () => {
      if (!browser) return;
      const tab = await load(width);
      try {
        await tab.hover(card(LONG_ACCOUNT));
        await tab.click(`[data-testid="provider-row-menu-${LONG_ACCOUNT}"]`);
        await tab.waitForSelector('[role="menu"]');
        await tab.waitForFunction(() => {
          const node = document.querySelector('[role="menu"]');
          return node !== null && node.getBoundingClientRect().top >= 0;
        });
        await tab.waitForTimeout(100);
        const menu = await tab.$eval('[role="menu"]', (node) => {
          const r = node.getBoundingClientRect();
          return {
            left: r.left,
            right: r.right,
            top: r.top,
            bottom: r.bottom,
            items: Array.from(node.querySelectorAll('[role="menuitem"]')).map((item) =>
              (item.textContent ?? '').trim()
            ),
          };
        });
        expect(menu.items).toEqual(['Add another account', 'Rename', 'Sign out', 'Remove account']);
        expect(menu.left).toBeGreaterThanOrEqual(0);
        expect(menu.right).toBeLessThanOrEqual(width);
        expect(menu.top).toBeGreaterThanOrEqual(0);
        expect(menu.bottom).toBeLessThanOrEqual(800);
      } finally {
        await tab.close();
      }
    });

    it(`opens the sign-in terminal in a dialog that fits the window at ${width}px`, async () => {
      if (!browser) return;
      const tab = await load(width);
      try {
        await tab.click('[data-testid="open-account"]');
        const start = `[data-testid="account-sign-in-start-${LONG_ACCOUNT}"]`;
        await tab.waitForSelector(start);
        await tab.click(start);
        await tab.waitForSelector('[data-testid="account-sign-in-dialog"]');
        await tab.waitForSelector('[data-testid="account-sign-in-terminal"] .xterm');
        await tab.waitForFunction(() =>
          (
            document.querySelector('[data-testid="account-sign-in-terminal"]')?.textContent ?? ''
          ).includes('Opening your browser')
        );
        if (SHOTS) {
          await tab.screenshot({ path: resolve(SHOTS, `account-sign-in-${width}.png`) });
        }
        const reading = await tab.evaluate(() => {
          const rect = (selector: string) => {
            const r = document.querySelector(selector)!.getBoundingClientRect();
            return { left: r.left, right: r.right, top: r.top, bottom: r.bottom };
          };
          return {
            dialog: rect('[data-testid="account-sign-in-dialog"]'),
            pane: rect('[data-testid="account-sign-in-terminal"]'),
            screen: rect('[data-testid="account-sign-in-terminal"] .xterm-screen'),
            started: (window as unknown as { __started: unknown[][] }).__started,
          };
        });
        expect(reading.started, 'main is sent the account id and nothing else').toEqual([
          [LONG_ACCOUNT, expect.objectContaining({ cols: expect.any(Number) })],
        ]);
        expect(reading.dialog.left).toBeGreaterThanOrEqual(0);
        expect(reading.dialog.right).toBeLessThanOrEqual(width);
        expect(reading.dialog.top).toBeGreaterThanOrEqual(0);
        expect(reading.dialog.bottom).toBeLessThanOrEqual(800);
        expect(reading.pane.left).toBeGreaterThanOrEqual(reading.dialog.left);
        expect(reading.pane.right).toBeLessThanOrEqual(reading.dialog.right + 0.5);
        expect(reading.screen.right, 'the terminal fits its pane').toBeLessThanOrEqual(
          reading.pane.right + 0.5
        );
      } finally {
        await tab.close();
      }
    });
  }
});
