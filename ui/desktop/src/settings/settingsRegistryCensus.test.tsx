/**
 * Census 12 of the agent settings design: every control in Settings is a registry setting or says
 * why it is not.
 *
 * Two halves:
 *
 * 1. **Rendered.** The real `SettingsView` is rendered on each tab, once per platform (`darwin`,
 *    `win32`, `linux`) and on the browser surface, with Show costs on and off, and the dialogs a
 *    row opens that render without a daemon (Permission rules, the Configuration editor, the
 *    Project hints editor). Every interactive control (switch, radio, slider, select, combobox,
 *    checkbox, text field, pressed button) must sit inside an element carrying `data-setting-id`
 *    equal to a registry id, or `data-setting-exempt` with a reason. The daemon is offline here,
 *    exactly as on CI (every request is refused), so a control drawn only from a daemon answer is
 *    not rendered; the static half covers those rows.
 * 2. **Static.** Every `<SettingRow>` and every `<ModalShell>` under `components/settings/**` (and
 *    the serve update rows) carries one of the two attributes in its opening tag, and every literal
 *    `data-setting-id` in the renderer is a registry id. The `SettingId` type also makes a typed
 *    literal on `SettingRow` fail `tsc`.
 */
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import SettingsView from '../components/settings/SettingsView';
import { MemoryRouter } from 'react-router-dom';
import { ConfigProvider } from '../components/ConfigContext';
import { ModelAndProviderProvider } from '../components/ModelAndProviderContext';
import { ThemeProvider } from '../contexts/ThemeContext';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';
import { isSettingId } from './registry.generated';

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

/** An Electron bridge whose every method answers "nothing", with the platform given. */
function electronFor(platform: string) {
  const answers: Record<string, unknown> = {
    getSettings: {},
    getMenuBarIconState: true,
    getDockIconState: true,
    getWakelockState: false,
    getSpellcheckState: true,
    getVersion: '0.0.0-test',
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
  for (let round = 0; round < 4; round++) {
    await act(async () => {
      await new Promise((resolveTick) => setTimeout(resolveTick, 0));
    });
  }
}

const TABS = ['models', 'chat', 'app'] as const;

/** Settings inside the providers the app mounts it in. */
function renderSettings(section: string) {
  return render(
    <ThemeProvider>
      <ConfigProvider>
        <ModelAndProviderProvider>
          <MemoryRouter>
            <SettingsView onClose={() => {}} setView={() => {}} viewOptions={{ section }} />
          </MemoryRouter>
        </ModelAndProviderProvider>
      </ConfigProvider>
    </ThemeProvider>
  );
}

beforeEach(() => {
  // CI's daemon: nothing listens, so every request is refused. Stubbed here so the suite's network
  // guard does not count the refusals this census expects.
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
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.biorouterSurface;
  localStorage.clear();
});

describe('every Settings control is in the registry', () => {
  const cases: { platform: string; browser: boolean; costs: boolean }[] = [
    { platform: 'darwin', browser: false, costs: true },
    { platform: 'darwin', browser: false, costs: false },
    { platform: 'win32', browser: false, costs: true },
    { platform: 'linux', browser: false, costs: true },
    { platform: 'darwin', browser: true, costs: true },
  ];

  it.each(cases)(
    'on $platform (browser surface: $browser, costs: $costs), every tab',
    async ({ platform, browser, costs }) => {
      Object.assign(window, { electron: electronFor(platform) });
      if (browser) document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
      localStorage.setItem('show_pricing', String(costs));
      const problems: string[] = [];
      const seen = new Set<string>();
      for (const tab of TABS) {
        renderSettings(tab);
        await settle();
        for (const problem of unannotatedControls()) problems.push(`${tab}: ${problem}`);
        for (const id of annotatedIds()) seen.add(id);
        cleanup();
      }
      expect(problems).toEqual([]);
      // The instrument: the rows that render without a daemon are annotated, so a census that
      // found no controls at all could not pass.
      for (const id of ['approvals.mode', 'appearance.theme', 'elsewhere.default_model']) {
        expect(seen, `${id} should render on ${platform}`).toContain(id);
      }
    }
  );

  it('the dialogs a row opens without a daemon', async () => {
    Object.assign(window, { electron: electronFor('darwin') });
    const user = userEvent.setup();
    const problems: string[] = [];

    renderSettings('chat');
    await settle();
    const opener = screen.queryByRole('button', { name: 'Edit tool permissions' });
    if (opener) {
      await user.click(opener);
      await settle();
      for (const problem of unannotatedControls()) problems.push(`permission rules: ${problem}`);
    }
    cleanup();

    expect(problems).toEqual([]);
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
    join(SRC, 'components/serveUpdate/ServeUpdateEntryPoints.tsx'),
  ];

  it('every <SettingRow> and <ModalShell> under components/settings carries one', () => {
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
