// @vitest-environment node
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { basename, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import postcss from 'postcss';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { fontScale } from '../../vite-plugins/fontScale.mjs';
import { firstRunCopy } from './onboarding/copy';
import { WINDOW_MIN_WIDTH } from './Layout/yieldLadder';

const here = dirname(fileURLToPath(import.meta.url));
const desktop = resolve(here, '../..');
const styles = resolve(here, '../styles');
const requireFromDesktop = createRequire(resolve(desktop, 'package.json'));

// Keep the real guard, the catalog's portal, the shared tabs and the titlebar strip together.
// A fresh configuration with no providers still has all three tier tabs and both ways out.
const entry = `
import { createRoot } from 'react-dom/client';
import { MemoryRouter, useLocation } from 'react-router-dom';
import ProviderGuard from './ProviderGuard';
function Destination() {
  return <div data-testid="destination">{useLocation().pathname}</div>;
}
createRoot(document.getElementById('root')).render(
  <MemoryRouter initialEntries={['/welcome']}>
    <div className="titlebar-drag-region" />
    <ProviderGuard didSelectProvider={false}><Destination /></ProviderGuard>
  </MemoryRouter>
);`;

const stubs: Record<string, string> = {
  ConfigContext: `
    const config = {read: async () => '', upsert: async () => {}, getProviders: async () => []};
    export const useConfig = () => config;`,
  providerSetupAccess: `
    export const useProvidersAreHostManaged = () => false;
    export const loadProviderSetupAccess = async () => {};
    export const providerSetupRefusal = () => null;`,
  firstRunNoticeDecision: 'export const useFirstRunNoticeHold = () => false;',
  firstRunNoticeHandoff: 'export const markFirstPageDrawn = () => {};',
  disclosureCopy: 'export const readDisclosureAcknowledgement = async () => null;',
  codingAgentControls: `
    export const useCodingAgents = () => ({ agents: [], isChecking: false });
    export const isCodingAgentProviderId = () => false;
    export const CodingAgentBody = () => null, CodingAgentLoadError = () => null,
      CodingAgentProvenance = () => null, StatusPill = () => null, pillFor = () => null;`,
  CommercialSetupCard:
    'export default () => null; export const persistDetectedProviderSetup = async () => {};',
  InstitutionalSetupCard:
    'export default () => null; export const INSTITUTIONAL_SETUP_FLAVOR = {};',
  LlamaServerInlineCard: 'export default () => null;',
  OllamaInlineCard: 'export default () => null;',
  ProviderConfiguationModal: 'export default () => null;',
  CustomProviderForm: 'export const CustomProviderDialog = () => null;',
  ProviderProfileDialog: 'export const ProviderProfileDialog = () => null;',
  SwitchModelModal: 'export const SwitchModelModal = () => null;',
  NonPrivateModelDisclosureNote: 'export const NonPrivateModelDisclosureNote = () => null;',
  AccountSignIn: 'export const accountStateLine = () => null;',
};

const emptyInstall: Plugin = {
  name: 'empty-install',
  setup(builder) {
    builder.onResolve({ filter: /^\./ }, ({ path, importer }) => {
      if (!['ProviderGuard.tsx', 'ProviderCatalog.tsx'].includes(basename(importer))) return;
      const name = basename(path);
      return name in stubs ? { path: name, namespace: 'stub' } : undefined;
    });
    builder.onLoad({ filter: /.*/, namespace: 'stub' }, ({ path }) => ({ contents: stubs[path] }));
  },
};

async function checkBand(page: Page, desktopMac: boolean) {
  const band = page.getByTestId('first-run-band');
  const issues = await band.evaluate(
    async (header, { desktopMac, labels, bandHeight }) => {
      await document.fonts.ready;
      const errors: string[] = [];
      const bounds = header.getBoundingClientRect();
      if (header.scrollWidth > header.clientWidth + 1 || bounds.right > innerWidth + 1)
        errors.push('header overflows the viewport');
      const body = header.nextElementSibling!.getBoundingClientRect();
      if (body.top < bounds.bottom - 1 || body.top >= innerHeight || body.height < 1)
        errors.push('header covers the catalog');
      if (desktopMac && bounds.height !== bandHeight)
        errors.push(`desktop band height ${bounds.height}`);

      const boxes: [string, DOMRect][] = [];
      for (const [selector, label] of labels) {
        const element = header.querySelector(selector);
        if (!element) {
          errors.push(`missing ${selector}`);
          continue;
        }
        const rect = element.getBoundingClientRect();
        const name = label || selector;
        if (
          !element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) ||
          rect.width < 1 ||
          rect.height < 1 ||
          rect.left < -1 ||
          rect.right > innerWidth + 1 ||
          rect.top < bounds.top - 1 ||
          rect.bottom > bounds.bottom + 1
        )
          errors.push(`${name} outside band ${JSON.stringify(rect)}`);
        for (const [prior, box] of boxes) {
          if (
            Math.min(rect.right, box.right) - Math.max(rect.left, box.left) > 0.5 &&
            Math.min(rect.bottom, box.bottom) - Math.max(rect.top, box.top) > 0.5
          )
            errors.push(`${name} overlaps ${prior}`);
        }
        boxes.push([name, rect]);
        if (label) {
          // A truncated heading still has its full accessible name. Measure the rendered text too.
          const range = document.createRange();
          range.selectNodeContents(element);
          const text = range.getBoundingClientRect();
          if (
            element.textContent?.trim() !== label ||
            text.width < 1 ||
            element.scrollWidth > element.clientWidth + 1 ||
            text.left < rect.left - 1 ||
            text.right > rect.right + 1 ||
            text.top < rect.top - 2 ||
            text.bottom > rect.bottom + 2
          )
            errors.push(`${name} label clipped or changed`);
        }
        if (selector === 'h1') continue;
        if (selector === '[data-testid="first-run-mark"]') {
          if (desktopMac && rect.left !== 100) errors.push(`macOS mark inset ${rect.left}`);
          continue;
        }
        // Center clicks alone miss an exit drawn across only the last few letters of a tab.
        for (const x of [rect.left + 4, rect.left + rect.width / 2, rect.right - 4]) {
          const hit = document.elementFromPoint(x, rect.top + rect.height / 2);
          if (!element.contains(hit))
            errors.push(`${name} blocked at x=${x} by ${hit?.outerHTML.slice(0, 100)}`);
        }
      }
      return errors;
    },
    {
      desktopMac,
      bandHeight: page.viewportSize()?.width === WINDOW_MIN_WIDTH ? 87 : 44,
      labels: [
        ['[data-testid="first-run-mark"]', ''],
        ['h1', firstRunCopy.title],
        ['[data-slot="info-tip-trigger"]', ''],
        ['[data-testid="catalog-tab-local"]', 'Local'],
        ['[data-testid="catalog-tab-institutional"]', 'Institutional'],
        ['[data-testid="catalog-tab-commercial"]', 'Public'],
        ['[data-testid="onboarding-skip-header"]', firstRunCopy.skip],
        ['[data-testid="onboarding-open-crew"]', firstRunCopy.openCrew],
      ],
    }
  );
  expect(issues, JSON.stringify(page.viewportSize())).toEqual([]);
  for (const key of ['institutional', 'commercial', 'local']) {
    const tab = band.getByTestId('catalog-tab-' + key);
    await tab.click();
    expect(await tab.getAttribute('aria-selected')).toBe('true');
    expect(
      await page.locator('[role=tabpanel][data-state=active]').getAttribute('aria-labelledby')
    ).toBe(await tab.getAttribute('id'));
  }
}

describe('first-run provider band in Chromium', () => {
  let browser: Browser | undefined;
  let script: string;
  let css: string;

  beforeAll(async () => {
    for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
      try {
        browser = await chromium.launch(options);
        break;
      } catch {
        // Try the next installed Chromium.
      }
    }
    if (!browser) return;
    const bundle = await build({
      stdin: { contents: entry, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      jsx: 'automatic',
      format: 'iife',
      platform: 'browser',
      define: {
        'process.env.NODE_ENV': '"production"',
        'import.meta.env.DEV': 'false',
        'import.meta.hot': 'undefined',
      },
      loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
      plugins: [emptyInstall],
    });
    script = bundle.outputFiles[0].text;
    const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
    const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
    const compiler = await compile(readFileSync(resolve(styles, 'main.css'), 'utf8'), {
      base: styles,
      onDependency() {},
    });
    const main = compiler.build(new Scanner({}).scanFiles([{ content: script, extension: 'js' }]));
    const catalog = readFileSync(resolve(here, 'settings/providers/providers.css'), 'utf8');
    const onboarding = readFileSync(resolve(here, 'onboarding/onboarding.css'), 'utf8');
    const font = readFileSync(
      resolve(desktop, 'public/fonts/files/schibsted-grotesk-latin-wght-normal.woff2')
    ).toString('base64');
    css =
      (
        await postcss([fontScale()]).process([main, catalog, onboarding].join('\n'), {
          from: undefined,
        })
      ).css +
      `\n@font-face {font-family: 'Schibsted Grotesk'; font-weight: 100 900; src: url(data:font/woff2;base64,${font}) format('woff2');}`;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  });

  for (const mode of ['light', 'dark']) {
    for (const [width, height, scale] of [
      [360, 700, 1.07],
      [320, 700, 1.15],
      [360, 700, 1.15],
      [640, 400, 1.07],
      [800, 700, 1.07],
      [WINDOW_MIN_WIDTH, 600, 1.15],
      [1280, 800, 1.07],
    ]) {
      const desktopMac = width === 1280 || width === WINDOW_MIN_WIDTH;
      it(`${desktopMac ? 'macOS' : 'serve'} ${width}×${height} ${mode} at scale ${scale}`, async (ctx) => {
        if (!browser) return ctx.skip();
        const page = await browser.newPage({
          viewport: { width, height },
          colorScheme: mode === 'light' ? 'light' : 'dark',
        });
        try {
          page.setDefaultTimeout(6000);
          const errors: string[] = [];
          page.on('pageerror', (error) => errors.push(error.stack ?? error.message));
          const html = `<!doctype html><html data-theme="parchment" class="${mode}" style="--app-font-scale:${scale}" ${desktopMac ? '' : 'data-biorouter-surface="headless"'}>
            <head><style>${css}</style></head>
            <body class="${desktopMac ? '' : 'biorouter-headless-browser'}"><div id="root"></div>
            <script>window.process = {env: {}, versions: {}, platform: 'darwin'}; window.electron = {platform: '${desktopMac ? 'darwin' : 'linux'}'};</script>
            </body></html>`;
          const origin = 'http://first-run.test/';
          await page.route('**/*', (route) =>
            route.request().url() === origin
              ? route.fulfill({ contentType: 'text/html', body: html })
              : route.abort()
          );
          for (const [id, destination] of [
            ['onboarding-skip-header', '/'],
            ['onboarding-open-crew', '/crew'],
          ]) {
            await page.goto(origin);
            await page.addScriptTag({ content: script });
            await page
              .getByTestId('first-run-band')
              .locator('[role=tab][aria-selected=true]')
              .waitFor();
            if (destination === '/') await checkBand(page, desktopMac);
            await page.getByTestId(id).click();
            await expect
              .poll(() => page.getByTestId('destination').textContent())
              .toBe(destination);
          }
          expect(errors).toEqual([]);
        } finally {
          await page.close();
        }
      }, 30_000);
    }
  }
});
