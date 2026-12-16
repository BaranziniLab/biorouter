// @vitest-environment node
/**
 * The plain tile (`PackageIcon` for an item that ships no icon) on the grounds it really sits on,
 * in every theme family, light and dark, under the app's whole stylesheet in Chromium.
 *
 * The real rows are rendered inside the classes of the real pages: a library row (Skills,
 * Extensions, Workflows) in `.br-library` inside `MainPanelLayout`, an Applications row in
 * `MainPanelLayout` and `ReadableContent`, and an extension row (`ExtensionItem`) in its flat list.
 * The tile must stand off what is under it by the fill rule's own step (design.md 9.11: the rest
 * fill sits about 3.9 CIELAB L* off the page), at rest, under the pointer, and on a selected row,
 * where the row's wash is itself a fill. jsdom has no cascade and no `color-mix`, so only a browser
 * can say what the tile and its ground come out as.
 *
 * Set `PACKAGE_ICON_GROUNDS` to a file path to append the measured values there, one JSON line a
 * family and mode.
 */
import { appendFileSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../../styles');
const requireFromDesktop = createRequire(resolve(here, '../../../package.json'));
const read = (path: string) => readFileSync(resolve(here, path), 'utf8');
const TABLE = process.env.PACKAGE_ICON_GROUNDS;

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { client } from '../../api/client.gen';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { ReadableContent } from '../Layout/ReadableContent';
import { TooltipProvider } from '../ui/Tooltip';
import { LibraryRow } from '../library/LibraryRow';
import { LibraryCard } from '../library/LibraryCard';
import { ApplicationItem, ApplicationItemSkeleton } from '../applications/ApplicationsView';
import ExtensionItem from '../settings/extensions/subcomponents/ExtensionItem';

client.setConfig({ baseUrl: 'http://daemon', headers: { 'X-Secret-Key': 'test' } });
// A whole answer that has no icon for any of these items, so every one draws its plain mark.
window.fetch = async () => Response.json({ revision: '1' });

const nothing = () => {};
const skill = (id, extra = {}) => ({
  id,
  source: 'installed',
  name: 'Plain ' + id,
  description: 'A skill that ships no icon',
  ...extra,
});

function Library() {
  return (
    <div id="library-page" style={{ height: 320 }}>
      <MainPanelLayout removeTopPadding>
        <div className="br-library" data-preview-area="body">
          <div className="br-library-scroll" data-library-scroll="">
            <div className="br-library-measure">
              <section className="br-library-part">
                <section>
                  <ul role="list" className="br-library-grid">
                    {['rest', 'hover', 'pressed', 'selected'].map((state) => (
                      <LibraryRow
                        key={state}
                        kind="skill"
                        item={skill(state, { rowId: 'library-' + state })}
                        query=""
                        open={nothing}
                        selected={state === 'selected'}
                        run={nothing}
                      />
                    ))}
                  </ul>
                </section>
              </section>
            </div>
          </div>
        </div>
      </MainPanelLayout>
    </div>
  );
}

function Applications() {
  return (
    <div id="applications-page" style={{ height: 280 }}>
      <MainPanelLayout removeTopPadding>
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <ReadableContent size="chat" className="relative min-h-0 flex-1 px-6 pt-2">
            <div className="relative pb-6">
              <div className="biorouter-list-shell br-rows-flat" id="applications-loading">
                <ApplicationItemSkeleton />
              </div>
              <div className="biorouter-list-shell br-rows-flat">
                {['rest', 'hover'].map((state) => (
                  <div key={state} id={'application-' + state}>
                    <ApplicationItem
                      app={{ id: state, title: 'Plain ' + state, description: '' }}
                      onLaunch={nothing}
                      onOpenConversation={nothing}
                      onExport={nothing}
                      onDelete={nothing}
                    />
                  </div>
                ))}
              </div>
            </div>
          </ReadableContent>
        </div>
      </MainPanelLayout>
    </div>
  );
}

function Extensions() {
  return (
    <div id="extensions-page" style={{ height: 200 }}>
      <MainPanelLayout removeTopPadding>
        <ReadableContent size="chat" className="br-page-headroom br-rows-flat px-6 pb-5">
          <section className="min-w-0">
            <div className="biorouter-list-shell br-rows-flat">
              {['rest', 'hover'].map((state) => (
                <div key={state} id={'extension-' + state}>
                  <ExtensionItem
                    extension={{
                      type: 'stdio',
                      name: 'plain-' + state,
                      description: 'An extension that ships no icon',
                      cmd: 'uv',
                      args: [],
                      enabled: true,
                    }}
                    onToggle={nothing}
                  />
                </div>
              ))}
            </div>
          </section>
        </ReadableContent>
      </MainPanelLayout>
    </div>
  );
}

/** An item's card, which opens over the page, so it has a page of its own. */
function Card() {
  const panel = React.useRef(null);
  return (
    <div ref={panel} className="br-library" style={{ height: 600 }}>
      <LibraryCard
        kind="skill"
        item={skill('card')}
        panel={panel}
        close={nothing}
        run={nothing}
        onTag={nothing}
      />
    </div>
  );
}

createRoot(document.getElementById('root')).render(
  <TooltipProvider>
    <div style={{ width: 760 }}>
      {document.body.dataset.card ? (
        <Card />
      ) : (
        <>
          <Library />
          <Applications />
          <Extensions />
        </>
      )}
    </div>
  </TooltipProvider>
);
`;

const FAMILIES = ['parchment', 'alma-mater', 'roche-limit'] as const;
const MODES = ['light', 'dark'] as const;

/**
 * The least lightness step, in CIELAB L*, at which a tile still reads as one. The fill rule matched
 * its steps in lightness: the rest fill sits about 3.9 L* off the page in both modes (design.md
 * 9.11), and a fill on its own value (the rest fill on `--background-muted`, 1.00:1) is 0. Three
 * quarters of the rule's step leaves room for each family's own fills, and none for a tile that has
 * faded into a washed row.
 */
const FLOOR_L = 3;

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

/** sRGB channels on 0..255 (gamma encoded, not rounded) and alpha on 0..1. */
type Rgba = [number, number, number, number];

/** OKLab to gamma-encoded sRGB on 0..255 (Ottosson's matrices, the sRGB transfer curve). */
const oklabToSrgb = (L: number, a: number, b: number): [number, number, number] => {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const linear = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ];
  return linear.map((v) => {
    const c = Math.min(1, Math.max(0, v));
    return 255 * (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);
  }) as [number, number, number];
};

/** A computed color as Chromium serializes it; any other shape fails by name. */
const parseColor = (value: string): Rgba => {
  const num = (s: string, percentOf = 1) =>
    s.endsWith('%') ? (parseFloat(s) / 100) * percentOf : s === 'none' ? 0 : parseFloat(s);
  const rgb = /^rgba?\(([^)]+)\)$/.exec(value);
  if (rgb) {
    const [r, g, b, a = '1'] = rgb[1].split(/[\s,/]+/).filter(Boolean);
    return [num(r, 255), num(g, 255), num(b, 255), num(a)];
  }
  const oklab = /^oklab\(([^)]+)\)$/.exec(value);
  if (oklab) {
    const [L, a, b, alpha = '1'] = oklab[1].split(/[\s/]+/).filter(Boolean);
    return [...oklabToSrgb(num(L), num(a, 0.4), num(b, 0.4)), num(alpha)];
  }
  throw new Error(`packageIconGrounds: no parser for the computed color ${JSON.stringify(value)}`);
};

/** `top` over `under` (source-over), in gamma-encoded sRGB, the space browsers blend in. */
const over = ([tr, tg, tb, ta]: Rgba, [ur, ug, ub, ua]: Rgba): Rgba => {
  const alpha = ta + ua * (1 - ta);
  if (alpha === 0) return [0, 0, 0, 0];
  const mix = (t: number, u: number) => (t * ta + u * ua * (1 - ta)) / alpha;
  return [mix(tr, ur), mix(tg, ug), mix(tb, ub), alpha];
};

const linear = (v: number) => {
  const x = v / 255;
  return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
};
const luminance = ([r, g, b]: number[]) =>
  0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
/** WCAG contrast ratio of two colors. */
const ratio = (a: number[], b: number[]) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
/** CIELAB L* of a color: the lightness the fill rule matched its steps in. */
const lightness = (color: number[]) => {
  const y = luminance(color);
  const f = y > (6 / 29) ** 3 ? Math.cbrt(y) : y / (3 * (6 / 29) ** 2) + 4 / 29;
  return 116 * f - 16;
};
const hex = (color: number[]) =>
  '#' +
  color
    .slice(0, 3)
    .map((v) => Math.round(v).toString(16).padStart(2, '0'))
    .join('');

/**
 * What a box paints, composited exactly: `selector`'s own background over each ancestor's, down to
 * the first opaque one. `from: 'parent'` starts at its parent, which is the ground under the box.
 */
const exactGround = async (tab: Page, selector: string, from: 'self' | 'parent' = 'self') => {
  const layers = await tab.evaluate(
    ([s, start]) => {
      const out: { color: string; image: string }[] = [];
      const first = document.querySelector(s);
      if (!first) throw new Error(`no ${s}`);
      for (let el = start === 'parent' ? first.parentElement : first; el; el = el.parentElement) {
        const style = getComputedStyle(el);
        out.push({ color: style.backgroundColor, image: style.backgroundImage });
      }
      return out;
    },
    [selector, from] as const
  );
  const parsed = layers.map((layer) => ({ ...layer, rgba: parseColor(layer.color) }));
  const floor = parsed.findIndex((layer) => layer.rgba[3] === 1);
  if (floor < 0) throw new Error(`packageIconGrounds: nothing opaque under ${selector}`);
  const stack = parsed.slice(0, floor + 1);
  const imaged = stack.find((layer) => layer.image !== 'none');
  if (imaged) throw new Error(`packageIconGrounds: an image under ${selector}: ${imaged.image}`);
  return stack.reduceRight<Rgba>((under, layer) => over(layer.rgba, under), [0, 0, 0, 0]);
};

interface Measure {
  place: string;
  tile: string;
  ground: string;
  ratio: number;
  stepL: number;
}

describe('the plain tile on the grounds it sits on', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the plain tile grounds.');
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
    const compiler = await compile(read('../../styles/main.css'), {
      base: STYLES,
      onDependency() {},
    });
    css = [
      compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }])),
      read('../library/library.css'),
      read('../settings/extensions/subcomponents/extension-row.css'),
      read('app-icons.css'),
      read('packageIcon.css'),
    ].join('\n');
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(family: string, mode: string, card = false): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 760, height: 1000 } });
    await tab.setContent(
      `<!doctype html><html class="${mode}" data-theme="${family}"><head><style>${css}</style></head>` +
        `<body style="margin:0"${card ? ' data-card="1"' : ''}><div id="root"></div></body></html>`
    );
    await tab.addScriptTag({ content: script });
    if (card) {
      await tab.waitForSelector('.br-library-card h2 .br-package-icon svg');
    } else {
      await tab.waitForSelector('#application-hover .br-package-icon svg');
      await tab.waitForSelector('#library-hover .br-package-icon svg');
      await tab.waitForSelector('#extension-hover .br-ext-glyph');
    }
    return tab;
  }

  /** Every running transition and animation, run to its end. */
  const settle = async (tab: Page) => {
    await tab.waitForTimeout(50);
    await tab.evaluate(() =>
      Promise.all(
        document
          .getAnimations()
          .filter((a) => Number.isFinite(a.effect?.getComputedTiming().endTime))
          .map((a) => a.finished.catch(() => undefined))
      ).then(() => undefined)
    );
  };

  const measure = async (tab: Page, place: string, selector: string): Promise<Measure> => {
    const tile = await exactGround(tab, selector);
    const ground = await exactGround(tab, selector, 'parent');
    return {
      place,
      tile: hex(tile),
      ground: hex(ground),
      ratio: Number(ratio(tile, ground).toFixed(3)),
      stepL: Number(Math.abs(lightness(tile) - lightness(ground)).toFixed(2)),
    };
  };

  it.each(FAMILIES.flatMap((family) => MODES.map((mode) => [family, mode] as const)))(
    'stands off every ground in %s, %s',
    async (family, mode) => {
      if (!browser) return;
      const tab = await open(family, mode);
      try {
        await settle(tab);
        const rows: Measure[] = [];
        rows.push(await measure(tab, 'library row', '#library-rest .br-package-icon'));
        rows.push(
          await measure(tab, 'library row, selected', '#library-selected .br-package-icon')
        );
        rows.push(await measure(tab, 'application row', '#application-rest .br-package-icon'));
        rows.push(
          await measure(tab, 'application, loading', '#applications-loading [data-slot="skeleton"]')
        );

        await tab.hover('#library-hover .br-library-copy');
        await settle(tab);
        rows.push(await measure(tab, 'library row, pointer', '#library-hover .br-package-icon'));
        await tab.hover('#library-selected .br-library-copy');
        await settle(tab);
        rows.push(
          await measure(tab, 'library row, selected, pointer', '#library-selected .br-package-icon')
        );
        await tab.hover('#library-pressed .br-library-copy');
        await tab.mouse.down();
        await settle(tab);
        rows.push(await measure(tab, 'library row, pressed', '#library-pressed .br-package-icon'));
        await tab.mouse.up();
        await tab.hover('#application-hover h3');
        await settle(tab);
        rows.push(
          await measure(tab, 'application row, pointer', '#application-hover .br-package-icon')
        );

        // The extension row draws a 16px mark in the row's ink, never a tile: its ground is the
        // row's, so what must show is the mark itself.
        const extension = await tab.evaluate(() => {
          const mark = document.querySelector('#extension-rest .br-ext-glyph')!;
          return {
            tag: mark.tagName.toLowerCase(),
            tile: !!mark.closest('.br-package-icon'),
            ink: getComputedStyle(mark).color,
          };
        });
        expect(extension, `${family} ${mode}: the extension row's mark`).toMatchObject({
          tag: 'svg',
          tile: false,
        });
        const ink = parseColor(extension.ink);
        const rowGround = await exactGround(tab, '#extension-rest .br-ext-glyph', 'parent');
        const inkRatio = ratio(ink, rowGround);

        const cardTab = await open(family, mode, true);
        try {
          await settle(cardTab);
          rows.push(await measure(cardTab, 'library card', '.br-library-card h2 .br-package-icon'));
        } finally {
          await cardTab.close();
        }

        if (TABLE)
          appendFileSync(
            TABLE,
            JSON.stringify({
              family,
              mode,
              rows,
              extensionMark: {
                ink: hex(ink),
                ground: hex(rowGround),
                ratio: Number(inkRatio.toFixed(2)),
              },
            }) + '\n'
          );

        for (const row of rows)
          expect(
            row.stepL,
            `${family} ${mode}, ${row.place}: the tile ${row.tile} on ${row.ground} (${row.ratio}:1)`
          ).toBeGreaterThanOrEqual(FLOOR_L);
        // A row mark is a graphic, so it owes its ground 3:1 (WCAG 1.4.11).
        expect(inkRatio, `${family} ${mode}: the extension mark`).toBeGreaterThanOrEqual(3);
      } finally {
        await tab.close();
      }
    },
    60_000
  );
});
