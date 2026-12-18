import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useRef, useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FolderEntry } from '../../../preload';
import { resetContentCacheForTests } from '../panel/contentCache';
import { activeTabOf, currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import type { PanelKey } from '../panel/panelTypes';
import { usePanel } from '../panel/usePanel';
import { resetPanelWatchForTests } from '../panel/usePanelContent';
import { FileTree, TREE_COPY, TREE_READ_LIMIT } from './FileTree';
import { useTreePane } from './useTreePane';

const KEY: PanelKey = 'chat:tree-test';
const readArtifactFile = vi.fn();
const list = vi.fn();
const watch = vi.fn();
let hear: ((paths: string[]) => void) | null = null;
const original = window.electron;

/** The disk: each folder's items, `/` at the end of a folder's name. */
let disk: Record<string, string[]>;
const item = (folder: string, name: string): FolderEntry => ({
  name: name.replace('/', ''),
  path: `${folder}/${name.replace('/', '')}`,
  isDirectory: name.endsWith('/'),
});

beforeEach(() => {
  resetPanelStoreForTests();
  resetContentCacheForTests();
  resetPanelWatchForTests();
  disk = {
    '/w': ['data/', 'notes/', 'fit.R', 'form.html', 'README.md'],
    '/w/data': ['raw/', 'counts.csv'],
    '/w/data/raw': ['one.csv', 'two.csv'],
    '/w/notes': ['plan.md'],
  };
  list.mockReset().mockImplementation(async (path: string) =>
    disk[path]
      ? {
          found: true,
          path,
          truncated: false,
          entries: disk[path].map((name) => item(path, name)),
        }
      : { found: false }
  );
  readArtifactFile.mockReset().mockImplementation(async (root: string) => ({
    kind: 'directory',
    title: root,
    path: root,
    found: true,
    entries: Object.entries(disk)
      .filter(([folder]) => folder === root || folder.startsWith(`${root}/`))
      .flatMap(([folder, names]) =>
        names.map((name) => {
          const parentPath = folder.slice(root.length + 1);
          const own = name.replace('/', '');
          return {
            name: own,
            path: `${folder}/${own}`,
            relativePath: parentPath ? `${parentPath}/${own}` : own,
            parentPath,
            isDirectory: name.endsWith('/'),
          };
        })
      ),
  }));
  watch.mockReset().mockResolvedValue(undefined);
  hear = null;
  window.electron = {
    readArtifactFile,
    panelFiles: {
      list,
      watch,
      onChanged: (listener: (paths: string[]) => void) => {
        hear = listener;
        return () => {};
      },
    },
  } as unknown as typeof window.electron;
});
afterEach(() => {
  window.electron = original;
  delete (HTMLElement.prototype as Partial<HTMLElement>).setPointerCapture;
  vi.restoreAllMocks();
});

const row = (name: string) => screen.getByRole('treeitem', { name });
const names = () => screen.queryAllByRole('treeitem').map((each) => each.textContent);
const settle = () => act(async () => {});

describe('FileTree', () => {
  const onOpen = vi.fn();

  function Tree({ selected = null as string | null, start = [] as string[] }) {
    const [expanded, setExpanded] = useState(start);
    return (
      <FileTree
        root="/w"
        selected={selected}
        expanded={expanded}
        onExpandedChange={setExpanded}
        onOpen={onOpen}
      />
    );
  }

  beforeEach(() => onOpen.mockReset());

  async function showTree(props: { selected?: string | null; start?: string[] } = {}) {
    const result = render(<Tree {...props} />);
    await waitFor(() => expect(names().length).toBeGreaterThan(0));
    return result;
  }

  it('reads one level, and the next when its folder is opened', async () => {
    await showTree();
    expect(names()).toEqual(['data', 'notes', 'fit.R', 'form.html', 'README.md']);
    expect(list.mock.calls).toEqual([['/w']]);
    expect(row('data')).toHaveAttribute('aria-expanded', 'false');

    await userEvent.click(row('data'));
    await waitFor(() => expect(names().slice(0, 3)).toEqual(['data', 'raw', 'counts.csv']));
    expect(row('data')).toHaveAttribute('aria-expanded', 'true');
    expect(row('counts.csv')).toHaveAttribute('aria-level', '2');
    expect(row('counts.csv')).toHaveAttribute('aria-posinset', '2');
    expect(onOpen).not.toHaveBeenCalled();

    await userEvent.click(row('data'));
    expect(names()).not.toContain('counts.csv');
    expect(readArtifactFile).not.toHaveBeenCalled();
  });

  it('opens a file here, and in a new tab with ⌘, Ctrl or the middle button', async () => {
    await showTree();
    const fit = { name: 'fit.R', path: '/w/fit.R', isDirectory: false };
    fireEvent.click(row('fit.R'), { detail: 1 });
    expect(onOpen).toHaveBeenLastCalledWith(fit, { newTab: false });
    fireEvent.click(row('fit.R'), { metaKey: true });
    expect(onOpen).toHaveBeenLastCalledWith(fit, { newTab: true });
    fireEvent.click(row('fit.R'), { ctrlKey: true });
    expect(onOpen).toHaveBeenLastCalledWith(fit, { newTab: true });
    fireEvent(row('fit.R'), new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    expect(onOpen).toHaveBeenCalledTimes(4);
    // A folder folds with a click, and opens in a tab of its own with ⌘.
    fireEvent.click(row('data'), { metaKey: true });
    expect(onOpen).toHaveBeenLastCalledWith(
      { name: 'data', path: '/w/data', isDirectory: true },
      { newTab: true }
    );
    expect(row('data')).toHaveAttribute('aria-expanded', 'false');
  });

  it('opens the folders of the file shown, marks it, and leaves them to the person after', async () => {
    await showTree({ selected: '/w/data/raw/two.csv' });
    await waitFor(() => expect(row('two.csv')).toHaveAttribute('aria-selected', 'true'));
    expect(row('one.csv')).toHaveAttribute('aria-selected', 'false');
    expect(row('two.csv')).toHaveAttribute('tabindex', '0');
    await userEvent.click(row('data'));
    expect(names()).not.toContain('two.csv');
    await settle();
    expect(row('data')).toHaveAttribute('aria-expanded', 'false');
  });

  it('is one Tab stop, worked with the arrows, Home, End, Enter and letters', async () => {
    await showTree();
    const user = userEvent.setup();
    await user.tab();
    expect(screen.getByRole('searchbox')).toHaveFocus();
    await user.tab();
    expect(row('data')).toHaveFocus();
    expect(screen.getAllByRole('treeitem').filter((each) => each.tabIndex === 0)).toHaveLength(1);

    await user.keyboard('{ArrowRight}');
    await waitFor(() => expect(names()).toContain('counts.csv'));
    expect(row('data')).toHaveFocus();
    await user.keyboard('{ArrowRight}');
    expect(row('raw')).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(row('counts.csv')).toHaveFocus();
    await user.keyboard('{ArrowLeft}');
    expect(row('data')).toHaveFocus();
    await user.keyboard('{ArrowLeft}');
    expect(names()).not.toContain('counts.csv');
    await user.keyboard('{End}');
    expect(row('README.md')).toHaveFocus();
    await user.keyboard('{Home}');
    expect(row('data')).toHaveFocus();
    // f, then f again, goes from one to the next.
    await user.keyboard('f');
    expect(row('fit.R')).toHaveFocus();
    await user.keyboard('f');
    expect(row('form.html')).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(onOpen).toHaveBeenLastCalledWith(expect.objectContaining({ path: '/w/form.html' }), {
      newTab: false,
    });
    await user.keyboard('{Meta>}{Enter}{/Meta}');
    expect(onOpen).toHaveBeenLastCalledWith(expect.objectContaining({ path: '/w/form.html' }), {
      newTab: true,
    });
  });

  it('filters the whole folder, read once, with the folders of what it finds', async () => {
    await showTree();
    const user = userEvent.setup();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'TWO' } });
    await waitFor(() => expect(names()).toEqual(['data', 'raw', 'two.csv']));
    expect(readArtifactFile).toHaveBeenCalledTimes(1);
    expect(row('data')).toHaveAttribute('aria-expanded', 'true');

    act(() => screen.getByRole('searchbox').focus());
    await user.keyboard('{ArrowDown}{ArrowDown}{ArrowDown}');
    expect(row('two.csv')).toHaveFocus();
    await user.click(row('raw'));
    expect(names()).toEqual(['data', 'raw']);

    await user.clear(screen.getByRole('searchbox'));
    await user.type(screen.getByRole('searchbox'), 'zzz');
    expect(await screen.findByText('No matching files')).toBeInTheDocument();
    await user.clear(screen.getByRole('searchbox'));
    expect(names()).toEqual(['data', 'notes', 'fit.R', 'form.html', 'README.md']);
  });

  it('does not find dot files, which the levels do not list', async () => {
    disk['/w'] = [...disk['/w'], '.git/', '.env'];
    disk['/w/.git'] = ['fit.lock'];
    await showTree();
    await userEvent.type(screen.getByRole('searchbox'), 'fit');
    await waitFor(() => expect(names()).toEqual(['fit.R']));
  });

  it('says that only the first 10,000 files were looked through', async () => {
    disk['/w'] = Array.from({ length: TREE_READ_LIMIT }, (_, index) => `s${index}.csv`);
    await showTree();
    // Not every row is drawn, and each still says its place among them all.
    expect(names().length).toBeLessThan(400);
    expect(row('s0.csv')).toHaveAttribute('aria-setsize', String(TREE_READ_LIMIT));
    expect(screen.queryByText(TREE_COPY.firstFiles(TREE_READ_LIMIT))).toBeNull();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 's123.csv' } });
    expect(await screen.findByText('The first 10,000 files')).toBeInTheDocument();
    expect(names()).toEqual(['s123.csv']);
  });

  it('shows a level again when a file appears in it, and keeps the focus', async () => {
    await showTree();
    act(() => row('notes').focus());
    disk['/w'] = ['data/', 'fit.R', 'new.csv', 'notes/'];
    await act(async () => hear?.(['/w']));
    expect(names()).toEqual(['data', 'fit.R', 'new.csv', 'notes']);
    expect(row('notes')).toHaveFocus();
  });

  it('says one line when the folder is empty or cannot be opened', async () => {
    disk['/w'] = [];
    const { unmount } = render(<Tree />);
    expect(await screen.findByText(TREE_COPY.empty)).toBeInTheDocument();
    unmount();
    resetPanelWatchForTests();
    disk = {};
    render(<Tree />);
    expect(await screen.findByText(TREE_COPY.unreadable)).toBeInTheDocument();
  });

  it('says so on the row of a folder in it that cannot be opened', async () => {
    delete disk['/w/notes'];
    await showTree();
    expect(screen.queryByText(TREE_COPY.rowUnreadable)).toBeNull();
    await userEvent.click(row('notes'));
    const locked = await screen.findByRole('treeitem', { name: 'notes, can’t be opened' });
    expect(locked).toHaveTextContent(TREE_COPY.rowUnreadable);
    expect(names()).toHaveLength(5);
  });

  it('says a file’s Git status once, as a word in its name', async () => {
    list.mockResolvedValue({
      found: true,
      path: '/w',
      truncated: false,
      branch: 'main',
      entries: [{ ...item('/w', 'fit.R'), status: 'modified' }],
    });
    await showTree();
    expect(row('fit.R, Modified')).toBeInTheDocument();
    expect(screen.getByText('main')).toBeInTheDocument();
  });
});

describe('useTreePane', () => {
  function widthOf(width: number) {
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (
      this: HTMLElement
    ) {
      return this.dataset.testid === 'body' ? width : 0;
    });
  }

  function Panel({ isFolder = false }: { isFolder?: boolean }) {
    const bodyRef = useRef<HTMLDivElement | null>(null);
    const tab = activeTabOf(usePanel(KEY));
    const tree = useTreePane({ panelKey: KEY, tab, isFolder, bodyRef, workingDir: '/w' });
    return (
      <>
        {tree.available && (
          <button type="button" aria-pressed={tree.shown} onClick={tree.toggle}>
            Show files
          </button>
        )}
        <div ref={bodyRef} data-testid="body">
          {tree.pane}
          <div data-testid="content" inert={tree.contentInert}>
            <textarea aria-label="What the file shows" defaultValue="draft" />
          </div>
        </div>
      </>
    );
  }

  const openFile = (path: string, how = {}) =>
    act(() => void panelStore.openPlace(KEY, { kind: 'file', path }, path, how));
  const front = () => activeTabOf(panelStore.get(KEY))!;
  const shownPath = () => currentEntry(front())!.place;
  const button = () => screen.getByRole('button', { name: 'Show files' });
  const tree = () => screen.queryByRole('tree');

  it('is a column for a folder and folded for a file, until the tab says', async () => {
    widthOf(900);
    openFile('/w/fit.R');
    const { rerender } = render(<Panel />);
    expect(tree()).toBeNull();
    expect(button()).toHaveAttribute('aria-pressed', 'false');
    rerender(<Panel isFolder />);
    expect(tree()).toBeInTheDocument();
    expect(screen.getByTestId('content')).not.toHaveAttribute('inert');
    await settle();
    await userEvent.click(button());
    expect(tree()).toBeNull();
    expect(front().tree.open).toBe(false);
  });

  it('stays, with its folder, when the tab goes to another file in it', async () => {
    widthOf(900);
    openFile('/w/data/counts.csv');
    render(<Panel />);
    await userEvent.click(button());
    await waitFor(() => expect(row('counts.csv')).toHaveAttribute('aria-selected', 'true'));
    await waitFor(() => expect(front().tree.root).toBe('/w'));
    await userEvent.click(row('raw'));
    await waitFor(() => expect(names()).toContain('one.csv'));
    await userEvent.click(row('one.csv'));
    expect(shownPath()).toEqual({ kind: 'file', path: '/w/data/raw/one.csv' });
    expect(front().entries).toHaveLength(2);
    expect(row('one.csv')).toHaveAttribute('aria-selected', 'true');
    expect(row('fit.R')).toBeInTheDocument();
    expect(front().tree.expanded).toEqual(['/w/data', '/w/data/raw']);
    // ⌘-click opens a tab of its own.
    await act(async () => void fireEvent.click(row('fit.R'), { metaKey: true }));
    expect(panelStore.get(KEY).tabs).toHaveLength(2);
    expect(shownPath()).toEqual({ kind: 'file', path: '/w/fit.R' });
    expect(tree()).toBeNull();
  });

  it('takes a double click to a new tab, and leaves the first tab where it was', async () => {
    widthOf(900);
    openFile('/w/fit.R');
    render(<Panel />);
    await userEvent.click(button());
    await waitFor(() => expect(names()).toContain('README.md'));
    const target = row('README.md');
    await act(async () => void fireEvent.click(target, { detail: 1 }));
    expect(shownPath()).toEqual({ kind: 'file', path: '/w/README.md' });
    await act(async () => void fireEvent.click(screen.getByTestId('content'), { detail: 2 }));
    const tabs = panelStore.get(KEY).tabs;
    expect(tabs.map((tab) => currentEntry(tab)!.place)).toEqual([
      { kind: 'file', path: '/w/fit.R' },
      { kind: 'file', path: '/w/README.md' },
    ]);
    // A double click on a word opens nothing.
    await act(async () => {
      fireEvent.click(screen.getByTestId('content'), { detail: 1 });
      fireEvent.click(screen.getByTestId('content'), { detail: 2 });
    });
    expect(panelStore.get(KEY).tabs).toHaveLength(2);
  });

  it('lies over the content in a narrow panel, which keeps what it holds', async () => {
    widthOf(360);
    openFile('/w/fit.R');
    render(<Panel />);
    const draft = screen.getByRole('textbox', { name: 'What the file shows' });
    await userEvent.type(draft, ' more');
    expect(tree()).toBeNull();
    await userEvent.click(button());
    expect(screen.getByTestId('file-tree-pane')).toHaveAttribute('data-over');
    expect(screen.getByTestId('content')).toHaveAttribute('inert');
    expect(within(screen.getByTestId('file-tree-pane')).getByRole('searchbox')).toHaveFocus();
    expect(screen.queryByRole('separator')).toBeNull();
    // Not saved: the same tab in a wide panel is as it was.
    expect(front().tree.open).toBeNull();

    await userEvent.keyboard('zz{Escape}');
    expect(screen.getByRole('searchbox')).toHaveValue('');
    expect(tree()).toBeInTheDocument();
    act(() => screen.getByRole('searchbox').focus());
    await userEvent.keyboard('{Escape}');
    expect(tree()).toBeNull();
    expect(button()).toHaveFocus();

    await userEvent.click(button());
    await waitFor(() => expect(names()).toContain('README.md'));
    await userEvent.click(row('README.md'));
    expect(tree()).toBeNull();
    expect(shownPath()).toEqual({ kind: 'file', path: '/w/README.md' });
    expect(draft).toHaveValue('draft more');
  });

  it('keeps its width with the tab, and leaves the content 300px', async () => {
    widthOf(640);
    const capture = vi.fn();
    HTMLElement.prototype.setPointerCapture = capture;
    openFile('/w');
    render(<Panel isFolder />);
    const edge = await screen.findByRole('separator', { name: 'Resize files' });
    expect(edge).toHaveAttribute('aria-valuenow', '220');
    expect(edge).toHaveAttribute('aria-valuemax', '340');
    // A drag is drawn as it goes and kept once, at its end.
    const setTree = vi.spyOn(panelStore, 'setTree');
    fireEvent.pointerDown(edge, { button: 0, clientX: 220, pointerId: 1 });
    expect(capture).toHaveBeenCalledWith(1);
    fireEvent.pointerMove(edge, { clientX: 250, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 900, pointerId: 1 });
    expect(edge).toHaveAttribute('aria-valuenow', '340');
    expect(setTree).not.toHaveBeenCalled();
    fireEvent.pointerMove(edge, { clientX: 220, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 260, pointerId: 1 });
    fireEvent.pointerUp(edge, { pointerId: 1 });
    expect(setTree).toHaveBeenCalledTimes(1);
    expect(front().tree.width).toBe(260);

    expect(edge).toHaveFocus();
    await userEvent.dblClick(edge);
    expect(front().tree.width).toBe(220);
    await userEvent.keyboard('{ArrowRight}');
    expect(front().tree.width).toBe(236);
    await userEvent.keyboard('{End}');
    expect(edge).toHaveAttribute('aria-valuenow', '340');
    await userEvent.keyboard('{Home}');
    expect(front().tree.width).toBe(180);
  });

  it('is offered for what is on disk, and not where folders cannot be read', () => {
    widthOf(900);
    act(
      () =>
        void panelStore.openPlace(KEY, { kind: 'web', url: 'https://a.org', origin: 'person' }, 'a')
    );
    const { rerender } = render(<Panel />);
    expect(screen.queryByRole('button', { name: 'Show files' })).toBeNull();
    openFile('/w/fit.R');
    expect(button()).toBeInTheDocument();
    delete (window.electron as { panelFiles?: unknown }).panelFiles;
    rerender(<Panel isFolder />);
    expect(screen.queryByRole('button', { name: 'Show files' })).toBeNull();
    expect(tree()).toBeNull();
  });
});
