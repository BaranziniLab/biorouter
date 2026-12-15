import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  MAX_DIRECTORY_TREE_ENTRIES,
  compareListedEntries,
  isListedDirent,
  readArtifactDirectoryTree,
} from './artifactDirectory';

const temporaryDirectories: string[] = [];

afterEach(async () => {
  await Promise.all(
    temporaryDirectories
      .splice(0)
      .map((directory) => fs.rm(directory, { recursive: true, force: true }))
  );
});

describe('plain artifact directory tree', () => {
  it('returns a nested root-scoped tree while omitting hidden entries', async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'biorouter-plain-tree-'));
    temporaryDirectories.push(root);
    await fs.mkdir(path.join(root, 'notes'));
    await fs.mkdir(path.join(root, '.git'));
    await fs.writeFile(path.join(root, 'README.md'), '# Demo');
    await fs.writeFile(path.join(root, 'notes', 'result.txt'), 'ready');
    await fs.writeFile(path.join(root, '.git', 'config'), 'hidden');
    const entries = await readArtifactDirectoryTree(root);

    expect(
      entries.map(({ name, relativePath, parentPath, isDirectory, size }) => ({
        name,
        relativePath,
        parentPath,
        isDirectory,
        size,
      }))
    ).toEqual([
      {
        name: 'notes',
        relativePath: 'notes',
        parentPath: '',
        isDirectory: true,
        size: undefined,
      },
      {
        name: 'result.txt',
        relativePath: 'notes/result.txt',
        parentPath: 'notes',
        isDirectory: false,
        size: 5,
      },
      {
        name: 'README.md',
        relativePath: 'README.md',
        parentPath: '',
        isDirectory: false,
        size: 6,
      },
    ]);
  });
});

describe('the listing rules the tree and the panel share', () => {
  const dirent = (name: string, kind: 'file' | 'folder' | 'link' | 'socket') => ({
    name,
    isDirectory: () => kind === 'folder',
    isFile: () => kind === 'file',
  });

  it('shows plain files and folders, never a dot name, a link or a special file', () => {
    expect(isListedDirent(dirent('a.csv', 'file'))).toBe(true);
    expect(isListedDirent(dirent('data', 'folder'))).toBe(true);
    expect(isListedDirent(dirent('.git', 'folder'))).toBe(false);
    expect(isListedDirent(dirent('.env', 'file'))).toBe(false);
    expect(isListedDirent(dirent('link', 'link'))).toBe(false);
    expect(isListedDirent(dirent('sock', 'socket'))).toBe(false);
  });

  it('sorts folders first, then by name', () => {
    const sorted = [
      { name: 'b.txt', isDirectory: false },
      { name: 'zeta', isDirectory: true },
      { name: 'a.txt', isDirectory: false },
      { name: 'alpha', isDirectory: true },
    ].sort(compareListedEntries);
    expect(sorted.map((e) => e.name)).toEqual(['alpha', 'zeta', 'a.txt', 'b.txt']);
  });

  it('names the count the tree stops at, which the panel reports as a cut', () => {
    expect(MAX_DIRECTORY_TREE_ENTRIES).toBe(10_000);
  });
});
