import {
  type KeyboardEvent,
  type MouseEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { DUR } from '../../../styles/motion';
import { cn } from '../../../utils';
import { ChevronRight, File, Folder } from '../../icons/app-icons';
import { FilterInput } from '../../ui/filter-input';
import { isCodePath } from '../artifactCodePath';
import { iconForArtifact } from '../artifactIdentity';
import type {
  ArtifactFileEntry,
  ArtifactFilePreview,
  ArtifactGitEntry,
  ArtifactGitStatus,
} from '../artifactTypes';
import { extensionFromPath } from '../artifactUtils';
import { opensInDefaultBrowser as opensElsewhere } from '../browserLinks';
import { PREVIEW_COPY } from '../copy';
import { folderListing, useFolders } from '../panel/usePanelContent';
import { foldersTo, listedPath, sameFolderPath } from './treeFit';
import './files.css';

const gitStatusPresentation: Record<ArtifactGitStatus, { label: string; dotClass: string }> = {
  untracked: { label: 'Untracked', dotClass: 'bg-background-info' },
  modified: { label: 'Modified', dotClass: 'bg-background-warning' },
  staged: { label: 'Staged', dotClass: 'bg-background-success' },
  // ⚠ NOT the danger hue. A committed file is the settled, wanted state, and
  // the app's error colour said something had gone wrong with the file the user
  // had just finished with. Muted ink puts it where "nothing to do here"
  // belongs, beside `pushed`.
  committed: { label: 'Committed', dotClass: 'bg-text-muted' },
  pushed: { label: 'Pushed', dotClass: 'bg-text-muted' },
};

/* --------------------------------------------------------------- the panel's tree */

/** A row's height; the rows near the ones in view are drawn at multiples of it. */
const ROW = 28;
/** Rows drawn past each edge of the view. */
const OVERSCAN = 12;
/** Rows drawn before the list has been measured. */
const UNMEASURED = 200;
/** Where the read of a whole folder stops, which it does not say (`utils/artifactDirectory.ts`). */
export const TREE_READ_LIMIT = 10_000;
/** How long after a letter the next one adds to it. */
const TYPE_AHEAD_MS = 600;

export const TREE_COPY = {
  label: 'Files',
  unreadable: 'This folder can’t be opened.',
  /** After the name of an open folder in the tree. */
  rowUnreadable: 'can’t be opened',
  empty: 'This folder is empty.',
  firstFiles: (count: number) => `The first ${count.toLocaleString('en-US')} files`,
} as const;

/** Something in a folder, as a row names it. */
export interface TreeItem {
  name: string;
  path: string;
  isDirectory: boolean;
}

type OpenItem = (item: TreeItem, how: { newTab: boolean }) => void;

interface TreeRow extends TreeItem {
  depth: number;
  status?: ArtifactGitStatus;
  /** Its place among the rows of its folder, for a screen reader. */
  position: number;
  siblings: number;
  expanded: boolean;
  /** An open folder that could not be read: its row says so, as nothing is drawn under it. */
  unreadable?: boolean;
}

/** The glyph of a row: the one the file's tab draws (`iconForArtifact`). */
export function itemGlyph(item: TreeItem) {
  if (item.isDirectory) return Folder;
  // A name with no extension is a file here: the folder says which of its items are folders.
  if (!extensionFromPath(item.name) && !isCodePath(item.name)) return File;
  return iconForArtifact({ kind: 'file', title: item.name, path: item.path });
}

/** ⌘-click, Ctrl-click or a middle click: a new tab (panel.md 3.4). */
export function opensNewTab(event: Pick<MouseEvent, 'button' | 'metaKey' | 'ctrlKey'>): boolean {
  return opensElsewhere(event);
}

type WholeTree = { root: string; entries: (ArtifactFileEntry | ArtifactGitEntry)[]; cut: boolean };

/** Every file under `root`, read once when a filter needs it, and forgotten with the filter. */
function useWholeTree(root: string, wanted: boolean): WholeTree | null {
  const [tree, setTree] = useState<WholeTree | null>(null);
  useEffect(() => {
    if (!wanted) {
      setTree(null);
      return;
    }
    let left = false;
    const keep = (found: ArtifactFilePreview | null) => {
      if (left) return;
      const entries =
        found?.kind === 'directory' || found?.kind === 'gitDirectory' ? found.entries : [];
      setTree({
        root,
        // The levels hide dot files, so the filter does not find them either.
        entries: entries.filter((entry) => !/(?:^|\/)\./.test(entry.relativePath)),
        // A repository is read from Git's own list, which is whole.
        cut: found?.kind === 'directory' && entries.length >= TREE_READ_LIMIT,
      });
    };
    window.electron.readArtifactFile(root).then(keep, () => keep(null));
    return () => {
      left = true;
    };
  }, [root, wanted]);
  return tree?.root === root && wanted ? tree : null;
}

/** The rows of the levels that are open, top to bottom, and the folders that gave them. */
function openRows(root: string, expanded: ReadonlySet<string>) {
  const rows: TreeRow[] = [];
  const folders = [root];
  let cut = 0;
  const add = (folder: string, depth: number) => {
    const listing = folderListing(folder);
    if (!listing?.found) return;
    if (listing.truncated) cut = Math.max(cut, listing.entries.length);
    listing.entries.forEach((entry, index) => {
      const open = entry.isDirectory && expanded.has(entry.path);
      rows.push({
        name: entry.name,
        path: entry.path,
        isDirectory: entry.isDirectory,
        status: entry.status,
        depth,
        position: index + 1,
        siblings: listing.entries.length,
        expanded: open,
        unreadable: open && folderListing(entry.path)?.found === false,
      });
      if (!open) return;
      folders.push(entry.path);
      add(entry.path, depth + 1);
    });
  };
  add(root, 0);
  return { rows, folders, cut };
}

/** The rows a filter finds, under the folders they are in. */
function foundRows(tree: WholeTree, query: string, folded: ReadonlySet<string>): TreeRow[] {
  const wanted = new Set<string>();
  for (const { relativePath } of tree.entries) {
    if (!relativePath.toLocaleLowerCase().includes(query)) continue;
    const parts = relativePath.split('/');
    for (let length = 1; length <= parts.length; length += 1) {
      wanted.add(parts.slice(0, length).join('/'));
    }
  }
  const children = new Map<string, (ArtifactFileEntry | ArtifactGitEntry)[]>();
  for (const entry of tree.entries) {
    if (!wanted.has(entry.relativePath)) continue;
    const siblings = children.get(entry.parentPath);
    if (siblings) siblings.push(entry);
    else children.set(entry.parentPath, [entry]);
  }
  const rows: TreeRow[] = [];
  const add = (parent: string, depth: number) => {
    const siblings = children.get(parent) ?? [];
    siblings.forEach((entry, index) => {
      const open = entry.isDirectory && !folded.has(entry.path);
      rows.push({
        name: entry.name,
        path: entry.path,
        isDirectory: entry.isDirectory,
        ...('status' in entry && !entry.isDirectory ? { status: entry.status } : {}),
        depth,
        position: index + 1,
        siblings: siblings.length,
        expanded: open,
      });
      if (open) add(entry.relativePath, depth + 1);
    });
  };
  add('', 0);
  return rows;
}

/**
 * The folder a tab's file is in, as a tree (panel.md 12.3). A level is read when its folder is
 * opened; the first character of a filter reads the whole folder once. A click on a folder opens
 * or folds it, a click on a file opens it.
 */
export function FileTree({
  root,
  selected,
  expanded,
  onExpandedChange,
  onOpen,
  visible = true,
  focusFilter = false,
}: {
  root: string;
  /** What the tab shows. */
  selected: string | null;
  expanded: readonly string[];
  onExpandedChange: (expanded: string[]) => void;
  onOpen: OpenItem;
  /** False reads and watches nothing. */
  visible?: boolean;
  /** Put the caret in the filter once, as the tree comes over the content. */
  focusFilter?: boolean;
}) {
  const [filter, setFilter] = useState('');
  const query = filter.trim().toLocaleLowerCase();
  const whole = useWholeTree(root, query !== '');
  const [foldedFound, setFoldedFound] = useState<ReadonlySet<string>>(new Set());

  const listing = folderListing(root);
  const listedRoot = listing?.found ? listing.path : root;
  const open = useMemo(() => new Set(expanded), [expanded]);
  const levels = openRows(root, open);
  useFolders(levels.folders, visible);

  const found = useMemo(
    () => (whole && query ? foundRows(whole, query, foldedFound) : []),
    [whole, query, foldedFound]
  );
  const rows = query ? found : levels.rows;
  const cut = query ? (whole?.cut ? TREE_READ_LIMIT : 0) : levels.cut;

  // The row of what the tab shows. Main lists `~/data` as `/Users/ana/data`.
  const current = selected === null ? null : listedPath(selected, root, listedRoot);
  const isCurrent = (row: TreeItem) => current !== null && sameFolderPath(row.path, current);

  /* ---- which rows are drawn */
  const listRef = useRef<HTMLDivElement | null>(null);
  const [view, setView] = useState({ top: 0, height: 0 });
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const measure = () =>
      setView((before) =>
        before.top === list.scrollTop && before.height === list.clientHeight
          ? before
          : { top: list.scrollTop, height: list.clientHeight }
      );
    measure();
    list.addEventListener('scroll', measure, { passive: true });
    const resizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    resizes?.observe(list);
    return () => {
      list.removeEventListener('scroll', measure);
      resizes?.disconnect();
    };
  }, []);
  const first = view.height ? Math.max(0, Math.floor(view.top / ROW) - OVERSCAN) : 0;
  const last = view.height
    ? Math.min(rows.length, Math.ceil((view.top + view.height) / ROW) + OVERSCAN)
    : Math.min(rows.length, UNMEASURED);

  // One row takes the Tab key: the one last reached, else the one shown, else the first.
  const [reached, setReached] = useState<string | null>(null);
  let active = reached === null ? -1 : rows.findIndex((row) => row.path === reached);
  if (active < 0) active = Math.max(0, rows.findIndex(isCurrent));
  const drawn: number[] = [];
  for (let index = first; index < last; index += 1) drawn.push(index);
  // It is drawn wherever it is, so scrolling never takes the focus away.
  if (rows.length > 0 && (active < first || active >= last)) {
    if (active < first) drawn.unshift(active);
    else drawn.push(active);
  }

  const scrollTo = useCallback((index: number, centre: boolean) => {
    const list = listRef.current;
    if (!list) return;
    const top = index * ROW;
    if (top >= list.scrollTop && top + ROW <= list.scrollTop + list.clientHeight) return;
    if (centre) list.scrollTop = Math.max(0, top - (list.clientHeight - ROW) / 2);
    else if (top < list.scrollTop) list.scrollTop = top;
    else list.scrollTop = top + ROW - list.clientHeight;
  }, []);

  /* ---- the file shown: its folders are opened, and it is scrolled to, once */
  const reveal = useRef<{ key: string; opened: boolean; scrolled: boolean } | null>(null);
  const key = listing?.found && current !== null ? `${listedRoot}\n${current}` : null;
  const shownAt = query ? -1 : rows.findIndex(isCurrent);
  useLayoutEffect(() => {
    if (key === null || current === null) return;
    if (reveal.current?.key !== key) reveal.current = { key, opened: false, scrolled: false };
    const step = reveal.current;
    if (!step.opened) {
      step.opened = true;
      const missing = foldersTo(listedRoot, current).filter((folder) => !open.has(folder));
      if (missing.length) onExpandedChange([...expanded, ...missing]);
    }
    if (!step.scrolled && shownAt >= 0) {
      step.scrolled = true;
      scrollTo(shownAt, true);
    }
  }, [key, current, listedRoot, open, expanded, onExpandedChange, shownAt, scrollTo]);

  /* ---- rows a folder has just given fade in; rows scrolled to do not */
  const before = useRef<{ paths: ReadonlySet<string>; fresh: ReadonlySet<string>; at: number }>({
    paths: new Set(),
    fresh: new Set(),
    at: 0,
  });
  const paths = rows.map((row) => row.path);
  if (
    paths.length !== before.current.paths.size ||
    paths.some((path) => !before.current.paths.has(path))
  ) {
    const known = before.current.paths;
    before.current = {
      paths: new Set(paths),
      fresh: new Set(paths.filter((path) => !known.has(path))),
      at: Date.now(),
    };
  }
  const fresh = Date.now() - before.current.at < DUR.fast ? before.current.fresh : null;

  /* ---- keys */
  const typed = useRef({ text: '', at: 0 });
  const focusRow = (index: number) => {
    const row = rows[index];
    if (!row) return;
    scrollTo(index, false);
    setReached(row.path);
    focusNext.current = row.path;
  };
  // The row may be drawn only by the render this causes.
  const focusNext = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (focusNext.current === null) return;
    const wanted = focusNext.current;
    focusNext.current = null;
    for (const row of listRef.current?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? []) {
      if (row.dataset.path === wanted) row.focus({ preventScroll: true });
    }
  });

  const toggle = (row: TreeRow) => {
    if (query) {
      setFoldedFound((folded) => {
        const next = new Set(folded);
        if (!next.delete(row.path)) next.add(row.path);
        return next;
      });
      return;
    }
    onExpandedChange(
      row.expanded ? expanded.filter((folder) => folder !== row.path) : [...expanded, row.path]
    );
  };
  const act = (row: TreeRow, newTab: boolean) => {
    setReached(row.path);
    if (row.isDirectory && !newTab) toggle(row);
    else onOpen({ name: row.name, path: row.path, isDirectory: row.isDirectory }, { newTab });
  };

  const onListKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const row = rows[active];
    if (!row || event.altKey) return;
    const modified = event.metaKey || event.ctrlKey;
    if (event.key === 'Enter') {
      event.preventDefault();
      act(row, modified);
      return;
    }
    if (modified) return;
    let next = -1;
    switch (event.key) {
      case 'ArrowDown':
        next = Math.min(rows.length - 1, active + 1);
        break;
      case 'ArrowUp':
        next = Math.max(0, active - 1);
        break;
      case 'Home':
        next = 0;
        break;
      case 'End':
        next = rows.length - 1;
        break;
      case 'ArrowRight':
        if (row.isDirectory && !row.expanded) toggle(row);
        else if (row.isDirectory && rows[active + 1]?.depth === row.depth + 1) next = active + 1;
        else next = active;
        break;
      case 'ArrowLeft':
        next = active;
        if (row.isDirectory && row.expanded) toggle(row);
        else while (next > 0 && rows[next].depth >= row.depth && row.depth > 0) next -= 1;
        break;
      default: {
        if (event.key.length !== 1 || event.key === ' ') return;
        const now = Date.now();
        const text = now - typed.current.at > TYPE_AHEAD_MS ? '' : typed.current.text;
        typed.current = { text: text + event.key.toLocaleLowerCase(), at: now };
        // The same letter again goes to the next one; more letters look from this row on.
        const letters = [...typed.current.text];
        const repeated = letters.every((letter) => letter === letters[0]);
        const start = repeated ? letters[0] : typed.current.text;
        const from = repeated ? active + 1 : active;
        for (let step = 0; step < rows.length && next < 0; step += 1) {
          const at = (from + step) % rows.length;
          if (rows[at].name.toLocaleLowerCase().startsWith(start)) next = at;
        }
        if (next < 0) next = active;
      }
    }
    event.preventDefault();
    if (next >= 0) focusRow(next);
  };

  /* ---- drawn */
  const filterRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (focusFilter) filterRef.current?.focus({ preventScroll: true });
    // Once, as it opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  let message: string | null = null;
  if (query) {
    if (whole && rows.length === 0) message = PREVIEW_COPY.noMatchingFiles;
  } else if (listing && !listing.found) message = TREE_COPY.unreadable;
  else if (listing && rows.length === 0) message = TREE_COPY.empty;
  const branch = listing?.found ? listing.branch : undefined;

  return (
    <div className="br-tree">
      <div className="br-tree__head">
        <FilterInput
          ref={filterRef}
          value={filter}
          onValueChange={(next) => {
            setFilter(next);
            setFoldedFound(new Set());
            if (listRef.current) listRef.current.scrollTop = 0;
          }}
          label={PREVIEW_COPY.filterFolder}
          placeholder={PREVIEW_COPY.filterFiles}
          findShortcut={false}
          className="br-tree__filter"
          onKeyDown={(event) => {
            if (event.key !== 'ArrowDown' || rows.length === 0) return;
            event.preventDefault();
            focusRow(query ? 0 : active);
          }}
        />
        {branch && (
          <span className="br-tree__branch" title={branch}>
            {branch}
          </span>
        )}
      </div>
      <div
        ref={listRef}
        role="tree"
        aria-label={TREE_COPY.label}
        className="br-tree__list"
        onKeyDown={onListKeyDown}
      >
        <div className="br-tree__rows" role="none" style={{ height: rows.length * ROW }}>
          {drawn.map((index) => {
            const row = rows[index];
            const Glyph = itemGlyph(row);
            const shown = isCurrent(row);
            const status =
              row.isDirectory || !row.status ? null : gitStatusPresentation[row.status];
            const said = status?.label ?? (row.unreadable ? TREE_COPY.rowUnreadable : undefined);
            return (
              <button
                key={row.path}
                type="button"
                role="treeitem"
                className="br-tree__row"
                data-path={row.path}
                data-fresh={fresh?.has(row.path) ? '' : undefined}
                style={{ top: index * ROW, paddingInlineStart: 8 + row.depth * 12 }}
                tabIndex={index === active ? 0 : -1}
                aria-level={row.depth + 1}
                aria-posinset={row.position}
                aria-setsize={row.siblings}
                aria-expanded={row.isDirectory ? row.expanded : undefined}
                aria-selected={shown}
                aria-current={shown ? 'true' : undefined}
                // Git status is said once: a dot, and the word in the name.
                aria-label={said ? `${row.name}, ${said}` : row.name}
                title={said ? `${row.name} · ${said}` : row.name}
                onFocus={() => setReached(row.path)}
                onClick={(event) => {
                  // The second click of a double click belongs to the first (`useTreePane`).
                  if (event.detail > 1) return;
                  act(row, opensNewTab(event));
                }}
                onAuxClick={(event) => {
                  if (event.button !== 1) return;
                  event.preventDefault();
                  act(row, true);
                }}
              >
                <span className="br-tree__lead" aria-hidden="true">
                  {row.isDirectory ? (
                    <ChevronRight size={14} className="br-tree__chevron" />
                  ) : (
                    status && <span className={cn('h-1.5 w-1.5', status.dotClass)} />
                  )}
                </span>
                <Glyph size={16} className="br-tree__glyph" aria-hidden="true" />
                <span className="br-tree__name">{row.name}</span>
                {row.unreadable && (
                  <span className="br-tree__say" aria-hidden="true">
                    {TREE_COPY.rowUnreadable}
                  </span>
                )}
              </button>
            );
          })}
        </div>
        {message && <p className="br-tree__note">{message}</p>}
        {cut > 0 && !message && <p className="br-tree__note">{TREE_COPY.firstFiles(cut)}</p>}
      </div>
    </div>
  );
}
