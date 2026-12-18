import { execFileSync } from 'node:child_process';
import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  GIT_FOLDER_STATUS_TTL_MS,
  buildGitArtifactEntries,
  clearGitFolderStatusCache,
  findGitRepositoryRoot,
  parseGitArtifactStatus,
  readGitFolderStatus,
} from './artifactGit';

describe('Git artifact tree', () => {
  it('classifies working, staged, and untracked porcelain records', () => {
    const statuses = parseGitArtifactStatus(
      ' M src/modified.ts\0M  src/staged.ts\0?? src/new.ts\0MM src/partial.ts\0'
    );
    expect(Object.fromEntries(statuses)).toEqual({
      'src/modified.ts': 'modified',
      'src/staged.ts': 'staged',
      'src/new.ts': 'untracked',
      'src/partial.ts': 'modified',
    });
  });

  it('builds a nested tree with committed and pushed file states', () => {
    const entries = buildGitArtifactEntries({
      rootPath: '/repo',
      trackedPaths: ['README.md', 'src/committed.ts', 'src/pushed.ts', 'src/staged.ts'],
      statuses: new Map([['src/staged.ts', 'staged']]),
      committedPaths: new Set(['src/committed.ts']),
    });
    expect(entries.find((entry) => entry.relativePath === 'README.md')?.status).toBe('pushed');
    expect(entries.find((entry) => entry.relativePath === 'src/committed.ts')?.status).toBe(
      'committed'
    );
    expect(entries.find((entry) => entry.relativePath === 'src/staged.ts')?.status).toBe('staged');
    expect(entries.find((entry) => entry.relativePath === 'src')?.isDirectory).toBe(true);
    expect(entries.find((entry) => entry.relativePath === 'src')?.status).toBe('staged');
  });
});

// ── One folder's status, for the panel's listing ─────────────────────────────

const folders: string[] = [];

beforeEach(() => {
  // The person's own git configuration stays out of the answer (and out of the test's commits).
  vi.stubEnv('GIT_CONFIG_GLOBAL', os.devNull);
  vi.stubEnv('GIT_CONFIG_NOSYSTEM', '1');
  clearGitFolderStatusCache();
});

afterEach(async () => {
  vi.unstubAllEnvs();
  clearGitFolderStatusCache();
  await Promise.all(folders.splice(0).map((f) => fs.rm(f, { recursive: true, force: true })));
});

async function tempFolder(): Promise<string> {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), 'biorouter-panel-git-'));
  folders.push(folder);
  return fsSync.realpathSync(folder);
}

function git(cwd: string, ...args: string[]): string {
  return execFileSync(
    'git',
    ['-c', 'user.name=Panel Test', '-c', 'user.email=panel@example.invalid', ...args],
    { cwd, env: { ...process.env, GIT_CONFIG_GLOBAL: os.devNull, GIT_CONFIG_NOSYSTEM: '1' } }
  ).toString();
}

async function write(file: string, text = ''): Promise<void> {
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, text);
}

/** A repository with one of each state, and no upstream. */
async function sampleRepository(): Promise<string> {
  const repo = await tempFolder();
  git(repo, 'init', '-q', '-b', 'main');
  await write(path.join(repo, 'README.md'), 'readme');
  await write(path.join(repo, 'docs', 'guide.md'), 'guide');
  await write(path.join(repo, 'src', 'a.ts'), 'a');
  git(repo, 'add', '.');
  git(repo, 'commit', '-q', '--no-gpg-sign', '-m', 'first');
  await write(path.join(repo, 'src', 'a.ts'), 'a changed');
  await write(path.join(repo, 'src', 'b.ts'), 'b');
  git(repo, 'add', 'src/b.ts');
  await write(path.join(repo, 'src', 'new', 'one.ts'), '1');
  await write(path.join(repo, 'src', 'new', 'two.ts'), '2');
  return repo;
}

describe('findGitRepositoryRoot', () => {
  it('finds the nearest folder holding .git, a worktree’s .git file included', async () => {
    const outer = await tempFolder();
    await fs.mkdir(path.join(outer, 'repo', '.git'), { recursive: true });
    await fs.mkdir(path.join(outer, 'repo', 'a', 'b'), { recursive: true });
    await write(path.join(outer, 'worktree', '.git'), 'gitdir: ../repo/.git/worktrees/w');
    await fs.mkdir(path.join(outer, 'worktree', 'src'));

    expect(await findGitRepositoryRoot(path.join(outer, 'repo', 'a', 'b'))).toBe(
      path.join(outer, 'repo')
    );
    expect(await findGitRepositoryRoot(path.join(outer, 'worktree', 'src'))).toBe(
      path.join(outer, 'worktree')
    );
    expect(await findGitRepositoryRoot(outer)).toBeNull();
  });

  it('never takes the stop folder (the home folder) or anything above it', async () => {
    const home = await tempFolder();
    await fs.mkdir(path.join(home, '.git'));
    await fs.mkdir(path.join(home, 'projects', 'x'), { recursive: true });
    expect(await findGitRepositoryRoot(path.join(home, 'projects', 'x'), home)).toBeNull();
    expect(await findGitRepositoryRoot(home, home)).toBeNull();
    expect(await findGitRepositoryRoot(path.join(home, 'projects', 'x'))).toBe(home);
  });
});

describe('readGitFolderStatus', () => {
  it('gives each child of the repository root its state, and the branch', async () => {
    const repo = await sampleRepository();
    const answer = await readGitFolderStatus(repo);
    expect(answer?.branch).toBe('main');
    expect(Object.fromEntries(answer?.statuses ?? [])).toEqual({
      'README.md': 'committed',
      docs: 'committed',
      // The most pressing state inside it: the untracked folder.
      src: 'untracked',
    });
  });

  it('asks about one folder deeper in the repository, an untracked folder reported once', async () => {
    const repo = await sampleRepository();
    const answer = await readGitFolderStatus(path.join(repo, 'src'));
    expect(Object.fromEntries(answer?.statuses ?? [])).toEqual({
      'a.ts': 'modified',
      'b.ts': 'staged',
      new: 'untracked',
    });
  });

  it('answers null outside a repository', async () => {
    const plain = await tempFolder();
    expect(await readGitFolderStatus(plain)).toBeNull();
  });

  it('marks every child of a folder that is untracked as a whole', async () => {
    const repo = await sampleRepository();
    const whole = await readGitFolderStatus(path.join(repo, 'src', 'new'));
    expect(whole?.all).toBe('untracked');
    expect((await readGitFolderStatus(path.join(repo, 'src')))?.all).toBeUndefined();
  });

  it('reads a folder whose name a pathspec would take as a pattern, literally', async () => {
    const repo = await sampleRepository();
    await write(path.join(repo, 'data[1]', 'x.csv'), 'x');
    await write(path.join(repo, 'data1', 'y.csv'), 'y');
    git(repo, 'add', '.');
    git(repo, 'commit', '-q', '--no-gpg-sign', '-m', 'data');
    await write(path.join(repo, 'data1', 'y.csv'), 'y changed');
    const answer = await readGitFolderStatus(path.join(repo, 'data[1]'));
    expect(Object.fromEntries(answer?.statuses ?? [])).toEqual({ 'x.csv': 'committed' });
    expect(answer?.all).toBeUndefined();
  });

  it('asks git once in two seconds for a folder', async () => {
    const repo = await sampleRepository();
    const first = readGitFolderStatus(repo, { now: 1_000 });
    expect(readGitFolderStatus(repo, { now: 1_000 + GIT_FOLDER_STATUS_TTL_MS - 1 })).toBe(first);
    await first;
    const later = readGitFolderStatus(repo, { now: 1_000 + GIT_FOLDER_STATUS_TTL_MS });
    expect(later).not.toBe(first);
    await later;
  });

  it.skipIf(process.platform === 'win32')(
    'does not start the file system monitor a repository’s own config names',
    async () => {
      const repo = await sampleRepository();
      const marker = path.join(repo, '..', `${path.basename(repo)}-fsmonitor-ran`);
      folders.push(marker);
      const hook = path.join(repo, 'monitor.sh');
      await fs.writeFile(hook, `#!/bin/sh\ntouch "${marker}"\nexit 1\n`, { mode: 0o755 });
      git(repo, 'config', 'core.fsmonitor', hook);

      await readGitFolderStatus(repo);
      expect(fsSync.existsSync(marker)).toBe(false);

      // The control: a plain `git status` in the same repository does start it, so the check
      // above can fail.
      try {
        git(repo, 'status', '--porcelain');
      } catch {
        // A monitor that fails may make git complain; the marker is what counts.
      }
      expect(fsSync.existsSync(marker)).toBe(true);
    }
  );
});
