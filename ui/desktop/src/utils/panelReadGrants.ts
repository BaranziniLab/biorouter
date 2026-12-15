/**
 * Paths the person handed to the side panel by hand (context.md 6.1): a file or folder picked in
 * the native dialog the panel opens, or dropped on the panel. They add ONE thing to the preview
 * allowlist, for the panel's reads only: `isPanelReadable` in main.ts is "the allowlist, or a
 * grant of this window". Precedent: `nativeSaveFileGrants.ts`, which differs on purpose in one
 * place: a save grant ends with the page, a read grant survives a reload of the page (the panel
 * restores its tabs) and ends only when the WINDOW closes.
 *
 * What a grant is not:
 * - never a write: it is not a root of `allowedFileRoots`, which `write-file` shares;
 * - never the model's: nothing here reaches the daemon, and the agent's doors ask the folder card;
 * - never persisted: a new window, or the app started again, has none.
 *
 * The renderer can never name a path to grant: `choose` records the dialog's answer in main, and
 * `grantDropped` takes the path preload read from a dropped `File` (`webUtils.getPathForFile`,
 * empty for a `File` a page made).
 */
import fsSync from 'node:fs';
import path from 'node:path';
import { canonicalizeForContainmentAsync, isSensitivePreviewPath } from './pathContainment';

/** The platform names `process.platform` can take. */
type Platform = typeof process.platform;

/** The most grants one window keeps; the oldest goes first. */
export const MAX_PANEL_GRANTS_PER_WINDOW = 32;

export type PanelGrantKind = 'file' | 'folder';

/** One grant: the real path of a file, or of a folder and everything inside it. */
export type PanelGrant = { realPath: string; kind: PanelGrantKind };

type LstatLike = { isSymbolicLink(): boolean; isDirectory(): boolean; isFile(): boolean };

export interface PanelGrantDeps {
  lstat(p: string): Promise<LstatLike>;
  /** The path with every link resolved, as the allowlist resolves it. */
  realpath(p: string): Promise<string>;
  /** Canonical form of a path that may not exist yet (its deepest existing ancestor, resolved). */
  canonicalize(p: string): Promise<string>;
  isSensitive(p: string): boolean;
  platform: Platform;
}

function callbackRealpath(p: string): Promise<string> {
  // The callback walk, as `canonicalizeForContainmentAsync` uses, so a grant and the allowlist
  // spell one path one way (the native call folds letter case on macOS).
  return new Promise((resolve, reject) => {
    fsSync.realpath(p, (error, resolved) => (error ? reject(error) : resolve(resolved)));
  });
}

export const defaultPanelGrantDeps: PanelGrantDeps = {
  lstat: (p) => fsSync.promises.lstat(p),
  realpath: callbackRealpath,
  canonicalize: (p) => canonicalizeForContainmentAsync(p),
  isSensitive: isSensitivePreviewPath,
  platform: process.platform,
};

/**
 * A filesystem root (`/`, `C:\`), a network share's root (`\\host\share`) or a mounted volume's
 * root (`/Volumes/Disk`, `/media/<user>/Disk`, `/mnt/Disk`, `/run/media/<user>/Disk`). Granting one
 * would grant a whole disk, which no single pick should do.
 */
export function isFilesystemOrVolumeRoot(candidate: string, platform: Platform): boolean {
  const lib = platform === 'win32' ? path.win32 : path.posix;
  const normalized = lib.normalize(candidate);
  const trimmed =
    normalized.length > 1 && /[\\/]$/.test(normalized) ? normalized.slice(0, -1) : normalized;
  if (lib.parse(normalized).root === normalized || lib.parse(trimmed).root === normalized) {
    return true;
  }
  if (platform === 'win32') {
    // `\\host\share` (parse gives `\\host\share\` as the root) and a bare drive `C:`.
    const root = lib.parse(trimmed).root.replace(/[\\/]+$/, '');
    return root.toLowerCase() === trimmed.toLowerCase() || /^[a-z]:$/i.test(trimmed);
  }
  const segments = trimmed.split('/').filter(Boolean);
  if (segments[0] === 'Volumes' && segments.length <= 2) return true;
  if (segments[0] === 'mnt' && segments.length <= 2) return true;
  if (segments[0] === 'media' && segments.length <= 3) return true;
  if (segments[0] === 'run' && segments[1] === 'media' && segments.length <= 4) return true;
  return false;
}

/** The host of a Windows network path (`\\host\share\…`), lower case; null for any other path. */
function uncHost(candidate: string, platform: Platform): string | null {
  if (platform !== 'win32') return null;
  const match = /^[\\/]{2}([^\\/]+)/.exec(candidate);
  return match ? match[1].toLowerCase() : null;
}

function within(candidate: string, grant: PanelGrant, platform: Platform): boolean {
  if (candidate === grant.realPath) return true;
  if (grant.kind !== 'folder') return false;
  const sep = platform === 'win32' ? path.win32.sep : path.posix.sep;
  const base = grant.realPath.endsWith(sep) ? grant.realPath : grant.realPath + sep;
  return candidate.startsWith(base);
}

/** Every window's grants, kept by window id so a reload of the page keeps them. */
export class PanelReadGrants {
  private readonly byWindow = new Map<number, PanelGrant[]>();

  constructor(private readonly deps: PanelGrantDeps = defaultPanelGrantDeps) {}

  /**
   * Record a grant for `windowId` and answer the real path the panel should open, or null when
   * the path is refused: not absolute, sensitive, a symbolic link, neither a file nor a folder,
   * missing, or a filesystem or volume root.
   */
  async grant(windowId: number, candidate: string): Promise<string | null> {
    const { deps } = this;
    const lib = deps.platform === 'win32' ? path.win32 : path.posix;
    if (typeof candidate !== 'string' || !candidate || !lib.isAbsolute(candidate)) return null;
    const spelled = lib.normalize(candidate);
    if (deps.isSensitive(spelled)) return null;
    let kind: PanelGrantKind;
    let realPath: string;
    try {
      const stats = await deps.lstat(spelled);
      if (stats.isSymbolicLink()) return null;
      if (stats.isDirectory()) kind = 'folder';
      else if (stats.isFile()) kind = 'file';
      else return null;
      realPath = await deps.realpath(spelled);
    } catch {
      return null;
    }
    if (deps.isSensitive(realPath)) return null;
    if (
      isFilesystemOrVolumeRoot(spelled, deps.platform) ||
      isFilesystemOrVolumeRoot(realPath, deps.platform)
    ) {
      return null;
    }
    const kept = (this.byWindow.get(windowId) ?? []).filter((grant) => grant.realPath !== realPath);
    kept.push({ realPath, kind });
    while (kept.length > MAX_PANEL_GRANTS_PER_WINDOW) kept.shift();
    this.byWindow.set(windowId, kept);
    return realPath;
  }

  /**
   * True when `candidate` (absolute) is a granted file, or inside a granted folder, of this
   * window. Compared by real path, so a link inside a granted folder that leads out of it is not
   * covered; a sensitive path is never covered, whatever folder holds it.
   */
  async covers(windowId: number, candidate: string): Promise<boolean> {
    const grants = this.byWindow.get(windowId);
    if (!grants || grants.length === 0) return false;
    const { deps } = this;
    const lib = deps.platform === 'win32' ? path.win32 : path.posix;
    if (typeof candidate !== 'string' || !candidate || !lib.isAbsolute(candidate)) return false;
    const spelled = lib.normalize(candidate);
    if (deps.isSensitive(spelled)) return false;
    // A network path is resolved only toward a host the person granted something on: resolving
    // it connects to the host it names, which the allowlist never lets a path do by itself.
    const host = uncHost(spelled, deps.platform);
    if (host !== null && !grants.some((grant) => uncHost(grant.realPath, deps.platform) === host)) {
      return false;
    }
    let canonical: string;
    try {
      canonical = await deps.canonicalize(spelled);
    } catch {
      return false;
    }
    if (deps.isSensitive(canonical)) return false;
    return grants.some((grant) => within(canonical, grant, deps.platform));
  }

  /** This window's grants, oldest first (tests and diagnostics). */
  list(windowId: number): PanelGrant[] {
    return [...(this.byWindow.get(windowId) ?? [])];
  }

  /** The window closed: its grants go with it. A reload of its page keeps them. */
  forget(windowId: number): void {
    this.byWindow.delete(windowId);
  }
}

/**
 * The four fields a browser request carries about the chat's panel (context.md 4.1, PLAN 1.3),
 * read by main's `agentBrowserRequest`, which copies a request field by field: a field it does not
 * copy never reaches the driver. They live here, beside the window's read grants, because they
 * answer the same question for the agent: which of this window's panel tabs it may read.
 *
 * - `tab`: the panel tab the call names (`p-<n>`), or absent.
 * - `front`: the panel's front tab, the default when the chat has no current browser tab; `null`
 *   when the panel is closed.
 * - `onScreen`: the chat is on screen in this window (acting needs it, looking does not).
 * - `provider`: the chat's provider as the daemon's frame named it, 1 to 200 characters.
 *
 * A request missing `front`, `onScreen` or `provider`, or carrying a malformed one, is refused.
 */
export type AgentPanelRequestFields = {
  tab?: string;
  front: string | null;
  onScreen: boolean;
  provider: string;
};

const PANEL_TAB_ID = /^p-[1-9][0-9]{0,8}$/;

/** A panel tab id as the store writes it: `p-1`, `p-2`, … */
export function isPanelTabId(value: unknown): value is string {
  return typeof value === 'string' && PANEL_TAB_ID.test(value);
}

export function agentPanelRequestFields(
  request: Record<string, unknown>
): AgentPanelRequestFields | null {
  const { tab, front, onScreen, provider } = request;
  if (tab !== undefined && !isPanelTabId(tab)) return null;
  if (front !== null && !isPanelTabId(front)) return null;
  if (typeof onScreen !== 'boolean') return null;
  if (typeof provider !== 'string' || provider.length < 1 || provider.length > 200) return null;
  return tab === undefined ? { front, onScreen, provider } : { tab, front, onScreen, provider };
}
