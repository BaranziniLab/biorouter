// @vitest-environment node
/**
 * A model check's row in a chat, laid out by Chromium (models page design, "Where results show"):
 * the list a running and a finished check draw in the row's well.
 *
 * jsdom lays nothing out and runs no CSS, so this bundles the real `ToolCallWithResponse` with
 * esbuild (`models.css` and `transcript-row.css` included), compiles `styles/main.css` with
 * Tailwind over the bundle's classes, applies the Text size scaling the renderer's build does,
 * and measures, in the 760px chat column and in the column of the narrowest pane:
 *
 * - the list shows without a click, and is the only thing in the well;
 * - nothing is wider than the well, a long address in a sentence included, at every Text size;
 * - the well is the one fill, with no line around or between the models (fills before lines);
 * - a failed model's glyph is the ink a passed one's is, never red.
 *
 * "The instrument" lays the same page out with the list's wrapping rules taken out of `models.css`
 * and requires the address to leave the well there: a measurement that cannot fail proves nothing.
 * Set `MODEL_CHECK_SHOTS_DIR` to save a screenshot of each page there.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { fontScale } from '../../vite-plugins/fontScale.mjs';
import { FONT_SIZE_SCALE, FONT_SIZES } from '../hooks/useFontSize';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../styles');
const requireFromDesktop = createRequire(resolve(here, '../../package.json'));
const SHOTS = process.env.MODEL_CHECK_SHOTS_DIR;

/** The chat column, and the column of a pane at the 360px chat floor (56px of padding). */
const COLUMNS = [760, 304];
const LONG_HOST =
  'researchproxyofalaboratorythatnamesitshostsinfull.department.exampleuniversity.edu:8443';

const target = (name: string, outcome: string, extra: Record<string, unknown> = {}) => ({
  name,
  target: { kind: 'chat', provider: name.toLowerCase() },
  phase: 'done',
  result: { outcome, steps: [], ...extra },
});

const CASES = {
  /** Three models: one line each. */
  several: {
    result: {
      targets: [
        target('OpenAI', 'passed', { model: 'gpt-4o' }),
        target('Versa API Azure', 'failed', {
          model: 'gpt-5.5',
          fix: `${LONG_HOST} did not answer. Check its address in Models > Chat models.`,
        }),
        target('Ollama', 'warning', {
          model: 'amodelnamewithnospaceinitandaquantization:27b_instruct_q4_K_M',
          fix: 'It answered without calling the tool. Choose a model that calls tools.',
        }),
      ],
    },
  },
  /** One model: its steps, and what to do. */
  one: {
    result: {
      targets: [
        target('Versa API Azure', 'failed', {
          model: 'gpt-5.5',
          steps: [
            { name: 'Address', outcome: 'passed', sentence: 'Answered', elapsed_ms: 1 },
            {
              name: 'Key',
              outcome: 'failed',
              sentence: `${LONG_HOST} did not accept the key`,
              elapsed_ms: 1,
            },
          ],
          fix: 'Enter the key again with Set up… (Models > Chat models).',
        }),
      ],
    },
  },
  /** Under way: one model done, two running. */
  running: {
    progress: [
      { name: 'OpenAI', phase: 'done', outcome: 'passed' },
      { name: 'Versa API Azure', phase: 'running', doing: 'reply' },
      { name: 'Ollama', phase: 'waiting', doing: "waiting for the chat's reply to finish" },
      { name: 'Anthropic', phase: 'queued' },
    ],
  },
};
type CaseName = keyof typeof CASES;
const NAMES = Object.keys(CASES) as CaseName[];

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import ToolCallWithResponse from './ToolCallWithResponse';
import { CHECK_PROGRESS_META } from './models/ModelCheckToolSummary';

function App() {
  return (
    <div style={{ width: window.__column, padding: 8 }}>
      {window.__cases.map(([name, c]) => (
        <div key={name} data-case={name} style={{ marginBottom: 16 }}>
          <ToolCallWithResponse
            isCancelledMessage={false}
            turnActive={!c.result}
            toolRequest={{
              type: 'toolRequest',
              id: name,
              toolCall: {
                status: 'success',
                value: { name: 'models__change', arguments: { action: 'check' } },
              },
            }}
            toolResponse={
              c.result
                ? {
                    type: 'toolResponse',
                    id: name,
                    toolResult: {
                      status: 'success',
                      value: { content: [{ type: 'text', text: JSON.stringify(c.result) }] },
                    },
                  }
                : undefined
            }
            notifications={
              c.progress
                ? [
                    {
                      type: 'Notification',
                      request_id: name,
                      message: {
                        method: 'notifications/progress',
                        params: {
                          progressToken: 'models-1',
                          progress: 1,
                          message: 'Checking 2 of 4: Versa API Azure, reply',
                          _meta: { [CHECK_PROGRESS_META]: c.progress },
                        },
                      },
                    },
                  ]
                : undefined
            }
            onOpenArtifact={() => {}}
          />
        </div>
      ))}
    </div>
  );
}

createRoot(document.getElementById('root')).render(<App />);
`;

type Variant = 'fixed' | 'unwrapped';

async function bundle(variant: Variant): Promise<{ script: string; css: string }> {
  const mutateList: Plugin = {
    name: 'mutate-models-css',
    setup(b) {
      b.onLoad({ filter: /\/models\.css$/ }, (args) => {
        const source = readFileSync(args.path, 'utf8');
        const unwrapped = source.replace(/overflow-wrap: anywhere;/g, '');
        if (variant === 'unwrapped' && unwrapped === source) {
          throw new Error('mutation target missing: models.css wraps nothing');
        }
        return { contents: variant === 'unwrapped' ? unwrapped : source, loader: 'css' };
      });
    },
  };
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    // Only names the outputs (nothing is written): the component stylesheets come back as CSS.
    outdir: resolve(here, '.model-check-row-bundle'),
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
    plugins: [mutateList],
  });
  const script = out.outputFiles.find((f) => f.path.endsWith('.js'))!.text;
  const components = out.outputFiles.find((f) => f.path.endsWith('.css'))?.text ?? '';
  if (!components.includes('.br-transcript-row-well') || !components.includes('.br-model-check')) {
    throw new Error('the bundle carried no row or list stylesheet: the rows would be unstyled');
  }
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
    base: STYLES,
    onDependency() {},
  });
  const tailwind = compiler.build(
    new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
  );
  // main.css first and the component sheets after, the order the renderer loads them in.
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

interface Reading {
  label: string;
  /** Each line: its outcome, and what it reads (the outcome word a reader hears left out). */
  lines: Array<{ outcome: string; text: string; visible: boolean; ink: string; line: string }>;
  /** Parts whose text runs past the well's content edge. */
  past: string[];
  glyphEdges: number[];
  textEdges: number[];
  well: { children: number; border: string; ground: string };
  fill: string;
  bars: number;
}

describe('a model check’s row in a real layout engine', () => {
  let browser: Browser | null = null;
  const pages = {} as Record<Variant, { script: string; css: string }>;

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the model check row geometry cases.');
      return;
    }
    for (const variant of ['fixed', 'unwrapped'] as const) pages[variant] = await bundle(variant);
  }, 240_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function lay(
    variant: Variant,
    column: number,
    scale: number
  ): Promise<Record<CaseName, Reading>> {
    const tab = await browser!.newPage({ viewport: { width: column + 60, height: 900 } });
    await tab.emulateMedia({ reducedMotion: 'reduce' });
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(error.message));
    try {
      const { script, css } = pages[variant];
      await tab.setContent(
        `<!doctype html><html style="--app-font-scale: ${scale}"><head><style>${css}</style></head>` +
          `<body style="margin:0;background:var(--background-default)"><div id="root"></div>` +
          `<script>window.__column=${column};` +
          `window.__cases=${JSON.stringify(Object.entries(CASES))}</script>` +
          `<script>${script}</script></body></html>`
      );
      await tab.waitForSelector("[data-case='running'] [data-testid='model-check-step']");
      expect(errors, 'the page renders without an error').toEqual([]);
      if (SHOTS) {
        await tab.screenshot({
          path: resolve(SHOTS, `model-check-${variant}-${column}-${scale}.png`),
          fullPage: true,
        });
      }
      return await tab.evaluate((names) => {
        const probe = document.createElement('div');
        probe.style.background = 'var(--background-fill)';
        document.body.append(probe);
        const fill = getComputedStyle(probe).backgroundColor;
        const out: Record<string, unknown> = {};
        for (const name of names) {
          const root = document.querySelector(`[data-case='${name}']`)!;
          const well = root.querySelector<HTMLElement>('.br-transcript-row-well')!;
          const wellStyle = getComputedStyle(well);
          const edge = well.getBoundingClientRect().right - parseFloat(wellStyle.paddingRight);
          const steps = Array.from(
            root.querySelectorAll<HTMLElement>('[data-testid="model-check-step"]')
          );
          // Every run of text as it is really drawn, not the box it was given.
          const past = new Set<string>();
          const walker = document.createTreeWalker(well, NodeFilter.SHOW_TEXT);
          for (let node = walker.nextNode(); node; node = walker.nextNode()) {
            if ((node.parentElement as HTMLElement).closest('.sr-only')) continue;
            const range = document.createRange();
            range.selectNodeContents(node);
            for (const rect of Array.from(range.getClientRects())) {
              if (rect.right > edge + 0.5) past.add(node.textContent!.slice(0, 40));
            }
          }
          out[name] = {
            label: root.querySelector('.br-transcript-row-label')!.textContent,
            lines: steps.map((step) => {
              const clone = step.cloneNode(true) as HTMLElement;
              clone.querySelectorAll('.sr-only').forEach((node) => node.remove());
              const style = getComputedStyle(step);
              return {
                outcome: step.dataset.outcome,
                text: clone.textContent,
                visible: step.getBoundingClientRect().height > 0,
                ink: getComputedStyle(step.querySelector('.br-model-check__glyph')!).color,
                line: `${style.borderTopWidth} ${style.borderBottomWidth}`,
              };
            }),
            past: [...past],
            glyphEdges: steps.map(
              (step) => step.querySelector('.br-model-check__glyph')!.getBoundingClientRect().left
            ),
            textEdges: steps.map(
              (step) => step.querySelector('.br-model-check__text')!.getBoundingClientRect().left
            ),
            well: {
              children: well.children.length,
              border: wellStyle.borderTopColor,
              ground: wellStyle.backgroundColor,
            },
            fill,
            bars: root.querySelectorAll('[role="progressbar"]').length,
          };
        }
        return out as Record<string, Reading>;
      }, NAMES);
    } finally {
      await tab.close();
    }
  }

  it('shows the list without a click, in place of the JSON and the bar', async () => {
    if (!browser) return;
    const m = await lay('fixed', 760, 1);
    expect(m.several.label).toBe('Checked 3 models');
    expect(m.several.lines.map((line) => line.outcome)).toEqual(['passed', 'failed', 'warning']);
    expect(m.several.lines[0].text).toBe('OpenAI gpt-4oWorks');
    expect(m.several.well.children).toBe(1);

    expect(m.one.label).toBe('Checked Versa API Azure gpt-5.5');
    expect(m.one.lines.map((line) => line.outcome)).toEqual(['passed', 'failed']);
    // Its steps, then the one line that says what to do.
    expect(m.one.well.children).toBe(2);

    expect(m.running.label).toBe('Checking 2 of 4: Versa API Azure, reply');
    expect(m.running.lines.map((line) => `${line.outcome}: ${line.text}`)).toEqual([
      'passed: OpenAIWorks',
      'running: Versa API Azure: reply',
      "running: Ollama: waiting for the chat's reply to finish",
    ]);
    expect(m.running.bars).toBe(0);
    for (const name of NAMES) {
      for (const line of m[name].lines) expect(line.visible, `${name}: ${line.text}`).toBe(true);
    }
  });

  for (const column of COLUMNS) {
    for (const size of FONT_SIZES) {
      it(`keeps every word inside the well at ${column}px and ${size} text`, async () => {
        if (!browser) return;
        const m = await lay('fixed', column, FONT_SIZE_SCALE[size]);
        for (const name of NAMES) {
          expect(m[name].past, `${name} at ${column}px`).toEqual([]);
          // One glyph column and one text column, whatever each line says.
          expect(new Set(m[name].glyphEdges.map(Math.round)).size, name).toBe(1);
          expect(new Set(m[name].textEdges.map(Math.round)).size, name).toBe(1);
        }
      });
    }
  }

  it('is one fill with no lines, and says a failure in ink', async () => {
    if (!browser) return;
    const m = await lay('fixed', 760, 1);
    for (const name of NAMES) {
      expect(m[name].well.border, name).toBe('rgba(0, 0, 0, 0)');
      expect(m[name].well.ground, name).toBe(m[name].fill);
      for (const line of m[name].lines) expect(line.line, name).toBe('0px 0px');
    }
    const [passed, failed, warning] = m.several.lines;
    expect(failed.ink).toBe(passed.ink);
    expect(warning.ink).toBe(passed.ink);
  });

  it('the instrument: without the wrapping rules, the long address leaves the well', async () => {
    if (!browser) return;
    const m = await lay('unwrapped', 304, 1);
    expect(m.several.past.length).toBeGreaterThan(0);
    expect(m.one.past.length).toBeGreaterThan(0);
  });
});
