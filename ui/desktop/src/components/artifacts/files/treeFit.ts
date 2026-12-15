import type { PanelTab } from '../panel/panelTypes';

/**
 * Where the panel's file tree goes and what it lists (panel.md 12.1, 12.2), as pure functions. The
 * widths are the panel body's own, measured, never the window's.
 */

export const TREE_MIN = 180;
export const TREE_DEFAULT = 220;
export const TREE_MAX = 420;
/** What a column leaves the content, however far its edge is dragged. */
export const CONTENT_MIN = 300;
/** From this body width the tree is a column; narrower, it lies over the body. */
export const TREE_SIDE_FROM = 520;
/** One press of an arrow on the tree's edge. */
export const TREE_STEP = 16;

/** What a tab asks for (`tree.open`), or what its kind says while it has not asked. */
export function treeWanted(open: boolean | null, isFolder: boolean): boolean {
  return open ?? isFolder;
}

/** A column where there is room for one, a layer over the body where there is not. */
export function treeFitsBeside(bodyWidth: number): boolean {
  return bodyWidth >= TREE_SIDE_FROM;
}

/** The widest a column may be in this body. */
export function treeMaxWidth(bodyWidth: number): number {
  return Math.max(TREE_MIN, Math.min(TREE_MAX, Math.floor(bodyWidth - CONTENT_MIN)));
}

/** The width a column is drawn at: what was saved, kept within the limits of this body. */
export function treeWidthIn(saved: number, bodyWidth: number): number {
  const width = Number.isFinite(saved) ? saved : TREE_DEFAULT;
  return Math.round(Math.min(treeMaxWidth(bodyWidth), Math.max(TREE_MIN, width)));
}

/**
 * The width a tab's tree starts at (12.2): its own once it has shown one, else that of the nearest
 * tab that has, so a new tab's tree is as wide as the one beside it.
 */
export function treeWidthOf(tabs: readonly PanelTab[], tab: PanelTab): number {
  const at = tabs.findIndex((each) => each.id === tab.id);
  const near = [tab, ...tabs.slice(0, Math.max(0, at)).reverse(), ...tabs.slice(at + 1)];
  return (near.find((each) => each.tree.root !== null) ?? tab).tree.width;
}

/** Windows paths: a drive letter or a network share. They are compared without case. */
const WINDOWS = /^(?:[a-z]:[\\/]|\\\\)/i;

function comparable(path: string): string {
  const windows = WINDOWS.test(path);
  const slashed = windows ? path.replace(/\\/g, '/').toLowerCase() : path;
  // `/` and `c:/` stay as they are; every other folder loses its closing slash.
  return slashed.length > 1 && !/^[a-z]:\/$/.test(slashed) ? slashed.replace(/\/+$/, '') : slashed;
}

/** Whether `path` is `folder` or inside it. Names only: nothing is read. */
export function folderContains(folder: string, path: string): boolean {
  const outer = comparable(folder);
  const inner = comparable(path);
  if (!outer || !inner) return false;
  return inner === outer || inner.startsWith(outer.endsWith('/') ? outer : `${outer}/`);
}

export function sameFolderPath(left: string, right: string): boolean {
  return comparable(left) === comparable(right);
}

/** The folder a path is in; a root is in itself. */
export function parentFolder(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  const cut = WINDOWS.test(path)
    ? Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
    : trimmed.lastIndexOf('/');
  if (cut < 0) return trimmed || path;
  const parent = trimmed.slice(0, cut);
  if (parent === '') return path[0];
  return /^[a-z]:$/i.test(parent) ? `${parent}${trimmed[cut]}` : parent;
}

/**
 * The folder a tab's tree lists (12.1): the one it has while the path is still inside it; else the
 * folder shown; else, for a file, the chat's working folder when the file is in it, or the file's
 * own folder.
 */
export function treeRootFor(
  path: string,
  isFolder: boolean,
  root: string | null,
  workingDir?: string
): string {
  if (root && folderContains(root, path)) return root;
  if (isFolder) return path;
  if (workingDir && folderContains(workingDir, path)) return workingDir;
  return parentFolder(path);
}

/** The folders between `root` and `path`, outermost first: what is expanded to show `path`. */
export function foldersTo(root: string, path: string): string[] {
  if (!folderContains(root, path)) return [];
  const found: string[] = [];
  let current = path;
  while (!sameFolderPath(current, root)) {
    const parent = parentFolder(current);
    if (parent === current || sameFolderPath(parent, root)) break;
    found.unshift(parent);
    current = parent;
  }
  return found;
}

/**
 * A path as main lists it. A place can be written `~/data/a.csv` and its folder is listed as
 * `/Users/ana/data`, so the part after `root` is put after the folder main answered with.
 */
export function listedPath(path: string, root: string, listedRoot: string): string {
  if (sameFolderPath(root, listedRoot) || !folderContains(root, path)) return path;
  const rest = path.slice(root.replace(/[\\/]+$/, '').length);
  return `${listedRoot.replace(/[\\/]+$/, '')}${rest}`;
}
