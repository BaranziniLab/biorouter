// @vitest-environment node
/**
 * The start page's rows, laid out in a real engine on the real stylesheet (panel.md 10): a row
 * shows its name whole and its path gives way. A name that shrank by a tenth of a pixel lost two
 * letters ("ho…" for "home").
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../../package.json'));
const HOME = '/Users/ana';

const ENTRY = `
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { StartPage } from './StartPage';

const nothing = () => {};
const config = { BIOROUTER_LOCAL_BACKEND: true, BIOROUTER_HOME_DIR: '${HOME}' };
window.appConfig = { get: (key) => config[key] };
window.electron = { panelFiles: { choose: async () => null }, embeddedBrowser: {} };
const field = {
  editing: true, text: '', typed: null, website: false, refused: null,
  inputRef: { current: null }, list: { current: null }, activeRow: null, setActiveRow: nothing,
  listId: 'l', edit: () => true, leave: nothing, change: nothing, onKeyDown: nothing,
  onBlur: nothing, openWebsite: nothing, go: nothing,
};
const root = createRoot(document.getElementById('root'));
window.show = (width, workingDir) =>
  flushSync(() =>
    root.render(
      <aside className="br-preview-panel" style={{ width, height: 400 }}>
        <StartPage field={field} sessionId="s1" workingDir={workingDir} />
      </aside>
    )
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

describe('the start page’s rows, laid out', () => {
  let browser: Browser | null = null;
  let page: Page;

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the start page layout tests.');
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'jsx', resolveDir: here, sourcefile: 'entry.jsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
      loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
      logLevel: 'silent',
    });
    const script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
      base: STYLES,
      onDependency() {},
    });
    const css =
      compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }])) +
      readFileSync(resolve(here, '../preview-panel.css'), 'utf8');
    page = await browser.newPage({ viewport: { width: 960, height: 640 } });
    await page.setContent(
      `<!doctype html><html class="light"><head><style>${css}</style></head><body style="margin:0"><div id="root"></div></body></html>`
    );
    await page.addScriptTag({ content: script });
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /** The working folder's row in a panel `width` wide. */
  const folderRow = (width: number, workingDir: string) =>
    page.evaluate(
      ([width, workingDir]) => {
        (window as unknown as { show(width: number, dir: string): void }).show(width, workingDir);
        const path = document.querySelector<HTMLElement>('.br-start__detail')!;
        const name = path.previousElementSibling as HTMLElement;
        const row = path.parentElement!;
        // By its exact width: `scrollWidth` is whole pixels, and a fraction of one cuts a letter.
        const cut = (part: HTMLElement) => {
          const drawn = part.getBoundingClientRect().width;
          part.style.flex = 'none';
          const whole = part.getBoundingClientRect().width;
          part.style.flex = '';
          return whole - drawn > 0.02;
        };
        return {
          name: name.textContent,
          nameCut: cut(name),
          path: path.textContent,
          pathCut: cut(path),
          pathWidth: path.getBoundingClientRect().width,
          // 8px of padding after the path, whatever its length.
          endGap: row.getBoundingClientRect().right - path.getBoundingClientRect().right,
          overflows: row.scrollWidth > row.clientWidth,
        };
      },
      [width, workingDir] as const
    );

  const DEEP = `${HOME}/runs/live-checks/2026-12-15/second/pass`;

  it.for([360, 446, 900])('at %d the name is whole and the path gives way', async (width, ctx) => {
    if (!browser) return ctx.skip();
    for (const folder of ['home', 'study', 'tumour-volume-by-arm']) {
      const long = await folderRow(
        width,
        `${DEEP}/with/a/path/longer/than/any/panel/is/wide/${folder}`
      );
      expect(long).toMatchObject({ name: folder, nameCut: false, overflows: false });
      expect(long.path).toBe(
        `~${DEEP.slice(HOME.length)}/with/a/path/longer/than/any/panel/is/wide/${folder}`
      );
    }
    const short = await folderRow(width, `${HOME}/study`);
    expect(short).toMatchObject({ nameCut: false, path: '~/study', pathCut: false });
    expect(short.endGap).toBeCloseTo(8, 0);
  });

  it('a name longer than the row is cut, and the path keeps a little', async (ctx) => {
    if (!browser) return ctx.skip();
    const row = await folderRow(
      360,
      `${DEEP}/${'differential-expression-by-donor-and-region-'.repeat(3)}`
    );
    expect(row).toMatchObject({ nameCut: true, pathCut: true, overflows: false });
    expect(row.pathWidth).toBeCloseTo(48, 0);
  });
});
