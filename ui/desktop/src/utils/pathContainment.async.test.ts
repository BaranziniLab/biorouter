import { describe, it, expect, beforeAll, afterAll, afterEach, vi } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  canonicalizeForContainment,
  canonicalizeForContainmentAsync,
  createPreviewAllowlist,
  isFilePathAllowedForPreview,
} from './pathContainment';

/**
 * `createPreviewAllowlist` is the batched existence check's copy of the preview
 * allowlist (`check-file-paths` in main.ts), moved off the main thread because
 * answering 512 paths with `fs.realpathSync` blocked it for up to 120 ms. It is a
 * security boundary, so the one property that matters is that it answers
 * exactly what `isFilePathAllowedForPreview` answers, for every kind of path the
 * synchronous suite exercises, in both modes.
 */
describe('createPreviewAllowlist gives the synchronous answer', () => {
  let tmp: string; // canonical temp dir
  let real: string; // a real dir, canonical
  let alias: string; // a symlink pointing at it
  let outside: string; // a real dir no root contains
  let fakeHome: string; // a home inside the temp tree (AG-F6)

  beforeAll(() => {
    tmp = fs.realpathSync(os.tmpdir());
    real = fs.mkdtempSync(path.join(tmp, 'pca-real-'));
    alias = path.join(tmp, `pca-alias-${process.pid}`);
    fs.symlinkSync(real, alias);
    fs.writeFileSync(path.join(real, 'hi.txt'), 'hello');
    outside = fs.mkdtempSync(path.join(tmp, 'pca-outside-'));
    fs.symlinkSync(outside, path.join(real, 'escape'));
    fakeHome = fs.mkdtempSync(path.join(os.tmpdir(), 'pca-home-'));
    for (const parts of [
      ['.ssh', 'config'],
      ['.aws', 'credentials'],
      ['Library', 'Keychains', 'x'],
    ]) {
      fs.mkdirSync(path.join(fakeHome, ...parts.slice(0, -1)), { recursive: true });
      fs.writeFileSync(path.join(fakeHome, ...parts), 'not a real credential');
    }
    fs.writeFileSync(path.join(fakeHome, 'notes.txt'), 'hello');
  });

  afterAll(() => {
    fs.unlinkSync(path.join(real, 'escape'));
    fs.unlinkSync(alias);
    for (const dir of [real, outside, fakeHome]) fs.rmSync(dir, { recursive: true, force: true });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  function candidates(home: string): string[] {
    const systemPaths =
      process.platform === 'win32'
        ? [
            path.join(
              process.env.SystemRoot || 'C:\\Windows',
              'System32',
              'drivers',
              'etc',
              'hosts'
            ),
            path.join(process.env.ProgramFiles || 'C:\\Program Files', 'Biorouter', 'x'),
          ]
        : [
            '/etc/hosts',
            '/etc/passwd',
            '/private/etc/hosts',
            '/usr/bin/x',
            '/bin/ls',
            '/System/Library/x',
            '/Library/y',
          ];
    return [
      ...systemPaths,
      path.join(alias, 'hi.txt'),
      path.join(real, 'hi.txt'),
      path.join(alias, 'new-dir', 'out.csv'),
      path.join(real, 'nope', 'deeper', 'a.ts'),
      path.join(real, 'nope', 'deeper', 'b.ts'),
      path.join(real, '..', '..', 'etc', 'passwd'),
      `${real}evil/secret.txt`,
      path.join(real, 'escape', 'x.txt'),
      // Another letter case for a folder that exists. On a case-insensitive disk
      // `fs.realpathSync` keeps the spelling and `realpath(3)` would not, so
      // this is where a native realpath would answer differently.
      path.join(path.dirname(real), path.basename(real).toUpperCase(), 'hi.txt'),
      real,
      alias,
      path.join(home, '.ssh', 'id_rsa'),
      path.join(home, '.ssh', 'config'),
      path.join(home, '.aws', 'credentials'),
      path.join(home, 'Library', 'Keychains', 'login.keychain-db'),
      path.join(home, 'Library', 'Application Support', 'Google', 'Chrome', 'Default', 'Login'),
      path.join(home, 'Documents', 'notes.txt'),
      path.join(home, 'notes.txt'),
      path.join(os.tmpdir(), 'scratch.txt'),
      '/tmp/qa/hi.txt',
      '/data/out.csv',
      '/srv/results/plot.png',
      `${real}${path.sep}a\0b`,
    ];
  }

  async function expectParity(home: string) {
    const rootSets = [[real], [alias], [home, os.tmpdir(), '/tmp'], [real, home]];
    for (const roots of rootSets) {
      for (const fullyAutomatic of [false, true]) {
        const batch = createPreviewAllowlist(roots, { fullyAutomatic });
        const all = candidates(home);
        // Concurrently, as the handler asks them, so the batch's shared
        // canonical forms are exercised by overlapping decisions.
        const answers = await Promise.all(all.map((candidate) => batch(candidate)));
        all.forEach((candidate, index) => {
          const expected = isFilePathAllowedForPreview(candidate, roots, { fullyAutomatic });
          expect(
            answers[index],
            `${candidate} with roots ${roots.join(', ')} (fullyAutomatic: ${fullyAutomatic})`
          ).toBe(expected);
        });
      }
    }
  }

  it('for every kind of path, with the real home', async () => {
    await expectParity(os.homedir());
  });

  it('with HOME inside a temp tree, where the credential folders must still be refused', async () => {
    vi.spyOn(os, 'homedir').mockReturnValue(fakeHome);
    for (const home of [fakeHome, fs.realpathSync(fakeHome)]) {
      await expectParity(home);
      const batch = createPreviewAllowlist([home, os.tmpdir(), '/tmp'], { fullyAutomatic: true });
      expect(await batch(path.join(home, '.ssh', 'config'))).toBe(false);
      expect(await batch(path.join(home, '.aws', 'credentials'))).toBe(false);
      expect(await batch(path.join(home, 'notes.txt'))).toBe(true);
    }
  });

  it('refuses a network path on Windows in every mode without touching the filesystem', async () => {
    const realpath = vi.spyOn(fs, 'realpath');
    const roots = ['C:\\Users\\ada', 'C:\\Users\\ada\\AppData\\Local\\Temp'];
    for (const fullyAutomatic of [false, true]) {
      const batch = createPreviewAllowlist(roots, { fullyAutomatic, platform: 'win32' });
      for (const candidate of ['\\\\evil.test\\share\\a.png', '//evil.test/share/a.png']) {
        expect(await batch(candidate)).toBe(false);
      }
    }
    expect(realpath).not.toHaveBeenCalled();
  });
});

describe('createPreviewAllowlist stays off the main thread', () => {
  let dir: string;

  beforeAll(() => {
    dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'pca-batch-'));
    fs.writeFileSync(path.join(dir, 'present.txt'), 'hello');
  });

  afterAll(() => {
    fs.rmSync(dir, { recursive: true, force: true });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  const roots = () => [dir, os.homedir(), os.tmpdir(), '/tmp'];
  const missing = (count: number) =>
    Array.from({ length: count }, (_, i) => path.join(dir, 'gone', `file-${i}.ts`));

  it('never calls fs.realpathSync', async () => {
    const realpathSync = vi.spyOn(fs, 'realpathSync');
    for (const fullyAutomatic of [false, true]) {
      const batch = createPreviewAllowlist(roots(), { fullyAutomatic });
      await Promise.all(
        [...missing(20), path.join(dir, 'present.txt'), '/etc/hosts'].map((c) => batch(c))
      );
    }
    expect(realpathSync).not.toHaveBeenCalled();
  });

  it('canonicalizes each root, the temp folders and a shared missing folder once per batch', async () => {
    const realpath = vi.spyOn(fs, 'realpath');
    const batch = createPreviewAllowlist(roots(), { fullyAutomatic: false });
    const answers = await Promise.all(missing(40).map((c) => batch(c)));
    expect(answers.every((answer) => answer === true)).toBe(true);

    const walks = (p: string) => realpath.mock.calls.filter(([arg]) => arg === p).length;
    for (const fixed of [dir, os.homedir(), '/tmp', os.tmpdir(), path.join(dir, 'gone')]) {
      expect(walks(fixed), fixed).toBeLessThanOrEqual(1);
    }
    // One walk per candidate, plus the fixed paths: not about eleven a path.
    expect(realpath.mock.calls.length).toBeLessThanOrEqual(40 + 6);
  });

  it('remembers nothing between batches', async () => {
    const realpath = vi.spyOn(fs, 'realpath');
    for (let i = 0; i < 2; i++) {
      await createPreviewAllowlist(roots(), { fullyAutomatic: false })(path.join(dir, 'x.txt'));
    }
    expect(realpath.mock.calls.filter(([arg]) => arg === dir)).toHaveLength(2);
  });

  it('refuses a path spelled inside a credential folder before reading the disk', async () => {
    const realpath = vi.spyOn(fs, 'realpath');
    const realpathSync = vi.spyOn(fs, 'realpathSync');
    const home = os.homedir();
    for (const fullyAutomatic of [false, true]) {
      const batch = createPreviewAllowlist([home], { fullyAutomatic });
      for (const rel of [
        ['.ssh', 'id_rsa'],
        ['.aws', 'credentials'],
        ['.gnupg', 'x'],
      ]) {
        const candidate = path.join(home, ...rel);
        expect(await batch(candidate)).toBe(false);
        expect(isFilePathAllowedForPreview(candidate, [home], { fullyAutomatic })).toBe(false);
      }
    }
    expect(realpath).not.toHaveBeenCalled();
    expect(realpathSync).not.toHaveBeenCalled();
  });
});

describe('canonicalizeForContainmentAsync', () => {
  it('answers what canonicalizeForContainment answers', async () => {
    const tmp = fs.realpathSync(os.tmpdir());
    const base = fs.mkdtempSync(path.join(tmp, 'pca-canon-'));
    const link = path.join(tmp, `pca-canon-link-${process.pid}`);
    fs.symlinkSync(base, link);
    try {
      for (const p of [
        base,
        link,
        path.join(link, 'nope', 'deep.txt'),
        os.tmpdir(),
        '/tmp',
        path.join(path.dirname(base), path.basename(base).toUpperCase()),
        `${base}${path.sep}a\0b`,
        path.parse(base).root,
      ]) {
        expect(await canonicalizeForContainmentAsync(p), p).toBe(canonicalizeForContainment(p));
      }
    } finally {
      fs.unlinkSync(link);
      fs.rmSync(base, { recursive: true, force: true });
    }
  });
});
