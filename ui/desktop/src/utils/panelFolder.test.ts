import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  MAX_PANEL_FOLDER_ENTRIES,
  listPanelFolder,
  resolveTypedPanelPath,
  type PanelFolderDeps,
} from './panelFolder';

const folders: string[] = [];

afterEach(async () => {
  await Promise.all(folders.splice(0).map((f) => fs.rm(f, { recursive: true, force: true })));
});

async function tempFolder(): Promise<string> {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), 'biorouter-panel-folder-'));
  folders.push(folder);
  return fsSync.realpathSync(folder);
}

const noGit: PanelFolderDeps = { gitStatus: async () => null };

describe('listPanelFolder', () => {
  it('lists one level, folders first then by name, without dot names or links', async () => {
    const root = await tempFolder();
    await fs.mkdir(path.join(root, 'zeta'));
    await fs.mkdir(path.join(root, 'alpha'));
    await fs.mkdir(path.join(root, 'alpha', 'deep'));
    await fs.mkdir(path.join(root, '.git'));
    await fs.writeFile(path.join(root, 'b.csv'), 'a,b\n1,2\n');
    await fs.writeFile(path.join(root, 'a.md'), '# A');
    await fs.writeFile(path.join(root, '.env'), 'SECRET=1');
    await fs.symlink(path.join(root, 'a.md'), path.join(root, 'link.md'));
    await fs.symlink(path.join(root, 'zeta'), path.join(root, 'link-folder'));

    const listing = await listPanelFolder(root, noGit);
    expect(listing.found).toBe(true);
    if (!listing.found) return;
    expect(listing.path).toBe(root);
    expect(listing.truncated).toBe(false);
    expect(listing.branch).toBeUndefined();
    expect(listing.entries.map((e) => [e.name, e.isDirectory])).toEqual([
      ['alpha', true],
      ['zeta', true],
      ['a.md', false],
      ['b.csv', false],
    ]);
    const csv = listing.entries.find((e) => e.name === 'b.csv');
    expect(csv?.size).toBe(8);
    expect(csv?.path).toBe(path.join(root, 'b.csv'));
    expect(typeof csv?.modifiedAt).toBe('number');
    expect(listing.entries.find((e) => e.name === 'alpha')?.size).toBeUndefined();
    expect(listing.entries.every((e) => e.status === undefined)).toBe(true);
  });

  it('answers found: false alike for a missing folder, a file, a link and a relative path', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'file.txt'), 'x');
    await fs.mkdir(path.join(root, 'real'));
    await fs.symlink(path.join(root, 'real'), path.join(root, 'link'));

    expect(await listPanelFolder(path.join(root, 'missing'), noGit)).toEqual({ found: false });
    expect(await listPanelFolder(path.join(root, 'file.txt'), noGit)).toEqual({ found: false });
    expect(await listPanelFolder(path.join(root, 'link'), noGit)).toEqual({ found: false });
    expect(await listPanelFolder('relative/folder', noGit)).toEqual({ found: false });
  });

  it('cuts a listing at 5,000 entries and says so', async () => {
    const root = await tempFolder();
    const count = MAX_PANEL_FOLDER_ENTRIES + 7;
    for (let start = 0; start < count; start += 500) {
      await Promise.all(
        Array.from({ length: Math.min(500, count - start) }, (_, offset) =>
          fs.writeFile(path.join(root, `f${String(start + offset).padStart(5, '0')}.txt`), '')
        )
      );
    }
    await fs.mkdir(path.join(root, 'zz-folder'));

    const listing = await listPanelFolder(root, noGit);
    expect(listing.found && listing.truncated).toBe(true);
    if (!listing.found) return;
    expect(listing.entries).toHaveLength(MAX_PANEL_FOLDER_ENTRIES);
    // Sorted before it is cut: the folder is first, whatever its name.
    expect(listing.entries[0].name).toBe('zz-folder');
  });

  it('adds git status and the branch when the folder is in a repository', async () => {
    const root = await tempFolder();
    await fs.mkdir(path.join(root, 'src'));
    await fs.writeFile(path.join(root, 'notes.md'), '');
    await fs.writeFile(path.join(root, 'plain.txt'), '');
    const gitStatus = vi.fn(async () => ({
      branch: 'main',
      statuses: new Map([
        ['src', 'modified' as const],
        ['notes.md', 'untracked' as const],
      ]),
    }));

    const listing = await listPanelFolder(root, { gitStatus });
    expect(gitStatus).toHaveBeenCalledWith(root);
    expect(listing.found && listing.branch).toBe('main');
    if (!listing.found) return;
    expect(Object.fromEntries(listing.entries.map((e) => [e.name, e.status]))).toEqual({
      src: 'modified',
      'notes.md': 'untracked',
      'plain.txt': undefined,
    });
  });

  it('lists the folder when git fails', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'a.txt'), '');
    const listing = await listPanelFolder(root, {
      gitStatus: async () => {
        throw new Error('git is gone');
      },
    });
    expect(listing.found && listing.entries.map((e) => e.name)).toEqual(['a.txt']);
  });
});

describe('resolveTypedPanelPath', () => {
  const posix = { home: '/Users/ada', platform: 'darwin' as const };
  const windows = { home: 'C:\\Users\\ada', platform: 'win32' as const };

  it.each([
    ['~', null, '/Users/ada'],
    ['~/work/a.csv', null, '/Users/ada/work/a.csv'],
    ['  ~/work/a.csv  ', null, '/Users/ada/work/a.csv'],
    ['/tmp/x/../y.txt', null, '/tmp/y.txt'],
    ['report.md', '/Users/ada/proj', '/Users/ada/proj/report.md'],
    ['./figs/../out.png', '/Users/ada/proj', '/Users/ada/proj/out.png'],
    ['../other', '/Users/ada/proj', '/Users/ada/other'],
    ['report.md', null, '/Users/ada/report.md'],
    ['report.md', 'not/absolute', '/Users/ada/report.md'],
    ['file:///Users/ada/My%20Data/a.csv', null, '/Users/ada/My Data/a.csv'],
    ['file://localhost/tmp/a.txt', null, '/tmp/a.txt'],
    ['file://fileserver/share/a.txt', null, 'file://fileserver/share/a.txt'],
    ['~user/x', '/Users/ada/proj', '/Users/ada/proj/~user/x'],
  ])('reads %j with base %j as %j', (typed, base, expected) => {
    expect(resolveTypedPanelPath(typed, base, posix)).toBe(expected);
  });

  it.each([
    ['C:\\data\\a.csv', null, 'C:\\data\\a.csv'],
    ['C:/data/a.csv', null, 'C:\\data\\a.csv'],
    ['\\\\lab\\share\\a.csv', null, '\\\\lab\\share\\a.csv'],
    ['~\\notes.md', null, 'C:\\Users\\ada\\notes.md'],
    ['figs\\a.png', 'D:\\proj', 'D:\\proj\\figs\\a.png'],
    ['file:///C:/data/a%20b.csv', null, 'C:\\data\\a b.csv'],
    ['file://lab/share/a.csv', null, '\\\\lab\\share\\a.csv'],
  ])('on Windows reads %j with base %j as %j', (typed, base, expected) => {
    expect(resolveTypedPanelPath(typed, base, windows)).toBe(expected);
  });

  it('never asks the disk', () => {
    const spies = [
      vi.spyOn(fsSync, 'existsSync'),
      vi.spyOn(fsSync, 'statSync'),
      vi.spyOn(fsSync, 'lstatSync'),
      vi.spyOn(fsSync, 'realpathSync'),
    ];
    resolveTypedPanelPath('~/nowhere/at/all.txt', '/Users/ada', posix);
    resolveTypedPanelPath('missing.txt', '/does/not/exist', posix);
    for (const spy of spies) {
      expect(spy).not.toHaveBeenCalled();
      spy.mockRestore();
    }
  });

  it('answers empty text for empty text', () => {
    expect(resolveTypedPanelPath('   ', null, posix)).toBe('');
  });
});

describe('listPanelFolder in a real repository', () => {
  it('colours each row from git and names the branch', async () => {
    const { execFileSync } = await import('node:child_process');
    const repo = await tempFolder();
    const env = { ...process.env, GIT_CONFIG_GLOBAL: os.devNull, GIT_CONFIG_NOSYSTEM: '1' };
    const git = (...args: string[]) =>
      execFileSync(
        'git',
        ['-c', 'user.name=Panel Test', '-c', 'user.email=panel@example.invalid', ...args],
        { cwd: repo, env }
      );
    git('init', '-q', '-b', 'trunk');
    await fs.writeFile(path.join(repo, 'kept.txt'), 'k');
    git('add', '.');
    git('commit', '-q', '--no-gpg-sign', '-m', 'one');
    await fs.writeFile(path.join(repo, 'kept.txt'), 'changed');
    await fs.writeFile(path.join(repo, 'fresh.txt'), 'f');

    const { readGitFolderStatus, clearGitFolderStatusCache } = await import('./artifactGit');
    clearGitFolderStatusCache();
    vi.stubEnv('GIT_CONFIG_GLOBAL', os.devNull);
    try {
      const listing = await listPanelFolder(repo, {
        gitStatus: (folder) => readGitFolderStatus(folder),
      });
      expect(listing.found && listing.branch).toBe('trunk');
      if (!listing.found) return;
      expect(Object.fromEntries(listing.entries.map((e) => [e.name, e.status]))).toEqual({
        'fresh.txt': 'untracked',
        'kept.txt': 'modified',
      });
    } finally {
      vi.unstubAllEnvs();
      clearGitFolderStatusCache();
    }
  });
});
