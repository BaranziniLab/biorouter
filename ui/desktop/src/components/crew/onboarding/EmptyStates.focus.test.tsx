import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewLink } from '../../../api';
import { CrewHttpError } from '../crewApi';
import {
  channelReady,
  connection,
  currentCrew,
  ids,
  installDaemon,
  mocked,
  renderCrew,
  richMessages,
  tellOfLinkChange,
  type ScriptedDaemon,
} from '../integration/harness';
import { crewObservationCopy } from '../state/copy';
import { installResizeObserverStub } from '../test/crewTestUtils';
import { emptyCopy } from './copy';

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
    saved = linked('needs_you', 'sign_in_needed');
    renderCrew();
    const signIn = await screen.findByRole('button', { name: emptyCopy.signInAction });
    act(() => signIn.focus());
    saved = linked('retrying', 'network');
    tellOfLinkChange(connection.id);
    await screen.findByRole('heading', { name: `Can’t reach ${SERVER}` });
    expect(signIn).not.toBeInTheDocument();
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

describe('the message box, once the channel is back', () => {
  /** Someone types in the channel, and the workspace drops until Crew brings it back by itself. */
  async function typeThenDrop() {
    const view = renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    fireEvent.change(composer, { target: { value: 'half a thought' } });
    drop(linked('reconnecting', 'network'));
    const connect = await screen.findByRole('button', { name: 'Connect now' });
    expect(document.body).toHaveFocus();
    return { view, connect };
  }

  async function comesBack() {
    saved = linked('connected');
    tellOfLinkChange(connection.id);
    return channelReady();
  }

  it('has the keyboard again, at the end of the draft', async () => {
    await typeThenDrop();
    saved = linked('retrying', 'network');
    tellOfLinkChange(connection.id);
    await screen.findByRole('heading', { name: `Can’t reach ${SERVER}` });
    const composer = (await comesBack()) as HTMLTextAreaElement;
    expect(composer).toHaveFocus();
    expect(composer).toHaveValue('half a thought');
    expect(composer.selectionStart).toBe('half a thought'.length);
  });

  it('leaves it to whoever put it somewhere else meanwhile, even for a moment', async () => {
    const { connect } = await typeThenDrop();
    act(() => connect.focus());
    act(() => connect.blur());
    expect(await comesBack()).not.toHaveFocus();
    expect(document.body).toHaveFocus();
  });

  it('gets it back from a title that only held it while Crew connected', async () => {
    await typeThenDrop();
    const title = document.body.appendChild(document.createElement('span'));
    title.tabIndex = -1;
    title.setAttribute('data-crew-focus-hold', '');
    act(() => title.focus());
    title.remove();
    expect(await comesBack()).toHaveFocus();
  });

  it('leaves it where the person has it now', async () => {
    await typeThenDrop();
    const elsewhere = document.body.appendChild(document.createElement('input'));
    // A window that is not in front tells of no focus that moved in it.
    const untold = (event: Event) => event.stopImmediatePropagation();
    window.addEventListener('focusin', untold, true);
    act(() => elsewhere.focus());
    window.removeEventListener('focusin', untold, true);
    await comesBack();
    expect(elsewhere).toHaveFocus();
    elsewhere.remove();
  });

  it('leaves alone text the person selected to copy it', async () => {
    await typeThenDrop();
    const text = document.body.appendChild(document.createElement('p'));
    text.textContent = 'a login name';
    act(() => document.getSelection()!.selectAllChildren(text));
    expect(await comesBack()).not.toHaveFocus();
    expect(document.getSelection()!.toString()).toBe('a login name');
    text.remove();
  });

  it('does not take the rest of a message whose middle went nowhere', async () => {
    const user = userEvent.setup();
    renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    await user.keyboard('We should ');
    drop(linked('reconnecting', 'network'));
    await screen.findByRole('button', { name: 'Connect now' });
    await user.keyboard('not ');
    const back = await comesBack();
    await user.keyboard('delete the old samples{Enter}');
    expect(back).toHaveValue('We should ');
    expect(document.body).toHaveFocus();
    expect(mocked.crewRequest.mock.calls.flat()).not.toContain('message.post');
  });

  it.each([
    ['Enter', '{Enter}'],
    ['Backspace', '{Backspace}'],
    ['a paste', '{Meta>}v{/Meta}'],
  ])('does not take it after %s went nowhere', async (_, keys) => {
    const user = userEvent.setup();
    await typeThenDrop();
    await user.keyboard(keys);
    expect(await comesBack()).not.toHaveFocus();
  });

  it('does not take it after something was pasted with the mouse, which went nowhere', async () => {
    await typeThenDrop();
    fireEvent.paste(document.body);
    expect(await comesBack()).not.toHaveFocus();
  });

  it('sees a key that another part of Biorouter keeps to itself', async () => {
    const { view } = await typeThenDrop();
    const keep = (event: Event) => event.stopPropagation();
    view.container.addEventListener('keydown', keep);
    fireEvent.keyDown(view.container, { key: 'n' });
    view.container.removeEventListener('keydown', keep);
    expect(await comesBack()).not.toHaveFocus();
  });

  it('sees a paste that another part of Biorouter keeps to itself', async () => {
    const { view } = await typeThenDrop();
    const keep = (event: Event) => event.stopPropagation();
    view.container.addEventListener('paste', keep);
    fireEvent.paste(view.container);
    view.container.removeEventListener('paste', keep);
    expect(await comesBack()).not.toHaveFocus();
  });

  it.each(['Meta', 'Shift', 'Control', 'Alt', 'AltGraph', 'CapsLock', 'Fn'])(
    'gets it back after %s, which types nothing by itself',
    async (key) => {
      const user = userEvent.setup();
      await typeThenDrop();
      await user.keyboard(`{${key}}`);
      expect(await comesBack()).toHaveFocus();
    }
  );

  it.each(['inert', 'aria-hidden'])('does not take it under something %s', async (hidden) => {
    const { view } = await typeThenDrop();
    view.container.setAttribute(hidden, 'true');
    saved = linked('connected');
    tellOfLinkChange(connection.id);
    expect(await screen.findByLabelText('Message #general')).not.toHaveFocus();
  });

  it('does not take it for another channel, chosen while the workspace was away', async () => {
    await typeThenDrop();
    act(() => currentCrew().selectChannel(ids.methods));
    saved = linked('connected');
    tellOfLinkChange(connection.id);
    expect(await channelReady('methods')).not.toHaveFocus();
    expect(document.body).toHaveFocus();
  });

  it('does not take it when it did not have it', async () => {
    renderCrew();
    await channelReady();
    drop(linked('reconnecting', 'network'));
    await screen.findByRole('button', { name: 'Connect now' });
    expect(await comesBack()).not.toHaveFocus();
  });

  it('does not take it when the person left Crew and came back to it', async () => {
    renderCrew();
    const composer = await channelReady();
    act(() => composer.focus());
    cleanup();
    renderCrew();
    expect(await channelReady()).not.toHaveFocus();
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
