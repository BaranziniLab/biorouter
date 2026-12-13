// @vitest-environment node
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type Browser } from 'playwright';
import postcss from 'postcss';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../../../vite-plugins/fontScale.mjs';
import { CrewControllerProvider } from '../state/CrewControllerContext';
import { makeCrew } from './testCrew';
import { Welcome } from './Welcome';

const here = dirname(fileURLToPath(import.meta.url));
const styles = resolve(here, '../../../styles');
const load = createRequire(import.meta.url);

describe('Crew welcome layout', () => {
  let browser: Browser | undefined;
  let html: string;
  let css: string;

  beforeAll(async () => {
    for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
      try {
        browser = await chromium.launch(options);
        break;
      } catch {
        // Try the next installed browser.
      }
    }
    if (!browser) {
      console.warn('No Chromium found. Skipping Crew welcome layout tests.');
      return;
    }
    html = renderToStaticMarkup(
      <CrewControllerProvider controller={makeCrew()}>
        <Welcome />
      </CrewControllerProvider>
    );
    const { compile } = await import(load.resolve('@tailwindcss/node'));
    const { Scanner } = load('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(styles, 'main.css'), 'utf8'), {
      base: styles,
      onDependency() {},
    });
    const tailwind = compiler.build(
      new Scanner({}).scanFiles([{ content: html, extension: 'html' }])
    );
    const onboarding = readFileSync(resolve(here, 'onboarding.css'), 'utf8');
    css = (await postcss([fontScale()]).process(tailwind + onboarding, { from: undefined })).css;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  });

  it.for([
    { width: 926, scale: 1, wrapped: false },
    { width: 440, scale: 1.07, wrapped: false },
    { width: 280, scale: 1.15, wrapped: true },
    { width: 184, scale: 1.15, wrapped: true },
  ])(
    'fits the workspace actions at $width px and $scale text scale',
    async ({ width, scale, wrapped }, ctx) => {
      if (!browser) return ctx.skip();
      const page = await browser.newPage({ viewport: { width, height: 736 } });
      try {
        await page.setContent(
          '<!doctype html><html style="--app-font-scale:' +
            scale +
            '"><head><style>' +
            css +
            '</style></head><body>' +
            html +
            '</body></html>'
        );
        const view = await page.locator('.crew-onboard-welcome').evaluate((section) => {
          const [join, host, open] = section.querySelectorAll('button');
          const title = section.querySelector('h2')!;
          const tile = section.firstElementChild!;
          const sub = section.querySelector('p')!;
          const rect = (node: Element) => node.getBoundingClientRect().toJSON();
          const link = getComputedStyle(open);
          return {
            column: rect(section),
            tile: rect(tile),
            title: rect(title),
            sub: rect(sub),
            join: rect(join),
            host: rect(host),
            open: rect(open),
            linkColor: link.color,
            titleColor: getComputedStyle(title).color,
            decoration: link.textDecorationLine,
            offset: link.textUnderlineOffset,
            linkSize: parseFloat(link.fontSize),
            titleSize: parseFloat(getComputedStyle(title).fontSize),
            clipped: [section, join, host, open].some(
              (node) => node.scrollWidth > node.clientWidth || node.scrollHeight > node.clientHeight
            ),
          };
        });
        expect(view.clipped).toBe(false);
        expect(view.column.width).toBeCloseTo(Math.min(440, width - 32 * scale), 0);
        expect(view.titleSize).toBeCloseTo(19 * scale, 1);
        expect(view.linkSize).toBeCloseTo(14 * scale, 1);
        expect(view.linkColor).toBe(view.titleColor);
        expect(view.decoration).toBe('underline');
        expect(view.offset).toBe('3px');
        expect(view.title.top - view.tile.bottom).toBeCloseTo(16 * scale, 1);
        expect(view.sub.top - view.title.bottom).toBeCloseTo(8 * scale, 1);
        expect(view.join.top - view.sub.bottom).toBeCloseTo(20 * scale, 1);
        if (wrapped) {
          expect(view.host.top - view.join.bottom).toBeCloseTo(8 * scale, 1);
        } else {
          expect(view.host.top).toBe(view.join.top);
          expect(view.host.left - view.join.right).toBeCloseTo(8 * scale, 1);
          expect(view.join.height).toBeCloseTo(32 * scale, 1);
        }
        expect(view.open.top - view.host.bottom).toBeCloseTo(8 * scale, 1);
        expect(view.open.left + view.open.width / 2).toBeCloseTo(width / 2, 0);
      } finally {
        await page.close();
      }
    }
  );
});
