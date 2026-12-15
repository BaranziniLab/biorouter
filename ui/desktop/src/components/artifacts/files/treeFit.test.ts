import { describe, expect, it } from 'vitest';
import type { PanelTab } from '../panel/panelTypes';
import {
  folderContains,
  foldersTo,
  listedPath,
  parentFolder,
  treeFitsBeside,
  treeMaxWidth,
  treeRootFor,
  treeWanted,
  treeWidthIn,
  treeWidthOf,
} from './treeFit';

describe('where the tree goes', () => {
  it('is a column from 520px and a layer below it', () => {
    expect(treeFitsBeside(519)).toBe(false);
    expect(treeFitsBeside(520)).toBe(true);
  });

  it('opens with a folder and not with a file, until the tab says', () => {
    expect(treeWanted(null, true)).toBe(true);
    expect(treeWanted(null, false)).toBe(false);
    expect(treeWanted(false, true)).toBe(false);
    expect(treeWanted(true, false)).toBe(true);
  });

  it('leaves the content 300px, and never passes 180 to 420', () => {
    expect(treeMaxWidth(520)).toBe(220);
    expect(treeMaxWidth(900)).toBe(420);
    expect(treeWidthIn(400, 520)).toBe(220);
    expect(treeWidthIn(400, 640)).toBe(340);
    expect(treeWidthIn(100, 900)).toBe(180);
    expect(treeWidthIn(600, 900)).toBe(420);
    expect(treeWidthIn(Number.NaN, 900)).toBe(220);
  });

  it('gives a new tab the width of the nearest tab that has shown a tree', () => {
    const tab = (id: string, width: number, root: string | null): PanelTab => ({
      id,
      entries: [],
      index: 0,
      tree: { open: null, root, width, expanded: [] },
      openedBy: 'person',
      hidden: false,
    });
    const tabs = [tab('a', 300, '/a'), tab('b', 260, '/b'), tab('c', 220, null)];
    expect(treeWidthOf(tabs, tabs[2])).toBe(260);
    expect(treeWidthOf(tabs, tabs[0])).toBe(300);
    expect(treeWidthOf([tab('d', 220, null)], tab('d', 220, null))).toBe(220);
  });
});

describe('the folder the tree lists', () => {
  const work = '/Users/ana/proj';

  it('stays while the path is inside it', () => {
    expect(treeRootFor('/Users/ana/proj/a/b.R', false, work)).toBe(work);
    expect(treeRootFor('/Users/ana/proj/a', true, work)).toBe(work);
    // Back to a file in the first folder gives the first folder again, with nothing stored.
    expect(treeRootFor('/Users/ana/other/x.R', false, work, work)).toBe('/Users/ana/other');
    expect(treeRootFor('/Users/ana/proj/a/b.R', false, '/Users/ana/other', work)).toBe(work);
  });

  it('is the folder shown, else the working folder, else the file’s own folder', () => {
    expect(treeRootFor('/tmp/out', true, null, work)).toBe('/tmp/out');
    expect(treeRootFor('/Users/ana/proj/a/b.R', false, null, work)).toBe(work);
    expect(treeRootFor('/tmp/out/b.R', false, null, work)).toBe('/tmp/out');
  });

  it('compares whole names, closing slashes and Windows paths as one', () => {
    expect(folderContains('/a/proj', '/a/project/x')).toBe(false);
    expect(folderContains('/a/proj/', '/a/proj')).toBe(true);
    expect(folderContains('/', '/a')).toBe(true);
    expect(folderContains('C:\\Work', 'c:/work/data.csv')).toBe(true);
    expect(folderContains('/a/Proj', '/a/proj/x')).toBe(false);
  });

  it('names a parent on either system', () => {
    expect(parentFolder('/a/b.txt')).toBe('/a');
    expect(parentFolder('/b.txt')).toBe('/');
    expect(parentFolder('C:\\Work\\a.csv')).toBe('C:\\Work');
    expect(parentFolder('C:\\a.csv')).toBe('C:\\');
  });

  it('lists the folders to open for a file', () => {
    expect(foldersTo('/p', '/p/a/b/c.R')).toEqual(['/p/a', '/p/a/b']);
    expect(foldersTo('/p', '/p/c.R')).toEqual([]);
    expect(foldersTo('/p', '/q/c.R')).toEqual([]);
    expect(foldersTo('/p', '/p')).toEqual([]);
  });

  it('puts a path written with ~ where main lists it', () => {
    expect(listedPath('~/data/a/b.csv', '~/data', '/Users/ana/data')).toBe(
      '/Users/ana/data/a/b.csv'
    );
    expect(listedPath('/x/b.csv', '/x', '/x')).toBe('/x/b.csv');
  });
});
