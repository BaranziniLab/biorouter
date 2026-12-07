/**
 * ipcActivity.ts
 *
 * Remembers which IPC channels the main process ran most recently, so a stall
 * the main-thread watchdog sees can say what was running.
 *
 * The watchdog (`mainThreadWatchdog.ts`) could only ever report a duration. The
 * packaged app logged stalls of 250, 427, 533 and 685 ms that nobody could tie
 * to anything, because a stall line with no cause reads the same whether a
 * handler ran `spawnSync` or the machine was at a load of 160. This module is the
 * missing half: every `ipcMain.handle` handler and every `ipcMain.on` dispatch is
 * timed as it runs, and the watchdog asks for the calls that overlap a stall.
 *
 * What is recorded is the CHANNEL NAME and timings, never an argument or a
 * result: arguments carry paths, prompts and chat text. A channel is recorded
 * only when something registered for it, so every name that can reach the log
 * is one written in this codebase.
 *
 * Cost: two `Date.now()` calls and an array write per IPC call, and a bounded
 * ring of `CAPACITY` records. Nothing here changes what a handler receives,
 * returns or throws.
 */

/**
 * How many calls the ring remembers. A drag sends about 60 messages a second, so
 * this is half a second of a drag and far more of anything else.
 */
export const IPC_ACTIVITY_CAPACITY = 32;

/** How many names a stall line lists in each group. */
export const IPC_STALL_LIST_LIMIT = 5;

/**
 * How many unsettled calls are kept by name. Past this the oldest is forgotten and
 * only counted, so a handler whose promise never settles cannot grow memory.
 */
export const IPC_IN_FLIGHT_TRACKED = 256;

export type IpcCallKind = 'invoke' | 'message';

/** One IPC call as the main process ran it. Exported for tests. */
export interface IpcCallRecord {
  channel: string;
  kind: IpcCallKind;
  startedAt: number;
  /**
   * When the handler's synchronous part returned (the part that holds the main
   * thread); null while it runs.
   */
  syncEndedAt: number | null;
  /** When an `invoke` handler's promise settled; a `message` settles when its listeners return. */
  settledAt: number | null;
}

/** What the watchdog logs about IPC for one stall. Names and numbers only. */
export interface IpcStallSnapshot {
  /** Calls whose synchronous part overlapped the stall, longest first. */
  ran: Array<{ channel: string; syncMs: number }>;
  /** Handlers started and not yet settled, at the time of the stall line. */
  inFlight: number;
  /** Their channels, most recently started first, without repeats. */
  inFlightChannels: string[];
  /** The last channels started, most recent first, without repeats. */
  recent: string[];
}

export interface IpcActivity {
  begin(channel: string, kind: IpcCallKind): IpcCallRecord;
  /** The handler's synchronous part returned (or threw). */
  syncDone(call: IpcCallRecord): void;
  /** The call is over: its promise settled, or its listeners returned. */
  settle(call: IpcCallRecord): void;
  /** The calls that overlap `[windowStart, now]`, plus what is in flight. */
  snapshot(windowStart: number, now: number): IpcStallSnapshot;
  /** Forget the longest call seen so far. The watchdog calls this once per tick. */
  mark(): void;
}

export function createIpcActivity(
  options: { capacity?: number; now?: () => number } = {}
): IpcActivity {
  const capacity = Math.max(1, options.capacity ?? IPC_ACTIVITY_CAPACITY);
  const now = options.now ?? (() => Date.now());
  const ring: IpcCallRecord[] = [];
  let next = 0;
  // Kept apart from the ring so a burst of later calls can never evict the record
  // that matters most: the longest synchronous call since the watchdog last ticked.
  let longest: IpcCallRecord | null = null;
  // In-flight calls, in start order. A call leaves when it settles, so this holds
  // only what is outstanding; a handler that never settles stays, which is the
  // point of listing it. Bounded: past IPC_IN_FLIGHT_TRACKED the oldest is only
  // counted (`untracked`), so the count stays right and memory stays flat.
  const inFlight = new Set<IpcCallRecord>();
  let untracked = 0;

  const syncMsOf = (call: IpcCallRecord, at: number) => (call.syncEndedAt ?? at) - call.startedAt;

  return {
    begin(channel, kind) {
      const call: IpcCallRecord = {
        channel,
        kind,
        startedAt: now(),
        syncEndedAt: null,
        settledAt: null,
      };
      if (ring.length < capacity) ring.push(call);
      else ring[next] = call;
      next = (next + 1) % capacity;
      if (inFlight.size >= IPC_IN_FLIGHT_TRACKED) {
        const oldest = inFlight.values().next().value;
        if (oldest) inFlight.delete(oldest);
        untracked += 1;
      }
      inFlight.add(call);
      return call;
    },

    syncDone(call) {
      if (call.syncEndedAt !== null) return;
      call.syncEndedAt = now();
      if (!longest || syncMsOf(call, call.syncEndedAt) > syncMsOf(longest, call.syncEndedAt)) {
        longest = call;
      }
    },

    settle(call) {
      if (call.settledAt !== null) return;
      call.settledAt = now();
      if (!inFlight.delete(call) && untracked > 0) untracked -= 1;
    },

    snapshot(windowStart, at) {
      // Oldest to newest, so "most recent first" is a reverse walk.
      const ordered =
        ring.length < capacity ? ring.slice() : [...ring.slice(next), ...ring.slice(0, next)];

      const overlapping = new Set<IpcCallRecord>();
      for (const call of ordered) {
        if (call.startedAt <= at && (call.syncEndedAt ?? at) >= windowStart) overlapping.add(call);
      }
      if (longest && longest.startedAt <= at && (longest.syncEndedAt ?? at) >= windowStart) {
        overlapping.add(longest);
      }
      const ran = [...overlapping]
        .map((call) => ({
          channel: call.channel,
          syncMs: Math.max(0, Math.round(syncMsOf(call, at))),
        }))
        .sort((a, b) => b.syncMs - a.syncMs)
        .slice(0, IPC_STALL_LIST_LIMIT);

      const distinctNewestFirst = (calls: IpcCallRecord[]) => {
        const names: string[] = [];
        for (let i = calls.length - 1; i >= 0 && names.length < IPC_STALL_LIST_LIMIT; i--) {
          if (!names.includes(calls[i].channel)) names.push(calls[i].channel);
        }
        return names;
      };

      return {
        ran,
        inFlight: inFlight.size + untracked,
        inFlightChannels: distinctNewestFirst([...inFlight]),
        recent: distinctNewestFirst(ordered),
      };
    },

    mark() {
      longest = null;
    },
  };
}

/** The process-wide record `instrumentIpcMain` writes and the watchdog reads. */
export const ipcActivity: IpcActivity = createIpcActivity();

/**
 * The part of Electron's `ipcMain` this module touches. Declared here so a test
 * can hand in a plain `EventEmitter` and so nothing else of `ipcMain` is assumed.
 */
export interface IpcMainLike {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  handle(channel: string, listener: (...args: any[]) => unknown): void;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  handleOnce?(channel: string, listener: (...args: any[]) => unknown): void;
  emit(eventName: string | symbol, ...args: unknown[]): boolean;
  listenerCount(eventName: string | symbol): number;
}

const INSTRUMENTED = Symbol.for('biorouter.ipcActivity.instrumented');

/** `EventEmitter` bookkeeping events that are not IPC channels. */
const NOT_A_CHANNEL = new Set(['newListener', 'removeListener', 'error']);

function isThenable(value: unknown): value is PromiseLike<unknown> {
  return (
    (typeof value === 'object' || typeof value === 'function') &&
    value !== null &&
    typeof (value as { then?: unknown }).then === 'function'
  );
}

/**
 * Wrap one `invoke` handler so its run is recorded. Its result and errors pass
 * through untouched.
 */
export function traceInvokeHandler<F extends (...args: never[]) => unknown>(
  channel: string,
  handler: F,
  activity: IpcActivity = ipcActivity
): F {
  const traced = function (this: unknown, ...args: Parameters<F>) {
    const call = activity.begin(channel, 'invoke');
    let result: unknown;
    try {
      result = handler.apply(this, args);
    } catch (error) {
      activity.syncDone(call);
      activity.settle(call);
      throw error;
    }
    activity.syncDone(call);
    if (isThenable(result)) {
      // Observe the settlement without changing it: the ORIGINAL promise is what
      // Electron awaits, and both arms are handled here so a rejection is never
      // reported twice or left unhandled by this branch.
      result.then(
        () => activity.settle(call),
        () => activity.settle(call)
      );
    } else {
      activity.settle(call);
    }
    return result;
  };
  return traced as unknown as F;
}

/**
 * Record every `ipcMain.handle` / `handleOnce` handler registered from now on,
 * and every `ipcMain.on` dispatch, in `activity`. Idempotent.
 *
 * Call it before any handler is registered: `utils/ipcActivityInstall.ts` does,
 * as the second import of `main.ts` (after the user data folder is chosen),
 * because `utils/workflowHash.ts` registers its handlers at import time.
 *
 * `ipcMain.on` listeners are not wrapped one by one (that would change the
 * function `removeListener` must be given); the dispatch is timed instead, by
 * wrapping `emit`, which Electron calls for every renderer message. Only the
 * synchronous part of a listener can block the main thread, and that is exactly
 * what `emit` returning measures.
 */
export function instrumentIpcMain(ipc: IpcMainLike, activity: IpcActivity = ipcActivity): void {
  const target = ipc as IpcMainLike & { [INSTRUMENTED]?: true };
  if (target[INSTRUMENTED]) return;
  target[INSTRUMENTED] = true;

  const originalHandle = ipc.handle;
  if (typeof originalHandle === 'function') {
    ipc.handle = function (this: IpcMainLike, channel, listener) {
      const traced =
        typeof listener === 'function' ? traceInvokeHandler(channel, listener, activity) : listener;
      return originalHandle.call(this, channel, traced);
    };
  }

  const originalHandleOnce = ipc.handleOnce;
  if (typeof originalHandleOnce === 'function') {
    ipc.handleOnce = function (this: IpcMainLike, channel, listener) {
      const traced =
        typeof listener === 'function' ? traceInvokeHandler(channel, listener, activity) : listener;
      return originalHandleOnce.call(this, channel, traced);
    };
  }

  const originalEmit = ipc.emit;
  if (typeof originalEmit === 'function' && typeof ipc.listenerCount === 'function') {
    ipc.emit = function (this: IpcMainLike, eventName, ...args) {
      if (
        typeof eventName !== 'string' ||
        NOT_A_CHANNEL.has(eventName) ||
        this.listenerCount(eventName) === 0
      ) {
        return originalEmit.call(this, eventName, ...args);
      }
      const call = activity.begin(eventName, 'message');
      try {
        return originalEmit.call(this, eventName, ...args);
      } finally {
        activity.syncDone(call);
        activity.settle(call);
      }
    };
  }
}
