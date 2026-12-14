/**
 * Census 12 of the agent settings design: every control in Settings and on the Models page, which
 * holds the rows Settings' Models tab gave up, is a registry setting or says why it is not.
 *
 * Three halves:
 *
 * 1. **Rendered.** The real `SettingsView` is rendered with Advanced both closed and open, and the real `ModelsView` on its
 *    Local and Public tabs, once per platform (`darwin`, `win32`, `linux`) and on the browser
 *    surface, with Show costs on and off, twice over:
 *    - with the daemon refused (as on CI with nothing listening), so the offline and loading
 *      variants of each row are held too;
 *    - against a census daemon (`test/settingsCensusDaemon.ts`) that answers every route the two
 *      read, with dictation history kept and not kept (the only history setting whose rows change
 *      with it), a managed policy in force and not (the managed lock on the dictation rows; the
 *      served page's provider controls are host managed there too), the external server on and a
 *      Chrome import recorded, so the rows drawn only from daemon and main answers (the Models
 *      page's rows, Speech models, dictation, dictionary and history, usage limits, privacy,
 *      memory, the Configuration editor, Remove imported data) render.
 *    Every dialog or panel a row opens is opened against the census daemon (Permission rules and
 *    one extension's tool rules, the Configuration editor, the Project hints editor, Copilot Check
 *    setup, Remove imported data; on the Models page, Switch models, Check all, a provider's setup,
 *    a custom provider, a decision model's install, a local model's details, and the speech model
 *    install and remove confirmations); an opener that is missing or disabled fails, and so does
 *    one that opens nothing, so this half cannot pass by opening nothing.
 *    Every interactive control (switch, radio, slider, select, combobox, checkbox, text field,
 *    pressed button) must sit inside an element carrying `data-setting-id` equal to a registry id,
 *    or `data-setting-exempt` with a reason.
 * 2. **Covered.** Every registry entry that names a section is seen rendered with its id
 *    in at least one case or dialog, unless `NOT_DRAWN` says why no control of its own draws it;
 *    a `NOT_DRAWN` id that is seen fails, so the list cannot go stale. This is what makes a census
 *    that renders too little fail.
 * 3. **Static.** Every `<SettingRow>` and every `<ModalShell>` under `components/settings/**` and
 *    `components/models/**` (and the serve update rows) carries one of the two attributes in its opening tag, and every literal
 *    `data-setting-id` in the renderer is a registry id. The `SettingId` type also makes a typed
 *    literal on `SettingRow` fail `tsc`.
 */
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CapabilityDefault,
  PAGE_CAPABILITIES,
} from '../components/settings/capabilities/CapabilitiesSection';
import ModelsView from '../components/models/ModelsView';
import { decisionModelsCopy, modelsPageCopy } from '../components/models/copy';
import SettingsView from '../components/settings/SettingsView';
import { MemoryRouter } from 'react-router-dom';
import { ConfigProvider } from '../components/ConfigContext';
import { ModelAndProviderProvider } from '../components/ModelAndProviderContext';
import { ThemeProvider } from '../contexts/ThemeContext';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';
import { resetDictationApiForTests } from '../components/dictation/dictationApi';
import { resetDictationStoreForTests } from '../components/dictation/dictationStore';
import { resetFnKeyStoreForTests } from '../components/dictation/fnKeyStore';
import { resetSharedOriginNoticeForTests } from '../components/dictation/sharedOriginGate';
import { resetDictionaryStoreForTests } from '../components/dictionary/useDictionary';
import { resetHistoryStoreForTests } from '../components/dictionary/useDictationHistory';
import { resetSuggestionScanForTests } from '../components/dictionary/useSuggestionScan';
import { resetLlamaServerStoreForTests } from '../components/settings/models/llamaServerStore';
import { resetSpeechModelsForTests } from '../components/settings/models/speechModelStore';
import { resetChromeImportStatusForTests } from '../components/browser/chromeImport/useChromeImportStatus';
import { CHROME_IMPORT_COPY } from '../components/browser/chromeImport/copy';
import type { ChromeImportStatus } from '../browser/types';
import { approvalsCopy, projectCopy } from '../components/settings/chat/copy';
import { configCopy } from '../components/settings/config/copy';
import {
  defaultModelCopy,
  localModelsCopy,
  speechModelsCopy,
} from '../components/settings/models/copy';
import { catalogCopy } from '../components/settings/providers/copy';
import { copilotSetupCopy } from '../components/copilot/copy';
import { COPILOT_SETUP_PANEL_ID } from '../components/copilot/CopilotSetup';
import { censusDaemon, type CensusDaemonState } from '../test/settingsCensusDaemon';
import { isSettingId, SETTINGS_REGISTRY, SETTING_IDS, type SettingId } from './registry.generated';

const here = dirname(fileURLToPath(import.meta.url));
const SRC = resolve(here, '..');

const CONTROL_SELECTOR = [
  '[role="switch"]',
  '[role="radio"]',
  '[role="slider"]',
  '[role="combobox"]',
  '[role="checkbox"]',
  '[role="spinbutton"]',
  'select',
  'input:not([type="hidden"])',
  'textarea',
  'button[aria-pressed]',
].join(', ');

/** Every interactive control in the document with no registry id or exemption around it. */
function unannotatedControls(): string[] {
  const problems: string[] = [];
  for (const control of document.querySelectorAll<HTMLElement>(CONTROL_SELECTOR)) {
    const holder = control.closest<HTMLElement>('[data-setting-id], [data-setting-exempt]');
    const name =
      control.getAttribute('aria-label') ??
      control.getAttribute('aria-labelledby') ??
      control.getAttribute('name') ??
      control.id ??
      '';
    const what = `${control.tagName.toLowerCase()}[role=${control.getAttribute('role') ?? ''}] ${name}`;
    if (!holder) {
      const row = control.closest('[data-slot="setting-row"]');
      const label = row?.querySelector('label')?.textContent ?? '';
      problems.push(`no registry id: ${what}${label ? ` in row "${label}"` : ''}`);
      continue;
    }
    const id = holder.getAttribute('data-setting-id');
    if (id !== null && !isSettingId(id)) problems.push(`unknown registry id ${id}: ${what}`);
    if (id === null && !holder.getAttribute('data-setting-exempt')?.trim()) {
      problems.push(`empty exemption: ${what}`);
    }
  }
  return problems;
}

/** Every annotated element, so a test can see that annotations rendered at all. */
function annotatedIds(): string[] {
  return [...document.querySelectorAll('[data-setting-id]')].map(
    (element) => element.getAttribute('data-setting-id') ?? ''
  );
}

/**
 * What any bridge call answers: something to await (the answer) that is also a function, because a
 * listener's subscription returns its unsubscribe and React calls that as an effect's clean-up.
 */
function answerOf(value: unknown) {
  const answer = () => Promise.resolve(value);
  return Object.assign(() => {}, {
    then: (ok?: (result: unknown) => unknown, fail?: (error: unknown) => unknown) =>
      answer().then(ok, fail),
    catch: (fail?: (error: unknown) => unknown) => answer().catch(fail),
    finally: (done?: () => void) => answer().finally(done),
  });
}

/** A bridge member: callable, and an object of further members (`electron.chromeImport.status`). */
function member(answers: Record<string, unknown>, name: string): unknown {
  return new Proxy(
    vi.fn(() => answerOf(answers[name])),
    {
      get(target, property, receiver) {
        if (typeof property !== 'string' || property === 'then') return undefined;
        if (property in target) return Reflect.get(target, property, receiver);
        return member(answers, `${name}.${property}`);
      },
    }
  );
}

/** One Chrome import main has recorded, so its Remove imported data row renders. */
const CHROME_IMPORTS: ChromeImportStatus = {
  available: true,
  offerFirstUse: false,
  loginsSupported: true,
  asksForKeyAccess: true,
  imports: [
    {
      id: 'import-1',
      profileName: 'Person 1',
      importedAt: Date.UTC(2026, 10, 19, 12),
      logins: 'imported',
      cookies: 120,
      cookieSites: 14,
      skipped: 0,
      failed: 0,
      bookmarks: 40,
      history: null,
      settings: null,
    },
  ],
};

/**
 * An Electron bridge with the platform given. Offline, every method answers "nothing"; online, the
 * main process answers as a configured app does (the external server on, the dictation shortcut,
 * fn key and Type into the app you are using available, a Chrome import recorded), so their rows
 * render.
 */
function electronFor(platform: string, online: boolean) {
  const answers: Record<string, unknown> = {
    getSettings: online
      ? {
          externalBiorouterd: {
            enabled: true,
            url: 'https://biorouter.example.org',
            secret: '',
            userActionKey: '',
          },
        }
      : {},
    getMenuBarIconState: true,
    getDockIconState: true,
    getWakelockState: false,
    getSpellcheckState: true,
    getVersion: '0.0.0-test',
    ...(online
      ? {
          getSecretKey: 'census-secret',
          dictationMicStatus: 'granted',
          dictationAnywhereGet: {
            enabled: true,
            shortcut: 'CommandOrControl+Shift+Space',
            disclosureShown: true,
            tray: true,
            gnomeWayland: false,
            captureAllowed: true,
            capturePolicyReason: 'MSG-POLICY',
          },
          dictationFnGet: {
            settings: {
              enabled: platform === 'darwin',
              otherApps: true,
              combination: 'automatic',
              modifier: 'option',
            },
            status: {
              supported: platform === 'darwin',
              active: true,
              permission: 'granted',
              listening: true,
              fnUsage: 2,
              failed: false,
              collidingApp: null,
            },
            anywhereOn: true,
          },
          dictationInsertGet: { supported: true, enabled: true, allowed: true },
          'browserImport.status': CHROME_IMPORTS,
        }
      : {}),
  };
  return new Proxy(
    {},
    {
      get(_target, property) {
        if (property === 'platform') return platform;
        if (typeof property !== 'string' || property === 'then') return undefined;
        return member(answers, property);
      },
    }
  );
}

async function settle() {
  for (let round = 0; round < 6; round++) {
    await act(async () => {
      await new Promise((resolveTick) => setTimeout(resolveTick, 0));
    });
  }
}

/**
 * Render Settings, the defaults in page headers, and the Models page as a link opens it. The page
 * opens on the tab of the provider in use (Public, for the census daemon's), and on Local with the
 * downloaded models shown for a link to them.
 */
const PAGES = [
  'chat',
  'advanced',
  'pageDefaults',
  '/models',
  '/models?section=localModels',
] as const;
type Page = (typeof PAGES)[number];

/** The page inside the providers the app mounts it in. */
function renderPage(page: Page) {
  return render(
    <ThemeProvider>
      <ConfigProvider>
        <ModelAndProviderProvider>
          <MemoryRouter initialEntries={[page.startsWith('/') ? page : '/settings']}>
            {page === 'pageDefaults' ? (
              PAGE_CAPABILITIES.filter((key) => key !== 'decisions' && key !== 'models').map(
                (key) => <CapabilityDefault key={key} capability={key} />
              )
            ) : page.startsWith('/') ? (
              <ModelsView />
            ) : (
              <SettingsView onClose={() => {}} setView={() => {}} viewOptions={{ section: page }} />
            )}
          </MemoryRouter>
        </ModelAndProviderProvider>
      </ConfigProvider>
    </ThemeProvider>
  );
}

function resetStores() {
  resetDictationApiForTests();
  resetDictationStoreForTests();
  resetSpeechModelsForTests();
  resetFnKeyStoreForTests();
  resetSharedOriginNoticeForTests();
  resetDictionaryStoreForTests();
  resetHistoryStoreForTests();
  resetSuggestionScanForTests();
  resetLlamaServerStoreForTests();
  resetChromeImportStatusForTests();
}

interface CensusCase {
  name: string;
  platform: string;
  browser: boolean;
  costs: boolean;
  /** `null`: the daemon refuses every request, as on CI. */
  daemon: CensusDaemonState | null;
}

/** Set the stage for one case: the bridge, the surface, Show costs and the daemon. */
function stage(census: CensusCase) {
  Object.assign(window, { electron: electronFor(census.platform, census.daemon !== null) });
  if (census.browser) document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
  localStorage.setItem('show_pricing', String(census.costs));
  if (census.daemon) {
    // The daemon's address, as the desktop's main process hands it to the renderer; the dictation
    // routes build their URLs from it.
    Object.assign(window, {
      appConfig: {
        get: vi.fn((key: string) =>
          key === 'BIOROUTER_API_HOST' ? 'http://localhost' : undefined
        ),
        getAll: vi.fn(() => ({ BIOROUTER_API_HOST: 'http://localhost' })),
      },
    });
    const daemon = censusDaemon(census.daemon);
    vi.stubGlobal('fetch', daemon.fetch);
    return daemon;
  }
  return null;
}

const OFFLINE: CensusCase[] = [
  { name: 'darwin, offline', platform: 'darwin', browser: false, costs: true, daemon: null },
  {
    name: 'darwin, offline, costs off',
    platform: 'darwin',
    browser: false,
    costs: false,
    daemon: null,
  },
  { name: 'win32, offline', platform: 'win32', browser: false, costs: true, daemon: null },
  { name: 'linux, offline', platform: 'linux', browser: false, costs: true, daemon: null },
  { name: 'browser, offline', platform: 'darwin', browser: true, costs: true, daemon: null },
];

const ONLINE: CensusCase[] = [
  {
    name: 'darwin, history kept',
    platform: 'darwin',
    browser: false,
    costs: true,
    daemon: { history: true, managed: false },
  },
  {
    name: 'darwin, history off, managed, costs off',
    platform: 'darwin',
    browser: false,
    costs: false,
    daemon: { history: false, managed: true },
  },
  {
    name: 'win32, history kept',
    platform: 'win32',
    browser: false,
    costs: true,
    daemon: { history: true, managed: false },
  },
  {
    name: 'linux, history off, managed',
    platform: 'linux',
    browser: false,
    costs: true,
    daemon: { history: false, managed: true },
  },
  {
    name: 'browser, history kept',
    platform: 'darwin',
    browser: true,
    costs: true,
    daemon: { history: true, managed: false },
  },
];

/** What a rendered case found: unannotated controls, and every registry id it drew. */
interface Finding {
  problems: string[];
  seen: Set<string>;
}

const findings = new Map<string, Finding>();

async function renderCase(census: CensusCase): Promise<Finding> {
  stage(census);
  const problems: string[] = [];
  const seen = new Set<string>();
  for (const page of PAGES) {
    renderPage(page);
    await settle();
    for (const problem of unannotatedControls()) problems.push(`${page}: ${problem}`);
    for (const id of annotatedIds()) seen.add(id);
    cleanup();
  }
  const finding = { problems, seen };
  findings.set(census.name, finding);
  return finding;
}

type User = ReturnType<typeof userEvent.setup>;

/** A dialog or panel a row opens: its page, how a person opens it, and what appears. */
interface CensusDialog {
  name: string;
  page: Page;
  open: (user: User) => Promise<void>;
  /** What must appear once it is open; a dialog by default. */
  opens?: string;
}

/** Click the enabled button named `name`; a missing or disabled opener fails the dialog. */
async function press(user: User, name: string | RegExp) {
  const opener = await screen.findByRole('button', { name });
  expect(opener, `the opener ${String(name)} should be enabled`).toBeEnabled();
  expect(opener, `the opener ${String(name)} should be enabled`).not.toHaveAttribute(
    'aria-disabled',
    'true'
  );
  await user.click(opener);
}

/** Open the row menu named `menu` and choose `item`, as a person does. */
async function choose(user: User, menu: string, item: string) {
  await press(user, menu);
  await user.click(await screen.findByRole('menuitem', { name: item }));
}

const DIALOGS: CensusDialog[] = [
  {
    name: 'Permission rules',
    page: 'advanced',
    open: (user) => press(user, approvalsCopy.editToolPermissions),
  },
  {
    name: "Developer's tool rules",
    page: 'advanced',
    open: async (user) => {
      await press(user, approvalsCopy.editToolPermissions);
      await press(user, 'Developer');
    },
  },
  {
    name: 'Switch models',
    page: '/models',
    open: (user) => press(user, defaultModelCopy.changeName),
  },
  {
    name: 'Check all',
    page: '/models',
    open: (user) => press(user, modelsPageCopy.checkAll),
    opens: '[data-testid="models-check-all-popover"]',
  },
  {
    name: 'custom provider',
    page: '/models',
    open: (user) => choose(user, modelsPageCopy.more, modelsPageCopy.addCustomProvider),
  },
  {
    name: "a provider's setup",
    page: '/models',
    open: (user) => press(user, catalogCopy.configureRow('Anthropic')),
  },
  {
    name: "a decision model's install",
    page: '/models',
    open: (user) => press(user, decisionModelsCopy.installName),
    opens: '[data-testid="models-decision-install-panel"]',
  },
  {
    name: "a local model's details",
    page: '/models?section=localModels',
    open: (user) => choose(user, localModelsCopy.more('Qwen3.8 27B'), localModelsCopy.viewInfo),
  },
  {
    name: 'the speech model install confirmation',
    page: '/models',
    open: (user) => press(user, `${speechModelsCopy.install} Whisper large-v3 turbo`),
  },
  {
    name: 'the speech model remove confirmation',
    page: '/models',
    open: (user) =>
      choose(user, speechModelsCopy.more('Whisper small.en (Light)'), speechModelsCopy.remove),
  },
  {
    name: 'Configuration editor',
    page: 'advanced',
    open: (user) => press(user, configCopy.editName),
  },
  {
    name: 'Project hints editor',
    page: 'advanced',
    open: (user) => press(user, projectCopy.editHints),
  },
  {
    name: 'Copilot Check setup',
    page: 'advanced',
    open: (user) => press(user, copilotSetupCopy.check),
    opens: `#${COPILOT_SETUP_PANEL_ID}`,
  },
  {
    name: 'Remove imported data',
    page: 'advanced',
    open: (user) => press(user, CHROME_IMPORT_COPY.removeNamed('Person 1')),
  },
];

const DIALOG_STATE: CensusCase = {
  name: 'dialogs',
  platform: 'darwin',
  browser: false,
  costs: true,
  daemon: { history: true, managed: false },
};

async function renderDialog(dialog: CensusDialog): Promise<Finding> {
  stage(DIALOG_STATE);
  const user = userEvent.setup();
  renderPage(dialog.page);
  await settle();
  await dialog.open(user);
  await settle();
  const opened = document.querySelectorAll(dialog.opens ?? '[role="dialog"], [role="alertdialog"]');
  expect(opened.length, `${dialog.name} should open`).toBeGreaterThan(0);
  const problems = unannotatedControls().map((problem) => `${dialog.name}: ${problem}`);
  const seen = new Set(annotatedIds());
  cleanup();
  const finding = { problems, seen };
  findings.set(`dialog: ${dialog.name}`, finding);
  return finding;
}

/**
 * Registry entries that name a section but that no control of their own draws, with the
 * reason. Each is read and changed through the settings tools; its section is where the agent
 * points a person who asks where it lives.
 */
const NOT_DRAWN: Partial<Record<SettingId, string>> = {
  'approvals.smart_permission':
    "Smart mode's per-tool rules have no control: Permission rules edits the tool family only.",
  'approvals.max_tool_calls':
    'No control in Approvals (inventory F9): set from a chat, or in the Configuration editor once the key is in the file.',
  'approvals.reply_budget_seconds':
    'No control in Approvals (inventory F9): set from a chat, or in the Configuration editor once the key is in the file.',
  'approvals.reply_budget_tokens':
    'No control in Approvals (inventory F9): set from a chat, or in the Configuration editor once the key is in the file.',
  'approvals.reply_budget_usd':
    'No control in Approvals (inventory F9): set from a chat, or in the Configuration editor once the key is in the file.',
  'safety.client_certificate_private':
    'The Configuration editor hides every key with _KEY in its name, so its file is set from a chat.',
  'dictation.noise_reduction':
    'A field of the dictation viewer record with no control anywhere; set from a chat only.',
  'dictation.floating_button':
    'A field of the dictation viewer record with no control anywhere; set from a chat only.',
  'privacy.mixing':
    "No control of its own: the operating system's confirmation sets it, and the Configuration editor shows it read-only.",
  'privacy.disclosure_acknowledgement':
    'Given in the first-run disclosure, not in Settings; Privacy shows the statement it acknowledges.',
  'elsewhere.privacy_notice':
    'The first-run notice, shown once before Settings exists; Privacy holds what it says.',
  'elsewhere.model_options':
    'Configuration keys with no control of their own; the Configuration editor, the elsewhere.configuration_editor control, edits them.',
};

/** The stage every case starts from: no daemon, no layout, no surface, no stored preference. */
function baseStage() {
  cleanup();
  resetStores();
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.biorouterSurface;
  localStorage.clear();
  // CI's daemon: nothing listens, so every request is refused. Stubbed here so the suite's network
  // guard does not count the refusals this census expects; an online case replaces it.
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => {
      throw new TypeError('offline in the settings census');
    })
  );
  Element.prototype.scrollIntoView = vi.fn();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Object.assign(window, {
    appConfig: { get: vi.fn(() => undefined), getAll: vi.fn(() => ({})) },
  });
}

beforeEach(baseStage);

afterEach(() => {
  cleanup();
  resetStores();
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.biorouterSurface;
  localStorage.clear();
});

describe('every Settings control is in the registry', () => {
  it.each(OFFLINE)('$name, every page', async (census) => {
    const { problems, seen } = await renderCase(census);
    expect(problems).toEqual([]);
    // The instrument: the rows that render without a daemon are annotated, so a census that
    // found no controls at all could not pass.
    for (const id of ['approvals.mode', 'appearance.theme', 'elsewhere.default_model']) {
      expect(seen, `${id} should render (${census.name})`).toContain(id);
    }
  });

  it.each(ONLINE)('$name, every page, against the census daemon', async (census) => {
    const { problems } = await renderCase(census);
    expect(problems).toEqual([]);
  });

  it.each(DIALOGS)('the $name dialog', async (dialog) => {
    const { problems } = await renderDialog(dialog);
    expect(problems).toEqual([]);
  });

  it('every registry entry a Settings control draws is rendered', async () => {
    // Cases a filtered run skipped are rendered now, so this test stands on its own.
    for (const census of [...OFFLINE, ...ONLINE]) {
      if (!findings.has(census.name)) await renderCase(census);
      baseStage();
    }
    for (const dialog of DIALOGS) {
      if (!findings.has(`dialog: ${dialog.name}`)) await renderDialog(dialog);
      baseStage();
    }
    const seen = new Set<string>();
    for (const finding of findings.values()) for (const id of finding.seen) seen.add(id);

    const shown = SETTING_IDS.filter((id) => SETTINGS_REGISTRY[id].section !== undefined);
    const missing = shown.filter((id) => !seen.has(id) && NOT_DRAWN[id] === undefined);
    expect(missing, 'shown in a section but never rendered with its id').toEqual([]);
    const stale = Object.keys(NOT_DRAWN).filter((id) => seen.has(id));
    expect(stale, 'NOT_DRAWN ids that a control does draw').toEqual([]);
    const unshown = Object.keys(NOT_DRAWN).filter(
      (id) => !isSettingId(id) || SETTINGS_REGISTRY[id].section === undefined
    );
    expect(unshown, 'NOT_DRAWN ids that name no section').toEqual([]);
  });

  it('flags a control with no registry id around it', () => {
    const { unmount } = render(
      <div>
        <div data-setting-id="appearance.theme">
          <input aria-label="fine" />
        </div>
        <div data-setting-id="appearance.font">
          <input aria-label="unknown" />
        </div>
        <button type="button" aria-pressed="true">
          bare
        </button>
      </div>
    );
    const problems = unannotatedControls();
    unmount();
    expect(problems).toHaveLength(2);
    expect(problems.join('\n')).toContain('unknown registry id appearance.font');
    expect(problems.join('\n')).toContain('no registry id: button');
  });
});

function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      if (['api', 'test', '__mocks__'].includes(name)) continue;
      walk(path, out);
    } else if (/\.tsx?$/.test(name) && !/\.(test|spec)\./.test(name)) {
      out.push(path);
    }
  }
  return out;
}

describe('every Settings row names its registry id in its source', () => {
  const settingsFiles = [
    ...walk(join(SRC, 'components/settings')),
    ...walk(join(SRC, 'components/models')),
    join(SRC, 'components/serveUpdate/ServeUpdateEntryPoints.tsx'),
  ];

  it('every <SettingRow> and <ModalShell> in Settings and on the Models page carries one', () => {
    const missing: string[] = [];
    for (const path of settingsFiles) {
      const text = readFileSync(path, 'utf8');
      for (const match of text.matchAll(/<(SettingRow|ModalShell)\b/g)) {
        const close = text.indexOf('>', match.index);
        // The opening tag ends at the first `>` that is not inside an arrow or a JSX expression;
        // a `data-setting-*` attribute is written before any child, so the head is enough.
        const head = text.slice(match.index, close + 1 + 400);
        const tagEnd = head.search(/\n\s*>|\/>|>\s*\n/);
        const tag = tagEnd > 0 ? head.slice(0, tagEnd) : head;
        if (!/data-setting-(id|exempt)/.test(tag)) {
          const line = text.slice(0, match.index).split('\n').length;
          missing.push(`${relative(SRC, path)}:${line} <${match[1]}>`);
        }
      }
    }
    expect(missing).toEqual([]);
  });

  it('every literal data-setting-id in the renderer is a registry id', () => {
    const unknown: string[] = [];
    for (const path of walk(SRC)) {
      const text = readFileSync(path, 'utf8');
      // `data-setting-id="…"`, and every quoted id inside `data-setting-id={…}`.
      for (const match of text.matchAll(/data-setting-id=(?:"([^"]+)"|\{([^}]*)\})/g)) {
        const ids = match[1]
          ? [match[1]]
          : [...match[2].matchAll(/'([a-z_]+\.[a-z_]+)'/g)].map((m) => m[1]);
        for (const id of ids) if (!isSettingId(id)) unknown.push(`${relative(SRC, path)}: ${id}`);
      }
    }
    expect(unknown).toEqual([]);
  });
});
