// @vitest-environment node
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import tailwind from '@tailwindcss/vite';
import { chromium, type Locator } from 'playwright';
import { build } from 'vite';
import { expect, it } from 'vitest';
import { fontScale } from '../../../../vite-plugins/fontScale.mjs';

const desktop = fileURLToPath(new URL('../../../../', import.meta.url));
const entry = resolve(desktop, 'memory-review-fixture.jsx');
const origin = 'http://memory-review.test';
const draft = {
  id: 'memory-version',
  sourceId: 'source-chat',
  fact: 'Use sample labels in reports.',
  scope: 'project',
  projectDirectory: `/tmp/${'long-project-folder-'.repeat(9)}reports`,
  classification: 'restricted',
  institution: 'Example University',
  destination: 'Project Knowledge',
  state: 'pending',
};

async function assertFits(container: Locator, item: Locator, viewportWidth: number) {
  const bounds = await container.boundingBox();
  if (!bounds) throw new Error('The memory review container has no layout box.');
  await item.waitFor({ state: 'visible' });
  const label = await item.innerText();
  const layout = await item.evaluate((element) => {
    const range = document.createRange();
    range.selectNodeContents(element);
    const text = range.getBoundingClientRect();
    const box = element.getBoundingClientRect();
    return {
      left: box.left,
      right: box.right,
      width: box.width,
      textWidth: text.width,
      textLeft: text.left,
      textRight: text.right,
      overflow: element.scrollWidth - element.clientWidth,
    };
  });
  expect(layout.width, label).toBeGreaterThan(0);
  expect(layout.textWidth, label).toBeGreaterThan(0);
  expect(layout.left, label).toBeGreaterThanOrEqual(Math.max(0, bounds.x) - 1);
  expect(layout.right, label).toBeLessThanOrEqual(
    Math.min(viewportWidth, bounds.x + bounds.width) + 1
  );
  expect(layout.textLeft, label).toBeGreaterThanOrEqual(layout.left - 1);
  expect(layout.textRight, label).toBeLessThanOrEqual(layout.right + 1);
  expect(layout.overflow, label).toBeLessThanOrEqual(1);
}

it('keeps memory proposal details and actions readable at 390px', async (ctx) => {
  const options = { args: ['--use-mock-keychain'] };
  const channel = process.env.BIOROUTER_PW_CHANNEL;
  const browser = channel
    ? await chromium.launch({ ...options, channel })
    : await chromium
        .launch(options)
        .catch(() => chromium.launch({ ...options, channel: 'chrome' }).catch(() => undefined));
  if (!browser) return ctx.skip('Chromium is unavailable');

  try {
    const result = await build({
      root: desktop,
      configFile: false,
      envFile: false,
      logLevel: 'error',
      esbuild: { jsx: 'automatic' },
      css: { postcss: { plugins: [fontScale()] } },
      resolve: { alias: { '@': resolve(desktop, 'src') } },
      plugins: [
        tailwind(),
        {
          name: 'memory-review-fixture',
          resolveId(id) {
            return id === entry ? entry : null;
          },
          load(id) {
            if (id !== entry) return null;
            return `
              import { createRoot } from 'react-dom/client';
              import { MainPanelLayout } from '/src/components/Layout/MainPanelLayout';
              import { ReadableContent } from '/src/components/Layout/ReadableContent';
              import { SettingSection } from '/src/components/ui/setting-row';
              import MemoryReview from '/src/components/settings/memory/MemoryReview';
              import '/src/styles/main.css';
              import '/src/components/settings/settings.css';
              import '/src/components/settings/memory/memory.css';

              window.electron = {
                listMemoryReview: async () => ({ drafts: [${JSON.stringify(draft)}] }),
                actOnMemoryReview: async () => 204,
              };
              createRoot(document.getElementById('root')).render(
                <MainPanelLayout removeTopPadding>
                  <ReadableContent size="chat" className="br-page-headroom br-rows-flat px-6 pb-5">
                    <main className="br-settings-page">
                      <SettingSection title="Memory">
                        <MemoryReview />
                      </SettingSection>
                    </main>
                  </ReadableContent>
                </MainPanelLayout>
              );
            `;
          },
        },
      ],
      build: {
        write: false,
        minify: false,
        copyPublicDir: false,
        cssCodeSplit: false,
        rollupOptions: { input: entry },
      },
    });
    if (!('output' in result)) throw new Error('Expected a single Vite bundle.');

    const script = result.output.find((asset) => asset.type === 'chunk' && asset.isEntry);
    const css = result.output.find((asset) => asset.fileName.endsWith('.css'));
    if (!script || !css) throw new Error('Expected a fixture script and stylesheet.');

    const width = 390;
    const tab = await browser.newPage({
      viewport: { width, height: 860 },
      reducedMotion: 'reduce',
    });
    await tab.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      if (url.pathname === '/') {
        return route.fulfill({
          contentType: 'text/html',
          body: `<!doctype html><html class="light" data-theme="parchment" lang="en">
            <link rel="stylesheet" href="/${css.fileName}">
            <div id="root"></div><script type="module" src="/${script.fileName}"></script></html>`,
        });
      }
      const asset = result.output.find(({ fileName }) => url.pathname === `/${fileName}`);
      if (asset?.type === 'chunk') {
        return route.fulfill({ body: asset.code, contentType: 'text/javascript' });
      }
      if (asset === css && css.type === 'asset') {
        return route.fulfill({ body: String(css.source), contentType: 'text/css' });
      }
      return route.abort();
    });

    await tab.goto(origin);
    await tab.getByRole('button', { name: 'Review suggested memories' }).click();
    const row = tab.getByRole('listitem').filter({ hasText: draft.fact });
    const approve = row.getByRole('button', { name: 'Approve', exact: true });
    const details = [
      draft.fact,
      draft.destination,
      'Privacy classification',
      draft.classification,
      draft.projectDirectory,
    ];
    await approve.waitFor();
    for (const text of details) {
      await assertFits(row, row.getByText(text, { exact: true }), width);
    }
    await assertFits(row, approve, width);
    await assertFits(row, row.getByRole('button', { name: 'Dismiss' }), width);

    await approve.click();
    const dialog = tab.getByRole('dialog', { name: 'Approve this memory?' });
    await dialog.waitFor();
    for (const text of details) {
      await assertFits(dialog, dialog.getByText(text, { exact: true }), width);
    }
    await assertFits(dialog, dialog.getByRole('button', { name: 'Approve' }), width);
    const cancel = dialog.getByRole('button', { name: 'Cancel' });
    await assertFits(dialog, cancel, width);
    await cancel.click();
    await dialog.waitFor({ state: 'hidden' });
    expect(await tab.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
  } finally {
    await browser.close();
  }
}, 30_000);
