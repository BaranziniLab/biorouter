import { BrowserWindow, session, type Session, type WebContents } from 'electron';
import log from 'electron-log';
import { errorKind } from './logText';
import { randomUUID } from 'node:crypto';
import { ARTIFACT_BROWSER_CSP } from './artifactSecurity';

/**
 * Copies of the panel's HTML files, figures, reports and sheets for the agent (context.md 4.7).
 *
 * The page the person sees for these is a sandboxed frame inside the app's own window, so input
 * is never sent there: a wrong coordinate would press Biorouter's own buttons. The agent works in
 * a copy instead: the renderer builds the same document its frame draws and hands it over, and
 * main shows it in an off-screen window that is never shown, has no preload and no node, sits in
 * a memory partition of its own and makes no sound.
 *
 * The document is served from memory by a scheme of that partition alone
 * (`panel-copy://copy/<id>`), with the frame's own policy plus `sandbox allow-scripts` as
 * response headers, so its origin is opaque. Not a `data:` address: Chromium refuses one above
 * about 1 MiB (measured on Electron 39.8.10: 2 MiB is `ERR_INVALID_URL`, while the scheme loaded
 * 16 MiB in about 0.15 s and a click worked). Every other request but `data:` and `blob:` is
 * refused; navigation, windows, downloads and permissions are denied. The bytes stay in memory.
 *
 * At most two per window, least recently used first; dropped when the tab closes, hides or changes
 * revision (the renderer says so), when the chat leaves the window, and after 60 s unused.
 */

export type PanelCopyDoc = { revision: string; html: string; width: number; height: number };

export const PANEL_COPY_MAX_BYTES = 16 * 1024 * 1024;
export const PANEL_COPIES_PER_WINDOW = 2;
export const PANEL_COPY_IDLE_MS = 60_000;
export const PANEL_COPY_SCHEME = 'panel-copy';
export const STALE_COPY = 'That tab changed. Take a new snapshot.';
export const COPY_NOTE = 'in a copy; the person’s view did not change';
/** The policy the copy is served under: the frame's own, and a sandbox with scripts only. */
export const PANEL_COPY_CSP = `${ARTIFACT_BROWSER_CSP}; sandbox allow-scripts`;

const PARTITION = 'biorouter-panel-copies';

export type BenchWindow = {
  readonly webContents: WebContents;
  isDestroyed(): boolean;
  destroy(): void;
};

export type PanelCopy = {
  owner: number;
  sessionId: string;
  tab: string;
  revision: string;
  width: number;
  height: number;
  window: BenchWindow;
  usedAt: number;
};

export type PanelBenchDeps = {
  /** An off-screen window of the bench partition, loaded with `url`. */
  open(url: string, width: number, height: number): Promise<BenchWindow>;
  /** Serve this document for `id` until `forget`. */
  serve(id: string, html: string): void;
  forget(id: string): void;
  now(): number;
};

type Kept = PanelCopy & { id: string; timer: ReturnType<typeof setTimeout> | null };

/** A copy whose window is still loading: one per tab, the newest request wins. */
type Loading = {
  owner: number;
  sessionId: string;
  tab: string;
  revision: string;
  done: Promise<boolean>;
};

function ownerId(window: Pick<BrowserWindow, 'webContents'>): number {
  return window.webContents.id;
}

/** Clamp a copy's size to what a page view would have. */
function side(value: number, fallback: number): number {
  return Number.isFinite(value) && value >= 1 ? Math.min(4_000, Math.round(value)) : fallback;
}

export class PanelBench {
  private readonly copies = new Map<string, Kept>();
  /** Copies still loading. A load that is no longer the one here when it ends keeps nothing. */
  private readonly loading = new Map<string, Loading>();
  /** Keys whose copy was dropped, so a call on it can say the tab changed. */
  private readonly dropped = new Set<string>();

  constructor(private readonly deps: PanelBenchDeps) {}

  private key(owner: number, sessionId: string, tab: string): string {
    return `${owner}:${sessionId}:${tab}`;
  }

  private markDropped(key: string): void {
    this.dropped.add(key);
    if (this.dropped.size > 256) this.dropped.delete(this.dropped.values().next().value!);
  }

  private end(key: string, kept: Kept): void {
    if (this.copies.get(key) === kept) this.copies.delete(key);
    if (kept.timer) clearTimeout(kept.timer);
    this.deps.forget(kept.id);
    if (!kept.window.isDestroyed()) kept.window.destroy();
    this.markDropped(key);
  }

  private touch(key: string, kept: Kept): void {
    kept.usedAt = this.deps.now();
    if (kept.timer) clearTimeout(kept.timer);
    kept.timer = setTimeout(() => this.end(key, kept), PANEL_COPY_IDLE_MS);
  }

  /** Leave at most `room` copies of a window besides `except`: the least recently used go first. */
  private makeRoom(owner: number, except: string, room: number): void {
    const mine = [...this.copies.entries()]
      .filter(([key, kept]) => kept.owner === owner && key !== except)
      .sort((a, b) => a[1].usedAt - b[1].usedAt);
    while (mine.length > room) {
      const [oldKey, oldest] = mine.shift()!;
      this.end(oldKey, oldest);
    }
  }

  /**
   * Make or replace the copy of `tab`. False when the document is too large or does not load, or
   * when a newer revision or a drop came for the tab while it loaded. A copy of the same revision,
   * kept or loading, is used as it is.
   */
  async put(
    owner: Pick<BrowserWindow, 'webContents'>,
    sessionId: string,
    tab: string,
    doc: PanelCopyDoc
  ): Promise<boolean> {
    if (
      !doc ||
      typeof doc.html !== 'string' ||
      typeof doc.revision !== 'string' ||
      !doc.revision ||
      doc.revision.length > 256 ||
      Buffer.byteLength(doc.html, 'utf8') > PANEL_COPY_MAX_BYTES
    ) {
      return false;
    }
    const id = ownerId(owner);
    const key = this.key(id, sessionId, tab);
    // Two calls for one revision at once: one window, one answer.
    const pending = this.loading.get(key);
    if (pending && pending.revision === doc.revision) return pending.done;
    const existing = this.copies.get(key);
    if (existing && existing.revision === doc.revision && !existing.window.isDestroyed()) {
      this.touch(key, existing);
      return true;
    }
    if (existing) this.end(key, existing);
    // At most two per window, counting this one; checked again when it has loaded.
    this.makeRoom(id, key, PANEL_COPIES_PER_WINDOW - 1);
    // A load of another revision still running is superseded: it keeps nothing when it ends.
    const entry = { owner: id, sessionId, tab, revision: doc.revision } as Loading;
    this.loading.set(key, entry);
    entry.done = this.load(key, entry, doc);
    return entry.done;
  }

  private async load(key: string, entry: Loading, doc: PanelCopyDoc): Promise<boolean> {
    const copyId = randomUUID();
    const width = side(doc.width, 540);
    const height = side(doc.height, 800);
    this.deps.serve(copyId, doc.html);
    let window: BenchWindow;
    try {
      window = await this.deps.open(`${PANEL_COPY_SCHEME}://copy/${copyId}`, width, height);
    } catch (error) {
      this.deps.forget(copyId);
      if (this.loading.get(key) === entry) this.loading.delete(key);
      log.warn('[PanelBench] a copy did not load:', errorKind(error));
      return false;
    }
    if (this.loading.get(key) !== entry) {
      // A newer revision or a drop came while this one loaded: never kept, never left behind.
      this.deps.forget(copyId);
      if (!window.isDestroyed()) window.destroy();
      return false;
    }
    this.loading.delete(key);
    // Other tabs of this window may have been copied while this one loaded.
    this.makeRoom(entry.owner, key, PANEL_COPIES_PER_WINDOW - 1);
    const stale = this.copies.get(key);
    if (stale) this.end(key, stale);
    const kept: Kept = {
      id: copyId,
      owner: entry.owner,
      sessionId: entry.sessionId,
      tab: entry.tab,
      revision: entry.revision,
      width,
      height,
      window,
      usedAt: this.deps.now(),
      timer: null,
    };
    this.copies.set(key, kept);
    this.dropped.delete(key);
    this.touch(key, kept);
    return true;
  }

  /** The live copy of `tab`, marked used; null when there is none. */
  get(owner: Pick<BrowserWindow, 'webContents'>, sessionId: string, tab: string): PanelCopy | null {
    const key = this.key(ownerId(owner), sessionId, tab);
    const kept = this.copies.get(key);
    if (!kept) return null;
    if (kept.window.isDestroyed() || kept.window.webContents.isDestroyed()) {
      this.end(key, kept);
      return null;
    }
    this.touch(key, kept);
    return kept;
  }

  /** Whether `tab` had a copy that is gone now: a call on it says the tab changed. */
  wasDropped(owner: Pick<BrowserWindow, 'webContents'>, sessionId: string, tab: string): boolean {
    return this.dropped.has(this.key(ownerId(owner), sessionId, tab));
  }

  /** Drop copies of a window: one tab, one chat, or all of them. */
  drop(
    owner: Pick<BrowserWindow, 'webContents'>,
    which: { sessionId?: string; tab?: string } = {}
  ): void {
    const id = ownerId(owner);
    const matches = (place: { owner: number; sessionId: string; tab: string }) =>
      place.owner === id &&
      (which.sessionId === undefined || place.sessionId === which.sessionId) &&
      (which.tab === undefined || place.tab === which.tab);
    for (const [key, kept] of [...this.copies.entries()]) {
      if (matches(kept)) this.end(key, kept);
    }
    // A copy still loading is given up: it keeps nothing when it ends.
    for (const [key, entry] of [...this.loading.entries()]) {
      if (!matches(entry)) continue;
      this.loading.delete(key);
      this.markDropped(key);
    }
  }

  /** How many copies a window holds (tests). */
  count(owner: Pick<BrowserWindow, 'webContents'>): number {
    const id = ownerId(owner);
    return [...this.copies.values()].filter((kept) => kept.owner === id).length;
  }
}

// --- Electron -----------------------------------------------------------------------------------

const documents = new Map<string, string>();
let benchSession: Session | null = null;

/** The bench partition: in memory, its own scheme, nothing else reachable, nothing granted. */
function copySession(): Session {
  if (benchSession) return benchSession;
  const ses = session.fromPartition(PARTITION, { cache: false });
  ses.protocol.handle(PANEL_COPY_SCHEME, (request) => {
    let id = '';
    try {
      const url = new URL(request.url);
      id = url.hostname === 'copy' ? url.pathname.replace(/^\//, '') : '';
    } catch {
      id = '';
    }
    const html = documents.get(id);
    if (html === undefined) return new Response('', { status: 404 });
    return new Response(html, {
      headers: {
        'content-type': 'text/html; charset=utf-8',
        'content-security-policy': PANEL_COPY_CSP,
        'cache-control': 'no-store',
      },
    });
  });
  ses.webRequest.onBeforeRequest((details, callback) => {
    const allowed = /^(data|blob|panel-copy):/i.test(details.url);
    callback({ cancel: !allowed });
  });
  ses.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  ses.setPermissionCheckHandler(() => false);
  ses.on('will-download', (event) => event.preventDefault());
  benchSession = ses;
  return ses;
}

async function openBenchWindow(url: string, width: number, height: number): Promise<BenchWindow> {
  const window = new BrowserWindow({
    show: false,
    width,
    height,
    focusable: false,
    skipTaskbar: true,
    paintWhenInitiallyHidden: true,
    webPreferences: {
      offscreen: true,
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      webviewTag: false,
      session: copySession(),
    },
  });
  const contents = window.webContents;
  contents.setAudioMuted(true);
  contents.setWindowOpenHandler(() => ({ action: 'deny' }));
  contents.on('will-navigate', (event) => event.preventDefault());
  contents.on('will-redirect', (event) => event.preventDefault());
  try {
    await contents.loadURL(url);
  } catch (error) {
    if (!window.isDestroyed()) window.destroy();
    throw error;
  }
  return window;
}

let shared: PanelBench | null = null;

/** The app's one bench. */
export function panelBench(): PanelBench {
  if (!shared) {
    shared = new PanelBench({
      open: openBenchWindow,
      serve: (id, html) => documents.set(id, html),
      forget: (id) => documents.delete(id),
      now: () => Date.now(),
    });
  }
  return shared;
}
