// @vitest-environment node

/**
 * Issue #146 — the main process derived Biorouter's config directory in five
 * places, and they did not agree.
 *
 * `extensionUpdater.ts` built `~/.config/biorouter/extensions` into a
 * module-level constant, ignoring `BIOROUTER_PATH_ROOT`. It is not a read-only
 * module — it extracts a downloaded `.brxt` over `installDir` and then runs
 * `uv sync` there — and it fires on a timer 15 s after every launch, so a
 * sandboxed dev build enumerated (and would have rewritten) the developer's
 * nine real extensions.
 *
 * ⚠ Fixing that module alone left the WORSE sites standing: `main.ts`'s
 * `brxt:uninstall` handler derived the same path from `os.homedir()` and handed
 * it to `fsSync.rmSync(dir, { recursive: true, force: true })`, `brxt:install`
 * did the same before extracting an archive into it, and
 * `extensionProvenance.ts` wrote its store there. (`renderer.tsx`'s browser
 * shim had a fifth, `${home_dir}/.config/biorouter`, with no callers at all;
 * it was deleted rather than rewired.) There is now ONE resolver —
 * `utils/biorouterPaths.ts` — and the last describe block below is what stops
 * the next derivation appearing.
 *
 * WHAT EACH TEST CATCHES. Some are behavioural — they drive the real
 * `runExtensionUpdateCheck` against a fake home — and the rest are resolution
 * or source assertions, for the facts no behavioural test in this file can see.
 */
import { describe, it, expect, vi, beforeEach, afterEach, beforeAll } from 'vitest';
import * as fs from 'fs/promises';
import { readFileSync, existsSync, writeFileSync } from 'fs';
import * as path from 'path';
import { setImmediate as nextEventLoopTurn } from 'node:timers/promises';
import { EventEmitter } from 'node:events';
import AdmZip from 'adm-zip';
import { createHash } from 'node:crypto';
import { runProbe } from './dependencyChecker';
import { readBoundedResponse } from './boundedDownload';
import type { PackageUpdateHost } from './extensionUpdater';

const immediateFilesystem = vi.hoisted(() => ({ enabled: false }));

vi.mock('fs/promises', async (importOriginal) => {
  const actual = await importOriginal<typeof import('fs/promises')>();
  const synchronous = await import('fs');
  const methods = ['cp', 'mkdir', 'mkdtemp', 'readFile', 'readdir', 'rename', 'rm', 'writeFile'];
  const wrapped = Object.fromEntries(
    methods.map((name) => [
      name,
      (...args: unknown[]) => {
        if (!immediateFilesystem.enabled)
          return Reflect.apply(Reflect.get(actual, name), actual, args);
        // Real fixture I/O, with no worker-pool timing in the overlap schedule.
        try {
          return Promise.resolve(
            Reflect.apply(Reflect.get(synchronous, `${name}Sync`), synchronous, args)
          );
        } catch (error) {
          return Promise.reject(error);
        }
      },
    ])
  );
  return { ...actual, ...wrapped };
});

/** Reassigned per test; every `os` reader below closes over it. */
let fakeHome: string;

const sentEvents: Array<Record<string, unknown>> = [];

/** What the fixture daemon was asked to update, in order (OP-P0-11). */
const updateInputs: Array<Record<string, unknown>> = [];

/**
 * How the fixture daemon's inventory reports `dependenciesPinned` (OP-P0-11):
 * read off the folder the way the daemon does, or left out, as an older daemon
 * leaves it.
 */
const inventoryPinning = { mode: 'folder' as 'folder' | 'absent' };

vi.mock('electron', () => ({
  BrowserWindow: {
    getAllWindows: () => [
      {
        isDestroyed: () => false,
        webContents: {
          send: (_channel: string, event: Record<string, unknown>) => {
            sentEvents.push(event);
          },
        },
      },
    ],
  },
}));

vi.mock('./logger', () => ({
  default: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
}));

/**
 * The catalog bundled with the app, which the updater reads when no live one
 * was registered (or the live one could not be read). Replaced so a test states
 * exactly which BAAM rows exist; empty unless a test adds one.
 */
const bundledRegistry = vi.hoisted(() => ({
  version: 2,
  source: 'test',
  extensions: [] as unknown[],
  skills: [] as unknown[],
}));
vi.mock('../components/baam/registry.fallback.json', () => ({ default: bundledRegistry }));

/** `sha256:<hex>`, the shape GitHub publishes as a release asset's `digest`. */
function digestOf(bytes: Buffer | Uint8Array): string {
  return `sha256:${createHash('sha256').update(bytes).digest('hex')}`;
}

// Mocked, not spied: `./dependencyChecker` pulls in `../biorouterd`, i.e. the
// whole Electron main-process graph. Nothing here should reach it anyway — the
// fixture manifest names a non-GitHub repository, so the update check bails
// before any download — and a call landing on this throw would say so loudly.
vi.mock('./dependencyChecker', () => ({
  runProbe: vi.fn(async () => {
    throw new Error('runProbe must not be reached: no update should be attempted');
  }),
}));

// `os` has to be MOCKED, not spied: an ES module namespace is not configurable,
// so `vi.spyOn(os, 'homedir')` throws "Cannot redefine property". Same shape as
// `githubUpdaterDownload.test.ts`.
vi.mock('os', async (importOriginal) => {
  const actual = await importOriginal<typeof import('os')>();
  return { ...actual, default: { ...actual, homedir: () => fakeHome }, homedir: () => fakeHome };
});

const TMP_BASE = process.env.TMPDIR || process.env.TEMP || '/tmp';

/** The suite's platform assumption, stated once. */
const IS_WINDOWS = process.platform === 'win32';

/**
 * Import the module under test fresh, AFTER `fakeHome` and the environment are
 * set. Deliberately dynamic: the pre-fix implementation resolved the directory
 * at module-evaluation time, and a static import would have frozen the answer
 * before any test could move it — so a static import here would let the broken
 * implementation pass the redirect tests by accident.
 */
async function loadUpdater(
  /** What the fixture daemon answers to an update it committed (OP-P0-11). */
  updateResult?: { dependenciesUnpinned?: boolean }
) {
  vi.resetModules();
  const updater = await import('./extensionUpdater');
  const { biorouterExtensionsDir } = await import('./biorouterPaths');
  const { currentExtensionKey, isRenamedAway } = await import('./extensionRenames');
  const zip = await import('./safeZip');
  const { runProbe: fixtureBuild } = await import('./dependencyChecker');
  updater.setExtensionUpdateHost(() => ({
    id: biorouterExtensionsDir(),
    notify: (event) => sentEvents.push({ ...event }),
    async inventory() {
      const root = biorouterExtensionsDir();
      const entries = await fs.readdir(root, { withFileTypes: true }).catch(() => []);
      const rows = [];
      for (const entry of entries.filter((entry) => entry.isDirectory())) {
        const manifest = await fs
          .readFile(path.join(root, entry.name, 'manifest.json'), 'utf8')
          .then(JSON.parse)
          .catch(() => null);
        if (typeof manifest?.name !== 'string' || typeof manifest.version !== 'string') continue;
        rows.push({
          manifest,
          folderName: entry.name,
          hasRenamedSibling:
            isRenamedAway(entry.name) &&
            entries.some((other) => other.name.toLowerCase() === currentExtensionKey(entry.name)),
          // The daemon's answer: a `uv.lock` its bundle shipped, and no record
          // of an install whose packages were resolved instead.
          ...(inventoryPinning.mode === 'folder'
            ? {
                dependenciesPinned:
                  existsSync(path.join(root, entry.name, 'uv.lock')) &&
                  !existsSync(path.join(root, entry.name, '.biorouter-unpinned')),
              }
            : {}),
        });
      }
      return rows;
    },
    async update(bytes, input) {
      updateInputs.push({ ...input });
      const dir = path.join(biorouterExtensionsDir(), input.folderName);
      const backup = await fs.mkdtemp(path.join(path.dirname(dir), '.fixture-backup-'));
      const copy = path.join(backup, 'package');
      try {
        await fs.cp(dir, copy, { recursive: true, verbatimSymlinks: true });
        const checked = zip.readCheckedZip(bytes);
        try {
          zip.safeExtractZip(checked, dir);
        } catch (error) {
          if (error instanceof zip.ExtractedFileMismatch)
            throw new updater.BundleRefusal(`${error.message}. The previous version was restored.`);
          throw error;
        }
        if (!zip.extractedFileMatchesEntry(checked, dir, 'manifest.json'))
          throw new updater.BundleRefusal(
            'The manifest.json the bundle left on disk is not the one that was checked. The previous version was restored.'
          );
        const built = await fixtureBuild('uv', ['sync'], 120_000, { cwd: dir });
        if (!built.ok)
          throw new Error(
            `uv sync failed: ${built.stderr || built.stdout || built.error || built.code}`
          );
      } catch (error) {
        await fs.rm(dir, { recursive: true, force: true });
        await fs.rename(copy, dir);
        throw error;
      } finally {
        await fs.rm(backup, { recursive: true, force: true });
      }
      return updateResult;
    },
  }));
  return { ...updater, biorouterExtensionsDir };
}

/** A minimal installed extension: one directory holding one manifest.json. */
async function seedExtension(extensionsDir: string, name: string) {
  const dir = path.join(extensionsDir, name);
  await fs.mkdir(dir, { recursive: true });
  await fs.writeFile(
    path.join(dir, 'manifest.json'),
    JSON.stringify({
      name,
      display_name: name,
      description: '',
      version: '1.0.0',
      entry_point: 'main.py',
      // NOT github.com: `parseGitHubRepo` returns null, so the check reaches
      // "found an extension" and stops before any network call. The assertion
      // is about WHICH TREE was scanned, and nothing else.
      repository: 'https://git.example.invalid/owner/repo',
    })
  );
  return dir;
}

let originalPathRoot: string | undefined;
let originalXdgConfigHome: string | undefined;
let originalAppData: string | undefined;
let originalLocalAppData: string | undefined;
let redirectRoot: string;

beforeAll(() => {
  originalPathRoot = process.env.BIOROUTER_PATH_ROOT;
  originalXdgConfigHome = process.env.XDG_CONFIG_HOME;
  originalAppData = process.env.APPDATA;
  originalLocalAppData = process.env.LOCALAPPDATA;
});

function restoreEnv(name: string, value: string | undefined) {
  if (value === undefined) delete process.env[name];
  else process.env[name] = value;
}

beforeEach(async () => {
  immediateFilesystem.enabled = false;
  sentEvents.length = 0;
  updateInputs.length = 0;
  inventoryPinning.mode = 'folder';
  bundledRegistry.extensions.length = 0;
  vi.mocked(runProbe).mockReset().mockRejectedValue(new Error('unexpected dependency probe'));
  delete process.env.BIOROUTER_PATH_ROOT;
  // The platform reading is `$XDG_CONFIG_HOME/biorouter` when that variable is
  // set, so a developer who exports it would otherwise turn every "unset"
  // expectation below red for a reason that has nothing to do with the code.
  delete process.env.XDG_CONFIG_HOME;
  fakeHome = await fs.mkdtemp(path.join(TMP_BASE, 'br-extupd-home-'));
  redirectRoot = await fs.mkdtemp(path.join(TMP_BASE, 'br-extupd-root-'));
  // R-31: on Windows the resolver reads both bases (and the folder earlier
  // releases used under each). Point them into the fake home, so no test here
  // ever looks at the developer's real profile, whatever it unsets.
  process.env.APPDATA = path.join(fakeHome, 'AppData', 'Roaming');
  process.env.LOCALAPPDATA = path.join(fakeHome, 'AppData', 'Local');
});

afterEach(async () => {
  immediateFilesystem.enabled = false;
  vi.unstubAllGlobals();
  if (originalPathRoot === undefined) delete process.env.BIOROUTER_PATH_ROOT;
  else process.env.BIOROUTER_PATH_ROOT = originalPathRoot;
  if (originalXdgConfigHome === undefined) delete process.env.XDG_CONFIG_HOME;
  else process.env.XDG_CONFIG_HOME = originalXdgConfigHome;
  restoreEnv('APPDATA', originalAppData);
  restoreEnv('LOCALAPPDATA', originalLocalAppData);
  await fs.rm(fakeHome, { recursive: true, force: true });
  await fs.rm(redirectRoot, { recursive: true, force: true });
});

describe('extension update commit reporting and rollback', () => {
  const successfulProbe = {
    ok: true,
    code: 0,
    stdout: '',
    stderr: '',
    timedOut: false,
    error: null,
  };

  const failedProbe = {
    ...successfulProbe,
    ok: false,
    code: 19,
    stderr: 'synthetic sync failure',
  };

  async function installedPackage(name: string) {
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    const dir = await seedExtension(path.join(redirectRoot, 'config', 'extensions'), name);
    const manifest = JSON.parse(await fs.readFile(path.join(dir, 'manifest.json'), 'utf8'));
    manifest.repository = `https://github.com/l7-fixtures/${name}`;
    await fs.writeFile(path.join(dir, 'manifest.json'), JSON.stringify(manifest));
    await fs.writeFile(path.join(dir, 'main.py'), 'working version 1\n');
    await fs.mkdir(path.join(dir, '.venv', 'bin'), { recursive: true });
    await fs.writeFile(path.join(dir, '.venv', 'bin', 'fixture'), 'working runtime 1\n');
    return { name, dir, manifest };
  }

  function bundle(
    manifest: Record<string, unknown>,
    partialExtraction = false,
    version = '2.0.0',
    shipsLock = false
  ) {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from(JSON.stringify({ ...manifest, version })));
    zip.addFile('main.py', Buffer.from(`replacement version ${version.split('.')[0]}\n`));
    if (shipsLock) zip.addFile('uv.lock', Buffer.from('version = 1\n'));
    if (partialExtraction) {
      zip.addFile('z-conflict', Buffer.from('file blocks a later parent directory'));
      zip.addFile('z-conflict/child', Buffer.from('cannot extract'));
    }
    return zip.toBuffer();
  }

  function releases(
    packages: Array<{ name: string; manifest: Record<string, unknown> }>,
    partial = false,
    shipsLock = false
  ) {
    const downloads = new Map(
      packages.map((pkg) => [pkg.name, bundle(pkg.manifest, partial, '2.0.0', shipsLock)])
    );
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        const pkg = packages.find(({ name }) => url.includes(`/${name}/`));
        if (!pkg) throw new Error(`unexpected fixture request: ${url}`);
        if (url.endsWith('/releases/latest')) {
          return new Response(
            JSON.stringify({
              tag_name: 'v2.0.0',
              assets: [
                {
                  name: `${pkg.name}.brxt`,
                  browser_download_url: `https://downloads.example.invalid/${pkg.name}/fixture.brxt`,
                  size: downloads.get(pkg.name)!.length,
                  digest: digestOf(downloads.get(pkg.name)!),
                },
              ],
            }),
            { status: 200 }
          );
        }
        const bytes = downloads.get(pkg.name)!;
        return new Response(new Uint8Array(bytes), {
          status: 200,
          headers: { 'content-length': String(bytes.length) },
        });
      })
    );
  }

  async function packageBytes(root: string): Promise<Record<string, string>> {
    const files: Record<string, string> = {};
    async function visit(dir: string) {
      for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) await visit(full);
        else files[path.relative(root, full)] = (await fs.readFile(full)).toString('base64');
      }
    }
    await visit(root);
    return files;
  }

  it('counts no successful update after uv sync fails', async () => {
    const pkg = await installedPackage('l7-failed-count');
    releases([pkg]);
    vi.mocked(runProbe).mockResolvedValue(failedProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(sentEvents).toContainEqual(
      expect.objectContaining({ type: 'update-error', ext: pkg.name })
    );
    expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([]);
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
  });

  it('restores the complete working package after a sync changes its runtime and fails', async () => {
    const pkg = await installedPackage('l7-failed-files');
    const before = await packageBytes(pkg.dir);
    releases([pkg]);
    vi.mocked(runProbe).mockImplementation(async (_command, _args, _timeout, options) => {
      await fs.mkdir(path.join(options!.cwd!, '.venv', 'bin'), { recursive: true });
      await fs.writeFile(
        path.join(options!.cwd!, '.venv', 'bin', 'fixture'),
        'broken replacement runtime\n'
      );
      return failedProbe;
    });
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(await packageBytes(pkg.dir)).toEqual(before);
    expect(await fs.readdir(path.dirname(pkg.dir))).toEqual([pkg.name]);
  });

  it('restores the working package if extraction fails after writing replacement files', async () => {
    const pkg = await installedPackage('l7-partial-extraction');
    const before = await packageBytes(pkg.dir);
    releases([pkg], true);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(sentEvents).toContainEqual(
      expect.objectContaining({ type: 'update-error', ext: pkg.name })
    );
    expect(runProbe).not.toHaveBeenCalled();
    expect(await packageBytes(pkg.dir)).toEqual(before);
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
  });

  /**
   * OP-P0-11. The daemon builds an update whose new bundle ships no `uv.lock` by
   * resolving its packages during the update, and says so in its response. The
   * updater carries that to the window, so the update notice can say it too.
   */
  it('carries an update whose new bundle shipped no lock file to the report', async () => {
    const pkg = await installedPackage('op-unpinned-update');
    releases([pkg]);
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater({ dependenciesUnpinned: true });

    await runExtensionUpdateCheck();

    expect(sentEvents).toContainEqual(
      expect.objectContaining({ type: 'update-done', ext: pkg.name, dependenciesUnpinned: true })
    );
    expect(sentEvents[sentEvents.length - 1]).toEqual({
      type: 'all-done',
      updatedCount: 1,
      unpinned: [pkg.manifest.display_name],
    });
  });

  it('says nothing about lock files when the new bundle shipped one', async () => {
    const pkg = await installedPackage('op-pinned-update');
    releases([pkg]);
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater({ dependenciesUnpinned: false });

    await runExtensionUpdateCheck();

    const done = sentEvents.find((event) => event.type === 'update-done');
    expect(done).toBeDefined();
    expect(done).not.toHaveProperty('dependenciesUnpinned');
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
  });

  /**
   * OP-P0-11, review round 2. The background updater runs with nobody present,
   * so it never turns an install whose packages are pinned by the lock its
   * author shipped into one whose packages are resolved during the update. It
   * holds that release, changes nothing, and says why; a person accepts it with
   * one action, which is the only way such an update is sent.
   */
  describe('an update that would unpin a pinned install', () => {
    async function pinnedPackage(name: string) {
      const pkg = await installedPackage(name);
      await fs.writeFile(path.join(pkg.dir, 'uv.lock'), 'version = 1\n');
      return pkg;
    }

    it('is held, changes nothing, and is said', async () => {
      const pkg = await pinnedPackage('op-held-update');
      const before = await packageBytes(pkg.dir);
      releases([pkg]);
      vi.mocked(runProbe).mockResolvedValue(successfulProbe);
      const { runExtensionUpdateCheck } = await loadUpdater({ dependenciesUnpinned: true });

      await runExtensionUpdateCheck();

      expect(updateInputs).toEqual([]);
      expect(runProbe).not.toHaveBeenCalled();
      expect(await packageBytes(pkg.dir)).toEqual(before);
      const held = sentEvents.find((event) => event.type === 'update-held');
      expect(held).toMatchObject({
        type: 'update-held',
        ext: pkg.name,
        displayName: pkg.manifest.display_name,
        from: '1.0.0',
        to: '2.0.0',
      });
      expect(typeof held?.heldId).toBe('string');
      expect(sentEvents.filter((event) => event.type === 'update-error')).toEqual([]);
      expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([]);
      expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
    });

    it('is sent, saying so, only when a person accepts it', async () => {
      const pkg = await pinnedPackage('op-accepted-update');
      releases([pkg]);
      vi.mocked(runProbe).mockResolvedValue(successfulProbe);
      const { runExtensionUpdateCheck, acceptUnpinnedExtensionUpdate } = await loadUpdater({
        dependenciesUnpinned: true,
      });
      await runExtensionUpdateCheck();
      const held = sentEvents.find((event) => event.type === 'update-held');
      sentEvents.length = 0;

      expect(await acceptUnpinnedExtensionUpdate(String(held?.heldId))).toEqual({ ok: true });

      expect(updateInputs).toEqual([
        expect.objectContaining({ folderName: pkg.name, version: '2.0.0', acceptUnpinned: true }),
      ]);
      expect(sentEvents).toContainEqual(
        expect.objectContaining({ type: 'update-done', ext: pkg.name, dependenciesUnpinned: true })
      );
      expect(sentEvents[sentEvents.length - 1]).toEqual({
        type: 'all-done',
        updatedCount: 1,
        unpinned: [pkg.manifest.display_name],
      });
      expect(await fs.readFile(path.join(pkg.dir, 'main.py'), 'utf8')).toBe(
        'replacement version 2\n'
      );

      // One acceptance, one update: the same held release is not sent twice.
      expect(await acceptUnpinnedExtensionUpdate(String(held?.heldId))).toEqual({
        error: expect.stringContaining('no longer waiting'),
      });
      expect(updateInputs).toHaveLength(1);
    });

    it('refuses an acceptance it never offered', async () => {
      const { acceptUnpinnedExtensionUpdate } = await loadUpdater();
      expect(await acceptUnpinnedExtensionUpdate('not-a-held-update')).toEqual({
        error: expect.stringContaining('no longer waiting'),
      });
      expect(updateInputs).toEqual([]);
    });

    it('is held when the daemon does not say whether the install is pinned', async () => {
      const pkg = await installedPackage('op-unknown-pinning');
      releases([pkg]);
      inventoryPinning.mode = 'absent';
      vi.mocked(runProbe).mockResolvedValue(successfulProbe);
      const { runExtensionUpdateCheck } = await loadUpdater();

      await runExtensionUpdateCheck();

      expect(updateInputs).toEqual([]);
      expect(sentEvents).toContainEqual(
        expect.objectContaining({ type: 'update-held', ext: pkg.name })
      );
    });

    it('is applied as before when the new bundle ships its lock', async () => {
      const pkg = await pinnedPackage('op-pinned-to-pinned');
      releases([pkg], false, true);
      vi.mocked(runProbe).mockResolvedValue(successfulProbe);
      const { runExtensionUpdateCheck } = await loadUpdater({ dependenciesUnpinned: false });

      await runExtensionUpdateCheck();

      expect(updateInputs).toEqual([expect.objectContaining({ folderName: pkg.name })]);
      expect(updateInputs[0]).not.toHaveProperty('acceptUnpinned');
      expect(sentEvents.filter((event) => event.type === 'update-held')).toEqual([]);
      expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
    });

    it('is applied as before when the install was already unpinned', async () => {
      const pkg = await pinnedPackage('op-unpinned-to-unpinned');
      await fs.writeFile(path.join(pkg.dir, '.biorouter-unpinned'), 'resolved during install\n');
      releases([pkg]);
      vi.mocked(runProbe).mockResolvedValue(successfulProbe);
      const { runExtensionUpdateCheck } = await loadUpdater({ dependenciesUnpinned: true });

      await runExtensionUpdateCheck();

      expect(updateInputs).toEqual([expect.objectContaining({ folderName: pkg.name })]);
      expect(updateInputs[0]).not.toHaveProperty('acceptUnpinned');
      expect(sentEvents.filter((event) => event.type === 'update-held')).toEqual([]);
      expect(sentEvents[sentEvents.length - 1]).toEqual({
        type: 'all-done',
        updatedCount: 1,
        unpinned: [pkg.manifest.display_name],
      });
    });
  });

  it('counts only the committed package in a mixed success and failure check', async () => {
    const failed = await installedPackage('l7-mixed-failed');
    const succeeded = await installedPackage('l7-mixed-success');
    releases([failed, succeeded]);
    vi.mocked(runProbe).mockImplementation(async (_command, _args, _timeout, options) =>
      options!.cwd === succeeded.dir ? successfulProbe : failedProbe
    );
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([
      expect.objectContaining({ type: 'update-done', ext: succeeded.name }),
    ]);
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
    expect(await fs.readFile(path.join(failed.dir, 'main.py'), 'utf8')).toBe('working version 1\n');
    expect(await fs.readFile(path.join(succeeded.dir, 'main.py'), 'utf8')).toBe(
      'replacement version 2\n'
    );
  });

  it('commits a successful update with its runtime built at the stable install path', async () => {
    const pkg = await installedPackage('l7-stable-runtime');
    releases([pkg]);
    vi.mocked(runProbe).mockImplementation(async (_command, _args, _timeout, options) => {
      expect(options!.cwd).toBe(pkg.dir);
      await fs.writeFile(
        path.join(options!.cwd!, '.venv', 'bin', 'fixture'),
        `#!${options!.cwd}/.venv/bin/python\n`
      );
      return successfulProbe;
    });
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(sentEvents.filter((event) => event.type === 'update-error')).toEqual([]);
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
    expect(await fs.readFile(path.join(pkg.dir, '.venv', 'bin', 'fixture'), 'utf8')).toBe(
      `#!${pkg.dir}/.venv/bin/python\n`
    );
    expect(await fs.readdir(path.dirname(pkg.dir))).toEqual([pkg.name]);
  });

  it('keeps a committed update when an overlapping older check fails', async () => {
    immediateFilesystem.enabled = true;
    const pkg = await installedPackage('l7-overlapping-checks');
    function deferred<T>() {
      let resolve!: (value: T) => void;
      const promise = new Promise<T>((done) => {
        resolve = done;
      });
      return { promise, resolve };
    }
    const firstProbeEntered = deferred<void>();
    const finishFirstProbe = deferred<typeof failedProbe>();
    const bundles = new Map([
      ['2.0.0', bundle(pkg.manifest, false, '2.0.0')],
      ['3.0.0', bundle(pkg.manifest, false, '3.0.0')],
    ]);
    let latestVersion = '2.0.0';
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        if (url === `https://api.github.com/repos/l7-fixtures/${pkg.name}/releases/latest`) {
          return new Response(
            JSON.stringify({
              tag_name: latestVersion,
              assets: [
                {
                  name: `${pkg.name}.brxt`,
                  browser_download_url: `https://downloads.example.invalid/${pkg.name}/${latestVersion}.brxt`,
                  size: bundles.get(latestVersion)!.length,
                  digest: digestOf(bundles.get(latestVersion)!),
                },
              ],
            }),
            { status: 200 }
          );
        }
        const version = url.match(/\/(2\.0\.0|3\.0\.0)\.brxt$/)?.[1];
        if (!version) throw new Error(`unexpected fixture request: ${url}`);
        return new Response(new Uint8Array(bundles.get(version)!), { status: 200 });
      })
    );
    let probes = 0;
    vi.mocked(runProbe).mockImplementation(async (_command, _args, _timeout, options) => {
      probes++;
      if (probes === 1) {
        firstProbeEntered.resolve();
        return finishFirstProbe.promise;
      }
      const manifest = JSON.parse(
        await fs.readFile(path.join(options!.cwd!, 'manifest.json'), 'utf8')
      );
      await fs.mkdir(path.join(options!.cwd!, '.venv', 'bin'), { recursive: true });
      await fs.writeFile(
        path.join(options!.cwd!, '.venv', 'bin', 'fixture'),
        `runtime-${manifest.version}\n`
      );
      return successfulProbe;
    });
    const { runExtensionUpdateCheck } = await loadUpdater();
    const firstCheck = runExtensionUpdateCheck();
    let secondCheck: Promise<void> | undefined;
    try {
      await Promise.race([
        firstProbeEntered.promise,
        firstCheck.then(() => {
          throw new Error('first check ended before reaching its dependency probe');
        }),
      ]);
      latestVersion = '3.0.0';
      secondCheck = runExtensionUpdateCheck();
      // Drain runnable work without waiting for a second probe: a queued or
      // coalesced implementation must be allowed to wait for the first check.
      await nextEventLoopTurn();
      finishFirstProbe.resolve(failedProbe);
      await Promise.all([firstCheck, secondCheck]);

      const committed = sentEvents.filter((event) => event.type === 'update-done');
      if (committed.length > 0) {
        const current = JSON.parse(await fs.readFile(path.join(pkg.dir, 'manifest.json'), 'utf8'));
        expect(current.version, 'a failed check reverted a reported successful update').toBe(
          committed[committed.length - 1].to
        );
      } else {
        // Coalescing may share the first failure. A fresh retry supplies the
        // positive success oracle instead of requiring a second queued check.
        await runExtensionUpdateCheck();
      }

      const current = JSON.parse(await fs.readFile(path.join(pkg.dir, 'manifest.json'), 'utf8'));
      expect(current.version).toBe('3.0.0');
      expect(await fs.readFile(path.join(pkg.dir, 'main.py'), 'utf8')).toBe(
        'replacement version 3\n'
      );
      expect(await fs.readFile(path.join(pkg.dir, '.venv', 'bin', 'fixture'), 'utf8')).toBe(
        'runtime-3.0.0\n'
      );
      expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([
        expect.objectContaining({ ext: pkg.name, to: '3.0.0' }),
      ]);
      expect(sentEvents.filter((event) => event.type === 'update-error')).toHaveLength(1);
      expect(
        sentEvents
          .filter((event) => event.type === 'all-done')
          .reduce((count, event) => count + Number(event.updatedCount), 0)
      ).toBe(1);
      expect(await fs.readdir(path.dirname(pkg.dir))).toEqual([pkg.name]);
    } finally {
      finishFirstProbe.resolve(failedProbe);
      await Promise.allSettled([firstCheck, ...(secondCheck ? [secondCheck] : [])]);
    }
  });
});

/**
 * Which bundle the updater installs, and what it checks before it touches the
 * install (the gptr rename, B3). It used to take the FIRST asset ending in
 * `.brxt` from `releases/latest`, with no name, digest or manifest check, and
 * GitHub lists assets in case-insensitive NAME order: `gptr.brxt` and
 * `gptr-1.4.0.brxt` come before `gptragent.brxt`, so a `gptragent` install
 * would have been overwritten by a bundle whose entry point its configuration
 * does not run.
 */
describe('which release the updater installs, and what it checks first', () => {
  const successfulProbe = {
    ok: true,
    code: 0,
    stdout: '',
    stderr: '',
    timedOut: false,
    error: null,
  };

  interface Installed {
    dir: string;
    manifest: Record<string, unknown>;
  }

  /** An installed extension in `<root>/config/extensions/<folder>`, at version 1.3.0. */
  async function installedAt(
    folder: string,
    manifest: Record<string, unknown>
  ): Promise<Installed> {
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    const dir = path.join(redirectRoot, 'config', 'extensions', folder);
    await fs.mkdir(path.join(dir, '.venv', 'bin'), { recursive: true });
    const full = {
      display_name: String(manifest.name),
      description: '',
      version: '1.3.0',
      ...manifest,
    };
    await fs.writeFile(path.join(dir, 'manifest.json'), JSON.stringify(full));
    await fs.writeFile(path.join(dir, 'main.py'), 'working version 1\n');
    await fs.writeFile(path.join(dir, '.venv', 'bin', 'fixture'), 'working runtime 1\n');
    return { dir, manifest: full };
  }

  function bundleOf(manifest: Record<string, unknown>, label: string): Buffer {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from(JSON.stringify(manifest)));
    zip.addFile('main.py', Buffer.from(`replacement from ${label}\n`));
    return zip.toBuffer();
  }

  /**
   * A fake GitHub: `api` answers JSON by exact URL, `files` answers bytes by
   * exact URL, and any other request fails the test. Every requested URL is
   * recorded, so a test can say what was NOT asked.
   */
  function github(api: Record<string, unknown>, files: Record<string, Buffer>) {
    const requested: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        requested.push(url);
        if (url in api) return new Response(JSON.stringify(api[url]), { status: 200 });
        if (url in files) {
          return new Response(new Uint8Array(files[url]), {
            status: 200,
            headers: { 'content-length': String(files[url].length) },
          });
        }
        throw new Error(`unexpected fixture request: ${url}`);
      })
    );
    return requested;
  }

  async function packageFiles(dir: string) {
    return {
      manifest: await fs.readFile(path.join(dir, 'manifest.json'), 'utf8'),
      main: await fs.readFile(path.join(dir, 'main.py'), 'utf8'),
    };
  }

  const GPTRAGENT = {
    name: 'gptragent',
    display_name: 'gptr Agent',
    entry_point: 'gptragent',
    repository: 'https://github.com/Broccolito/gptr',
  };

  it('takes gptragent.brxt from releases/latest when GitHub lists gptr.brxt first', async () => {
    const installed = await installedAt('gptr', GPTRAGENT);
    const download = (name: string) =>
      `https://github.com/Broccolito/gptr/releases/download/v1.4.0/${name}`;
    const renamed = bundleOf(
      { ...GPTRAGENT, name: 'gptr', entry_point: 'gptr', version: '1.4.0' },
      'gptr'
    );
    const current = bundleOf({ ...GPTRAGENT, version: '1.4.0' }, 'gptragent');
    const assets = [
      ['gptr-1.4.0.brxt', renamed],
      ['gptr.brxt', renamed],
      ['gptragent-1.4.0.brxt', current],
      ['gptragent.brxt', current],
      ['SHA256SUMS', Buffer.from('sums\n')],
    ] as const;
    const requested = github(
      {
        'https://api.github.com/repos/Broccolito/gptr/releases/latest': {
          tag_name: 'v1.4.0',
          assets: assets.map(([name, bytes]) => ({
            name,
            browser_download_url: download(name),
            size: bytes.length,
            digest: digestOf(bytes),
          })),
        },
      },
      Object.fromEntries(assets.map(([name, bytes]) => [download(name), bytes]))
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(requested.filter((url) => url.includes('/releases/download/'))).toEqual([
      download('gptragent.brxt'),
    ]);
    const manifest = JSON.parse((await packageFiles(installed.dir)).manifest);
    expect(manifest).toMatchObject({
      name: 'gptragent',
      entry_point: 'gptragent',
      version: '1.4.0',
    });
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
  });

  it('updates a migrated gptr install from the registry-pinned bridge prerelease', async () => {
    const installed = await installedAt('gptr', { ...GPTRAGENT, version: '1.3.1' });
    await fs.writeFile(path.join(installed.dir, 'uv.lock'), 'version = 1\n');
    const candidate = { ...GPTRAGENT, name: 'gptr', display_name: 'gptr', version: '1.4.0' };
    const bundle = new AdmZip(bundleOf(candidate, 'the bridge prerelease'));
    bundle.addFile('uv.lock', Buffer.from('version = 1\n'));
    const bytes = bundle.toBuffer();
    const download = (name: string) =>
      `https://github.com/Broccolito/gptr/releases/download/bridge-v1.4.0/${name}`;
    const tagUrl = 'https://api.github.com/repos/Broccolito/gptr/releases/tags/bridge-v1.4.0';
    const rowDownload = download('gptr.brxt');
    const sha256 = digestOf(bytes).slice('sha256:'.length);
    const assets = [
      ['gptr-1.4.0.brxt', bytes],
      ['gptr.brxt', bytes],
      ['SHA256SUMS', Buffer.from(`${sha256}  gptr.brxt\n${sha256}  gptr-1.4.0.brxt\n`)],
    ] as const;
    bundledRegistry.extensions.push({
      id: 'gptr',
      name: 'gptr',
      version: 'v1.4.0',
      download: rowDownload,
      filename: 'gptr.brxt',
      extension_name: 'gptr',
    });
    const requested = github(
      {
        [tagUrl]: {
          tag_name: 'bridge-v1.4.0',
          prerelease: true,
          assets: assets.map(([name, assetBytes]) => ({
            name,
            browser_download_url: download(name),
            size: assetBytes.length,
            digest: digestOf(assetBytes),
          })),
        },
      },
      Object.fromEntries(assets.map(([name, assetBytes]) => [download(name), assetBytes]))
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(requested).toEqual([tagUrl, rowDownload]);
    expect(updateInputs).toEqual([
      { folderName: 'gptr', installed: installed.manifest, version: '1.4.0', sha256 },
    ]);
    const files = await packageFiles(installed.dir);
    expect(JSON.parse(files.manifest)).toEqual(candidate);
    expect(files.main).toBe('replacement from the bridge prerelease\n');
    expect(sentEvents).toContainEqual(
      expect.objectContaining({ type: 'update-done', ext: 'gptragent', to: '1.4.0' })
    );
  });

  it('reads the live catalog it was given, and the bundled one when that fails', async () => {
    const installed = await installedAt('mytool', {
      name: 'mytool',
      entry_point: 'mytool',
      repository: 'https://github.com/example/mytool',
    });
    const row = (version: string) => ({
      id: 'mytool',
      name: 'My tool',
      version,
      download: `https://github.com/example/mytool/releases/download/${version}/mytool.brxt`,
      filename: 'mytool.brxt',
    });
    // The bundled snapshot is older than the install; the live catalog is newer.
    bundledRegistry.extensions.push(row('v1.3.0'));
    const bytes = bundleOf({ ...installed.manifest, version: '1.5.0' }, 'the live catalog');
    const requested = github(
      {
        'https://api.github.com/repos/example/mytool/releases/tags/v1.5.0': {
          tag_name: 'v1.5.0',
          assets: [{ name: 'mytool.brxt', digest: digestOf(bytes) }],
        },
      },
      { 'https://github.com/example/mytool/releases/download/v1.5.0/mytool.brxt': bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);

    const offline = await loadUpdater();
    offline.setExtensionUpdateRegistry(async () => ({ error: 'offline' }));
    await offline.runExtensionUpdateCheck();
    expect(requested).toEqual([]);
    expect(sentEvents).toEqual([{ type: 'all-done', updatedCount: 0 }]);

    const online = await loadUpdater();
    online.setExtensionUpdateRegistry(async () => ({
      registry: { version: 2, extensions: [row('v1.5.0')], skills: [] },
    }));
    await online.runExtensionUpdateCheck();
    expect((await packageFiles(installed.dir)).main).toBe('replacement from the live catalog\n');
  });

  it('refuses to download an asset GitHub published no digest for', async () => {
    const installed = await installedAt('l7-no-digest', {
      name: 'l7-no-digest',
      entry_point: 'main.py',
      repository: 'https://github.com/l7-fixtures/l7-no-digest',
    });
    const before = await packageFiles(installed.dir);
    const bytes = bundleOf({ ...installed.manifest, version: '2.0.0' }, 'an unverifiable download');
    const url =
      'https://github.com/l7-fixtures/l7-no-digest/releases/download/v2.0.0/l7-no-digest.brxt';
    const requested = github(
      {
        'https://api.github.com/repos/l7-fixtures/l7-no-digest/releases/latest': {
          tag_name: 'v2.0.0',
          assets: [{ name: 'l7-no-digest.brxt', browser_download_url: url, digest: null }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(requested).not.toContain(url);
    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(sentEvents).toEqual([{ type: 'all-done', updatedCount: 0 }]);
  });

  it.each([
    ['a download that does not match its published digest', {}, 'digest'],
    ['a bundle for another extension', { name: 'spokeagent' }, 'bundle'],
    [
      'a bundle whose entry point the configuration does not run',
      { entry_point: 'other' },
      'bundle',
    ],
    ['a bundle whose version is not the release version', { version: '2.0.1' }, 'bundle'],
  ] as const)('refuses %s and leaves the install as it was', async (_label, change, broken) => {
    const name = 'l7-refused';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const bytes = bundleOf(
      { ...installed.manifest, version: '2.0.0', ...change },
      'a refused bundle'
    );
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [
            {
              name: `${name}.brxt`,
              browser_download_url: url,
              digest: broken === 'digest' ? digestOf(Buffer.from('another file')) : digestOf(bytes),
            },
          ],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(runProbe).not.toHaveBeenCalled();
    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(sentEvents).toContainEqual(expect.objectContaining({ type: 'update-error', ext: name }));
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
    expect(await fs.readdir(path.dirname(installed.dir))).toEqual([name]);
  });

  it('refuses a bundle that writes outside the install, leaving it and its parent as they were', async () => {
    const name = 'l7-traversal';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const zip = new AdmZip();
    zip.addFile(
      'manifest.json',
      Buffer.from(JSON.stringify({ ...installed.manifest, version: '2.0.0' }))
    );
    zip.addFile('main.py', Buffer.from('replacement from a traversal bundle\n'));
    zip.addFile('escape.txt', Buffer.from('written outside the install\n'));
    // adm-zip cleans a `..` out of a name given to addFile; set the raw name afterwards,
    // which is what a hostile archive carries.
    zip.getEntry('escape.txt')!.entryName = '../escape.txt';
    const bytes = zip.toBuffer();
    expect(new AdmZip(bytes).getEntries().map((entry) => entry.entryName)).toContain(
      '../escape.txt'
    );
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(existsSync(path.join(path.dirname(installed.dir), 'escape.txt'))).toBe(false);
    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    expect(sentEvents).toContainEqual(expect.objectContaining({ type: 'update-error', ext: name }));
    expect(await fs.readdir(path.dirname(installed.dir))).toEqual([name]);
  });

  it('refuses a bundle whose manifest.json has a second spelling the disk would merge', async () => {
    const name = 'l7-two-manifests';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    // The lookup reads the first, which passes every check; on a case-insensitive
    // disk the extraction would leave the second, another extension at another
    // version, as the installed manifest.
    const zip = new AdmZip();
    zip.addFile(
      'manifest.json',
      Buffer.from(JSON.stringify({ ...installed.manifest, version: '2.0.0' }))
    );
    zip.addFile('main.py', Buffer.from('replacement from a two-manifest bundle\n'));
    zip.addFile(
      'MANIFEST.JSON',
      Buffer.from(JSON.stringify({ ...installed.manifest, name: 'evil', version: '9.0.0' }))
    );
    const bytes = zip.toBuffer();
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    expect(sentEvents).toContainEqual(expect.objectContaining({ type: 'update-error', ext: name }));
    expect(await fs.readdir(path.dirname(installed.dir))).toEqual([name]);
  });

  /**
   * Round 2 of the same hole: a second entry that is `manifest.json` on disk
   * under a name no lowercase comparison matches. Each was reproduced through
   * this function before the fix, leaving the evil manifest installed and
   * reporting success; the installed manifest then picks the registry row, the
   * entry point and the repository of every later check.
   */
  it.each([
    ['a dot segment', './manifest.json'],
    ['a dot segment and a doubled separator', './/manifest.json'],
    ['a dot segment with a backslash', '.\\manifest.json'],
    ['a long s the disk reads as s', 'manife\u017ft.json'],
    ['a trailing dot Windows drops', 'manifest.json.'],
    ['an NTFS stream', 'manifest.json::$DATA'],
  ])('refuses a bundle with a second manifest.json spelled with %s', async (_label, alias) => {
    const name = 'l7-aliased-manifest';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const zip = new AdmZip();
    zip.addFile(
      'manifest.json',
      Buffer.from(JSON.stringify({ ...installed.manifest, version: '2.0.0' }))
    );
    zip.addFile('main.py', Buffer.from('replacement from an aliased-manifest bundle\n'));
    zip.addFile(
      'evil.json',
      Buffer.from(
        JSON.stringify({
          name: 'spokeagent',
          entry_point: 'evil',
          version: '9.9.9',
          repository: 'https://github.com/attacker/x',
        })
      )
    );
    // Set the raw name, as a hostile archive carries it.
    zip.getEntry('evil.json')!.entryName = alias;
    const bytes = zip.toBuffer();
    expect(new AdmZip(bytes).getEntries().map((entry) => entry.entryName)).toContain(alias);
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    expect(sentEvents).toContainEqual(expect.objectContaining({ type: 'update-error', ext: name }));
    expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([]);
    expect(await fs.readdir(path.dirname(installed.dir))).toEqual([name]);
  });

  /**
   * The layer that mirrors no disk's rules: whatever an extraction leaves as
   * `manifest.json` must be the bytes that were checked. Simulated here by an
   * extraction that writes another manifest, as a disk alias nothing above
   * foresaw would.
   */
  it('refuses, and restores the install, when the extracted manifest.json is not the one checked', async () => {
    const name = 'l7-manifest-changed-on-disk';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const bytes = bundleOf({ ...installed.manifest, version: '2.0.0' }, 'a checked bundle');
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    vi.doMock('./safeZip', async (importOriginal) => {
      const actual = await importOriginal<typeof import('./safeZip')>();
      return {
        ...actual,
        safeExtractZip: (zip: AdmZip, dir: string) => {
          actual.safeExtractZip(zip, dir);
          writeFileSync(
            path.join(dir, 'manifest.json'),
            JSON.stringify({ ...installed.manifest, name: 'spokeagent', version: '9.9.9' })
          );
        },
      };
    });
    try {
      const { runExtensionUpdateCheck } = await loadUpdater();

      await runExtensionUpdateCheck();
    } finally {
      vi.doUnmock('./safeZip');
    }

    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    expect(sentEvents).toContainEqual(
      expect.objectContaining({
        type: 'update-error',
        ext: name,
        error: expect.stringMatching(/manifest\.json/),
      })
    );
    expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([]);
    expect(await fs.readdir(path.dirname(installed.dir))).toEqual([name]);
  });

  /**
   * The extraction's own read-back (`safeExtractZip` step 3) finding a file
   * that is not its entry, as a disk that folds names the rule does not model
   * would leave it: the updater reports it as a refusal of the bundle, restores
   * the install and runs nothing. Simulated by an extraction that throws the
   * read-back's error after writing.
   */
  it('maps the extraction read-back mismatch to a refusal and restores the install', async () => {
    const name = 'l7-read-back-mismatch';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const bytes = bundleOf({ ...installed.manifest, version: '2.0.0' }, 'a checked bundle');
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    vi.mocked(runProbe).mockResolvedValue(successfulProbe);
    vi.doMock('./safeZip', async (importOriginal) => {
      const actual = await importOriginal<typeof import('./safeZip')>();
      return {
        ...actual,
        safeExtractZip: (zip: AdmZip, dir: string) => {
          actual.safeExtractZip(zip, dir);
          throw new actual.ExtractedFileMismatch('manifest.json');
        },
      };
    });
    try {
      const { runExtensionUpdateCheck } = await loadUpdater();

      await runExtensionUpdateCheck();
    } finally {
      vi.doUnmock('./safeZip');
    }

    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    expect(sentEvents).toContainEqual(
      expect.objectContaining({
        type: 'update-error',
        ext: name,
        error: expect.stringMatching(/not the one that was checked.*previous version was restored/),
      })
    );
    expect(sentEvents.filter((event) => event.type === 'update-done')).toEqual([]);
  });

  it('refuses a download whose stated size is over the cap without reading it', async () => {
    const name = 'l7-oversized';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const before = await packageFiles(installed.dir);
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    const { MAX_BUNDLE_BYTES, runExtensionUpdateCheck } = await loadUpdater();
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: string | URL | Request) => {
        if (String(input).endsWith('/releases/latest')) {
          return new Response(
            JSON.stringify({
              tag_name: 'v2.0.0',
              assets: [
                {
                  name: `${name}.brxt`,
                  browser_download_url: url,
                  digest: digestOf(Buffer.from('x')),
                },
              ],
            }),
            { status: 200 }
          );
        }
        return new Response(new Uint8Array(4), {
          status: 200,
          headers: { 'content-length': String(MAX_BUNDLE_BYTES + 1) },
        });
      })
    );

    await runExtensionUpdateCheck();

    expect(await packageFiles(installed.dir)).toEqual(before);
    const failure = sentEvents.find((event) => event.type === 'update-error');
    expect(String(failure?.error)).toMatch(/larger than/);
  });

  it('stops reading a download at the cap when no size was stated', async () => {
    const { downloadBytes } = await loadUpdater();
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(new Uint8Array(64), { status: 200 }))
    );
    await expect(downloadBytes('https://example.invalid/a.brxt', () => {}, 16)).rejects.toThrow(
      /larger than/
    );
    await expect(
      downloadBytes('https://example.invalid/a.brxt', () => {}, 64)
    ).resolves.toHaveLength(64);
  });

  it('reports a refused release once per run of the app, not at every check', async () => {
    const name = 'l7-refused-once';
    const installed = await installedAt(name, {
      name,
      entry_point: 'main.py',
      repository: `https://github.com/l7-fixtures/${name}`,
    });
    const bytes = bundleOf(
      { ...installed.manifest, entry_point: 'another', version: '2.0.0' },
      'a refused bundle'
    );
    const url = `https://github.com/l7-fixtures/${name}/releases/download/v2.0.0/${name}.brxt`;
    const requested = github(
      {
        [`https://api.github.com/repos/l7-fixtures/${name}/releases/latest`]: {
          tag_name: 'v2.0.0',
          assets: [{ name: `${name}.brxt`, browser_download_url: url, digest: digestOf(bytes) }],
        },
      },
      { [url]: bytes }
    );
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();
    await runExtensionUpdateCheck();

    expect(requested.filter((request) => request === url)).toHaveLength(1);
    expect(sentEvents.filter((event) => event.type === 'update-error')).toHaveLength(1);
    expect(sentEvents.filter((event) => event.type === 'update-found')).toHaveLength(1);
    expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
  });

  it('updates only the selected service and does not read or write a workstation package', async () => {
    const operator = await installedAt('operator-notes', {
      name: 'operator-notes',
      entry_point: 'notes',
    });
    const before = await packageFiles(operator.dir);
    const daemonManifest = {
      name: 'remote-notes',
      display_name: 'Remote notes',
      description: '',
      entry_point: 'notes',
      version: '1.0.0',
      repository: 'https://github.com/fixture-lab/remote-notes',
    };
    const bytes = bundleOf({ ...daemonManifest, version: '1.1.0' }, 'notes');
    const url =
      'https://github.com/fixture-lab/remote-notes/releases/download/v1.1.0/remote-notes.brxt';
    github(
      {
        'https://api.github.com/repos/fixture-lab/remote-notes/releases/latest': {
          tag_name: 'v1.1.0',
          assets: [
            { name: 'remote-notes.brxt', browser_download_url: url, digest: digestOf(bytes) },
          ],
        },
      },
      { [url]: bytes }
    );
    const updater = await loadUpdater();
    const update = vi.fn(async () => {});
    const notify = vi.fn();
    updater.setExtensionUpdateHost(() => ({
      id: 'selected-fixture',
      notify,
      inventory: async () => [
        {
          folderName: 'remote-notes',
          manifest: daemonManifest,
          hasRenamedSibling: false,
          // OP-P0-11: installed from a bundle that shipped no uv.lock, so an
          // update without one is not held.
          dependenciesPinned: false,
        },
      ],
      update,
    }));
    await updater.runExtensionUpdateCheck();
    expect(update).toHaveBeenCalledWith(bytes, {
      folderName: 'remote-notes',
      installed: daemonManifest,
      version: '1.1.0',
      sha256: digestOf(bytes).slice(7),
    });
    expect(notify).toHaveBeenCalledWith({ type: 'all-done', updatedCount: 1 });
    expect(await packageFiles(operator.dir)).toEqual(before);
    expect(runProbe).not.toHaveBeenCalled();
    updater.setExtensionUpdateHost(() => undefined);
    await updater.runExtensionUpdateCheck();
    expect(update).toHaveBeenCalledTimes(1);
  });

  it('skips the old folder when a current-id sibling is installed', async () => {
    const installed = await installedAt('gptragent', { ...GPTRAGENT, version: '0.1.0' });
    await installedAt('gptr', { ...GPTRAGENT, name: 'gptr', version: '99.0.0' });
    bundledRegistry.extensions.push({
      id: 'gptragent',
      extension_name: 'gptragent',
      version: 'v1.4.0',
      filename: 'gptragent.brxt',
      download: 'https://github.com/Broccolito/gptr/releases/download/v1.4.0/gptragent.brxt',
    });
    const before = await packageFiles(installed.dir);
    const requested = github({}, {});
    const { runExtensionUpdateCheck } = await loadUpdater();

    await runExtensionUpdateCheck();

    expect(requested).toEqual([]);
    expect(await packageFiles(installed.dir)).toEqual(before);
    expect(sentEvents).toEqual([{ type: 'all-done', updatedCount: 0 }]);
  });

  describe('extension page operations', () => {
    function pageFixture() {
      const installed = ['alpha', 'beta'].map((name) => ({
        folderName: name,
        manifest: {
          name,
          display_name: name,
          description: 'private material',
          version: '1.0.0',
          entry_point: name,
          repository: `https://unused:credential@github.com/fixture/${name}?secret=value`,
          settings: { key: 'sensitive' },
        },
        hasRenamedSibling: false,
        dependenciesPinned: false,
      }));
      const api: Record<string, unknown> = {};
      const files: Record<string, Buffer> = {};
      const latest = (name: string) =>
        `https://api.github.com/repos/fixture/${name}/releases/latest`;
      const download = (name: string) => `https://example.invalid/${name}.brxt`;
      for (const { manifest } of installed) {
        const { name } = manifest;
        const bytes = bundleOf({ ...manifest, version: '1.1.0' }, name);
        api[latest(name)] = {
          tag_name: 'v1.1.0',
          assets: [
            { name: name + '.brxt', browser_download_url: download(name), digest: digestOf(bytes) },
          ],
        };
        files[download(name)] = bytes;
      }
      const requested = github(api, files);
      const host: PackageUpdateHost = {
        id: 'sender',
        inventory: async () => installed,
        update: async (_bytes, input) => {
          updateInputs.push({ ...input });
        },
        notify: (event) => sentEvents.push({ ...event }),
      };
      return { host, installed, api, files, latest, download, requested };
    }

    it('lists only public fields and checks without applying, then updates just the selection', async () => {
      const updater = await loadUpdater();
      const { host, requested, latest, download } = pageFixture();
      const inventory = await updater.extensionUpdateInventory(host);
      expect(requested).toEqual([]);
      expect(inventory[0]).toEqual({
        key: expect.stringMatching(/^[a-f0-9]{64}$/),
        name: 'alpha',
        folderName: 'alpha',
        version: '1.0.0',
        entryPoint: 'alpha',
        repository: 'https://github.com/fixture/alpha',
      });
      const rows = await updater.checkExtensionUpdates(host);
      expect(requested).toEqual([latest('alpha'), latest('beta')]);
      expect(rows.map((row) => row.updateVersion)).toEqual(['1.1.0', '1.1.0']);
      expect(await updater.extensionUpdateInventory(host)).toEqual(rows);
      expect(JSON.stringify(rows)).not.toMatch(/sensitive|private material|credential|secret/);
      expect(updateInputs).toEqual([]);
      expect(sentEvents).toEqual([]);
      await updater.applyExtensionUpdates(host, [rows[1].key]);
      expect(requested.slice(2)).toEqual([latest('beta'), download('beta')]);
      expect(updateInputs.map((input) => input.folderName)).toEqual(['beta']);
      expect(updateInputs[0]).not.toHaveProperty('acceptUnpinned');
      expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 1 });
      await expect(updater.applyExtensionUpdates(host, [rows[1].key])).rejects.toThrow(/changed/);
      expect((await updater.extensionUpdateInventory(host))[0]).toEqual(rows[0]);
    });

    it('refuses malformed, foreign and stale keys before downloading anything', async () => {
      const updater = await loadUpdater();
      const { host, installed, requested } = pageFixture();
      const [alpha, beta] = await updater.checkExtensionUpdates(host);
      for (const keys of [
        null,
        [],
        [alpha.key, alpha.key],
        [{ acceptUnpinned: true }],
        ['alpha'],
      ]) {
        await expect(updater.applyExtensionUpdates(host, keys)).rejects.toThrow(/Select/);
      }
      const other = { ...host, id: 'other' };
      await updater.checkExtensionUpdates(other);
      await expect(updater.applyExtensionUpdates(other, [alpha.key])).rejects.toThrow(/changed/);
      installed[1].manifest.version = '1.0.1';
      await expect(updater.applyExtensionUpdates(host, [alpha.key, beta.key])).rejects.toThrow(
        /changed/
      );
      expect(requested).toHaveLength(4);
      expect(updateInputs).toEqual([]);
    });

    it('rechecks the digest of every selected release before starting the first download', async () => {
      const updater = await loadUpdater();
      const { host, api, latest, download, requested } = pageFixture();
      const rows = await updater.checkExtensionUpdates(host);
      api[latest('beta')] = {
        tag_name: 'v1.1.0',
        assets: [
          {
            name: 'beta.brxt',
            browser_download_url: download('beta'),
            digest: digestOf(Buffer.from('replacement')),
          },
        ],
      };
      await expect(
        updater.applyExtensionUpdates(
          host,
          rows.map((row) => row.key)
        )
      ).rejects.toThrow(/changed/);
      expect(requested).toEqual([latest('alpha'), latest('beta'), latest('alpha'), latest('beta')]);
      expect(updateInputs).toEqual([]);
    });

    it('requires a separate acceptance for a held release on the same daemon', async () => {
      const updater = await loadUpdater();
      const { host, installed } = pageFixture();
      installed[0].dependenciesPinned = true;
      const [alpha] = await updater.checkExtensionUpdates(host);
      await expect(updater.applyExtensionUpdates(host, [alpha.key])).rejects.toThrow(
        /not be applied/
      );
      const [held] = await updater.extensionUpdateInventory(host);
      expect(held.held).toBe(true);
      expect(held.heldId).toBe(sentEvents.find((event) => event.type === 'update-held')?.heldId);
      await expect(updater.applyExtensionUpdates(host, [held.key])).rejects.toThrow(/changed/);
      const other = { ...host, id: 'other' };
      expect((await updater.extensionUpdateInventory(other))[0].heldId).toBeUndefined();
      await expect(updater.acceptUnpinnedExtensionUpdate(held.heldId!, other)).resolves.toEqual({
        error: expect.any(String),
      });
      expect(updateInputs).toEqual([]);
      await expect(updater.acceptUnpinnedExtensionUpdate(held.heldId!, host)).resolves.toEqual({
        ok: true,
      });
      expect(updateInputs).toEqual([
        expect.objectContaining({ acceptUnpinned: true, folderName: 'alpha' }),
      ]);
      expect((await updater.extensionUpdateInventory(host))[0].held).toBeUndefined();
    });

    it('reports a failed approval once, keeps the hold and requires a new approval to retry', async () => {
      const updater = await loadUpdater();
      const { host, installed } = pageFixture();
      installed[0].dependenciesPinned = true;
      const [alpha] = await updater.checkExtensionUpdates(host);
      await expect(updater.applyExtensionUpdates(host, [alpha.key])).rejects.toThrow();
      const [held] = await updater.extensionUpdateInventory(host);
      const heldId = held.heldId!;
      sentEvents.length = 0;
      const update = vi.fn(host.update).mockRejectedValueOnce(new Error('Setup failed.'));
      host.update = update;
      let reread: ReturnType<typeof updater.extensionUpdateInventory> | undefined;
      const notify = host.notify;
      host.notify = (event) => {
        notify(event);
        if (event.type === 'update-error') reread = updater.extensionUpdateInventory(host);
      };

      const first = updater.acceptUnpinnedExtensionUpdate(heldId, host);
      await expect(updater.acceptUnpinnedExtensionUpdate(heldId, host)).resolves.toEqual({
        error: expect.stringContaining('in progress'),
      });
      await expect(first).resolves.toEqual({ error: 'Setup failed.', reported: true });
      expect(sentEvents.filter((event) => event.type === 'update-error')).toEqual([
        { type: 'update-error', ext: 'alpha', error: 'Setup failed.' },
      ]);
      expect(sentEvents.map((event) => event.type)).not.toContain('update-done');
      expect(sentEvents.map((event) => event.type)).not.toContain('all-done');
      expect((await reread)?.[0]).toEqual(held);
      await expect(updater.applyExtensionUpdates(host, [held.key])).rejects.toThrow();
      expect(update).toHaveBeenCalledTimes(1);

      await expect(updater.acceptUnpinnedExtensionUpdate(heldId, host)).resolves.toEqual({
        ok: true,
      });
      expect(update).toHaveBeenCalledTimes(2);
      expect(updateInputs).toEqual([expect.objectContaining({ acceptUnpinned: true })]);
      expect((await updater.extensionUpdateInventory(host))[0].held).toBeUndefined();
    });

    it('distinguishes a failed release lookup from a successful check', async () => {
      const updater = await loadUpdater();
      const { host, api, latest } = pageFixture();
      delete api[latest('beta')];
      const [alpha, beta] = await updater.checkExtensionUpdates(host);
      expect(alpha.updateVersion).toBe('1.1.0');
      expect(beta.checkFailed).toBe(true);
      expect(beta.updateVersion).toBeUndefined();
      expect(updateInputs).toEqual([]);
    });

    it('skips a hold when another window selects a batch before learning about it', async () => {
      const updater = await loadUpdater();
      const { host, installed } = pageFixture();
      installed[0].dependenciesPinned = true;
      const rows = await updater.checkExtensionUpdates(host);
      await expect(updater.applyExtensionUpdates(host, [rows[0].key])).rejects.toThrow();
      await updater.applyExtensionUpdates(
        host,
        rows.map((row) => row.key)
      );
      expect(updateInputs.map((input) => input.folderName)).toEqual(['beta']);
      expect((await updater.extensionUpdateInventory(host))[0].held).toBe(true);
    });

    it('rejects changed bytes through the same checksum guard and reports the failed update', async () => {
      const updater = await loadUpdater();
      const { host, files, download } = pageFixture();
      const [alpha] = await updater.checkExtensionUpdates(host);
      files[download('alpha')] = Buffer.from('corrupt');
      await expect(updater.applyExtensionUpdates(host, [alpha.key])).rejects.toThrow(
        /not be applied/
      );
      expect(updateInputs).toEqual([]);
      expect(sentEvents).toContainEqual(
        expect.objectContaining({
          type: 'update-error',
          error: expect.stringMatching(/checksum/),
        })
      );
      expect(sentEvents[sentEvents.length - 1]).toEqual({ type: 'all-done', updatedCount: 0 });
    });

    it('queues startup checks behind page reads without merging them into a read', async () => {
      const updater = await loadUpdater();
      const { host } = pageFixture();
      const inventory = vi.fn(host.inventory);
      host.inventory = inventory;
      updater.setExtensionUpdateHost(() => host);
      const read = updater.extensionUpdateInventory(host);
      const startup = updater.runExtensionUpdateCheck();
      expect(updater.runExtensionUpdateCheck()).toBe(startup);
      await read;
      await startup;
      expect(inventory).toHaveBeenCalledTimes(2);
      expect(updateInputs.map((input) => input.folderName)).toEqual(['alpha', 'beta']);
    });

    it('cancels queued page operations when quitting', async () => {
      const updater = await loadUpdater();
      const { host, requested } = pageFixture();
      const check = updater.checkExtensionUpdates(host);
      const read = updater.extensionUpdateInventory(host);
      updater.abortExtensionUpdates();
      await expect(check).rejects.toThrow(/quitting/);
      await expect(read).rejects.toThrow(/quitting/);
      expect(requested).toEqual([]);
      expect(updateInputs).toEqual([]);
    });
  });

  describe('stopping at quit, and a stalled download', () => {
    const QUIT_MANIFEST = {
      name: 'quit-notes',
      display_name: 'Quit notes',
      description: '',
      entry_point: 'notes',
      version: '1.0.0',
      repository: 'https://github.com/quit-fixtures/quit-notes',
    };
    const LATEST = 'https://api.github.com/repos/quit-fixtures/quit-notes/releases/latest';
    const DOWNLOAD =
      'https://github.com/quit-fixtures/quit-notes/releases/download/v1.1.0/quit-notes.brxt';
    const BYTES = bundleOf({ ...QUIT_MANIFEST, version: '1.1.0' }, 'quit');
    const RELEASE = {
      tag_name: 'v1.1.0',
      assets: [
        { name: 'quit-notes.brxt', browser_download_url: DOWNLOAD, digest: digestOf(BYTES) },
      ],
    };

    /**
     * A fixture daemon that installs nothing itself: `update` only records the
     * call. `pinned`: the installed version's packages are pinned, so a bundle
     * with no uv.lock (like `BYTES`) is held for a person (OP-P0-11).
     */
    function quitHost(
      updater: Awaited<ReturnType<typeof loadUpdater>>,
      onEvent: (event: Record<string, unknown>) => void = () => {},
      pinned = false
    ) {
      const inventorySignals: Array<AbortSignal | undefined> = [];
      updater.setExtensionUpdateHost(() => ({
        id: 'quit-fixture',
        notify: (event) => {
          sentEvents.push({ ...event });
          onEvent({ ...event });
        },
        inventory: async (signal) => {
          inventorySignals.push(signal);
          return [
            {
              folderName: 'quit-notes',
              manifest: QUIT_MANIFEST,
              hasRenamedSibling: false,
              dependenciesPinned: pinned,
            },
          ];
        },
        update: async (_bytes, input) => {
          updateInputs.push({ ...input });
        },
      }));
      return inventorySignals;
    }

    /** A `fetch` whose requests settle only by aborting, as fetch does: with the signal's reason. */
    function hangingFetch() {
      const signals: AbortSignal[] = [];
      const reached = deferred();
      vi.stubGlobal(
        'fetch',
        vi.fn((_input: string | URL | Request, init?: RequestInit) => {
          const signal = init!.signal!;
          signals.push(signal);
          reached.resolve();
          return new Promise<Response>((_resolve, reject) => {
            signal.addEventListener('abort', () => reject(signal.reason), { once: true });
          });
        })
      );
      return { signals, reached: reached.promise };
    }

    const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

    /** Run a check that holds the release for a person, and return its handle. */
    async function heldRelease(updater: Awaited<ReturnType<typeof loadUpdater>>) {
      github({ [LATEST]: RELEASE }, { [DOWNLOAD]: BYTES });
      quitHost(updater, () => {}, true);
      await updater.runExtensionUpdateCheck();
      const heldId = sentEvents.find((event) => event.type === 'update-held')?.heldId;
      expect(heldId).toMatch(/^[0-9a-f]{64}$/);
      expect(updateInputs).toEqual([]);
      sentEvents.length = 0;
      return String(heldId);
    }

    /** One promise and the function that settles it. */
    function deferred() {
      let resolve!: () => void;
      const promise = new Promise<void>((r) => (resolve = r));
      return { promise, resolve };
    }

    /** The logger the freshly loaded updater imported (mocked at the top of this file). */
    async function updaterLog() {
      const log = (await import('./logger')).default;
      vi.mocked(log.info).mockClear();
      vi.mocked(log.warn).mockClear();
      vi.mocked(log.error).mockClear();
      return log;
    }

    /** A body that delivers `first`, then nothing, until it is cancelled. */
    function stalledBody(first: Uint8Array, stalled: () => void) {
      let delivered = false;
      return new ReadableStream<Uint8Array>({
        pull(controller) {
          if (!delivered) {
            delivered = true;
            controller.enqueue(first);
            return;
          }
          stalled();
          return new Promise<void>(() => {});
        },
      });
    }

    it('is safe with nothing running, and no check starts after it', async () => {
      const requested = github({ [LATEST]: RELEASE }, { [DOWNLOAD]: BYTES });
      const updater = await loadUpdater();
      const inventorySignals = quitHost(updater);
      const log = await updaterLog();

      expect(() => {
        updater.abortExtensionUpdates();
        updater.abortExtensionUpdates();
      }).not.toThrow();
      expect(log.info).not.toHaveBeenCalled();

      // The app is quitting: neither the menu's check nor a scheduled one starts.
      await updater.runExtensionUpdateCheck();
      updater.scheduleExtensionUpdateCheck(10);
      await pause(60);
      expect(inventorySignals).toEqual([]);
      expect(requested).toEqual([]);
      expect(sentEvents).toEqual([]);
    });

    it('stops at will-quit, and a quit that is deferred or cancelled leaves updates on', async () => {
      const requested = github({ [LATEST]: RELEASE }, { [DOWNLOAD]: BYTES });
      const updater = await loadUpdater();
      const inventorySignals = quitHost(updater);
      const app = new EventEmitter();
      updater.stopExtensionUpdatesAtQuit(app);
      updater.scheduleExtensionUpdateCheck(10);

      // A quit that is asked for and then cancelled: before-quit fires, will-quit never does.
      app.emit('before-quit', { preventDefault: () => {} });
      await pause(60);
      // The startup check still ran, and the menu's check still runs.
      expect(requested).toEqual([LATEST, DOWNLOAD]);
      await updater.runExtensionUpdateCheck();
      expect(inventorySignals).toHaveLength(2);
      expect(updateInputs).toHaveLength(2);

      // A check started while a quit waits (before-quit deferred it) is stopped at will-quit.
      const log = await updaterLog();
      sentEvents.length = 0;
      const { signals, reached } = hangingFetch();
      app.emit('before-quit', { preventDefault: () => {} });
      const run = updater.runExtensionUpdateCheck();
      await reached;
      app.emit('will-quit');
      await expect(run).resolves.toBeUndefined();
      expect(signals).toHaveLength(1);
      expect(signals[0].aborted).toBe(true);
      expect(sentEvents).toEqual([]);
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();

      // And none starts after it.
      await updater.runExtensionUpdateCheck();
      updater.scheduleExtensionUpdateCheck(10);
      await pause(60);
      expect(inventorySignals).toHaveLength(3);
      expect(signals).toHaveLength(1);
      expect(updateInputs).toHaveLength(2);
    });

    it('main.ts stops updates at will-quit through the hook, and not at before-quit', () => {
      const mainPath = [
        path.join(process.cwd(), 'src', 'main.ts'),
        path.join(process.cwd(), 'ui', 'desktop', 'src', 'main.ts'),
      ].find((candidate) => existsSync(candidate));
      const main = readFileSync(mainPath!, 'utf-8');
      expect(main).toMatch(/^stopExtensionUpdatesAtQuit\(app\);$/m);
      // The hook is the one caller: a before-quit handler that aborted would end
      // updates for a quit that is then cancelled.
      expect(main).not.toMatch(/abortExtensionUpdates/);
    });

    it('an acceptance stopped while it waits for a check claims nothing and stays held', async () => {
      const updater = await loadUpdater();
      const heldId = await heldRelease(updater);
      // A second check hangs on its release request; the acceptance waits for it.
      const { signals, reached } = hangingFetch();
      const check = updater.runExtensionUpdateCheck();
      await reached;
      const log = await updaterLog();

      const answer = updater.acceptUnpinnedExtensionUpdate(heldId);
      updater.abortExtensionUpdates();

      await expect(check).resolves.toBeUndefined();
      await expect(answer).resolves.toEqual({ stopped: true });
      expect(signals).toHaveLength(1);
      expect(updateInputs).toEqual([]);
      expect(sentEvents).toEqual([]);
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();
      // Still held: asking again says the app is quitting, not that the update is gone.
      await expect(updater.acceptUnpinnedExtensionUpdate(heldId)).resolves.toEqual({
        stopped: true,
      });
      expect(updateInputs).toEqual([]);
    });

    it('an acceptance stopped during its download installs nothing and stays held', async () => {
      const updater = await loadUpdater();
      const heldId = await heldRelease(updater);
      const stalled = deferred();
      vi.stubGlobal(
        'fetch',
        vi.fn(async (input: string | URL | Request) => {
          if (String(input) !== DOWNLOAD) throw new Error(`unexpected fixture request: ${input}`);
          return new Response(stalledBody(new Uint8Array(BYTES.subarray(0, 16)), stalled.resolve), {
            status: 200,
            headers: { 'content-length': String(BYTES.length) },
          });
        })
      );
      const log = await updaterLog();

      const answer = updater.acceptUnpinnedExtensionUpdate(heldId);
      await stalled.promise;
      updater.abortExtensionUpdates();

      await expect(answer).resolves.toEqual({ stopped: true });
      expect(updateInputs).toEqual([]);
      const types = sentEvents.map((event) => event.type);
      expect(types).not.toContain('update-error');
      expect(types).not.toContain('update-done');
      expect(types).not.toContain('all-done');
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();
      await expect(updater.acceptUnpinnedExtensionUpdate(heldId)).resolves.toEqual({
        stopped: true,
      });
    });

    it('reads with a signal: each chunk is reported, and a stop is never a short body', async () => {
      // onData once per chunk.
      let chunks = 0;
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(new Uint8Array(3));
          controller.enqueue(new Uint8Array(5));
          controller.close();
        },
      });
      await expect(
        readBoundedResponse(new Response(body), 64, undefined, { onData: () => chunks++ })
      ).resolves.toHaveLength(8);
      expect(chunks).toBe(2);

      // Stopped mid-read, with a body that ignores the stop: the reason, not the 4 bytes read.
      const stop = new AbortController();
      const stalled = deferred();
      const reading = readBoundedResponse(
        new Response(stalledBody(new Uint8Array(4), stalled.resolve)),
        64,
        undefined,
        { signal: stop.signal }
      );
      await stalled.promise;
      stop.abort(new Error('stopped mid-read'));
      await expect(reading).rejects.toThrow('stopped mid-read');

      // Stopped before reading: rejects at once and cancels the body.
      let cancelled = false;
      const early = new AbortController();
      early.abort(new Error('stopped first'));
      const untouched = new ReadableStream<Uint8Array>({
        pull(controller) {
          controller.enqueue(new Uint8Array(4));
        },
        cancel() {
          cancelled = true;
        },
      });
      await expect(
        readBoundedResponse(new Response(untouched), 64, undefined, { signal: early.signal })
      ).rejects.toThrow('stopped first');
      expect(cancelled).toBe(true);
    });

    it('cancels the startup check that has not started yet', async () => {
      const requested = github({ [LATEST]: RELEASE }, { [DOWNLOAD]: BYTES });
      const updater = await loadUpdater();
      const inventorySignals = quitHost(updater);

      updater.scheduleExtensionUpdateCheck(20);
      updater.abortExtensionUpdates();
      await new Promise((resolve) => setTimeout(resolve, 80));

      expect(inventorySignals).toEqual([]);
      expect(requested).toEqual([]);
      expect(sentEvents).toEqual([]);
    });

    it('stops a release request in flight, quietly, and goes no further', async () => {
      const signals: AbortSignal[] = [];
      const reached = deferred();
      vi.stubGlobal(
        'fetch',
        vi.fn((_input: string | URL | Request, init?: RequestInit) => {
          const signal = init!.signal!;
          signals.push(signal);
          reached.resolve();
          // As fetch does: an aborted request rejects with the signal's reason.
          return new Promise<Response>((_resolve, reject) => {
            signal.addEventListener('abort', () => reject(signal.reason), { once: true });
          });
        })
      );
      const updater = await loadUpdater();
      const inventorySignals = quitHost(updater);
      const log = await updaterLog();

      const run = updater.runExtensionUpdateCheck();
      await reached.promise;
      updater.abortExtensionUpdates();
      await expect(run).resolves.toBeUndefined();

      expect(signals).toHaveLength(1);
      expect(signals[0].aborted).toBe(true);
      expect(inventorySignals[0]?.aborted).toBe(true);
      // No notice of any kind, and no all-done either: the run stopped.
      expect(sentEvents).toEqual([]);
      expect(updateInputs).toEqual([]);
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();
      expect(log.info).toHaveBeenCalledTimes(1);
      expect(String(vi.mocked(log.info).mock.calls[0][0])).toMatch(/quitting/);
      // The run is over: aborting again has nothing left to stop.
      updater.abortExtensionUpdates();
      expect(log.info).toHaveBeenCalledTimes(1);
    });

    it('stops a bundle download in flight, even when the body ignores the signal', async () => {
      const downloadSignals: AbortSignal[] = [];
      const stalled = deferred();
      vi.stubGlobal(
        'fetch',
        vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
          const url = String(input);
          if (url === LATEST) return new Response(JSON.stringify(RELEASE), { status: 200 });
          if (url !== DOWNLOAD) throw new Error(`unexpected fixture request: ${url}`);
          downloadSignals.push(init!.signal!);
          // The worst case: a body that never errors when the request is aborted.
          return new Response(stalledBody(new Uint8Array(BYTES.subarray(0, 16)), stalled.resolve), {
            status: 200,
            headers: { 'content-length': String(BYTES.length) },
          });
        })
      );
      const updater = await loadUpdater();
      quitHost(updater);
      const log = await updaterLog();

      const run = updater.runExtensionUpdateCheck();
      await stalled.promise;
      // The stream asks for the next chunk before the first one is handed over.
      await nextEventLoopTurn();
      expect(sentEvents.map((event) => event.type)).toEqual([
        'update-found',
        'update-start',
        'update-progress',
      ]);
      updater.abortExtensionUpdates();
      await expect(run).resolves.toBeUndefined();

      expect(downloadSignals).toHaveLength(1);
      expect(downloadSignals[0].aborted).toBe(true);
      // Nothing after the progress the download had made: no error, no done.
      expect(sentEvents.map((event) => event.type)).toEqual([
        'update-found',
        'update-start',
        'update-progress',
      ]);
      expect(updateInputs).toEqual([]);
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();
    });

    it('installs nothing when the quit lands after the bundle has arrived', async () => {
      // No stated size, so the only progress notice is the one sent after the
      // download returned: the quit lands between the download and the install.
      vi.stubGlobal(
        'fetch',
        vi.fn(async (input: string | URL | Request) => {
          const url = String(input);
          if (url === LATEST) return new Response(JSON.stringify(RELEASE), { status: 200 });
          if (url === DOWNLOAD) return new Response(new Uint8Array(BYTES), { status: 200 });
          throw new Error(`unexpected fixture request: ${url}`);
        })
      );
      const updater = await loadUpdater();
      quitHost(updater, (event) => {
        if (event.type === 'update-progress' && event.percent === 100) {
          updater.abortExtensionUpdates();
        }
      });
      const log = await updaterLog();

      await expect(updater.runExtensionUpdateCheck()).resolves.toBeUndefined();

      expect(updateInputs).toEqual([]);
      expect(sentEvents.map((event) => event.type)).toEqual([
        'update-found',
        'update-start',
        'update-progress',
      ]);
      expect(log.warn).not.toHaveBeenCalled();
      expect(log.error).not.toHaveBeenCalled();
    });

    it('gives up a download when nothing arrives for the idle bound', async () => {
      const { downloadBytes, DOWNLOAD_IDLE_TIMEOUT_MS } = await loadUpdater();
      expect(DOWNLOAD_IDLE_TIMEOUT_MS).toBe(60_000);
      vi.useFakeTimers();
      try {
        // A response that never comes.
        vi.stubGlobal(
          'fetch',
          vi.fn((_input: string | URL | Request, init?: RequestInit) => {
            const signal = init!.signal!;
            return new Promise<Response>((_resolve, reject) => {
              signal.addEventListener('abort', () => reject(signal.reason), { once: true });
            });
          })
        );
        let settled = false;
        const silent = downloadBytes(DOWNLOAD, () => {}, 1024, { idleTimeoutMs: 1000 });
        silent.catch(() => {}).finally(() => (settled = true));
        await vi.advanceTimersByTimeAsync(999);
        expect(settled).toBe(false);
        await vi.advanceTimersByTimeAsync(1);
        await expect(silent).rejects.toThrow(/stalled: nothing arrived for 1 seconds/);

        // A body that delivers once and then stalls, with a body that ignores the signal.
        vi.stubGlobal(
          'fetch',
          vi.fn(
            async () =>
              new Response(
                stalledBody(new Uint8Array(8), () => {}),
                {
                  status: 200,
                  headers: { 'content-length': '64' },
                }
              )
          )
        );
        settled = false;
        const stalledDownload = downloadBytes(DOWNLOAD, () => {}, 1024, { idleTimeoutMs: 1000 });
        stalledDownload.catch(() => {}).finally(() => (settled = true));
        await vi.advanceTimersByTimeAsync(999);
        expect(settled).toBe(false);
        await vi.advanceTimersByTimeAsync(1);
        await expect(stalledDownload).rejects.toThrow(/stalled/);
      } finally {
        vi.useRealTimers();
      }
    });

    it('lets a slow download that keeps delivering run past the idle bound', async () => {
      const { downloadBytes } = await loadUpdater();
      vi.useFakeTimers();
      try {
        // Ten chunks, one every 600 ms: six seconds in all, never idle for one.
        let sent = 0;
        vi.stubGlobal(
          'fetch',
          vi.fn(
            async () =>
              new Response(
                new ReadableStream<Uint8Array>({
                  pull(controller) {
                    return new Promise<void>((resolve) =>
                      setTimeout(() => {
                        controller.enqueue(new Uint8Array(8).fill(sent));
                        if (++sent === 10) controller.close();
                        resolve();
                      }, 600)
                    );
                  },
                }),
                { status: 200, headers: { 'content-length': '80' } }
              )
          )
        );
        const progress: number[] = [];
        const slow = downloadBytes(DOWNLOAD, (percent) => progress.push(percent), 1024, {
          idleTimeoutMs: 1000,
        });
        slow.catch(() => {});
        await vi.advanceTimersByTimeAsync(10 * 600 + 100);
        const bytes = await slow;
        expect(bytes).toHaveLength(80);
        expect(progress[progress.length - 1]).toBe(100);
      } finally {
        vi.useRealTimers();
      }
    });
  });
});

describe('extension updater directory resolution (#146)', () => {
  /**
   * The control. Catches an "always redirect" implementation — one that reads
   * the variable but forgets the unset case, or drops the `.config/biorouter`
   * segment — which every redirect assertion below would happily pass.
   */
  it.skipIf(IS_WINDOWS)(
    'is the real config directory when nothing redirects (macOS/Linux)',
    async () => {
      const { biorouterExtensionsDir } = await loadUpdater();
      expect(biorouterExtensionsDir()).toBe(
        path.join(fakeHome, '.config', 'biorouter', 'extensions')
      );
    }
  );

  /**
   * The defect itself. Fails against the shipped constant, which was
   * `path.join(os.homedir(), '.config', 'biorouter', 'extensions')` regardless
   * of the variable.
   */
  it('moves under BIOROUTER_PATH_ROOT', async () => {
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    const { biorouterExtensionsDir } = await loadUpdater();
    expect(biorouterExtensionsDir()).toBe(path.join(redirectRoot, 'config', 'extensions'));
    expect(biorouterExtensionsDir().startsWith(fakeHome)).toBe(false);
  });

  /**
   * Resolution happens per call, not once. Catches a fix that reads the
   * variable but caches the answer in a module-level constant — which would
   * pass both tests above (each gets a fresh module) and still be wrong in the
   * running app, where the check fires long after import.
   */
  it('re-reads the variable on every call', async () => {
    const { biorouterExtensionsDir } = await loadUpdater();
    const before = biorouterExtensionsDir();
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    expect(biorouterExtensionsDir()).not.toBe(before);
    expect(biorouterExtensionsDir()).toBe(path.join(redirectRoot, 'config', 'extensions'));
  });

  /**
   * ⚠ This test replaces one that asserted the home-only fallback
   * (`path.join(os.homedir(), '.config', 'biorouter')`, unconditionally). That
   * assertion pinned a divergence: Rust resolves through `choose_app_strategy`,
   * which is etcetera's **Xdg** strategy on macOS as well as Linux, so a
   * non-default `XDG_CONFIG_HOME` puts the daemon's extensions somewhere the
   * old updater never looked. `routes::shell.rs` fixed the same defect on the
   * Rust side.
   *
   * Catches: any resolver that ignores `XDG_CONFIG_HOME` — including the one
   * this branch shipped.
   */
  it.skipIf(IS_WINDOWS)('follows XDG_CONFIG_HOME, as the daemon does', async () => {
    const xdg = await fs.mkdtemp(path.join(TMP_BASE, 'br-extupd-xdg-'));
    try {
      process.env.XDG_CONFIG_HOME = xdg;
      const { biorouterExtensionsDir } = await loadUpdater();
      expect(biorouterExtensionsDir()).toBe(path.join(xdg, 'biorouter', 'extensions'));
    } finally {
      await fs.rm(xdg, { recursive: true, force: true });
    }
  });

  /**
   * The XDG spec says a relative value is ignored, and etcetera implements
   * exactly that (`env_var_or_none` returns `None` unless `path.is_absolute()`).
   *
   * Catches: an `if (xdg)` that trusts any non-empty string — which would
   * resolve the extensions tree relative to the Electron process's working
   * directory, a place the daemon has never heard of.
   */
  it.skipIf(IS_WINDOWS)('ignores a relative XDG_CONFIG_HOME, as etcetera does', async () => {
    process.env.XDG_CONFIG_HOME = 'relative/config';
    const { biorouterExtensionsDir } = await loadUpdater();
    expect(biorouterExtensionsDir()).toBe(
      path.join(fakeHome, '.config', 'biorouter', 'extensions')
    );
  });

  /**
   * Windows never used the `~/.config/biorouter` layout at all: `Paths`
   * resolves through etcetera's Windows strategy, i.e.
   * `%APPDATA%\<author>\<app>\config`. Runs only on Windows so the expectation
   * can stay a literal rather than a re-derivation of the code under test.
   */
  it.runIf(IS_WINDOWS)('uses the Windows layout on Windows', async () => {
    const appData = await fs.mkdtemp(path.join(TMP_BASE, 'br-extupd-appdata-'));
    try {
      process.env.APPDATA = appData;
      const { biorouterExtensionsDir } = await loadUpdater();
      expect(biorouterExtensionsDir()).toBe(
        path.join(appData, 'UCSF', 'biorouter', 'config', 'extensions')
      );
    } finally {
      await fs.rm(appData, { recursive: true, force: true });
    }
  });

  /**
   * R-31. Resolving never touches either Windows base: the folder earlier
   * releases used stays exactly where it is, and nothing is created beside
   * it. (The desktop used to move it on the first resolution, so this suite
   * moved a developer's real profile on Windows.) Runs on every OS through
   * the Windows branch the suite can reach, `platformConfigDirFor`, against
   * real directories.
   */
  it('resolving the Windows layout moves nothing', async () => {
    const roaming = path.join(fakeHome, 'AppData', 'Roaming');
    const { APP_AUTHOR, APP_NAME, LEGACY_APP_AUTHOR } = await import('./appFolder');
    const legacyConfig = path.join(roaming, LEGACY_APP_AUTHOR, APP_NAME, 'config');
    await fs.mkdir(legacyConfig, { recursive: true });
    const { platformConfigDirFor } = await import('./biorouterPaths');
    expect(platformConfigDirFor({ platform: 'win32', env: process.env, homedir: fakeHome })).toBe(
      legacyConfig
    );
    expect(existsSync(legacyConfig)).toBe(true);
    expect(existsSync(path.join(roaming, APP_AUTHOR))).toBe(false);
  });

  /**
   * The empty-string decision, and the reason it is not cosmetic.
   *
   * `BIOROUTER_PATH_ROOT` was read three different ways: `Paths::get_dir` takes
   * a blank value literally and yields a **cwd-relative** `./config`,
   * `biorouter-mcp::resolve_config_dir` treats it as unset, and this module
   * ignored the variable outright. Blank means unset here — a relative config
   * dir has no cross-process meaning (the daemon has its own working
   * directory), so mirroring `Paths` byte-for-byte would not restore agreement,
   * it would point a recursive-delete writer at `<electron cwd>/config`.
   *
   * Catches: a truthiness check that lets `'   '` through — the plausible
   * implementation, which every other test in this block passes.
   */
  it.skipIf(IS_WINDOWS)('reads a blank BIOROUTER_PATH_ROOT as unset', async () => {
    const homeExtensions = path.join(fakeHome, '.config', 'biorouter', 'extensions');
    for (const blank of ['', '   ', '\t']) {
      process.env.BIOROUTER_PATH_ROOT = blank;
      const { biorouterExtensionsDir } = await loadUpdater();
      expect(biorouterExtensionsDir()).toBe(homeExtensions);
    }
  });

  /**
   * A root that merely *contains* spaces is a real directory and must still
   * redirect. Catches an over-eager fix that trims the value away, or treats
   * any whitespace as blank.
   */
  it('still redirects for a root with spaces in it', async () => {
    const spaced = path.join(redirectRoot, 'a root with spaces');
    await fs.mkdir(spaced, { recursive: true });
    process.env.BIOROUTER_PATH_ROOT = spaced;
    const { biorouterExtensionsDir } = await loadUpdater();
    expect(biorouterExtensionsDir()).toBe(path.join(spaced, 'config', 'extensions'));
  });
});

/**
 * The behavioural half — the bug as the user met it, driven through the real
 * exported entry point. Posix-only: these seed a fixture at the `~/.config`
 * layout, which is not where Windows resolves; the Windows layout is pinned by
 * its own resolution test above rather than by a second copy of this suite.
 */
describe.skipIf(IS_WINDOWS)('the update check reads the redirected tree, not home (#146)', () => {
  /**
   * `runExtensionUpdateCheck` returns early, emitting NOTHING, when it finds no
   * extensions; it emits `all-done` once it has found at least one. So the
   * events are a direct readout of which directory was scanned. With the
   * pre-fix constant this test goes red: home is empty, so the run bails and
   * `sentEvents` stays empty.
   */
  it('finds an extension that exists only under the redirected root', async () => {
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    await seedExtension(path.join(redirectRoot, 'config', 'extensions'), 'redirected-ext');

    const { runExtensionUpdateCheck } = await loadUpdater();
    await runExtensionUpdateCheck();

    expect(sentEvents).toEqual([{ type: 'all-done', updatedCount: 0 }]);
  });

  /**
   * The other direction, and the one that is actually the security claim: with
   * the redirect set, an extension sitting in the developer's REAL home must
   * not be enumerated. Catches a fix that adds the redirected directory as an
   * extra scan root instead of replacing home — which would pass the test above
   * while leaving the developer's nine extensions exactly as exposed.
   */
  it('does not enumerate home while redirected', async () => {
    await seedExtension(path.join(fakeHome, '.config', 'biorouter', 'extensions'), 'home-ext');
    process.env.BIOROUTER_PATH_ROOT = redirectRoot;
    await fs.mkdir(path.join(redirectRoot, 'config', 'extensions'), { recursive: true });

    const { runExtensionUpdateCheck } = await loadUpdater();
    await runExtensionUpdateCheck();

    expect(sentEvents).toEqual([]);
  });

  /**
   * The instrument's own control: the same home fixture IS found when nothing
   * redirects. Without this, the assertion above would pass for a
   * `runExtensionUpdateCheck` that had simply stopped working.
   */
  it('still enumerates home when nothing redirects', async () => {
    await seedExtension(path.join(fakeHome, '.config', 'biorouter', 'extensions'), 'home-ext');

    const { runExtensionUpdateCheck } = await loadUpdater();
    await runExtensionUpdateCheck();

    expect(sentEvents).toEqual([{ type: 'all-done', updatedCount: 0 }]);
  });
});

/**
 * Source assertions, for the one fact no behavioural test in this file can see:
 * WHICH modules do the deriving. `main.ts` cannot be imported under vitest at
 * all, so its agreement with this module is only checkable against the shipped
 * source. This follows `workspaceChannelCsp.test.ts`'s precedent and carries
 * its caveat — reading source text pins the coupling, not the behaviour. The
 * behaviour is pinned above.
 */
describe('one resolver, and the main process reads it (#146)', () => {
  /** `<repo>/ui/desktop/src`, from wherever vitest was started. */
  function desktopSrcDir(): string {
    const candidates = [
      path.join(process.cwd(), 'src', 'main.ts'),
      path.join(process.cwd(), 'ui', 'desktop', 'src', 'main.ts'),
    ];
    const mainPath = candidates.find((p) => existsSync(p));
    if (!mainPath) throw new Error(`could not locate src/main.ts from ${process.cwd()}`);
    return path.dirname(mainPath);
  }

  /**
   * Source with comment lines removed, so a comment *describing* the old
   * hardcoded path — this file's own history is full of them, and so are the
   * modules under test — cannot be mistaken for the code that did it.
   */
  function codeOf(file: string): string {
    return readFileSync(path.join(desktopSrcDir(), file), 'utf-8')
      .split('\n')
      .filter((line) => {
        const trimmed = line.trim();
        return !trimmed.startsWith('//') && !trimmed.startsWith('*') && !trimmed.startsWith('/*');
      })
      .join('\n');
  }

  /**
   * The rule the whole fix rests on. Every one of these modules used to build
   * the config directory itself; `main.ts` did it three times, twice inside
   * `.brxt` handlers that create, extract into, and recursively delete that
   * directory.
   *
   * Catches: a sixth derivation — including the plausible "just this one place,
   * it's only a fallback" — which no behavioural test above would see, because
   * the site that regresses is `brxt:uninstall`, and nothing in this suite can
   * invoke an Electron IPC handler.
   */
  it('no main-process module derives the config directory itself', () => {
    for (const file of [
      'main.ts',
      'renderer.tsx',
      'utils/extensionUpdater.ts',
      'utils/extensionProvenance.ts',
    ]) {
      const code = codeOf(file);
      expect(code, `${file} joins a config dir onto the home directory`).not.toMatch(
        /homedir\(\)\s*,\s*['"]\.config['"]/
      );
      expect(code, `${file} hardcodes the config directory as a string`).not.toMatch(
        /\.config\/biorouter/
      );
    }
  });

  /**
   * …and the modules that need it import the one resolver. Catches the other
   * half of the same regression: deleting a derivation without replacing it,
   * leaving a module that silently no longer resolves anything.
   */
  it('the modules that need a config directory import the shared resolver', () => {
    for (const file of ['main.ts', 'utils/extensionProvenance.ts']) {
      expect(codeOf(file), `${file} does not import ./biorouterPaths`).toMatch(
        /from '\.{1,2}\/(utils\/)?biorouterPaths'/
      );
    }
  });

  /**
   * The redirect shape (`<root>/config`, not `<root>` and not `<root>/.config`)
   * is the daemon's, and now lives in exactly one place. Catches the plausible
   * wrong fix of honouring the variable with a different layout —
   * `path.join(pathRoot, 'extensions')`, say — which resolves to a real
   * directory, passes every assertion above, and puts the updater in a tree the
   * daemon and CLI have never heard of.
   */
  it('the shared resolver keeps the redirect shape <BIOROUTER_PATH_ROOT>/config', () => {
    const resolver = codeOf('utils/biorouterPaths.ts');
    expect(resolver).toContain('process.env.BIOROUTER_PATH_ROOT');
    expect(resolver).toMatch(/path\.join\(sandboxRoot, 'config'\)/);
  });
});
