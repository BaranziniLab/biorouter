import { describe, expect, it, vi } from 'vitest';
import type { FolderEntry } from '../../../preload';
import { resolveTyped, type TypedFrom } from './locationTarget';

const DISK: Record<string, string[]> = {
  '/work/proj': ['README.md', 'analysis', 'com.org'],
  '/work/proj/analysis': ['fit.R', 'report.md'],
};

function diskFiles() {
  return {
    resolve: vi.fn(async (typed: string, base: string | null) => {
      const text = typed.replace(/^file:\/\//, '').replace(/^~(?=\/|$)/, '/Users/ana');
      const whole = text.startsWith('/') ? text : `${base}/${text}`;
      return new URL(`file://${whole}`).pathname;
    }),
    list: vi.fn(async (path: string) => {
      const names = DISK[path];
      if (!names) return { found: false as const };
      return {
        found: true as const,
        path,
        truncated: false,
        entries: names.map(
          (name): FolderEntry => ({
            name,
            path: `${path}/${name}`,
            isDirectory: !name.includes('.'),
          })
        ),
      };
    }),
  };
}

const from = (patch: Partial<TypedFrom> = {}): TypedFrom => ({
  base: '/work/proj/analysis',
  workingDir: '/work/proj',
  files: diskFiles(),
  ...patch,
});

const place = async (typed: string, where = from()) => {
  const target = await resolveTyped(typed, where);
  return target && 'place' in target ? target.place : target;
};

describe('a path', () => {
  it.each([
    ['/data/a.csv', '/data/a.csv'],
    ['~/a.csv', '/Users/ana/a.csv'],
    ['./fit.R', '/work/proj/analysis/fit.R'],
    ['../README.md', '/work/proj/README.md'],
    ['file:///data/a.csv', '/data/a.csv'],
    ['.gitignore', '/work/proj/analysis/.gitignore'],
  ])('%s', async (typed, path) => {
    expect(await place(typed)).toEqual({ kind: 'file', path });
  });

  it('is asked about only by name: nothing is read for one that can only be a path', async () => {
    const files = diskFiles();
    await resolveTyped('/data/a.csv', from({ files }));
    expect(files.list).not.toHaveBeenCalled();
  });
});

describe('a name that may be a file or a domain', () => {
  it('is the file when the tab’s folder has it', async () => {
    expect(await place('report.md')).toEqual({
      kind: 'file',
      path: '/work/proj/analysis/report.md',
    });
  });

  it('is the file when only the working folder has it, whatever its case', async () => {
    expect(await place('readme.md')).toEqual({ kind: 'file', path: '/work/proj/README.md' });
  });

  it('is the website when neither folder has it', async () => {
    expect(await place('ucsf.edu')).toEqual({
      kind: 'web',
      url: 'https://ucsf.edu/',
      origin: 'person',
    });
  });

  it('a relative path that is there is a path', async () => {
    expect(await place('analysis/fit.R')).toEqual({
      kind: 'file',
      path: '/work/proj/analysis/fit.R',
    });
  });
});

describe('a website', () => {
  it.each([
    ['https://ucsf.edu/a?b=1', 'https://ucsf.edu/a?b=1'],
    ['github.com/BaranziniLab', 'https://github.com/BaranziniLab'],
    ['localhost:8888', 'http://localhost:8888/'],
    ['jupyter:8888/lab', 'http://jupyter:8888/lab'],
  ])('%s', async (typed, url) => {
    expect(await place(typed)).toEqual({ kind: 'web', url, origin: 'person' });
  });

  it('a written scheme is never taken for a file', async () => {
    const files = diskFiles();
    await resolveTyped('https://com.org', from({ files }));
    expect(files.list).not.toHaveBeenCalled();
  });

  it('words are a search, with the person’s own search engine', async () => {
    expect(await place('single cell atlas')).toEqual({
      kind: 'web',
      url: 'https://www.google.com/search?q=single%20cell%20atlas',
      origin: 'person',
    });
    const engine = { name: 'Duck', template: 'https://duck.example/?q={searchTerms}' };
    expect(await place('single cell atlas', from({ searchEngine: engine }))).toMatchObject({
      url: 'https://duck.example/?q=single%20cell%20atlas',
    });
  });

  it('an address a page may never have is refused in one line', async () => {
    const target = await resolveTyped('javascript:alert(1)', from());
    expect(target).toEqual({ refused: 'Biorouter does not open javascript: addresses.' });
  });
});

it('an empty field opens nothing', async () => {
  expect(await resolveTyped('   ', from())).toBeNull();
});

describe('in biorouter serve, which has no file calls', () => {
  const served = from({ files: undefined });

  it('takes a path, whole or in the tab’s folder', async () => {
    expect(await place('/data/a.csv', served)).toEqual({ kind: 'file', path: '/data/a.csv' });
    expect(await place('fit.R', served)).toEqual({
      kind: 'file',
      path: '/work/proj/analysis/fit.R',
    });
  });

  it('gives an address to the browser', async () => {
    expect(await resolveTyped('https://ucsf.edu', served)).toEqual({
      external: 'https://ucsf.edu/',
    });
    expect(await resolveTyped('javascript:alert(1)', served)).toHaveProperty('refused');
  });
});
