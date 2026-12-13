import { useSyncExternalStore } from 'react';
import { SIDEBAR_RAIL_MIN_WIDTH } from './yieldLadder';

function subscribe(onChange: () => void) {
  window.addEventListener('resize', onChange);
  return () => window.removeEventListener('resize', onChange);
}

function needsReserve() {
  return window.innerWidth < SIDEBAR_RAIL_MIN_WIDTH;
}

/** The floating controls replace the rail at the floor, even with the column open. */
export function useTitlebarReserve() {
  return useSyncExternalStore(subscribe, needsReserve, () => false);
}
