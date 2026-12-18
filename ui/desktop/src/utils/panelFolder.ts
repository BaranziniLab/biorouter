/**
 * One level of a folder for the side panel (context.md 6, panel.md 12): the listing a folder tab
 * shows, and the rows a tree adds when a folder is expanded. Also the text-only reading of a path
 * the person typed in the location field.
 *
 * The caller decides whether the panel may read the folder (`isPanelReadable` in main.ts); this
 * refuses a symbolic link itself, so a link inside a readable folder cannot lead the listing out.
 * Refused and missing answer the same `{ found: false }`.
 */
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { compareListedEntries, isListedDirent } from './artifactDirectory';
import { readGitFolderStatus, type GitArtifactStatus, type GitFolderStatus } from './artifactGit';
import { mapWithConcurrency } from './mapWithConcurrency';

/** The platform names `process.platform` can take. */
type Platform = typeof process.platform;

/** A listing past this many entries is cut, and says so (`truncated`). */
export const MAX_PANEL_FOLDER_ENTRIES = 5000;
/** At most this many `lstat` calls at once. */
export const PANEL_FOLDER_STAT_CONCURRENCY = 32;

export type FolderEntry = {
  name: string;
  path: string;
  isDirectory: boolean;
  size?: number;
  modifiedAt?: number;
  status?: GitArtifactStatus;
};

export type PanelFolderListing =
  | { found: true; path: string; entries: FolderEntry[]; truncated: boolean; branch?: string }
  | { found: false };

export interface PanelFolderDeps {
  /** The folder's repository status by child name, or null outside a repository. */
  gitStatus(folderPath: string): Promise<GitFolderStatus | null>;
}

export const defaultPanelFolderDeps: PanelFolderDeps = {
  gitStatus: (folderPath) => readGitFolderStatus(folderPath, { stopAt: os.homedir() }),
};

/** List one level of `folderPath` (absolute, already allowed). */
export async function listPanelFolder(
  folderPath: string,
  deps: PanelFolderDeps = defaultPanelFolderDeps
): Promise<PanelFolderListing> {
  if (typeof folderPath !== 'string' || !path.isAbsolute(folderPath)) return { found: false };
  let children: Awaited<ReturnType<typeof readDirectory>>;
  try {
    const stats = await fs.lstat(folderPath);
    if (stats.isSymbolicLink() || !stats.isDirectory()) return { found: false };
    children = await readDirectory(folderPath);
  } catch {
    return { found: false };
  }

  const listed = children
    .filter(isListedDirent)
    .map((child) => ({ name: child.name, isDirectory: child.isDirectory() }))
    .sort(compareListedEntries);
  const truncated = listed.length > MAX_PANEL_FOLDER_ENTRIES;
  const kept = truncated ? listed.slice(0, MAX_PANEL_FOLDER_ENTRIES) : listed;

  const [stated, git] = await Promise.all([
    mapWithConcurrency(kept, PANEL_FOLDER_STAT_CONCURRENCY, async (child) => {
      const entryPath = path.join(folderPath, child.name);
      try {
        const stats = await fs.lstat(entryPath);
        // Replaced by a link, a socket or a device since it was read: left out.
        if (stats.isSymbolicLink() || (!stats.isDirectory() && !stats.isFile())) return null;
        const entry: FolderEntry = {
          name: child.name,
          path: entryPath,
          isDirectory: stats.isDirectory(),
          modifiedAt: stats.mtimeMs,
        };
        if (stats.isFile()) entry.size = stats.size;
        return entry;
      } catch {
        // Gone since it was read: left out.
        return null;
      }
    }),
    deps.gitStatus(folderPath).catch(() => null),
  ]);

  const entries: FolderEntry[] = [];
  for (const entry of stated) {
    if (!entry) continue;
    const status = git?.statuses.get(entry.name) ?? git?.all;
    if (status) entry.status = status;
    entries.push(entry);
  }
  return git
    ? { found: true, path: folderPath, entries, truncated, branch: git.branch }
    : { found: true, path: folderPath, entries, truncated };
}

function readDirectory(folderPath: string) {
  return fs.readdir(folderPath, { withFileTypes: true });
}

/**
 * The absolute path the person meant by what they typed (panel.md 9): `~` and `~/…`, a path
 * relative to `base` (the tab's folder, else the chat's working folder; the home folder when
 * there is neither), `file://` with no host (or `localhost`), and on Windows drive letters, `/`
 * spelled as `\`, and UNC paths. Text only: it never reads the disk, so it never says whether the
 * path exists. A `file://` address naming another host comes back as typed.
 */
export function resolveTypedPanelPath(
  typed: string,
  base: string | null,
  options: { home: string; platform: Platform }
): string {
  const lib = options.platform === 'win32' ? path.win32 : path.posix;
  let text = typeof typed === 'string' ? typed.trim() : '';
  if (!text) return text;

  if (/^file:/i.test(text)) {
    let url: URL;
    try {
      url = new URL(text);
    } catch {
      return text;
    }
    let pathname: string;
    try {
      pathname = decodeURIComponent(url.pathname);
    } catch {
      return text;
    }
    const host = url.hostname.toLowerCase();
    if (host && host !== 'localhost') {
      if (options.platform !== 'win32') return text;
      return lib.normalize(`\\\\${url.hostname}${pathname.replace(/\//g, '\\')}`);
    }
    if (options.platform === 'win32' && /^\/[a-z]:/i.test(pathname)) pathname = pathname.slice(1);
    text = pathname;
  }

  const tilde = options.platform === 'win32' ? /^~(?=$|[\\/])/ : /^~(?=$|\/)/;
  if (tilde.test(text)) {
    text = lib.join(options.home, text.slice(1));
  }

  if (lib.isAbsolute(text)) return lib.normalize(text);
  const anchor = base && lib.isAbsolute(base) ? base : options.home;
  return lib.resolve(anchor, text);
}
