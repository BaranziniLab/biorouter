/**
 * mainThreadWatchdog.ts
 *
 * Notices when the Electron main process stops servicing its event loop.
 *
 * Issue #88 shipped and survived because nothing reported it. A `spawnSync` on
 * the main thread froze the window for seconds at every launch, and the only
 * evidence was a user saying the app felt stuck — no error, no log line, no test
 * failure. The main thread runs window compositing, IPC and input, so a stall
 * here is a frozen UI one-for-one, and it is worth one cheap timer to see.
 *
 * How it works: a timer that should fire every `TICK_MS` records how late it
 * actually was. Lateness beyond the threshold means the loop was blocked, since
 * a timer cannot fire while a synchronous call holds the thread. It cannot
 * measure the stall from inside the stall — during a block the callback does not
 * run at all — so lateness on the NEXT tick is the measurement.
 *
 * A duration alone cannot be traced: four stalls the packaged app logged (250 to
 * 685 ms) said nothing about what ran or how busy the machine was. So each stall
 * line also carries the machine's load average and the IPC channels that ran
 * during the stall or were still in flight (`ipcActivity.ts`, names only, never
 * arguments), and the watchdog starts before the first window, so stalls during
 * startup are seen too.
 */
import os from 'node:os';
import log from './logger';
import { ipcActivity, type IpcActivity, type IpcStallSnapshot } from './ipcActivity';

/** How often the probe runs. Cheap: an empty callback twice a second. */
export const TICK_MS = 500;

/**
 * Report stalls at or above this. A frame is 16 ms and a little jitter under GC
 * or heavy paint is normal; a quarter second is where a person notices, and a
 * whole second is where macOS shows the wait cursor.
 */
export const STALL_THRESHOLD_MS = 250;

/** Above this it is not jank, it is a freeze. */
export const FREEZE_THRESHOLD_MS = 1_000;

export interface StallReport {
  stalledMs: number;
  severity: 'jank' | 'freeze';
  sinceStartupMs: number;
  /**
   * What the machine and the main process were doing; set by the watchdog, not
   * by `classifyTick`.
   */
  context?: StallContext;
}

/** The evidence a stall line carries beside its duration. Names and numbers only. */
export interface StallContext {
  /**
   * `os.loadavg()` (1, 5 and 15 minutes), or null where the OS has none
   * (Windows reports zeros).
   */
  load: number[] | null;
  /** Logical cores, so a load figure can be read against the machine. */
  cores: number;
  ipc: IpcStallSnapshot;
}

/** Pure: the part of a stall line after the duration. Never throws on a partial context. */
export function describeStallContext(context: StallContext): string {
  const parts: string[] = [];
  parts.push(
    context.load
      ? `load ${context.load.map((n) => n.toFixed(2)).join(' ')} on ${context.cores} cores`
      : `load n/a on ${context.cores} cores`
  );
  const { ran, inFlight, inFlightChannels, recent } = context.ipc;
  parts.push(
    ran.length > 0
      ? `ipc during the stall: ${ran.map((r) => `${r.channel} ${r.syncMs}ms`).join(', ')}`
      : 'ipc during the stall: none'
  );
  parts.push(
    inFlight > 0 ? `ipc in flight ${inFlight}: ${inFlightChannels.join(', ')}` : 'ipc in flight 0'
  );
  if (recent.length > 0) parts.push(`recent ipc: ${recent.join(', ')}`);
  return parts.join('; ');
}

export interface WatchdogOptions {
  /** Where IPC calls are recorded. Defaults to the process-wide record `main.ts` installs. */
  activity?: IpcActivity;
  /** Defaults to `os.loadavg`. */
  loadavg?: () => number[];
  /** Defaults to `process.platform`. */
  platform?: typeof process.platform;
}

let cachedCores: number | null = null;
function logicalCores(): number {
  if (cachedCores === null) {
    try {
      cachedCores =
        typeof os.availableParallelism === 'function'
          ? os.availableParallelism()
          : os.cpus().length;
    } catch {
      cachedCores = 0;
    }
  }
  return cachedCores;
}

/** Pure: given the timer's lateness, what (if anything) to report. */
export function classifyTick(
  lateByMs: number,
  sinceStartupMs: number,
  threshold = STALL_THRESHOLD_MS
): StallReport | null {
  if (lateByMs < threshold) return null;
  return {
    stalledMs: Math.round(lateByMs),
    severity: lateByMs >= FREEZE_THRESHOLD_MS ? 'freeze' : 'jank',
    sinceStartupMs: Math.round(sinceStartupMs),
  };
}

let timer: ReturnType<typeof setInterval> | null = null;

/**
 * Start watching. Idempotent.
 *
 * `onStall` exists so a test can observe reports without asserting on log calls;
 * `options` lets a test hand in its own IPC record and load figures.
 */
export function startMainThreadWatchdog(
  onStall?: (report: StallReport) => void,
  options: WatchdogOptions = {}
): () => void {
  if (timer) return stopMainThreadWatchdog;

  const activity = options.activity ?? ipcActivity;
  const loadavg = options.loadavg ?? (() => os.loadavg());
  const platform = options.platform ?? process.platform;

  const startedAt = Date.now();
  let expected = Date.now() + TICK_MS;

  timer = setInterval(() => {
    const now = Date.now();
    const lateBy = now - expected;
    // The block happened somewhere between the previous tick and now.
    const previousTickAt = expected - TICK_MS;
    expected = now + TICK_MS;

    const report = classifyTick(lateBy, now - startedAt);
    if (!report) {
      activity.mark();
      return;
    }

    let detail = '';
    try {
      const context: StallContext = {
        load: platform === 'win32' ? null : loadavg(),
        cores: logicalCores(),
        ipc: activity.snapshot(previousTickAt, now),
      };
      report.context = context;
      detail = describeStallContext(context);
    } catch {
      // The duration is still worth a line if the evidence could not be gathered.
    }
    activity.mark();

    if (report.severity === 'freeze') {
      log.warn(
        `[MainThreadWatchdog] main process blocked for ${report.stalledMs}ms ` +
          `(${(report.sinceStartupMs / 1000).toFixed(1)}s after start). The window was frozen ` +
          'for that whole time. Something on the main thread ran synchronously — look for a ' +
          'spawnSync/execSync, a large readFileSync, or a synchronous unzip/hash.' +
          (detail ? ` At the time: ${detail}` : '')
      );
    } else {
      log.info(
        `[MainThreadWatchdog] main process stalled ${report.stalledMs}ms ` +
          `(${(report.sinceStartupMs / 1000).toFixed(1)}s after start)` +
          (detail ? `; ${detail}` : '')
      );
    }
    onStall?.(report);
  }, TICK_MS);

  // Never hold the process open on this probe alone.
  (timer as { unref?: () => void }).unref?.();
  return stopMainThreadWatchdog;
}

export function stopMainThreadWatchdog(): void {
  if (timer) {
    clearInterval(timer);
    timer = null;
  }
}
