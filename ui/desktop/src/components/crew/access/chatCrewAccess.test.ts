import { describe, expect, it } from 'vitest';
import type { CrewLinkReason, CrewLinkState } from '../../../api';
import { offlineCauseOf } from './chatCrewAccess';

/** Why a chat's workspace is down, from the daemon's `link`: one case for each row of the bar. */

const cause = (state: CrewLinkState, reason: CrewLinkReason | null = null, more = {}) =>
  offlineCauseOf({ link: { state, reason }, ...more }, true);

describe('offlineCauseOf, for a connection Biorouter keeps connected by itself', () => {
  it('a stopped workspace server reads as reconnecting', () => {
    expect(
      cause('retrying', 'broker_stopped', {
        lastError: 'Crew isn’t running on hpc.',
        lastErrorCode: 'crew_broker_not_running',
      })
    ).toBe('reconnecting');
  });

  it('reads as reconnecting while the first tries run, and while it goes on for any other reason', () => {
    expect(cause('reconnecting')).toBe('reconnecting');
    expect(cause('reconnecting', 'network')).toBe('reconnecting');
    for (const reason of ['closed_early', 'account_full', 'stalled', 'bridge_missing'] as const)
      expect(cause('retrying', reason), reason).toBe('reconnecting');
  });

  it('names the network once the first tries failed for it', () => {
    expect(cause('retrying', 'network')).toBe('network');
  });

  it('waits for the person when only they can go on, whatever the last error was', () => {
    const drop = { lastError: 'Can’t reach it.', lastErrorCode: 'crew_ssh_unreachable' };
    for (const reason of ['key_refused', 'host_key_changed', 'stalled'] as const)
      expect(cause('needs_you', reason, drop), reason).toBe('other');
    for (const reason of ['sign_in_needed', 'refused_earlier'] as const)
      expect(cause('needs_you', reason, drop), reason).toBe('sign-in');
    expect(cause('off', 'person', drop)).toBe('other');
    expect(cause('ended', 'membership_ended', drop)).toBe('other');
  });

  it('asks nothing of whether this computer has a network: the daemon knows what it tries', () => {
    expect(
      offlineCauseOf({ link: { state: 'off', reason: 'person' }, lastError: 'It dropped.' }, false)
    ).toBe('other');
  });
});
