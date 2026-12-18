import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('electron', () => ({ BrowserWindow: class {}, session: { fromPartition: vi.fn() } }));

import {
  PANEL_COPY_CSP,
  PANEL_COPY_IDLE_MS,
  PANEL_COPY_MAX_BYTES,
  PanelBench,
  type BenchWindow,
  type PanelBenchDeps,
} from './panelBench';

/**
 * The agent's copies of figures, reports, sheets and HTML files (context.md 4.7): two per window,
 * dropped after a minute unused, on a new revision and when asked; never larger than 16 MiB.
 */

function bench() {
  const opened: Array<{ url: string; width: number; height: number; window: BenchWindow }> = [];
  const served = new Map<string, string>();
  const deps: PanelBenchDeps = {
    open: vi.fn(async (url: string, width: number, height: number) => {
      let destroyed = false;
      const window: BenchWindow = {
        webContents: { isDestroyed: () => destroyed } as never,
        isDestroyed: () => destroyed,
        destroy: () => {
          destroyed = true;
        },
      };
      opened.push({ url, width, height, window });
      return window;
    }),
    serve: (id, html) => served.set(id, html),
    forget: (id) => served.delete(id),
    now: () => Date.now(),
  };
  return { bench: new PanelBench(deps), deps, opened, served };
}

const owner = (id: number) => ({ webContents: { id } }) as never;
const doc = (revision: string, extra: { html?: string; width?: number; height?: number } = {}) => ({
  revision,
  html: extra.html ?? `<p>${revision}</p>`,
  width: extra.width ?? 540,
  height: extra.height ?? 800,
});

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

describe('PanelBench', () => {
  it('serves the document from memory at its own address, at the panel’s size', async () => {
    const { bench: b, opened, served } = bench();
    expect(await b.put(owner(1), 'chat-a', 'p-2', doc('r1', { width: 610.4, height: 0 }))).toBe(
      true
    );
    expect(opened[0].url).toMatch(/^panel-copy:\/\/copy\/[0-9a-f-]{36}$/);
    expect(opened[0]).toMatchObject({ width: 610, height: 800 });
    expect([...served.values()]).toEqual(['<p>r1</p>']);
    expect(b.get(owner(1), 'chat-a', 'p-2')).toMatchObject({ revision: 'r1', tab: 'p-2' });
    // Another window, another chat: nothing.
    expect(b.get(owner(2), 'chat-a', 'p-2')).toBeNull();
    expect(b.get(owner(1), 'chat-b', 'p-2')).toBeNull();
  });

  it('keeps a copy of the same revision, and replaces one of a new revision', async () => {
    const { bench: b, opened, served } = bench();
    await b.put(owner(1), 'chat-a', 'p-2', doc('r1'));
    await b.put(owner(1), 'chat-a', 'p-2', doc('r1'));
    expect(opened).toHaveLength(1);
    await b.put(owner(1), 'chat-a', 'p-2', doc('r2'));
    expect(opened).toHaveLength(2);
    expect(opened[0].window.isDestroyed()).toBe(true);
    expect([...served.values()]).toEqual(['<p>r2</p>']);
    expect(b.get(owner(1), 'chat-a', 'p-2')?.revision).toBe('r2');
  });

  it('holds two per window, the least recently used going first', async () => {
    const { bench: b } = bench();
    await b.put(owner(1), 'chat-a', 'p-1', doc('a'));
    vi.advanceTimersByTime(10);
    await b.put(owner(1), 'chat-a', 'p-2', doc('b'));
    vi.advanceTimersByTime(10);
    b.get(owner(1), 'chat-a', 'p-1');
    vi.advanceTimersByTime(10);
    await b.put(owner(1), 'chat-a', 'p-3', doc('c'));
    expect(b.count(owner(1))).toBe(2);
    expect(b.get(owner(1), 'chat-a', 'p-2')).toBeNull();
    expect(b.wasDropped(owner(1), 'chat-a', 'p-2')).toBe(true);
    expect(b.get(owner(1), 'chat-a', 'p-1')).not.toBeNull();
    // Another window keeps its own two.
    await b.put(owner(2), 'chat-b', 'p-1', doc('d'));
    expect(b.count(owner(1))).toBe(2);
  });

  it('drops a copy after a minute unused, and a use starts the minute again', async () => {
    const { bench: b, opened } = bench();
    await b.put(owner(1), 'chat-a', 'p-2', doc('r1'));
    vi.advanceTimersByTime(PANEL_COPY_IDLE_MS - 1_000);
    expect(b.get(owner(1), 'chat-a', 'p-2')).not.toBeNull();
    vi.advanceTimersByTime(PANEL_COPY_IDLE_MS - 1_000);
    expect(b.count(owner(1))).toBe(1);
    vi.advanceTimersByTime(2_000);
    expect(b.count(owner(1))).toBe(0);
    expect(opened[0].window.isDestroyed()).toBe(true);
  });

  it('refuses a document over 16 MiB, or with no revision', async () => {
    const { bench: b, opened } = bench();
    const big = 'x'.repeat(PANEL_COPY_MAX_BYTES + 1);
    expect(await b.put(owner(1), 'chat-a', 'p-2', doc('r1', { html: big }))).toBe(false);
    expect(await b.put(owner(1), 'chat-a', 'p-2', doc(''))).toBe(false);
    expect(opened).toHaveLength(0);
  });

  it('drops one tab, one chat, or a whole window', async () => {
    const { bench: b } = bench();
    await b.put(owner(1), 'chat-a', 'p-1', doc('a'));
    await b.put(owner(1), 'chat-b', 'p-1', doc('b'));
    b.drop(owner(1), { sessionId: 'chat-a', tab: 'p-1' });
    expect(b.get(owner(1), 'chat-a', 'p-1')).toBeNull();
    expect(b.get(owner(1), 'chat-b', 'p-1')).not.toBeNull();
    b.drop(owner(1));
    expect(b.count(owner(1))).toBe(0);
  });

  it('gives up a copy whose window went away by itself', async () => {
    const { bench: b, opened } = bench();
    await b.put(owner(1), 'chat-a', 'p-2', doc('r1'));
    opened[0].window.destroy();
    expect(b.get(owner(1), 'chat-a', 'p-2')).toBeNull();
    expect(b.wasDropped(owner(1), 'chat-a', 'p-2')).toBe(true);
  });

  it('opens one window for two calls with the same revision at once', async () => {
    const { bench: b, opened, served } = bench();
    const [first, second] = await Promise.all([
      b.put(owner(1), 'chat-a', 'p-2', doc('r1')),
      b.put(owner(1), 'chat-a', 'p-2', doc('r1')),
    ]);
    expect([first, second]).toEqual([true, true]);
    expect(opened).toHaveLength(1);
    expect(served.size).toBe(1);
    expect(b.count(owner(1))).toBe(1);
  });

  it('keeps only the newer revision when two arrive while the first loads', async () => {
    const { bench: b, opened, served } = bench();
    const [first, second] = await Promise.all([
      b.put(owner(1), 'chat-a', 'p-2', doc('r1')),
      b.put(owner(1), 'chat-a', 'p-2', doc('r2')),
    ]);
    expect([first, second]).toEqual([false, true]);
    expect(opened).toHaveLength(2);
    // The first window is not left behind untracked, and its document is gone from memory.
    expect(opened[0].window.isDestroyed()).toBe(true);
    expect(opened[1].window.isDestroyed()).toBe(false);
    expect([...served.values()]).toEqual(['<p>r2</p>']);
    expect(b.count(owner(1))).toBe(1);
    expect(b.get(owner(1), 'chat-a', 'p-2')?.revision).toBe('r2');
  });

  it('holds two per window when several tabs are copied at once', async () => {
    const { bench: b, opened, served } = bench();
    await b.put(owner(1), 'chat-a', 'p-1', doc('a'));
    vi.advanceTimersByTime(10);
    await Promise.all([
      b.put(owner(1), 'chat-a', 'p-2', doc('b')),
      b.put(owner(1), 'chat-a', 'p-3', doc('c')),
    ]);
    expect(b.count(owner(1))).toBe(2);
    expect(opened.filter((o) => !o.window.isDestroyed())).toHaveLength(2);
    expect(served.size).toBe(2);
    expect(b.get(owner(1), 'chat-a', 'p-1')).toBeNull();
  });

  it('keeps nothing of a copy that was dropped while it loaded', async () => {
    const { bench: b, opened, served } = bench();
    const loading = b.put(owner(1), 'chat-a', 'p-2', doc('r1'));
    b.drop(owner(1), { sessionId: 'chat-a' });
    expect(await loading).toBe(false);
    expect(opened[0].window.isDestroyed()).toBe(true);
    expect(served.size).toBe(0);
    expect(b.count(owner(1))).toBe(0);
    expect(b.wasDropped(owner(1), 'chat-a', 'p-2')).toBe(true);
  });

  it('says false, and keeps nothing, when the copy does not load', async () => {
    const { bench: b, deps, served } = bench();
    vi.mocked(deps.open).mockRejectedValueOnce(new Error('ERR_ABORTED'));
    expect(await b.put(owner(1), 'chat-a', 'p-2', doc('r1'))).toBe(false);
    expect(served.size).toBe(0);
    expect(b.count(owner(1))).toBe(0);
  });
});

describe('the copy’s window', () => {
  const source = readFileSync(join(__dirname, 'panelBench.ts'), 'utf8');

  it('runs scripts in an opaque origin under the frame’s own policy', () => {
    expect(PANEL_COPY_CSP).toMatch(/; sandbox allow-scripts$/);
    expect(PANEL_COPY_CSP).not.toContain('allow-same-origin');
    expect(PANEL_COPY_CSP).toContain("connect-src 'none'");
  });

  it('is never shown, has no preload or node, and is silent', () => {
    expect(source).toContain('show: false');
    expect(source).toContain('offscreen: true');
    expect(source).toContain('sandbox: true');
    expect(source).toContain('nodeIntegration: false');
    expect(source).not.toMatch(/preload:/);
    expect(source).toContain('setAudioMuted(true)');
  });

  it('reaches nothing but its own document and grants nothing', () => {
    expect(source).toMatch(/\^\(data\|blob\|panel-copy\):/);
    expect(source).toContain("setWindowOpenHandler(() => ({ action: 'deny' }))");
    expect(source).toContain("on('will-navigate', (event) => event.preventDefault())");
    expect(source).toContain("on('will-download', (event) => event.preventDefault())");
    expect(source).toContain(
      'setPermissionRequestHandler((_contents, _permission, callback) => callback(false))'
    );
    expect(source).toContain('setPermissionCheckHandler(() => false)');
    // An in-memory partition: no `persist:` prefix.
    expect(source).toMatch(/const PARTITION = 'biorouter-panel-copies'/);
  });
});
