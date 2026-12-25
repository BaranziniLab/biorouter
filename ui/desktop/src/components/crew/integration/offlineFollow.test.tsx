import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { connectionBarCopy } from '../channel/copy';
import { CrewHttpError } from '../crewApi';
import { MEMBERSHIP_ENDED_CODE } from '../state/connectFailure';
import { CREW_CHANGED_DEBOUNCE_MS } from '../state/useCrewChanges';
import {
  CONNECTIONS_RELOAD_DEBOUNCE_MS,
  CONNECTIONS_SAFETY_READ_MS,
  RECONNECTING_AFTER_MS,
} from '../state/useCrewConnections';
import { installResizeObserverStub } from '../test/crewTestUtils';
import {
  channelReady,
  connection,
  currentCrew,
  installDaemon,
  mocked,
  renderCrew,
  renderedStatuses,
  richMessages,
  tellOfLinkChange,
  type ScriptedDaemon,
} from './harness';

vi.mock('../crewApi', async () => {
  const actual = await vi.importActual<typeof import('../crewApi')>('../crewApi');
  return { ...actual, crewHttp: vi.fn(), crewRequest: vi.fn(), observeCrew: vi.fn() };
});
// Stable across renders, as the real context's callbacks are.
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
 * Live QA round 4, Q4-02 (P1) and Q4-07 (SECURITY-SENSITIVE). The daemon connects a dropped
 * workspace again by itself for as long as the person wants it, and "Can't connect" must not stay
 * on screen after it did. It says so in the change feed, and Crew reads the saved record and
 * observes again; a read once a minute covers a change that was missed. Crew only ever READS:
 * nothing here connects except the person's own click.
 */

const DAEMON_SENTENCE =
  'Room observation ended. Clear cached room content and refresh authorized access; a stale cursor requires an explicit fresh history selection.';
const CONNECT = `/connections/${connection.id}/connect`;
const DISCONNECT = `/connections/${connection.id}/disconnect`;

let daemon: ScriptedDaemon;
/** The saved record the daemon answers with, changed as the story goes. */
let saved: Record<string, unknown>;
/** Whether the daemon can reach the server when the person presses Connect. */
let networkUp: boolean;
let visibility: 'visible' | 'hidden';

function setVisibility(state: 'visible' | 'hidden') {
  visibility = state;
  act(() => {
    document.dispatchEvent(new Event('visibilitychange'));
  });
}

function reads(): number {
  return mocked.crewHttp.mock.calls.filter(
    ([path, method]) => path === '/connections' && (method ?? 'GET') === 'GET'
  ).length;
}
function connects(): number {
  return mocked.crewHttp.mock.calls.filter(
    ([path, method]) => path === CONNECT && method === 'POST'
  ).length;
}
function observations(): number {
  return mocked.observeCrew.mock.calls.length;
}

/** Advance the clock by `ms`, running every timer due meanwhile. */
async function wait(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

/** The daemon now calls the connection disconnected, and ends the observation as it does. */
function dropTheBridge(
  record: Record<string, unknown> = { ...connection, status: 'disconnected' }
) {
  saved = record;
  act(() =>
    daemon.emit({ type: 'error', code: 'observation_refused', clear: true, error: DAEMON_SENTENCE })
  );
}

/** The daemon's own re-dial got through: the record says connected again. */
function daemonRedialled() {
  saved = { ...connection, status: 'connected' };
}

/** The re-dial got through and the change feed says so, as the daemon tells it. */
async function daemonRedialledAndSaidSo() {
  daemonRedialled();
  tellOfLinkChange(connection.id);
  await wait(CREW_CHANGED_DEBOUNCE_MS);
}

const HOUR_MS = 60 * 60_000;
/** Nothing follows a connection by reading in a loop: over `ms`, one read a minute at the most. */
async function expectQuiet(ms: number) {
  const before = reads();
  await wait(ms);
  expect(reads() - before).toBeLessThanOrEqual(Math.ceil(ms / CONNECTIONS_SAFETY_READ_MS));
}

beforeEach(() => {
  vi.clearAllMocks();
  window.localStorage.clear();
  visibility = 'visible';
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => visibility,
  });
  saved = { ...connection, status: 'connected' };
  networkUp = true;
  daemon = installDaemon({
    messages: richMessages(),
    http: (path, method) => {
      if (path === '/connections' && method === 'GET') return { connections: [saved] };
      if (path === CONNECT && method === 'POST') {
        if (!networkUp)
          throw new CrewHttpError(
            'Can’t reach the server.',
            502,
            'crew_ssh_unreachable',
            'ssh: connect to host 52.33.141.141 port 22: Connection refused'
          );
        saved = { ...connection, status: 'connected' };
        return {};
      }
      if (path === DISCONNECT && method === 'POST') {
        saved = { ...connection, status: 'disconnected' };
        return {};
      }
      return undefined;
    },
  });
  // A disconnected connection is refused, as the daemon refuses it; a connected one is answered.
  const answer = mocked.observeCrew.getMockImplementation()!;
  mocked.observeCrew.mockImplementation(
    async (
      connectionId: string,
      channelId: string | undefined,
      after: string | null,
      signal: AbortSignal,
      deliver: (frame: unknown) => void
    ) => {
      if (signal.aborted) return 'terminal';
      if (saved.status !== 'connected') {
        deliver({
          type: 'error',
          code: 'observation_refused',
          clear: true,
          error: DAEMON_SENTENCE,
        });
        return 'terminal';
      }
      return answer(connectionId, channelId, after, signal, deliver);
    }
  );
  vi.useFakeTimers({ shouldAdvanceTime: true });
});
afterEach(() => {
  vi.useRealTimers();
  Reflect.deleteProperty(document, 'visibilityState');
});

describe('following the daemon’s re-dial while Crew shows a connection offline (Q4-02)', () => {
  it('after the person’s Connect failed: back by itself once the daemon is, no click', async () => {
    saved = { ...connection, status: 'disconnected' };
    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    // The network is still down: the person's Connect fails, and "Can't connect" says so.
    networkUp = false;
    await act(async () => {
      await currentCrew().connect({ userInitiated: true });
    });
    expect(connects()).toBe(1);
    expect(currentCrew().status).toBe('cant-connect');
    const before = observations();

    // The network returns; the daemon's own retry gets through 40 s later.
    networkUp = true;
    await wait(40_000);
    expect(currentCrew().status).toBe('cant-connect');
    await daemonRedialledAndSaidSo();

    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(currentCrew().lastConnectFailure).toBeNull();
    expect(observations()).toBeGreaterThan(before);
    // The one connect is still the person's own.
    expect(connects()).toBe(1);
    await expectQuiet(10 * 60_000);
  });

  it('after a drop while watching: back by itself once the daemon is, never a connect', async () => {
    renderCrew();
    await channelReady();

    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    await wait(40_000);
    expect(currentCrew().screen).toBe('offline');
    await daemonRedialledAndSaidSo();

    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(connects()).toBe(0);
  });

  it('comes back within a minute when the change was missed', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    daemonRedialled();
    await wait(CONNECTIONS_SAFETY_READ_MS);
    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(connects()).toBe(0);
  });

  it('reads nothing while the window is hidden, and reads at once when it is shown again', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    setVisibility('hidden');
    const hidden = reads();
    await wait(10 * 60_000);
    expect(reads()).toBe(hidden);

    daemonRedialled();
    setVisibility('visible');
    await wait(CONNECTIONS_RELOAD_DEBOUNCE_MS);
    expect(reads()).toBeGreaterThan(hidden);
    await channelReady();
    expect(connects()).toBe(0);
  });

  it('reads at once when the network comes back', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    const before = reads();

    daemonRedialled();
    act(() => {
      window.dispatchEvent(new Event('online'));
    });
    await wait(CONNECTIONS_RELOAD_DEBOUNCE_MS);
    expect(reads()).toBe(before + 1);
    await channelReady();
    expect(connects()).toBe(0);
  });

  it('never observes again, or connects, after this window’s own Disconnect', async () => {
    renderCrew();
    await channelReady();
    await act(async () => {
      await currentCrew().disconnect();
    });
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    const observed = observations();
    await expectQuiet(HOUR_MS);
    expect(observations()).toBe(observed);
    expect(connects()).toBe(0);
    expect(currentCrew().screen).toBe('offline');
  });

  it('nor after a Disconnect pressed while the daemon was still trying', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    await wait(40_000);

    await act(async () => {
      await currentCrew().disconnect();
    });
    const observed = observations();
    await expectQuiet(HOUR_MS);
    expect(observations()).toBe(observed);
    expect(connects()).toBe(0);
  });

  it('never observes a membership the workspace ended again', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge({
      ...connection,
      status: 'disconnected',
      last_error_code: MEMBERSHIP_ENDED_CODE,
    });
    await waitFor(() => expect(currentCrew().refreshError).not.toBeNull());

    const observed = observations();
    // Not even when the saved record says connected.
    saved = { ...connection, status: 'connected', last_error_code: MEMBERSHIP_ENDED_CODE };
    tellOfLinkChange(connection.id);
    await wait(CREW_CHANGED_DEBOUNCE_MS);
    await expectQuiet(HOUR_MS);
    expect(observations()).toBe(observed);
    expect(connects()).toBe(0);
  });

  it('comes back however long it took: the daemon has no hour to keep to', async () => {
    renderCrew();
    await channelReady();
    dropTheBridge();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    await expectQuiet(9 * HOUR_MS);
    expect(currentCrew().screen).toBe('offline');
    expect(connects()).toBe(0);

    await daemonRedialledAndSaidSo();
    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(connects()).toBe(0);
  });
});

/**
 * Final polish NEW-2 (P2): the bridge dropped while Bob was in a chat, and he opened Crew eight
 * seconds later. The daemon re-dialled fifteen seconds after that, and Crew still said "Offline"
 * eleven and a half minutes on, with the window visible and no click: the follow was armed only
 * by a loss Crew was on screen for, or by a failed Connect. Only Bob's own Connect cleared it, and
 * that replaced a working bridge. Now Crew observes the selected connection again whenever its saved
 * record turns connected, and still only reads: nothing here connects.
 */
describe('Crew opened after the connection dropped elsewhere (NEW-2)', () => {
  it('follows the daemon’s re-dial when Crew opens on a disconnected connection, with no click', async () => {
    saved = { ...connection, status: 'disconnected' };
    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    // The daemon's re-dial lands 25 s after Crew opened; nobody clicks anything.
    await wait(25_000);
    expect(currentCrew().screen).toBe('offline');
    await daemonRedialledAndSaidSo();

    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(connects()).toBe(0);
    await expectQuiet(10 * 60_000);
  });

  it('follows it when the drop happened while Crew was not on screen', async () => {
    const first = renderCrew();
    await channelReady();
    // The person goes to a chat; the bridge drops while Crew is not mounted, so no observation
    // ends in front of it.
    first.unmount();
    saved = { ...connection, status: 'disconnected' };

    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    await daemonRedialledAndSaidSo();

    await channelReady();
    expect(currentCrew().status).toBe('connected');
    expect(currentCrew().screen).toBe('channel');
    expect(connects()).toBe(0);
  });

  it('never follows a Disconnect made in this window, even after Crew is opened again', async () => {
    const first = renderCrew();
    await channelReady();
    await act(async () => {
      await currentCrew().disconnect();
    });
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    first.unmount();

    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    await expectQuiet(HOUR_MS);
    expect(connects()).toBe(0);
    expect(currentCrew().screen).toBe('offline');
  });

  it('follows a later drop again once this window has seen the connection connected', async () => {
    const first = renderCrew();
    await channelReady();
    await act(async () => {
      await currentCrew().disconnect();
    });
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    // The person connects again, then goes to a chat, and the bridge drops there.
    await act(async () => {
      await currentCrew().connect({ userInitiated: true });
    });
    await channelReady();
    first.unmount();
    saved = { ...connection, status: 'disconnected' };

    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));
    await daemonRedialledAndSaidSo();
    await channelReady();
    expect(currentCrew().status).toBe('connected');
    // The one connect is the person's own.
    expect(connects()).toBe(1);
  });

  it('never follows a membership the workspace ended when Crew opens on it', async () => {
    saved = { ...connection, status: 'disconnected', last_error_code: MEMBERSHIP_ENDED_CODE };
    renderCrew();
    await waitFor(() => expect(currentCrew().connectionsState).toBe('loaded'));
    await expectQuiet(HOUR_MS);
    expect(connects()).toBe(0);
  });
});

/**
 * Final acceptance NEW-1: after a person's failed Connect, the daemon re-dialled by itself and
 * Crew followed it to "Connected" — but the bar above the channel kept the failed Connect's note,
 * in the transport's own words, with Try again, for at least five minutes. The daemon's message
 * for every SSH failure is its transport record, so the bar never shows it, and the note goes as
 * soon as the connection verifies again, however it came back.
 */
describe('a failed Connect’s note after Crew reconnects by itself (NEW-1)', () => {
  const TRANSPORT_TEXT =
    'Crew SSH failure [ssh_eof; child_before_cleanup=exit_255]: SSH connection closed; reconnect. Submitted operation outcome may be unknown; inspect history before retrying';
  const RAW = /Crew SSH failure|ssh_eof|child_before_cleanup|exit_255|Submitted operation/;
  const bar = () => screen.getAllByTestId('crew-connection-bar')[0];

  function failConnectsWith(code: string) {
    const answer = daemon.state.http;
    daemon.state.http = (path, method, body) => {
      if (path === CONNECT && method === 'POST' && !networkUp)
        throw new CrewHttpError(TRANSPORT_TEXT, 502, code);
      return answer?.(path, method, body);
    };
  }

  it('clears the note once the daemon’s own re-dial verifies, and never shows the transport’s words', async () => {
    saved = { ...connection, status: 'disconnected' };
    failConnectsWith('crew_ssh_unreachable');
    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    networkUp = false;
    await act(async () => {
      await currentCrew().connect({ userInitiated: true });
    });
    expect(currentCrew().error?.source).toBe('connect');
    await waitFor(() =>
      expect(bar()).toHaveTextContent(connectionBarCopy.unreachable('hpc.example.edu'))
    );
    expect(document.body.textContent).not.toMatch(RAW);

    // The network returns and the daemon's own retry gets through; nobody clicks.
    networkUp = true;
    await daemonRedialledAndSaidSo();
    await channelReady();
    expect(currentCrew().status).toBe('connected');

    // The failed Connect's note is gone with its classification, and stays gone.
    expect(currentCrew().error).toBeNull();
    expect(currentCrew().lastConnectFailure).toBeNull();
    expect(bar()).toBeEmptyDOMElement();
    await wait(5 * 60_000);
    expect(bar()).toBeEmptyDOMElement();
    expect(document.body.textContent).not.toMatch(RAW);
    expect(connects()).toBe(1);
  });

  it('says “Can’t connect to …” for any other SSH failure, never the transport record', async () => {
    saved = { ...connection, status: 'disconnected' };
    failConnectsWith('crew_ssh_failed');
    renderCrew();
    await waitFor(() => expect(currentCrew().screen).toBe('offline'));

    networkUp = false;
    await act(async () => {
      await currentCrew().connect({ userInitiated: true });
    });
    await waitFor(() =>
      expect(bar()).toHaveTextContent(connectionBarCopy.cantConnect('hpc.example.edu'))
    );
    expect(document.body.textContent).not.toMatch(RAW);
  });
});

describe('“Reconnecting…” only for a loss that takes a while to decide (Q4-07)', () => {
  it('goes straight to Offline when the saved record answers at once', async () => {
    renderCrew();
    await channelReady();
    const from = renderedStatuses().length;

    dropTheBridge();
    await waitFor(() => expect(currentCrew().status).toBe('offline'));
    await wait(RECONNECTING_AFTER_MS * 2);

    const between = renderedStatuses().slice(from);
    expect(between).not.toContain('reconnecting');
    expect(between).not.toContain('updating');
    expect(currentCrew().reconnecting).toBe(false);
    expect(currentCrew().status).toBe('offline');
  });

  it('says “Reconnecting…” once the decision takes longer than that, and only then', async () => {
    renderCrew();
    await channelReady();
    let answer!: () => void;
    const held = new Promise<void>((resolve) => {
      answer = resolve;
    });
    const respond = daemon.state.http!;
    daemon.state.http = (path, method, body) =>
      path === '/connections' && method === 'GET'
        ? held.then(() => respond(path, method, body))
        : respond(path, method, body);

    dropTheBridge();
    await wait(RECONNECTING_AFTER_MS - 50);
    expect(currentCrew().reconnecting).toBe(false);
    expect(currentCrew().status).toBe('checking');
    await wait(100);
    expect(currentCrew().reconnecting).toBe(true);
    expect(currentCrew().status).toBe('reconnecting');

    await act(async () => {
      answer();
    });
    await waitFor(() => expect(currentCrew().status).toBe('offline'));
    expect(currentCrew().reconnecting).toBe(false);
    expect(connects()).toBe(0);
  });
});
