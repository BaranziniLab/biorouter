/**
 * The main process's half of "try now": it tells the background service that something happened
 * after which a workspace may be reachable again. The service decides what to dial, and how often;
 * nothing here changes what the person chose. Electron-free and free of any renderer import, so
 * `main.ts` can use it and it is tested without a window.
 */
import type { CrewTryNowReason } from '../../../api/types.gen';

/** Coming back to Biorouter counts only after this long without it in front. */
export const CREW_AWAY_MS = 60_000;

/** How long a "try now" may take. Its answer says nothing, so nothing waits for it. */
export const CREW_TRY_NOW_LIMIT_MS = 2_000;

/** The one method of Electron's `app` and `powerMonitor` this needs. */
interface Listens {
  on(event: string, listener: () => void): unknown;
}

/** A service a window is attached to, as `main.ts` keeps it. */
export interface TryNowDaemon {
  baseUrl: string;
  secretKey: string;
  /** Empty for a service the app holds no proof of a person for. */
  userActionKey: string;
}

export interface CrewTryNowSignals {
  app: Listens;
  powerMonitor: Listens;
  /** The services of the open windows; one service of several windows is asked once. */
  daemons(): Iterable<TryNowDaemon>;
  request?: typeof fetch;
  now?: () => number;
}

/** Tell the service when the computer wakes, is unlocked, and when Biorouter comes to the front. */
export function installCrewTryNowSignals({
  app,
  powerMonitor,
  daemons,
  request = fetch,
  now = Date.now,
}: CrewTryNowSignals): void {
  /** Whether there was a service to tell. */
  const send = (why: CrewTryNowReason): boolean => {
    const asked = new Set<string>();
    for (const { baseUrl, secretKey, userActionKey } of daemons()) {
      if (!userActionKey || asked.has(baseUrl)) continue;
      asked.add(baseUrl);
      void request(`${baseUrl}/crew/try-now`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Secret-Key': secretKey,
          'X-User-Action': userActionKey,
        },
        body: JSON.stringify({ why }),
        redirect: 'error',
        signal: AbortSignal.timeout(CREW_TRY_NOW_LIMIT_MS),
      }).catch(() => undefined);
    }
    return asked.size > 0;
  };

  powerMonitor.on('resume', () => void send('woke'));
  powerMonitor.on('unlock-screen', () => void send('unlocked'));

  // Since when no window has been in front; the start of the app counts as long ago. Going from
  // one window to another is a blur and a focus, so it never adds up to a minute.
  let awaySince: number | null = Number.NEGATIVE_INFINITY;
  app.on('browser-window-blur', () => {
    awaySince ??= now();
  });
  app.on('browser-window-focus', () => {
    // The first window can come to the front before it has a service: the next focus tells it.
    if (awaySince !== null && now() - awaySince >= CREW_AWAY_MS && !send('app')) return;
    awaySince = null;
  });
}
