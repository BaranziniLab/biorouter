import type { CrewLink, CrewLinkReason } from '../../../api';
import { savedFailureKind, type ConnectFailureKind } from './connectFailure';
import type { LastConnectFailure } from './types';

/**
 * What the daemon's `link` means on screen. Biorouter keeps every workspace the person connected
 * connected by itself, and `link` says how each stands. The renderer only reads it.
 */

/** The part of a saved connection the rules read. A stand-in without `link` keeps its old words. */
export interface LinkedConnection {
  link?: Pick<CrewLink, 'state' | 'reason'> | null;
  last_error?: string | null;
  last_error_code?: string | null;
}

/** The reasons a failed Connect has too. The others have no words of their own. */
const REASON_KINDS: Readonly<Partial<Record<CrewLinkReason, ConnectFailureKind>>> = {
  network: 'unreachable',
  broker_stopped: 'broker_not_running',
  bridge_missing: 'bridge_missing',
  sign_in_needed: 'auth_required',
  refused_earlier: 'auth_required',
  key_refused: 'ssh_key_refused',
  host_key_unknown: 'host_key_unknown',
  host_key_changed: 'host_key_changed',
  identity_mismatch: 'workspace_identity_mismatch',
};

/** Whether Biorouter goes on trying by itself, so nothing is asked of the person. */
export function comesBackByItself(connection: LinkedConnection | null | undefined): boolean {
  const state = connection?.link?.state;
  return state === 'reconnecting' || state === 'retrying';
}

/**
 * The server did not finish the last sign-in, twice. It may have asked the person for something,
 * so Biorouter does not try a third time by itself.
 */
export function waitsForApproval(connection: LinkedConnection | null | undefined): boolean {
  return connection?.link?.state === 'needs_you' && connection.link.reason === 'stalled';
}

/**
 * The server refused as many sign-ins as Crew lets it, of this login or of others there, so Crew
 * waits for the person and does not know what the server wants of this one.
 */
export function refusedEarlier(connection: LinkedConnection | null | undefined): boolean {
  return connection?.link?.state === 'needs_you' && connection.link.reason === 'refused_earlier';
}

/**
 * Why `connection` is not up, for the screens and the status row. `own` is the last Connect or
 * sign-in of this window that failed: it knows the most (the host, the key's fingerprint), so it
 * stays while the daemon names the same reason or none, and gives way once the daemon found
 * another one. Without it, a reason is made of what the daemon says (`background`), except while
 * the first tries still run: that is "Reconnecting…", not a failure.
 */
export function failureOnShow<T extends { kind: ConnectFailureKind }>(
  connection: LinkedConnection | null | undefined,
  own: T | null
): T | LastConnectFailure | null {
  const link = connection?.link;
  if (!connection || !link) return own;
  if (link.state !== 'retrying' && link.state !== 'needs_you' && link.state !== 'reconnecting')
    return own;
  const kind = link.reason ? REASON_KINDS[link.reason] : undefined;
  if (!kind || own?.kind === kind) return own;
  if (!own && link.state === 'reconnecting') return null;
  const said = savedFailureKind(connection) === kind ? connection.last_error : null;
  return { kind, message: said ?? '', background: true };
}
