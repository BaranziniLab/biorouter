import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { sidebarCopy } from '../sidebar/copy';
import { itemLabel, menuKeys } from '../test/menuKeys';
import { CrewControllerProvider } from '../state/CrewControllerContext';
import { connectionUpdateBody } from '../state/useCrewConnections';
import { CrewHttpError } from '../crewApi';
import { confirmCopy, contextCopy, workspaceSettingsCopy as copy } from './copy';
import {
  alice,
  bob,
  connection,
  installResizeObserverStub,
  makeSnapshot,
  renderWithCrew,
  requestsFor,
} from './dialogsTestHarness';
import { WorkspaceSettingsDialog } from './WorkspaceSettingsDialog';

installResizeObserverStub();

// Privacy reads the configured providers for the names they publish for an institution ID, as the
// sidebar chip does (Q2-38, Q3-40). Stable callbacks, as the real context's are.
const config = vi.hoisted(() => {
  const state = { providers: [] as unknown[] };
  return { state, getProviders: async () => state.providers, read: async () => null };
});
vi.mock('../../ConfigContext', async () => {
  const actual = await vi.importActual<typeof import('../../ConfigContext')>('../../ConfigContext');
  return {
    ...actual,
    useConfig: () => ({ getProviders: config.getProviders, read: config.read }),
  };
});

/** A configured provider whose affiliation publishes "UCSF" as the name of `ucsf`. */
const ucsfProvider = {
  name: 'versa_azure',
  is_configured: true,
  affiliation: { kind: 'institutions', institutions: [{ id: 'ucsf', display_name: 'UCSF' }] },
};

afterEach(() => {
  vi.clearAllMocks();
  config.state.providers = [];
});

/**
 * Open a member menu's "Copy for support" submenu the keyboard's way (→ opens it and moves into it)
 * and return it, its one item focused. jsdom has no layout, so Radix's pointer grace area cannot tell
 * a pointer on its way into the submenu from one leaving it; Enter chooses.
 */
async function openSupport(user: ReturnType<typeof userEvent.setup>, menu: HTMLElement) {
  const trigger = within(menu).getByRole('menuitem', { name: copy.copyForSupport });
  expect(trigger).toHaveAttribute('aria-haspopup', 'menu');
  act(() => trigger.focus());
  await user.keyboard('{ArrowRight}');
  await waitFor(() => expect(screen.getAllByRole('menu')).toHaveLength(2));
  const support = screen.getAllByRole('menu')[1];
  await waitFor(() => expect(within(support).getAllByRole('menuitem')[0]).toHaveFocus());
  return support;
}

const DIALOGS_CSS = readFileSync(join(__dirname, 'dialogs.css'), 'utf8').replace(
  /\/\*[\s\S]*?\*\//g,
  ' '
);

/** The declarations of the one rule in `dialogs.css` whose selector is exactly `selector`. */
function cssRule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`(?:^|})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(DIALOGS_CSS)?.[1] ?? '';
}

function renderSettings(
  props: Partial<Parameters<typeof WorkspaceSettingsDialog>[0]> = {},
  options: Parameters<typeof renderWithCrew>[1] = {}
) {
  const onClose = vi.fn();
  const view = renderWithCrew(<WorkspaceSettingsDialog onClose={onClose} {...props} />, options);
  return { ...view, onClose };
}

/**
 * The shared dialog reads the input that opened it (`ui/inputTrail`): a key open keeps Radix's
 * first stop (the selected tab), a pointer open rests on the dialog box (V4-R5-1). The keyboard
 * cases below model a key open.
 */
const keyOpen = () => window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));

describe('WorkspaceSettingsDialog', () => {
  it('opens on the requested tab, titled by the workspace, with Done', async () => {
    keyOpen();
    renderSettings({ tab: 'privacy' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).getByRole('tab', { name: 'Privacy' })).toHaveAttribute(
      'aria-selected',
      'true'
    );
    await waitFor(() => expect(within(dialog).getByRole('tab', { name: 'Privacy' })).toHaveFocus());
    expect(within(dialog).getByRole('button', { name: 'Done' })).toBeInTheDocument();
    // Agent access is a slot: without content from the access area it is not offered.
    expect(within(dialog).queryByRole('tab', { name: 'Agent access' })).toBeNull();
  });

  /**
   * UXN-13: the popover says which models may read the workspace, "Only private and UCSF-approved
   * models can read chen-lab.", and the Privacy tab, where "Privacy…" leads, did not.
   */
  it('says on the Privacy tab which models may read the workspace, as the popover does', async () => {
    renderSettings({ tab: 'privacy' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const readers = dialog.querySelector('[data-crew-privacy-readers]');
    expect(readers).not.toBeNull();
    expect(readers?.textContent).toMatch(
      /^Only private (and \S+-approved )?models can read lab\.$/
    );
  });

  it('renders the Agent access slot it is given', async () => {
    renderSettings({ tab: 'agent-access', agentAccess: <p>agent access fixture</p> });
    expect(await screen.findByText('agent access fixture')).toBeInTheDocument();
  });

  it('names the host and the server on General', async () => {
    renderSettings();
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(dialog).toHaveTextContent('Hosted by');
    expect(dialog).toHaveTextContent('Alice Chen (@alice)');
    expect(dialog).toHaveTextContent('hpc.example.edu');
    // Rename appears only where the broker speaks the S2 naming rules.
    expect(within(dialog).queryByRole('button', { name: 'Rename…' })).toBeNull();
  });

  it('names the server as the person does, with its address to copy (QA Q3-39)', async () => {
    const labelled = {
      ...connection,
      ssh_target: 'crew_alice@52.33.141.141',
      server_label: 'lab-server',
    };
    renderSettings({}, { connections: [labelled] });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const general = within(dialog).getByRole('tabpanel', { name: 'General' });
    expect(general).toHaveTextContent('lab-server·52.33.141.141');
    const copyAddress = within(general).getByRole('button', {
      name: `Copy ${copy.serverAddress}`,
    });
    expect(copyAddress).toBeInTheDocument();
  });

  it('shows only the address, to copy, when no alias names the server', async () => {
    renderSettings();
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const general = within(dialog).getByRole('tabpanel', { name: 'General' });
    expect(general).toHaveTextContent('hpc.example.edu');
    expect(general.textContent).not.toContain('·');
    expect(
      within(general).getByRole('button', { name: `Copy ${copy.serverAddress}` })
    ).toBeInTheDocument();
  });

  it('offers Rename to the host when the broker projects name handles', async () => {
    const snapshot = makeSnapshot();
    snapshot.teams[0].handle = 'analysis-lab';
    const { crew } = renderSettings({}, { snapshot });
    fireEvent.click(await screen.findByRole('button', { name: 'Rename…' }));
    expect(crew.current().ui.dialog).toEqual({
      kind: 'rename',
      target: 'workspace',
      targetId: 'workspace-1',
    });
  });

  it('offers Rename in a new workspace with no teams when the broker says it speaks the rules', async () => {
    const snapshot = makeSnapshot({ teams: [], channels: [] });
    const onClose = vi.fn();
    const { crew } = renderWithCrew(
      (fake) => (
        <CrewControllerProvider controller={{ ...fake, capabilities: ['unique_names_v1'] }}>
          <WorkspaceSettingsDialog onClose={onClose} />
        </CrewControllerProvider>
      ),
      { snapshot }
    );
    fireEvent.click(await screen.findByRole('button', { name: 'Rename…' }));
    expect(crew.current().ui.dialog).toEqual({
      kind: 'rename',
      target: 'workspace',
      targetId: 'workspace-1',
    });
  });

  it('does not offer Rename when the broker says it lacks the rules, whatever it projects', async () => {
    const snapshot = makeSnapshot();
    snapshot.teams[0].handle = 'analysis-lab';
    renderWithCrew(
      (fake) => (
        <CrewControllerProvider controller={{ ...fake, capabilities: ['join_v1'] }}>
          <WorkspaceSettingsDialog onClose={vi.fn()} />
        </CrewControllerProvider>
      ),
      { snapshot }
    );
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).queryByRole('button', { name: 'Rename…' })).toBeNull();
  });

  it('lists members by name with a row menu to copy and, for the host, remove', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const { crew } = renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(dialog).toHaveTextContent('Bob Lee');
    expect(dialog).not.toHaveTextContent(bob.id);

    await user.click(within(dialog).getByRole('button', { name: 'Bob Lee (@bob) options' }));
    // A machine ID is behind "Copy for support", never among the everyday items (QA Q3-26).
    expect(screen.queryByRole('menuitem', { name: 'Copy person ID' })).toBeNull();
    const support = await openSupport(user, await screen.findByRole('menu'));
    expect(within(support).getByRole('menuitem', { name: 'Copy person ID' })).toHaveFocus();
    await user.keyboard('{Enter}');
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(bob.id));
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull(), { timeout: 2000 });

    await user.click(within(dialog).getByRole('button', { name: 'Bob Lee (@bob) options' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Remove from lab…' }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.removePerson.title('Bob Lee (@bob)', 'lab'),
    });
    expect(within(confirm).getByLabelText('Type bob to confirm')).toBeInTheDocument();
    expect(requestsFor(crew, 'enrollment.revoke')).toEqual([]);
  });

  it('does not offer the host a way to remove themselves or the host', async () => {
    const user = userEvent.setup();
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    await user.click(within(dialog).getByRole('button', { name: 'Alice Chen (@alice) options' }));
    expect(await screen.findByRole('menuitem', { name: 'Copy username' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Remove from lab…' })).toBeNull();
  });

  it('shows waiting joiners to the host, with Let in and an inline cancel', async () => {
    const snapshot = makeSnapshot({
      pending_joins: [{ username: 'eve', full_name: 'Eve Park', mismatched_attempts: 1 }],
    });
    const { crew } = renderSettings({ tab: 'people' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(dialog).toHaveTextContent('@eve · Eve Park (name on the server account)');
    expect(within(dialog).getByText(copy.otherDevice('eve'))).toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel @eve’s invitation' }));
    expect(within(dialog).getByText(copy.cancelInvitationConfirm('eve'))).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: copy.keepInvitation })).toHaveFocus();
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel invitation' }));
    });
    await waitFor(() =>
      expect(requestsFor(crew, 'enrollment.cancel')).toEqual([{ username: 'eve' }])
    );

    fireEvent.click(within(dialog).getByRole('button', { name: 'Let @eve in' }));
    expect(crew.current().ui.dialog).toEqual({ kind: 'let-in', username: 'eve' });
  });

  it('shows an expired join as expired, to invite again, never to let in', async () => {
    const snapshot = makeSnapshot({
      pending_joins: [{ username: 'eve', full_name: 'Eve Park', approved: true, expired: true }],
    });
    const { crew } = renderSettings({ tab: 'people' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(dialog).toHaveTextContent('@eve · Eve Park (name on the server account)');
    expect(dialog).toHaveTextContent(
      `${sidebarCopy.waiting.expired} ${sidebarCopy.waiting.separator} ${sidebarCopy.waiting.inviteAgain}`
    );
    expect(within(dialog).queryByRole('button', { name: 'Let @eve in' })).toBeNull();
    expect(within(dialog).queryByRole('button', { name: 'Cancel @eve’s invitation' })).toBeNull();

    fireEvent.click(within(dialog).getByRole('button', { name: 'Invite @eve again' }));
    expect(crew.current().ui.dialog).toEqual({ kind: 'invite-people' });
  });

  it('shows a member neither waiting joiners nor host controls', async () => {
    const snapshot = makeSnapshot({
      actor: bob,
      pending_joins: [{ username: 'eve' }],
    });
    renderSettings({ tab: 'privacy' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).queryByRole('button', { name: copy.allowPublic })).toBeNull();
    // Names what "this" was (QA Q4-39).
    expect(within(dialog).getAllByText(copy.hostOnly('lab')).length).toBeGreaterThan(0);
    expect(copy.hostOnly('lab')).toBe('Only the host can change lab’s privacy.');
    fireEvent.mouseDown(within(dialog).getByRole('tab', { name: 'People' }));
    fireEvent.click(within(dialog).getByRole('tab', { name: 'People' }));
    await waitFor(() => expect(dialog).toHaveTextContent('Members'));
    expect(dialog).not.toHaveTextContent('Waiting to join');
    expect(within(dialog).queryByRole('button', { name: copy.invite })).toBeNull();
    // UXN-5: where the host sees Invite people…, the member is told who invites, by name.
    expect(
      within(dialog).getByText('Only the host, Alice Chen (@alice), can invite new people.')
    ).toBeInTheDocument();
  });

  /**
   * SF2-N7: the dialog stays open through the reconnect its own privacy change causes, and that
   * reconnect's `clear: true` end drops the last verified copy too. Drawn from no snapshot, the
   * directory names nobody as the host: the host lost the Workspace row and read "Only the host can
   * change … privacy.", "No one else has joined … yet." and "Only the host can invite new people."
   */
  it('says Checking… where the snapshot decides while there is none, in neither side’s words', async () => {
    renderSettings({ tab: 'privacy' }, { snapshot: null });
    // Titled by the saved connection's name meanwhile: the S2 name is the snapshot's.
    const dialog = await screen.findByRole('dialog', { name: 'Fixture settings' });
    const [general, people, privacy] = Array.from(
      dialog.querySelectorAll<HTMLElement>('.crew-settings-panel')
    );

    // Nothing either a host or a member would read, on any tab.
    for (const words of [
      /Only the host/,
      /can invite new people/,
      /No one else has joined/,
      /Not set/,
      /Private for everyone|Allows Public/,
      /your connection’s only|the workspace’s/,
    ])
      expect(dialog.textContent).not.toMatch(words);
    for (const control of [
      copy.invite,
      copy.allowPublic,
      copy.makePrivateForEveryone,
      copy.setInstitution('ucsf'),
      copy.rename,
    ])
      expect(within(dialog).queryByRole('button', { name: control, hidden: true })).toBeNull();

    // General: the server is the saved connection's and stays; who hosts is the snapshot's.
    expect(general).toHaveTextContent(`${copy.hostedBy}${copy.checking}`);
    expect(general).toHaveTextContent('hpc.example.edu');
    // People: who is in, who waits and who invites are all the snapshot's.
    expect(people).toHaveTextContent(copy.checkingPeople('Fixture'));
    expect(people).not.toHaveTextContent(copy.members);
    // Privacy: this connection is the saved record, drawn as it is; the workspace's own mode and
    // institution are the snapshot's.
    expect(privacy.querySelector('[data-crew-privacy-badge="private"]')).not.toBeNull();
    expect(privacy).toHaveTextContent(`${copy.workspace}${copy.checking}`);
    expect(privacy).toHaveTextContent(`${copy.institution}${copy.checking}`);
    expect(privacy.querySelector('[data-crew-privacy-readers]')).toBeNull();
    expect(dialog.querySelector('.crew-settings-panels')).toHaveAttribute('aria-busy', 'true');
  });

  it('keeps the host’s People tab to Invite people…, with no line saying who may invite', async () => {
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).getByRole('button', { name: copy.invite })).toBeInTheDocument();
    expect(within(dialog).queryByText(/can invite new people/)).toBeNull();
  });

  it('asks for the workspace name before allowing Public, from the Privacy tab', async () => {
    const { crew } = renderSettings({ tab: 'privacy' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(dialog).toHaveTextContent(copy.privateForEveryone);
    fireEvent.click(within(dialog).getByRole('button', { name: copy.allowPublic }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.allowWorkspacePublic.title('lab'),
    });
    fireEvent.click(within(confirm).getByRole('button', { name: 'Cancel' }));
    await waitFor(() =>
      expect(
        screen.queryByRole('alertdialog', { name: confirmCopy.allowWorkspacePublic.title('lab') })
      ).toBeNull()
    );
    // Cancel returns to the settings, having sent nothing.
    expect(screen.getByRole('dialog', { name: 'lab settings' })).toBeInTheDocument();
    expect(requestsFor(crew, 'policy.set')).toEqual([]);
  });

  it('makes the connection public only through the typed confirmation', async () => {
    const snapshot = makeSnapshot();
    snapshot.workspace.mode = 'public';
    const { crew } = renderSettings({ tab: 'privacy' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    fireEvent.click(within(dialog).getByRole('button', { name: copy.makePublic }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.makeConnectionPublic.title('lab'),
    });
    expect(crew.updateConnection).not.toHaveBeenCalled();
    fireEvent.change(within(confirm).getByLabelText('Type lab to confirm'), {
      target: { value: 'lab' },
    });
    await act(async () => {
      fireEvent.click(within(confirm).getByRole('button', { name: 'Make public' }));
    });
    await waitFor(() =>
      expect(crew.updateConnection).toHaveBeenCalledWith(connection.id, {
        ...connectionUpdateBody(connection),
        mode: 'public',
      })
    );
  });

  it('makes a public connection private in one click, or asks for the institution first', async () => {
    const publicConnection = { ...connection, mode: 'public' as const };
    const one = renderSettings({ tab: 'privacy' }, { connections: [publicConnection] });
    fireEvent.click(await screen.findByRole('button', { name: copy.makePrivate }));
    await waitFor(() =>
      expect(one.crew.updateConnection).toHaveBeenCalledWith(connection.id, {
        ...connectionUpdateBody(publicConnection),
        mode: 'private',
      })
    );
    one.unmount();

    const bare = { ...publicConnection, institution_id: null };
    const two = renderSettings({ tab: 'privacy' }, { connections: [bare] });
    fireEvent.click(await screen.findByRole('button', { name: copy.makePrivate }));
    const ask = await screen.findByRole('dialog', { name: 'Make your lab connection private' });
    expect(two.crew.updateConnection).not.toHaveBeenCalled();
    const institution = within(ask).getByPlaceholderText('For example, ucsf or sdsc');
    fireEvent.change(institution, { target: { value: 'sdsc' } });
    await act(async () => {
      fireEvent.click(within(ask).getByRole('button', { name: 'Make private' }));
    });
    await waitFor(() =>
      expect(two.crew.updateConnection).toHaveBeenCalledWith(connection.id, {
        ...connectionUpdateBody(bare),
        mode: 'private',
        institution_id: 'sdsc',
      })
    );
  });

  it('offers to set the workspace institution from the connection, with its permanent confirmation', async () => {
    const snapshot = makeSnapshot();
    snapshot.workspace.institution_id = null;
    const { crew } = renderSettings({ tab: 'privacy' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    // SF-F10: the institution in force, as the status-row popover names it: the connection's
    // alone, saying so, never "Not set" here beside the popover's "ucsf".
    const institutionRow = within(dialog).getByText(copy.institution).parentElement!;
    expect(institutionRow).toHaveTextContent(
      `ucsf (${sidebarCopy.privacy.values.institutionFrom.connection})`
    );
    expect(institutionRow).not.toHaveTextContent(copy.notSet);
    fireEvent.click(within(dialog).getByRole('button', { name: 'Set institution to ucsf…' }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.setInstitution.title('lab', 'ucsf'),
    });
    await act(async () => {
      fireEvent.click(within(confirm).getByRole('button', { name: 'Set ucsf permanently' }));
    });
    await waitFor(() =>
      expect(requestsFor(crew, 'policy.set')).toEqual([{ mode: 'private', institution_id: 'ucsf' }])
    );
  });

  // M18: People said nothing about who is connected.
  it('marks who is online in People where the broker says, and no one where it does not', async () => {
    const view = renderSettings(
      { tab: 'people' },
      { snapshot: makeSnapshot({ online_principal_ids: [bob.id] }) }
    );
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const marks = dialog.querySelectorAll('[data-crew-online]');
    expect(marks).toHaveLength(1);
    expect(marks[0].closest('li')).toHaveTextContent('Bob Lee');
    expect(marks[0]).toHaveTextContent('Online');
    view.unmount();

    renderSettings({ tab: 'people' });
    const older = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(older.querySelector('[data-crew-online]')).toBeNull();
  });

  it('tells the host how full the workspace is, and from 80% what happens at the end (W2-UIW-20)', async () => {
    const MIB = 1024 * 1024;
    const usage = (state: number) => ({
      state_bytes: state,
      state_limit: 16 * MIB,
      state_admin_headroom: MIB,
      journal_bytes: 0,
      journal_limit: 1024 * MIB,
      journal_admin_headroom: 16 * MIB,
    });
    const at = async (state: number, actor: typeof alice | typeof bob = alice) => {
      const view = renderSettings({}, { snapshot: makeSnapshot({ actor, usage: usage(state) }) });
      const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
      return { view, dialog };
    };

    // Below 80%: the number, and no warning.
    let { view, dialog } = await at(3 * MIB);
    expect(dialog.querySelector('[data-crew-settings-storage]')).toHaveTextContent('20% full');
    expect(dialog.querySelector('[data-crew-settings-storage-note]')).toBeNull();
    view.unmount();

    ({ view, dialog } = await at(Math.ceil(15 * MIB * 0.82)));
    expect(dialog.querySelector('[data-crew-settings-storage]')).toHaveTextContent('82% full');
    expect(dialog.querySelector('[data-crew-settings-storage-note]')).toHaveTextContent(
      'lab is 82% full.'
    );
    // What still works once full is the note's info tip (owner, 2026-11-13).
    expect(within(dialog).getByTestId('crew-settings-storage-help')).toHaveAccessibleDescription(
      'When it’s full, only removing people and privacy changes will work; start a new workspace to keep posting.'
    );
    view.unmount();

    ({ view, dialog } = await at(15 * MIB + 1));
    expect(dialog.querySelector('[data-crew-settings-storage]')).toHaveTextContent('Full');
    expect(dialog.querySelector('[data-crew-settings-storage-note]')).toHaveTextContent(
      'lab is full.'
    );
    expect(within(dialog).getByTestId('crew-settings-storage-help')).toHaveAccessibleDescription(
      'Only removing people and privacy changes work now; start a new workspace to keep posting.'
    );
    view.unmount();

    // A member is never told, even were their snapshot to carry usage; nor is anyone on a broker
    // that sends none.
    ({ view, dialog } = await at(15 * MIB, bob));
    expect(dialog.querySelector('[data-crew-settings-storage]')).toBeNull();
    expect(dialog).not.toHaveTextContent('Storage');
    view.unmount();
    renderSettings();
    const older = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(older.querySelector('[data-crew-settings-storage]')).toBeNull();
  });

  it('names its tab list and lets Shift+Tab leave it instead of looping on the tab', async () => {
    const user = userEvent.setup();
    keyOpen();
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).getByRole('tablist', { name: copy.tabsLabel })).toBeInTheDocument();
    const people = within(dialog).getByRole('tab', { name: 'People' });
    await waitFor(() => expect(people).toHaveFocus());

    // Nothing in the dialog comes before the tab list, so backward wraps to its last control.
    await user.keyboard('{Shift>}{Tab}{/Shift}');
    expect(within(dialog).getByRole('button', { name: 'Close' })).toHaveFocus();
    // …and on backward through the dialog's controls, not back onto the same tab.
    await user.keyboard('{Shift>}{Tab}{/Shift}');
    expect(within(dialog).getByRole('button', { name: 'Done' })).toHaveFocus();
  });

  it('keeps every tab of its own mounted, so its height is the tallest one’s', async () => {
    renderSettings({ tab: 'general' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const panels = dialog.querySelectorAll('.crew-settings-panel');
    expect(panels).toHaveLength(3);
    const inactive = Array.from(panels).filter(
      (panel) => panel.getAttribute('data-state') === 'inactive'
    );
    expect(inactive).toHaveLength(2);
    // Out of the tab order and the accessibility tree, not merely unseen.
    for (const panel of inactive) {
      expect(panel).toHaveAttribute('aria-hidden', 'true');
      expect(panel).toHaveAttribute('inert');
    }
    expect(within(dialog).queryByRole('button', { name: copy.invite })).toBeNull();
    expect(within(dialog).getAllByRole('tabpanel')).toHaveLength(1);
  });

  it('sorts people without a chosen name by it, never by the "@" in front (QA Q4-32)', async () => {
    const named = { id: 'person-aaron', uid: 1010, username: 'zz_park', nickname: 'Aaron Park' };
    const unnamed = (username: string, uid: number) => ({
      id: `person-${username}`,
      uid,
      username,
      nickname: username,
    });
    const snapshot = makeSnapshot({
      actor: bob,
      principals: [
        unnamed('crew_frank', 1011),
        named,
        bob,
        { id: 'person-erin', uid: 1012, username: 'crew_erin', nickname: 'Erin Wu' },
        unnamed('crew_dave', 1013),
        alice,
      ],
    });
    renderSettings({ tab: 'people' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const rows = within(dialog)
      .getAllByRole('button', { name: / options$/ })
      .map((button) => button.getAttribute('aria-label'));
    // Host, you, then by the name each row shows — "@crew_dave" files under c, not before "A".
    expect(rows).toEqual([
      'Alice Chen (@alice) options',
      'Bob Lee (@bob) options',
      'Aaron Park (@zz_park) options',
      '@crew_dave options',
      '@crew_frank options',
      'Erin Wu (@crew_erin) options',
    ]);
  });

  it('lists the host first, then you, then everyone else alphabetically', async () => {
    const zed = { id: 'person-zed', uid: 1009, username: 'zed', nickname: 'Aaron Zed' };
    const snapshot = makeSnapshot({
      actor: bob,
      principals: [
        { id: 'person-dan', uid: 1003, username: 'dan', nickname: 'Dan Wu' },
        bob,
        zed,
        { id: 'person-carol', uid: 1002, username: 'carol', nickname: 'Carol Diaz' },
        alice,
      ],
    });
    renderSettings({ tab: 'people' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const rows = within(dialog)
      .getAllByRole('button', { name: / options$/ })
      .map((button) => button.getAttribute('aria-label'));
    expect(rows).toEqual([
      'Alice Chen (@alice) options',
      'Bob Lee (@bob) options',
      'Aaron Zed (@zed) options',
      'Carol Diaz (@carol) options',
      'Dan Wu (@dan) options',
    ]);
  });

  it('returns focus to the row menu’s trigger when a confirmation opened from it is cancelled', async () => {
    const user = userEvent.setup();
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const trigger = within(dialog).getByRole('button', { name: 'Bob Lee (@bob) options' });
    await user.click(trigger);
    await user.click(await screen.findByRole('menuitem', { name: 'Remove from lab…' }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.removePerson.title('Bob Lee (@bob)', 'lab'),
    });
    await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it('tells the host to add an institution to the connection first', async () => {
    const snapshot = makeSnapshot();
    snapshot.workspace.institution_id = null;
    renderSettings(
      { tab: 'privacy' },
      { snapshot, connections: [{ ...connection, institution_id: null }] }
    );
    expect(await screen.findByText(copy.institutionNeedsConnection)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Set institution to/ })).toBeNull();
    expect(alice.id).toBe('person-alice');
  });
});

describe('WorkspaceSettingsDialog, one vocabulary (QA Q2-29, Q2-66, Q2-69)', () => {
  /** The access area's content as it really comes: a section headed by the tab's own name. */
  function AgentAccessFixture() {
    return (
      <section aria-labelledby="access-heading">
        <h3 id="access-heading">Agent access</h3>
        <p>agent access rows</p>
      </section>
    );
  }

  /** The caps labels a panel draws, in order. */
  const capsLabels = (panel: HTMLElement) =>
    Array.from(panel.querySelectorAll('.text-caps')).map((node) => node.textContent);

  it('opens no tab with a label repeating its name; MEMBERS is a section label (QA Q3-40)', async () => {
    const user = userEvent.setup();
    renderSettings({ tab: 'general', agentAccess: <AgentAccessFixture /> });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    // General's one label divides it: its everyday rows, then removing or deleting (OW-5).
    const expected: Record<string, string[]> = {
      General: [copy.dangerZone],
      People: [copy.members],
      Privacy: [],
      'Agent access': [],
    };
    for (const [tab, labels] of Object.entries(expected)) {
      await user.click(within(dialog).getByRole('tab', { name: tab }));
      const panel = within(dialog).getByRole('tabpanel');
      expect(capsLabels(panel)).toEqual(labels);
      for (const name of Object.values(copy.tabs)) {
        expect(within(panel).queryByRole('heading', { name })).toBeNull();
      }
    }
    // The access area's own heading repeats the tab's name: its panel is marked for the rule that
    // hides it there, and that rule is read at the source (jsdom applies no stylesheet).
    const access = within(dialog).getByRole('tabpanel');
    expect(access).toHaveAttribute('data-crew-tab', 'agent-access');
    const css = DIALOGS_CSS;
    const hide =
      /\.crew-settings-panel\[data-crew-tab='agent-access'\]\s*>\s*\[aria-labelledby\]\s*>\s*:first-child\s*\{([^}]*)\}/.exec(
        css
      );
    expect(hide?.[1]).toMatch(/display:\s*none;/);
    // That selector reaches exactly the access area's heading, and nothing of ours.
    expect(access.querySelectorAll(':scope > [aria-labelledby] > :first-child')).toHaveLength(1);
    expect(access.querySelector(':scope > [aria-labelledby] > :first-child')).toHaveTextContent(
      'Agent access'
    );
    // It still names the section.
    expect(within(access).getByRole('region', { name: 'Agent access' })).toBeInTheDocument();
  });

  it('makes the People rows a list, one item per person', async () => {
    renderSettings(
      { tab: 'people' },
      { snapshot: makeSnapshot({ pending_joins: [{ username: 'eve' }] }) }
    );
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const members = within(dialog).getByRole('region', { name: copy.members });
    const list = within(members).getByRole('list');
    expect(within(list).getAllByRole('listitem')).toHaveLength(makeSnapshot().principals.length);
    const waiting = within(dialog).getByRole('region', { name: copy.waiting });
    expect(within(within(waiting).getByRole('list')).getAllByRole('listitem')).toHaveLength(1);
  });

  it('names the connection-only action as the popover does, with the popover’s one line', async () => {
    const snapshot = makeSnapshot();
    snapshot.workspace.mode = 'public';
    renderSettings({ tab: 'privacy' }, { snapshot });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const button = within(dialog).getByRole('button', { name: 'Make my connection public…' });
    const effect = sidebarCopy.privacy.makePublicEffect('lab', 'public');
    expect(button).toHaveAccessibleDescription(effect);
    // AG-F17: under the row whose button it describes, not after the list under Institution.
    const row = button.closest('.crew-settings-row') as HTMLElement;
    expect(row).toHaveTextContent(copy.yourConnection);
    expect(within(row).getByText(effect)).toBeInTheDocument();
    const institutionRow = within(dialog).getByText(copy.institution).closest('.crew-settings-row');
    expect(institutionRow).not.toHaveTextContent(effect);
  });

  it('offers no downgrade in a workspace that is Private for everyone, as the popover (QA Q4-39)', async () => {
    // The default fixture's workspace is Private for everyone, and the connection is Private.
    for (const actor of [alice, bob]) {
      const view = renderSettings({ tab: 'privacy' }, { snapshot: makeSnapshot({ actor }) });
      const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
      expect(dialog).toHaveTextContent(copy.privateForEveryone);
      // A control that changes nothing, and the line saying so, are both gone.
      expect(within(dialog).queryByRole('button', { name: copy.makePublic })).toBeNull();
      expect(dialog).not.toHaveTextContent(sidebarCopy.privacy.makePublicEffect('lab', 'private'));
      expect(dialog.textContent).not.toMatch(/stay the same|change this\./);
      view.unmount();
    }
  });

  it('rings the focused Host badge outside the chip, where its fill cannot cover it (QA Q4-40)', async () => {
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const trigger = within(dialog).getByText(copy.host).parentElement as HTMLElement;
    expect(trigger).toHaveClass('crew-settings-host-badge');
    // jsdom loads no stylesheet: the rule is read at the source.
    const ring = cssRule('.crew-settings-host-badge:focus-visible');
    expect(ring).toMatch(/outline:\s*2px solid var\(--ring\);/);
    expect(ring).toMatch(/outline-offset:\s*2px;/);
    // Not an inset shadow, which the chip's own background paints over.
    expect(ring).not.toMatch(/box-shadow:\s*inset/);
  });

  it('says what the Host badge means, on hover and to the keyboard', async () => {
    const user = userEvent.setup();
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const badge = within(dialog).getByText(copy.host);
    const trigger = badge.parentElement as HTMLElement;
    expect(trigger).toHaveAttribute('tabindex', '0');
    await user.hover(trigger);
    expect(await screen.findByRole('tooltip')).toHaveTextContent(
      'Workspace host: runs lab on the server'
    );
    expect(copy.hostTooltip('lab')).toBe('Workspace host: runs lab on the server');
  });
});

describe('WorkspaceSettingsDialog, the seams (QA Q3-40, Q3-26, Q3-33)', () => {
  it('divides its rows with a straight hairline, not a border that curls at the corners (QA Q4-25)', async () => {
    renderSettings(
      { tab: 'people' },
      { snapshot: makeSnapshot({ pending_joins: [{ username: 'eve' }] }) }
    );
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    // Every row of every tab: General's and Privacy's label rows, members, waiting joiners.
    const rows = dialog.querySelectorAll('.biorouter-settings-row');
    expect(rows.length).toBeGreaterThan(5);
    for (const row of Array.from(rows)) expect(row).toHaveClass('crew-settings-row');

    // jsdom loads no stylesheet: the rules are read at the source. The rounded row loses its
    // bottom border, keeping its room, and draws the divider as a straight inset line.
    const row = cssRule('.crew-settings-panel .crew-settings-row');
    expect(row).toMatch(/border-bottom-width:\s*0;/);
    expect(row).toMatch(/margin-bottom:\s*1px;/);
    const line = cssRule('.crew-settings-panel .crew-settings-row::after');
    expect(line).toMatch(/position:\s*absolute;/);
    expect(line).toMatch(/inset-inline:\s*8px;/);
    // A border, which forced colours still draw; they drop background colours.
    expect(line).toMatch(/border-top:\s*1px solid var\(--border-subtle\);/);
    expect(line).not.toMatch(/background/);
    expect(line).not.toMatch(/border-radius/);
    expect(cssRule('.crew-settings-panel .crew-settings-row:last-child::after')).toMatch(
      /content:\s*none;/
    );
  });

  it('shows the institution as the sidebar does, and the connection as one badge', async () => {
    config.state.providers = [ucsfProvider];
    renderSettings({ tab: 'privacy' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const panel = within(dialog).getByRole('tabpanel', { name: 'Privacy' });
    // Read-only, in its display form: never "ucsf" beside the sidebar's "UCSF".
    const badge = await waitFor(() => {
      const found = panel.querySelector('[data-crew-privacy-badge]');
      expect(found).toHaveTextContent('Private · UCSF');
      return found!;
    });
    // One piece: the institution inside the badge, not a second chip beside it.
    expect(badge).toHaveClass('crew-settings-privacy-badge');
    expect(within(badge as HTMLElement).getByTestId('privacy-badge')).toBeInTheDocument();
    const institutionRow = within(panel).getByText(copy.institution).parentElement!;
    expect(institutionRow).toHaveTextContent('UCSF');
    expect(institutionRow.textContent).not.toContain('ucsf');
    expect(cssRule('.crew-settings-privacy-badge')).toMatch(
      /background-color:\s*var\(--background-muted\)/
    );
  });

  it('keeps the raw ID on the control that writes it', async () => {
    config.state.providers = [ucsfProvider];
    const snapshot = makeSnapshot();
    snapshot.workspace.institution_id = null;
    renderSettings({ tab: 'privacy' }, { snapshot });
    expect(
      await screen.findByRole('button', { name: copy.setInstitution('ucsf') })
    ).toBeInTheDocument();
  });

  it('puts machine IDs, and only they, in a "Copy for support" submenu, last', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    await user.click(within(dialog).getByRole('button', { name: 'Bob Lee (@bob) options' }));
    const menu = await screen.findByRole('menu');
    const items = Array.from(menu.querySelectorAll('[role="menuitem"], [role="separator"]')).map(
      (node) => (node.getAttribute('role') === 'separator' ? '—' : itemLabel(node))
    );
    expect(items).toEqual(['Copy username', '—', 'Remove from lab…', '—', copy.copyForSupport]);
    expect(menuKeys(menu).map(([, key]) => key)).toEqual(['C', 'Backspace', 'O']);

    const support = await openSupport(user, menu);
    expect(menuKeys(support)).toEqual([['Copy person ID', 'I']]);
    await user.keyboard('{Enter}');
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(bob.id));
    // "Copied" holds in the item until the menu goes, as in the message menu.
    expect(await within(support).findByRole('menuitem', { name: 'Copied' })).toHaveAttribute(
      'data-crew-copy-state',
      'copied'
    );
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull(), { timeout: 2000 });
  });

  it('opens a member menu beside its ⋯, inside the dialog’s body, never over Done', async () => {
    const user = userEvent.setup();
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    await user.click(within(dialog).getByRole('button', { name: 'Dan Wu (@dan) options' }));
    const menu = await screen.findByRole('menu');
    expect(menu).toHaveAttribute('data-side', 'left');
    // The collision boundary is the dialog's scrolling body, which the footer is outside.
    const body = dialog.querySelector('.crew-settings-body');
    expect(body).not.toBeNull();
    expect(body!.contains(within(dialog).getByRole('button', { name: 'Done' }))).toBe(false);
  });

  it('hides a member’s ⋯ at rest and shows it on hover, focus and while open', async () => {
    renderSettings({ tab: 'people' });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    const trigger = within(dialog).getByRole('button', { name: 'Bob Lee (@bob) options' });
    const hook = trigger.closest('[data-row-action]');
    expect(hook).not.toBeNull();
    expect(hook!.closest('li')).toHaveClass('crew-settings-member');
    // jsdom applies no stylesheet: the rules are read at the source.
    expect(cssRule('.crew-settings-member [data-row-action]')).toMatch(/opacity:\s*0;/);
    expect(
      cssRule(
        ".crew-settings-member:is(:hover, :focus-within) [data-row-action],\n.crew-settings-member [data-row-action]:has([data-state='open'])"
      )
    ).toMatch(/opacity:\s*1;/);
  });

  it('swaps tab panels without painting two at once, and rings a focused panel inside its padding', () => {
    // The outgoing panel hides at once; the incoming one fades.
    const inactive = cssRule(".crew-settings-panel[data-state='inactive']");
    expect(inactive).toMatch(/visibility:\s*hidden;/);
    expect(inactive).toMatch(/transition:\s*visibility 0s,\s*opacity 0s;/);
    const panel = cssRule('.crew-settings-panel');
    expect(panel).toMatch(/transition:\s*opacity var\(--dur-fast\) var\(--ease-out\);/);
    // The shared TabsContent's enter animation, whose duration also held `visibility`, is off.
    expect(panel).toMatch(/animation:\s*none;/);
    expect(panel).toMatch(/padding:\s*6px;/);
    expect(cssRule('.crew-settings-panel:focus-visible')).toMatch(
      /outline:\s*2px solid var\(--ring\);\s*outline-offset:\s*-2px;/
    );
    expect(DIALOGS_CSS).toMatch(
      /@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.crew-settings-panel\s*\{\s*transition:\s*none;/
    );
  });
});

describe('WorkspaceSettingsDialog: governance, context and deletion (OW-1, OW-5, OW-8)', () => {
  const asBob = (overrides: Parameters<typeof makeSnapshot>[0] = {}) =>
    makeSnapshot({ actor: bob, ...overrides });
  const governed = (snapshot = makeSnapshot(), governance: 'open' | 'managed' = 'open') => ({
    ...snapshot,
    workspace: { ...snapshot.workspace, governance },
  });
  const withContext = (snapshot = makeSnapshot()) => ({
    ...snapshot,
    context: { text: '# leo\n', revision: 3, updated_by: alice.id, updated_at: 1_790_000_000 },
  });
  const contextTab = async () => {
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    return within(dialog).getByRole('tabpanel');
  };

  it('lets the host choose who manages, at once, and keeps the dialog open', async () => {
    const { crew, onClose } = renderSettings({}, { capabilities: ['open_governance_v1'] });
    const group = await screen.findByRole('radiogroup', { name: copy.governance.label });
    const managed = within(group).getByRole('radio', { name: new RegExp(copy.governance.managed) });
    // A workspace from before governance reads as managed: today's rules.
    expect(managed).toBeChecked();
    expect(screen.getByText(copy.governance.hostOnly('lab'))).toBeInTheDocument();
    // What each choice lets people do is the question's info tip, and the group's description.
    expect(group).toHaveAccessibleDescription(copy.governance.help);
    await act(async () => {
      fireEvent.click(within(group).getByRole('radio', { name: new RegExp(copy.governance.open) }));
    });
    await waitFor(() =>
      expect(crew.request).toHaveBeenCalledWith(
        'workspace.set_governance',
        { governance: 'open' },
        { mutation: true }
      )
    );
    await waitFor(() => expect(crew.refresh).toHaveBeenCalled());
    expect(onClose).not.toHaveBeenCalled();
  });

  it('tells a member who manages, read-only, and offers no governance without the capability', async () => {
    const member = renderSettings(
      {},
      { snapshot: governed(asBob()), capabilities: ['open_governance_v1'] }
    );
    await screen.findByRole('dialog', { name: 'lab settings' });
    expect(screen.queryByRole('radiogroup', { name: copy.governance.label })).toBeNull();
    const row = document.querySelector('[data-crew-settings-governance]') as HTMLElement;
    expect(row).toHaveTextContent(copy.governance.row);
    expect(row).toHaveTextContent(copy.governance.everyone);
    member.unmount();

    renderSettings({}, { capabilities: [] });
    await screen.findByRole('dialog', { name: 'lab settings' });
    expect(document.querySelector('[data-crew-settings-governance]')).toBeNull();
  });

  it('offers everyone Remove from this computer, over the dialog', async () => {
    renderSettings({}, { snapshot: asBob(), capabilities: ['delete_v1'] });
    fireEvent.click(await screen.findByRole('button', { name: copy.removeFromComputer }));
    expect(
      await screen.findByRole('alertdialog', { name: confirmCopy.removeConnection.title('lab') })
    ).toBeInTheDocument();
    // A member deletes nothing for everyone.
    expect(screen.queryByRole('button', { name: copy.deleteWorkspace })).toBeNull();
  });

  it('offers the host Delete workspace…, typed, where Crew on the server can delete', async () => {
    renderSettings({}, { capabilities: ['delete_v1'] });
    fireEvent.click(await screen.findByRole('button', { name: copy.deleteWorkspace }));
    const confirm = await screen.findByRole('alertdialog', {
      name: confirmCopy.deleteWorkspace.title('lab'),
    });
    expect(within(confirm).getByLabelText('Type lab to confirm')).toBeInTheDocument();
  });

  it('says what to update when Crew on the server cannot delete yet', async () => {
    renderSettings({}, { capabilities: ['unique_names_v1'] });
    const button = await screen.findByRole('button', { name: copy.deleteWorkspace });
    expect(button).toBeDisabled();
    expect(button).toHaveAccessibleDescription(copy.deleteUnsupported('hpc.example.edu'));
  });

  it('offers the Context tab only where the broker keeps one', async () => {
    const without = renderSettings({}, { capabilities: ['delete_v1'] });
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    expect(within(dialog).queryByRole('tab', { name: contextCopy.tab })).toBeNull();
    without.unmount();
    renderSettings({ tab: 'context' }, { capabilities: ['workspace_context_v1'] });
    expect(await screen.findByRole('tab', { name: contextCopy.tab })).toHaveAttribute(
      'aria-selected',
      'true'
    );
  });

  it('saves the host’s edit over the revision it was written on, and stays open', async () => {
    const { crew, onClose } = renderSettings(
      { tab: 'context' },
      {
        snapshot: withContext(),
        capabilities: ['workspace_context_v1'],
        request: (method) =>
          method === 'workspace.context.set' ? { revision: 4, updated_at: 1_790_000_100 } : {},
      }
    );
    const panel = await contextTab();
    const editor = within(panel).getByLabelText(contextCopy.label);
    expect(editor).toHaveValue('# leo\n');
    expect(panel).toHaveTextContent('Revision 3');
    const save = within(panel).getByRole('button', { name: contextCopy.save });
    // Nothing to save until something changed.
    expect(save).toBeDisabled();
    fireEvent.change(editor, { target: { value: '# leo\nData lives in /pool1.' } });
    await act(async () => {
      fireEvent.click(save);
    });
    await waitFor(() =>
      expect(requestsFor(crew, 'workspace.context.set')).toEqual([
        { text: '# leo\nData lives in /pool1.', expected_revision: 3 },
      ])
    );
    expect(await within(panel).findByText(contextCopy.savedNotice)).toBeInTheDocument();
    expect(panel).toHaveTextContent('Revision 4');
    expect(onClose).not.toHaveBeenCalled();
  });

  it('keeps the person’s words through a revision conflict, then lets them choose', async () => {
    let sets = 0;
    const { crew } = renderSettings(
      { tab: 'context' },
      {
        snapshot: withContext(),
        capabilities: ['workspace_context_v1'],
        request: (method) => {
          if (method === 'workspace.context.get')
            return {
              context: { text: 'theirs', revision: 4, updated_by: bob.id, updated_at: 1 },
            };
          if (method === 'workspace.context.set' && (sets += 1) === 1)
            throw new CrewHttpError(
              'revision_conflict: The context changed since you opened it.',
              409,
              'crew_request_refused',
              undefined,
              'revision_conflict'
            );
          return { revision: 5 };
        },
      }
    );
    const panel = await contextTab();
    const editor = within(panel).getByLabelText(contextCopy.label);
    // What the context is for is the label's info tip, and still the editor's description.
    expect(editor).toHaveAccessibleDescription(expect.stringContaining(contextCopy.help('lab')));
    fireEvent.change(editor, { target: { value: 'mine' } });
    await act(async () => {
      fireEvent.click(within(panel).getByRole('button', { name: contextCopy.save }));
    });
    const note = await within(panel).findByRole('alert');
    expect(note).toHaveTextContent(/saved a newer version while you were editing/);
    expect(note).toHaveTextContent(/Bob Lee/);
    // That the person's own text is still there, and what to do, is the note's info tip.
    expect(
      within(note).getByRole('button', { name: `About ${contextCopy.conflictLabel}` })
    ).toHaveAccessibleDescription(contextCopy.conflictHelp);
    // The refusal is answered here, not repeated as an error.
    expect(screen.queryByText(/revision_conflict/)).toBeNull();
    expect(editor).toHaveValue('mine');

    // Saving again replaces theirs on purpose, over the revision just read.
    await act(async () => {
      fireEvent.click(within(panel).getByRole('button', { name: contextCopy.save }));
    });
    await waitFor(() =>
      expect(requestsFor(crew, 'workspace.context.set')).toEqual([
        { text: 'mine', expected_revision: 3 },
        { text: 'mine', expected_revision: 4 },
      ])
    );
  });

  it('takes the newer version when the person chooses theirs', async () => {
    renderSettings(
      { tab: 'context' },
      {
        snapshot: withContext(),
        capabilities: ['workspace_context_v1'],
        request: (method) => {
          if (method === 'workspace.context.get')
            return { context: { text: 'theirs', revision: 4, updated_by: bob.id } };
          throw new CrewHttpError(
            'revision_conflict',
            409,
            undefined,
            undefined,
            'revision_conflict'
          );
        },
      }
    );
    const panel = await contextTab();
    const editor = within(panel).getByLabelText(contextCopy.label);
    fireEvent.change(editor, { target: { value: 'mine' } });
    await act(async () => {
      fireEvent.click(within(panel).getByRole('button', { name: contextCopy.save }));
    });
    fireEvent.click(await within(panel).findByRole('button', { name: contextCopy.useTheirs }));
    expect(editor).toHaveValue('theirs');
    expect(within(panel).queryByRole('alert')).toBeNull();
    expect(within(panel).getByRole('button', { name: contextCopy.save })).toBeDisabled();
  });

  it('drafts from the server into the editor, unsaved, and never over unsaved words', async () => {
    const { crew } = renderSettings({ tab: 'context' }, { capabilities: ['workspace_context_v1'] });
    const panel = await contextTab();
    const editor = within(panel).getByLabelText(contextCopy.label);
    await act(async () => {
      fireEvent.click(within(panel).getByRole('button', { name: contextCopy.draft }));
    });
    expect(crew.draftWorkspaceContext).toHaveBeenCalledWith(connection.id);
    expect(editor).toHaveValue('# Server\n');
    expect(within(panel).getByRole('status')).toHaveTextContent(
      contextCopy.drafted('hpc.example.edu')
    );
    expect(requestsFor(crew, 'workspace.context.set')).toEqual([]);
    // Unsaved words: Discard is offered, Draft is not.
    expect(within(panel).queryByRole('button', { name: contextCopy.draft })).toBeNull();
    fireEvent.click(within(panel).getByRole('button', { name: contextCopy.discard }));
    expect(editor).toHaveValue('');
  });

  it('shows a managed workspace’s member the context read-only, saying who may change it', async () => {
    renderSettings(
      { tab: 'context' },
      { snapshot: withContext(asBob()), capabilities: ['workspace_context_v1'] }
    );
    const panel = await contextTab();
    expect(within(panel).getByLabelText(contextCopy.label)).toHaveAttribute('readonly');
    expect(panel).toHaveTextContent(/Only the host, Alice Chen/);
    expect(within(panel).queryByRole('button', { name: contextCopy.save })).toBeNull();
  });

  it('lets an open workspace’s member edit the context', async () => {
    renderSettings(
      { tab: 'context' },
      { snapshot: governed(withContext(asBob())), capabilities: ['workspace_context_v1'] }
    );
    const panel = await contextTab();
    expect(within(panel).getByLabelText(contextCopy.label)).not.toHaveAttribute('readonly');
    expect(within(panel).getByRole('button', { name: contextCopy.save })).toBeInTheDocument();
  });

  it('refuses a context over 64 KB before sending it', async () => {
    const { crew } = renderSettings({ tab: 'context' }, { capabilities: ['workspace_context_v1'] });
    const panel = await contextTab();
    fireEvent.change(within(panel).getByLabelText(contextCopy.label), {
      target: { value: 'x'.repeat(64 * 1024 + 1) },
    });
    expect(panel).toHaveTextContent(contextCopy.tooLarge);
    expect(within(panel).getByRole('button', { name: contextCopy.save })).toBeDisabled();
    expect(requestsFor(crew, 'workspace.context.set')).toEqual([]);
  });
});

describe('WorkspaceSettingsDialog People in an open workspace (OW-2)', () => {
  it('lets a member invite, and still leaves removing anyone to the host', async () => {
    const user = userEvent.setup();
    const snapshot = makeSnapshot({ actor: bob });
    const { crew } = renderSettings(
      { tab: 'people' },
      { snapshot: { ...snapshot, workspace: { ...snapshot.workspace, governance: 'open' } } }
    );
    const dialog = await screen.findByRole('dialog', { name: 'lab settings' });
    fireEvent.click(within(dialog).getByRole('button', { name: copy.invite }));
    expect(crew.current().ui.dialog).toEqual({ kind: 'invite-people' });
    expect(within(dialog).queryByText(/can invite new people/)).toBeNull();
    await user.click(
      within(dialog).getByRole('button', { name: copy.memberOptions('Carol Diaz (@carol)') })
    );
    const menu = await screen.findByRole('menu');
    expect(within(menu).queryByRole('menuitem', { name: copy.removeFrom('lab') })).toBeNull();
  });
});
