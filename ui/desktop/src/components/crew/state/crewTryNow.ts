import { useEffect } from 'react';
import type { CrewTryNowReason } from '../../../api/types.gen';
import { isBrowserSurface } from '../../../utils/surface';
import { crewHttp } from '../crewApi';
import { CREW_TRY_NOW_LIMIT_MS } from './crewTryNowMain';

/**
 * Tell the service that a workspace may be reachable again (`POST /crew/try-now`). The service
 * decides what to dial and changes no choice of the person, so nothing waits for the answer and a
 * failure is not said: what the connections do shows in their own `link`.
 */
async function crewTryNow(why: CrewTryNowReason): Promise<void> {
  if (isBrowserSurface()) return;
  try {
    await crewHttp('/try-now', 'POST', { why }, AbortSignal.timeout(CREW_TRY_NOW_LIMIT_MS));
  } catch {
    // Not said, see above.
  }
}

/** The person opened the Crew page. */
export function useCrewPageSignal(): void {
  useEffect(() => void crewTryNow('crew'), []);
}

/** The network came back, for the app shell: whatever page the window shows. */
export function useCrewOnlineSignal(): void {
  useEffect(() => {
    const online = () => void crewTryNow('network');
    window.addEventListener('online', online);
    return () => window.removeEventListener('online', online);
  }, []);
}
