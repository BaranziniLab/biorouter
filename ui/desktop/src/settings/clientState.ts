import { putClientState, type ClientState } from '../api';
import { isBrowserSurface } from '../utils/surface';
import { userActionHeaders } from '../utils/userAction';
import { readWindowSnapshot, type WindowAnswers } from './appliers';
import { WINDOW_SETTING_CHANGED_EVENT } from './windowSettingChanged';

/**
 * This window's report to the daemon (agent-settings S4, `PUT /settings/client-state`): what it
 * applied or skipped of a chat's change, and a snapshot of its window-owned and main-owned values,
 * so a chat can read them (`settings__get`) with their age.
 *
 * It carries the person's proof (`userActionHeaders()`), the standing every window-originated write
 * already has: a caller holding only the daemon's secret can neither answer a change nor change
 * what a chat reads. The snapshot never holds a sensitive, person-only, held or chat-scoped value
 * (`readWindowSnapshot`), and the daemon refuses one that does.
 */

/** Sent at least this often while a window is open; the daemon trusts a snapshot for 60 seconds. */
export const WINDOW_SNAPSHOT_EVERY_MS = 20_000;

/**
 * This window's id in the daemon's snapshots. In memory only, new for every page load, and never
 * written to storage: it names a window for sixty seconds, not a person or a machine.
 */
const CLIENT_ID = newClientId();

function newClientId(): string {
  try {
    return crypto.randomUUID();
  } catch {
    const bytes = new Uint8Array(16);
    crypto.getRandomValues(bytes);
    return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
  }
}

export function clientId(): string {
  return CLIENT_ID;
}

export function clientSurface(): 'desktop' | 'served' {
  return isBrowserSurface() ? 'served' : 'desktop';
}

/** The report: this window's answers, if any, and its snapshot. */
export async function buildClientState(
  answers: WindowAnswers = { applied: [], skipped: [] }
): Promise<ClientState> {
  const surface = clientSurface();
  return {
    clientId: CLIENT_ID,
    surface,
    applied: answers.applied,
    skipped: answers.skipped,
    snapshot: await readWindowSnapshot(surface),
  };
}

let lastReportAt = Number.NEGATIVE_INFINITY;

/** Send a report. A refusal (no proof, no settings host) is quiet: the next report tries again. */
export async function sendClientState(state: ClientState): Promise<boolean> {
  try {
    const response = await putClientState({ body: state, headers: await userActionHeaders() });
    return response.error === undefined;
  } catch {
    return false;
  }
}

/** Answer a chat's change: what this window applied or skipped, with its snapshot. */
export async function reportWindowAnswers(answers: WindowAnswers): Promise<void> {
  lastReportAt = Date.now();
  await sendClientState(await buildClientState(answers));
}

/** Send the snapshot alone. */
export async function reportWindowSnapshot(): Promise<void> {
  lastReportAt = Date.now();
  await sendClientState(await buildClientState());
}

/** Send the snapshot when the last report is older than {@link WINDOW_SNAPSHOT_EVERY_MS}. */
export function noteWindowSnapshotDue(): void {
  if (Date.now() - lastReportAt >= WINDOW_SNAPSHOT_EVERY_MS) void reportWindowSnapshot();
}

const STORAGE_SETTLE_MS = 250;

/**
 * Report at start, after each `storage` event (another window changed a value), after this
 * window's own change to one of its values (`windowSettingChanged.ts`: the theme, the sidebar, a
 * Settings switch), when the window gains focus or is shown again, and through
 * {@link noteWindowSnapshotDue}, which the catalog subscription calls on every poll it gets back.
 * The daemon decides "already so" and the value a card shows from the snapshot, so a change made
 * here must not wait for the heartbeat. Riding the poll keeps a hidden window's snapshot fresh:
 * its timers are throttled, its long poll is not. Returns the stop.
 */
export function startWindowSnapshots(): () => void {
  let settle: ReturnType<typeof setTimeout> | undefined;
  const soon = () => {
    if (settle !== undefined) clearTimeout(settle);
    settle = setTimeout(() => {
      settle = undefined;
      void reportWindowSnapshot();
    }, STORAGE_SETTLE_MS);
  };
  const onVisible = () => {
    if (document.visibilityState === 'visible') noteWindowSnapshotDue();
  };
  void reportWindowSnapshot();
  window.addEventListener('storage', soon);
  window.addEventListener(WINDOW_SETTING_CHANGED_EVENT, soon);
  window.addEventListener('focus', noteWindowSnapshotDue);
  document.addEventListener('visibilitychange', onVisible);
  return () => {
    if (settle !== undefined) clearTimeout(settle);
    window.removeEventListener('storage', soon);
    window.removeEventListener(WINDOW_SETTING_CHANGED_EVENT, soon);
    window.removeEventListener('focus', noteWindowSnapshotDue);
    document.removeEventListener('visibilitychange', onVisible);
  };
}

/** Tests only. */
export function resetClientStateForTests(): void {
  lastReportAt = Number.NEGATIVE_INFINITY;
}
