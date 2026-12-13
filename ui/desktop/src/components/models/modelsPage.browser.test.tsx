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
 * - Check all's popover opens below the 44px band and never over it, and on a short window it
 *   fits the room below and scrolls.
 *
 * Only `DecisionModelInstall` (which reads the daemon) is a stand-in. Set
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
 * is not set up; the band holds Check all.
 */
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { AppTooltipProvider } from '../ui/Tooltip';
import DecisionModelsSection from './DecisionModelsSection';
import { CheckAllPopover } from './CheckAllPopover';
import { llamaServerStore } from '../settings/models/llamaServerStore';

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
        <DecisionModelsSection
          rows={rows}
          progressFor={() => undefined}
          onCheck={(row) => setConfirming(row.destination && row.destination.note ? row.id : null)}
          confirming={confirming}
          onConfirm={() => setConfirming(null)}
          onCancelConfirm={() => setConfirming(null)}
          onInstalled={() => {}}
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
