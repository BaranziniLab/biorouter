/**
 * Main's one-write-per-change rule (agent-settings S4 and S5).
 *
 * A chat's change to a main-owned setting reaches every open window, and each applies it through
 * the same IPC with the change id, so main carries it out once. The key is the channel, the change
 * id and the value, so one change that writes a channel twice (hiding the Dock turns the menu bar
 * icon back on) keeps both writes. Only the last 64 are kept: a change id is good for the four
 * seconds its delta lives.
 *
 * A change is recorded only after its write succeeded, so a write that failed in one window is
 * carried out again when the next window asks. Two windows asking at the same moment share the
 * first one's write rather than writing twice. A call with no change id (the person's own click
 * in Settings) always writes.
 *
 * Kept free of Electron so the rule main.ts runs is the rule its tests run.
 */

/** How many carried-out changes are remembered. */
export const REMEMBERED_CHANGES = 64;

function keyOf(channel: string, changeId: unknown, value: unknown): string | null {
  if (typeof changeId !== 'string' || changeId.length === 0 || changeId.length > 1024) return null;
  return `${channel}\u0000${changeId}\u0000${JSON.stringify(value) ?? ''}`;
}

export class SettingChangeLedger {
  private readonly done: string[] = [];
  private readonly running = new Map<string, Promise<unknown>>();

  constructor(private readonly limit: number = REMEMBERED_CHANGES) {}

  /**
   * Carry out `write` once for this channel, change id and value. A change already carried out
   * answers `repeated()` without writing. `succeeded` says whether the write's result is a
   * success; only then is the change remembered.
   */
  async once<T>(
    channel: string,
    changeId: unknown,
    value: unknown,
    write: () => T | Promise<T>,
    succeeded: (result: T) => boolean,
    repeated: () => T | Promise<T>
  ): Promise<T> {
    const key = keyOf(channel, changeId, value);
    if (key === null) return await write();
    if (this.done.includes(key)) return await repeated();
    const inFlight = this.running.get(key);
    if (inFlight) {
      await inFlight.catch(() => undefined);
      if (this.done.includes(key)) return await repeated();
      return await this.once(channel, changeId, value, write, succeeded, repeated);
    }
    const run = (async () => await write())();
    this.running.set(key, run);
    try {
      const result = await run;
      if (succeeded(result)) this.remember(key);
      return result;
    } finally {
      this.running.delete(key);
    }
  }

  /** Whether this change was carried out. */
  has(channel: string, changeId: unknown, value: unknown): boolean {
    const key = keyOf(channel, changeId, value);
    return key !== null && this.done.includes(key);
  }

  private remember(key: string) {
    this.done.push(key);
    while (this.done.length > this.limit) this.done.shift();
  }
}
