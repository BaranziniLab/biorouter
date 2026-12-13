// @vitest-environment node
/**
 * Window-owned and main-owned settings changed live in two real windows (agent-settings S4).
 *
 * A chat's change to a setting that lives in a window (appearance, text size, the sidebar, the
 * chat list) or in the main process (menu bar and dock, keeping the computer awake, dictation into
 * other apps) reaches every window as a catalog delta that carries the value, and each window
 * applies it through the owner's own function (`appliers.ts`). jsdom computes no style and runs no
 * second window, so what the person sees is checked here, in Chromium: two same-origin frames,
 * each with the real `ThemeProvider` (and so the real text-size hook), the real `SidebarProvider`,
 * the real chat-list, summary-rail and usage-range stores and the real Settings controls for the
 * mode and palette, beside a main-process stub that relays `broadcastThemeChange` to every other
 * frame as `main.ts` does and keeps main's files.
 *
 * Deltas are handed to `applyWindowDeltas` with the clock `ConfigProvider` passes; the provider
 * itself is not mounted (it needs a daemon), so the catalog poll is not part of this test
 * (`ConfigContext.test.tsx` and `catalogSubscription.test.ts` hold that half).
 *
 * The last test is census 15's window half (`every_entry_round_trips`): for every window-owned and
 * main-owned setting, every enum value, both ends of a number and both truth values are applied,
 * read back by the window's snapshot and read from the owner's store directly, and one value
 * outside the setting's type changes nothing.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Frame, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import {
  SETTINGS_REGISTRY,
  WINDOW_SETTINGS,
  type SettingId,
  type WindowValueType,
} from './registry.generated';

const here = dirname(fileURLToPath(import.meta.url));
const MAIN_CSS = readFileSync(resolve(here, '../styles/main.css'), 'utf8');
const ORIGIN = 'https://settings-live.test';
const CHAT = 'chat-live';

/** The generated theme family blocks of `main.css`, so a frame's tokens follow its family. */
function familyCss(): string {
  const start = MAIN_CSS.indexOf('/* THEMES:GENERATED:FAMILIES:START */');
  const end = MAIN_CSS.indexOf('/* THEMES:GENERATED:FAMILIES:END */');
  if (start < 0 || end < start) throw new Error('main.css has no generated family blocks');
  return MAIN_CSS.slice(start, end);
}

/** The accent Alma Mater's dark block declares, read from the stylesheet the frames carry. */
function almaMaterDarkAccent(): string {
  const block = MAIN_CSS.match(/\.dark\[data-theme='alma-mater'\] \{([^}]*)\}/);
  const accent = block?.[1].match(/--text-accent:\s*([^;]+);/);
  if (!accent) throw new Error("main.css declares no --text-accent for Alma Mater's dark mode");
  return accent[1].trim();
}

/**
 * The main process, as far as these settings reach it: its files, the bridge each frame gets,
 * `broadcast-theme-change` relayed to every OTHER frame, and main's one-write-per-change rule
 * (`SettingChangeLedger` in `settings/mainSettingChanges.ts`, which `main.ts` routes every one of
 * these channels through and `mainSettingChanges.test.ts` tests: the same channel, change id and
 * value again is a no-op once the first write succeeded).
 */
const MAIN_STUB = `
window.__main = {
  files: {
    'settings.json': { showMenuBarIcon: true, showDockIcon: true, enableWakelock: false, spellcheckEnabled: true },
    'dictation/anywhere.json': { enabled: false, shortcut: null, disclosureShown: true },
    'dictation/fn-key.json': { enabled: true, otherApps: false, combination: 'automatic', modifier: 'option' },
    'dictation/insert.json': { enabled: false },
  },
  broadcasts: [],
  writes: [],
  applied: [],
  frames: [],
  write(channel, value, changeId, apply) {
    const key = channel + '\\u0000' + (changeId || '') + '\\u0000' + JSON.stringify(value);
    if (changeId && this.applied.includes(key)) return;
    this.writes.push({ channel, value, changeId: changeId || null });
    apply();
    if (changeId) this.applied.push(key);
  },
  bridge(win) {
    const main = this;
    const listeners = {};
    main.frames.push({ win, listeners });
    const file = (name) => main.files[name];
    const anywhere = () => ({ ...file('dictation/anywhere.json'), tray: true, gnomeWayland: false,
      captureAllowed: true, capturePolicyReason: 'MSG-POLICY' });
    const fn = () => ({ settings: { ...file('dictation/fn-key.json') }, status: { kind: 'off' }, anywhereOn: false });
    const insert = () => ({ enabled: file('dictation/insert.json').enabled, supported: true, allowed: true });
    return {
      platform: 'darwin',
      logInfo() {},
      setWindowCanvas() {},
      setThemeAppearance() {},
      on(channel, listener) {
        (listeners[channel] = listeners[channel] || new Set()).add(listener);
        return () => listeners[channel].delete(listener);
      },
      off(channel, listener) { if (listeners[channel]) listeners[channel].delete(listener); },
      broadcastThemeChange(data) {
        main.broadcasts.push(data);
        for (const frame of main.frames) {
          if (frame.win === win) continue;
          for (const listener of frame.listeners['theme-changed'] || []) listener({}, data);
        }
      },
      getMenuBarIconState: async () => file('settings.json').showMenuBarIcon,
      setMenuBarIcon: async (show, id) => { main.write('menu-bar', show, id, () => { file('settings.json').showMenuBarIcon = show; }); return true; },
      getDockIconState: async () => file('settings.json').showDockIcon,
      setDockIcon: async (show, id) => { main.write('dock', show, id, () => { file('settings.json').showDockIcon = show; }); return true; },
      getWakelockState: async () => file('settings.json').enableWakelock,
      setWakelock: async (on, id) => { main.write('wakelock', on, id, () => { file('settings.json').enableWakelock = on; }); return true; },
      getSpellcheckState: async () => file('settings.json').spellcheckEnabled,
      setSpellcheck: async (on, id) => { main.write('spellcheck', on, id, () => { file('settings.json').spellcheckEnabled = on; }); return true; },
      dictationAnywhereGet: async () => anywhere(),
      dictationAnywhereSet: async (value, id) => {
        main.write('anywhere', value, id, () => { Object.assign(file('dictation/anywhere.json'), value); });
        return anywhere();
      },
      dictationFnGet: async () => fn(),
      dictationFnSet: async (value, id) => {
        main.write('fn', value, id, () => { Object.assign(file('dictation/fn-key.json'), value); });
        return fn();
      },
      dictationInsertGet: async () => insert(),
      dictationInsertSet: async (enabled, id) => {
        main.write('insert', enabled, id, () => { file('dictation/insert.json').enabled = enabled; });
        return insert();
      },
    };
  },
};
`;

/** One frame: the real providers and stores, the real mode and palette controls, and a probe. */
const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { ThemeProvider, useTheme } from '../contexts/ThemeContext';
import ThemeSelector from '../components/BioRouterSidebar/ThemeSelector';
import ThemeFamilySelector from '../components/BioRouterSidebar/ThemeFamilySelector';
import { SidebarProvider, useSidebar } from '../components/ui/sidebar';
import { useSidebarChatView } from '../components/BioRouterSidebar/useSidebarChatView';
import { useSummaryRailPreference } from '../components/Layout/summaryRailPreference';
import { homeUsageRangeStore } from '../components/sessions/homeUsageRange';
import { APPLIERS, applyWindowDeltas, readWindowSnapshot } from './appliers';
import { useOpenChatForSettings } from './windowOwners';

window.electron = window.parent.__main.bridge(window);
window.__reports = [];
// The clock ConfigProvider hands the applier: the daemon's time at the poll, and this window's.
window.__deliver = (deltas, serverNowMs) =>
  applyWindowDeltas(deltas, {
    serverNowMs,
    receivedAt: performance.now(),
    report: (answers) => { window.__reports.push(answers); },
  });
window.__snapshot = () => readWindowSnapshot('desktop');
window.__read = (id, sessionId) => APPLIERS[id].read({ sessionId });

function Probe() {
  const { userThemePreference, themeFamily } = useTheme();
  const { state } = useSidebar();
  const [view] = useSidebarChatView();
  const [rail] = useSummaryRailPreference();
  const range = React.useSyncExternalStore(homeUsageRangeStore.subscribe, homeUsageRangeStore.get);
  useOpenChatForSettings('${CHAT}');
  const [ready, setReady] = React.useState(false);
  React.useEffect(() => setReady(true), []);
  return (
    <output
      id="probe"
      data-ready={ready ? 'true' : 'false'}
      data-mode={userThemePreference}
      data-family={themeFamily}
      data-sidebar={state}
      data-group={view.groupBy}
      data-sort={view.sortBy}
      data-rail={rail}
      data-range={range}
    />
  );
}

createRoot(document.getElementById('root')).render(
  <ThemeProvider>
    <SidebarProvider>
      <ThemeSelector />
      <ThemeFamilySelector />
      <Probe />
    </SidebarProvider>
  </ThemeProvider>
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

interface Delta {
  id: string;
  owner: 'appWindow' | 'main';
  group?: string;
  changeId: string;
  value: unknown;
  sessionId?: string;
  expiresAtMs?: number;
}

interface Answers {
  applied: { changeId: string; before: unknown; after: unknown }[];
  skipped: { changeId: string; reason: string; now?: unknown }[];
}

let counter = 0;
/** A delta as the daemon publishes it (`settings/window.rs`'s `window_delta`). */
function delta(id: SettingId, value: unknown, extra: Partial<Delta> = {}): Delta {
  const store = SETTINGS_REGISTRY[id].store;
  if (store.kind !== 'app_window' && store.kind !== 'main')
    throw new Error(`${id} is not a window's`);
  counter += 1;
  return {
    id,
    owner: store.kind === 'main' ? 'main' : 'appWindow',
    group: store.group,
    changeId: `live-${counter}`,
    value,
    ...(WINDOW_SETTINGS[id as keyof typeof WINDOW_SETTINGS].scope === 'chat'
      ? { sessionId: CHAT }
      : {}),
    ...extra,
  };
}

type LiveWindow = Window & {
  __deliver: (deltas: Delta[], serverNowMs?: number) => Promise<Answers>;
  __snapshot: () => Promise<Record<string, unknown>>;
  __read: (id: string, sessionId?: string) => unknown;
  __reports: Answers[];
  __marker?: string;
  __main: {
    files: Record<string, Record<string, unknown>>;
    broadcasts: { theme: string; themeFamily?: string; useSystemTheme: boolean }[];
    writes: { channel: string; value: unknown; changeId: string | null }[];
  };
};

async function deliver(frame: Frame, deltas: Delta[], serverNowMs?: number): Promise<Answers> {
  return frame.evaluate(([items, now]) => (window as unknown as LiveWindow).__deliver(items, now), [
    deltas,
    serverNowMs,
  ] as const);
}

async function probe(frame: Frame): Promise<Record<string, string>> {
  return frame.evaluate(() => {
    const el = document.getElementById('probe') as HTMLElement;
    const wrapper = document.querySelector('[data-slot="sidebar-wrapper"]') as HTMLElement;
    const root = getComputedStyle(document.documentElement);
    return {
      ...(el.dataset as Record<string, string>),
      dark: String(document.documentElement.classList.contains('dark')),
      theme: document.documentElement.getAttribute('data-theme') ?? '',
      accent: root.getPropertyValue('--text-accent').trim(),
      fontScale: root.getPropertyValue('--app-font-scale').trim(),
      sidebarWidth: getComputedStyle(wrapper).getPropertyValue('--sidebar-width').trim(),
      marker: (window as unknown as LiveWindow).__marker ?? '',
    };
  });
}

/** What the owner's store holds for `id`, read from the store itself, never through an applier. */
async function stored(page: Page, frame: Frame, id: SettingId): Promise<unknown> {
  const store = SETTINGS_REGISTRY[id].store;
  if (store.kind === 'main') {
    const files = await page.evaluate(() => (window as unknown as LiveWindow).__main.files);
    return store.field
      .split('.')
      .reduce<unknown>(
        (value, part) => (value as Record<string, unknown> | undefined)?.[part],
        files[store.file]
      );
  }
  if (store.kind !== 'app_window') throw new Error(`${id} is not a window's`);
  const key = store.key.replace('{session}', CHAT);
  const raw = await frame.evaluate(
    ([name, where]) => {
      if (where === 'cookie') {
        const pair = document.cookie.split('; ').find((part) => part.startsWith(`${name}=`));
        return pair ? pair.slice(name.length + 1) : null;
      }
      return localStorage.getItem(name);
    },
    [key, store.storage ?? 'local'] as const
  );
  const system = await frame.evaluate(() => localStorage.getItem('use_system_theme'));
  switch (id) {
    case 'appearance.theme':
      return system === 'true' ? 'system' : raw;
    case 'layout.sidebar_open':
      return raw === null ? null : raw === 'true';
    case 'layout.sidebar_width':
      return raw === null ? null : Number(raw);
    case 'layout.summary_panel':
      return raw === null ? null : raw !== 'closed';
    case 'display.show_costs':
      return raw === null ? null : raw !== 'false';
    case 'dictation.microphone': {
      const viewer = raw ? (JSON.parse(raw) as { deviceId?: string }) : {};
      return viewer.deviceId ?? 'default';
    }
    default:
      if (store.field)
        return raw === null ? null : (JSON.parse(raw) as Record<string, unknown>)[store.field];
      return raw;
  }
}

/** Census 15's values for a type: every value, both ends, both truths; and one it refuses. */
const TEXT_VALUES: Record<string, unknown[]> = {
  'dictation.microphone': ['abcdefgh12345678', 'default'],
};
function valuesFor(id: string, type: WindowValueType): { good: unknown[]; bad: unknown } {
  switch (type.kind) {
    case 'enum':
      return { good: [...type.values], bad: 'not-a-value' };
    case 'bool':
      return { good: [true, false], bad: 'yes' };
    case 'int':
      return { good: [type.min, type.max], bad: type.max + 1 };
    case 'text': {
      const good = TEXT_VALUES[id];
      if (!good) throw new Error(`census 15 has no text values for ${id}`);
      return { good, bad: 'x' };
    }
    case 'shortcut':
      return { good: ['CommandOrControl+Shift+D', null], bad: 'Hyper+K' };
  }
}

const same = (left: unknown, right: unknown) =>
  JSON.stringify(left ?? null) === JSON.stringify(right ?? null);

describe('window and main settings applied live in two windows (agent-settings S4)', () => {
  let browser: Browser | null = null;
  let script = '';
  let frameHtml = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found (Playwright’s or Google Chrome): skipping the live settings tests.'
      );
      return;
    }
    const bundle = await build({
      stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
      bundle: true,
      write: false,
      format: 'iife',
      jsx: 'automatic',
      platform: 'browser',
      define: {
        'process.env.NODE_ENV': '"production"',
        'import.meta.env': JSON.stringify({ MODE: 'production', DEV: false, PROD: true }),
      },
      loader: {
        '.css': 'empty',
        '.svg': 'dataurl',
        '.png': 'dataurl',
        '.woff': 'empty',
        '.woff2': 'empty',
        '.ttf': 'empty',
      },
      logLevel: 'silent',
      plugins: [
        {
          // Vite's `?url` asset imports (the dictation worklet): any address will do here.
          name: 'asset-url',
          setup(plugin) {
            plugin.onResolve({ filter: /\?url/ }, (args) => ({
              path: args.path,
              namespace: 'asset-url',
            }));
            plugin.onLoad({ filter: /.*/, namespace: 'asset-url' }, () => ({
              contents: "export default 'about:blank';",
              loader: 'js',
            }));
          },
        },
      ],
    });
    script = bundle.outputFiles[0].text;
    frameHtml = `<!doctype html><html class="light"><head><style>${familyCss()}</style></head><body><div id="root"></div><script src="/bundle.js"></script></body></html>`;
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  /** Two frames of one origin under a top page that is the main-process stub. */
  async function open(): Promise<{ page: Page; a: Frame; b: Frame }> {
    const page = await browser!.newPage();
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.stack ?? error.message));
    await page.route('**/*', (route) => route.abort());
    await page.route(`${ORIGIN}/**`, (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path === '/bundle.js') {
        return route.fulfill({ contentType: 'text/javascript', body: script });
      }
      if (path === '/frame.html')
        return route.fulfill({ contentType: 'text/html', body: frameHtml });
      return route.fulfill({
        contentType: 'text/html',
        body: `<!doctype html><html><head><script>${MAIN_STUB}</script></head><body>
          <iframe name="a" src="/frame.html" width="900" height="300"></iframe>
          <iframe name="b" src="/frame.html" width="900" height="300"></iframe></body></html>`,
      });
    });
    await page.goto(`${ORIGIN}/`);
    const a = page.frame({ name: 'a' });
    const b = page.frame({ name: 'b' });
    if (!a || !b) throw new Error('the two frames did not load');
    for (const frame of [a, b]) {
      await frame.waitForSelector('#probe[data-ready="true"]', { state: 'attached' });
      // A reload would drop this, so a row that "changed the window" by reloading it fails.
      await frame.evaluate(() => {
        (window as unknown as LiveWindow).__marker = 'loaded once';
      });
    }
    expect(errors).toEqual([]);
    return { page, a, b };
  }

  it('lands one event carrying dark and Alma Mater in both frames, and no applier broadcasts', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a, b } = await open();
    try {
      const mode = delta('appearance.theme', 'dark');
      const palette = delta('appearance.palette', 'alma-mater');
      // Every window receives the same poll, in the same tick.
      const [inA, inB] = await Promise.all([
        deliver(a, [mode, palette]),
        deliver(b, [mode, palette]),
      ]);
      for (const answers of [inA, inB]) {
        expect(answers.skipped).toEqual([]);
        expect(answers.applied.map((answer) => answer.after)).toEqual(['dark', 'alma-mater']);
      }
      const accent = almaMaterDarkAccent();
      for (const frame of [a, b]) {
        await expect
          .poll(() => probe(frame))
          .toMatchObject({
            dark: 'true',
            theme: 'alma-mater',
            accent,
            mode: 'dark',
            family: 'alma-mater',
          });
      }
      expect(
        await page.evaluate(() => (window as unknown as LiveWindow).__main.broadcasts)
      ).toEqual([]);
    } finally {
      await page.close();
    }
  });

  it('broadcasts the pair a person chose with two quick clicks on the real controls', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a, b } = await open();
    try {
      // Both clicks in one task, with no render between them.
      await a.evaluate(() => {
        (document.querySelector('[data-testid="dark-mode-button"]') as HTMLElement).click();
        (
          document.querySelector('[data-testid="theme-family-alma-mater-button"]') as HTMLElement
        ).click();
      });
      const broadcasts = await page.evaluate(
        () => (window as unknown as LiveWindow).__main.broadcasts
      );
      expect(broadcasts.map(({ theme, themeFamily }) => [theme, themeFamily])).toEqual([
        ['dark', 'parchment'],
        ['dark', 'alma-mater'],
      ]);
      for (const frame of [a, b]) {
        await expect.poll(() => probe(frame)).toMatchObject({ dark: 'true', theme: 'alma-mater' });
      }
    } finally {
      await page.close();
    }
  });

  it('sets large text in both frames', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a, b } = await open();
    try {
      const large = delta('appearance.text_size', 'large');
      await Promise.all([deliver(a, [large]), deliver(b, [large])]);
      for (const frame of [a, b]) {
        await expect.poll(() => probe(frame)).toMatchObject({ fontScale: '1.15' });
      }
    } finally {
      await page.close();
    }
  });

  it('changes each layout row in both frames with no reload', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a, b } = await open();
    try {
      const rows = [
        delta('layout.sidebar_width', 300),
        delta('layout.sidebar_open', false),
        delta('layout.chat_list_group', 'folder'),
        delta('layout.chat_list_sort', 'name'),
        delta('layout.summary_panel', false),
        delta('layout.home_usage_range', '7d'),
      ];
      await Promise.all([deliver(a, rows), deliver(b, rows)]);
      for (const frame of [a, b]) {
        await expect
          .poll(() => probe(frame))
          .toMatchObject({
            sidebarWidth: '300px',
            sidebar: 'collapsed',
            group: 'folder',
            sort: 'name',
            rail: 'closed',
            range: '7d',
            marker: 'loaded once',
          });
      }
    } finally {
      await page.close();
    }
  });

  it('applies nothing from a delta past its expiry', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a } = await open();
    try {
      const now = Date.now();
      const late = delta('appearance.theme', 'dark', { expiresAtMs: now - 1 });
      const answers = await deliver(a, [late], now);
      expect(answers).toEqual({ applied: [], skipped: [] });
      expect(await probe(a)).toMatchObject({ dark: 'false', mode: 'system' });
      expect(await a.evaluate(() => (window as unknown as LiveWindow).__reports)).toEqual([]);
    } finally {
      await page.close();
    }
  });

  it('writes main once for a change both frames apply', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a, b } = await open();
    try {
      const awake = delta('general.prevent_sleep', true);
      await Promise.all([deliver(a, [awake]), deliver(b, [awake])]);
      const writes = await page.evaluate(() => (window as unknown as LiveWindow).__main.writes);
      expect(writes).toEqual([{ channel: 'wakelock', value: true, changeId: awake.changeId }]);
    } finally {
      await page.close();
    }
  });

  // Census 15 (`every_entry_round_trips`), the window and main half.
  it('round-trips every value of every window-owned and main-owned setting', async (ctx) => {
    if (!browser) return ctx.skip();
    const { page, a } = await open();
    const checked: string[] = [];
    try {
      for (const [id, spec] of Object.entries(WINDOW_SETTINGS) as [
        SettingId,
        (typeof WINDOW_SETTINGS)[keyof typeof WINDOW_SETTINGS],
      ][]) {
        const sessionId = spec.scope === 'chat' ? CHAT : undefined;
        if (spec.refuse) {
          // Held, or the person's alone: a window refuses it and its store keeps its value.
          if (!spec.type) continue;
          const { good } = valuesFor(id, spec.type);
          const before = await stored(page, a, id);
          const answers = await deliver(a, [delta(id, good[1])]);
          expect(
            answers.skipped.map((skip) => skip.reason),
            id
          ).toEqual(['refused']);
          expect(await stored(page, a, id), id).toEqual(before);
          continue;
        }
        if (!spec.type) throw new Error(`${id} has no type and is not refused`);
        const { good, bad } = valuesFor(id, spec.type);
        const current = await a.evaluate(
          ([name, chat]) => (window as unknown as LiveWindow).__read(name, chat),
          [id, sessionId] as const
        );
        // The value the window holds goes last, so every delivery is a change.
        const order = [
          ...good.filter((value) => !same(value, current)),
          ...good.filter((value) => same(value, current)),
        ];
        let before = current;
        for (const value of order) {
          const change = delta(id, value);
          const answers = await deliver(a, [change]);
          expect(answers, `${id} = ${JSON.stringify(value)}`).toEqual({
            applied: [{ changeId: change.changeId, before, after: value }],
            skipped: [],
          });
          if (spec.reportable) {
            const snapshot = await a.evaluate(() => (window as unknown as LiveWindow).__snapshot());
            expect(snapshot[id], `${id} in the snapshot`).toEqual(value);
          }
          expect(await stored(page, a, id), `${id} in its store`).toEqual(value);
          before = value;
        }
        const refused = await deliver(a, [delta(id, bad)]);
        expect(refused, `${id} = ${JSON.stringify(bad)}`).toEqual({ applied: [], skipped: [] });
        expect(await stored(page, a, id), `${id} after a value outside its type`).toEqual(before);
        checked.push(id);
      }
      // Every settable entry was round-tripped, not just the first few.
      expect(checked).toEqual(
        Object.entries(WINDOW_SETTINGS)
          .filter(([, spec]) => !spec.refuse)
          .map(([id]) => id)
      );
      expect(checked.length).toBeGreaterThan(20);
    } finally {
      await page.close();
    }
  }, 60_000);
});
