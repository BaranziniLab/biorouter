import { describe, expect, it } from 'vitest';
import { tabFolders } from './tabLabels';

const tab = (id: string, path: string) => ({ id, name: path.split('/').pop() ?? '', path });

describe('tabFolders', () => {
  it('names the folder of two files with one name, and of nothing else', () => {
    const folders = tabFolders([
      tab('a', '/proj/raw/counts.csv'),
      tab('b', '/proj/clean/counts.csv'),
      tab('c', '/proj/README.md'),
    ]);
    expect([...folders]).toEqual([
      ['a', 'raw'],
      ['b', 'clean'],
    ]);
  });

  it('goes up until the folders differ', () => {
    const folders = tabFolders([
      tab('a', '/proj/one/src/index.ts'),
      tab('b', '/proj/two/src/index.ts'),
    ]);
    expect([...folders.values()]).toEqual(['one/src', 'two/src']);
  });

  it('labels a file in the root when another folder has the same name', () => {
    const folders = tabFolders([tab('a', '/notes.md'), tab('b', '/work/notes.md')]);
    expect([...folders]).toEqual([
      ['a', '/'],
      ['b', 'work'],
    ]);
  });

  it('says nothing for one file open twice, or for a page with the same title', () => {
    expect(tabFolders([tab('a', '/p/x.R'), tab('b', '/p/x.R')]).size).toBe(0);
    expect(
      tabFolders([
        { id: 'a', name: 'x.R' },
        { id: 'b', name: 'x.R', path: '/p/x.R' },
      ]).size
    ).toBe(0);
  });
});
