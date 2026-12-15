/**
 * Live updates for the side panel (context.md 5): the files and folders a window's panel shows
 * are watched, and the window is told which of them changed or went away. Nothing else: no
 * content, no reason; the renderer reads again and draws only a new revision.
 *
 * One instance per app, one desired set per window. `setWanted` replaces a window's whole set and
 * is idempotent. No new dependency: `fs.watch`, never recursive.
 *
 * - A file is watched through its PARENT folder and matched by name, so an atomic save (write a
 *   temporary file, rename it over) is one event and the watch survives it.
 * - Folders that are noisy or cannot be watched (the home folder itself, a volume root, the system
 *   temporary folder, anything under `/Volumes`, a UNC path) and any folder whose watch failed
 *   (`EMFILE`, `ENOSPC`, `EPERM`, an error later) are polled with `lstat` every 2 s.
 * - Events wait 120 ms after the last one, at most 500 ms; then each path is `lstat`ed and sent
 *   only when its size, modification time or inode changed. A path that is missing is looked at
 *   again after 150 ms and 400 ms before it is sent, so the gap in a save that deletes first is
 *   never drawn; its watch stays, so a file that comes back is sent.
 * - At most one message per window every 250 ms.
 * - Limits: 64 watched folders per window, 256 per app, 32 listed folders per window; past them,
 *   polling. Events inside `.git`, and events about dot-named entries of a listed folder (the
 *   listing hides them), are dropped.
 * - A hidden or minimised window has no watch and no timer; when it shows, and whenever it gains
 *   focus, one `lstat` pass sends what changed meanwhile.
 *
 * What a window may watch is decided before `setWanted` (main.ts: `isPanelReadable`, the real
 * path, a symbolic link refused). This module never reads a file's content.
 */
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';

/** The platform names `process.platform` can take. */
type Platform = typeof process.platform;

export const WATCH_DEBOUNCE_MS = 120;
export const WATCH_MAX_WAIT_MS = 500;
export const WATCH_SEND_INTERVAL_MS = 250;
export const WATCH_POLL_MS = 2000;
/** When a missing path is looked at again before it is reported, from the first look. */
export const WATCH_MISSING_RECHECKS_MS = [150, 400] as const;
export const MAX_WATCHED_FOLDERS_PER_WINDOW = 64;
export const MAX_WATCHED_FOLDERS_PER_APP = 256;
export const MAX_LISTED_FOLDERS_PER_WINDOW = 32;
/** The children of a listed folder whose last state is kept, to tell a real change from noise. */
const MAX_CHILD_SIGNATURES = 512;

/** One path a window watches, as main admitted it. `path` is what the renderer sent. */
export type PanelWatchTarget = { path: string; kind: 'file' | 'folder'; realPath: string };

type StatLike = {
  size: number;
  mtimeMs: number;
  ino: number;
  isDirectory(): boolean;
  isFile(): boolean;
  isSymbolicLink(): boolean;
};

export interface FolderWatch {
  close(): void;
}

export interface PanelWatcherDeps {
  /**
   * Watch one folder, not recursively. `onEvent` gets the changed entry's name, or null when the
   * platform does not say. Throws when the folder cannot be watched.
   */
  watchFolder(
    folder: string,
    onEvent: (name: string | null) => void,
    onError: (error: unknown) => void
  ): FolderWatch;
  lstat(p: string): Promise<StatLike>;
  /** A folder that is polled rather than watched. */
  pollOnly(folder: string): boolean;
  send(windowId: number, paths: string[]): void;
}

/** null: missing (or unreadable). */
type Signature = { size: number; mtimeMs: number; ino: number; type: 'file' | 'folder' | 'other' };

function signatureOf(stats: StatLike): Signature {
  return {
    size: stats.size,
    mtimeMs: stats.mtimeMs,
    ino: stats.ino,
    type: stats.isSymbolicLink()
      ? 'other'
      : stats.isDirectory()
        ? 'folder'
        : stats.isFile()
          ? 'file'
          : 'other',
  };
}

function sameSignature(a: Signature | null | undefined, b: Signature | null): boolean {
  if (a === undefined) return false;
  if (a === null || b === null) return a === b;
  return a.size === b.size && a.mtimeMs === b.mtimeMs && a.ino === b.ino && a.type === b.type;
}

function hasGitSegment(p: string): boolean {
  return p.split(/[\\/]/).includes('.git');
}

/**
 * The folders polled rather than watched: the home folder itself, a filesystem or volume root,
 * the system temporary folder, anything under `/Volumes`, and a UNC path.
 */
export function defaultPollOnly(options: {
  home: string;
  temp: string[];
  platform: Platform;
}): (folder: string) => boolean {
  const lib = options.platform === 'win32' ? path.win32 : path.posix;
  const fold = (p: string) =>
    options.platform === 'win32' || options.platform === 'darwin' ? p.toLowerCase() : p;
  const home = fold(lib.normalize(options.home));
  const temp = new Set(options.temp.filter(Boolean).map((p) => fold(lib.normalize(p))));
  return (folder: string) => {
    const normalized = lib.normalize(folder);
    const folded = fold(normalized).replace(/[\\/]+$/, '') || fold(normalized);
    if (lib.parse(normalized).root === normalized) return true;
    if (folded === home.replace(/[\\/]+$/, '')) return true;
    if (temp.has(folded) || temp.has(folded + lib.sep)) return true;
    if (options.platform === 'win32') return /^\\\\/.test(normalized) || /^\/\//.test(normalized);
    const segments = normalized.split('/').filter(Boolean);
    if (segments[0] === 'Volumes') return true;
    return false;
  };
}

type Timer = ReturnType<typeof setTimeout>;

type Target = PanelWatchTarget & {
  key: string;
  /** The folder watched for it: the folder itself, or a file's parent. */
  folder: string;
  /** A file's name in its parent; null for a folder. */
  name: string | null;
  /** undefined until the first look; null while missing. */
  signature: Signature | null | undefined;
  /** A listed folder: the children seen in events, by name. */
  children: Map<string, Signature | null>;
  polled: boolean;
  missingTimers: Timer[];
};

type WindowState = {
  targets: Map<string, Target>;
  paused: boolean;
  /** Watched folders this window holds. */
  folders: Set<string>;
  pending: Map<Target, Set<string | null>>;
  debounce: Timer | null;
  firstPendingAt: number;
  outbox: Set<string>;
  sendTimer: Timer | null;
  lastSentAt: number;
  pollTimer: Timer | null;
  /** Bumped by every change of set and by pause, so an answer that arrives late is dropped. */
  generation: number;
};

type FolderEntry = { watch: FolderWatch; windows: Set<number> };

function targetKey(target: PanelWatchTarget): string {
  return `${target.kind}\u0000${target.path}`;
}

export class PanelWatcher {
  private readonly windows = new Map<number, WindowState>();
  private readonly folders = new Map<string, FolderEntry>();
  /** Folders whose watch failed: polled from then on. */
  private readonly failed = new Set<string>();

  constructor(private readonly deps: PanelWatcherDeps) {}

  /** Replace this window's whole set. Targets that stay keep what was last seen of them. */
  setWanted(windowId: number, wanted: readonly PanelWatchTarget[]): void {
    const state = this.state(windowId);
    const next = new Map<string, PanelWatchTarget>();
    for (const target of wanted) next.set(targetKey(target), target);

    let changed = next.size !== state.targets.size;
    for (const [key, target] of state.targets) {
      const kept = next.get(key);
      if (kept && kept.realPath === target.realPath) continue;
      changed = true;
      this.dropTarget(state, target);
    }
    for (const [key, target] of next) {
      if (state.targets.has(key)) continue;
      changed = true;
      const entry: Target = {
        ...target,
        key,
        folder: target.kind === 'folder' ? target.realPath : path.dirname(target.realPath),
        name: target.kind === 'folder' ? null : path.basename(target.realPath),
        signature: undefined,
        children: new Map(),
        polled: true,
        missingTimers: [],
      };
      state.targets.set(key, entry);
    }
    if (!changed) return;
    state.generation += 1;
    if (state.targets.size === 0) {
      this.stopEverything(state);
      return;
    }
    this.lookFirst(state);
    if (!state.paused) this.arrange(windowId, state);
  }

  /** The window was hidden or minimised: no watch, no timer, until it shows. */
  pause(windowId: number): void {
    const state = this.state(windowId);
    if (state.paused) return;
    state.paused = true;
    state.generation += 1;
    this.stopEverything(state);
  }

  /** The window shows again: watch again, and send what changed while it was hidden. */
  resume(windowId: number): void {
    const state = this.windows.get(windowId);
    if (!state || !state.paused) return;
    state.paused = false;
    state.generation += 1;
    if (state.targets.size === 0) return;
    this.arrange(windowId, state);
    this.queue(windowId, state, [...state.targets.values()], null, true);
  }

  /** The window gained focus: one look at everything it watches. */
  refresh(windowId: number): void {
    const state = this.windows.get(windowId);
    if (!state) return;
    if (state.paused) {
      this.resume(windowId);
      return;
    }
    if (state.targets.size === 0) return;
    this.queue(windowId, state, [...state.targets.values()], null, true);
  }

  /** The page navigated, crashed or the window closed: the set is dropped. */
  forget(windowId: number): void {
    const state = this.windows.get(windowId);
    if (!state) return;
    state.generation += 1;
    for (const target of state.targets.values()) this.dropTarget(state, target);
    state.targets.clear();
    this.stopEverything(state);
    this.windows.delete(windowId);
  }

  /** How a window's targets are watched (tests and diagnostics). */
  describe(windowId: number): { path: string; kind: string; polled: boolean }[] {
    const state = this.windows.get(windowId);
    if (!state) return [];
    return [...state.targets.values()].map((t) => ({
      path: t.path,
      kind: t.kind,
      polled: t.polled,
    }));
  }

  /** Folders watched in the whole app (tests and diagnostics). */
  watchedFolderCount(): number {
    return this.folders.size;
  }

  // ── Inside ───────────────────────────────────────────────────────────────

  private state(windowId: number): WindowState {
    let state = this.windows.get(windowId);
    if (!state) {
      state = {
        targets: new Map(),
        paused: false,
        folders: new Set(),
        pending: new Map(),
        debounce: null,
        firstPendingAt: 0,
        outbox: new Set(),
        sendTimer: null,
        lastSentAt: -Infinity,
        pollTimer: null,
        generation: 0,
      };
      this.windows.set(windowId, state);
    }
    return state;
  }

  private dropTarget(state: WindowState, target: Target): void {
    for (const timer of target.missingTimers) clearTimeout(timer);
    target.missingTimers = [];
    state.pending.delete(target);
    state.targets.delete(target.key);
  }

  /** Release every watch and timer this window holds; what was seen of its targets stays. */
  private stopEverything(state: WindowState): void {
    for (const folder of state.folders) this.release(folder, state);
    state.folders.clear();
    if (state.debounce) clearTimeout(state.debounce);
    if (state.sendTimer) clearTimeout(state.sendTimer);
    if (state.pollTimer) clearInterval(state.pollTimer);
    state.debounce = null;
    state.sendTimer = null;
    state.pollTimer = null;
    state.pending.clear();
    state.outbox.clear();
    for (const target of state.targets.values()) {
      for (const timer of target.missingTimers) clearTimeout(timer);
      target.missingTimers = [];
    }
  }

  private windowIdOf(state: WindowState): number | undefined {
    for (const [id, candidate] of this.windows) if (candidate === state) return id;
    return undefined;
  }

  private release(folder: string, state: WindowState): void {
    const entry = this.folders.get(folder);
    if (!entry) return;
    const id = this.windowIdOf(state);
    if (id !== undefined) entry.windows.delete(id);
    if (entry.windows.size === 0) {
      try {
        entry.watch.close();
      } catch {
        // Already closed.
      }
      this.folders.delete(folder);
    }
  }

  /** The first look at targets nobody has looked at yet, so the first event has something to compare. */
  private lookFirst(state: WindowState): void {
    for (const target of state.targets.values()) {
      if (target.signature !== undefined) continue;
      void this.look(target.realPath).then((signature) => {
        if (state.targets.get(target.key) !== target) return;
        if (target.signature === undefined) target.signature = signature;
      });
    }
  }

  private async look(p: string): Promise<Signature | null> {
    try {
      return signatureOf(await this.deps.lstat(p));
    } catch {
      return null;
    }
  }

  /** Decide, in the order the renderer sent them, which targets are watched and which polled. */
  private arrange(windowId: number, state: WindowState): void {
    const wantedFolders = new Set<string>();
    let listed = 0;
    for (const target of state.targets.values()) {
      let polled = this.failed.has(target.folder) || this.deps.pollOnly(target.folder);
      if (hasGitSegment(target.folder)) polled = true;
      if (!polled && target.kind === 'folder') {
        listed += 1;
        if (listed > MAX_LISTED_FOLDERS_PER_WINDOW) polled = true;
      }
      if (!polled && !wantedFolders.has(target.folder)) {
        const sharedByAnother = this.folders.has(target.folder);
        if (wantedFolders.size >= MAX_WATCHED_FOLDERS_PER_WINDOW) polled = true;
        else if (
          !sharedByAnother &&
          !state.folders.has(target.folder) &&
          this.folders.size >= MAX_WATCHED_FOLDERS_PER_APP
        ) {
          polled = true;
        }
      }
      if (!polled) {
        if (!this.hold(windowId, state, target.folder)) polled = true;
        else wantedFolders.add(target.folder);
      }
      target.polled = polled;
    }
    for (const folder of [...state.folders]) {
      if (wantedFolders.has(folder)) continue;
      this.release(folder, state);
      state.folders.delete(folder);
    }
    const anyPolled = [...state.targets.values()].some((target) => target.polled);
    if (anyPolled && !state.pollTimer) {
      state.pollTimer = setInterval(() => this.poll(windowId), WATCH_POLL_MS);
    } else if (!anyPolled && state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
  }

  /** Take a share of the watch on `folder` for this window; false when it cannot be watched. */
  private hold(windowId: number, state: WindowState, folder: string): boolean {
    if (state.folders.has(folder)) return true;
    let entry = this.folders.get(folder);
    if (!entry) {
      let watch: FolderWatch;
      try {
        watch = this.deps.watchFolder(
          folder,
          (name) => this.onFolderEvent(folder, name),
          () => this.onFolderFailed(folder)
        );
      } catch {
        this.failed.add(folder);
        return false;
      }
      entry = { watch, windows: new Set() };
      this.folders.set(folder, entry);
    }
    entry.windows.add(windowId);
    state.folders.add(folder);
    return true;
  }

  private onFolderFailed(folder: string): void {
    this.failed.add(folder);
    const entry = this.folders.get(folder);
    if (!entry) return;
    for (const id of entry.windows) {
      const state = this.windows.get(id);
      if (!state || state.paused) continue;
      state.folders.delete(folder);
    }
    try {
      entry.watch.close();
    } catch {
      // Already closed.
    }
    this.folders.delete(folder);
    for (const id of entry.windows) {
      const state = this.windows.get(id);
      if (!state || state.paused) continue;
      this.arrange(id, state);
      // Whatever happened as the watch failed is looked at now.
      this.queue(
        id,
        state,
        [...state.targets.values()].filter((t) => t.folder === folder),
        null,
        false
      );
    }
  }

  private onFolderEvent(folder: string, name: string | null): void {
    if (name === '.git') return;
    const entry = this.folders.get(folder);
    if (!entry) return;
    for (const id of entry.windows) {
      const state = this.windows.get(id);
      if (!state || state.paused) continue;
      const hit: Target[] = [];
      for (const target of state.targets.values()) {
        if (target.polled || target.folder !== folder) continue;
        if (target.kind === 'file') {
          if (name === null || name === target.name) hit.push(target);
        } else if (name === null || !name.startsWith('.')) {
          hit.push(target);
        }
      }
      if (hit.length > 0) this.queue(id, state, hit, name, false);
    }
  }

  private poll(windowId: number): void {
    const state = this.windows.get(windowId);
    if (!state || state.paused) return;
    const polled = [...state.targets.values()].filter((target) => target.polled);
    if (polled.length > 0) this.queue(windowId, state, polled, null, true);
  }

  /**
   * Add targets to the window's pending look. `now`: look at once (a poll, a show, a focus);
   * otherwise wait for the events to settle.
   */
  private queue(
    windowId: number,
    state: WindowState,
    targets: Target[],
    name: string | null,
    now: boolean
  ): void {
    const at = Date.now();
    if (state.pending.size === 0) state.firstPendingAt = at;
    for (const target of targets) {
      let names = state.pending.get(target);
      if (!names) {
        names = new Set();
        state.pending.set(target, names);
      }
      if (target.kind === 'folder' && name !== null) names.add(name);
      else if (target.kind === 'folder' && !now) names.add(null);
    }
    if (state.debounce) clearTimeout(state.debounce);
    const waited = at - state.firstPendingAt;
    const delay = now ? 0 : Math.max(0, Math.min(WATCH_DEBOUNCE_MS, WATCH_MAX_WAIT_MS - waited));
    state.debounce = setTimeout(() => {
      state.debounce = null;
      void this.flush(windowId, state);
    }, delay);
  }

  private async flush(windowId: number, state: WindowState): Promise<void> {
    if (state.paused || this.windows.get(windowId) !== state) return;
    const generation = state.generation;
    const batch = [...state.pending];
    state.pending.clear();
    await Promise.all(
      batch.map(async ([target, names]) => {
        const changed = await this.check(target, names);
        if (state.generation !== generation || !state.targets.has(target.key)) return;
        if (changed === 'missing') this.recheckMissing(windowId, state, target);
        else if (changed) this.emit(windowId, state, target.path);
      })
    );
  }

  /** True when the target changed; 'missing' when it is gone and was not before. */
  private async check(target: Target, names: Set<string | null>): Promise<boolean | 'missing'> {
    const signature = await this.look(target.realPath);
    const before = target.signature;
    if (signature === null) {
      if (before === null) return false;
      return 'missing';
    }
    let changed = !sameSignature(before, signature);
    target.signature = signature;
    if (target.kind === 'folder') {
      for (const name of names) {
        if (name === null) {
          changed = true;
          continue;
        }
        const childSignature = await this.look(path.join(target.realPath, name));
        const childBefore = target.children.get(name);
        if (childBefore === undefined || !sameSignature(childBefore, childSignature)) {
          changed = true;
        }
        if (target.children.size >= MAX_CHILD_SIGNATURES && !target.children.has(name)) {
          target.children.clear();
        }
        target.children.set(name, childSignature);
      }
    }
    return changed;
  }

  private recheckMissing(windowId: number, state: WindowState, target: Target): void {
    if (target.missingTimers.length > 0) return;
    const generation = state.generation;
    const [first, last] = WATCH_MISSING_RECHECKS_MS;
    let settled = false;
    const look = async (final: boolean) => {
      if (settled || state.paused || state.generation !== generation) return;
      const signature = await this.look(target.realPath);
      if (settled || state.paused || state.generation !== generation) return;
      if (!state.targets.has(target.key)) return;
      if (signature === null && !final) return;
      settled = true;
      for (const timer of target.missingTimers) clearTimeout(timer);
      target.missingTimers = [];
      if (signature === null) {
        target.signature = null;
        this.emit(windowId, state, target.path);
        return;
      }
      const changed = !sameSignature(target.signature, signature);
      target.signature = signature;
      if (changed) this.emit(windowId, state, target.path);
    };
    target.missingTimers = [
      setTimeout(() => void look(false), first),
      setTimeout(() => void look(true), last),
    ];
  }

  private emit(windowId: number, state: WindowState, p: string): void {
    if (state.paused) return;
    state.outbox.add(p);
    if (state.sendTimer) return;
    const wait = Math.max(0, state.lastSentAt + WATCH_SEND_INTERVAL_MS - Date.now());
    state.sendTimer = setTimeout(() => {
      state.sendTimer = null;
      if (state.paused || this.windows.get(windowId) !== state || state.outbox.size === 0) return;
      const paths = [...state.outbox];
      state.outbox.clear();
      state.lastSentAt = Date.now();
      this.deps.send(windowId, paths);
    }, wait);
  }
}

export interface AdmitWatchDeps {
  /** The request's text as an absolute path (main: `path.resolve(expandBiorouterPath(…))`). */
  resolve(requested: string): string;
  /** `isPanelReadable` for this window. */
  readable(resolvedPath: string): Promise<boolean>;
  lstat(
    p: string
  ): Promise<{ isSymbolicLink(): boolean; isDirectory(): boolean; isFile(): boolean }>;
  /** The real path, as the allowlist compares it (`canonicalizeForContainmentAsync`). */
  canonicalize(p: string): Promise<string>;
}

/** The most characters a watched path may have. */
const MAX_WATCH_PATH_LENGTH = 4096;

/**
 * One requested watch, admitted or refused (in silence: context.md 5). Admitted: a path this
 * window's panel may read, of the kind it claims, and not a symbolic link. A path that is not
 * there yet is admitted, so its return is seen; any other failure to look is a refusal.
 */
export async function admitPanelWatch(
  request: unknown,
  deps: AdmitWatchDeps
): Promise<PanelWatchTarget | null> {
  const entry = (request ?? {}) as { path?: unknown; kind?: unknown };
  const requested = entry.path;
  if (
    typeof requested !== 'string' ||
    requested.trim() === '' ||
    requested.length > MAX_WATCH_PATH_LENGTH
  ) {
    return null;
  }
  if (entry.kind !== 'file' && entry.kind !== 'folder') return null;
  const kind = entry.kind;
  let resolved: string;
  try {
    resolved = deps.resolve(requested);
    if (!(await deps.readable(resolved))) return null;
  } catch {
    return null;
  }
  try {
    const stats = await deps.lstat(resolved);
    if (stats.isSymbolicLink()) return null;
    if (kind === 'folder' ? !stats.isDirectory() : !stats.isFile()) return null;
  } catch (error) {
    if ((error as { code?: string } | null)?.code !== 'ENOENT') return null;
  }
  try {
    return { path: requested, kind, realPath: await deps.canonicalize(resolved) };
  } catch {
    return null;
  }
}

/** The watcher main uses: real `fs.watch`, real `lstat`, the default polled folders. */
export function createPanelWatcher(
  send: (windowId: number, paths: string[]) => void
): PanelWatcher {
  const temp = [os.tmpdir(), '/tmp', '/private/tmp', '/var/tmp', '/private/var/tmp'];
  try {
    temp.push(fsSync.realpathSync(os.tmpdir()));
  } catch {
    // The temporary folder as given is enough.
  }
  return new PanelWatcher({
    watchFolder: (folder, onEvent, onError) => {
      const watcher = fsSync.watch(folder, { persistent: false }, (_event, name) =>
        onEvent(typeof name === 'string' ? name : name ? String(name) : null)
      );
      watcher.on('error', onError);
      return watcher;
    },
    lstat: (p) => fsSync.promises.lstat(p),
    pollOnly: defaultPollOnly({ home: os.homedir(), temp, platform: process.platform }),
    send,
  });
}
