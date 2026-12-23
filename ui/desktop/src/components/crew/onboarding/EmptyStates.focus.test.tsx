import { act, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewLink } from '../../../api';
import { CrewHttpError } from '../crewApi';
import {
  channelReady,
  connection,
  currentCrew,
  installDaemon,
  mocked,
  renderCrew,
  richMessages,
  tellOfLinkChange,
  type ScriptedDaemon,
} from '../integration/harness';
import { crewObservationCopy } from '../state/copy';
import { installResizeObserverStub } from '../test/crewTestUtils';
import { trustCopy } from './copy';

vi.mock('../crewApi', async () => {
  const actual = await vi.importActual<typeof import('../crewApi')>('../crewApi');
  return { ...actual, crewHttp: vi.fn(), crewRequest: vi.fn(), observeCrew: vi.fn() };
});
const config = vi.hoisted(() => ({
  getProviders: async () => [],
  read: async () => '',
  getProviderModels: async () => [],
}));
vi.mock('../../ConfigContext', async () => {
  const actual = await vi.importActual<typeof import('../../ConfigContext')>('../../ConfigContext');
  return { ...actual, useConfig: () => config };
});
vi.mock('../CrewAuthentication', () => ({ default: () => <div /> }));

installResizeObserverStub();

/**
 * Who gets the keyboard when a workspace goes offline. A drop takes the composer with it, and a
 * person who was typing would press Connect with their next Enter if the screen that replaced it
 * took focus. So it does that only after the person's own act.
 */

const SERVER = 'hpc.example.edu';
const CONNECT = `/connections/${connection.id}/connect`;
const DISCONNECT = `/connections/${connection.id}/disconnect`;

const linked = (
  state: CrewLink['state'],
  reason: CrewLink['reason'] = null,
  more: Record<string, unknown> = {}
) => ({
  ...connection,
  status: state === 'connected' ? 'connected' : 'disconnected',
  link: { state, reason, since: 1_790_000_000, next_try: null, background_reads: true },
  ...more,
});

let daemon: ScriptedDaemon;
let saved: Record<string, unknown>;
let connectFails: CrewHttpError | null;

/** The daemon lost the workspace: its record says so and the live view ends. */
function drop(record: Record<string, unknown>) {
  saved = record;
  act(() =>
    daemon.emit({ type: 'error', code: 'observation_refused', clear: true, error: 'It ended.' })
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  window.localStorage.clear();
  connectFails = null;
  saved = linked('connected');
  daemon = installDaemon({
    messages: richMessages(),
    http: (path, method) => {
      if (path === '/connections' && method === 'GET') return { connections: [saved] };
      if (path === CONNECT && method === 'POST') {
        if (connectFails) throw connectFails;
        saved = linked('connected');
        return {};
      }
      if (path === DISCONNECT && method === 'POST') {
        saved = linked('off', 'person');
        return {};
      }
      return undefined;
    },
  });
  const answer = mocked.observeCrew.getMockImplementation()!;
  mocked.observeCrew.mockImplementation(
    async (
      id: string,
      channelId: string | undefined,
      after: string | null,
      signal: AbortSignal,
      deliver: (frame: unknown) => void
    ) => {
      if (signal.aborted) return 'terminal';
      if (saved.status === 'connected') return answer(id, channelId, after, signal, deliver);
      deliver({ type: 'error', code: 'observation_refused', clear: true, error: 'It ended.' });
      return 'terminal';
    }
  );
});

describe('a screen that came up by itself leaves the keyboard alone', () => {
  it('when the workspace dropped while the person was typing', async () => {
    renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    drop(linked('reconnecting', 'network'));
    const connect = await screen.findByRole('button', { name: 'Connect now' });
    expect(composer).not.toBeInTheDocument();
    expect(connect).not.toHaveFocus();
  });

  it('when it dropped long after the person closed a dialog', async () => {
    renderCrew();
    const composer = await channelReady();
    act(() =>
      currentCrew().openDialog({ kind: 'connection-settings', connectionId: connection.id })
    );
    await screen.findByRole('dialog');
    act(() => currentCrew().closeDialog());
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    // Its focus return runs a frame later.
    await act(async () => {
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
    act(() => composer.focus());
    expect(composer).toHaveFocus();
    drop(linked('retrying', 'network'));
    const connect = await screen.findByRole('button', { name: 'Connect to Fixture' });
    expect(composer).not.toBeInTheDocument();
    expect(connect).not.toHaveFocus();
  });

  it('when Crew found another reason, and another screen, by itself', async () => {
    saved = linked('needs_you', 'host_key_unknown');
    renderCrew();
    const tryAgain = await screen.findByRole('button', { name: trustCopy.tryAgain });
    act(() => tryAgain.focus());
    saved = linked('retrying', 'network');
    tellOfLinkChange(connection.id);
    await screen.findByRole('heading', { name: `Can’t reach ${SERVER}` });
    expect(tryAgain).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Connect to Fixture' })).not.toHaveFocus();
  });

  it('when the host deleted the workspace', async () => {
    renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    drop(linked('ended', 'deleted', { workspace_deleted: true }));
    const remove = await screen.findByRole('button', {
      name: crewObservationCopy.removeFromComputer,
    });
    expect(remove).not.toHaveFocus();
  });
});

describe('a screen the person’s own act led to takes a lost focus', () => {
  it('after their Connect failed', async () => {
    saved = linked('off', 'person');
    renderCrew();
    const first = await screen.findByRole('button', { name: 'Connect to Fixture' });
    act(() => first.focus());
    connectFails = new CrewHttpError('Can’t reach the server.', 502, 'crew_ssh_unreachable');
    saved = linked('retrying', 'network');
    await act(async () => first.click());
    await screen.findByTestId('crew-offline-tried');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Connect to Fixture' })).toHaveFocus()
    );
  });

  it('after their Disconnect', async () => {
    renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    await act(async () => {
      await currentCrew().disconnect();
    });
    const connect = await screen.findByRole('button', { name: 'Connect to Fixture' });
    await waitFor(() => expect(connect).toHaveFocus());
  });
});
