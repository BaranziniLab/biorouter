import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  MAX_LISTED_FOLDERS_PER_WINDOW,
  MAX_WATCHED_FOLDERS_PER_APP,
  MAX_WATCHED_FOLDERS_PER_WINDOW,
  PanelWatcher,
  WATCH_POLL_MS,
  WATCH_SEND_INTERVAL_MS,
  admitPanelWatch,
  createPanelWatcher,
  defaultPollOnly,
  type PanelWatchTarget,
  type PanelWatcherDeps,
} from './panelWatcher';

// ── A filesystem in memory, its watches and its clock under the test's control ───────────

type Entry = { size: number; mtimeMs: number; ino: number; type: 'file' | 'folder' };

class FakeFolders {
  readonly entries = new Map<string, Entry>();
  readonly watches = new Map<
    string,
    { onEvent: (name: string | null) => void; onError: (error: unknown) => void }
  >();
  readonly refuse = new Set<string>();
  readonly sent: { windowId: number; paths: string[]; at: number }[] = [];
  lstatCalls = 0;
  private ino = 1;

  deps(pollOnly: (folder: string) => boolean = () => false): PanelWatcherDeps {
    return {
      watchFolder: (folder, onEvent, onError) => {
        if (this.refuse.has(folder)) {
          throw Object.assign(new Error('too many open files'), { code: 'EMFILE' });
        }
        this.watches.set(folder, { onEvent, onError });
        return { close: () => this.watches.delete(folder) };
      },
      lstat: async (p) => {
        this.lstatCalls += 1;
        const entry = this.entries.get(p);
        if (!entry) throw Object.assign(new Error('ENOENT'), { code: 'ENOENT' });
        return {
          ...entry,
          isDirectory: () => entry.type === 'folder',
          isFile: () => entry.type === 'file',
          isSymbolicLink: () => false,
        };
      },
      pollOnly,
      send: (windowId, paths) => this.sent.push({ windowId, paths, at: Date.now() }),
    };
  }

  folder(p: string): void {
    this.entries.set(p, { size: 0, mtimeMs: Date.now(), ino: this.ino++, type: 'folder' });
  }

  /** Write in place: same inode, new size and time, one event in the parent. */
  write(p: string, quiet = false): void {
    const before = this.entries.get(p);
    this.entries.set(p, {
      size: (before?.size ?? 0) + 1,
      mtimeMs: Date.now(),
      ino: before?.ino ?? this.ino++,
      type: 'file',
    });
    this.touchFolder(path.dirname(p));
    if (!quiet) this.fire(path.dirname(p), path.basename(p));
  }

  /** A save that writes a temporary file and renames it over: a new inode under the old name. */
  atomicSave(p: string): void {
    const temporary = `${path.dirname(p)}/.${path.basename(p)}.tmp`;
    this.fire(path.dirname(p), path.basename(temporary));
    this.entries.set(p, {
      size: (this.entries.get(p)?.size ?? 0) + 1,
      mtimeMs: Date.now(),
      ino: this.ino++,
      type: 'file',
    });
    this.fire(path.dirname(p), path.basename(temporary));
    this.fire(path.dirname(p), path.basename(p));
  }

  remove(p: string): void {
    this.entries.delete(p);
    this.touchFolder(path.dirname(p));
    this.fire(path.dirname(p), path.basename(p));
  }

  fire(folder: string, name: string | null): void {
    this.watches.get(folder)?.onEvent(name);
  }

  private touchFolder(folder: string): void {
    const entry = this.entries.get(folder);
    if (entry) entry.mtimeMs = Date.now() + Math.random();
  }
}

function file(p: string): PanelWatchTarget {
  return { path: p, kind: 'file', realPath: p };
}

function folderTarget(p: string): PanelWatchTarget {
  return { path: p, kind: 'folder', realPath: p };
}

describe('the panel watcher (in memory)', () => {
  let disk: FakeFolders;

  beforeEach(() => {
    vi.useFakeTimers();
    disk = new FakeFolders();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  async function settle(ms = 1000): Promise<void> {
    await vi.advanceTimersByTimeAsync(ms);
  }

  it('sends a file that changed in place, once, after the events settle', async () => {
    disk.folder('/w');
    disk.write('/w/a.csv', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/a.csv')]);
    await settle(50);

    disk.write('/w/a.csv');
    await settle(100);
    expect(disk.sent).toEqual([]);
    await settle(500);
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/a.csv']]);
  });

  it('gives at most 3 messages for 200 writes in one second', async () => {
    disk.folder('/w');
    disk.write('/w/log.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/log.txt')]);
    await settle(50);

    for (let index = 0; index < 200; index += 1) {
      disk.write('/w/log.txt');
      await vi.advanceTimersByTimeAsync(5);
    }
    await settle(2000);
    expect(disk.sent.length).toBeGreaterThanOrEqual(1);
    expect(disk.sent.length).toBeLessThanOrEqual(3);
    for (let index = 1; index < disk.sent.length; index += 1) {
      expect(disk.sent[index].at - disk.sent[index - 1].at).toBeGreaterThanOrEqual(
        WATCH_SEND_INTERVAL_MS
      );
    }
  });

  it('sends an atomic save once, and still sees the next one', async () => {
    disk.folder('/w');
    disk.write('/w/fig.svg', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/fig.svg')]);
    await settle(50);

    disk.atomicSave('/w/fig.svg');
    await settle();
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/fig.svg']]);
    disk.atomicSave('/w/fig.svg');
    await settle();
    expect(disk.sent).toHaveLength(2);
  });

  it('never sends the gap of a save that deletes first', async () => {
    disk.folder('/w');
    disk.write('/w/out.png', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/out.png')]);
    await settle(50);

    disk.remove('/w/out.png');
    await settle(130); // past the debounce, the path is missing at the first look
    disk.write('/w/out.png'); // back before the second look at 150 ms
    await settle(1000);
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/out.png']]);
  });

  it('sends a path that went away, and again when it comes back', async () => {
    disk.folder('/w');
    disk.write('/w/gone.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/gone.txt')]);
    await settle(50);

    disk.remove('/w/gone.txt');
    await settle(300);
    expect(disk.sent).toEqual([]);
    await settle(400);
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/gone.txt']]);

    disk.write('/w/gone.txt');
    await settle();
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/gone.txt'], ['/w/gone.txt']]);
  });

  it('sends nothing for an event that changed nothing it watches', async () => {
    disk.folder('/w');
    disk.write('/w/a.txt', true);
    disk.write('/w/b.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/a.txt')]);
    await settle(50);

    disk.write('/w/b.txt'); // a sibling
    disk.fire('/w', 'a.txt'); // an event with no change behind it
    await settle();
    expect(disk.sent).toEqual([]);
  });

  it('sends a listed folder when an entry is added, not for dot names or .git', async () => {
    disk.folder('/w');
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [folderTarget('/w')]);
    await settle(50);

    disk.write('/w/.DS_Store');
    disk.fire('/w', '.git');
    await settle();
    expect(disk.sent).toEqual([]);

    disk.write('/w/new.csv');
    await settle();
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w']]);
  });

  it('polls a folder inside .git rather than watching it', async () => {
    disk.folder('/w/.git');
    disk.write('/w/.git/HEAD', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/.git/HEAD')]);
    expect(watcher.describe(1)).toEqual([{ path: '/w/.git/HEAD', kind: 'file', polled: true }]);
    expect(disk.watches.size).toBe(0);
  });

  it('watches a file through its parent, shared by every target in that folder', async () => {
    disk.folder('/w');
    for (const name of ['a', 'b', 'c']) disk.write(`/w/${name}.txt`, true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/a.txt'), file('/w/b.txt'), folderTarget('/w')]);
    watcher.setWanted(2, [file('/w/c.txt')]);
    expect([...disk.watches.keys()]).toEqual(['/w']);
    expect(watcher.watchedFolderCount()).toBe(1);
    watcher.forget(1);
    expect([...disk.watches.keys()]).toEqual(['/w']);
    watcher.forget(2);
    expect(disk.watches.size).toBe(0);
  });

  it('watches 64 folders a window and polls the rest', async () => {
    const wanted: PanelWatchTarget[] = [];
    for (let index = 0; index < MAX_WATCHED_FOLDERS_PER_WINDOW + 6; index += 1) {
      disk.folder(`/f${index}`);
      disk.write(`/f${index}/x.txt`, true);
      wanted.push(file(`/f${index}/x.txt`));
    }
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, wanted);
    const described = watcher.describe(1);
    expect(described.filter((t) => !t.polled)).toHaveLength(MAX_WATCHED_FOLDERS_PER_WINDOW);
    expect(described.slice(MAX_WATCHED_FOLDERS_PER_WINDOW).every((t) => t.polled)).toBe(true);
    expect(disk.watches.size).toBe(MAX_WATCHED_FOLDERS_PER_WINDOW);

    // A polled one is still seen, within one poll.
    disk.write(`/f${MAX_WATCHED_FOLDERS_PER_WINDOW + 2}/x.txt`, true);
    await settle(WATCH_POLL_MS + 100);
    expect(disk.sent.flatMap((s) => s.paths)).toEqual([
      `/f${MAX_WATCHED_FOLDERS_PER_WINDOW + 2}/x.txt`,
    ]);
    watcher.forget(1);
  });

  it('watches 256 folders in the app and polls the rest', () => {
    const watcher = new PanelWatcher(disk.deps());
    const windows = 5;
    for (let windowId = 1; windowId <= windows; windowId += 1) {
      const wanted: PanelWatchTarget[] = [];
      for (let index = 0; index < MAX_WATCHED_FOLDERS_PER_WINDOW; index += 1) {
        const folder = `/w${windowId}/f${index}`;
        disk.folder(folder);
        wanted.push(file(`${folder}/x.txt`));
      }
      watcher.setWanted(windowId, wanted);
    }
    expect(disk.watches.size).toBe(MAX_WATCHED_FOLDERS_PER_APP);
    const polled = Array.from({ length: windows }, (_, i) => watcher.describe(i + 1))
      .flat()
      .filter((t) => t.polled);
    expect(polled).toHaveLength(
      windows * MAX_WATCHED_FOLDERS_PER_WINDOW - MAX_WATCHED_FOLDERS_PER_APP
    );
    for (let windowId = 1; windowId <= windows; windowId += 1) watcher.forget(windowId);
    expect(disk.watches.size).toBe(0);
  });

  it('watches 32 listed folders a window and polls the rest', () => {
    const wanted: PanelWatchTarget[] = [];
    for (let index = 0; index < MAX_LISTED_FOLDERS_PER_WINDOW + 3; index += 1) {
      disk.folder(`/tree/d${index}`);
      wanted.push(folderTarget(`/tree/d${index}`));
    }
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, wanted);
    expect(watcher.describe(1).filter((t) => !t.polled)).toHaveLength(
      MAX_LISTED_FOLDERS_PER_WINDOW
    );
    watcher.forget(1);
  });

  it('polls a noisy folder, and one whose watch failed or broke later', async () => {
    disk.folder('/poll');
    disk.folder('/full');
    disk.folder('/later');
    disk.write('/poll/a.txt', true);
    disk.write('/full/b.txt', true);
    disk.write('/later/c.txt', true);
    disk.refuse.add('/full');
    const watcher = new PanelWatcher(disk.deps((folder) => folder === '/poll'));
    watcher.setWanted(1, [file('/poll/a.txt'), file('/full/b.txt'), file('/later/c.txt')]);
    expect(watcher.describe(1).map((t) => t.polled)).toEqual([true, true, false]);

    disk.watches.get('/later')?.onError(new Error('watch broke'));
    expect(watcher.describe(1).map((t) => t.polled)).toEqual([true, true, true]);
    expect(disk.watches.size).toBe(0);
    disk.write('/later/c.txt', true);
    await settle(WATCH_POLL_MS + 100);
    expect(disk.sent.flatMap((s) => s.paths)).toEqual(['/later/c.txt']);
    watcher.forget(1);
  });

  it('a hidden window has no watch, no timer and no message; it looks once when shown', async () => {
    disk.folder('/w');
    disk.folder('/poll');
    disk.write('/w/a.txt', true);
    disk.write('/poll/b.txt', true);
    const watcher = new PanelWatcher(disk.deps((folder) => folder === '/poll'));
    watcher.setWanted(1, [file('/w/a.txt'), file('/poll/b.txt')]);
    await settle(50);

    watcher.pause(1);
    expect(disk.watches.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
    disk.write('/w/a.txt', true);
    disk.write('/poll/b.txt', true);
    await settle(WATCH_POLL_MS * 3);
    expect(disk.sent).toEqual([]);
    const looksWhileHidden = disk.lstatCalls;
    await settle(WATCH_POLL_MS * 3);
    expect(disk.lstatCalls).toBe(looksWhileHidden);

    watcher.resume(1);
    await settle(400);
    expect(disk.sent).toHaveLength(1);
    expect(disk.sent[0].paths.sort()).toEqual(['/poll/b.txt', '/w/a.txt']);
    expect(disk.watches.size).toBe(1);
    watcher.forget(1);
  });

  it('a set made while hidden waits for the window to show', async () => {
    disk.folder('/w');
    disk.write('/w/a.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.pause(1);
    watcher.setWanted(1, [file('/w/a.txt')]);
    expect(disk.watches.size).toBe(0);
    await settle(50);
    watcher.resume(1);
    expect(disk.watches.size).toBe(1);
    watcher.forget(1);
  });

  it('a focus looks once and sends only what changed', async () => {
    disk.folder('/w');
    disk.write('/w/a.txt', true);
    disk.write('/w/b.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/a.txt'), file('/w/b.txt')]);
    await settle(50);
    disk.write('/w/b.txt', true); // missed by the watch
    watcher.refresh(1);
    await settle(400);
    expect(disk.sent.map((s) => s.paths)).toEqual([['/w/b.txt']]);
    watcher.forget(1);
  });

  it('replacing the set is idempotent; an empty set or forget stops everything', async () => {
    disk.folder('/w');
    disk.write('/w/a.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/w/a.txt')]);
    await settle(50);
    const looks = disk.lstatCalls;
    watcher.setWanted(1, [file('/w/a.txt')]);
    await settle(50);
    expect(disk.lstatCalls).toBe(looks);

    watcher.setWanted(1, []);
    expect(disk.watches.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);

    watcher.setWanted(1, [file('/w/a.txt')]);
    await settle(50);
    disk.write('/w/a.txt');
    watcher.forget(1);
    await settle();
    expect(disk.sent).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('keeps each window’s messages to itself', async () => {
    disk.folder('/a');
    disk.folder('/b');
    disk.write('/a/x.txt', true);
    disk.write('/b/y.txt', true);
    const watcher = new PanelWatcher(disk.deps());
    watcher.setWanted(1, [file('/a/x.txt')]);
    watcher.setWanted(2, [file('/b/y.txt')]);
    await settle(50);
    disk.write('/b/y.txt');
    await settle();
    expect(disk.sent).toEqual([expect.objectContaining({ windowId: 2, paths: ['/b/y.txt'] })]);
    watcher.forget(1);
    watcher.forget(2);
  });
});

describe('the folders that are polled', () => {
  it.each([
    ['/Users/ada', true],
    ['/Users/ada/', true],
    ['/Users/ada/projects', false],
    ['/', true],
    ['/tmp', true],
    ['/private/tmp', true],
    ['/tmp/run-1', false],
    ['/Volumes/Backup', true],
    ['/Volumes/Backup/data', true],
  ])('%s on macOS: %s', (folder, polled) => {
    const pollOnly = defaultPollOnly({
      home: '/Users/ada',
      temp: ['/tmp', '/private/tmp'],
      platform: 'darwin',
    });
    expect(pollOnly(folder)).toBe(polled);
  });

  it.each([
    ['C:\\Users\\ada', true],
    ['C:\\Users\\ada\\data', false],
    ['C:\\', true],
    ['\\\\lab\\share\\data', true],
    ['C:\\Users\\ada\\AppData\\Local\\Temp', true],
  ])('%s on Windows: %s', (folder, polled) => {
    const pollOnly = defaultPollOnly({
      home: 'C:\\Users\\ada',
      temp: ['C:\\Users\\ada\\AppData\\Local\\Temp'],
      platform: 'win32',
    });
    expect(pollOnly(folder)).toBe(polled);
  });
});

// ── Admission and the real filesystem ─────────────────────────────────────────────────

const folders: string[] = [];

afterEach(async () => {
  await Promise.all(folders.splice(0).map((f) => fs.rm(f, { recursive: true, force: true })));
});

async function tempFolder(): Promise<string> {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), 'biorouter-panel-watch-'));
  folders.push(folder);
  return fsSync.realpathSync(folder);
}

function admitDeps(readable: (p: string) => boolean = () => true) {
  return {
    resolve: (requested: string) => path.resolve(requested),
    readable: async (p: string) => readable(p),
    lstat: (p: string) => fs.lstat(p),
    canonicalize: async (p: string) => {
      try {
        return fsSync.realpathSync(p);
      } catch {
        return path.join(fsSync.realpathSync(path.dirname(p)), path.basename(p));
      }
    },
  };
}

describe('admitting a watch', () => {
  it('admits a readable file or folder of the kind it claims, keeping the text it was sent', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'a.txt'), 'x');
    expect(
      await admitPanelWatch({ path: path.join(root, 'a.txt'), kind: 'file' }, admitDeps())
    ).toEqual({ path: path.join(root, 'a.txt'), kind: 'file', realPath: path.join(root, 'a.txt') });
    expect(await admitPanelWatch({ path: root, kind: 'folder' }, admitDeps())).toEqual({
      path: root,
      kind: 'folder',
      realPath: root,
    });
  });

  it('admits a path that is not there yet, to see it arrive', async () => {
    const root = await tempFolder();
    expect(
      await admitPanelWatch({ path: path.join(root, 'later.csv'), kind: 'file' }, admitDeps())
    ).toEqual({
      path: path.join(root, 'later.csv'),
      kind: 'file',
      realPath: path.join(root, 'later.csv'),
    });
  });

  it('refuses a symbolic link, the wrong kind, an unreadable path and a malformed request', async () => {
    const root = await tempFolder();
    await fs.writeFile(path.join(root, 'a.txt'), 'x');
    await fs.symlink(path.join(root, 'a.txt'), path.join(root, 'link.txt'));
    await fs.symlink(root, path.join(root, 'link-folder'));
    const deps = admitDeps((p) => !p.endsWith('private.txt'));
    await fs.writeFile(path.join(root, 'private.txt'), 'x');

    for (const request of [
      { path: path.join(root, 'link.txt'), kind: 'file' },
      { path: path.join(root, 'link-folder'), kind: 'folder' },
      { path: path.join(root, 'a.txt'), kind: 'folder' },
      { path: root, kind: 'file' },
      { path: path.join(root, 'private.txt'), kind: 'file' },
      { path: path.join(root, 'a.txt'), kind: 'tree' },
      { path: '', kind: 'file' },
      { path: 'x'.repeat(5000), kind: 'file' },
      { kind: 'file' },
      null,
      'a.txt',
    ]) {
      expect(await admitPanelWatch(request, deps), JSON.stringify(request)).toBeNull();
    }
  });
});

describe('the panel watcher on a real folder', () => {
  async function waitFor(check: () => boolean, ms = 4000): Promise<void> {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (check()) return;
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
  }
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

  function realWatcher() {
    const sent: { windowId: number; paths: string[]; at: number }[] = [];
    const watcher = createPanelWatcher((windowId, paths) =>
      sent.push({ windowId, paths, at: Date.now() })
    );
    return { watcher, sent };
  }

  it('sees an in-place write, an atomic replace twice, and a delete then write', async () => {
    const root = await tempFolder();
    const target = path.join(root, 'data.csv');
    await fs.writeFile(target, 'a');
    const { watcher, sent } = realWatcher();
    watcher.setWanted(1, [file(target)]);
    await pause(300);
    try {
      await fs.writeFile(target, 'ab');
      await waitFor(() => sent.length >= 1);
      expect(sent.map((s) => s.paths)).toEqual([[target]]);

      for (const text of ['abc', 'abcd']) {
        const count = sent.length;
        const temporary = path.join(root, `.data.csv.${text.length}.tmp`);
        await fs.writeFile(temporary, text);
        await fs.rename(temporary, target);
        await waitFor(() => sent.length > count);
        expect(sent[sent.length - 1]?.paths).toEqual([target]);
      }

      const count = sent.length;
      await fs.rm(target);
      await fs.writeFile(target, 'rewritten');
      await waitFor(() => sent.length > count);
      await pause(700);
      // One message for the whole save: the gap was never sent on its own.
      expect(sent.length).toBe(count + 1);
      expect(fsSync.existsSync(target)).toBe(true);
    } finally {
      watcher.forget(1);
    }
  });

  it('sees a file added to a listed folder', async () => {
    const root = await tempFolder();
    const { watcher, sent } = realWatcher();
    watcher.setWanted(1, [folderTarget(root)]);
    await pause(300);
    try {
      await fs.writeFile(path.join(root, 'new.txt'), 'x');
      await waitFor(() => sent.length >= 1);
      expect(sent[0].paths).toEqual([root]);
    } finally {
      watcher.forget(1);
    }
  });

  it('gives at most 3 messages for 200 writes in a second', async () => {
    const root = await tempFolder();
    const target = path.join(root, 'log.txt');
    await fs.writeFile(target, '');
    const { watcher, sent } = realWatcher();
    watcher.setWanted(1, [file(target)]);
    await pause(300);
    try {
      const end = Date.now() + 1000;
      let index = 0;
      while (index < 200 && Date.now() < end) {
        await fs.appendFile(target, `${index}\n`);
        index += 1;
        await pause(4);
      }
      await pause(1500);
      expect(sent.length).toBeGreaterThanOrEqual(1);
      expect(sent.length).toBeLessThanOrEqual(3);
    } finally {
      watcher.forget(1);
    }
  });

  it('sends nothing to a hidden window', async () => {
    const root = await tempFolder();
    const target = path.join(root, 'quiet.txt');
    await fs.writeFile(target, 'a');
    const { watcher, sent } = realWatcher();
    watcher.setWanted(1, [file(target)]);
    await pause(300);
    try {
      watcher.pause(1);
      await fs.writeFile(target, 'changed while hidden');
      await pause(1200);
      expect(sent).toEqual([]);
      watcher.resume(1);
      await waitFor(() => sent.length >= 1, 2000);
      expect(sent.map((s) => s.paths)).toEqual([[target]]);
    } finally {
      watcher.forget(1);
    }
  });
});
