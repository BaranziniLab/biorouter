import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useEffect, useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewLink } from '../../../api';
import { CrewControllerProvider } from './CrewControllerContext';
import { connection, makeController, secondConnection } from '../sidebar/sidebarTestUtils';
import { WorkspaceSwitcher } from '../sidebar/WorkspaceSwitcher';
import { crewStatusCopy } from './copy';
import { CREW_CHANGED_DEBOUNCE_MS, dispatchCrewChanged } from './useCrewChanges';
import {
  CONNECTIONS_SAFETY_READ_MS,
  resetConnectionMemoryForTests,
  useCrewConnections,
} from './useCrewConnections';

/**
 * The daemon connects and loses workspaces by itself, and says so in the change feed (`link`).
 * Every workspace in the list follows it, the ones that are not open too, and none of it may
 * reach the person as an interruption.
 */

const mocks = vi.hoisted(() => ({
  crewHttp: vi.fn(),
  listed: [] as unknown[],
  toast: Object.assign(vi.fn(), {
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
    loading: vi.fn(),
  }),
}));

vi.mock('../crewApi', async () => {
  const actual = await vi.importActual<typeof import('../crewApi')>('../crewApi');
  return { ...actual, crewHttp: mocks.crewHttp };
});
vi.mock('react-toastify', async () => {
  const actual = await vi.importActual<typeof import('react-toastify')>('react-toastify');
  return { ...actual, toast: mocks.toast };
});

const link = (state: CrewLink['state'], reason: CrewLink['reason'] = null): CrewLink => ({
  state,
  reason,
  since: 1_790_000_000,
  next_try: null,
  background_reads: true,
});
const open = { ...connection, link: link('connected') };
const other = (status: string, its: CrewLink) => ({ ...secondConnection, status, link: its });

const linkChanged = (connectionId: string, revision: number) => ({
  revision,
  truncated: false,
  changes: [
    {
      revision,
      kind: 'link',
      connection_id: connectionId,
      channel_id: null,
      session_id: null,
      run_id: null,
      job_id: null,
    },
  ],
});

const listReads = () =>
  mocks.crewHttp.mock.calls.filter(([path, method]) => path === '/connections' && method === 'GET')
    .length;

/** The saved connections as Crew reads them, under the menu that lists them. */
function Listed() {
  const generation = useRef(0);
  const { connections, connectionId, loadConnections } = useCrewConnections(generation);
  useEffect(() => {
    void loadConnections();
  }, [loadConnections]);
  const selected = connections.find((item) => item.id === connectionId) ?? null;
  return (
    <CrewControllerProvider
      controller={makeController({ connections, connectionId, connection: selected })}
    >
      <WorkspaceSwitcher />
    </CrewControllerProvider>
  );
}

async function openMenu() {
  render(<Listed />);
  await userEvent.click(await screen.findByRole('button', { name: /^Fixture/ }));
  return screen.findByRole('menu');
}
const row = (menu: HTMLElement) =>
  within(menu).getByRole('menuitemradio', { name: /^Imaging core/ });

const Notified = vi.fn();
const electron = { showNotification: vi.fn(), notifyCrewAttention: vi.fn() };

beforeEach(() => {
  vi.clearAllMocks();
  resetConnectionMemoryForTests();
  mocks.listed = [open, other('connected', link('connected'))];
  mocks.crewHttp.mockImplementation(async (path: string) =>
    path === '/connections' ? { connections: mocks.listed } : {}
  );
  vi.stubGlobal('Notification', Notified);
  vi.stubGlobal('electron', electron);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('useCrewConnections and a connection the daemon keeps', () => {
  it('a link change updates a row that is not selected', async () => {
    const menu = await openMenu();
    expect(row(menu)).toHaveAccessibleName(`Imaging core, ${crewStatusCopy.connected}`);

    mocks.listed = [open, other('disconnected', link('reconnecting'))];
    act(() => dispatchCrewChanged(linkChanged('conn-2', 1)));
    await waitFor(() =>
      expect(row(menu)).toHaveAccessibleName(`Imaging core, ${crewStatusCopy.reconnecting}`)
    );

    mocks.listed = [open, other('disconnected', link('needs_you', 'sign_in_needed'))];
    act(() => dispatchCrewChanged(linkChanged('conn-2', 2)));
    await waitFor(() =>
      expect(row(menu)).toHaveAccessibleName(`Imaging core, ${crewStatusCopy.signInNeeded}`)
    );
    // The open workspace is still the open one.
    expect(within(menu).getByRole('menuitemradio', { name: /^Fixture/ })).toBeChecked();
  });

  it('a link change raises no toast or notification', async () => {
    const menu = await openMenu();
    const steps: [string, CrewLink][] = [
      ['disconnected', link('reconnecting')],
      ['disconnected', link('retrying', 'network')],
      ['disconnected', link('needs_you', 'host_key_changed')],
      ['connected', link('connected')],
    ];
    for (const [revision, [status, its]] of steps.entries()) {
      const before = listReads();
      mocks.listed = [{ ...open, status, link: its }, other(status, its)];
      act(() => dispatchCrewChanged(linkChanged('conn-2', revision + 1)));
      await waitFor(() => expect(listReads()).toBeGreaterThan(before));
      await act(
        () => new Promise<void>((resolve) => setTimeout(resolve, CREW_CHANGED_DEBOUNCE_MS))
      );
    }
    expect(row(menu)).toHaveAccessibleName(`Imaging core, ${crewStatusCopy.connected}`);

    expect(mocks.toast).not.toHaveBeenCalled();
    for (const kind of ['success', 'info', 'warning', 'error', 'loading'] as const)
      expect(mocks.toast[kind]).not.toHaveBeenCalled();
    expect(Notified).not.toHaveBeenCalled();
    expect(electron.showNotification).not.toHaveBeenCalled();
    expect(electron.notifyCrewAttention).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('reads the list once a minute in case a change was missed, and never while hidden', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let visibility: 'visible' | 'hidden' = 'visible';
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      get: () => visibility,
    });
    try {
      render(<Listed />);
      await screen.findByRole('button', { name: /^Fixture/ });
      const before = listReads();
      await act(() => vi.advanceTimersByTimeAsync(CONNECTIONS_SAFETY_READ_MS * 3));
      expect(listReads() - before).toBe(3);

      visibility = 'hidden';
      await act(() => vi.advanceTimersByTimeAsync(CONNECTIONS_SAFETY_READ_MS * 3));
      expect(listReads() - before).toBe(3);
    } finally {
      Reflect.deleteProperty(document, 'visibilityState');
    }
  });
});
