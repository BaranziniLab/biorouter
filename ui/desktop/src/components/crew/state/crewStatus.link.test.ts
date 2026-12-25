import { describe, expect, it } from 'vitest';
import type { CrewLinkReason, CrewLinkState } from '../../../api';
import type { ConnectFailureKind } from './connectFailure';
import {
  deriveConnectionStatus,
  deriveCrewScreen,
  type ConnectionStatusKey,
  type CrewScreen,
  type CrewScreenInput,
} from './crewStatus';

/**
 * What a connection reads as while Biorouter keeps it connected by itself: one case for each row
 * of the table the daemon's `link` was made for. The words on the main area's screens are in
 * `integration/linkScreens.test.tsx`, and the chat bar's in `access/chatCrewAccess.test.ts`.
 */

function shown(
  state: CrewLinkState,
  reason: CrewLinkReason | null = null,
  own: ConnectFailureKind | null = null,
  more: Partial<Pick<CrewScreenInput, 'inFlight' | 'view'>> = {}
): { status: ConnectionStatusKey | null; screen: CrewScreen } {
  const connection = {
    status: state === 'connected' ? 'connected' : 'disconnected',
    link: { state, reason, since: 1_790_000_000, next_try: null, background_reads: true },
  };
  const shared = {
    connection,
    lastConnectFailure: own ? { kind: own } : null,
    inFlight: false,
    observationError: state !== 'connected',
    notJoined: false,
    workspaceDeleted: reason === 'deleted',
  };
  return {
    status: deriveConnectionStatus({ ...shared, verified: false }),
    screen: deriveCrewScreen({
      ...shared,
      connectionsState: 'loaded',
      connectionCount: 1,
      signInOpen: false,
      view: null,
      channelId: '',
      ...more,
    }),
  };
}

describe('a connection Biorouter keeps connected by itself', () => {
  it.each([null, 'network', 'closed_early', 'bridge_missing', 'stalled'] as const)(
    'reads “Reconnecting…” while it is being connected again (%s)',
    (reason) => {
      expect(shown('reconnecting', reason)).toEqual({ status: 'reconnecting', screen: 'offline' });
    }
  );

  it('reads “Can’t connect” while the network is down and Crew keeps trying', () => {
    expect(shown('retrying', 'network')).toEqual({ status: 'cant-connect', screen: 'offline' });
  });

  it('reads “Can’t connect” while Crew does not run on the server', () => {
    expect(shown('retrying', 'broker_stopped')).toEqual({
      status: 'cant-connect',
      screen: 'offline',
    });
  });

  it.each(['closed_early', 'account_full', 'stalled', 'local_fault', 'bridge_ended'] as const)(
    'reads “Can’t connect” while Crew keeps trying for another reason (%s)',
    (reason) => {
      expect(shown('retrying', reason)).toEqual({ status: 'cant-connect', screen: 'offline' });
    }
  );

  it('keeps “Set up Crew” on screen while Crew is missing in the account', () => {
    expect(shown('retrying', 'bridge_missing')).toEqual({
      status: 'not-set-up',
      screen: 'not-set-up',
    });
  });

  it.each(['sign_in_needed', 'refused_earlier'] as const)(
    'asks for a sign-in when only the person can give one (%s)',
    (reason) => {
      expect(shown('needs_you', reason)).toEqual({ status: 'sign-in-needed', screen: 'sign-in' });
    }
  );

  it('says a refused key like a refused key', () => {
    expect(shown('needs_you', 'key_refused')).toEqual({
      status: 'cant-connect',
      screen: 'offline',
    });
  });

  // The trust screen shows fingerprints and whose key it is, and only the person's own Connect
  // brings those: found by itself, a refusal has none, and may be a jump host's.
  it.each([
    ['host_key_unknown', 'host_key_unknown'],
    ['host_key_changed', 'host_key_changed'],
    ['identity_mismatch', 'workspace_identity_mismatch'],
  ] as const)('offers a Connect for %s, and the trust screen after it', (reason, kind) => {
    expect(shown('needs_you', reason)).toEqual({ status: 'cant-verify', screen: 'offline' });
    expect(shown('needs_you', reason, kind)).toEqual({ status: 'cant-verify', screen: 'trust' });
  });

  it('shows nothing of a workspace it can no longer verify', () => {
    const view = { teams: [{ id: 't' }], channels: [{ id: 'c', team_id: 't' }] };
    expect(shown('needs_you', 'host_key_changed', null, { view }).screen).toBe('offline');
  });

  it('says that it connects once the person asked for it', () => {
    const asked = { inFlight: true };
    expect(shown('needs_you', 'host_key_changed', null, asked).screen).toBe('connecting');
  });

  it('reads “Offline” when it waits for the person after two sign-ins nobody answered', () => {
    expect(shown('needs_you', 'stalled')).toEqual({ status: 'offline', screen: 'offline' });
  });

  it.each(['person', null] as const)('reads “Offline” when it is off (%s)', (reason) => {
    expect(shown('off', reason)).toEqual({ status: 'offline', screen: 'offline' });
  });

  it('keeps today’s words for a workspace that was deleted or left', () => {
    expect(shown('ended', 'deleted')).toEqual({
      status: 'workspace-deleted',
      screen: 'workspace-deleted',
    });
    expect(shown('ended', 'membership_ended')).toEqual({ status: 'offline', screen: 'offline' });
  });

  it('is checked like any other connection once it is up', () => {
    expect(shown('connected')).toEqual({ status: 'checking', screen: 'checking' });
  });
});

describe('beside a Connect of the person’s own that failed', () => {
  it('keeps its reason while Crew goes on by itself', () => {
    expect(shown('reconnecting', 'network', 'unreachable').status).toBe('cant-connect');
    expect(shown('reconnecting', 'bridge_missing', 'bridge_missing').screen).toBe('not-set-up');
    expect(shown('retrying', 'closed_early', 'ssh_failed').status).toBe('cant-connect');
    expect(shown('off', 'person', 'auth_required').screen).toBe('sign-in');
  });

  it('gives way to what Crew found out since', () => {
    expect(shown('needs_you', 'host_key_changed', 'unreachable').status).toBe('cant-verify');
    expect(shown('needs_you', 'sign_in_needed', 'unreachable').status).toBe('sign-in-needed');
    expect(shown('retrying', 'network', 'auth_required')).toEqual({
      status: 'cant-connect',
      screen: 'offline',
    });
  });
});
