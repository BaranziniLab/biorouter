// @vitest-environment node
/**
 * Keyboard focus comes back to Add when a dialog opened from its menu closes, in a real browser
 * (vision round 3, V3-R3-2).
 *
 * Browse now jumps within the library. The two other Add actions open forms.
 * Keyboard dismissal must give focus back to Add, while pointer dismissal must
 * leave it alone. A mutated copy removes the primitive’s focus return, proving
 * these cases discriminate a failure in the real browser.
 */
import { readFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, type Plugin } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { EXTENSIONS_COPY } from './copy';

const here = dirname(fileURLToPath(import.meta.url));

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import ExtensionsView from './ExtensionsView';
import { MemoryRouter } from 'react-router-dom';

createRoot(document.getElementById('root')!).render(
  <MemoryRouter><ExtensionsView onClose={() => {}} setView={() => {}} viewOptions={{}} /></MemoryRouter>
);
`;

/** Every module the page reaches for data, replaced by a stub. Order matters: first match wins. */
const STUBS: Array<[RegExp, string]> = [
  [
    /\/ConfigContext$/,
    `
    const value = {
      extensionsList: [],
      addExtension: async () => {},
      removeExtension: async () => {},
      getExtensions: async () => [],
      read: async () => null,
      getProviders: async () => [],
    };
    export const useConfig = () => value;
    export const usePrivacyTiersEnabled = () => true;
    export const useExtensionsListIfProvided = () => value.extensionsList;
  `,
  ],
  [/settings\/capabilities\/CapabilitiesSection$/, `export const CapabilityDefault = () => null;`],
  [
    /(^|\/)settings\/extensions$/,
    `
    export const activateExtensionDefault = async () => {};
    export const toggleExtensionDefault = async () => {};
    export const deleteExtension = async () => {};
  `,
  ],
  [/\/CrossMatches$/, `export const CrossMatches = () => null;`],
  [/\/ExtensionLoadFailureNotice$/, `export const ExtensionLoadFailureNotice = () => null;`],
  [/\/sessions$/, `export const startNewSession = async () => {};`],
];

async function bundle(stripFocusReturn: boolean): Promise<string> {
  const stubs: Plugin = {
    name: 'stubs',
    setup(b) {
      for (const [filter] of STUBS) {
        b.onResolve({ filter }, (args) => ({ path: args.path, namespace: 'stub' }));
      }
      b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => {
        const hit = STUBS.find(([filter]) => filter.test(args.path));
        return { contents: hit![1], loader: 'ts', resolveDir: here };
      });
      if (stripFocusReturn) {
        // The dialog primitive's "give focus back to the opener" with its closing half removed.
        b.onLoad({ filter: /\/ui\/dialog\.tsx$/ }, (args) => {
          const source = readFileSync(args.path, 'utf8');
          const from = 'event.preventDefault();\n      target.focus();';
          if (!source.includes(from)) throw new Error('mutation target missing in dialog.tsx');
          return {
            contents: source.replace(from, 'void target;'),
            loader: 'tsx',
            resolveDir: dirname(args.path),
          };
        });
      }
    },
  };
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    define: { 'process.env.NODE_ENV': '"production"' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    logLevel: 'silent',
    plugins: [stubs],
  });
  return out.outputFiles[0].text;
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

/** A deterministic empty feed keeps the focus checks offline. */
const REGISTRY = {
  registry: {
    skills: [],
    extensions: [],
  },
  stale: false,
  fetchedAt: '2026-10-11T00:00:00Z',
};

describe('keyboard focus returns to Add after a dialog closes (V3-R3-2)', () => {
  let browser: Browser | null = null;
  let fixed = '';
  let stripped = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found (Playwright’s or Google Chrome): skipping the focus cases.');
      return;
    }
    [fixed, stripped] = await Promise.all([bundle(false), bundle(true)]);
  }, 180_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(script: string): Promise<Page> {
    const tab = await browser!.newPage({ viewport: { width: 1100, height: 760 } });
    // ModalShell supplies the top anchor's inline translate. A second translateX here
    // would move the dialog's first footer action outside the viewport.
    await tab.setContent(`<!doctype html><html><head><style>
      [data-slot="dialog-overlay"] { position: fixed; inset: 0; z-index: 40; background: rgba(0, 0, 0, 0.3); }
      [role="dialog"] { position: fixed; top: 120px; left: 50%; z-index: 50; width: 640px; translate: -50% 0; background: #fff; }
      .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); }
    </style></head><body><div id="root"></div></body></html>`);
    await tab.evaluate((registry) => {
      (window as unknown as { electron: unknown }).electron = {
        platform: 'darwin',
        on: () => () => {},
        fetchRegistry: async () => registry,
        downloadRegistryAsset: async () => ({ error: 'offline' }),
      };
    }, REGISTRY);
    await tab.addScriptTag({ content: script });
    return tab;
  }

  const addButton = (tab: Page) => tab.getByRole('button', { name: EXTENSIONS_COPY.add });

  /** The menu's items in order, which is how far down the arrow keys have to go. */
  const MENU_ORDER: string[] = [
    EXTENSIONS_COPY.browse,
    EXTENSIONS_COPY.fromFile,
    EXTENSIONS_COPY.custom,
  ];

  /** Focus Add, open its menu with Enter and pick `item` with Enter, as a keyboard user does. */
  async function pickByKeyboard(tab: Page, item: string) {
    const add = addButton(tab);
    await add.waitFor();
    await add.focus();
    await tab.keyboard.press('Enter');
    // A keyboard open puts focus on the first item.
    // `startsWith`, because an item draws its letter after its label.
    await tab.waitForFunction(
      (first) => document.activeElement?.textContent?.trim().startsWith(first),
      MENU_ORDER[0]
    );
    for (let step = 0; step < MENU_ORDER.indexOf(item); step += 1) {
      await tab.keyboard.press('ArrowDown');
      // Radix moves roving focus in a task of its own.
      await tab.waitForTimeout(60);
    }
    await tab.waitForFunction(
      (label) => document.activeElement?.textContent?.trim().startsWith(label),
      item
    );
    await tab.keyboard.press('Enter');
    await tab.getByRole('dialog').waitFor();
    // Radix hands focus to the dialog in an effect after it mounts. A person cannot press Escape
    // before it has, and a case that does is measuring the harness.
    await tab.waitForFunction(() => Boolean(document.activeElement?.closest('[role="dialog"]')));
  }

  const focused = (tab: Page) =>
    tab.evaluate(() => {
      const el = document.activeElement as HTMLElement | null;
      return {
        tag: el?.tagName ?? 'none',
        text: el?.textContent?.trim() ?? '',
        insideDialog: Boolean(el?.closest('[role="dialog"]')),
      };
    });

  async function closeWithEscape(tab: Page) {
    await tab.keyboard.press('Escape');
    await tab.getByRole('dialog').waitFor({ state: 'detached' });
    // Radix returns focus in a task of its own after the content unmounts.
    await tab.waitForTimeout(150);
  }

  const itemsToCheck: Array<[string, string]> = [
    ['Install from file (.brxt)', EXTENSIONS_COPY.fromFile],
    ['Custom extension', EXTENSIONS_COPY.custom],
  ];

  for (const [name, item] of itemsToCheck) {
    it(`${name}: Escape puts focus back on Add`, async (ctx) => {
      if (!browser) return ctx.skip();
      const tab = await open(fixed);
      try {
        await pickByKeyboard(tab, item);
        await closeWithEscape(tab);
        const now = await focused(tab);
        expect(now.tag, 'focus must not fall to the page').toBe('BUTTON');
        expect(now.text).toBe(EXTENSIONS_COPY.add);
        expect(now.insideDialog).toBe(false);
      } finally {
        await tab.close();
      }
    });
  }

  // The primitive's rule since 758e8975f (V1-R8-1): the CLOSE decides, not the pick. A menu item
  // clicked open and left with Escape gives focus back to Add, ringed, because a key closed it;
  // before, this case read BODY and the next Tab began at the top of the window.
  it('File install picked with the mouse and closed with Escape gives focus back to Add, ringed', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(fixed);
    try {
      await addButton(tab).click();
      await tab.getByRole('menuitem', { name: EXTENSIONS_COPY.fromFile }).click();
      await tab.getByRole('dialog').waitFor();
      await tab.waitForFunction(() => Boolean(document.activeElement?.closest('[role="dialog"]')));
      await closeWithEscape(tab);
      const now = await focused(tab);
      expect(now.tag, 'focus must not fall to the page').toBe('BUTTON');
      expect(now.text).toBe(EXTENSIONS_COPY.add);
      expect(now.insideDialog).toBe(false);
      expect(
        await tab.evaluate(() => document.activeElement?.matches(':focus-visible')),
        'a key closed it, so the keyboard ring shows'
      ).toBe(true);
    } finally {
      await tab.close();
    }
  });

  it('File install picked with the keyboard and closed with the mouse gives nothing back', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(fixed);
    try {
      await pickByKeyboard(tab, EXTENSIONS_COPY.fromFile);
      const cancel = tab.getByRole('dialog').getByRole('button', { name: 'Cancel', exact: true });
      expect(
        await cancel.evaluate((button) => {
          const rect = button.getBoundingClientRect();
          return rect.left >= 0 && rect.right <= innerWidth;
        }),
        'Cancel must be fully inside the viewport for a pointer dismissal'
      ).toBe(true);
      await cancel.click();
      await tab.getByRole('dialog').waitFor({ state: 'detached' });
      await tab.waitForTimeout(150);
      expect((await focused(tab)).tag).toBe('BODY');
    } finally {
      await tab.close();
    }
  });

  it('the instrument: with the primitive’s return removed, file install leaves focus on the page', async (ctx) => {
    if (!browser) return ctx.skip();
    const tab = await open(stripped);
    try {
      await pickByKeyboard(tab, EXTENSIONS_COPY.fromFile);
      await closeWithEscape(tab);
      expect((await focused(tab)).tag).toBe('BODY');
    } finally {
      await tab.close();
    }
  });
});
