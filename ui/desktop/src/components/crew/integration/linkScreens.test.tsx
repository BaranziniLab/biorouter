import { act, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewLink } from '../../../api';
import { connectionBarCopy } from '../channel/copy';
import { CrewHttpError } from '../crewApi';
import { emptyCopy, notSetUpCopy, trustCopy } from '../onboarding/copy';
import { attemptTime } from '../onboarding/joinText';
import { crewStatusCopy } from '../state/copy';
import { installResizeObserverStub } from '../test/crewTestUtils';
import {
  channelReady,
  connection,
  currentCrew,
  installDaemon,
  mocked,
  renderCrew,
  richMessages,
  tellOfLinkChange,
} from './harness';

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
 * What Crew says while Biorouter keeps a workspace connected by itself: the whole view, from the
 * saved record's `link` alone, one case for each row of the table it was made for.
 */

const SERVER = 'hpc.example.edu';
const SINCE = 1_790_000_000;
const CONNECT = `/connections/${connection.id}/connect`;
const DISCONNECT = `/connections/${connection.id}/disconnect`;

let saved: Record<string, unknown>;
let connectFails: CrewHttpError | null;
let disconnectFails: CrewHttpError | null;

const linked = (
  state: CrewLink['state'],
  reason: CrewLink['reason'] = null,
  more: Record<string, unknown> = {}
) => ({
  ...connection,
  status: state === 'connected' ? 'connected' : 'disconnected',
  link: { state, reason, since: SINCE, next_try: null, background_reads: true },
  ...more,
});

const statusRow = () =>
  within(screen.getByRole('navigation', { name: 'Crew' })).getByRole('status', {
    name: /connection status/i,
  });
const bar = () => screen.getAllByTestId('crew-connection-bar')[0];

beforeEach(() => {
  vi.clearAllMocks();
  window.localStorage.clear();
  connectFails = null;
  disconnectFails = null;
  installDaemon({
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
        if (disconnectFails) throw disconnectFails;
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

describe('the whole view, from the saved record’s link', () => {
  it.each([
    {
      row: 'reconnecting',
      record: linked('reconnecting'),
      word: crewStatusCopy.reconnecting,
      title: 'Reconnecting to Fixture',
      body: `Crew has been reconnecting by itself since ${attemptTime(SINCE * 1000)}. Nothing reaches the workspace until it connects. You can connect now instead.`,
      action: 'Connect now',
    },
    {
      row: 'the network is down',
      record: linked('retrying', 'network', { last_error_code: 'crew_ssh_unreachable' }),
      word: crewStatusCopy.cantConnect,
      title: `Can’t reach ${SERVER}`,
      body: 'Crew keeps trying by itself. If your institution needs a VPN, check that it is on.',
      action: 'Connect to Fixture',
    },
    {
      row: 'it keeps trying for another reason',
      record: linked('retrying', 'closed_early', {
        last_error: 'Crew SSH failure [ssh_eof; child_before_cleanup=exit_255]: SSH closed',
        last_error_code: 'crew_ssh_failed',
      }),
      word: crewStatusCopy.cantConnect,
      title: `Can’t connect to ${SERVER}`,
      body: /^Crew keeps trying by itself\.$/,
      action: 'Connect to Fixture',
    },
    {
      row: 'it keeps trying and the daemon said why',
      record: linked('retrying', 'local_fault', {
        last_error: 'This computer has no SSH program.',
      }),
      word: crewStatusCopy.cantConnect,
      title: `Can’t connect to ${SERVER}`,
      body: 'This computer has no SSH program. Crew keeps trying by itself.',
      action: 'Connect to Fixture',
    },
    {
      row: 'the server left two sign-ins unanswered',
      record: linked('needs_you', 'stalled', { last_error_code: 'crew_ssh_failed' }),
      word: crewStatusCopy.offline,
      title: 'Fixture is offline',
      body: `${SERVER} did not finish the last sign-in. It may be waiting for your approval, so Crew waits for you to connect.`,
      action: 'Connect to Fixture',
    },
    {
      row: 'the key was refused',
      record: linked('needs_you', 'key_refused'),
      word: crewStatusCopy.cantConnect,
      title: emptyCopy.keyRefusedTitle(SERVER),
      body: /refused this computer’s SSH key/,
      action: 'Connect to Fixture',
    },
    {
      row: 'a sign-in is needed',
      record: linked('needs_you', 'sign_in_needed'),
      word: crewStatusCopy.signInNeeded,
      title: emptyCopy.signInTitle(SERVER),
      body: emptyCopy.signInBody,
      action: emptyCopy.signInAction,
    },
    {
      row: 'the server refused sign-ins earlier, and what it wants is not known',
      record: linked('needs_you', 'refused_earlier'),
      word: crewStatusCopy.signInNeeded,
      title: emptyCopy.signInTitle(SERVER),
      body: 'The server refused a sign-in earlier, so Crew waits for you.',
      action: emptyCopy.signInAction,
    },
    {
      row: 'the server’s key changed',
      record: linked('needs_you', 'host_key_changed'),
      word: crewStatusCopy.cantVerify,
      title: `Can’t verify the connection to ${SERVER}`,
      body: 'An identity check failed, so Crew waits for you. Connect to see what it found.',
      action: 'Connect to Fixture',
    },
    {
      row: 'the server’s key is not known here',
      record: linked('needs_you', 'host_key_unknown'),
      word: crewStatusCopy.cantVerify,
      title: emptyCopy.unverifiedTitle(SERVER),
      body: emptyCopy.unverifiedBody,
      action: 'Connect to Fixture',
    },
    {
      row: 'the workspace’s key is another one',
      record: linked('needs_you', 'identity_mismatch'),
      word: crewStatusCopy.cantVerify,
      title: emptyCopy.unverifiedTitle(SERVER),
      body: emptyCopy.unverifiedBody,
      action: 'Connect to Fixture',
    },
    {
      row: 'Crew is missing in the account',
      record: linked('retrying', 'bridge_missing'),
      word: crewStatusCopy.notSetUp,
      title: notSetUpCopy.title(SERVER),
      body: `${notSetUpCopy.body} Crew keeps trying by itself.`,
      action: notSetUpCopy.setUp,
    },
    {
      row: 'it is off',
      record: linked('off', 'person'),
      word: crewStatusCopy.offline,
      title: 'Fixture is offline',
      body: emptyCopy.offlineBody,
      action: 'Connect to Fixture',
    },
  ])('$row', async ({ record, word, title, body, action }) => {
    saved = record;
    renderCrew();
    await waitFor(() => expect(within(statusRow()).getByText(word)).toBeInTheDocument());
    expect(await screen.findByRole('heading', { name: title })).toBeVisible();
    expect(screen.getByText(body)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: action })).toBeInTheDocument();
    // Said once, below; and nobody pressed anything, so nothing is an alert.
    expect(bar()).toBeEmptyDOMElement();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(mocked.crewHttp.mock.calls.some(([path]) => path === CONNECT)).toBe(false);
  });

  it('says who has to start Crew while the workspace server is stopped, and that it goes on', async () => {
    saved = linked('retrying', 'broker_stopped');
    renderCrew();
    await waitFor(() =>
      expect(within(statusRow()).getByText(crewStatusCopy.cantConnect)).toBeInTheDocument()
    );
    expect(
      await screen.findByRole('heading', { name: emptyCopy.brokerStoppedTitle(SERVER) })
    ).toBeVisible();
    expect(bar()).toBeEmptyDOMElement();
  });

  it('moves with the link while the same screen is up, and opens the channel at the end', async () => {
    saved = linked('reconnecting');
    renderCrew();
    await screen.findByRole('heading', { name: 'Reconnecting to Fixture' });
    saved = linked('retrying', 'network');
    tellOfLinkChange(connection.id);
    await screen.findByRole('heading', { name: `Can’t reach ${SERVER}` });
    saved = linked('connected');
    tellOfLinkChange(connection.id);
    await channelReady();
    expect(currentCrew().status).toBe('connected');
  });
});

describe('beside what the person did', () => {
  it('says why their own Connect failed while Crew goes on by itself', async () => {
    saved = linked('off', 'person');
    renderCrew();
    const button = await screen.findByRole('button', { name: 'Connect to Fixture' });
    connectFails = new CrewHttpError('Can’t reach the server.', 502, 'crew_ssh_unreachable');
    saved = linked('reconnecting', 'network');
    await act(async () => button.click());

    await waitFor(() => expect(currentCrew().status).toBe('cant-connect'));
    expect(await screen.findByTestId('crew-offline-tried')).toHaveTextContent(
      `Couldn’t reach ${SERVER}. ${emptyCopy.keepsTrying}`
    );
    await waitFor(() => expect(bar()).toHaveTextContent(connectionBarCopy.unreachable(SERVER)));
  });

  it('says what the server wants once their own Connect found out', async () => {
    saved = linked('needs_you', 'refused_earlier');
    renderCrew();
    await screen.findByText(emptyCopy.refusedEarlierBody);
    connectFails = new CrewHttpError('Sign in first.', 400, 'crew_ssh_auth_required');
    await act(async () => {
      await currentCrew().connect({ userInitiated: true });
    });
    act(() => currentCrew().closeSignIn());
    expect(await screen.findByText(emptyCopy.signInBody)).toBeInTheDocument();
    expect(screen.queryByText(emptyCopy.refusedEarlierBody)).toBeNull();
  });

  it('shows which key changed once the person connects, a jump host’s here', async () => {
    const gate = 'gate.example.edu';
    saved = linked('needs_you', 'host_key_changed', {
      proxy_jump: gate,
      last_error_code: 'crew_ssh_host_key_changed',
    });
    renderCrew();
    const button = await screen.findByRole('button', { name: 'Connect to Fixture' });
    // Nobody read a key yet, and the server's own may be fine.
    expect(screen.queryByText(trustCopy.changedTitle(SERVER))).toBeNull();
    expect(screen.queryByText(trustCopy.copyForIt)).toBeNull();

    const refusal = 'Crew SSH failure [ssh_eof; child_before_cleanup=exit_255]: SSH closed';
    const code = 'crew_ssh_host_key_changed';
    const words = 'REMOTE HOST IDENTIFICATION HAS CHANGED!';
    connectFails = new CrewHttpError(refusal, 502, code, words, undefined, undefined, {
      host: gate,
    });
    await act(async () => button.click());
    expect(
      await screen.findByRole('heading', { name: trustCopy.changedTitle(gate) })
    ).toBeVisible();
    expect(screen.getByRole('button', { name: trustCopy.copyForIt })).toBeInTheDocument();
  });

  it('is offline after a Disconnect Biorouter could not save, and says it may not stay so', async () => {
    saved = linked('connected');
    renderCrew();
    await channelReady();
    const sentence =
      'Disconnected for now. Crew couldn’t save this, so it may connect again when Biorouter restarts.';
    disconnectFails = new CrewHttpError(sentence, 500, 'crew_disconnect_not_saved');
    await act(async () => {
      await currentCrew().disconnect();
    });
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    expect(within(statusRow()).getByText(crewStatusCopy.offline)).toBeInTheDocument();
    expect(bar()).toHaveTextContent(sentence);
  });
});
