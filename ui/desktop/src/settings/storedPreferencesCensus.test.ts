// @vitest-environment node
/**
 * Census 13 of the agent settings design: every preference the desktop stores is a registry
 * entry or is left out here with a reason.
 *
 * A Node scan of `ui/desktop/src` (tests excluded) finds every `localStorage` and
 * `sessionStorage` key literal and key builder, every cookie name, every field of main's
 * `settings.json` type (`utils/settings.ts`) and every field of the `dictation/*.json` records main
 * writes. Each must be the store of a registry entry (`registry.generated.ts`) or appear in
 * {@link EXEMPT_STORE_KEYS} with its reason. Like the daemon's census 2, it is a completeness
 * check: a key assembled at run time from parts it cannot resolve is not found.
 */
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { SETTINGS_REGISTRY, SETTING_IDS } from './registry.generated';

const here = dirname(fileURLToPath(import.meta.url));
const SRC = resolve(here, '..');

/** Reasons a stored value is not a setting. */
const VIEW = 'view state';
const NOTICE = 'notice memory';
const CACHE = 'cache';
const NO_READER = 'no reader';

/**
 * Stored keys that are not registry entries. A key ending in `*` matches every key with that
 * prefix (a key builder). `settings.json:` and `dictation/<file>:` prefixes name main's fields.
 */
export const EXEMPT_STORE_KEYS: Readonly<Record<string, string>> = {
  // Written with a registered value, as part of it.
  use_system_theme: 'part of appearance.theme (System)',
  app_font_size: 'the retired name of appearance.text_size, migrated on read',
  // View state.
  'biorouter:library-folds': VIEW,
  'biorouter:settings-advanced': VIEW,
  'biorouter:sidebar-components-expanded': VIEW,
  'biorouter:sidebar-collapsed-folders': VIEW,
  'biorouter:sidebar-recents-expanded': VIEW,
  'biorouter:crew:collapsed-teams': VIEW,
  'biorouter:dictionary-tab': VIEW,
  'biorouter:dictionary-revealed': VIEW,
  'biorouter-greeting-arrived': VIEW,
  'biorouter.chatgroups.windowId': `${VIEW}: which window this is`,
  'biorouter-queue-interruption': `${VIEW}: a chat's message queue`,
  'biorouter-queue-paused': `${VIEW}: a chat's message queue`,
  'biorouter:serve-update-requested': `${VIEW}: an update in progress`,
  'biorouter-browser-file*': VIEW,
  'biorouter-browser-settings': `${VIEW}: the Biorouter Browser's own pane`,
  'crew*': `${VIEW}: Crew's own drafts and panes`,
  // Caches.
  'biorouter-chat-history': `${CACHE}: the composer's recent messages`,
  'biorouter-home-insights-v2': CACHE,
  'biorouter.extensions.loadFailures': CACHE,
  'biorouter.baam.privateExtensionKeys': CACHE,
  // Notice memory.
  'biorouter:settings-kept-icon': NOTICE,
  seenAnnouncementIds: NOTICE,
  'cli-install-dismissed': NOTICE,
  'biorouter:update-modal-dismissed-version': NOTICE,
  'biorouter-privacy-first-run-notice-ack': `${NOTICE}: elsewhere.privacy_notice points at it`,
  'biorouter.workspace.chatrecallSuggestionSeen': NOTICE,
  'biorouter:announced-extension-notices': NOTICE,
  'biorouter:dictation-shared-origin-v1': NOTICE,
  'biorouter:fn-alt-notice-shown': NOTICE,
  'biorouter:fn-conflict-shown': NOTICE,
  session_sharing_config: NO_READER,
};

/** Fields of main's records that are not registry entries. */
export const EXEMPT_MAIN_FIELDS: Readonly<Record<string, string>> = {
  'settings.json:envToggles.BIOROUTER_SERVER__MEMORY': NO_READER,
  'settings.json:envToggles.BIOROUTER_SERVER__COMPUTER_CONTROLLER': NO_READER,
  'settings.json:windowCanvasMode': `${CACHE}: the theme a renderer last showed`,
  'settings.json:themeFamily': `${CACHE}: the palette a renderer last showed`,
  'settings.json:themeFollowsSystem': `${CACHE}: whether the theme a renderer last showed follows the system`,
  'settings.json:dismissedFolderNotices': NOTICE,
  'dictation/anywhere.json:disclosureShown': NOTICE,
};

function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      if (['api', 'test', '__mocks__', 'node_modules'].includes(name)) continue;
      walk(path, out);
    } else if (/\.(ts|tsx)$/.test(name) && !/\.(test|spec)\.|\.d\.ts$/.test(name)) {
      if (name === 'registry.generated.ts') continue;
      out.push(path);
    }
  }
  return out;
}

const FILES = walk(SRC).map((path) => ({ path, text: readFileSync(path, 'utf8') }));

/**
 * Every `const NAME = '…'` (or a template with no placeholder), per file, and the exported ones by
 * name. A name resolves in its own file first, then to an exported constant of that name.
 */
const LOCAL = new Map<string, Map<string, Set<string>>>();
const EXPORTED = new Map<string, Set<string>>();
for (const { path, text } of FILES) {
  const re =
    /\b(export\s+)?const\s+([A-Za-z_$][\w$]*)\s*(?::\s*[^=]+?)?=\s*(['"`])((?:(?!\3)[^\\\n]|\\.)*)\3/g;
  const local = new Map<string, Set<string>>();
  for (const match of text.matchAll(re)) {
    const [, exported, name, quote, value] = match;
    if (quote === '`' && value.includes('${')) continue;
    if (!local.has(name)) local.set(name, new Set());
    local.get(name)!.add(value);
    if (exported) {
      if (!EXPORTED.has(name)) EXPORTED.set(name, new Set());
      EXPORTED.get(name)!.add(value);
    }
  }
  LOCAL.set(path, local);
}

function constantValues(name: string, path: string): string[] {
  return [...(LOCAL.get(path)?.get(name) ?? EXPORTED.get(name) ?? [])];
}

interface Found {
  key: string;
  /** A key builder: only the part before its first placeholder is known. */
  prefix: boolean;
  where: string;
}

/** What one storage call's first argument names, if the scan can tell. */
function resolveArg(expr: string, path: string): { key: string; prefix: boolean }[] {
  const arg = expr.trim();
  const literal = arg.match(/^(['"])(.*)\1$/);
  if (literal) return [{ key: literal[2], prefix: false }];
  if (arg.startsWith('`') && arg.endsWith('`')) {
    const body = arg.slice(1, -1);
    if (!body.includes('${')) return [{ key: body, prefix: false }];
    const lead = body.match(/^\$\{\s*([A-Za-z_$][\w$]*)\s*\}([^$]*)/);
    if (lead) {
      return constantValues(lead[1], path).map((head) => ({
        key: head + lead[2],
        prefix: true,
      }));
    }
    const head = body.slice(0, body.indexOf('${'));
    return head ? [{ key: head, prefix: true }] : [];
  }
  const ident = arg.match(/^(?:[\w$]+\.)?([A-Za-z_$][\w$]*)$/);
  if (ident) {
    return constantValues(ident[1], path).map((key) => ({ key, prefix: false }));
  }
  return [];
}

function storageKeys(): Found[] {
  const found: Found[] = [];
  const call = /\b(?:localStorage|sessionStorage)\.(?:getItem|setItem|removeItem)\(\s*([^,)]+)/g;
  // A file that reaches storage through a helper of its own names its keys `…STORAGE…`.
  const declared =
    /\bconst\s+([A-Z][A-Z0-9_]*(?:STORAGE|COOKIE)[A-Z0-9_]*)\s*(?::\s*[^=]+?)?=\s*(['"`])([^'"`$\n]+)\2/g;
  for (const { path, text } of FILES) {
    const where = relative(SRC, path);
    for (const match of text.matchAll(call)) {
      for (const hit of resolveArg(match[1], path)) found.push({ ...hit, where });
    }
    if (!/\b(?:localStorage|sessionStorage|document\.cookie)\b/.test(text)) continue;
    for (const match of text.matchAll(declared)) {
      const prefix = /PREFIX$/.test(match[1]);
      found.push({ key: match[3], prefix, where });
    }
  }
  return found;
}

function cookieNames(): Found[] {
  const found: Found[] = [];
  for (const { path, text } of FILES) {
    for (const match of text.matchAll(/document\.cookie\s*=\s*`\$\{\s*([A-Za-z_$][\w$]*)\s*\}=/g)) {
      for (const key of constantValues(match[1], path)) {
        found.push({ key, prefix: false, where: relative(SRC, path) });
      }
    }
  }
  return found;
}

/** The fields of an exported interface, nested interfaces of the same file flattened with dots. */
function interfaceFields(file: string, name: string, prefix = ''): string[] {
  const text = readFileSync(join(SRC, file), 'utf8');
  const start = text.indexOf(`export interface ${name} {`);
  if (start < 0) throw new Error(`${file} has no interface ${name}`);
  const body = text.slice(text.indexOf('{', start) + 1, text.indexOf('\n}', start));
  const out: string[] = [];
  const withoutComments = body.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/.*$/gm, '');
  for (const match of withoutComments.matchAll(/^\s*([A-Za-z_$][\w$]*)\??\s*:\s*([^;]+);/gm)) {
    const [, field, type] = match;
    const nested = type.trim();
    if (/^[A-Z]\w*$/.test(nested) && text.includes(`export interface ${nested} {`)) {
      out.push(...interfaceFields(file, nested, `${prefix}${field}.`));
    } else {
      out.push(`${prefix}${field}`);
    }
  }
  return out;
}

const entries = SETTING_IDS.map((id) => SETTINGS_REGISTRY[id]);
const APP_WINDOW_KEYS = new Set(
  entries.flatMap((entry) =>
    entry.store.kind === 'app_window' ? [entry.store.key.replace(/\{\w+\}.*$/, '')] : []
  )
);
const MAIN_FIELDS = new Set(
  entries.flatMap((entry) =>
    entry.store.kind === 'main' ? [`${entry.store.file}:${entry.store.field}`] : []
  )
);

function exemptFor(key: string): string | undefined {
  if (Object.prototype.hasOwnProperty.call(EXEMPT_STORE_KEYS, key)) return EXEMPT_STORE_KEYS[key];
  const pattern = Object.keys(EXEMPT_STORE_KEYS).find(
    (candidate) => candidate.endsWith('*') && key.startsWith(candidate.slice(0, -1))
  );
  return pattern ? EXEMPT_STORE_KEYS[pattern] : undefined;
}

function registered(found: Found): boolean {
  if (APP_WINDOW_KEYS.has(found.key)) return true;
  // A builder whose known head is a registered key with a placeholder (`…:session:{session}`).
  return [...APP_WINDOW_KEYS].some((key) => found.prefix && key && found.key.startsWith(key));
}

describe('every stored preference is registered or exempt', () => {
  it('finds the storage keys the registry names, so the scan can see', () => {
    const keys = new Set(storageKeys().map((found) => found.key));
    for (const key of [
      'theme',
      'biorouter:text-size',
      'show_pricing',
      'biorouter:dictation-viewer',
    ]) {
      expect(keys, `the scan should find ${key}`).toContain(key);
    }
    expect(cookieNames().map((found) => found.key)).toContain('sidebar_state');
  });

  it('every localStorage, sessionStorage and cookie key', () => {
    const missing = [...storageKeys(), ...cookieNames()]
      .filter((found) => !registered(found) && !exemptFor(found.key))
      .map((found) => `${found.key}${found.prefix ? '…' : ''}  (${found.where})`);
    expect([...new Set(missing)].sort()).toEqual([]);
  });

  it('every field of settings.json and the dictation records main writes', () => {
    const fields = [
      ...interfaceFields('utils/settings.ts', 'Settings').map((field) => `settings.json:${field}`),
      ...interfaceFields('utils/dictationAnywhere.ts', 'AnywhereSettings').map(
        (field) => `dictation/anywhere.json:${field}`
      ),
      ...interfaceFields('utils/dictationAnywhere.ts', 'InsertSettings').map(
        (field) => `dictation/insert.json:${field}`
      ),
      ...interfaceFields('utils/dictationFnKey.ts', 'FnKeySettings').map(
        (field) => `dictation/fn-key.json:${field}`
      ),
    ];
    expect(fields).toContain('settings.json:externalBiorouterd.url');
    const missing = fields.filter(
      (field) =>
        !MAIN_FIELDS.has(field) && !Object.prototype.hasOwnProperty.call(EXEMPT_MAIN_FIELDS, field)
    );
    expect(missing).toEqual([]);
  });

  it('every field of the dictation viewer record', () => {
    const fields = interfaceFields(
      'components/dictation/dictationViewer.ts',
      'DictationViewerSettings'
    );
    const registeredFields = new Set(
      entries.flatMap((entry) =>
        entry.store.kind === 'app_window' && entry.store.key === 'biorouter:dictation-viewer'
          ? [entry.store.field]
          : []
      )
    );
    const exempt: Record<string, string> = {
      deviceLabel: 'shown with dictation.microphone, written with it',
      ackHosts: NOTICE,
      policyOffHint: NOTICE,
    };
    expect(fields.filter((field) => !registeredFields.has(field) && !exempt[field])).toEqual([]);
  });

  it('every exemption still names something the scan finds', () => {
    const found = [...storageKeys(), ...cookieNames()].map((hit) => hit.key);
    const stale = Object.keys(EXEMPT_STORE_KEYS).filter((pattern) =>
      pattern.endsWith('*')
        ? !found.some((key) => key.startsWith(pattern.slice(0, -1)))
        : !found.includes(pattern)
    );
    expect(stale).toEqual([]);
  });
});
