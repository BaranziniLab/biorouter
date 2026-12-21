import { EventEmitter } from 'node:events';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, it, expect } from 'vitest';
import {
  createIpcActivity,
  instrumentIpcMain,
  traceInvokeHandler,
  IPC_ACTIVITY_CAPACITY,
  IPC_IN_FLIGHT_TRACKED,
  IPC_STALL_LIST_LIMIT,
  type IpcMainLike,
} from './ipcActivity';

/** A clock the test moves by hand, so "the handler ran for 400 ms" is exact. */
function fakeClock(start = 10_000) {
  let now = start;
  return { now: () => now, advance: (ms: number) => (now += ms) };
}

/**
 * The shape of Electron's `ipcMain` this module relies on: an EventEmitter whose
 * `handle` stores one handler per channel, and a dispatcher that calls it the way
 * Electron does (`handler(event, ...args)`, awaited).
 */
class FakeIpcMain extends EventEmitter implements IpcMainLike {
  handlers = new Map<string, (...args: unknown[]) => unknown>();
  handle(channel: string, listener: (...args: unknown[]) => unknown): void {
    if (this.handlers.has(channel)) throw new Error(`second handler for '${channel}'`);
    if (typeof listener !== 'function') throw new Error('Expected handler to be a function');
    this.handlers.set(channel, listener);
  }
  /** As Electron's: registers through `this.handle`, and removes itself on first use. */
  handleOnce(channel: string, listener: (...args: unknown[]) => unknown): void {
    this.handle(channel, (...args: unknown[]) => {
      this.handlers.delete(channel);
      return listener(...args);
    });
  }
  invoke(channel: string, ...args: unknown[]): Promise<unknown> {
    const handler = this.handlers.get(channel);
    if (!handler) return Promise.reject(new Error(`no handler for '${channel}'`));
    return (async () => handler({ sender: 'renderer' }, ...args))();
  }
}

describe('createIpcActivity', () => {
  it('reports a call whose synchronous part overlapped the stall, with how long it held the thread', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const windowStart = clock.now();

    const call = activity.begin('settings:read', 'invoke');
    clock.advance(410);
    activity.syncDone(call);
    activity.settle(call);

    const snap = activity.snapshot(windowStart, clock.now());
    expect(snap.ran).toEqual([{ channel: 'settings:read', syncMs: 410 }]);
    expect(snap.inFlight).toBe(0);
    expect(snap.recent).toEqual(['settings:read']);
  });

  it('leaves out calls that finished before the stall window began', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const early = activity.begin('early', 'message');
    activity.syncDone(early);
    activity.settle(early);
    clock.advance(1_000);

    const snap = activity.snapshot(clock.now(), clock.now() + 500);
    expect(snap.ran).toEqual([]);
    // Still named as recent, so a line with nothing in the window says what came before.
    expect(snap.recent).toEqual(['early']);
  });

  it('lists the longest calls first and caps the list', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const start = clock.now();
    for (let i = 0; i < IPC_STALL_LIST_LIMIT + 3; i++) {
      const c = activity.begin(`ch${i}`, 'invoke');
      clock.advance(i * 10);
      activity.syncDone(c);
      activity.settle(c);
    }
    const snap = activity.snapshot(start, clock.now());
    expect(snap.ran).toHaveLength(IPC_STALL_LIST_LIMIT);
    expect(snap.ran[0]).toEqual({ channel: `ch${IPC_STALL_LIST_LIMIT + 2}`, syncMs: 70 });
    expect(snap.ran.map((r) => r.syncMs)).toEqual(
      [...snap.ran.map((r) => r.syncMs)].sort((a, b) => b - a)
    );
  });

  it('counts handlers still in flight and names them, most recent first', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const a = activity.begin('dep:check', 'invoke');
    activity.syncDone(a);
    const b = activity.begin('check-for-updates', 'invoke');
    activity.syncDone(b);
    const c = activity.begin('dep:check', 'invoke');
    activity.syncDone(c);

    let snap = activity.snapshot(clock.now(), clock.now());
    expect(snap.inFlight).toBe(3);
    expect(snap.inFlightChannels).toEqual(['dep:check', 'check-for-updates']);

    activity.settle(b);
    activity.settle(b); // settling twice changes nothing
    snap = activity.snapshot(clock.now(), clock.now());
    expect(snap.inFlight).toBe(2);
    expect(snap.inFlightChannels).toEqual(['dep:check']);
  });

  it('keeps the ring bounded, oldest out first', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now, capacity: 4 });
    for (let i = 0; i < 10; i++) {
      const c = activity.begin(`ch${i}`, 'message');
      activity.syncDone(c);
      activity.settle(c);
      clock.advance(1);
    }
    expect(activity.snapshot(0, clock.now()).recent).toEqual(['ch9', 'ch8', 'ch7', 'ch6']);
    expect(IPC_ACTIVITY_CAPACITY).toBeGreaterThanOrEqual(16);
  });

  it('never loses the longest call to a burst of later ones, until the watchdog marks a tick', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now, capacity: 4 });
    const start = clock.now();
    const slow = activity.begin('create-chat-window', 'message');
    clock.advance(600);
    activity.syncDone(slow);
    activity.settle(slow);
    // The messages that queued behind the stall flood the ring.
    for (let i = 0; i < 20; i++) {
      const c = activity.begin('tab-drag:move', 'message');
      activity.syncDone(c);
      activity.settle(c);
    }
    const snap = activity.snapshot(start, clock.now());
    expect(snap.ran[0]).toEqual({ channel: 'create-chat-window', syncMs: 600 });

    activity.mark();
    clock.advance(2_000);
    expect(activity.snapshot(clock.now() - 500, clock.now()).ran).toEqual([]);
  });

  it('bounds the in-flight set but keeps the count right', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const calls: Array<ReturnType<typeof activity.begin>> = [];
    for (let i = 0; i < IPC_IN_FLIGHT_TRACKED + 10; i++) {
      const c = activity.begin('never-settles', 'invoke');
      activity.syncDone(c);
      calls.push(c);
    }
    expect(activity.snapshot(0, clock.now()).inFlight).toBe(IPC_IN_FLIGHT_TRACKED + 10);
    for (const c of calls) activity.settle(c);
    expect(activity.snapshot(0, clock.now()).inFlight).toBe(0);
  });
});

describe('traceInvokeHandler', () => {
  it('returns what the handler returns and records the call', async () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const traced = traceInvokeHandler(
      'get-current-version',
      (_event: unknown) => '1.2.3',
      activity
    );
    expect(traced({})).toBe('1.2.3');
    const snap = activity.snapshot(0, clock.now());
    expect(snap.recent).toEqual(['get-current-version']);
    expect(snap.inFlight).toBe(0);
  });

  it('returns the very same promise, and the call stays in flight until it settles', async () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    let resolve!: (v: string) => void;
    const promise = new Promise<string>((r) => (resolve = r));
    const traced = traceInvokeHandler('dep:check', (_event: unknown) => promise, activity);
    expect(traced({})).toBe(promise);
    expect(activity.snapshot(0, clock.now()).inFlight).toBe(1);
    resolve('ok');
    await promise;
    await Promise.resolve();
    expect(activity.snapshot(0, clock.now()).inFlight).toBe(0);
  });

  it('rethrows the same error, synchronously, and the call is over', () => {
    const activity = createIpcActivity();
    const boom = new Error('refused');
    const traced = traceInvokeHandler(
      'open-external',
      (_event: unknown) => {
        throw boom;
      },
      activity
    );
    expect(() => traced({})).toThrow(boom);
    expect(activity.snapshot(0, Date.now()).inFlight).toBe(0);
  });

  it('passes a rejection through unchanged and settles the call', async () => {
    const activity = createIpcActivity();
    const boom = new Error('denied');
    const traced = traceInvokeHandler(
      'install-update',
      async (_event: unknown) => Promise.reject(boom),
      activity
    );
    await expect(traced({}) as Promise<unknown>).rejects.toBe(boom);
    await Promise.resolve();
    expect(activity.snapshot(0, Date.now()).inFlight).toBe(0);
  });

  it('keeps `this` and every argument', () => {
    const seen: unknown[] = [];
    const traced = traceInvokeHandler(
      'ch',
      function (this: unknown, ...args: unknown[]) {
        seen.push(this, ...args);
        return null;
      },
      createIpcActivity()
    );
    const self = { tag: 'self' };
    traced.call(self, 'event', 1, 'two');
    expect(seen).toEqual([self, 'event', 1, 'two']);
  });
});

describe('instrumentIpcMain', () => {
  it('records handle() handlers by channel, never their arguments', async () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);

    ipc.handle('read-file', (_event: unknown, filePath: unknown) => {
      clock.advance(320);
      return `contents of ${String(filePath)}`;
    });
    await expect(ipc.invoke('read-file', '/Users/someone/secret-notes.md')).resolves.toBe(
      'contents of /Users/someone/secret-notes.md'
    );

    const snap = activity.snapshot(0, clock.now());
    expect(snap.ran).toEqual([{ channel: 'read-file', syncMs: 320 }]);
    expect(JSON.stringify(snap)).not.toContain('secret-notes');
  });

  it('records a handleOnce() handler once, through handle(), as Electron registers it', async () => {
    const activity = createIpcActivity();
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);
    ipc.handleOnce('one-shot', () => 1);
    await expect(ipc.invoke('one-shot')).resolves.toBe(1);
    const snap = activity.snapshot(0, Date.now());
    expect(snap.recent).toEqual(['one-shot']);
    expect(snap.ran).toHaveLength(1);
  });

  it('ends the call when a thenable throws from then(), and hands the thenable back', () => {
    const activity = createIpcActivity();
    const odd = {
      then() {
        throw new Error('broken then');
      },
    };
    const traced = traceInvokeHandler('odd', (_event: unknown) => odd, activity);
    expect(traced({})).toBe(odd);
    expect(activity.snapshot(0, Date.now()).inFlight).toBe(0);
  });

  it('leaves the original errors from handle() in place', () => {
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, createIpcActivity());
    ipc.handle('dup', () => 1);
    expect(() => ipc.handle('dup', () => 2)).toThrow("second handler for 'dup'");
    // A non-function is handed through untouched, so the original check still fires.
    expect(() => ipc.handle('bad', 'not a function' as unknown as () => unknown)).toThrow(
      'Expected handler to be a function'
    );
  });

  it('times on() dispatches, keeps the answer emit() gives, and lets listeners be removed by reference', () => {
    const clock = fakeClock();
    const activity = createIpcActivity({ now: clock.now });
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);

    const received: unknown[] = [];
    const listener = (_event: unknown, payload: unknown) => {
      received.push(payload);
      clock.advance(275);
    };
    ipc.on('create-chat-window', listener);
    expect(ipc.emit('create-chat-window', {}, 'payload')).toBe(true);
    expect(received).toEqual(['payload']);
    expect(activity.snapshot(0, clock.now()).ran).toEqual([
      { channel: 'create-chat-window', syncMs: 275 },
    ]);

    ipc.removeListener('create-chat-window', listener);
    expect(ipc.listenerCount('create-chat-window')).toBe(0);
    expect(ipc.emit('create-chat-window', {}, 'again')).toBe(false);
    expect(received).toEqual(['payload']);
  });

  it('ignores channels nobody listens to and the bookkeeping events of the emitter', () => {
    const activity = createIpcActivity();
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);
    ipc.on('newListener', () => {});
    ipc.on('real-channel', () => {});
    ipc.emit('made-up-channel-from-a-page', {});
    expect(activity.snapshot(0, Date.now()).recent).toEqual([]);
    ipc.emit('real-channel', {});
    expect(activity.snapshot(0, Date.now()).recent).toEqual(['real-channel']);
  });

  it('rethrows the error a listener throws and still closes the call', () => {
    const activity = createIpcActivity();
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);
    const boom = new Error('listener failed');
    ipc.on('notify', () => {
      throw boom;
    });
    expect(() => ipc.emit('notify', {})).toThrow(boom);
    expect(activity.snapshot(0, Date.now()).inFlight).toBe(0);
  });

  it('is idempotent: a second install does not record a call twice', async () => {
    const activity = createIpcActivity();
    const ipc = new FakeIpcMain();
    instrumentIpcMain(ipc, activity);
    instrumentIpcMain(ipc, activity);
    ipc.handle('ch', () => 1);
    await ipc.invoke('ch');
    ipc.on('msg', () => {});
    ipc.emit('msg', {});
    // Two calls, one record each.
    const snap = activity.snapshot(0, Date.now());
    expect(snap.recent).toEqual(['msg', 'ch']);
    expect(snap.ran).toHaveLength(2);
  });
});

describe('main.ts installs the record before any handler exists', () => {
  const main = readFileSync(join(__dirname, '..', 'main.ts'), 'utf8');
  const install = main.indexOf("import './utils/ipcActivityInstall';");

  it('imports the install module second, right after the user data folder is chosen', () => {
    const imports = [...main.matchAll(/^import [^;]*;/gm)].map((m) => m[0]);
    expect(imports[0]).toBe(
      "import { applicationUserDataDirectory, isTestProfile } from './applicationDataProfile';"
    );
    expect(imports[1]).toBe("import './utils/ipcActivityInstall';");
  });

  it('comes before the module that registers handlers at import time, and before any in main.ts', () => {
    expect(install).toBeGreaterThan(-1);
    expect(install).toBeLessThan(main.indexOf("import './utils/workflowHash';"));
    expect(install).toBeLessThan(main.indexOf('ipcMain.handle('));
    expect(install).toBeLessThan(main.indexOf('ipcMain.on('));
  });
});
