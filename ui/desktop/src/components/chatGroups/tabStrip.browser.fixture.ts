import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));

/**
 * The strip as ChatGroupsShell mounts it, bare (it is pure props): `window.__TABS` tabs, the last
 * one active, in a band `--band-width` wide. `__select` makes another tab active and
 * `__rerender` re-renders the parent without moving any tab (a running dot comes and goes), the
 * way a streaming reply re-renders the shell.
 */
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { ChatTabStrip } from './ChatTabStrip';
import { createTabStripMemory } from './tabStripMemory';
import { TAB_NEW_CLASS } from './tabClasses';

const w = window as unknown as Record<string, unknown>;
const count = (w.__TABS as number) ?? 10;
const tabs = Array.from({ length: count }, (_, i) => ({
  tabId: 'tab-' + i,
  sessionId: 's' + i,
  title: 'A fairly long chat title ' + i,
  userSetName: false,
}));

const memory = createTabStripMemory();

function Harness() {
  const [active, setActive] = React.useState(tabs[count - 1].tabId);
  const [tick, setTick] = React.useState(0);
  w.__select = setActive;
  w.__rerender = () => setTick((t) => t + 1);
  return (
    <div id="band" style={{ display: 'flex', height: 44, width: 'var(--band-width)' }}>
      <ChatTabStrip
        key={w.__REMOUNT ? active : 'stable'}
        memory={memory}
        tabs={tabs}
        privacyTiers={Object.fromEntries(tabs.map((tab) => [tab.sessionId, 'public']))}
        endSlot={w.__NEW_CHAT ? (
          <button type="button" className={TAB_NEW_CLASS} data-testid="chat-tab-new"
            onClick={() => { w.__created = true; }}>+</button>
        ) : undefined}
        activeTabId={active}
        runningSessionIds={tick % 2 === 1 ? ['s0'] : []}
        onSelect={setActive}
        onClose={(id) => { w.__closed = id; }}
        onReorder={() => {}}
        reserveTitlebar={false}
      />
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

export const STRIP = '[role="tablist"]';

/** Exercise the same strip, CSS and memory contract across scroll, remount and control tests. */
export function installStripBrowser({ remount = false, newChat = true } = {}) {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the tab strip tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"' },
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
      '\n' +
      readFileSync(resolve(here, 'chat-tabs.css'), 'utf8');
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(tabs: number, width: number): Promise<Page> {
    const page = await browser!.newPage({ viewport: { width: 1440, height: 300 } });
    if (!remount) await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.setContent(
      `<!doctype html><html><head><style>${css}</style>` +
        `<style>:root { --band-width: ${width}px; }</style></head>` +
        `<body style="margin:0;background:var(--background-default)"><div id="root"></div></body></html>`
    );
    await page.addScriptTag({
      content: `window.__TABS = ${tabs}; window.__REMOUNT = ${remount}; window.__NEW_CHAT = ${newChat};`,
    });
    await page.addScriptTag({ content: script });
    await page.waitForSelector(`${STRIP} [data-tab-id]`);
    await settleStrip(page);
    return page;
  }

  /** Two frames and a pause: whatever a render or a scroll schedules has run. */
  const settleStrip = (page: Page, ms = 150) =>
    page.evaluate(
      (wait) =>
        new Promise<void>((done) =>
          requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, wait)))
        ),
      ms
    );

  return { available: () => browser !== null, open, settle: settleStrip };
}
