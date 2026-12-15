// @vitest-environment node
/**
 * An item's own icon in every theme family, light and dark: the real component, over the app's real
 * stylesheet, in Chromium. jsdom has no `color-mix` and no layout, so only a browser can say that a
 * tile comes out in the colours the icon checker measured (`tileFor` in
 * `landing/scripts/lib/icon-check.mjs`), which is what a passing icon's contrast rests on.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const desktop = resolve(here, '../../..');
const requireFromDesktop = createRequire(resolve(desktop, 'package.json'));
const read = (path: string) => readFileSync(resolve(here, path), 'utf8');

const ICON = {
  color: '#82508e',
  accents: ['#ad7208', '#2a7d75'],
  marks: [
    { d: 'M2 2L14 2L14 14L2 14Z', stroke: 0 },
    { d: 'M4 4L6 4L6 6L4 6Z', fill: 1 },
    { d: 'M8 8L12 8L12 12L8 12Z', stroke: 0, fill: 2 },
  ],
};
const ENTRY = `
import { createRoot } from 'react-dom/client';
import { client } from '../../api/client.gen';
import { PackageIcon } from './PackageIcon';
client.setConfig({ baseUrl: 'http://daemon', headers: { 'X-Secret-Key': 'test' } });
window.fetch = async () => Response.json({ revision: '1', skills: { own: ${JSON.stringify(ICON)} } });
const tile = { kind: 'skill', className: 'br-library-tile' };
createRoot(document.getElementById('root')).render(
  <>
    <span id="row" style={{ color: 'var(--text-muted)' }}><PackageIcon kind="skill" id="own" size={16} /></span>
    <span id="list"><PackageIcon {...tile} id="own" size={36} /></span>
    <span id="card"><PackageIcon {...tile} id="own" size={56} /></span>
    <span id="plain"><PackageIcon {...tile} id="none" size={36} /></span>
  </>
);
`;

const FAMILIES = [
  ['parchment', 'Parchment'],
  ['alma-mater', 'Alma Mater'],
  ['roche-limit', 'Roche Limit'],
] as const;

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

describe('an item icon in a browser', () => {
  let browser: Browser | null = null;
  let script = '';
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the item icon colours.');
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
      loader: { '.css': 'empty' },
      logLevel: 'silent',
    });
    script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const styles = resolve(here, '../../styles');
    const compiler = await compile(read('../../styles/main.css'), {
      base: styles,
      onDependency: () => {},
    });
    css = [
      compiler.build([]),
      read('../library/library.css'),
      read('app-icons.css'),
      read('packageIcon.css'),
    ].join('\n');
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  const open = async (
    family: string,
    mode: string,
    media: Parameters<Page['emulateMedia']>[0] = {}
  ) => {
    const page = await browser!.newPage();
    await page.emulateMedia(media);
    await page.setContent(
      `<!doctype html><html class="${mode}" data-theme="${family}"><head><style>${css}</style></head>` +
        '<body><div id="root"></div></body></html>'
    );
    await page.addScriptTag({ content: script });
    await page.waitForSelector('#list path');
    return page;
  };

  it.each(FAMILIES.flatMap(([id, name]) => (['light', 'dark'] as const).map((m) => [id, name, m])))(
    "draws the checker's own colours in %s (%s), %s",
    async (id, name, mode) => {
      if (!browser) return;
      const checker = await import(
        /* @vite-ignore */ pathToFileURL(
          resolve(desktop, '../../landing/scripts/lib/icon-check.mjs')
        ).href
      );
      const page = await open(id, mode);
      const drawn = await page.evaluate(() => {
        const canvas = document.createElement('canvas').getContext('2d', {
          willReadFrequently: true,
        })!;
        const rgb = (colour: string) => {
          canvas.clearRect(0, 0, 1, 1);
          canvas.fillStyle = colour;
          canvas.fillRect(0, 0, 1, 1);
          return [...canvas.getImageData(0, 0, 1, 1).data.slice(0, 3)];
        };
        const size = (element: Element) => {
          const { width, height } = element.getBoundingClientRect();
          return [width, height];
        };
        const at = (slot: string) => {
          const svg = document.querySelector(`#${slot} svg`)!;
          const box = document.querySelector(`#${slot}`)!.firstElementChild!;
          const paths = [...svg.querySelectorAll('path')].map((path) => getComputedStyle(path));
          return {
            box: size(box),
            svg: size(svg),
            ground: rgb(getComputedStyle(box).backgroundColor),
            line: parseFloat(paths[0].strokeWidth),
            stroke: rgb(paths[0].stroke),
            fills: paths.slice(1).map((path) => rgb(path.fill)),
          };
        };
        const token = (token: string) => {
          const probe = document.body.appendChild(document.createElement('i'));
          probe.style.color = `var(${token})`;
          const colour = rgb(getComputedStyle(probe).color);
          probe.remove();
          return colour;
        };
        return {
          row: at('row'),
          list: at('list'),
          card: at('card'),
          plain: at('plain'),
          muted: token('--text-muted'),
          fill: token('--background-fill'),
        };
      });
      await page.close();

      const { tile, ink, accents } = checker.tileFor(ICON.color, ICON.accents, name, mode);
      const near = (colour: number[], hex: string, what: string) =>
        colour.forEach((value, i) => {
          const wanted = parseInt(hex.slice(1 + 2 * i, 3 + 2 * i), 16);
          expect(Math.abs(value - wanted), `${what}: ${colour} is not ${hex}`).toBeLessThan(3);
        });
      for (const tileOf of [drawn.list, drawn.card]) {
        near(tileOf.ground, tile, 'the tile');
        near(tileOf.stroke, ink, 'the line');
        tileOf.fills.forEach((colour, i) => near(colour, accents[i], `accent ${i + 1}`));
      }
      expect(drawn.list).toMatchObject({ box: [36, 36], svg: [20, 20], line: 1.25 });
      expect(drawn.card).toMatchObject({ box: [56, 56], svg: [28, 28], line: 1.5 });

      // A row mark is all in the row's ink, and an item with no icon is the plain mark, neutral.
      expect(drawn.row).toMatchObject({ box: [16, 16], svg: [16, 16], line: 1.25 });
      expect([drawn.row.stroke, ...drawn.row.fills]).toEqual(Array(3).fill(drawn.muted));
      expect(drawn.plain).toMatchObject({ box: [36, 36], svg: [20, 20], line: 1.25 });
      expect(drawn.plain.ground).toEqual(drawn.fill);
      expect(drawn.plain.stroke).toEqual(drawn.muted);
    }
  );

  // The ground is the system's, not the theme's, so the contrast the checker measured says nothing
  // here. The worst case is the other scheme's accents: a dark theme's, pale, on a white Canvas.
  it.each(
    FAMILIES.flatMap(([id]) => [[id, 'light', 'dark'] as const, [id, 'dark', 'light'] as const])
  )('is all system ink in forced colours: %s %s on a %s Canvas', async (id, mode, colorScheme) => {
    if (!browser) return;
    const page = await open(id, mode, { forcedColors: 'active', colorScheme });
    const { ink, canvas, tiles } = await page.evaluate(() => {
      const probe = document.body.appendChild(document.createElement('i'));
      probe.style.cssText =
        'forced-color-adjust: none; color: CanvasText; background-color: Canvas';
      const system = getComputedStyle(probe);
      return {
        ink: system.color,
        canvas: system.backgroundColor,
        tiles: ['list', 'card', 'plain'].map((slot) => {
          const box = getComputedStyle(document.querySelector(`#${slot}`)!.firstElementChild!);
          const paths = [...document.querySelectorAll(`#${slot} path`)].map((path) =>
            getComputedStyle(path)
          );
          return {
            ground: box.backgroundColor,
            edge: [box.borderTopWidth, box.borderTopStyle, box.borderTopColor],
            drawn: paths.flatMap(({ stroke, fill }) => [stroke, fill]).filter((c) => c !== 'none'),
          };
        }),
      };
    });
    await page.close();
    expect(ink).not.toBe(canvas);
    expect(tiles.map(({ drawn }) => drawn.length)).toEqual([4, 4, expect.any(Number)]);
    for (const { ground, edge, drawn } of tiles) {
      expect(ground).toBe(canvas);
      expect(edge).toEqual(['1px', 'solid', ink]);
      expect(new Set(drawn)).toEqual(new Set([ink]));
    }
  });
});
