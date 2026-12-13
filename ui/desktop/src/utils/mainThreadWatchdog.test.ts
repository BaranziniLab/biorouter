import { describe, it, expect, vi, afterEach } from 'vitest';
// CI installs npm dependencies without the Electron binary, so evaluating the real
// `electron` module throws "Electron failed to install correctly" at IMPORT time —
// the suite never loads and every test in it is silently skipped rather than
// failing. Anything reaching `electron` (here via `./logger`) must be mocked, and
// a local run cannot catch it: this machine has the binary.
vi.mock('electron', () => ({
  app: { getVersion: () => '0.0.0-test', getPath: () => '/tmp', isPackaged: false },
  ipcMain: { handle: () => {} },
  BrowserWindow: { getAllWindows: () => [] },
}));
const logged = vi.hoisted(() => ({ info: [] as string[], warn: [] as string[] }));
vi.mock('./logger', () => ({
  default: {
    info: (line: string) => logged.info.push(line),
    warn: (line: string) => logged.warn.push(line),
    error: () => {},
  },
}));

import { EventEmitter } from 'node:events';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  classifyTick,
  describeStallContext,
  startMainThreadWatchdog,
  stopMainThreadWatchdog,
  STALL_THRESHOLD_MS,
  FREEZE_THRESHOLD_MS,
  TICK_MS,
  type StallReport,
} from './mainThreadWatchdog';
import { createIpcActivity, instrumentIpcMain, type IpcMainLike } from './ipcActivity';

afterEach(() => {
  stopMainThreadWatchdog();
  vi.useRealTimers();
  logged.info.length = 0;
  logged.warn.length = 0;
});

describe('classifyTick', () => {
  it('ignores a tick that arrived on time', () => {
    expect(classifyTick(0, 1_000)).toBeNull();
    expect(classifyTick(STALL_THRESHOLD_MS - 1, 1_000)).toBeNull();
  });

  it('calls a quarter-second stall jank', () => {
    const r = classifyTick(STALL_THRESHOLD_MS, 4_000);
    expect(r?.severity).toBe('jank');
    expect(r?.stalledMs).toBe(STALL_THRESHOLD_MS);
  });

  it('calls a whole second a freeze — that is where the wait cursor appears', () => {
    expect(classifyTick(FREEZE_THRESHOLD_MS, 4_000)?.severity).toBe('freeze');
    // The shape of #88: a 3.4s `biorouter doctor` on the main thread.
    expect(classifyTick(3_450, 4_000)?.severity).toBe('freeze');
  });

  it('reports when it happened, so a stall can be tied to a startup task', () => {
    expect(classifyTick(2_000, 4_012)?.sinceStartupMs).toBe(4_012);
  });
});

/**
 * The wall clock must be driven SEPARATELY from the timer queue here.
 *
 * Vitest's default fake timers also fake `Date`, advancing both in lockstep — so
 * an interval always appears to fire exactly on schedule and `lateBy` is always
 * zero. That is the opposite of what is being tested. Faking only the timer
 * functions, and moving `Date.now` by hand, is what reproduces a blocked loop:
 * the clock jumps while the queue does not drain.
 */
function withDecoupledClock(run: (clock: { advance: (ms: number) => void }) => void) {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
  let now = 1_000_000;
  const spy = vi.spyOn(Date, 'now').mockImplementation(() => now);
  try {
    run({ advance: (ms) => (now += ms) });
  } finally {
    spy.mockRestore();
  }
}

describe('startMainThreadWatchdog', () => {
  it('reports a block that a synchronous call would have caused', () => {
    withDecoupledClock((clock) => {
      const seen: number[] = [];
      startMainThreadWatchdog((r) => seen.push(r.stalledMs));

      // A tick that arrives when it should: nothing to report.
      clock.advance(TICK_MS);
      vi.advanceTimersByTime(TICK_MS);
      expect(seen).toEqual([]);

      // Now the loop is blocked for 3 s — the shape of #88. The timer cannot run
      // during the block, so it lands 3 s late and that lateness IS the stall.
      clock.advance(TICK_MS + 3_000);
      vi.advanceTimersByTime(TICK_MS);
      expect(seen.length).toBe(1);
      expect(seen[0]).toBeGreaterThanOrEqual(FREEZE_THRESHOLD_MS);
    });
  });

  it('is idempotent — a second start does not double-report', () => {
    withDecoupledClock((clock) => {
      const seen: number[] = [];
      startMainThreadWatchdog((r) => seen.push(r.stalledMs));
      startMainThreadWatchdog((r) => seen.push(r.stalledMs));

      clock.advance(TICK_MS + 3_000);
      vi.advanceTimersByTime(TICK_MS);
      expect(seen.length).toBe(1);
    });
  });

  it('stops cleanly', () => {
    withDecoupledClock((clock) => {
      const seen: number[] = [];
      startMainThreadWatchdog((r) => seen.push(r.stalledMs));
      stopMainThreadWatchdog();

      clock.advance(10_000);
      vi.advanceTimersByTime(TICK_MS * 4);
      expect(seen).toEqual([]);
    });
  });
});

/** Electron's `ipcMain`, as far as the IPC record touches it: handle() plus an emitter. */
class FakeIpcMain extends EventEmitter implements IpcMainLike {
  handlers = new Map<string, (...args: unknown[]) => unknown>();
  handle(channel: string, listener: (...args: unknown[]) => unknown): void {
    this.handlers.set(channel, listener);
  }
  invoke(channel: string, ...args: unknown[]): unknown {
    return this.handlers.get(channel)?.({ sender: 'renderer' }, ...args);
  }
}

describe('a stall line says what ran', () => {
  it('names the handler that held the main thread and carries a load figure', () => {
    withDecoupledClock((clock) => {
      const activity = createIpcActivity();
      const ipc = new FakeIpcMain();
      instrumentIpcMain(ipc, activity);
      // A handler that does what #88 did: blocks for 600 ms. The clock moves while
      // the timer queue does not, exactly as a synchronous call behaves.
      ipc.handle('perf:busy-loop', () => {
        clock.advance(600);
        return 'done';
      });
      ipc.on('logInfo', () => {});

      const reports: StallReport[] = [];
      startMainThreadWatchdog((r) => reports.push(r), {
        activity,
        loadavg: () => [5.125, 4.333, 3.9],
        platform: 'darwin',
      });

      clock.advance(TICK_MS);
      vi.advanceTimersByTime(TICK_MS);
      expect(reports).toEqual([]);

      clock.advance(100);
      ipc.emit('logInfo', {}, 'a message the renderer logged');
      expect(ipc.invoke('perf:busy-loop', '/a/path/that/must/not/be/logged')).toBe('done');
      clock.advance(TICK_MS - 100);
      vi.advanceTimersByTime(TICK_MS);

      expect(reports).toHaveLength(1);
      const [report] = reports;
      expect(report.stalledMs).toBe(600);
      expect(report.context?.load).toEqual([5.125, 4.333, 3.9]);
      expect(report.context?.ipc.ran[0]).toEqual({ channel: 'perf:busy-loop', syncMs: 600 });

      expect(logged.info).toHaveLength(1);
      const [line] = logged.info;
      expect(line).toContain('stalled 600ms');
      expect(line).toContain('load 5.13 4.33 3.90');
      expect(line).toContain('ipc during the stall: perf:busy-loop 600ms');
      expect(line).toContain('recent ipc: perf:busy-loop, logInfo');
      expect(line).not.toContain('/a/path');
      expect(line).not.toContain('a message the renderer logged');
    });
  });

  it('lists a handler still in flight when the freeze comes from somewhere else', () => {
    withDecoupledClock((clock) => {
      const activity = createIpcActivity();
      const ipc = new FakeIpcMain();
      instrumentIpcMain(ipc, activity);
      ipc.handle('dep:check', () => new Promise(() => {}));

      startMainThreadWatchdog(undefined, { activity, loadavg: () => [1, 1, 1], platform: 'linux' });
      ipc.invoke('dep:check');
      // A block no handler accounts for: the machine, a GC, an un-instrumented path.
      clock.advance(TICK_MS + 1_500);
      vi.advanceTimersByTime(TICK_MS);

      expect(logged.warn).toHaveLength(1);
      const [line] = logged.warn;
      expect(line).toContain('blocked for 1500ms');
      expect(line).toContain('ipc in flight 1: dep:check');
      expect(line).toContain('At the time: load 1.00 1.00 1.00');
    });
  });

  it('a stall well after a call does not blame that call', () => {
    withDecoupledClock((clock) => {
      const activity = createIpcActivity();
      const ipc = new FakeIpcMain();
      instrumentIpcMain(ipc, activity);
      ipc.handle('get-update-state', () => {
        clock.advance(5);
        return {};
      });
      ipc.invoke('get-update-state');

      const reports: StallReport[] = [];
      startMainThreadWatchdog((r) => reports.push(r), { activity, loadavg: () => [2, 2, 2] });
      for (let i = 0; i < 4; i++) {
        clock.advance(TICK_MS);
        vi.advanceTimersByTime(TICK_MS);
      }
      clock.advance(TICK_MS + 400);
      vi.advanceTimersByTime(TICK_MS);

      expect(reports).toHaveLength(1);
      expect(reports[0].context?.ipc.ran).toEqual([]);
      expect(reports[0].context?.ipc.recent).toEqual(['get-update-state']);
    });
  });

  it('reports no load on Windows, where os.loadavg() is always zeros', () => {
    withDecoupledClock((clock) => {
      const reports: StallReport[] = [];
      startMainThreadWatchdog((r) => reports.push(r), {
        activity: createIpcActivity(),
        loadavg: () => [0, 0, 0],
        platform: 'win32',
      });
      clock.advance(TICK_MS + 300);
      vi.advanceTimersByTime(TICK_MS);
      expect(reports[0].context?.load).toBeNull();
      expect(logged.info[0]).toContain('load n/a');
    });
  });
});

describe('describeStallContext', () => {
  it('reads as one line with every part named', () => {
    expect(
      describeStallContext({
        load: [12.5, 9, 7.25],
        cores: 16,
        ipc: {
          ran: [
            { channel: 'settings:read', syncMs: 410 },
            { channel: 'open-external', syncMs: 3 },
          ],
          inFlight: 2,
          inFlightChannels: ['dep:check', 'check-for-updates'],
          recent: ['settings:read', 'open-external'],
        },
      })
    ).toBe(
      'load 12.50 9.00 7.25 on 16 cores; ' +
        'ipc during the stall: settings:read 410ms, open-external 3ms; ' +
        'ipc in flight 2: dep:check, check-for-updates; ' +
        'recent ipc: settings:read, open-external'
    );
  });

  it('says none rather than leaving a gap', () => {
    expect(
      describeStallContext({
        load: null,
        cores: 8,
        ipc: { ran: [], inFlight: 0, inFlightChannels: [], recent: [] },
      })
    ).toBe('load n/a on 8 cores; ipc during the stall: none; ipc in flight 0');
  });
});

describe('main.ts starts the watchdog before the first window', () => {
  it('starts it in appMain before the first await and before any window is created', () => {
    const main = readFileSync(join(__dirname, '..', 'main.ts'), 'utf8');
    const appMain = main.indexOf('async function appMain() {');
    expect(appMain).toBeGreaterThan(-1);
    const body = main.slice(appMain);
    const start = body.indexOf('startMainThreadWatchdog();');
    expect(start).toBeGreaterThan(-1);
    expect(start).toBeLessThan(body.indexOf('await '));
    expect(start).toBeLessThan(body.indexOf('createNewWindow('));
    // Started once: a second call would be a no-op, but a stray one hides where it really starts.
    expect(main.match(/startMainThreadWatchdog\(\);/g)).toHaveLength(1);
  });
});
