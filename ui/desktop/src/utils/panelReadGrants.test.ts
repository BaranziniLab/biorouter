import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  MAX_PANEL_GRANTS_PER_WINDOW,
  PanelReadGrants,
  agentPanelRequestFields,
  defaultPanelGrantDeps,
  isFilesystemOrVolumeRoot,
  isPanelTabId,
  type PanelGrantDeps,
} from './panelReadGrants';
import { writeFileWithinRoots } from './writeFileWithinRoots';

const folders: string[] = [];

afterEach(async () => {
  await Promise.all(folders.splice(0).map((f) => fs.rm(f, { recursive: true, force: true })));
});

/** A temp folder outside anything the test grants by itself; real path, so comparisons are exact. */
async function tempFolder(): Promise<string> {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), 'biorouter-panel-grants-'));
  folders.push(folder);
  return fsSync.realpathSync(folder);
}

/** Real filesystem, a sensitivity rule the test controls (the real one is tested in pathContainment). */
function deps(sensitive: (p: string) => boolean = () => false): PanelGrantDeps {
  return { ...defaultPanelGrantDeps, isSensitive: sensitive };
}

describe('panel read grants', () => {
  it('grants a picked folder and what is inside it, to that window only', async () => {
    const root = await tempFolder();
    await fs.mkdir(path.join(root, 'data'));
    await fs.writeFile(path.join(root, 'data', 'a.csv'), 'x');
    const grants = new PanelReadGrants(deps());

    expect(await grants.grant(1, path.join(root, 'data'))).toBe(path.join(root, 'data'));
    expect(await grants.covers(1, path.join(root, 'data', 'a.csv'))).toBe(true);
    expect(await grants.covers(1, path.join(root, 'data', 'later.csv'))).toBe(true);
    expect(await grants.covers(1, path.join(root, 'data'))).toBe(true);
    // A sibling whose name starts the same is not inside.
    expect(await grants.covers(1, path.join(root, 'data-old', 'a.csv'))).toBe(false);
    expect(await grants.covers(1, root)).toBe(false);
    // A second window does not have it.
    expect(await grants.covers(2, path.join(root, 'data', 'a.csv'))).toBe(false);
  });

  it('grants a picked file and nothing beside it', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'one.txt'), '1');
    await fs.writeFile(path.join(root, 'two.txt'), '2');
    const grants = new PanelReadGrants(deps());

    expect(await grants.grant(7, path.join(root, 'one.txt'))).toBe(path.join(root, 'one.txt'));
    expect(await grants.covers(7, path.join(root, 'one.txt'))).toBe(true);
    expect(await grants.covers(7, path.join(root, 'two.txt'))).toBe(false);
    expect(await grants.covers(7, path.join(root, 'one.txt', 'x'))).toBe(false);
  });

  it('keeps grants across a reload of the page and drops them when the window closes', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'kept.txt'), 'x');
    const grants = new PanelReadGrants(deps());
    await grants.grant(3, path.join(root, 'kept.txt'));

    // Nothing in the module ends a grant but `forget`, which main calls on `closed` only
    // (registerPanelFilesOwner): a navigation or crash of the page leaves them.
    expect(await grants.covers(3, path.join(root, 'kept.txt'))).toBe(true);
    grants.forget(3);
    expect(await grants.covers(3, path.join(root, 'kept.txt'))).toBe(false);
  });

  it('keeps at most 32 grants a window, dropping the oldest', async () => {
    const root = await tempFolder();
    const grants = new PanelReadGrants(deps());
    for (let index = 0; index <= MAX_PANEL_GRANTS_PER_WINDOW; index += 1) {
      const file = path.join(root, `f${index}.txt`);
      await fs.writeFile(file, String(index));
      await grants.grant(1, file);
    }
    expect(grants.list(1)).toHaveLength(MAX_PANEL_GRANTS_PER_WINDOW);
    expect(await grants.covers(1, path.join(root, 'f0.txt'))).toBe(false);
    expect(await grants.covers(1, path.join(root, 'f1.txt'))).toBe(true);
    // Granting one again moves it to the newest place rather than adding a copy.
    await grants.grant(1, path.join(root, 'f1.txt'));
    const listed = grants.list(1);
    expect(listed[listed.length - 1]?.realPath).toBe(path.join(root, 'f1.txt'));
    expect(grants.list(1)).toHaveLength(MAX_PANEL_GRANTS_PER_WINDOW);
  });

  it('refuses a symbolic link, a missing path, a relative path and a sensitive path', async () => {
    const root = await tempFolder();
    const outside = await tempFolder();
    await fs.writeFile(path.join(outside, 'secret.txt'), 'x');
    await fs.symlink(path.join(outside, 'secret.txt'), path.join(root, 'link.txt'));
    await fs.mkdir(path.join(root, 'keys'));
    const grants = new PanelReadGrants(deps((p) => p.includes(`${path.sep}keys`)));

    expect(await grants.grant(1, path.join(root, 'link.txt'))).toBeNull();
    expect(await grants.grant(1, path.join(root, 'missing.txt'))).toBeNull();
    expect(await grants.grant(1, 'relative/file.txt')).toBeNull();
    expect(await grants.grant(1, '')).toBeNull();
    expect(await grants.grant(1, path.join(root, 'keys'))).toBeNull();
    expect(grants.list(1)).toEqual([]);
  });

  it('refuses a filesystem root', async () => {
    const grants = new PanelReadGrants(deps());
    expect(await grants.grant(1, path.parse(os.tmpdir()).root)).toBeNull();
  });

  it('compares by real path: a link inside a granted folder that leads out is not covered', async () => {
    const root = await tempFolder();
    const outside = await tempFolder();
    await fs.writeFile(path.join(outside, 'secret.txt'), 'x');
    await fs.mkdir(path.join(root, 'granted'));
    await fs.symlink(outside, path.join(root, 'granted', 'out'));
    const grants = new PanelReadGrants(deps());
    await grants.grant(1, path.join(root, 'granted'));

    expect(await grants.covers(1, path.join(root, 'granted', 'out', 'secret.txt'))).toBe(false);
  });

  it('never covers a sensitive path, whatever folder holds it', async () => {
    const root = await tempFolder();
    await fs.mkdir(path.join(root, '.ssh'));
    await fs.writeFile(path.join(root, '.ssh', 'id_ed25519'), 'x');
    const grants = new PanelReadGrants(deps((p) => p.includes(`${path.sep}.ssh`)));
    await grants.grant(1, root);

    expect(await grants.covers(1, path.join(root, 'notes.txt'))).toBe(true);
    expect(await grants.covers(1, path.join(root, '.ssh', 'id_ed25519'))).toBe(false);
  });

  it('never allows a write: a granted folder stays outside the write roots', async () => {
    const granted = await tempFolder();
    const writable = await tempFolder();
    const grants = new PanelReadGrants(deps());
    await grants.grant(1, granted);
    expect(await grants.covers(1, path.join(granted, 'x.txt'))).toBe(true);

    // `write-file` checks `allowedFileRoots`, which a grant never joins.
    await expect(
      writeFileWithinRoots(path.join(granted, 'x.txt'), 'written', [writable])
    ).rejects.toThrow('outside allowed directories');
    await expect(fs.stat(path.join(granted, 'x.txt'))).rejects.toThrow();
  });

  it('does not resolve a network path toward a host nothing was granted on', async () => {
    const calls: string[] = [];
    const grants = new PanelReadGrants({
      lstat: async () => ({
        isSymbolicLink: () => false,
        isDirectory: () => true,
        isFile: () => false,
      }),
      realpath: async (p) => p,
      canonicalize: async (p) => {
        calls.push(p);
        return p;
      },
      isSensitive: () => false,
      platform: 'win32',
    });
    await grants.grant(1, '\\\\lab\\share\\data');
    expect(await grants.covers(1, '\\\\lab\\share\\data\\a.csv')).toBe(true);
    expect(await grants.covers(1, '\\\\elsewhere\\share\\a.csv')).toBe(false);
    expect(calls).toEqual(['\\\\lab\\share\\data\\a.csv']);
  });
});

describe('filesystem and volume roots', () => {
  it.each([
    ['/', 'darwin', true],
    ['/Volumes/Backup', 'darwin', true],
    ['/Volumes/Backup/', 'darwin', true],
    ['/Volumes', 'darwin', true],
    ['/Volumes/Backup/projects', 'darwin', false],
    ['/media/ada/USB', 'linux', true],
    ['/run/media/ada/USB', 'linux', true],
    ['/mnt/data', 'linux', true],
    ['/mnt/data/run1', 'linux', false],
    ['/Users/ada', 'darwin', false],
    ['C:\\', 'win32', true],
    ['D:\\', 'win32', true],
    ['\\\\host\\share', 'win32', true],
    ['\\\\host\\share\\', 'win32', true],
    ['\\\\host\\share\\folder', 'win32', false],
    ['C:\\Users\\ada', 'win32', false],
  ] as const)('%s on %s is a root: %s', (candidate, platform, expected) => {
    expect(isFilesystemOrVolumeRoot(candidate, platform)).toBe(expected);
  });
});

describe('the panel fields of a browser request', () => {
  const base = { front: 'p-2', onScreen: true, provider: 'anthropic' };

  it('keeps each field', () => {
    expect(agentPanelRequestFields({ ...base, tab: 'p-14' })).toEqual({
      tab: 'p-14',
      front: 'p-2',
      onScreen: true,
      provider: 'anthropic',
    });
    expect(agentPanelRequestFields({ ...base, front: null, onScreen: false })).toEqual({
      front: null,
      onScreen: false,
      provider: 'anthropic',
    });
  });

  it('leaves `tab` out when the request has none', () => {
    expect(agentPanelRequestFields(base)).not.toHaveProperty('tab');
  });

  it.each([
    ['a malformed tab', { ...base, tab: 'tab-1' }],
    ['a tab of zero', { ...base, tab: 'p-0' }],
    ['a null tab', { ...base, tab: null }],
    ['a missing front', { onScreen: true, provider: 'anthropic' }],
    ['a malformed front', { ...base, front: 'p-' }],
    ['a missing onScreen', { front: 'p-1', provider: 'anthropic' }],
    ['a text onScreen', { ...base, onScreen: 'true' }],
    ['a missing provider', { front: 'p-1', onScreen: true }],
    ['an empty provider', { ...base, provider: '' }],
    ['a provider over 200 characters', { ...base, provider: 'x'.repeat(201) }],
    ['a provider that is not text', { ...base, provider: 7 }],
  ])('refuses %s', (_label, request) => {
    expect(agentPanelRequestFields(request as Record<string, unknown>)).toBeNull();
  });

  it('takes a provider of exactly 200 characters', () => {
    expect(agentPanelRequestFields({ ...base, provider: 'x'.repeat(200) })).not.toBeNull();
  });

  it('reads panel ids as the store writes them', () => {
    expect(isPanelTabId('p-1')).toBe(true);
    expect(isPanelTabId('p-123456789')).toBe(true);
    expect(isPanelTabId('p-1234567890')).toBe(false);
    expect(isPanelTabId('p-01')).toBe(false);
    expect(isPanelTabId(1)).toBe(false);
  });
});

describe('main.ts wiring of the panel files (source)', () => {
  // Nothing can import main.ts under vitest, so its wiring is pinned by its text, as
  // main.openPath.test.ts and utils/embeddedBrowser.test.ts do.
  const main = fsSync.readFileSync(path.join(__dirname, '..', 'main.ts'), 'utf8');
  const preload = fsSync.readFileSync(path.join(__dirname, '..', 'preload.ts'), 'utf8');

  function handler(channel: string): string {
    const start = main.indexOf(`ipcMain.handle('${channel}'`);
    expect(start, `no handler for '${channel}'`).toBeGreaterThan(-1);
    const next = main.indexOf('ipcMain.', start + 1);
    return main.slice(start, next === -1 ? undefined : next);
  }

  it.each([
    'panel-files:list',
    'panel-files:resolve',
    'panel-files:choose',
    'panel-files:grant-dropped',
    'panel-files:open-default',
    'panel-files:watch',
    'copy-region',
    'copy-image-file',
  ])('%s answers only the window’s own page', (channel) => {
    expect(handler(channel)).toContain('appFrameOwner(event)');
  });

  it('reads every panel path through isPanelReadable, and read-file through the allowlist alone', () => {
    for (const channel of [
      'read-artifact-file',
      'open-directory-in-explorer',
      'copy-image-file',
      'panel-files:list',
      'panel-files:open-default',
    ]) {
      expect(handler(channel), channel).toContain('isPanelReadable(');
    }
    expect(handler('check-file-paths')).toContain('panelReadableForBatch(event)');
    expect(handler('panel-files:watch')).toContain('panelReadableForBatch(event)');
    expect(handler('read-file')).not.toContain('isPanelReadable');
  });

  it('never gives a grant to a write', () => {
    expect(handler('write-file')).not.toMatch(/panelReadGrants|isPanelReadable/);
    const roots = main.slice(
      main.indexOf('export function allowedFileRoots'),
      main.indexOf('function biorouterConfigYamlPath')
    );
    expect(roots).not.toMatch(/panelReadGrants|isPanelReadable/);
  });

  it('records a grant only from the dialog main opened or a dropped file', () => {
    expect(handler('panel-files:choose')).toContain('dialog.showOpenDialog(window');
    expect(handler('panel-files:choose')).toContain('panelReadGrants.grant(window.id');
    expect(main.match(/panelReadGrants\.grant\(/g)).toHaveLength(2);
    // Preload reads the path from the File; a File a page made has none and grants nothing.
    const start = preload.indexOf('grantDropped: (file: File) => {');
    expect(start).toBeGreaterThan(-1);
    const drop = preload.slice(start, preload.indexOf('\n    },', start));
    expect(drop).toContain('webUtils.getPathForFile(file)');
    expect(drop).toMatch(
      /return dropped\s*\?\s*ipcRenderer\.invoke\('panel-files:grant-dropped', dropped\)\s*:\s*Promise\.resolve\(null\)/
    );
    // The channel is not a member of window.electron by its own name.
    expect(preload).not.toMatch(/grantDroppedPath|'panel-files:grant-dropped', (?!dropped)/);
  });

  it('keeps grants across a reload and drops them when the window closes', () => {
    const owner = main.slice(main.indexOf('function registerPanelFilesOwner'));
    const navigation = owner.slice(owner.indexOf("'did-start-navigation'"));
    expect(navigation.slice(0, navigation.indexOf('});'))).not.toContain('panelReadGrants');
    const closed = owner.slice(owner.indexOf("window.on('closed'"));
    expect(closed.slice(0, closed.indexOf('});'))).toContain('panelReadGrants.forget(windowId)');
    expect(main).toContain('registerPanelFilesOwner(mainWindow, windowId)');
  });

  it('copies the panel fields of a browser request to the driver', () => {
    const parser = main.slice(main.indexOf('function agentBrowserRequest'));
    const body = parser.slice(0, parser.indexOf('\n}\n'));
    expect(body).toContain('agentPanelRequestFields(p)');
    expect(body).toContain('if (!panel) return null;');
    expect(body).toContain('...panel,');
  });

  it('registers the pages lane once, with the owner check', () => {
    expect(main.match(/registerPanelPages\(\{ browserOwnerWindow \}\);/g)).toHaveLength(1);
  });
});
