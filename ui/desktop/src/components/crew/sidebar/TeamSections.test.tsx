import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewMessage, Invitation } from '../crewApi';
import { buildPeopleDirectory } from '../identity';
import { itemLabel, menuKeys } from '../test/menuKeys';
import { focusChannelRowWhenShown } from '../state/channelRowFocus';
import { MARK_READ_KEY } from './ChannelRow';
import { sidebarCopy } from './copy';
import { SidebarAnnouncer } from './SidebarAnnouncer';
import { unreadBadgeText } from './sidebarView';
import { TEAM_COPY_CLOSE_MS } from './TeamSection';
import { teamRoles, TeamSections } from './TeamSections';
import { COLLAPSED_TEAMS_STORAGE_KEY } from './useCollapsedTeams';
import {
  alice,
  bob,
  connection,
  makeController,
  makeSnapshot,
  renderWithCrew,
  TEAM_LAB,
  TEAM_SC,
  type ControllerOverrides,
} from './sidebarTestUtils';

function renderTeams(overrides: ControllerOverrides = {}, renameEnabled = false) {
  return renderWithCrew(
    <SidebarAnnouncer>
      <TeamSections renameEnabled={renameEnabled} />
    </SidebarAnnouncer>,
    makeController(overrides)
  );
}

const header = (name: RegExp | string) => screen.getByRole('button', { name });

/**
 * A spy on whichever clipboard is installed now. `userEvent.setup()` replaces
 * `navigator.clipboard` with its own stub, so call this AFTER it.
 */
function spyClipboard() {
  return vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
}
const channelRow = (name: RegExp | string) => screen.getByRole('button', { name });

/** The team menu's "Copy for support" submenu, once its trigger opened it. */
async function openSupportMenu(): Promise<HTMLElement> {
  return waitFor(() => {
    const sub = document.querySelector<HTMLElement>('[data-crew-menu="team-support"]');
    expect(sub).not.toBeNull();
    return sub as HTMLElement;
  });
}

/**
 * Opens Analysis Lab's ⋯ menu and, by keyboard (→ on "Copy for support"), its submenu, with focus
 * on "Copy team ID" — Enter then copies.
 */
async function openTeamIdCopy(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
  const root = await screen.findByRole('menu');
  const support = within(root).getByRole('menuitem', {
    name: sidebarCopy.teamMenu.copyForSupport,
  });
  act(() => support.focus());
  await user.keyboard('{ArrowRight}');
  const sub = await openSupportMenu();
  const item = within(sub).getAllByRole('menuitem')[0];
  await waitFor(() => expect(item).toHaveFocus());
  return { root, sub, item };
}

beforeEach(() => {
  localStorage.removeItem(COLLAPSED_TEAMS_STORAGE_KEY);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('team sections', () => {
  it('renders each team as typed — never upper-cased — with its channel rows in a list', () => {
    renderTeams();
    const lab = header('Analysis Lab, 4 channels');
    const sc = header('single-cell, 1 channel');
    expect(lab).toHaveTextContent('Analysis Lab');
    expect(sc).toHaveTextContent('single-cell');
    expect(lab).toHaveAttribute('aria-expanded', 'true');
    const list = document.getElementById(lab.getAttribute('aria-controls') ?? '');
    expect(list).toHaveAttribute('role', 'list');
    expect(within(list as HTMLElement).getAllByRole('listitem').length).toBeGreaterThan(0);
    // Team, channel and person IDs never reach the screen.
    expect(document.body.textContent).not.toMatch(/team-lab|chan-|person-/);
  });

  it('marks the selected channel with aria-current="page" and no other', () => {
    renderTeams();
    const methods = channelRow('methods');
    expect(methods).toHaveAttribute('aria-current', 'page');
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(1);
  });

  it('shows unread as weight and a neutral count, never as a hue', () => {
    renderTeams();
    const raw = channelRow('raw-data, 3 unread');
    expect(raw).toHaveAttribute('data-unread', 'true');
    const badge = raw.querySelector('[aria-hidden="true"].tabular-nums') as HTMLElement;
    expect(badge).toHaveTextContent('3');
    expect(badge).toHaveClass('crew-sidebar-row-count');
    const css = readFileSync(join(__dirname, 'crew-sidebar.css'), 'utf8');
    const row = css.match(/\.crew-sidebar-row\[data-unread='true'\] \{([^}]*)\}/)?.[1];
    const count = css.match(/\.crew-sidebar-row-count \{([^}]*)\}/)?.[1];
    expect(row).toContain('font-weight: 600;');
    expect(row).toContain('color: var(--text-default);');
    expect(count).toContain('font-weight: 600;');
    expect(count).not.toMatch(/color:|background:/);
    expect(badge.className).not.toMatch(/accent|danger|warning|success|info/);
    // A read channel is plain.
    expect(channelRow('general')).not.toHaveAttribute('data-unread');
  });

  it('caps the count at 99+', () => {
    expect(unreadBadgeText(99)).toBe('99');
    expect(unreadBadgeText(100)).toBe('99+');
    renderTeams({ snapshot: makeSnapshot({ unread: { 'chan-raw': 250 } }) });
    expect(channelRow('raw-data, 250 unread')).toHaveTextContent('99+');
  });

  it('collapses instantly — the rows go in the same render — and only the chevron turns', () => {
    renderTeams();
    const lab = header('Analysis Lab, 4 channels');
    const chevron = lab.querySelector('.crew-sidebar-chevron');
    expect(chevron).toHaveAttribute('data-turn', 'quarter');
    expect(channelRow('general')).toBeInTheDocument();

    const section = lab.closest('[data-crew-team]') as HTMLElement;
    fireEvent.click(lab);
    expect(lab).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: 'general' })).toBeNull();
    expect(within(section).queryByRole('button', { name: sidebarCopy.channel.add })).toBeNull();
    // The selected channel stays visible, so the person never loses their place.
    expect(channelRow('methods')).toHaveAttribute('aria-current', 'page');

    fireEvent.click(lab);
    expect(lab).toHaveAttribute('aria-expanded', 'true');
    expect(channelRow('general')).toBeInTheDocument();
  });

  it('remembers a collapse per viewer and per connection, and survives a remount', () => {
    const view = renderTeams();
    fireEvent.click(header('single-cell, 1 channel'));
    const stored = JSON.parse(localStorage.getItem(COLLAPSED_TEAMS_STORAGE_KEY) ?? '{}');
    expect(stored).toEqual({ [connection.id]: [TEAM_SC] });
    view.unmount();

    renderTeams();
    expect(header('single-cell, 1 channel')).toHaveAttribute('aria-expanded', 'false');
    expect(header('Analysis Lab, 4 channels')).toHaveAttribute('aria-expanded', 'true');
  });

  it('still renders when storage throws', () => {
    const getItem = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('denied');
    });
    const setItem = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('denied');
    });
    try {
      renderTeams();
      const sc = header('single-cell, 1 channel');
      fireEvent.click(sc);
      expect(sc).toHaveAttribute('aria-expanded', 'false');
    } finally {
      getItem.mockRestore();
      setItem.mockRestore();
    }
  });

  /**
   * UXN-7: after Create channel, focus went back to Add channel, its opener, a step away from the
   * channel the person had just made.
   */
  it('gives the focus to a channel just made once its row is drawn and no dialog is open', () => {
    const { update } = renderTeams({
      ui: { dialog: { kind: 'create-channel', teamId: TEAM_LAB }, pane: null },
    });
    act(() => focusChannelRowWhenShown('chan-methods'));
    // The dialog is still open: focus stays in it.
    expect(channelRow('methods')).not.toHaveFocus();
    update(makeController({ ui: { dialog: null, pane: null } }));
    expect(channelRow('methods')).toHaveFocus();
    // Once only: a later render leaves focus wherever the person put it.
    act(() => channelRow('general').focus());
    update(makeController({ ui: { dialog: null, pane: null } }));
    expect(channelRow('general')).toHaveFocus();
  });

  it('selects a channel in the current team without switching teams', () => {
    const view = renderTeams();
    fireEvent.click(channelRow('general'));
    expect(view.controller.selectTeam).not.toHaveBeenCalled();
    expect(view.controller.selectChannel).toHaveBeenCalledWith('chan-general');
  });

  it('switches team first when the channel is in another team', () => {
    const view = renderTeams();
    fireEvent.click(channelRow('intro'));
    expect(view.controller.selectTeam).toHaveBeenCalledWith(TEAM_SC);
    expect(view.controller.selectChannel).toHaveBeenCalledWith('chan-intro');
    const teamOrder = vi.mocked(view.controller.selectTeam).mock.invocationCallOrder[0];
    const channelOrder = vi.mocked(view.controller.selectChannel).mock.invocationCallOrder[0];
    expect(teamOrder).toBeLessThan(channelOrder);
  });

  it('says how many teams and channels a very large workspace left out of the list (BROKER-2)', () => {
    // The fixture lists 2 teams and 5 channels (one archived).
    const view = renderTeams({ snapshot: makeSnapshot({ totals: { teams: 4, channels: 6 } }) });
    expect(document.querySelector('[data-crew-sidebar-unlisted]')).toHaveTextContent(
      '2 more teams and 1 more channel you’re in aren’t listed here.'
    );
    // Why is the line's info tip (owner, 2026-11-13).
    expect(
      screen.getByRole('button', { name: `About ${sidebarCopy.unlistedLabel}` })
    ).toHaveAccessibleDescription('This workspace is too large to list at once.');
    view.unmount();

    const one = renderTeams({ snapshot: makeSnapshot({ totals: { channels: 6 } }) });
    expect(document.querySelector('[data-crew-sidebar-unlisted]')).toHaveTextContent(
      '1 more channel you’re in isn’t listed here.'
    );
    one.unmount();
    // Everything listed, or an older broker that sends no totals: nothing is said.
    for (const snapshot of [makeSnapshot({ totals: { teams: 2, channels: 5 } }), makeSnapshot()]) {
      const quiet = renderTeams({ snapshot });
      expect(document.querySelector('[data-crew-sidebar-unlisted]')).toBeNull();
      quiet.unmount();
    }
  });

  it('keeps archived channels under a collapsed "Archived (n)" row', () => {
    renderTeams();
    const archived = screen.getByRole('button', { name: sidebarCopy.channel.archivedGroup(1) });
    expect(archived).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: 'old-notes' })).toBeNull();
    fireEvent.click(archived);
    expect(channelRow('old-notes')).toHaveAttribute('data-archived', 'true');
  });

  it('opens Create channel only from each header +, and Create team from + Add team', () => {
    const view = renderTeams();
    fireEvent.click(screen.getByRole('button', { name: 'Create channel in Analysis Lab' }));
    expect(view.controller.openDialog).toHaveBeenLastCalledWith({
      kind: 'create-channel',
      teamId: TEAM_LAB,
    });
    expect(screen.queryByRole('button', { name: sidebarCopy.channel.add })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Create channel in single-cell' }));
    expect(view.controller.openDialog).toHaveBeenLastCalledWith({
      kind: 'create-channel',
      teamId: TEAM_SC,
    });
    fireEvent.click(screen.getByRole('button', { name: sidebarCopy.team.add }));
    expect(view.controller.openDialog).toHaveBeenLastCalledWith({ kind: 'create-team' });
  });

  it('gives the team ⋯ menu its items, with Rename only once names are supported', async () => {
    const user = userEvent.setup();
    const view = renderTeams();
    const options = screen.getByRole('button', { name: 'Analysis Lab options' });
    expect(options).toHaveAttribute('aria-haspopup', 'menu');
    await user.click(options);
    let menu = await screen.findByRole('menu');
    expect(within(menu).getAllByRole('menuitem').map(itemLabel)).toEqual([
      sidebarCopy.teamMenu.members('Analysis Lab'),
      sidebarCopy.teamMenu.createChannel,
      sidebarCopy.teamMenu.addPeople('Analysis Lab'),
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    await user.click(
      within(menu).getByRole('menuitem', { name: sidebarCopy.teamMenu.addPeople('Analysis Lab') })
    );
    expect(view.controller.openDialog).toHaveBeenCalledWith({
      kind: 'add-people',
      target: 'team',
      targetId: TEAM_LAB,
    });
    view.unmount();

    const renamed = renderTeams({}, true);
    await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
    menu = await screen.findByRole('menu');
    await user.click(within(menu).getByRole('menuitem', { name: sidebarCopy.teamMenu.rename }));
    expect(renamed.controller.openDialog).toHaveBeenCalledWith({
      kind: 'rename',
      target: 'team',
      targetId: TEAM_LAB,
    });
  });

  it('offers Add people and Rename only to whom the broker lets change the team (Q2-41)', async () => {
    const user = userEvent.setup();
    const menuItems = async () => {
      await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
      const menu = await screen.findByRole('menu');
      return within(menu).getAllByRole('menuitem').map(itemLabel);
    };

    // Bob is neither owner nor host: a member of a team Alice created, in a workspace Alice hosts.
    // He can still see who is in it (Q3-44).
    const member = renderTeams(
      { snapshot: makeSnapshot({ actor: bob }), isHost: false, capabilities: ['direct_add_v1'] },
      true
    );
    expect(await menuItems()).toEqual([
      sidebarCopy.teamMenu.members('Analysis Lab'),
      sidebarCopy.teamMenu.createChannel,
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    member.unmount();

    // Bob hosts the workspace but did not create the team. Where the broker adds people directly,
    // `team.add_member` lets the host add to any team, so Add people is offered; `team.rename`
    // is the creator's alone, with no host exception, so Rename is NOT — it could only end in
    // "forbidden: team creator required".
    const hostSnapshot = makeSnapshot({
      actor: bob,
      workspace: { id: 'workspace-1', host_uid: 1001, mode: 'private', policy_epoch: 1 },
    });
    const directHost = renderTeams(
      { snapshot: hostSnapshot, isHost: true, capabilities: ['direct_add_v1'] },
      true
    );
    expect(await menuItems()).toEqual([
      sidebarCopy.teamMenu.members('Analysis Lab'),
      sidebarCopy.teamMenu.createChannel,
      sidebarCopy.teamMenu.addPeople('Analysis Lab'),
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    directHost.unmount();

    // On a broker that only invites, `invitation.create` is the team owner's alone: the same host
    // is offered neither item (AddPeopleDialog would only say they can't add anyone).
    const invitingHost = renderTeams(
      { snapshot: hostSnapshot, isHost: true, capabilities: null },
      true
    );
    expect(await menuItems()).toEqual([
      sidebarCopy.teamMenu.members('Analysis Lab'),
      sidebarCopy.teamMenu.createChannel,
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    invitingHost.unmount();

    // The owner (Alice created the team) gets both, whichever way the broker adds people.
    for (const capabilities of [null, ['direct_add_v1']]) {
      const owner = renderTeams({ capabilities }, true);
      expect(await menuItems()).toEqual([
        sidebarCopy.teamMenu.members('Analysis Lab'),
        sidebarCopy.teamMenu.createChannel,
        sidebarCopy.teamMenu.addPeople('Analysis Lab'),
        sidebarCopy.teamMenu.rename,
        sidebarCopy.teamMenu.copyForSupport,
      ]);
      owner.unmount();
    }
  });

  it('opens the member list from "Members of {team}…", first, for everyone (Q3-44, Q4-35)', async () => {
    const user = userEvent.setup();
    const view = renderTeams({
      snapshot: makeSnapshot({ actor: bob }),
      isHost: false,
      capabilities: null,
    });
    await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
    const menu = await screen.findByRole('menu');
    const members = within(menu).getAllByRole('menuitem')[0];
    expect(members).toHaveTextContent(sidebarCopy.teamMenu.members('Analysis Lab'));
    await user.click(members);
    // The members view, not the add view (Q4-35): the dialog is then "Members of Analysis Lab".
    expect(view.controller.openDialog).toHaveBeenCalledWith({
      kind: 'add-people',
      target: 'team',
      targetId: TEAM_LAB,
      view: 'members',
    });
  });

  it('opens the members view for an owner too, and "Add people to {team}…" the add view (Q4-35)', async () => {
    // Round 4: an owner who chose "Members of Wong Lab…" got a dialog titled "Add people to Wong
    // Lab", with the list they asked for at the bottom.
    const user = userEvent.setup();
    const view = renderTeams();
    const open = async (name: string) => {
      await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
      const menu = await screen.findByRole('menu');
      await user.click(within(menu).getByRole('menuitem', { name }));
      await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    };
    await open(sidebarCopy.teamMenu.members('Analysis Lab'));
    expect(view.controller.openDialog).toHaveBeenLastCalledWith({
      kind: 'add-people',
      target: 'team',
      targetId: TEAM_LAB,
      view: 'members',
    });
    await open(sidebarCopy.teamMenu.addPeople('Analysis Lab'));
    expect(view.controller.openDialog).toHaveBeenLastCalledWith({
      kind: 'add-people',
      target: 'team',
      targetId: TEAM_LAB,
    });
  });

  it('keeps the team ID in "Copy for support", last, after a separator (Q3-26)', async () => {
    const user = userEvent.setup();
    renderTeams();
    await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
    const menu = await screen.findByRole('menu');
    // No machine ID at the top level of an everyday menu.
    expect(within(menu).queryByRole('menuitem', { name: sidebarCopy.teamMenu.copyId })).toBeNull();
    const items = within(menu).getAllByRole('menuitem');
    const support = within(menu).getByRole('menuitem', {
      name: sidebarCopy.teamMenu.copyForSupport,
    });
    expect(items[items.length - 1]).toBe(support);
    expect(support).toHaveAttribute('aria-haspopup', 'menu');
    expect(support.previousElementSibling).toHaveAttribute('role', 'separator');
    act(() => support.focus());
    await user.keyboard('{ArrowRight}');
    const sub = await openSupportMenu();
    expect(within(sub).getAllByRole('menuitem').map(itemLabel)).toEqual([
      sidebarCopy.teamMenu.copyId,
    ]);
  });

  it('copies the team ID, says "Copied" on the item for a moment, then closes (Q2-34)', async () => {
    const user = userEvent.setup();
    const writeText = spyClipboard();
    const view = renderTeams();
    const options = screen.getByRole('button', { name: 'Analysis Lab options' });
    const { root, sub: menu, item: copyItem } = await openTeamIdCopy(user);
    expect(copyItem).toHaveTextContent(sidebarCopy.teamMenu.copyId);

    await user.keyboard('{Enter}');
    expect(writeText).toHaveBeenCalledWith(TEAM_LAB);
    // The menu stays open, and the item itself answers…
    expect(
      await within(menu).findByRole('menuitem', { name: sidebarCopy.teamMenu.copied })
    ).toBeVisible();
    expect(menu).toBeInTheDocument();
    expect(root).toBeInTheDocument();
    // …spoken too, and never as a toast or in the connection bar.
    await waitFor(() =>
      expect(document.querySelector('[data-crew-sidebar-announcer]')).toHaveTextContent(
        sidebarCopy.clipboard.copied
      )
    );
    expect(view.controller.reportError).not.toHaveBeenCalled();
    // Then it closes by itself, and focus goes back to the ⋯ that opened it.
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull(), {
      timeout: TEAM_COPY_CLOSE_MS + 1000,
    });
    await waitFor(() => expect(options).toHaveFocus());
  });

  it('shows a refused copy on the item and keeps the menu open, never in the connection bar', async () => {
    const user = userEvent.setup();
    spyClipboard().mockRejectedValueOnce(new Error('denied'));
    const view = renderTeams();
    const { root, sub: menu } = await openTeamIdCopy(user);
    await user.keyboard('{Enter}');
    expect(
      await within(menu).findByRole('menuitem', { name: sidebarCopy.teamMenu.copyFailed })
    ).toBeVisible();
    await waitFor(() =>
      expect(document.querySelector('[data-crew-sidebar-announcer]')).toHaveTextContent(
        sidebarCopy.clipboard.failed
      )
    );
    expect(view.controller.reportError).not.toHaveBeenCalled();
    await new Promise((resolve) => setTimeout(resolve, TEAM_COPY_CLOSE_MS + 100));
    expect(menu).toBeInTheDocument();
    expect(root).toBeInTheDocument();
  });

  it('keeps "Copied" on the item until the closing menu is gone, and resets only on reopen (Q3-57)', async () => {
    // jsdom runs no CSS, so Radix unmounts a closing menu at once and the exit fade — the ~130ms
    // in which the item used to read "Copy team ID" again — never happens. Give the two menus an
    // exit animation (by their `data-state`, as the real `animate-out` does) so the closing
    // content stays mounted until its `animationend`, and watch what the item says meanwhile.
    const realStyle = window.getComputedStyle.bind(window);
    vi.spyOn(window, 'getComputedStyle').mockImplementation((element, pseudo) => {
      const style = realStyle(element, pseudo);
      if (!(element instanceof Element) || !element.matches('[data-crew-menu^="team"]')) {
        return style;
      }
      return new Proxy(style, {
        get(target, property) {
          if (property === 'animationName') {
            return element.getAttribute('data-state') === 'closed' ? 'crew-test-exit' : 'none';
          }
          const value = Reflect.get(target, property);
          return typeof value === 'function' ? value.bind(target) : value;
        },
      });
    });
    const user = userEvent.setup();
    spyClipboard();
    renderTeams();
    const openCopyItem = async () => (await openTeamIdCopy(user)).item;

    const item = await openCopyItem();
    const said: string[] = [];
    const record = () => {
      const text = itemLabel(item);
      if (said[said.length - 1] !== text) said.push(text);
    };
    const watch = new MutationObserver(record);
    watch.observe(item, { childList: true, characterData: true, subtree: true });
    record();

    await user.keyboard('{Enter}');
    await waitFor(() => expect(item).toHaveTextContent(sidebarCopy.teamMenu.copied));
    // It closes by itself, and while it fades out the item still says "Copied".
    const closing = item.closest('[data-crew-menu="team-support"]') as HTMLElement;
    await waitFor(() => expect(closing).toHaveAttribute('data-state', 'closed'), {
      timeout: TEAM_COPY_CLOSE_MS + 1000,
    });
    expect(item).toHaveTextContent(sidebarCopy.teamMenu.copied);
    for (const menu of document.querySelectorAll<HTMLElement>('[data-crew-menu^="team"]')) {
      const end = new Event('animationend', { bubbles: false });
      Object.defineProperty(end, 'animationName', { value: 'crew-test-exit' });
      act(() => {
        menu.dispatchEvent(end);
      });
    }
    await waitFor(() => expect(item).not.toBeInTheDocument());
    watch.disconnect();
    expect(said).toEqual([sidebarCopy.teamMenu.copyId, sidebarCopy.teamMenu.copied]);

    // Opening the menu again is what gives the item its own words back.
    const again = await openCopyItem();
    expect(again).toHaveTextContent(sidebarCopy.teamMenu.copyId);
  });

  it('disables every action while it shows only the last verified copy', () => {
    const snapshot = makeSnapshot();
    renderTeams({
      snapshot: null,
      observedPrivacy: null,
      effectivePrivacy: null,
      lastVerified: {
        connectionId: connection.id,
        snapshot,
        observedPrivacy: {
          connectionId: connection.id,
          mode: 'private',
          institutionId: 'ucsf',
          policyEpoch: 1,
        },
        runs: [],
        labels: null,
        teamId: TEAM_LAB,
        channelId: 'chan-methods',
        messages: [],
      },
    });
    // The places persist…
    expect(channelRow('methods')).toHaveAttribute('aria-current', 'page');
    // …and nothing is actionable.
    expect(screen.getByRole('button', { name: sidebarCopy.team.add })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Create channel in Analysis Lab' })).toBeDisabled();
  });

  it('renders nothing without a verified or last verified snapshot', () => {
    const { container } = renderTeams({ snapshot: null, observedPrivacy: null });
    expect(container.querySelector('[data-crew-sidebar-teams]')).toBeNull();
  });
});

describe('pending team invitations and what a member cannot see', () => {
  const carol = { id: 'person-carol-0000', uid: 1002, username: 'carol', nickname: 'Carol Diaz' };
  const dana = { id: 'person-dana-0000', uid: 1003, username: 'dana', nickname: 'Dana Wu' };

  function teamInvitation(overrides: Partial<Invitation> = {}): Invitation {
    return {
      id: 'invitation-carol',
      kind: 'team',
      target_id: TEAM_LAB,
      principal_id: carol.id,
      inviter_id: alice.id,
      expires_at: 4_000_000_000,
      target_name: 'Analysis Lab',
      ...overrides,
    };
  }

  const ownerSnapshot = (invitations: Invitation[]) =>
    makeSnapshot({ principals: [alice, bob, carol, dana], invitations });

  it('shows the owner "· N invited", with the names in a tooltip and the header’s description (P0-2)', async () => {
    const user = userEvent.setup();
    renderTeams({
      snapshot: ownerSnapshot([
        teamInvitation(),
        teamInvitation({ id: 'invitation-dana', principal_id: dana.id }),
      ]),
    });
    const lab = header('Analysis Lab, 4 channels, 2 invited');
    const count = lab.querySelector('[data-crew-team-invited]') as HTMLElement;
    expect(count).toHaveTextContent('· 2 invited');
    expect(lab).toHaveAccessibleDescription(
      'Invited, not accepted yet: Carol Diaz (@carol), Dana Wu (@dana)'
    );
    await user.hover(count);
    expect(
      (
        await screen.findAllByText(
          'Invited, not accepted yet: Carol Diaz (@carol), Dana Wu (@dana)'
        )
      ).length
    ).toBeGreaterThan(0);
    // The other team has no pending invitation and says nothing.
    expect(header('single-cell, 1 channel')).not.toHaveTextContent(/invited/);
  });

  it('counts only standing invitations to the team, made by its owner', () => {
    renderTeams({
      snapshot: ownerSnapshot([
        teamInvitation({ id: 'expired', expired: true }),
        teamInvitation({ id: 'ran-out', expires_at: 1 }),
        teamInvitation({ id: 'channel', kind: 'channel', target_id: 'chan-general' }),
        teamInvitation({ id: 'other-team', target_id: TEAM_SC, principal_id: dana.id }),
      ]),
    });
    expect(header('Analysis Lab, 4 channels')).not.toHaveTextContent(/invited/);
    expect(header('single-cell, 1 channel, 1 invited')).toBeInTheDocument();
  });

  it('never shows a member the count, and tells them other channels appear once added (T-28)', () => {
    renderTeams({
      snapshot: makeSnapshot({
        actor: bob,
        principals: [alice, bob, carol],
        invitations: [teamInvitation({ principal_id: bob.id })],
      }),
      isHost: false,
    });
    expect(header('Analysis Lab, 4 channels')).not.toHaveTextContent(/invited/);
    const lab = header('Analysis Lab, 4 channels').closest('[data-crew-team]') as HTMLElement;
    const hint = lab.querySelector('[data-crew-member-hint]');
    expect(hint).toHaveTextContent('Other channels in Analysis Lab appear once someone adds you.');
    // A note, not a row: it is never a tab or arrow stop.
    expect(hint?.querySelector('button, [tabindex]')).toBeNull();
    expect(hint).not.toHaveAttribute('data-crew-row');

    fireEvent.click(header('Analysis Lab, 4 channels'));
    expect(lab.querySelector('[data-crew-member-hint]')).toBeNull();
  });

  it('shows the owner no member hint', () => {
    renderTeams();
    expect(document.querySelector('[data-crew-member-hint]')).toBeNull();
  });

  it('teamRoles names invitees through the directory, and an unknown one generically', () => {
    const snapshot = ownerSnapshot([
      teamInvitation({ principal_id: 'person-gone-0000' }),
      teamInvitation({ id: 'to-me', principal_id: alice.id }),
    ]);
    const roles = teamRoles(snapshot, buildPeopleDirectory(snapshot, null));
    expect(roles.get(TEAM_LAB)).toEqual({ kind: 'owner', invited: ['Unknown member'] });
    expect(roles.get(TEAM_SC)).toEqual({ kind: 'owner', invited: [] });
    expect(teamRoles(null, buildPeopleDirectory(null, null)).size).toBe(0);
  });

  it('counts a person with two live invitations to the team once', () => {
    const snapshot = ownerSnapshot([
      teamInvitation(),
      teamInvitation({ id: 'invitation-carol-again' }),
      teamInvitation({ id: 'invitation-dana', principal_id: dana.id }),
    ]);
    const roles = teamRoles(snapshot, buildPeopleDirectory(snapshot, null));
    expect(roles.get(TEAM_LAB)).toEqual({
      kind: 'owner',
      invited: ['Carol Diaz (@carol)', 'Dana Wu (@dana)'],
    });
    renderTeams({ snapshot });
    expect(header('Analysis Lab, 4 channels, 2 invited')).toHaveAccessibleDescription(
      'Invited, not accepted yet: Carol Diaz (@carol), Dana Wu (@dana)'
    );
  });
});

describe('keyboard', () => {
  it('holds one tab stop, on the selected channel', () => {
    renderTeams();
    const stops = Array.from(document.querySelectorAll<HTMLElement>('[data-crew-row]')).filter(
      (row) => row.tabIndex === 0
    );
    expect(stops).toEqual([channelRow('methods')]);
  });

  it('moves between rows with ↑/↓, Home and End, across teams', () => {
    renderTeams();
    const methods = channelRow('methods');
    act(() => methods.focus());
    fireEvent.keyDown(methods, { key: 'ArrowDown' });
    expect(channelRow('raw-data, 3 unread')).toHaveFocus();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'ArrowUp' });
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'ArrowUp' });
    expect(channelRow('general')).toHaveFocus();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'ArrowUp' });
    expect(header('Analysis Lab, 4 channels')).toHaveFocus();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'End' });
    expect(screen.getByRole('button', { name: sidebarCopy.team.add })).toHaveFocus();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'ArrowUp' });
    expect(channelRow('intro')).toHaveFocus();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Home' });
    expect(header('Analysis Lab, 4 channels')).toHaveFocus();
    // The row that last had focus now holds the tab stop.
    expect(header('Analysis Lab, 4 channels').tabIndex).toBe(0);
    expect(channelRow('methods').tabIndex).toBe(-1);
  });

  it('collapses with ← and expands with → on a team header', () => {
    renderTeams();
    const lab = header('Analysis Lab, 4 channels');
    act(() => lab.focus());
    fireEvent.keyDown(lab, { key: 'ArrowLeft' });
    expect(lab).toHaveAttribute('aria-expanded', 'false');
    fireEvent.keyDown(lab, { key: 'ArrowRight' });
    expect(lab).toHaveAttribute('aria-expanded', 'true');
  });

  it('returns from a channel to its team header with ←', () => {
    renderTeams();
    const intro = channelRow('intro');
    act(() => intro.focus());
    fireEvent.keyDown(intro, { key: 'ArrowLeft' });
    expect(header('single-cell, 1 channel')).toHaveFocus();
  });

  it('hands the tab stop back to the current channel once focus leaves the rail (Q2-46)', () => {
    renderTeams();
    const teamHeader = header('single-cell, 1 channel');
    act(() => teamHeader.focus());
    // While focus is inside, the stop follows it…
    expect(teamHeader.tabIndex).toBe(0);
    expect(channelRow('methods').tabIndex).toBe(-1);
    // …and once it leaves, Tab or Shift+Tab back in lands on the channel the person is in, never
    // on a different team.
    const outside = document.createElement('button');
    document.body.appendChild(outside);
    act(() => outside.focus());
    expect(channelRow('methods').tabIndex).toBe(0);
    expect(teamHeader.tabIndex).toBe(-1);
    outside.remove();
  });

  it('keeps the stop where it is while focus moves between rows', () => {
    renderTeams();
    const methods = channelRow('methods');
    act(() => methods.focus());
    fireEvent.keyDown(methods, { key: 'ArrowUp' });
    expect(channelRow('general')).toHaveFocus();
    expect(channelRow('general').tabIndex).toBe(0);
  });

  it('moves from a header’s + to the next row too', () => {
    renderTeams();
    const plus = screen.getByRole('button', { name: 'Create channel in Analysis Lab' });
    act(() => plus.focus());
    fireEvent.keyDown(plus, { key: 'ArrowDown' });
    expect(channelRow('general')).toHaveFocus();
  });

  it('Shift+Tab from the team options, once its menu closes with Escape, walks back into the rail (Q3-56)', async () => {
    const user = userEvent.setup();
    // What sits before the rail in the real sidebar: the privacy chip on the status row.
    renderWithCrew(
      <SidebarAnnouncer>
        <button type="button">Privacy: Private · ucsf</button>
        <TeamSections />
      </SidebarAnnouncer>,
      makeController()
    );
    const lab = header('Analysis Lab, 4 channels');
    const plus = screen.getByRole('button', { name: 'Create channel in Analysis Lab' });
    const options = screen.getByRole('button', { name: 'Analysis Lab options' });
    // Erin's steps: arrow to the team, Tab to its options, Enter, then Escape.
    act(() => channelRow('methods').focus());
    await user.keyboard('{Home}');
    expect(lab).toHaveFocus();
    await user.tab();
    expect(plus).toHaveFocus();
    await user.tab();
    expect(options).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(await screen.findByRole('menu')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    await waitFor(() => expect(options).toHaveFocus());

    // Back the way it came — + and the team — never straight past the rail to the chip.
    await user.tab({ shift: true });
    expect(plus).toHaveFocus();
    await user.tab({ shift: true });
    expect(lab).toHaveFocus();
    await user.tab({ shift: true });
    expect(screen.getByRole('button', { name: 'Privacy: Private · ucsf' })).toHaveFocus();
    // Having left, the stop is the current channel again (Q2-46).
    expect(channelRow('methods').tabIndex).toBe(0);
    expect(lab.tabIndex).toBe(-1);
  });

  it('Shift+Tab from INSIDE the open team menu leaves it for the + beside it, not the chip (Q3-56)', async () => {
    const user = userEvent.setup();
    renderWithCrew(
      <SidebarAnnouncer>
        <button type="button">Privacy: Private · ucsf</button>
        <TeamSections />
      </SidebarAnnouncer>,
      makeController()
    );
    const lab = header('Analysis Lab, 4 channels');
    const plus = screen.getByRole('button', { name: 'Create channel in Analysis Lab' });
    act(() => lab.focus());
    await user.tab();
    await user.tab();
    await user.keyboard('{Enter}');
    const menu = await screen.findByRole('menu');
    await waitFor(() => expect(menu.contains(document.activeElement)).toBe(true));
    // While its menu is open the team keeps the stop, so the way out is the way in.
    expect(lab.tabIndex).toBe(0);
    await user.tab({ shift: true });
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    expect(plus).toHaveFocus();
  });

  it('hands the stop back to the current channel when a menu item moves focus elsewhere', async () => {
    const user = userEvent.setup();
    renderWithCrew(
      <SidebarAnnouncer>
        <TeamSections />
        <button type="button">Somewhere else</button>
      </SidebarAnnouncer>,
      makeController()
    );
    const lab = header('Analysis Lab, 4 channels');
    act(() => lab.focus());
    await user.tab();
    await user.tab();
    await user.keyboard('{Enter}');
    const menu = await screen.findByRole('menu');
    await waitFor(() => expect(menu.contains(document.activeElement)).toBe(true));
    // A dialog the item opened takes focus: the person is no longer on the team.
    act(() => screen.getByRole('button', { name: 'Somewhere else' }).focus());
    expect(channelRow('methods').tabIndex).toBe(0);
    expect(lab.tabIndex).toBe(-1);
  });
});

describe('the channel context menu', () => {
  const lastMessage: CrewMessage = {
    id: 'message-9',
    sequence: '42',
    channel_id: 'chan-methods',
    actor_id: 'person-bob-0000',
    body: 'hello',
    created_at: 1,
    restricted: false,
    source_channels: [],
    attachments: [],
  };

  it('opens on right-click with the copy items', async () => {
    const writeText = spyClipboard();
    renderTeams();
    fireEvent.contextMenu(channelRow('general'));
    const menu = await screen.findByRole('menu');
    expect(within(menu).getAllByRole('menuitem').map(itemLabel)).toEqual([
      sidebarCopy.channelMenu.copyName,
      sidebarCopy.channelMenu.copyId,
    ]);
    fireEvent.click(within(menu).getByRole('menuitem', { name: sidebarCopy.channelMenu.copyName }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('#general'));
  });

  // Chromium sends no `contextmenu` for these keys on macOS, so a test that only fires
  // `contextmenu` says nothing about the keyboard: fire the keys themselves.
  it.each([
    ['Shift+F10', { key: 'F10', shiftKey: true }],
    ['the Menu key', { key: 'ContextMenu' }],
  ])('opens from the keyboard with %s, and Escape returns focus to the row', async (_, keys) => {
    const user = userEvent.setup();
    const writeText = spyClipboard();
    renderTeams();
    const row = channelRow('general');
    act(() => row.focus());
    // A prevented keydown is what keeps Chromium's own dispatch (Linux, Windows) from opening
    // the menu a second time.
    expect(fireEvent.keyDown(row, keys)).toBe(false);
    const menu = await screen.findByRole('menu');
    expect(within(menu).getAllByRole('menuitem').map(itemLabel)).toEqual([
      sidebarCopy.channelMenu.copyName,
      sidebarCopy.channelMenu.copyId,
    ]);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    expect(row).toHaveFocus();
    expect(writeText).not.toHaveBeenCalled();
  });

  it('reaches Copy channel name with the keyboard alone', async () => {
    const user = userEvent.setup();
    const writeText = spyClipboard();
    renderTeams();
    const row = channelRow('general');
    act(() => row.focus());
    fireEvent.keyDown(row, { key: 'F10', shiftKey: true });
    const menu = await screen.findByRole('menu');
    // Opened from the keyboard, the menu lands on its first item, as a native menu does.
    const copyName = within(menu).getByRole('menuitem', {
      name: sidebarCopy.channelMenu.copyName,
    });
    await waitFor(() => expect(copyName).toHaveFocus());
    await user.keyboard('{ArrowDown}');
    expect(
      within(menu).getByRole('menuitem', { name: sidebarCopy.channelMenu.copyId })
    ).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(copyName).toHaveFocus();
    await user.keyboard('{Enter}');
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('#general'));
  });

  it.each([
    ['unmodified F10', { key: 'F10' }],
    ['Ctrl+Shift+F10', { key: 'F10', shiftKey: true, ctrlKey: true }],
    ['Shift with the Menu key', { key: 'ContextMenu', shiftKey: true }],
    ['Cmd with the Menu key', { key: 'ContextMenu', metaKey: true }],
  ])('leaves %s alone', (_, keys) => {
    renderTeams();
    const row = channelRow('general');
    act(() => row.focus());
    expect(fireEvent.keyDown(row, keys)).toBe(true);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('gives every item its letter', async () => {
    const user = userEvent.setup();
    const writeText = spyClipboard();
    renderTeams({
      snapshot: makeSnapshot({ unread: { 'chan-methods': 2 } }),
      messages: [lastMessage],
    });
    fireEvent.contextMenu(channelRow('methods, 2 unread'));
    const menu = await screen.findByRole('menu');
    expect(menuKeys(menu)).toEqual([
      [sidebarCopy.channelMenu.markRead, 'K'],
      [sidebarCopy.channelMenu.copyName, 'C'],
      [sidebarCopy.channelMenu.copyId, 'I'],
    ]);
    act(() => menu.focus());
    await user.keyboard('i');
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('chan-methods'));
  });

  it('copies the channel ID only from the menu', async () => {
    const writeText = spyClipboard();
    renderTeams();
    expect(document.body.textContent).not.toContain('chan-general');
    fireEvent.contextMenu(channelRow('general'));
    const menu = await screen.findByRole('menu');
    fireEvent.click(within(menu).getByRole('menuitem', { name: sidebarCopy.channelMenu.copyId }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('chan-general'));
  });

  it('marks the selected unread channel read at its newest message, without a refresh', async () => {
    const view = renderTeams({
      snapshot: makeSnapshot({ unread: { 'chan-methods': 2 } }),
      messages: [lastMessage],
    });
    fireEvent.contextMenu(channelRow('methods, 2 unread'));
    const menu = await screen.findByRole('menu');
    fireEvent.click(within(menu).getByRole('menuitem', { name: sidebarCopy.channelMenu.markRead }));
    await waitFor(() =>
      expect(view.controller.markRead).toHaveBeenCalledWith('chan-methods', '42')
    );
    expect(view.controller.act).toHaveBeenCalledWith('global', MARK_READ_KEY, expect.any(Function));
    expect(view.controller.refresh).not.toHaveBeenCalled();
  });

  it('offers Mark as read only for the selected channel on its live tail', async () => {
    renderTeams({
      snapshot: makeSnapshot({ unread: { 'chan-methods': 2 } }),
      messages: [lastMessage],
      historyBefore: '40',
    });
    fireEvent.contextMenu(channelRow('methods, 2 unread'));
    const menu = await screen.findByRole('menu');
    expect(
      within(menu).queryByRole('menuitem', { name: sidebarCopy.channelMenu.markRead })
    ).toBeNull();
  });
});

describe('open governance, Browse channels and Delete team (OW-2, OW-4)', () => {
  const openSnapshot = (overrides: Parameters<typeof makeSnapshot>[0] = {}) => {
    const snapshot = makeSnapshot(overrides);
    return { ...snapshot, workspace: { ...snapshot.workspace, governance: 'open' as const } };
  };
  const labMenu = async (user: ReturnType<typeof userEvent.setup>) => {
    await user.click(screen.getByRole('button', { name: 'Analysis Lab options' }));
    return screen.findByRole('menu');
  };

  it('offers the creator Delete team… on a delete_v1 broker, destructive, before support', async () => {
    const user = userEvent.setup();
    const view = renderTeams({ capabilities: ['delete_v1'] });
    const menu = await labMenu(user);
    const names = within(menu).getAllByRole('menuitem').map(itemLabel);
    expect(names.slice(-2)).toEqual([
      sidebarCopy.teamMenu.delete,
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    const item = within(menu).getByRole('menuitem', { name: sidebarCopy.teamMenu.delete });
    expect(item).toHaveAttribute('data-variant', 'destructive');
    await user.click(item);
    expect(view.controller.openDialog).toHaveBeenCalledWith({
      kind: 'confirm',
      confirm: { action: 'delete-team', teamId: TEAM_LAB },
    });
  });

  it('offers no Delete team… to a managed workspace’s member, nor without delete_v1', async () => {
    const user = userEvent.setup();
    const member = renderTeams({
      snapshot: makeSnapshot({ actor: bob }),
      isHost: false,
      capabilities: ['delete_v1'],
    });
    let menu = await labMenu(user);
    expect(within(menu).queryByRole('menuitem', { name: sidebarCopy.teamMenu.delete })).toBeNull();
    member.unmount();

    renderTeams({ capabilities: null });
    menu = await labMenu(user);
    expect(within(menu).queryByRole('menuitem', { name: sidebarCopy.teamMenu.delete })).toBeNull();
  });

  it('lets every member of an open workspace add, rename, browse and delete', async () => {
    const user = userEvent.setup();
    const view = renderTeams(
      {
        snapshot: openSnapshot({
          actor: bob,
          joinable_channels: [{ id: 'chan-hidden', team_id: TEAM_LAB, name: 'imaging' }],
        }),
        isHost: false,
        capabilities: ['open_governance_v1', 'delete_v1'],
      },
      true
    );
    const menu = await labMenu(user);
    expect(within(menu).getAllByRole('menuitem').map(itemLabel)).toEqual([
      sidebarCopy.teamMenu.members('Analysis Lab'),
      sidebarCopy.teamMenu.createChannel,
      sidebarCopy.teamMenu.addPeople('Analysis Lab'),
      sidebarCopy.teamMenu.rename,
      sidebarCopy.teamMenu.browse('Analysis Lab'),
      sidebarCopy.teamMenu.delete,
      sidebarCopy.teamMenu.copyForSupport,
    ]);
    expect(menuKeys(menu).map(([, key]) => key)).toEqual([
      'M',
      'N',
      'P',
      'R',
      'B',
      'Backspace',
      'O',
    ]);
    await user.keyboard('o');
    expect(menuKeys(await openSupportMenu())).toEqual([[sidebarCopy.teamMenu.copyId, 'I']]);
    await user.keyboard('{Escape}');
    // The quiet row stands where the member hint was: everything in an open workspace is a Join away.
    const lab = header('Analysis Lab, 4 channels').closest('[data-crew-team]') as HTMLElement;
    expect(lab.querySelector('[data-crew-member-hint]')).toBeNull();
    const browse = within(lab).getByRole('button', { name: sidebarCopy.channel.browse });
    expect(browse).toHaveAttribute('data-crew-row', `browse:${TEAM_LAB}`);
    fireEvent.click(browse);
    expect(view.controller.openDialog).toHaveBeenCalledWith({
      kind: 'browse-channels',
      teamId: TEAM_LAB,
    });
  });

  it('offers Browse only where the open workspace lists something to join in that team', () => {
    renderTeams({
      snapshot: openSnapshot({
        actor: bob,
        joinable_channels: [{ id: 'chan-other', team_id: TEAM_SC, name: 'atlas' }],
      }),
      isHost: false,
      capabilities: ['open_governance_v1'],
    });
    const lab = header('Analysis Lab, 4 channels').closest('[data-crew-team]') as HTMLElement;
    expect(within(lab).queryByRole('button', { name: sidebarCopy.channel.browse })).toBeNull();
    const sc = header('single-cell, 1 channel').closest('[data-crew-team]') as HTMLElement;
    expect(
      within(sc).getByRole('button', { name: sidebarCopy.channel.browse })
    ).toBeInTheDocument();
  });
});
