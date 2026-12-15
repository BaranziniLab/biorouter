import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FolderEntry } from '../../../preload';
import { DESKTOP_ONLY } from '../panel/loadContent';
import { resetPanelWatchForTests } from '../panel/usePanelContent';
import { FolderListing, LISTING_ROWS, changedOn, readmeIn } from './FolderListing';
import { TREE_COPY } from './FileTree';

const readArtifactFile = vi.fn();
const list = vi.fn();
const onOpenPlace = vi.fn();
let hear: ((paths: string[]) => void) | null = null;
const original = window.electron;

const changed = new Date(new Date().getFullYear(), 0, 3, 9, 30).getTime();
const day = (length: 'short' | 'long') => changedOn(changed)[length];
let entries: FolderEntry[];

beforeEach(() => {
  resetPanelWatchForTests();
  onOpenPlace.mockReset();
  entries = [
    { name: 'raw', path: '/w/raw', isDirectory: true, modifiedAt: changed },
    {
      name: 'counts.csv',
      path: '/w/counts.csv',
      isDirectory: false,
      size: 12_288,
      modifiedAt: changed,
    },
    { name: 'LICENSE', path: '/w/LICENSE', isDirectory: false, size: 900 },
  ];
  list.mockReset().mockImplementation(async () => ({
    found: true,
    path: '/w',
    truncated: false,
    entries,
  }));
  readArtifactFile.mockReset();
  hear = null;
  window.electron = {
    readArtifactFile,
    panelFiles: {
      list,
      watch: vi.fn().mockResolvedValue(undefined),
      onChanged: (listener: (paths: string[]) => void) => {
        hear = listener;
        return () => {};
      },
    },
  } as unknown as typeof window.electron;
});
afterEach(() => {
  window.electron = original;
});

const show = async () => {
  const result = render(<FolderListing path="/w" onOpenPlace={onOpenPlace} />);
  await screen.findAllByRole('button');
  return result;
};
const withReadme = (text: string, modifiedAt = changed) => {
  entries = [
    ...entries.filter((entry) => entry.name !== 'README.md'),
    { name: 'README.md', path: '/w/README.md', isDirectory: false, size: text.length, modifiedAt },
  ];
  readArtifactFile.mockResolvedValue({ kind: 'markdown', text, path: '/w/README.md', found: true });
};

describe('FolderListing', () => {
  it('gives each item one name: what it is, its size and when it changed', async () => {
    await show();
    expect(screen.getAllByRole('button').map((row) => row.getAttribute('aria-label'))).toEqual([
      `raw, folder, changed ${day('long')}`,
      `counts.csv, 12 KB, changed ${day('long')}`,
      'LICENSE, 900 B',
    ]);
    expect(screen.getAllByText(day('short'))).toHaveLength(2);
    expect(readArtifactFile).not.toHaveBeenCalled();
  });

  it('opens an item here, and in a new tab with ⌘, Ctrl or the middle button', async () => {
    await show();
    const row = screen.getByRole('button', { name: /^counts\.csv/ });
    const place = { kind: 'file', path: '/w/counts.csv' };
    fireEvent.click(row, { detail: 1 });
    expect(onOpenPlace).toHaveBeenLastCalledWith(place, { newTab: false });
    fireEvent.click(row, { metaKey: true });
    expect(onOpenPlace).toHaveBeenLastCalledWith(place, { newTab: true });
    fireEvent.click(row, { ctrlKey: true });
    fireEvent(row, new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    expect(onOpenPlace).toHaveBeenCalledTimes(4);
    expect(onOpenPlace).toHaveBeenLastCalledWith(place, { newTab: true });
    // The right button asks for a menu, and the second click belongs to the first.
    fireEvent(row, new MouseEvent('auxclick', { bubbles: true, button: 2 }));
    fireEvent.click(row, { detail: 2 });
    expect(onOpenPlace).toHaveBeenCalledTimes(4);
  });

  it('opens an item in a new tab with ⌘ and Enter, or Ctrl and Enter', async () => {
    await show();
    const row = screen.getByRole('button', { name: /^counts\.csv/ });
    const place = { kind: 'file', path: '/w/counts.csv' };
    fireEvent.keyDown(row, { key: 'Enter', metaKey: true });
    expect(onOpenPlace).toHaveBeenLastCalledWith(place, { newTab: true });
    fireEvent.keyDown(row, { key: 'Enter', ctrlKey: true });
    fireEvent.keyDown(row, { key: 'Enter', ctrlKey: true, repeat: true });
    expect(onOpenPlace).toHaveBeenCalledTimes(2);
    // Enter alone is the button's own press, once.
    act(() => row.focus());
    await userEvent.keyboard('{Enter}');
    expect(onOpenPlace).toHaveBeenCalledTimes(3);
    expect(onOpenPlace).toHaveBeenLastCalledWith(place, { newTab: false });
  });

  it('moves with the arrows, Home and End', async () => {
    await show();
    const rows = screen.getAllByRole('button');
    act(() => rows[0].focus());
    await userEvent.keyboard('{ArrowDown}');
    expect(rows[1]).toHaveFocus();
    await userEvent.keyboard('{End}');
    expect(rows[2]).toHaveFocus();
    await userEvent.keyboard('{Home}{ArrowUp}');
    expect(rows[0]).toHaveFocus();
  });

  it('draws the README under the items, and again when it changes', async () => {
    withReadme('# About the counts\n\nSee [the fit](fit.R).');
    await show();
    expect(await screen.findByRole('heading', { name: 'About the counts' })).toBeInTheDocument();
    expect(readArtifactFile).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: 'the fit' }), { detail: 1 });
    expect(onOpenPlace).toHaveBeenLastCalledWith(
      { kind: 'file', path: '/w/fit.R' },
      { newTab: false }
    );
    fireEvent.click(screen.getByRole('button', { name: 'the fit' }), { metaKey: true });
    expect(onOpenPlace).toHaveBeenLastCalledWith(
      { kind: 'file', path: '/w/fit.R' },
      { newTab: true }
    );

    // Another file changed: the README is not read again.
    entries = entries.map((entry) => (entry.name === 'LICENSE' ? { ...entry, size: 901 } : entry));
    await act(async () => hear?.(['/w']));
    expect(readArtifactFile).toHaveBeenCalledTimes(1);

    withReadme('# About the new counts', changed + 1000);
    await act(async () => hear?.(['/w']));
    expect(
      await screen.findByRole('heading', { name: 'About the new counts' })
    ).toBeInTheDocument();
  });

  it(`shows ${LISTING_ROWS} items, then all of them`, async () => {
    entries = Array.from({ length: 250 }, (_, index) => ({
      name: `s${index}.csv`,
      path: `/w/s${index}.csv`,
      isDirectory: false,
      size: 10,
    }));
    await show();
    expect(screen.getAllByRole('listitem')).toHaveLength(LISTING_ROWS);
    await userEvent.click(screen.getByRole('button', { name: /all 250/i }));
    expect(screen.getAllByRole('listitem')).toHaveLength(250);
  });

  it('says one line for an empty folder, one that cannot be opened, and a browser', async () => {
    entries = [];
    const first = render(<FolderListing path="/w" onOpenPlace={onOpenPlace} />);
    expect(await screen.findByText(TREE_COPY.empty)).toBeInTheDocument();
    first.unmount();
    list.mockResolvedValue({ found: false });
    const second = render(<FolderListing path="/gone" onOpenPlace={onOpenPlace} />);
    expect(await screen.findByText(TREE_COPY.unreadable)).toBeInTheDocument();
    second.unmount();
    delete (window.electron as { panelFiles?: unknown }).panelFiles;
    render(<FolderListing path="/w" onOpenPlace={onOpenPlace} />);
    expect(screen.getByText(DESKTOP_ONLY)).toBeInTheDocument();
  });

  it('keeps the list when the folder is listed again', async () => {
    await show();
    const row = screen.getByRole('button', { name: /^counts\.csv/ });
    act(() => row.focus());
    entries = [...entries, { name: 'new.csv', path: '/w/new.csv', isDirectory: false, size: 1 }];
    await act(async () => hear?.(['/w']));
    await waitFor(() => expect(screen.getAllByRole('listitem')).toHaveLength(4));
    expect(row).toHaveFocus();
  });
});

describe('the words of a row', () => {
  it('says the time today, the day this year, and the year before that', () => {
    const now = new Date(2026, 11, 14, 18, 0).getTime();
    expect(changedOn(new Date(2026, 11, 14, 14, 5).getTime(), now).long).toMatch(/^today at .*05/);
    expect(changedOn(new Date(2026, 11, 3).getTime(), now).long).not.toMatch(/2026/);
    expect(changedOn(new Date(2025, 11, 3).getTime(), now).short).toMatch(/2025/);
  });

  it('finds the README whatever its case, Markdown first, and never a folder', () => {
    const named = (name: string, isDirectory = false) => ({
      name,
      path: `/w/${name}`,
      isDirectory,
    });
    expect(readmeIn([named('README.txt'), named('Readme.MD')])?.name).toBe('Readme.MD');
    expect(readmeIn([named('README', true), named('a.md')])).toBeUndefined();
  });
});
