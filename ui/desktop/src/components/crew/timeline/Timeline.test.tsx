import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { CrewMessage } from '../crewApi';
import { identityCopy } from '../identity';
import { useCrew } from '../state/CrewControllerContext';
import { notePostOutcomeForTests, type PostOutcome } from '../state/crewSend';
import { timelineCopy } from './copy';
import { HISTORY_PAGE_SIZE } from './groupMessages';
import { PENDING_POST_TIMEOUT_MS, Timeline } from './Timeline';
import type { AttachmentSlotState } from './TimelineContext';
import { TimelineCopyProvider, useTimelineCopy } from './TimelineCopy';
import {
  ID,
  MACHINE_STRING,
  channel,
  installResizeObserverStub,
  makeController,
  message,
  pointerAnywhere,
  renderWithController,
  run,
  snapshotFor,
} from './timelineTestUtils';
import { AUTO_READ_DWELL_MS, AUTO_READ_MIN_INTERVAL_MS } from './useAutoMarkRead';
import { OPENING_QUIET_MS, OPENING_STALL_MS } from './useOpening';
import { ChannelHeader } from '../channel/ChannelHeader';
import { channelHeaderCopy } from '../channel/headerCopy';
import { Composer } from '../composer/Composer';
import { sidebarCopy } from '../sidebar/copy';
import { itemLabel, menuKeys } from '../test/menuKeys';

// The composer's upload hook lists this channel's transfers; nothing here uploads.
vi.mock('../crewTransfers', () => ({
  beginTransfer: vi.fn(),
  listTransfers: vi.fn(async () => []),
  pauseTransfer: vi.fn(),
  resumeTransfer: vi.fn(),
  forgetTransfer: vi.fn(),
  previewAttachment: vi.fn(),
  clearPublishedTransfers: vi.fn(),
}));

/**
 * The timeline against a stand-in controller (ui-redesign-spec, "The timeline"
 * and the copy deck's Timeline table). jsdom has no layout, no
 * IntersectionObserver and no container queries, so what is asserted here is
 * the accessibility tree, the controller calls and the pinned strings.
 */

const page = (count: number): CrewMessage[] =>
  Array.from({ length: count }, (_, index) =>
    message({
      id: `p-${index}`,
      body: `message ${index}`,
      at: new Date(2026, 8, 22, 9, index % 60),
    })
  );

/**
 * The live tail has stopped growing long enough to count as arrived. Tests hand
 * the timeline a whole list at once, which it cannot tell from the first frames
 * of a stream (the observer sends one message per frame), so a list that is
 * neither empty nor a full page opens after `OPENING_QUIET_MS`. Needs fake timers.
 */
function openFully() {
  act(() => {
    vi.advanceTimersByTime(OPENING_QUIET_MS);
  });
}

/** A message posted after the page opened: a live arrival. */
const postedNow = (overrides: Partial<CrewMessage> = {}) =>
  message({ at: new Date(Date.now() + 1000), ...overrides });

function timelineRoot(): HTMLElement {
  const root = document.querySelector<HTMLElement>('.crew-timeline');
  if (!root) throw new Error('no timeline rendered');
  return root;
}

installResizeObserverStub();

afterEach(() => {
  vi.useRealTimers();
});

describe('the channel’s start', () => {
  it('shows the pinned intro when the start is loaded, with the creator by name', () => {
    vi.useFakeTimers();
    renderWithController(<Timeline />, makeController({ messages: [message()] }));
    // Until the tail has arrived its place is kept, claiming nothing.
    expect(screen.queryByRole('heading', { name: 'Welcome to #general' })).toBeNull();
    openFully();
    expect(screen.getByText('Welcome to #general')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Welcome to #general' })).toBeInTheDocument();
    const intro = screen.getByText('Welcome to #general').parentElement as HTMLElement;
    expect(intro).toHaveTextContent('Alice Chen (@alice) created this channel.');
  });

  it('offers Add people to the owner only, through the add-people dialog intent', async () => {
    const controller = makeController();
    renderWithController(<Timeline />, controller);
    await userEvent.click(screen.getByRole('button', { name: timelineCopy.introAddPeople }));
    expect(controller.openDialog).toHaveBeenCalledWith({
      kind: 'add-people',
      target: 'channel',
      targetId: ID.general,
    });

    const member = makeController({
      snapshot: snapshotFor({
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
      }),
    });
    renderWithController(<Timeline />, member);
    expect(screen.getAllByText('Welcome to #general')).toHaveLength(2);
    expect(screen.getAllByRole('button', { name: timelineCopy.introAddPeople })).toHaveLength(1);
  });

  it('tells a member only whom to ask for other channels: the host (T-28, Q2-64)', () => {
    const member = makeController({
      snapshot: snapshotFor({
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
      }),
    });
    renderWithController(<Timeline />, member);
    // The host in the authority form, as Members and About name them: one person, one spelling
    // on every channel surface (Q4-21). A bare "@alice" left Jack asking who that was.
    expect(
      screen.getByText('Ask Alice Chen (@alice) to add you to other channels.', { exact: true })
    ).toBeInTheDocument();
    // The sidebar already says how other channels appear; the intro does not repeat it.
    expect(screen.queryByText(/Only channels you’ve been added to/)).toBeNull();
  });

  it('points a member of an open workspace to Browse channels, not to the host (OW-2, OW-3)', () => {
    // A member came in to every team and channel, and joins the rest from the workspace menu:
    // nobody has to add them.
    const member = makeController({
      snapshot: snapshotFor({
        workspace: {
          id: ID.workspace,
          host_uid: 1000,
          mode: 'private',
          policy_epoch: 1,
          governance: 'open',
        },
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
      }),
    });
    const view = renderWithController(<Timeline />, member);
    expect(
      screen.getByText('To join other channels, choose Browse channels… in the workspace menu.', {
        exact: true,
      })
    ).toBeInTheDocument();
    // The words of the menu item it names.
    expect(timelineCopy.introBrowseChannels).toContain(sidebarCopy.workspaceMenu.browse);
    expect(screen.queryByText(/add you to other channels/)).toBeNull();
    view.unmount();

    // The host of an open workspace is told nothing, as in a managed one.
    renderWithController(
      <Timeline />,
      makeController({
        snapshot: snapshotFor({
          workspace: {
            id: ID.workspace,
            host_uid: 1000,
            mode: 'private',
            policy_epoch: 1,
            governance: 'open',
          },
        }),
      })
    );
    expect(screen.getByText('Welcome to #general')).toBeInTheDocument();
    expect(screen.queryByText(timelineCopy.introBrowseChannels)).toBeNull();
  });

  it('names a host who has not chosen a name by the handle alone (Q4-21)', () => {
    const member = makeController({
      snapshot: snapshotFor({
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
        principals: [
          { id: ID.alice, uid: 1000, username: 'alice', nickname: 'alice' },
          { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
        ],
      }),
    });
    renderWithController(<Timeline />, member);
    expect(
      screen.getByText('Ask @alice to add you to other channels.', { exact: true })
    ).toBeInTheDocument();
  });

  it('offers one action for one intent: Invite while the host is alone, Add people after (Q4-23)', async () => {
    // Alone in the workspace: only the setup line's Invite, never "Add people" over it.
    const alone = makeController({
      isHost: true,
      snapshot: snapshotFor({
        principals: [{ id: ID.alice, uid: 1000, username: 'alice', nickname: 'Alice Chen' }],
      }),
    });
    const view = renderWithController(<Timeline />, alone);
    expect(screen.getByTestId('crew-setup-invite-nudge')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Invite people to / })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: timelineCopy.introAddPeople })).toBeNull();
    view.unmount();

    // Someone asked to join: the invite step is done, so Add people is the one action.
    const asked = makeController({
      isHost: true,
      snapshot: snapshotFor({
        principals: [{ id: ID.alice, uid: 1000, username: 'alice', nickname: 'Alice Chen' }],
        pending_joins: [{ id: 'join-1' } as never],
      }),
    });
    const second = renderWithController(<Timeline />, asked);
    expect(screen.getByRole('button', { name: timelineCopy.introAddPeople })).toBeInTheDocument();
    expect(screen.queryByTestId('crew-setup-invite-nudge')).toBeNull();
    second.unmount();

    // With others in the workspace: only Add people.
    renderWithController(<Timeline />, makeController({ isHost: true }));
    expect(screen.getByRole('button', { name: timelineCopy.introAddPeople })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Invite people to / })).toBeNull();
  });

  it('names the host, not the channel’s owner, and tells the host nothing', () => {
    const member = makeController({
      snapshot: snapshotFor({
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
      }),
      channel: { ...channel, owner_id: ID.carol, created_by: ID.carol },
    });
    const { unmount } = renderWithController(<Timeline />, member);
    expect(
      screen.getByText('Ask Alice Chen (@alice) to add you to other channels.')
    ).toBeInTheDocument();
    unmount();
    renderWithController(<Timeline />, makeController());
    expect(screen.getByText('Welcome to #general')).toBeInTheDocument();
    expect(screen.queryByText(/add you to other channels/)).toBeNull();
  });

  it('names no host it cannot name, and never an ID', () => {
    const member = makeController({
      snapshot: snapshotFor({
        workspace: { id: ID.workspace, host_uid: 4242, mode: 'private', policy_epoch: 1 },
        actor: { id: ID.bob, uid: 1001, username: 'bob', nickname: 'Bob Lee' },
      }),
      channel: { ...channel, owner_id: ID.gone },
    });
    renderWithController(<Timeline />, member);
    expect(screen.getByText('Welcome to #general')).toBeInTheDocument();
    expect(screen.queryByText(/add you to other channels/)).toBeNull();
    expect(timelineRoot().innerHTML).not.toMatch(MACHINE_STRING);
  });

  it('never offers a second “Ask my agent” — the composer’s is the only one', () => {
    renderWithController(<Timeline />, makeController());
    expect(screen.queryByRole('button', { name: /ask my agent/i })).toBeNull();
  });

  it('shows still status text until messages load', () => {
    vi.useFakeTimers();
    renderWithController(<Timeline />, makeController({ messagesLoaded: false }));
    const log = screen.getByRole('log', { name: 'general messages' });
    expect(log).toHaveAttribute('aria-busy', 'true');
    expect(screen.queryByText('Welcome to #general')).toBeNull();
    expect(document.querySelector('.crew-skeleton-row')).toBeNull();
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(document.querySelector('.crew-skeleton-row')).toBeNull();
    expect(within(log).getByText(timelineCopy.loadingMessages)).toBeInTheDocument();
  });

  it('renders nothing without a verified snapshot and channel', () => {
    renderWithController(<Timeline />, makeController({ snapshot: null, channel: null }));
    expect(document.querySelector('.crew-timeline')).toBeNull();
  });
});

describe('the log', () => {
  it('is a focusable log named for the channel, silent and busy until its messages have arrived, then polite (as a log is)', () => {
    vi.useFakeTimers();
    renderWithController(<Timeline />, makeController({ messages: [message()] }));
    const log = screen.getByRole('log', { name: 'general messages' });
    expect(log).toHaveAttribute('tabindex', '0');
    // The opening streams in without being read out, message by message (T-56).
    expect(log).toHaveAttribute('aria-live', 'off');
    expect(log).toHaveAttribute('aria-busy', 'true');
    openFully();
    expect(log).not.toHaveAttribute('aria-busy');
    // Polite once a frame has been drawn with the opening in it, not in the same commit. Polite
    // is the log role's own default, so the attribute goes rather than reading "polite": a modal's
    // `hideOthers` keeps any element carrying `aria-live` in the tree behind it (Q2-13).
    expect(log).toHaveAttribute('aria-live', 'off');
    act(() => {
      vi.advanceTimersByTime(64);
    });
    expect(log).not.toHaveAttribute('aria-live');
    expect(timelineRoot().querySelector('.biorouter-scroll-fade-top')).not.toBeNull();
  });

  it('describes its keyboard model, which nothing on screen shows (T-64)', () => {
    renderWithController(<Timeline />, makeController({ messages: [message()] }));
    const log = screen.getByRole('log', { name: 'general messages' });
    expect(log).toHaveAttribute('aria-description', timelineCopy.logDescription);
    expect(timelineCopy.logDescription).toMatch(/Up and Down/);
    expect(timelineCopy.logDescription).toMatch(/Tab reaches the message’s actions/);
  });

  it('names every row by its author and its own time, with the full date for a screen reader', () => {
    const messages = [
      message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2) }),
      message({ id: 'b', body: 'Plot next?', at: new Date(2026, 8, 22, 10, 3) }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const [head, continuation] = screen
      .getAllByRole('group')
      .filter((node) => node.hasAttribute('data-crew-row'));
    expect(head).toHaveAccessibleName('Bob Lee @bob 10:02 AM, Tuesday, September 22, 2026');
    // A continuation has no author of its own on screen: it is named by the head's author.
    expect(continuation).toHaveAccessibleName('Bob Lee @bob 10:03 AM, Tuesday, September 22, 2026');
    expect(within(continuation).getByText('Plot next?')).toBeInTheDocument();
    // The date is in the time itself, not only in a hover tooltip.
    const time = within(head).getAllByText('10:02 AM')[0].closest('time') as HTMLElement;
    expect(time.querySelector('.sr-only')).toHaveTextContent(', Tuesday, September 22, 2026');
  });

  it('names each row’s actions for its message, so no two read the same (T-56)', () => {
    const messages = [
      message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2) }),
      message({ id: 'b', body: 'Plot next?', at: new Date(2026, 8, 22, 10, 3) }),
      message({
        id: 'c',
        body: 'Done.',
        actor_id: ID.carol,
        at: new Date(2026, 8, 22, 10, 4),
      }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const copies = screen
      .getAllByRole('button', { name: /^Copy text/, hidden: true })
      .map((button) => button.getAttribute('aria-label'));
    expect(copies).toEqual([
      timelineCopy.copyTextOf('Bob Lee', '10:02 AM'),
      timelineCopy.copyTextOf('Bob Lee', '10:03 AM'),
      timelineCopy.copyTextOf('@carol', '10:04 AM'),
    ]);
    const more = screen
      .getAllByRole('button', { name: /^More actions/, hidden: true })
      .map((button) => button.getAttribute('aria-label'));
    expect(new Set(more).size).toBe(3);
    expect(more[0]).toBe(timelineCopy.moreActionsFor('Bob Lee', '10:02 AM'));
  });

  it('tells two rows of one minute apart in their action names (Q2-57)', () => {
    const messages = [
      message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2, 5) }),
      message({ id: 'b', body: 'Plot next?', at: new Date(2026, 8, 22, 10, 2, 40) }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const copies = screen
      .getAllByRole('button', { name: /^Copy text/, hidden: true })
      .map((button) => button.getAttribute('aria-label'));
    expect(copies).toEqual([
      'Copy text of Bob Lee’s message, 10:02 AM, 1 of 2',
      'Copy text of Bob Lee’s message, 10:02 AM, 2 of 2',
    ]);
    const more = screen
      .getAllByRole('button', { name: /^More actions/, hidden: true })
      .map((button) => button.getAttribute('aria-label'));
    expect(more).toEqual([
      'More actions for Bob Lee’s message, 10:02 AM, 1 of 2',
      'More actions for Bob Lee’s message, 10:02 AM, 2 of 2',
    ]);
  });

  it('groups a person’s messages under one head with a short time and the full date in a tooltip', async () => {
    const messages = [
      message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2) }),
      message({ id: 'b', body: 'Plot next?', at: new Date(2026, 8, 22, 10, 3) }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const articles = screen.getAllByRole('article');
    expect(articles).toHaveLength(1);
    expect(articles[0]).toHaveAccessibleName(/Bob Lee.*10:02 AM/);
    expect(within(articles[0]).getByText('Counts are in.')).toBeInTheDocument();
    expect(within(articles[0]).getByText('Plot next?')).toBeInTheDocument();
    const time = within(articles[0]).getAllByText('10:02 AM')[0].closest('time') as HTMLElement;
    expect(time).not.toBeNull();
    await userEvent.hover(time);
    expect(await screen.findByRole('tooltip')).toHaveTextContent(
      'Tuesday, September 22, 2026 at 10:02 AM'
    );
  });

  it('reads an agent’s post as the agent, never as its owner', () => {
    const messages = [
      message({ id: 'h', actor_id: ID.bob, body: 'Can you sum the columns?' }),
      message({ id: 'mine', actor_id: ID.alice, run_id: ID.run, body: 'The totals are 1.80.' }),
      message({ id: 'theirs', actor_id: ID.bob, run_id: ID.runB, body: 'Plot attached.' }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const [human, mine, theirs] = screen.getAllByRole('article');
    expect(human).not.toHaveTextContent(timelineCopy.agentBadge);
    expect(mine).toHaveTextContent(`${identityCopy.yourAgent} @alice${timelineCopy.agentBadge}`);
    expect(theirs).toHaveTextContent(`Bob Lee's agent @bob${timelineCopy.agentBadge}`);
    // The agent tile is square with the Bot glyph; a person's is a circle with initials.
    expect(mine.querySelector('[data-slot="avatar"]')).toHaveAttribute('data-shape', 'square');
    expect(human.querySelector('[data-slot="avatar"]')).toHaveAttribute('data-shape', 'circle');
    // One initial at every avatar size (Q3-62).
    expect(human.querySelector('[data-slot="avatar"]')).toHaveTextContent(/^B$/);
  });

  it('names a former author from the names their messages came with, not as “Unknown member”', () => {
    renderWithController(
      <Timeline />,
      makeController({
        messages: [message({ actor_id: ID.gone, body: 'before I left' })],
        people: { [ID.gone]: { username: 'dan', display_name: 'Dan Wu', active: false } },
      })
    );
    const article = screen.getByRole('article');
    expect(article).toHaveTextContent('Dan Wu');
    expect(article).toHaveTextContent(`· ${identityCopy.formerMember}`);
    expect(article).not.toHaveTextContent(identityCopy.unknownMember);
    expect(timelineRoot().innerHTML).not.toContain(ID.gone);
  });

  it('names an author it does not know as “Unknown member”, never by ID', () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ actor_id: ID.gone, body: 'hello' })] })
    );
    expect(screen.getByRole('article')).toHaveTextContent(identityCopy.unknownMember);
    expect(timelineRoot().innerHTML).not.toContain(ID.gone);
  });

  it('shows Restricted only where a message differs from its channel', () => {
    const messages = [
      message({ id: 'r', restricted: true, body: 'private note' }),
      message({ id: 'p', restricted: false, body: 'open note', actor_id: ID.carol }),
    ];
    const { unmount } = renderWithController(<Timeline />, makeController({ messages }));
    expect(screen.getAllByText(timelineCopy.restricted)).toHaveLength(1);
    // One hidden run holds the whole name (UXN-15: two read "Restricted : only…" in Chrome).
    expect(
      screen.getByText(`${timelineCopy.restricted}: ${timelineCopy.restrictedTooltip}`)
    ).toHaveClass('sr-only');
    unmount();

    renderWithController(
      <Timeline />,
      makeController({ messages, channel: { ...channel, classification: 'restricted' } })
    );
    expect(screen.queryByText(timelineCopy.restricted)).toBeNull();
  });

  it('divides days and draws the New line in accent, before the first unread message', () => {
    const messages = [
      message({ id: 'a', sequence: 's1', at: new Date(2025, 5, 3, 9, 0) }),
      message({ id: 'b', sequence: 's2', at: new Date(2026, 8, 22, 9, 0), body: 'fresh' }),
    ];
    renderWithController(
      <Timeline />,
      makeController({
        messages,
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 's1' },
          unread: { [ID.general]: 1 },
        }),
      })
    );
    expect(screen.getByRole('separator', { name: 'June 3, 2025' })).toBeInTheDocument();
    const newLine = screen.getByRole('separator', { name: timelineCopy.newLineLabel });
    // The first unread message is its day's first: "New" rides the day's band, in accent.
    const band = document.querySelector<HTMLElement>(".crew-day-label[data-new='true']")!;
    expect(band).toHaveAttribute('role', 'separator');
    expect(within(band).getByText(timelineCopy.newLine)).toHaveClass('text-text-accent');
    expect(band.outerHTML).not.toMatch(/danger/);
    // The line sits right before the unread message.
    const fresh = screen.getByText('fresh');
    expect(newLine.compareDocumentPosition(fresh) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('draws the New line in accent mid-day, before the first unread message', () => {
    const messages = [
      message({ id: 'a', sequence: 's1', at: new Date(2026, 8, 22, 9, 0) }),
      message({ id: 'b', sequence: 's2', at: new Date(2026, 8, 22, 9, 30), body: 'fresh' }),
    ];
    renderWithController(
      <Timeline />,
      makeController({
        messages,
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 's1' },
          unread: { [ID.general]: 1 },
        }),
      })
    );
    const newLine = screen.getByRole('separator', { name: timelineCopy.newLineLabel });
    expect(within(newLine).getByText(timelineCopy.newLine)).toHaveClass('text-text-accent');
    expect(newLine.outerHTML).not.toMatch(/danger/);
    const fresh = screen.getByText('fresh');
    expect(newLine.compareDocumentPosition(fresh) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('puts “New” on the day’s rule when the first unread message is the day’s first (Q2-53)', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2027, 0, 1, 12, 0));
    const messages = [
      message({ id: 'a', sequence: 's1', at: new Date(2025, 5, 3, 9, 0) }),
      message({ id: 'b', sequence: 's2', at: new Date(2026, 8, 22, 9, 0), body: 'fresh' }),
    ];
    renderWithController(
      <Timeline />,
      makeController({
        messages,
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 's1' },
          unread: { [ID.general]: 1 },
        }),
      })
    );
    // One line, not two 30px apart: the day's own band, its hairline in accent with "New" at its
    // end. A screen reader meets "New messages" once, right before the day.
    const band = document.querySelector<HTMLElement>(".crew-day-label[data-new='true']")!;
    expect(band).toHaveAttribute('role', 'separator');
    expect(band).toHaveAccessibleName('September 22, 2026');
    expect(within(band).getByText(timelineCopy.newLine)).toHaveClass('text-text-accent');
    expect(document.querySelector('.crew-new-divider')).toBeNull();
    expect(screen.getAllByRole('separator', { name: timelineCopy.newLineLabel })).toHaveLength(1);
    const newLine = screen.getByRole('separator', { name: timelineCopy.newLineLabel });
    expect(newLine.compareDocumentPosition(band) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const fresh = screen.getByText('fresh');
    expect(newLine.compareDocumentPosition(fresh) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('relabels Today as Yesterday at midnight, with nothing new arriving', () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    vi.setSystemTime(new Date(2026, 8, 22, 23, 59, 30));
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ at: new Date(2026, 8, 22, 9, 0) })] })
    );
    expect(screen.getByRole('separator', { name: 'Today' })).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.getByRole('separator', { name: 'Yesterday' })).toBeInTheDocument();
  });

  it('keeps the New line where it was when the channel opened', () => {
    const messages = [message({ id: 'a', sequence: 's1' }), message({ id: 'b', sequence: 's2' })];
    const opened = makeController({
      messages,
      snapshot: snapshotFor({ read_positions: { [ID.general]: 's1' } }),
    });
    const { rerenderWith } = renderWithController(<Timeline />, opened);
    expect(screen.getByRole('separator', { name: timelineCopy.newLineLabel })).toBeInTheDocument();
    // The channel was marked read; a new state frame moves the position.
    rerenderWith({
      ...opened,
      snapshot: snapshotFor({ read_positions: { [ID.general]: 's2' } }),
    });
    expect(screen.getByRole('separator', { name: timelineCopy.newLineLabel })).toBeInTheDocument();
  });

  it('folds an agent’s tool updates behind “Show details”', async () => {
    const messages = [
      message({ id: 't', actor_id: ID.alice, run_id: ID.run, body: 'Task: Sum the columns' }),
      message({ actor_id: ID.alice, run_id: ID.run, body: 'Using crew__request' }),
      message({
        actor_id: ID.alice,
        run_id: ID.run,
        body: 'Tool failed: blob.read. Inspect the task conversation for details.',
      }),
      message({ actor_id: ID.alice, run_id: ID.run, body: 'The totals are 1.80.' }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    expect(screen.queryByText(/Tool failed/)).toBeNull();
    expect(screen.getByText('The totals are 1.80.')).toBeInTheDocument();
    const details = screen.getByRole('button', { name: timelineCopy.showDetails });
    expect(details).toHaveAccessibleDescription(timelineCopy.detailsSummary(2));
    await userEvent.click(details);
    expect(screen.getByText('Using crew__request')).toBeInTheDocument();
    expect(screen.getByText(/Tool failed: blob\.read/)).toBeInTheDocument();
  });

  it('passes each message to the attachments slot', () => {
    const renderAttachments = vi.fn((item: CrewMessage) => <span>{`files for ${item.body}`}</span>);
    renderWithController(
      <Timeline renderAttachments={renderAttachments} />,
      makeController({ messages: [message({ body: 'see file', attachments: ['blob-1'] })] })
    );
    expect(screen.getByText('files for see file')).toBeInTheDocument();
  });

  it('tells the attachments slot whether its row is the active one, so its controls are Tab stops only then (Q3-05)', () => {
    const renderAttachments = vi.fn((item: CrewMessage, slot: AttachmentSlotState) => (
      <button type="button" tabIndex={slot.active ? 0 : -1}>{`Save ${item.body}`}</button>
    ));
    const messages = [
      message({ id: 'f1', body: 'one.csv', attachments: ['b1'] }),
      message({ id: 'f2', body: 'two.csv', actor_id: ID.carol, attachments: ['b2'] }),
    ];
    renderWithController(
      <Timeline renderAttachments={renderAttachments} />,
      makeController({ messages })
    );
    const save = (name: string) => screen.getByRole('button', { name: `Save ${name}` });
    expect(save('one.csv').tabIndex).toBe(-1);
    expect(save('two.csv').tabIndex).toBe(-1);

    const log = screen.getByRole('log');
    act(() => log.focus());
    fireEvent.keyDown(log, { key: 'ArrowUp' });
    expect(save('two.csv').tabIndex).toBe(0);
    expect(save('one.csv').tabIndex).toBe(-1);

    // A pointer focus on a card's control makes its row the active one.
    act(() => save('one.csv').focus());
    expect(save('one.csv').tabIndex).toBe(0);
    expect(save('two.csv').tabIndex).toBe(-1);
  });

  describe('the viewer’s own agent, posting from one of their chats (Q3-22)', () => {
    const chats = new Map([[ID.run, { title: 'Assay results summary', sessionId: ID.session }]]);

    it('heads its posts “Your agent · {chat title}”, the title opening that chat', async () => {
      const messages = [
        message({ id: 'mine', actor_id: ID.alice, run_id: ID.run, body: 'Summary posted.' }),
      ];
      renderWithController(<Timeline ownAgentChats={chats} />, makeController({ messages }));
      const [post] = screen.getAllByRole('article');
      expect(post).toHaveTextContent(
        `${identityCopy.yourAgent} · Assay results summary${timelineCopy.agentBadge}`
      );
      expect(post).not.toHaveTextContent('@alice');
      const open = within(post).getByRole('button', { name: 'Assay results summary' });
      // In the Tab order only on the active row, like the row's other controls.
      expect(open.tabIndex).toBe(-1);
      await userEvent.setup(pointerAnywhere).click(open);
      expect(screen.getByTestId('location')).toHaveTextContent(
        `/pair?resumeSessionId=${encodeURIComponent(ID.session)}`
      );
      // The row is still named by who posted and when.
      expect(
        screen.getByRole('group', { name: /^Your agent · Assay results summary/ })
      ).toBeInTheDocument();
    });

    it('never names another person’s agent by a chat, even one listed under its run', () => {
      // A run ID that another person's agent posted under can never be one of the viewer's
      // grants; if a map held it anyway, the head would still read as that person's agent.
      const messages = [
        message({ id: 'theirs', actor_id: ID.bob, run_id: ID.run, body: 'Plot attached.' }),
        message({ id: 'task', actor_id: ID.alice, run_id: ID.runB, body: 'Task: plot' }),
      ];
      renderWithController(<Timeline ownAgentChats={chats} />, makeController({ messages }));
      const [theirs, task] = screen.getAllByRole('article');
      expect(theirs).toHaveTextContent(`Bob Lee's agent @bob${timelineCopy.agentBadge}`);
      expect(theirs).not.toHaveTextContent('Assay results summary');
      // The viewer's agent under a run with no titled chat keeps the plain head.
      expect(task).toHaveTextContent(`${identityCopy.yourAgent} @alice${timelineCopy.agentBadge}`);
    });
  });

  it('renders no machine ID anywhere in its DOM', () => {
    const uuid = (n: number) => `0000000${n}-0000-4000-8000-00000000000${n}`;
    const messages = [
      message({ id: uuid(1), sequence: uuid(2), actor_id: ID.bob, body: 'hello' }),
      message({ id: uuid(3), actor_id: ID.gone, body: 'from a stranger' }),
      message({ id: uuid(4), actor_id: ID.alice, run_id: ID.run, body: 'Task: Plot it' }),
      message({ id: uuid(5), actor_id: ID.alice, run_id: ID.run, body: 'Using crew__request' }),
    ];
    renderWithController(
      <Timeline />,
      makeController({
        messages,
        runs: [run({ status: 'failed', error: 'Model refused' })],
        snapshot: snapshotFor({ read_positions: { [ID.general]: uuid(2) } }),
      })
    );
    const html = timelineRoot().innerHTML;
    expect(html).not.toMatch(MACHINE_STRING);
  });
});

/**
 * QA M2: a message that mentions you read like any other. QA M3: an agent's tool updates and a
 * message's Copy are the two places a body's text reaches the screen or the clipboard without the
 * markdown step.
 */
describe('mentions and hidden characters in rows', () => {
  it('names a row that mentions the viewer, and no other row', () => {
    renderWithController(
      <Timeline />,
      makeController({
        messages: [
          message({ id: 'to-you', body: 'Hey @Alice, the plate is ready.' }),
          message({ id: 'other', actor_id: ID.carol, body: 'Thanks @bob.' }),
          message({ id: 'yours', actor_id: ID.alice, body: 'Noting this for @alice.' }),
          message({ id: 'in-code', body: 'Try `@alice`.', at: new Date(2026, 8, 22, 10, 30) }),
        ],
      })
    );
    const named = screen
      .getAllByRole('group')
      .filter((row) => row.hasAttribute('data-crew-row'))
      .map((row) => /mentions you$/.test(row.getAttribute('aria-labelledby') ? nameOf(row) : ''));
    expect(named).toEqual([true, false, false, false]);
    expect(screen.getAllByText('@Alice')[0]).toHaveClass('crew-md-mention');
  });

  /**
   * CLIDOCS-F2: an agent's result ends with the daemon's line naming whose file it read, and that
   * person was marked as mentioned in every result that read their file.
   */
  it('never names a row by the daemon’s Source line, which still shows the name', () => {
    const source = 'Source: `plate.csv`, shared by Alice Chen (@alice) at 2:20 AM UTC-7.';
    renderWithController(
      <Timeline />,
      makeController({
        messages: [
          message({ id: 't', actor_id: ID.bob, run_id: ID.runB, body: 'Task: Sum the plate' }),
          message({
            id: 'result',
            actor_id: ID.bob,
            run_id: ID.runB,
            body: `The totals are 1.80.\n\n${source}`,
          }),
          message({
            id: 'asked',
            actor_id: ID.bob,
            run_id: ID.runB,
            body: `@alice, the totals are 1.80.\n\n${source}`,
            at: new Date(2026, 8, 22, 10, 40),
          }),
        ],
      })
    );
    const named = screen
      .getAllByRole('group')
      .filter((row) => row.hasAttribute('data-crew-row'))
      .map((row) => /mentions you$/.test(row.getAttribute('aria-labelledby') ? nameOf(row) : ''));
    expect(named).toEqual([false, false, true]);
    // The line is drawn as it is, the name in it plain.
    expect(screen.getAllByText(/shared by Alice Chen \(@alice\)/)).toHaveLength(2);
    expect(document.querySelectorAll('.crew-md-mention')).toHaveLength(1);
  });

  it('shows the hidden characters of an agent’s tool update', async () => {
    const { container } = renderWithController(
      <Timeline />,
      makeController({
        messages: [
          message({ id: 't', actor_id: ID.alice, run_id: ID.run, body: 'Task: List the files' }),
          message({
            id: 'trace',
            actor_id: ID.alice,
            run_id: ID.run,
            body: 'Requested remote.execute: ls \u{202E}txt.exe',
          }),
          message({ actor_id: ID.alice, run_id: ID.run, body: 'Listed.' }),
        ],
      })
    );
    await userEvent
      .setup(pointerAnywhere)
      .click(screen.getByRole('button', { name: timelineCopy.showDetails }));
    const line = container.querySelector('.crew-trace-line') as HTMLElement;
    expect(line).toHaveAttribute('dir', 'auto');
    expect(line.textContent).toBe('Requested remote.execute: ls \\u{202e}txt.exe');
  });

  it('copies the bytes that were sent, not what is drawn', async () => {
    const body = 'invoice_\u{202E}gnp.exe for @cre\u{200B}w_alice';
    renderWithController(<Timeline />, makeController({ messages: [message({ body })] }));
    const user = userEvent.setup(pointerAnywhere);
    const writeText = vi.spyOn(navigator.clipboard, 'writeText');
    await user.click(screen.getByRole('button', { name: /^Copy text of Bob Lee’s message/ }));
    expect(writeText).toHaveBeenCalledWith(body);
  });
});

/**
 * UXN-15: every row named itself by a "mentions you" id that only a row mentioning the viewer
 * carries, and a continuation's time was named by a <time> holding its drawn "2:15" as well as
 * its spoken "2:15 PM, Monday…".
 */
/**
 * UXN-12: opening the details pane narrowed the log, its rows reflowed taller, and the newest
 * message sat under the composer at an older place for about a second. The scroll area's anchor
 * follows only a change of its height.
 */
describe('a change of the log’s width', () => {
  function recordResizeObservers() {
    const observers: { callback: () => void; targets: Element[] }[] = [];
    class Recording {
      private readonly entry: { callback: () => void; targets: Element[] };
      constructor(callback: () => void) {
        this.entry = { callback, targets: [] };
        observers.push(this.entry);
      }
      observe(target: Element) {
        this.entry.targets.push(target);
      }
      unobserve() {}
      disconnect() {
        this.entry.targets = [];
      }
    }
    vi.stubGlobal('ResizeObserver', Recording);
    return (target: Element) => {
      for (const entry of observers)
        if (entry.targets.includes(target)) act(() => entry.callback());
    };
  }
  function viewportOf(): HTMLElement {
    const viewport = document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (!viewport) throw new Error('no viewport');
    return viewport;
  }
  afterEach(() => {
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      }
    );
  });

  it('keeps a reader at the bottom there when the log narrows', () => {
    const resize = recordResizeObservers();
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ id: 'a' }), message({ id: 'b', body: 'Newest.' })] })
    );
    const viewport = viewportOf();
    const scrollTo = vi.fn();
    viewport.scrollTo = scrollTo as typeof viewport.scrollTo;
    Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 2_400 });
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 520 });
    resize(viewport);
    expect(scrollTo).toHaveBeenCalledWith(expect.objectContaining({ top: 2_400 }));
    // The same width again is no reflow: nothing moves.
    scrollTo.mockClear();
    resize(viewport);
    expect(scrollTo).not.toHaveBeenCalled();
  });

  it('leaves a reader who scrolled up where they are', () => {
    const resize = recordResizeObservers();
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ id: 'a' }), message({ id: 'b', body: 'Newest.' })] })
    );
    const viewport = viewportOf();
    const scrollTo = vi.fn();
    viewport.scrollTo = scrollTo as typeof viewport.scrollTo;
    Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 20_000 });
    Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 600 });
    // The scroll area sees its height first, as a laid-out page has it, then the reader scrolls up.
    resize(viewport);
    viewport.scrollTop = 0;
    fireEvent.scroll(viewport);
    scrollTo.mockClear();
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 520 });
    resize(viewport);
    expect(scrollTo).not.toHaveBeenCalled();
  });
});

describe('what every row is named by', () => {
  it('names every group and row only by ids that are in the document', () => {
    renderWithController(
      <Timeline />,
      makeController({
        messages: [
          message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2) }),
          message({ id: 'b', body: 'Hey @alice, plot next?', at: new Date(2026, 8, 22, 10, 3) }),
          message({ id: 'c', body: 'Done.', at: new Date(2026, 8, 22, 10, 3, 30) }),
          message({ id: 't', actor_id: ID.carol, run_id: ID.run, body: 'Task: List the files' }),
          message({ actor_id: ID.carol, run_id: ID.run, body: 'Requested remote.execute: ls' }),
          message({ actor_id: ID.carol, run_id: ID.run, body: 'Listed.' }),
        ],
      })
    );
    const labelled = Array.from(document.querySelectorAll<HTMLElement>('[aria-labelledby]'));
    expect(labelled.length).toBeGreaterThan(4);
    for (const element of labelled) {
      for (const id of (element.getAttribute('aria-labelledby') ?? '').split(/\s+/)) {
        expect(
          document.getElementById(id),
          `${element.outerHTML.slice(0, 80)} → ${id}`
        ).not.toBeNull();
      }
    }
    const rows = screen.getAllByRole('group').filter((row) => row.hasAttribute('data-crew-row'));
    expect(rows.map((row) => /mentions you$/.test(nameOf(row)))).toEqual(
      rows.map((row) => row.textContent?.includes('@alice') === true)
    );
  });

  it('names a row by its spoken time alone, never the drawn one beside it', () => {
    const messages = [
      message({ id: 'a', body: 'Counts are in.', at: new Date(2026, 8, 22, 10, 2) }),
      message({ id: 'b', body: 'Plot next?', at: new Date(2026, 8, 22, 10, 3) }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const [head, continuation] = screen
      .getAllByRole('group')
      .filter((node) => node.hasAttribute('data-crew-row'));
    expect(nameOf(head)).toBe('Bob Lee @bob 10:02 AM, Tuesday, September 22, 2026');
    expect(nameOf(continuation)).toBe('Bob Lee @bob 10:03 AM, Tuesday, September 22, 2026');
    for (const row of [head, continuation]) {
      const timeId = (row.getAttribute('aria-labelledby') ?? '').split(/\s+/)[1];
      const spoken = document.getElementById(timeId) as HTMLElement;
      expect(spoken.tagName).toBe('SPAN');
      expect(spoken).toHaveClass('sr-only');
      expect(spoken.querySelector('[aria-hidden="true"]')).toBeNull();
    }
  });
});

/** The accessible name of an element labelled by `aria-labelledby`, as the tree computes it. */
function nameOf(element: HTMLElement): string {
  return (element.getAttribute('aria-labelledby') ?? '')
    .split(/\s+/)
    .map((id) => document.getElementById(id)?.textContent?.trim() ?? '')
    .filter(Boolean)
    .join(' ');
}

describe('copying', () => {
  it('hands its consumers one copy action for its whole life', () => {
    // A new action on every render re-rendered every row's actions on every
    // message and every keystroke in the composer.
    const seen = new Set<unknown>();
    function Probe() {
      seen.add(useTimelineCopy());
      return null;
    }
    const { rerender } = render(
      <TimelineCopyProvider>
        <Probe />
      </TimelineCopyProvider>
    );
    rerender(
      <TimelineCopyProvider>
        <Probe />
      </TimelineCopyProvider>
    );
    expect(seen.size).toBe(1);
  });

  /** user-event installs its own clipboard on setup, so spy on the one it installed. */
  function setupWithClipboard() {
    const user = userEvent.setup(pointerAnywhere);
    const writeText = vi.spyOn(navigator.clipboard, 'writeText');
    return { user, writeText };
  }

  const copyButton = () => screen.getByRole('button', { name: /^Copy text of Bob Lee’s message/ });
  const moreButton = () => screen.getByRole('button', { name: /^More actions for Bob Lee’s/ });
  const liveStatus = () =>
    screen.getAllByRole('status').find((node) => node.getAttribute('aria-live') === 'polite');
  /** Into ⋯'s "Copy for support" submenu, by keyboard, as a person would. */
  async function openSupport(user: ReturnType<typeof userEvent.setup>) {
    const support = await screen.findByRole('menuitem', { name: timelineCopy.copyForSupport });
    act(() => support.focus());
    await user.keyboard('{ArrowRight}');
  }

  it('copies the text and, from ⋯, the message ID, and says so without a toast', async () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ id: 'msg-7', body: 'Counts are **in**.' })] })
    );
    const { user, writeText } = setupWithClipboard();
    await user.click(copyButton());
    expect(writeText).toHaveBeenCalledWith('Counts are **in**.');
    await waitFor(() => expect(liveStatus()).toHaveTextContent(timelineCopy.copied));

    await user.click(moreButton());
    await openSupport(user);
    await user.click(await screen.findByRole('menuitem', { name: timelineCopy.copyMessageId }));
    expect(writeText).toHaveBeenLastCalledWith('msg-7');
    expect(document.querySelector('.Toastify')).toBeNull();
  });

  it('answers on the control itself: “Copied” with a check, for two seconds', async () => {
    renderWithController(<Timeline />, makeController({ messages: [message()] }));
    const { user } = setupWithClipboard();
    await user.click(copyButton());
    await waitFor(() => expect(copyButton()).toHaveAttribute('data-copy-outcome', 'copied'));
    expect(await screen.findByRole('tooltip')).toHaveTextContent(timelineCopy.copied);
  });

  it('says how to copy by hand when the clipboard refuses, and “Couldn’t copy” on the control', async () => {
    renderWithController(<Timeline />, makeController({ messages: [message()] }));
    const { user, writeText } = setupWithClipboard();
    writeText.mockRejectedValueOnce(new Error('denied'));
    await user.click(copyButton());
    await waitFor(() => expect(liveStatus()).toHaveTextContent(timelineCopy.copyFailed));
    // Never silent where the press happened (T-56).
    expect(copyButton()).toHaveAttribute('data-copy-outcome', 'failed');
    expect(await screen.findByRole('tooltip')).toHaveTextContent(timelineCopy.copyFailedShort);
  });

  it('answers a copy from ⋯ in the menu itself, then closes it (Q2-34)', async () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ id: 'msg-9', body: 'Plot it.' })] })
    );
    const { user, writeText } = setupWithClipboard();
    await user.click(moreButton());
    await openSupport(user);
    const copyId = await screen.findByRole('menuitem', { name: timelineCopy.copyMessageId });
    expect(menuKeys(copyId.closest<HTMLElement>('[role="menu"]')!)).toEqual([
      [timelineCopy.copyMessageId, 'I'],
    ]);
    await user.click(copyId);
    expect(writeText).toHaveBeenLastCalledWith('msg-9');
    const item = await screen.findByRole('menuitem', { name: timelineCopy.copied });
    expect(item).toHaveAttribute('data-crew-copy-state', 'copied');
    await waitFor(() => expect(liveStatus()).toHaveTextContent(timelineCopy.copied));
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull(), { timeout: 2000 });
  });

  it('never gives ⋯ a menu that holds only the message ID, and keeps the ID in “Copy for support” (Q3-26)', async () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: [message({ id: 'msg-8', body: 'Plot it.' })] })
    );
    const { user, writeText } = setupWithClipboard();
    await user.click(moreButton());
    const menu = await screen.findByRole('menu');
    const items = Array.from(menu.querySelectorAll('[role="menuitem"], [role="separator"]')).map(
      (node) => (node.getAttribute('role') === 'separator' ? '—' : itemLabel(node))
    );
    // The person's copy first; the machine string last, after a separator, one step away.
    expect(items).toEqual([timelineCopy.copyText, '—', timelineCopy.copyForSupport]);
    expect(menuKeys(menu).map(([, key]) => key)).toEqual(['C', 'O']);
    expect(screen.getByRole('menuitem', { name: timelineCopy.copyForSupport })).toHaveAttribute(
      'aria-haspopup',
      'menu'
    );
    await user.click(screen.getByRole('menuitem', { name: timelineCopy.copyText }));
    expect(writeText).toHaveBeenLastCalledWith('Plot it.');
  });
});

describe('older history', () => {
  it('offers “Older messages” on a full page and loads it without an IntersectionObserver', () => {
    expect(typeof IntersectionObserver).toBe('undefined');
    const controller = makeController({ messages: page(HISTORY_PAGE_SIZE) });
    renderWithController(<Timeline />, controller);
    expect(screen.queryByText('Welcome to #general')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Older messages' }));
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
  });

  it('has no sentinel once the start is loaded', () => {
    renderWithController(<Timeline />, makeController({ messages: page(3) }));
    expect(screen.queryByRole('button', { name: 'Older messages' })).toBeNull();
  });

  it('loads by itself only after the reader scrolls up', () => {
    type ObserverCallback = (
      entries: IntersectionObserverEntry[],
      observer: IntersectionObserver
    ) => void;
    const observers: { callback: ObserverCallback }[] = [];
    class FakeObserver {
      constructor(callback: ObserverCallback) {
        observers.push({ callback });
      }
      observe() {}
      disconnect() {}
      unobserve() {}
      takeRecords() {
        return [];
      }
    }
    vi.stubGlobal('IntersectionObserver', FakeObserver);
    try {
      const controller = makeController({ messages: page(HISTORY_PAGE_SIZE) });
      renderWithController(<Timeline />, controller);
      const reach = () =>
        act(() => {
          observers[observers.length - 1]?.callback(
            [{ isIntersecting: true } as IntersectionObserverEntry],
            {} as IntersectionObserver
          );
        });
      // In view the moment the page lands: not a request for more.
      reach();
      expect(controller.loadOlder).not.toHaveBeenCalled();

      const viewport = document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]');
      if (!viewport) throw new Error('no viewport');
      viewport.scrollTop = 400;
      fireEvent.scroll(viewport);
      viewport.scrollTop = 0;
      fireEvent.scroll(viewport);
      reach();
      expect(controller.loadOlder).toHaveBeenCalledTimes(1);
      // Once per arming.
      reach();
      expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  /**
   * QA M6: an older page replaced the view, so the reader lost their place and had only "Jump to
   * latest" to get back. Pages are added above now, with the reader's place kept, and a window
   * that no longer reaches the newest message offers "Newer messages".
   */
  it('adds older pages above without a single row rising in or a jump to the bottom (QA M6)', () => {
    // Pages of the size the observer asks for, which the timeline honors (`pageSize`): what is
    // asserted holds for any size, and three pages of HISTORY_PAGE_SIZE rows made every role
    // query below walk hundreds of rows (6 s alone, over 30 s in a loaded full run).
    const pageSize = 20;
    const pageOf = (label: string) =>
      Array.from({ length: pageSize }, (_, index) =>
        message({
          id: `${label}-${index}`,
          body: `${label} ${index}`,
          at: new Date(2026, 8, 22, 9, index % 60),
        })
      );
    const older = pageOf('older');
    const live = pageOf('live');
    const newestLive = `live ${pageSize - 1}`;
    const arrivingRows = () => document.querySelectorAll('[data-arriving="true"]').length;
    // jsdom lays nothing out and the file's ResizeObserver stub never reports a size, so the
    // scroll area's bottom anchor would read the reader's scroll below (to a viewport given its
    // height after it mounted) as a resize still to come, and keep following. Without an observer
    // the scroll is the reader's, as in a browser whose observer has seen the height. Set here,
    // not left to an earlier test's unstub, so the case passes alone; put back as it was after.
    const resizeObserver = globalThis.ResizeObserver;
    onTestFinished(() => {
      vi.stubGlobal('ResizeObserver', resizeObserver);
    });
    vi.stubGlobal('ResizeObserver', undefined);

    const controller = makeController({ messages: live, pageSize });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    const viewport = document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (!viewport) throw new Error('no viewport');
    const scrollTo = vi.fn();
    viewport.scrollTo = scrollTo as typeof viewport.scrollTo;
    // The reader has scrolled up to the top, where the page is asked for (jsdom lays nothing
    // out: the viewport is given a height and content to be scrolled up in).
    Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 20_000 });
    Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 600 });
    viewport.scrollTop = 0;
    fireEvent.scroll(viewport);

    // 1. The page is on its way: the sentinel says so; the list is untouched.
    rerenderWith({ ...controller, messages: live, historyLoading: 'older' });
    expect(screen.getByRole('button', { name: timelineCopy.loadingOlder })).toBeDisabled();
    expect(screen.getByText(newestLive)).toBeInTheDocument();
    // 2. It lands above: both pages are drawn, nothing jumps or rises in, and nothing is "new".
    rerenderWith({ ...controller, messages: [...older, ...live], historyLoading: null });
    expect(screen.getByText('older 0')).toBeInTheDocument();
    expect(screen.getByText(newestLive)).toBeInTheDocument();
    expect(scrollTo).not.toHaveBeenCalled();
    expect(arrivingRows()).toBe(0);
    expect(screen.queryByText(/new messages?$/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Older messages' })).toBeEnabled();

    // 3. The window is full and its newest end gives way: still no jump, and "Newer messages" and
    // the history pill show.
    const kept = pageSize / 2;
    const window = [...pageOf('oldest'), ...older, ...live.slice(0, kept)];
    rerenderWith({ ...controller, messages: window, historyBefore: live[kept].sequence });
    expect(scrollTo).not.toHaveBeenCalled();
    expect(arrivingRows()).toBe(0);
    expect(screen.getByText(timelineCopy.viewingEarlier)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: timelineCopy.newer }));
    expect(controller.loadNewer).toHaveBeenCalledTimes(1);

    // Jump to latest clears the window and refreshes: the live tail opens, not arrives…
    rerenderWith({ ...controller, messages: [], messagesLoaded: false, historyBefore: null });
    rerenderWith({ ...controller, messages: live, historyBefore: null });
    expect(scrollTo).toHaveBeenCalledTimes(1);
    expect(arrivingRows()).toBe(0);
    expect(screen.queryByRole('button', { name: timelineCopy.newer })).toBeNull();
    // …and a post after it is a live arrival again.
    rerenderWith({
      ...controller,
      messages: [...live, postedNow({ id: 'after', body: 'just posted' })],
      historyBefore: null,
    });
    expect(screen.getByText('just posted').closest('[data-crew-row]')).toHaveAttribute(
      'data-arriving',
      'true'
    );
    expect(arrivingRows()).toBe(1);
  });

  /**
   * MSG2-N2: the reader at the bottom of a window off the live tail pressed Newer messages, and
   * was carried to the end of what it added (message 670) rather than left at 600 to read on.
   */
  it('leaves the reader where they were when a page is added below a window off the live tail (MSG2-N2)', async () => {
    const detached = Array.from({ length: 10 }, (_, index) =>
      message({ id: `w-${index}`, body: `window ${index}` })
    );
    const below = Array.from({ length: 10 }, (_, index) =>
      message({ id: `n-${index}`, body: `newer ${index}` })
    );
    const controller = makeController({
      messages: detached,
      historyBefore: below[0].sequence,
      reachesStart: false,
    });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    const viewport = document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (!viewport) throw new Error('no viewport');
    const scrollTo = vi.fn();
    viewport.scrollTo = scrollTo as typeof viewport.scrollTo;
    // jsdom lays nothing out: every row is 100px, the viewport 600px, the reader at its bottom.
    Object.defineProperty(viewport, 'scrollHeight', {
      configurable: true,
      get: () => document.querySelectorAll('[data-crew-row]').length * 100,
    });
    Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 600 });
    viewport.scrollTop = 400;
    fireEvent.scroll(viewport);

    // The page after it reaches the tail: added below, and the window is the live tail again.
    rerenderWith({ ...controller, messages: [...detached, ...below], historyBefore: null });
    expect(screen.getByText('newer 9')).toBeInTheDocument();
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(scrollTo).not.toHaveBeenCalled();
    expect(viewport.scrollTop).toBe(400);
    // Not at the bottom any more: a live arrival is counted below, never followed to.
    rerenderWith({
      ...controller,
      messages: [...detached, ...below, postedNow({ id: 'live', body: 'just posted' })],
      historyBefore: null,
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(scrollTo).not.toHaveBeenCalled();
    expect(viewport.scrollTop).toBe(400);
  });

  it('shows the channel’s start once an older page reaches it, however long the window', () => {
    vi.useFakeTimers();
    const long = page(HISTORY_PAGE_SIZE + 50);
    renderWithController(<Timeline />, makeController({ messages: long, reachesStart: true }));
    openFully();
    expect(screen.getByRole('heading', { name: 'Welcome to #general' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Older messages' })).toBeNull();
  });

  it('keeps room under the last row for a pill, so it never covers it (QA M6)', () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: page(5), historyBefore: 's100' })
    );
    expect(timelineRoot()).toHaveAttribute('data-pill', 'history');
  });

  it('measures a full page by the size the observer asks for', () => {
    const controller = makeController({ messages: page(50), pageSize: 50 });
    renderWithController(<Timeline />, controller);
    expect(screen.getByRole('button', { name: 'Older messages' })).toBeInTheDocument();
    expect(screen.queryByText('Welcome to #general')).toBeNull();
    // The same list under a full-size page is the whole channel.
    renderWithController(<Timeline />, makeController({ messages: page(50), pageSize: 200 }));
    expect(screen.getByText('Welcome to #general')).toBeInTheDocument();
  });

  it('marks the log busy while a page loads', () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: [], messagesLoaded: false, historyBefore: 's100' })
    );
    expect(screen.getByRole('log')).toHaveAttribute('aria-busy', 'true');
    expect(screen.getByText(timelineCopy.loadingOlder)).toBeInTheDocument();
  });

  it('keeps an older page out of the live announcements while it lands (T-56)', async () => {
    const live = page(HISTORY_PAGE_SIZE);
    const controller = makeController({ messages: live });
    const view = renderWithController(<Timeline />, controller);
    const log = screen.getByRole('log');
    await waitFor(() => expect(log).not.toHaveAttribute('aria-live'));
    expect(log).not.toHaveAttribute('aria-busy');

    // The boundary moves first, with the previous page still drawn: busy and silent.
    view.rerenderWith({ ...controller, historyBefore: live[0].sequence });
    expect(log).toHaveAttribute('aria-busy', 'true');
    expect(log).toHaveAttribute('aria-live', 'off');

    // The list is cleared, then the older page lands: still silent while it goes in.
    view.rerenderWith({
      ...controller,
      historyBefore: live[0].sequence,
      messages: [],
      messagesLoaded: false,
    });
    expect(log).toHaveAttribute('aria-live', 'off');
    const older = Array.from({ length: 5 }, (_, index) =>
      message({ id: `o-${index}`, body: `older ${index}`, at: new Date(2026, 8, 21, 9, index) })
    );
    const seen: MutationRecord[] = [];
    const mutations = new MutationObserver((records) => seen.push(...records));
    mutations.observe(log, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ['aria-live'],
      attributeOldValue: true,
    });
    view.rerenderWith({ ...controller, historyBefore: live[0].sequence, messages: older });
    seen.push(...mutations.takeRecords());
    const landed = seen.length;
    // The rows went in with the log off, and it stays off for the frame that draws them.
    expect(seen.some((record) => record.addedNodes.length > 0)).toBe(true);
    expect(log).toHaveAttribute('aria-live', 'off');
    expect(log).not.toHaveAttribute('aria-busy');
    await waitFor(() => expect(log).not.toHaveAttribute('aria-live'));
    seen.push(...mutations.takeRecords());
    mutations.disconnect();
    // Polite again only after that frame, in a change that inserts nothing of its own.
    const flipped = seen.slice(landed);
    expect(flipped.some((record) => record.oldValue === 'off')).toBe(true);
    expect(flipped.some((record) => record.addedNodes.length > 0)).toBe(false);
  });

  it('shows the pinned history pill with Jump to latest while a page is shown', async () => {
    const controller = makeController({ messages: page(5), historyBefore: 's100' });
    renderWithController(<Timeline />, controller);
    expect(screen.getByText('Viewing earlier messages')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: timelineCopy.jumpToLatest }));
    expect(controller.jumpToLatest).toHaveBeenCalledTimes(1);
  });

  it('shows no pill on the live tail at the bottom', () => {
    renderWithController(<Timeline />, makeController({ messages: page(5) }));
    expect(screen.queryByText('Viewing earlier messages')).toBeNull();
    expect(screen.queryByRole('button', { name: timelineCopy.jumpToLatest })).toBeNull();
  });
});

describe('a post on its way (T-37)', () => {
  const sent = 'Hi all, the counts are in.';
  const draft = (body: string) => ({ body, attachments: [], references: [] });
  const before = message({ id: 'm-before', body: 'Morning.' });

  /** What the send says became of the post, as `createSend` records it before its flight ends. */
  const answered = (outcome: PostOutcome) => notePostOutcomeForTests('conn-1', ID.general, outcome);

  /**
   * The controller as the composer drives it: the draft, then the post in flight, then its answer.
   * The send records the broker's answer as it ends (`lastPostOutcome`); taken, unless a test says
   * otherwise.
   */
  function stages() {
    const idle = makeController({ messages: [before], draft: draft(sent) });
    const posting = { ...idle, isPending: vi.fn((key: string) => key === 'send') };
    const accepted = { ...idle, draft: draft(''), isPending: vi.fn(() => false) };
    answered({ kind: 'accepted', messageId: null });
    return { idle, posting, accepted };
  }
  const sending = () => screen.queryByText(timelineCopy.sending);

  it('shows the words that left the composer as “Sending…” until the observer delivers them', () => {
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    // While the broker has not answered, the composer still holds the words and shows its spinner.
    expect(sending()).toBeNull();
    view.rerenderWith(accepted);
    expect(sending()).toBeInTheDocument();
    const row = sending()?.closest('.crew-pending-row') as HTMLElement;
    expect(row).toHaveTextContent(sent);
    // Not a message yet: out of the log's announcements, the row keys and the tab order.
    expect(row).toHaveAttribute('aria-hidden', 'true');
    expect(row).not.toHaveAttribute('data-crew-row');
    expect(row.hasAttribute('inert')).toBe(true);

    view.rerenderWith({
      ...accepted,
      messages: [before, message({ id: 'm-sent', actor_id: ID.alice, body: sent })],
    });
    expect(sending()).toBeNull();
    // Delivered in the same render the stand-in goes: the words are never on screen twice.
    expect(screen.getAllByText(sent)).toHaveLength(1);
  });

  it('shows who is sending: the viewer’s avatar and name, not under the previous person (Q3-20)', () => {
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith(accepted);
    const row = sending()?.closest('.crew-pending-row') as HTMLElement;
    // "Morning." is Bob's; the post on its way heads a group of its own, as Alice.
    expect(row).toHaveAttribute('data-head', 'true');
    expect(row).toHaveTextContent('Alice Chen');
    // Her own avatar: one initial, as every avatar (Q3-62), in a circle beside her name.
    expect(row.querySelector('[data-slot="avatar"]')).toHaveAttribute('data-shape', 'circle');
    expect(row.querySelector('[data-slot="avatar"]')).toHaveTextContent('A');
  });

  it('continues the viewer’s own group without a second head, as the message will', () => {
    const mine = message({ id: 'm-mine', actor_id: ID.alice, body: 'First.', at: new Date() });
    const idle = makeController({ messages: [mine], draft: draft(sent) });
    answered({ kind: 'accepted', messageId: null });
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
    view.rerenderWith({ ...idle, draft: draft(''), isPending: vi.fn(() => false) });
    const row = sending()?.closest('.crew-pending-row') as HTMLElement;
    expect(row).not.toHaveAttribute('data-head');
    expect(row).not.toHaveTextContent('Alice Chen');
  });

  it('never draws another channel’s post as “Sending…” here (RENDERER-4)', () => {
    // Sent in this channel, then the person opened another while it was on its way: the
    // controller then says nothing is sending (the post is not this channel's), and the other
    // channel's composer is empty. That is not this post being accepted.
    const { idle, posting } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith({
      ...idle,
      channelId: 'channel-elsewhere',
      messages: [],
      draft: draft(''),
      isPending: vi.fn(() => false),
    });
    expect(sending()).toBeNull();
  });

  it('keeps an accepted post’s “Sending…” in its own channel when another opens (RENDERER-4)', () => {
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith(accepted);
    expect(sending()).toBeInTheDocument();
    view.rerenderWith({ ...accepted, channelId: 'channel-elsewhere', messages: [] });
    expect(sending()).toBeNull();
    view.rerenderWith(accepted);
    expect(sending()).toBeInTheDocument();
  });

  it('shows nothing for a post the broker refused: the composer keeps the words and says why', () => {
    const { idle, posting } = stages();
    answered({ kind: 'refused' });
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith({
      ...idle,
      error: { message: 'Not allowed.', source: 'composer' },
      isPending: vi.fn(() => false),
    });
    expect(sending()).toBeNull();
  });

  it('takes a draft cleared by a dropped verified view for no answer at all', () => {
    // As the layout mounts it: while Crew re-verifies, the last verified view, read-only.
    const lastView = {
      snapshot: snapshotFor(),
      channel,
      messages: [before],
      messagesLoaded: true,
      runs: [],
      labels: null,
      historyBefore: null,
    };
    function Stage() {
      const crew = useCrew();
      return <Timeline view={crew.snapshot ? null : lastView} readOnly={!crew.snapshot} />;
    }
    const { idle, posting, accepted } = stages();
    // Taken after the view that sent it was dropped: the words stay where they were, as told.
    answered({ kind: 'kept' });
    const view = renderWithController(<Stage />, idle);
    view.rerenderWith(posting);
    view.rerenderWith({ ...accepted, snapshot: null });
    view.rerenderWith(accepted);
    expect(screen.getByText('Morning.')).toBeInTheDocument();
    expect(sending()).toBeNull();
  });

  it('draws no ghost for a resend the broker answers with the message already on screen (QA R-4)', () => {
    // The first try was committed and delivered while its answer was lost; the resend under the
    // same key is answered with that message. It is on screen already: nothing stands in for it.
    const delivered = message({ id: 'm-delivered', actor_id: ID.alice, body: sent });
    const idle = makeController({ messages: [before, delivered], draft: draft(sent) });
    answered({ kind: 'accepted', messageId: 'm-delivered' });
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
    view.rerenderWith({ ...idle, draft: draft(''), isPending: vi.fn(() => false) });
    expect(sending()).toBeNull();
    expect(screen.getAllByText(sent)).toHaveLength(1);
  });

  it('is not fooled by someone else posting the same words', () => {
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith(accepted);
    view.rerenderWith({
      ...accepted,
      messages: [before, message({ id: 'm-bob', actor_id: ID.bob, body: sent })],
    });
    expect(sending()).toBeInTheDocument();
  });

  it('goes quietly if the message never arrives', () => {
    vi.useFakeTimers();
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith(posting);
    view.rerenderWith(accepted);
    expect(sending()).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(PENDING_POST_TIMEOUT_MS);
    });
    expect(sending()).toBeNull();
  });

  it('draws nothing in a read-only view', () => {
    const { idle, posting, accepted } = stages();
    const view = renderWithController(<Timeline readOnly />, idle);
    view.rerenderWith(posting);
    view.rerenderWith(accepted);
    expect(sending()).toBeNull();
  });

  /**
   * Q4-19: on confirmation the post jumped 57–70px and gained its card — the day's band came in
   * above it, and its files appeared under it. The stand-in now takes the box the message will.
   */
  describe('taking the box the message will (Q4-19)', () => {
    it('draws today’s band over a post that is the day’s first message, and only one', () => {
      // "Morning." was posted on September 22, 2026; today is later.
      const { idle, posting, accepted } = stages();
      const view = renderWithController(<Timeline />, idle);
      view.rerenderWith(posting);
      view.rerenderWith(accepted);
      const day = sending()?.closest('.crew-day') as HTMLElement;
      expect(day).toHaveAttribute('data-pending', 'true');
      // Hidden like the row it stands in for: the log announces the real band when it lands.
      expect(day).toHaveAttribute('aria-hidden', 'true');
      expect(day.querySelector('.crew-day-label')).toHaveTextContent(timelineCopy.today);
      // It heads its own group box, as the message will.
      expect(sending()?.closest('.crew-message-group')).not.toBeNull();

      view.rerenderWith({
        ...accepted,
        messages: [
          before,
          message({ id: 'm-sent', actor_id: ID.alice, body: sent, at: new Date() }),
        ],
      });
      expect(sending()).toBeNull();
      expect(document.querySelector('.crew-day[data-pending]')).toBeNull();
      expect(screen.getAllByRole('separator', { name: timelineCopy.today })).toHaveLength(1);
    });

    it('draws no second band when today already has one', () => {
      const earlier = message({ id: 'm-today', body: 'Morning.', at: new Date() });
      const idle = makeController({ messages: [earlier], draft: draft(sent) });
      answered({ kind: 'accepted', messageId: null });
      const view = renderWithController(<Timeline />, idle);
      view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
      view.rerenderWith({ ...idle, draft: draft(''), isPending: vi.fn(() => false) });
      expect(sending()).toBeInTheDocument();
      expect(sending()?.closest('.crew-day')).toBeNull();
      expect(screen.getAllByRole('separator', { name: timelineCopy.today })).toHaveLength(1);
    });

    it('puts “Sending…” where the time will be on a head row, not on a line of its own', () => {
      const { idle, posting, accepted } = stages();
      const view = renderWithController(<Timeline />, idle);
      view.rerenderWith(posting);
      view.rerenderWith(accepted);
      const row = sending()?.closest('.crew-pending-row') as HTMLElement;
      expect(sending()?.closest('.crew-message-meta')).not.toBeNull();
      expect(row.querySelector('.crew-pending-status-line')).toBeNull();
    });

    it('draws the post’s files through the attachments slot, in their sending state', () => {
      const slots: { ids: string[]; slot: AttachmentSlotState }[] = [];
      const renderAttachments = (item: CrewMessage, slot: AttachmentSlotState) => {
        slots.push({ ids: item.attachments, slot });
        return <div data-testid="files">{item.attachments.join(',')}</div>;
      };
      const withFile = {
        body: 'The plate map.',
        attachments: [{ id: 'blob-1', name: 'plate.csv' }],
        references: [],
      };
      const idle = makeController({ messages: [before], draft: withFile });
      answered({ kind: 'accepted', messageId: null });
      const view = renderWithController(<Timeline renderAttachments={renderAttachments} />, idle);
      view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
      view.rerenderWith({ ...idle, draft: draft(''), isPending: vi.fn(() => false) });
      const row = sending()?.closest('.crew-pending-row') as HTMLElement;
      expect(within(row).getByTestId('files')).toHaveTextContent('blob-1');
      expect(within(row).getByTestId('files').closest('.crew-pending-files')).not.toBeNull();
      const last = slots[slots.length - 1];
      expect(last.ids).toEqual(['blob-1']);
      expect(last.slot).toEqual({
        active: false,
        sending: true,
        fileNames: { 'blob-1': 'plate.csv' },
      });
    });
  });

  it('takes the in-session New line away once the viewer posts here (Q4-10)', () => {
    // Bob's reply went up under a New line that stayed above it until he left the channel.
    const messages = [
      message({ id: 'a', sequence: 's1', at: new Date(2026, 8, 22, 9, 0) }),
      message({ id: 'b', sequence: 's2', at: new Date(2026, 8, 22, 9, 30), body: 'fresh' }),
    ];
    const idle = makeController({
      messages,
      draft: draft(sent),
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 's1' },
        unread: { [ID.general]: 1 },
      }),
    });
    answered({ kind: 'accepted', messageId: null });
    const view = renderWithController(<Timeline />, idle);
    expect(screen.getByRole('separator', { name: timelineCopy.newLineLabel })).toBeInTheDocument();
    view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
    // Not while the post might still be refused.
    expect(screen.getByRole('separator', { name: timelineCopy.newLineLabel })).toBeInTheDocument();
    const accepted = { ...idle, draft: draft(''), isPending: vi.fn(() => false) };
    view.rerenderWith(accepted);
    expect(screen.queryByRole('separator', { name: timelineCopy.newLineLabel })).toBeNull();
    // Nor does it come back when the post lands.
    view.rerenderWith({
      ...accepted,
      messages: [...messages, message({ id: 'm-sent', actor_id: ID.alice, body: sent })],
    });
    expect(screen.queryByRole('separator', { name: timelineCopy.newLineLabel })).toBeNull();
  });

  it('keeps the New line when the post is refused (Q4-10)', () => {
    const messages = [
      message({ id: 'a', sequence: 's1', at: new Date(2026, 8, 22, 9, 0) }),
      message({ id: 'b', sequence: 's2', at: new Date(2026, 8, 22, 9, 30), body: 'fresh' }),
    ];
    const idle = makeController({
      messages,
      draft: draft(sent),
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 's1' },
        unread: { [ID.general]: 1 },
      }),
    });
    answered({ kind: 'refused' });
    const view = renderWithController(<Timeline />, idle);
    view.rerenderWith({ ...idle, isPending: vi.fn((key: string) => key === 'send') });
    view.rerenderWith({
      ...idle,
      error: { message: 'Not allowed.', source: 'composer' },
      isPending: vi.fn(() => false),
    });
    expect(screen.getByRole('separator', { name: timelineCopy.newLineLabel })).toBeInTheDocument();
  });
});

describe('arrivals', () => {
  it('lets a message that arrives while following rise in, and nothing that was already there', () => {
    vi.useFakeTimers();
    const first = [message({ id: 'old', body: 'old' })];
    const controller = makeController({ messages: first });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    openFully();
    const oldRow = screen.getByText('old').closest('[data-crew-row]');
    expect(oldRow).not.toHaveAttribute('data-arriving');

    rerenderWith({ ...controller, messages: [...first, postedNow({ id: 'new', body: 'new' })] });
    expect(screen.getByText('new').closest('[data-crew-row]')).toHaveAttribute(
      'data-arriving',
      'true'
    );
    expect(screen.getByText('old').closest('[data-crew-row]')).not.toHaveAttribute('data-arriving');
  });
});

describe('a channel streaming in, one message per frame', () => {
  // The daemon's observer sends the live tail oldest first, ONE message per
  // frame (routes/crew_observation.rs), each behind several broker round trips,
  // and useCrewObservation marks the list loaded on the first. Nothing that
  // describes the whole channel may be decided from the first frames.
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  const tailOf = (count: number) =>
    Array.from({ length: count }, (_, index) =>
      message({
        id: `t-${index}`,
        body: `tail ${index}`,
        actor_id: index % 2 ? ID.bob : ID.carol,
        at: new Date(2026, 8, 22, 6, 0, index * 20),
      })
    );
  // Class lookups, not selectors or role queries: these run on every one of two
  // hundred frames, over a list two hundred rows long.
  const arrivingRows = () => document.querySelectorAll('[data-arriving="true"]').length;
  const byClass = (name: string) => document.getElementsByClassName(name);
  const shownIntro = () => {
    const intro = byClass('crew-channel-intro')[0];
    return intro && !intro.hasAttribute('data-pending') ? intro : null;
  };
  const newLine = () => byClass('crew-new-divider')[0] ?? null;
  const before = (first: Node, second: Node) =>
    Boolean(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING);
  const row = (body: string) => {
    const exact = new RegExp(`${body}(?!\\d)`);
    const found = Array.from(document.querySelectorAll('[data-crew-row]')).find((element) =>
      exact.test(element.textContent ?? '')
    );
    if (!found) throw new Error(`no row reads ${body}`);
    return found;
  };
  const busy = () => byClass('crew-timeline-log')[0]?.getAttribute('aria-busy') ?? null;

  /**
   * Opens the channel with nothing loaded, then delivers `tail` one message per
   * render, `gap` apart, calling `check` with the index of the newest message.
   */
  function stream(
    tail: CrewMessage[],
    controller: ReturnType<typeof makeController>,
    gap: number,
    check: (newest: number) => void
  ) {
    const opened = { ...controller, messages: [], messagesLoaded: false };
    const view = renderWithController(<Timeline />, opened);
    tail.forEach((_, index) => {
      act(() => {
        vi.advanceTimersByTime(gap);
      });
      view.rerenderWith({ ...controller, messages: tail.slice(0, index + 1) });
      check(index);
    });
    return view;
  }

  it('puts the New line where the whole tail does, never above the first message to arrive', () => {
    // A busy channel: the tail is a full page, read up to message 150 of it,
    // with the 49 after it unread — the read position arrives 151 frames in.
    const tail = tailOf(HISTORY_PAGE_SIZE);
    const controller = makeController({
      snapshot: snapshotFor({
        read_positions: { [ID.general]: tail[150].sequence },
        unread: { [ID.general]: 49 },
      }),
    });
    // Frames slower than the mark-read dwell, and faster than the quiet window.
    const { rerenderWith } = stream(tail, controller, AUTO_READ_DWELL_MS + 100, (newest) => {
      const line = newLine();
      if (newest <= 150) expect(line).toBeNull();
      else {
        expect(line).not.toBeNull();
        expect(before(row('tail 150') as Node, line as Node)).toBe(true);
        expect(before(line as Node, row('tail 151') as Node)).toBe(true);
      }
      // No false "start of the channel" while the page is still filling.
      expect(shownIntro()).toBeNull();
      if (newest < HISTORY_PAGE_SIZE - 1) {
        expect(busy()).toBe('true');
        expect(byClass('crew-history-sentinel')).toHaveLength(0);
        // Not marked read to a message in the middle of the backlog.
        expect(controller.markRead).not.toHaveBeenCalled();
      }
    });

    // Nothing posted before the channel opened rose in as an arrival. A row keeps
    // its mark once given (the set only grows), so one look covers every frame.
    expect(arrivingRows()).toBe(0);
    // The full page is in: "Older messages", no intro, not busy, one New line.
    expect(screen.getByRole('button', { name: timelineCopy.older })).toBeInTheDocument();
    expect(document.querySelector('.crew-channel-intro')).toBeNull();
    expect(busy()).toBeNull();
    expect(document.querySelectorAll('.crew-new-divider')).toHaveLength(1);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    expect(controller.markRead).toHaveBeenCalledWith(ID.general, tail[199].sequence);

    // A message posted after the channel opened is a live arrival.
    rerenderWith({
      ...controller,
      messages: [...tail.slice(1), postedNow({ id: 'live', body: 'just posted' })],
    });
    expect(screen.getByText('just posted').closest('[data-crew-row]')).toHaveAttribute(
      'data-arriving',
      'true'
    );
    expect(arrivingRows()).toBe(1);
  });

  it('keeps the intro’s place while a short channel streams in, and shows it once the tail has arrived', () => {
    const tail = tailOf(30);
    const controller = makeController({
      snapshot: snapshotFor({
        read_positions: { [ID.general]: tail[29].sequence },
        unread: { [ID.general]: 0 },
      }),
    });
    stream(tail, controller, 200, () => {
      // The place is held from the first message, so nothing moves down later…
      expect(document.querySelector('.crew-channel-intro[data-pending="true"]')).not.toBeNull();
      // …but it claims nothing: hidden from assistive technology, and inert.
      expect(screen.queryByRole('heading', { name: 'Welcome to #general' })).toBeNull();
      expect(screen.getByRole('log')).toHaveAttribute('aria-busy', 'true');
      expect(arrivingRows()).toBe(0);
    });
    act(() => {
      vi.advanceTimersByTime(OPENING_QUIET_MS - 1);
    });
    expect(shownIntro()).toBeNull();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(screen.getByRole('heading', { name: 'Welcome to #general' })).toBeInTheDocument();
    expect(screen.getByRole('log')).not.toHaveAttribute('aria-busy');
    // Read through its newest message: no New line, nothing to mark read.
    expect(newLine()).toBeNull();
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS);
    });
    expect(controller.markRead).not.toHaveBeenCalled();
  });

  it('draws no New line for a channel the broker counts nothing unread in, whatever streams in', () => {
    // The viewer's agent posted after the read position: the broker counts
    // neither the viewer's posts nor their agent's, and neither does the line.
    const tail = [
      message({ id: 'r', sequence: 's1', body: 'read' }),
      message({ id: 'x', sequence: 's2', body: 'result', actor_id: ID.alice, run_id: ID.run }),
    ];
    stream(
      tail,
      makeController({
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 's1' },
          unread: { [ID.general]: 0 },
        }),
      }),
      200,
      () => expect(newLine()).toBeNull()
    );
    openFully();
    expect(newLine()).toBeNull();
  });

  it('settles with what it holds when the stream stalls before the messages it expects', () => {
    // The read position never arrives (a tail the daemon shortened): after the
    // stall window the list stops being busy and the line falls back to the count.
    const tail = tailOf(5);
    const controller = makeController({
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 'not-in-this-tail' },
        unread: { [ID.general]: 2 },
      }),
    });
    stream(tail, controller, 200, () => expect(newLine()).toBeNull());
    act(() => {
      vi.advanceTimersByTime(OPENING_QUIET_MS);
    });
    // Provably still streaming: the quiet window is not enough.
    expect(screen.getByRole('log')).toHaveAttribute('aria-busy', 'true');
    act(() => {
      vi.advanceTimersByTime(OPENING_STALL_MS - OPENING_QUIET_MS);
    });
    expect(screen.getByRole('log')).not.toHaveAttribute('aria-busy');
    const line = newLine();
    expect(line).not.toBeNull();
    expect(before(screen.getByText('tail 2'), line as Node)).toBe(true);
    expect(before(line as Node, screen.getByText('tail 3'))).toBe(true);
  });
});

describe('the observer’s word on the backlog', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  const short = () =>
    Array.from({ length: 5 }, (_, index) =>
      message({ id: `b-${index}`, body: `backlog ${index}`, at: new Date(2026, 8, 22, 7, index) })
    );

  it('keeps the opening open while the daemon says more is coming, and never times it out', () => {
    const tail = short();
    const controller = makeController({
      messages: tail,
      backlogComplete: false,
      snapshot: snapshotFor({
        read_positions: { [ID.general]: tail[4].sequence },
        unread: { [ID.general]: 0 },
      }),
    });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    act(() => {
      vi.advanceTimersByTime(OPENING_STALL_MS * 2);
    });
    // No quiet or stall timer decides for a daemon that counts the backlog down.
    expect(screen.getByRole('log')).toHaveAttribute('aria-busy', 'true');
    expect(screen.queryByRole('heading', { name: 'Welcome to #general' })).toBeNull();

    rerenderWith({ ...controller, backlogComplete: true });
    expect(screen.getByRole('log')).not.toHaveAttribute('aria-busy');
    expect(screen.getByRole('heading', { name: 'Welcome to #general' })).toBeInTheDocument();
  });

  it('opens at once when the daemon says the backlog is in', () => {
    renderWithController(
      <Timeline />,
      makeController({ messages: short(), backlogComplete: true })
    );
    expect(screen.getByRole('log')).not.toHaveAttribute('aria-busy');
    expect(screen.getByRole('heading', { name: 'Welcome to #general' })).toBeInTheDocument();
  });
});

describe('following a full live tail', () => {
  // jsdom lays nothing out. The scroll area's viewport is given a fixed height and content, and a
  // scrollTop that clamps, from before the timeline mounts — the scroll area measures the viewport
  // when it mounts, and a height that changed afterwards would read as a resize, not a scroll.
  const SCROLL_HEIGHT = 20_000;
  const CLIENT_HEIGHT = 600;
  const MAX_TOP = SCROLL_HEIGHT - CLIENT_HEIGHT;
  const tops = new WeakMap<Element, number>();
  const scrollTo = vi.fn();
  const isViewport = (element: Element) => element.hasAttribute('data-radix-scroll-area-viewport');
  const inherited = (name: 'scrollHeight' | 'clientHeight' | 'scrollTop') =>
    Object.getOwnPropertyDescriptor(Element.prototype, name);

  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    const proto = HTMLDivElement.prototype as unknown as Record<string, unknown>;
    Object.defineProperty(proto, 'scrollHeight', {
      configurable: true,
      get(this: Element) {
        return isViewport(this) ? SCROLL_HEIGHT : inherited('scrollHeight')?.get?.call(this);
      },
    });
    Object.defineProperty(proto, 'clientHeight', {
      configurable: true,
      get(this: Element) {
        return isViewport(this) ? CLIENT_HEIGHT : inherited('clientHeight')?.get?.call(this);
      },
    });
    Object.defineProperty(proto, 'scrollTop', {
      configurable: true,
      get(this: Element) {
        return isViewport(this) ? (tops.get(this) ?? 0) : inherited('scrollTop')?.get?.call(this);
      },
      set(this: Element, value: number) {
        if (isViewport(this)) tops.set(this, Math.max(0, Math.min(value, MAX_TOP)));
        else inherited('scrollTop')?.set?.call(this, value);
      },
    });
    scrollTo.mockReset();
    scrollTo.mockImplementation(function (this: HTMLElement, options?: { top?: number }) {
      if (typeof options?.top === 'number') this.scrollTop = options.top;
    });
    proto.scrollTo = scrollTo;
  });
  afterEach(() => {
    const proto = HTMLDivElement.prototype as unknown as Record<string, unknown>;
    for (const name of ['scrollHeight', 'clientHeight', 'scrollTop', 'scrollTo'])
      delete proto[name];
    vi.restoreAllMocks();
  });

  function viewport(): HTMLElement {
    const element = document.querySelector<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (!element) throw new Error('no viewport');
    return element;
  }
  const fromBottom = () => MAX_TOP - viewport().scrollTop;
  /** Where the browser's scroll anchoring leaves the view: no scroll event is dispatched. */
  const place = (top: number) => tops.set(viewport(), top);

  it('keeps the newest message in view when an arrival does not grow the log, and marks read only once it is on screen', () => {
    const tail = page(HISTORY_PAGE_SIZE);
    const readAll = snapshotFor({
      read_positions: { [ID.general]: tail[HISTORY_PAGE_SIZE - 1].sequence },
      unread: { [ID.general]: 0 },
    });
    const controller = makeController({ messages: tail, snapshot: readAll });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    // The channel opened at its newest message.
    expect(fromBottom()).toBe(0);

    // The oldest message leaves as the newest arrives: the tail keeps its size, the content
    // does not grow, and scroll anchoring holds the rows on screen — one row above the bottom.
    const arrived = postedNow({ id: 'arrived', body: 'new on a full tail' });
    const next = [...tail, arrived].slice(-HISTORY_PAGE_SIZE);
    expect(next).toHaveLength(HISTORY_PAGE_SIZE);
    place(MAX_TOP - 100);
    rerenderWith({ ...controller, messages: next });
    expect(fromBottom()).toBe(0);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    expect(controller.markRead).toHaveBeenCalledWith(ID.general, arrived.sequence);

    // A view that does not reach the bottom: the reader still "follows", but the newest row is
    // below the fold, so nothing is marked read however long they wait.
    scrollTo.mockImplementation(() => {});
    place(MAX_TOP - 100);
    const second = postedNow({ id: 'second', body: 'second arrival' });
    rerenderWith({ ...controller, messages: [...next, second].slice(-HISTORY_PAGE_SIZE) });
    expect(fromBottom()).toBe(100);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS * 3);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);

    // The newest message comes into view: it is marked read once it has been on screen for a
    // whole dwell, two looks a dwell apart (QA M7).
    place(MAX_TOP);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(2);
    expect(controller.markRead).toHaveBeenLastCalledWith(ID.general, second.sequence);
  });

  it('leaves a reader who scrolled up where they are', () => {
    const tail = page(HISTORY_PAGE_SIZE);
    const controller = makeController({ messages: tail });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    expect(fromBottom()).toBe(0);
    place(2_000);
    fireEvent.scroll(viewport());
    act(() => {
      vi.advanceTimersByTime(200);
    });
    scrollTo.mockClear();
    rerenderWith({
      ...controller,
      messages: [...tail, postedNow({ id: 'later', body: 'later' })].slice(-HISTORY_PAGE_SIZE),
    });
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS);
    });
    expect(scrollTo).not.toHaveBeenCalled();
    expect(viewport().scrollTop).toBe(2_000);
    expect(controller.markRead).not.toHaveBeenCalled();
  });

  it('says how many messages arrived below while the reader was scrolled up (Q3-27)', () => {
    const tail = page(HISTORY_PAGE_SIZE);
    const controller = makeController({ messages: tail });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    place(2_000);
    fireEvent.scroll(viewport());
    act(() => {
      vi.advanceTimersByTime(200);
    });
    const later = [
      postedNow({ id: 'l1', body: 'one' }),
      postedNow({ id: 'l2', body: 'two', actor_id: ID.carol }),
      // The viewer's own post, and an agent's tool update, are not "new messages".
      postedNow({ id: 'l3', body: 'mine', actor_id: ID.alice }),
      postedNow({ id: 'l4', body: 'Using crew__request', actor_id: ID.bob, run_id: ID.runB }),
    ];
    rerenderWith({ ...controller, messages: [...tail, ...later].slice(-HISTORY_PAGE_SIZE) });
    const pill = screen.getByRole('button', { name: '2 new messages, jump to latest' });
    expect(pill).toHaveTextContent(timelineCopy.newMessages(2));
    expect(timelineCopy.newMessages(1)).toBe('1 new message');

    rerenderWith({
      ...controller,
      messages: [...tail, ...later, postedNow({ id: 'l5', body: 'three' })].slice(
        -HISTORY_PAGE_SIZE
      ),
    });
    expect(
      screen.getByRole('button', { name: '3 new messages, jump to latest' })
    ).toBeInTheDocument();

    // Jumping clears the count with the pill.
    fireEvent.click(screen.getByRole('button', { name: /new messages/ }));
    expect(screen.queryByRole('button', { name: /new messages/ })).toBeNull();
  });
});

describe('automatic mark-read', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  const unread = (extra = {}) =>
    makeController({
      messages: [message({ id: 'a', sequence: 's1' }), message({ id: 'b', sequence: 's2' })],
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 's1' },
        unread: { [ID.general]: 1 },
      }),
      ...extra,
    });

  it('marks the channel read to its newest message after a second at the bottom, without a refresh', () => {
    const controller = unread();
    renderWithController(<Timeline />, controller);
    openFully();
    expect(controller.markRead).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS - 1);
    });
    expect(controller.markRead).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(controller.markRead).toHaveBeenCalledWith(ID.general, 's2');
    expect(controller.refresh).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS * 2);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
  });

  it('waits five seconds before marking the same channel again', () => {
    const controller = unread();
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    openFully();
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    rerenderWith({
      ...controller,
      messages: [...controller.messages, message({ id: 'c', sequence: 's3' })],
    });
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(2);
    expect(controller.markRead).toHaveBeenLastCalledWith(ID.general, 's3');
  });

  it('does nothing for a read channel, a history page, a read-only view or an unfocused window', () => {
    const read = unread({
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 's2' },
        unread: { [ID.general]: 0 },
      }),
    });
    renderWithController(<Timeline />, read);
    // A window off the live tail that does not hold where the read position stands.
    const history = unread({
      historyBefore: 's9',
      snapshot: snapshotFor({
        read_positions: { [ID.general]: 's0' },
        unread: { [ID.general]: 5 },
      }),
    });
    renderWithController(<Timeline />, history);
    const readOnly = unread();
    renderWithController(<Timeline readOnly />, readOnly);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS);
    });
    expect(read.markRead).not.toHaveBeenCalled();
    expect(history.markRead).not.toHaveBeenCalled();
    expect(readOnly.markRead).not.toHaveBeenCalled();

    vi.mocked(document.hasFocus).mockReturnValue(false);
    const unfocused = unread();
    renderWithController(<Timeline />, unfocused);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS);
    });
    expect(unfocused.markRead).not.toHaveBeenCalled();
    // Focus returns: the gate re-runs.
    vi.mocked(document.hasFocus).mockReturnValue(true);
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(unfocused.markRead).toHaveBeenCalledWith(ID.general, 's2');
  });

  /**
   * MSG2-N2: marking read was off for every window off the live tail, so a reader who read two
   * hundred messages there still had them all unread, and Jump to first unread took them back.
   */
  it('marks read what the reader has had on screen off the live tail, from the read position on (MSG2-N2)', () => {
    const controller = unread({ historyBefore: 's9' });
    renderWithController(<Timeline />, controller);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledWith(ID.general, 's2');

    // A channel never read: only a window that reaches its start.
    const neverRead = {
      snapshot: snapshotFor({
        read_positions: { [ID.general]: null },
        unread: { [ID.general]: 2 },
      }),
      historyBefore: 's9',
    };
    const fromStart = unread({ ...neverRead, reachesStart: true });
    renderWithController(<Timeline />, fromStart);
    const midway = unread({ ...neverRead, reachesStart: false });
    renderWithController(<Timeline />, midway);
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(fromStart.markRead).toHaveBeenCalledWith(ID.general, 's2');
    expect(midway.markRead).not.toHaveBeenCalled();
  });

  it('stays silent when the write fails', async () => {
    const controller = unread({
      markRead: vi.fn(async () => Promise.reject(new Error('offline'))),
    });
    renderWithController(<Timeline />, controller);
    openFully();
    await act(async () => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS);
    });
    expect(controller.markRead).toHaveBeenCalledTimes(1);
    expect(controller.reportError).not.toHaveBeenCalled();
  });
});

/**
 * QA M7: a busy channel opened at its newest message and marked every unread message read a
 * second later, those never loaded included, and the broker keeps one watermark, so the signal
 * could not be had back.
 */
describe('opening where the unread messages start (QA M7)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  /** Forty messages, the first ten read. */
  const channelOf = (count = 40) =>
    Array.from({ length: count }, (_, index) =>
      message({ id: `u-${index}`, sequence: `u${index}`, body: `unread ${index}` })
    );

  it('opens at the New line when it is in the window', () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView');
    renderWithController(
      <Timeline />,
      makeController({
        messages: channelOf(),
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 'u9' },
          unread: { [ID.general]: 30 },
        }),
      })
    );
    openFully();
    const line = screen.getByRole('separator', { name: timelineCopy.newLineLabel });
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'start' });
    expect(scrollIntoView.mock.instances[0]).toBe(line);
  });

  /**
   * UXN-2: opening Crew from the app's Crew item draws the view remembered from when the person
   * left, then the fresh one in the same timeline. The New line was fixed from the remembered copy,
   * which had nothing unread, so the fresh view never drew one.
   */
  it('draws the New line from the fresh view, never the remembered one drawn while it verifies', () => {
    const read = message({ id: 'read', sequence: 'r1', body: 'read before leaving' });
    const arrived = message({
      id: 'arrived',
      sequence: 'r2',
      actor_id: ID.carol,
      body: 'posted while away',
    });
    const remembered = {
      snapshot: snapshotFor({ read_positions: { [ID.general]: 'r1' }, unread: {} }),
      channel,
      messages: [read],
      messagesLoaded: true,
      runs: [],
      labels: null,
      historyBefore: null,
    };
    function Stage() {
      const crew = useCrew();
      const verifying = !crew.snapshot;
      return <Timeline view={verifying ? remembered : null} readOnly={verifying} />;
    }
    const { rerenderWith } = renderWithController(<Stage />, makeController({ snapshot: null }));
    openFully();
    expect(screen.getByText('read before leaving')).toBeInTheDocument();
    rerenderWith(
      makeController({
        messages: [read, arrived],
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 'r1' },
          unread: { [ID.general]: 1 },
        }),
      })
    );
    openFully();
    const line = screen.getByRole('separator', { name: timelineCopy.newLineLabel });
    expect(
      line.compareDocumentPosition(screen.getByText('posted while away')) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
  });

  it('opens at the newest message when nothing is unread', () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView');
    renderWithController(
      <Timeline />,
      makeController({
        messages: channelOf(),
        snapshot: snapshotFor({
          read_positions: { [ID.general]: 'u39' },
          unread: { [ID.general]: 0 },
        }),
      })
    );
    openFully();
    expect(scrollIntoView).not.toHaveBeenCalled();
  });

  it('marks nothing read, and offers Jump to first unread, when more is unread than is loaded', async () => {
    const full = page(HISTORY_PAGE_SIZE);
    const controller = makeController({
      messages: full,
      snapshot: snapshotFor({
        // Never read, and 321 unread: 121 of them are not loaded.
        read_positions: { [ID.general]: null },
        unread: { [ID.general]: 321 },
      }),
    });
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    openFully();
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_MIN_INTERVAL_MS * 3);
    });
    expect(controller.markRead).not.toHaveBeenCalled();

    const pill = screen.getByRole('button', { name: timelineCopy.jumpToFirstUnread });
    act(() => {
      fireEvent.click(pill);
    });
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    // An older page lands: 400 others are loaded now, more than the 321 unread.
    const older = Array.from({ length: HISTORY_PAGE_SIZE }, (_, index) =>
      message({
        id: `older-${index}`,
        body: `older ${index}`,
        at: new Date(2026, 8, 21, 9, index % 60),
      })
    );
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView');
    rerenderWith({ ...controller, messages: [...older, ...full] });
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('button', { name: timelineCopy.jumpToFirstUnread })).toBeNull();
    // The reader is put at the New line, now before the first unread message.
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'start' });
    // …and marking read may begin again.
    act(() => {
      vi.advanceTimersByTime(AUTO_READ_DWELL_MS * 2);
    });
    expect(controller.markRead).toHaveBeenCalled();
  });

  /** Never read, with more unread than the loaded page holds. */
  const unreadBeyondThePage = (unread: number) => {
    const full = page(HISTORY_PAGE_SIZE);
    return {
      full,
      controller: makeController({
        messages: full,
        snapshot: snapshotFor({
          read_positions: { [ID.general]: null },
          unread: { [ID.general]: unread },
        }),
      }),
    };
  };
  const olderPage = (label: string) =>
    Array.from({ length: HISTORY_PAGE_SIZE }, (_, index) =>
      message({
        id: `${label}-${index}`,
        body: `${label} ${index}`,
        at: new Date(2026, 8, 21, 9, index % 60),
      })
    );

  it('asks for the next page while each one adds messages and the unread start is still not loaded', () => {
    const { full, controller } = unreadBeyondThePage(700);
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    openFully();
    act(() => {
      fireEvent.click(screen.getByRole('button', { name: timelineCopy.jumpToFirstUnread }));
    });
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    rerenderWith({ ...controller, historyLoading: 'older' });
    // One page lands: 400 others are loaded, fewer than the 700 unread.
    const first = [...olderPage('older1'), ...full];
    rerenderWith({ ...controller, messages: first, historyLoading: null });
    expect(controller.loadOlder).toHaveBeenCalledTimes(2);
    rerenderWith({ ...controller, messages: first, historyLoading: 'older' });
    rerenderWith({
      ...controller,
      messages: [...olderPage('older2'), ...first],
      historyLoading: null,
    });
    // 600 loaded, still fewer than 700: the search goes on.
    expect(controller.loadOlder).toHaveBeenCalledTimes(3);
  });

  /**
   * W2-UIC-8: a page that failed for a reason that leaves the view standing (a 503 while Crew
   * reconnects, a rate limit) left the window as it was, and the search asked for it again the
   * moment it came back, for as long as the failure lasted, with a new error each time.
   */
  it('stops when a page adds nothing, instead of asking again for as long as it fails', () => {
    const { controller } = unreadBeyondThePage(321);
    const { rerenderWith } = renderWithController(<Timeline />, controller);
    openFully();
    act(() => {
      fireEvent.click(screen.getByRole('button', { name: timelineCopy.jumpToFirstUnread }));
    });
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    for (let attempt = 0; attempt < 5; attempt += 1) {
      rerenderWith({ ...controller, historyLoading: 'older' });
      rerenderWith({ ...controller, historyLoading: null });
    }
    expect(controller.loadOlder).toHaveBeenCalledTimes(1);
    // The pill stays, and pressing it again asks once more.
    act(() => {
      fireEvent.click(screen.getByRole('button', { name: timelineCopy.jumpToFirstUnread }));
    });
    expect(controller.loadOlder).toHaveBeenCalledTimes(2);
    rerenderWith({ ...controller, historyLoading: 'older' });
    rerenderWith({ ...controller, historyLoading: null });
    expect(controller.loadOlder).toHaveBeenCalledTimes(2);
  });
});

describe('keyboard', () => {
  it('moves between rows with the arrow keys, putting only that row’s actions in the Tab order', () => {
    const messages = [
      message({ id: 'a', body: 'first', actor_id: ID.bob }),
      message({ id: 'b', body: 'second', actor_id: ID.carol }),
    ];
    renderWithController(<Timeline />, makeController({ messages }));
    const log = screen.getByRole('log');
    const rows = log.querySelectorAll<HTMLElement>('[data-crew-row]');
    const copyButtons = () => screen.getAllByRole('button', { name: /^Copy text of / });
    expect(copyButtons().every((button) => button.tabIndex === -1)).toBe(true);

    log.focus();
    fireEvent.keyDown(log, { key: 'ArrowUp' });
    expect(rows[1]).toHaveFocus();
    expect(copyButtons()[1].tabIndex).toBe(0);
    expect(copyButtons()[0].tabIndex).toBe(-1);

    fireEvent.keyDown(rows[1], { key: 'ArrowUp' });
    expect(rows[0]).toHaveFocus();
    fireEvent.keyDown(rows[0], { key: 'End' });
    expect(rows[1]).toHaveFocus();
    fireEvent.keyDown(rows[1], { key: 'Home' });
    expect(rows[0]).toHaveFocus();
  });
});

describe('the Tab order through a channel (Q2-12)', () => {
  const TABLE = '| Sample | od600_t0 |\n|---|---|\n| WT-1 | 0.05 |';
  const tables = [
    message({ id: 't1', body: TABLE, at: new Date(2026, 8, 22, 10, 0) }),
    message({ id: 't2', body: TABLE, actor_id: ID.carol, at: new Date(2026, 8, 22, 10, 1) }),
    message({ id: 't3', body: TABLE, at: new Date(2026, 8, 22, 10, 9) }),
  ];

  const channelTitle = () =>
    screen.getByRole('button', { name: channelHeaderCopy.menuName('general') });

  async function tabsToComposer(user: ReturnType<typeof userEvent.setup>) {
    const composer = screen.getByRole('textbox', { name: 'Message #general' });
    let stops = 0;
    while (document.activeElement !== composer && stops < 20) {
      await user.tab();
      stops += 1;
    }
    expect(document.activeElement).toBe(composer);
    return stops;
  }

  it('goes from the header to the composer in at most six stops past three tables that fit', async () => {
    renderWithController(
      <>
        <ChannelHeader />
        <Timeline />
        <Composer />
      </>,
      makeController({ messages: tables })
    );
    const user = userEvent.setup(pointerAnywhere);
    // From the header's first stop, the channel's name: its badge, the member stack, the details
    // toggle, the log, the composer's `+` (one line since 2026-11-13, as the chat's), then the
    // message. Every table used to add a stop of its own.
    act(() => channelTitle().focus());
    expect(await tabsToComposer(user)).toBeLessThanOrEqual(6);
    // A table that fits is not a stop of its own.
    expect(document.querySelectorAll('.crew-md-table-scroll[tabindex]')).toHaveLength(0);
  });

  it('takes a used row’s actions back out of the Tab order once focus leaves the log', async () => {
    renderWithController(
      <>
        <ChannelHeader />
        <Timeline />
        <Composer />
      </>,
      makeController({ messages: tables })
    );
    const user = userEvent.setup(pointerAnywhere);
    const log = screen.getByRole('log');
    const copyButtons = () => screen.getAllByRole('button', { name: /^Copy text of / });
    // A person arrows onto a message: its actions join the Tab order…
    act(() => log.focus());
    fireEvent.keyDown(log, { key: 'ArrowUp' });
    expect(copyButtons().some((button) => button.tabIndex === 0)).toBe(true);
    // …and focus moves on, out of the log.
    act(() => channelTitle().focus());
    expect(copyButtons().every((button) => button.tabIndex === -1)).toBe(true);
    // So a Tab and some typing can never land on Copy text again (the header's stops, the log,
    // the composer's `+`, the message).
    expect(await tabsToComposer(user)).toBeLessThanOrEqual(6);
  });

  it('keeps the row’s actions in the Tab order while focus moves among them', () => {
    renderWithController(<Timeline />, makeController({ messages: tables }));
    const log = screen.getByRole('log');
    act(() => log.focus());
    fireEvent.keyDown(log, { key: 'ArrowUp' });
    const active = screen
      .getAllByRole('button', { name: /^Copy text of / })
      .find((button) => button.tabIndex === 0) as HTMLElement;
    act(() => active.focus());
    expect(active.tabIndex).toBe(0);
  });
});

describe('a read-only view (re-verification)', () => {
  it('draws the given view dimmed, with nothing that acts', () => {
    const controller = makeController({ snapshot: null, channel: null });
    renderWithController(
      <Timeline
        readOnly
        view={{
          snapshot: snapshotFor(),
          channel,
          messages: page(HISTORY_PAGE_SIZE),
          messagesLoaded: true,
          runs: [run()],
          labels: null,
          historyBefore: null,
        }}
      />,
      controller
    );
    expect(timelineRoot()).toHaveAttribute('data-readonly', 'true');
    expect(screen.getByRole('button', { name: 'Older messages' })).toBeDisabled();
    expect(screen.getByRole('button', { name: timelineCopy.taskStopLabel })).toBeDisabled();
    expect(screen.getByRole('button', { name: timelineCopy.taskOpenLabel })).toBeDisabled();
  });
});

describe('highlighting a task', () => {
  it('scrolls the task row into view, washes it once, and reports when the wash ends', () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView');
    const onHighlightDone = vi.fn();
    try {
      renderWithController(
        <Timeline highlightRunId={ID.run} onHighlightDone={onHighlightDone} />,
        makeController({
          messages: [message({ actor_id: ID.alice, run_id: ID.run, body: 'Task: Plot it' })],
          runs: [run()],
        })
      );
      const row = screen.getByRole('group', { name: /^Your agent · / });
      expect(row).toHaveClass('crew-highlight');
      expect(scrollIntoView).toHaveBeenCalledWith(expect.objectContaining({ block: 'center' }));
      fireEvent.animationEnd(row);
      expect(row).not.toHaveClass('crew-highlight');
      expect(onHighlightDone).toHaveBeenCalledTimes(1);
    } finally {
      scrollIntoView.mockRestore();
    }
  });
});

describe('the stylesheet (what jsdom cannot lay out)', () => {
  const css = readFileSync(join(__dirname, 'timeline.css'), 'utf8').replace(
    /\/\*[\s\S]*?\*\//g,
    ''
  );
  const rule = (selector: string, sheet = css) => {
    const at = sheet.indexOf(`${selector} {`);
    if (at < 0) throw new Error(`no rule for ${selector}`);
    return sheet.slice(at, sheet.indexOf('}', at));
  };

  it('keeps the hover toolbar off the New label and off the day band above it (T-56)', () => {
    // Both selectors share one rule; the stylesheet may wrap them across lines.
    const flat = css.replace(/\s+/g, ' ');
    expect(flat).toContain(
      '.crew-new-divider + .crew-message-group > .crew-message-row:first-child > .crew-row-actions, .crew-day-label + .crew-message-group > .crew-message-row:first-child > .crew-row-actions { top: 4px; }'
    );
  });

  it('rides the day on a full-width band that hides a line whole, never a pill over it (Q3-19)', () => {
    const band = rule('.crew-day-label');
    expect(band).toMatch(/position: sticky;/);
    expect(band).toMatch(/top: 0;/);
    // Over the hover toolbar (z-index 3) of a row sliding beneath it.
    expect(band).toMatch(/z-index: 4;/);
    expect(rule('.crew-row-actions')).toMatch(/z-index: 3;/);
    expect(rule('.crew-timeline')).toMatch(/--crew-day-band-line: 28px;/);
    expect(band).toMatch(/height: var\(--crew-day-band-line\);/);
    // The column's own 16px gutters too, so no word is cut at the band's edge.
    expect(band).toMatch(/margin: 10px -16px 4px;/);
    // The sticky band must paint the same opaque surface as the conversation in every theme.
    const app = readFileSync(join(__dirname, '..', 'crew-app.css'), 'utf8');
    expect(rule('.crew-app', app)).toContain('background-color: var(--background-default);');
    expect(band.match(/background(?:-color)?:[^;]+;/g)).toEqual([
      'background-color: var(--background-default);',
    ]);
    expect(band).not.toMatch(/opacity:/);
    // It takes the pointer, so a click on it never reaches a control hidden under it.
    expect(band).not.toMatch(/pointer-events/);
    expect(band).toMatch(/border-bottom: 1px solid var\(--border-subtle\);/);
    // The scroller's top fade takes only the band's padding, never the 28px with the name.
    expect(band).toMatch(/padding: var\(--scroll-fade-top\) 16px 0;/);
    expect(rule('.crew-day-pill')).not.toMatch(/box-shadow|border-radius/);
    // Forced colours keep the band's ground and its line.
    const forced = css.slice(css.indexOf('@media (forced-colors: active)'));
    expect(forced).toMatch(
      /\.crew-day-label \{\s*border-bottom: 1px solid CanvasText;\s*background-color: Canvas;/
    );
    // The New line stays in the flow; only the day's band rides the top.
    expect(rule('.crew-new-divider')).not.toMatch(/sticky/);
    expect(rule(".crew-day-label[data-new='true']")).toMatch(/var\(--accent-bar\)/);
  });

  it('stops a scroll into view under the day band, not under the fade alone (Q3-19, WCAG 2.4.11)', () => {
    // The band covers fade + line + hairline; the shared rule stopped only the
    // fade short, so a row arrowed to at the top landed wholly behind the band.
    expect(
      rule('.crew-timeline > .crew-timeline-scroll > [data-radix-scroll-area-viewport]')
    ).toMatch(
      /scroll-padding-top: calc\(var\(--scroll-fade-top\) \+ var\(--crew-day-band-line\) \+ 1px\);/
    );
    const band = rule('.crew-day-label');
    expect(band).toMatch(/padding: var\(--scroll-fade-top\) 16px 0;/);
    expect(band).toMatch(/border-bottom: 1px solid /);
    // A focused row reveals its hover cluster above its top: it stops that much lower.
    expect(rule('.crew-timeline')).toMatch(/--crew-row-actions-rise: 12px;/);
    expect(rule('.crew-message-row')).toMatch(/scroll-margin-top: var\(--crew-row-actions-rise\);/);
    expect(rule('.crew-row-actions')).toMatch(/top: calc\(-1 \* var\(--crew-row-actions-rise\)\);/);
  });

  it('rings a focused row, keeping its fill: the fill alone was 1.3:1 (Q3-21)', () => {
    const focused = rule('.crew-message-row:focus-visible');
    expect(focused).toMatch(/outline: 2px solid var\(--ring\);/);
    expect(focused).toMatch(/outline-offset: -2px;/);
    expect(focused).toMatch(/background-color: var\(--background-focus\);/);
    expect(rule('.crew-task-row:focus-visible')).toMatch(/outline: 2px solid var\(--ring\);/);
  });

  it('sets the head’s author names at 600, and only the names (Q3-24)', () => {
    expect(
      rule(".crew-message-author [data-person-part='name'],\n.crew-message-author-lead")
    ).toMatch(/font-weight: 600;/);
  });

  it('fades a table or code block that has more to its right, and not at the end (Q3-18)', () => {
    expect(
      rule(".crew-md-code-body[data-overflow='true'],\n.crew-md-table-scroll[data-overflow='true']")
    ).toMatch(/mask-image: linear-gradient\(to right, black calc\(100% - 40px\), transparent\);/);
    // The mask would fade the right side of the box's inset focus edge too.
    expect(
      rule(
        ".crew-md-code-body[data-overflow='true']:focus-visible,\n.crew-md-table-scroll[data-overflow='true']:focus-visible"
      )
    ).toMatch(/mask-image: none;/);
  });

  it('never splits a table heading or a number, and draws horizontal rules only (Q2-52)', () => {
    const cell = rule('.crew-md-cell');
    expect(cell).toMatch(/overflow-wrap: normal;/);
    expect(cell).toMatch(/padding: 11px 16px;/);
    expect(cell).not.toMatch(/border-inline-start/);
    expect(rule(".crew-md-cell[data-head='true'],\n.crew-md-cell:not(:first-child)")).toMatch(
      /white-space: nowrap;/
    );
    expect(rule('.crew-md-cell .crew-md-code-inline')).toMatch(/background-color: transparent;/);
  });

  it('gives tables tabular numbers and the element radius (T-62)', () => {
    const table = rule('.crew-md-table');
    expect(table).toMatch(/font-variant-numeric: tabular-nums;/);
    expect(table).toMatch(/border-radius: var\(--radius-element\);/);
    // A collapsed table ignores its radius.
    expect(table).toMatch(/border-collapse: separate;/);
    expect(table).toMatch(/overflow: hidden;/);
  });

  it('draws the toolbar after the message without a hover pointer, though it comes first in the DOM (Q4-22)', () => {
    // Tab reaches the toolbar before the file cards; on a touch screen it still sits below.
    const touch = css.slice(css.indexOf('@media (hover: none)'));
    expect(touch).toMatch(/\.crew-row-actions \{[^}]*position: static;[^}]*order: 1;/);
  });

  it('keeps the New line and the toolbar’s button edges in forced colours (Q4-25)', () => {
    const forced = css.slice(css.indexOf('@media (forced-colors: active)'));
    expect(forced).toMatch(
      /\.crew-new-divider::before \{\s*background-color: CanvasText;\s*forced-color-adjust: none;/
    );
    expect(forced).toMatch(/\.crew-row-action \{\s*border: 1px solid ButtonText;/);
  });

  it('draws a wide table’s cut edge on every row, outside its fade (Q4-26)', () => {
    // Its own rule, after the fade it shares with code blocks. The fade stops 1px short, so the
    // border's own pixel stays opaque.
    expect(css.replace(/\s+/g, ' ')).toContain(
      ".crew-md-table-scroll[data-overflow='true'] { border-right: 1px solid var(--border-subtle); mask-image: linear-gradient( to right, black calc(100% - 41px), transparent calc(100% - 1px), black calc(100% - 1px) ); }"
    );
  });

  it('keeps room under the last row while a pill shows, and anchors the view itself (QA M6)', () => {
    // The pill stands 12px above the log's end and is 32px tall: the last row used to sit 19px
    // under it for as long as an older page was shown.
    const pill = css.match(/\.crew-timeline-pill-slot \{[^}]*bottom: (\d+)px;/);
    expect(pill?.[1]).toBe('12');
    const reserve = css.match(/--crew-pill-reserve: (\d+)px;/);
    expect(Number(reserve?.[1])).toBeGreaterThanOrEqual(12 + 32 + 8);
    expect(css).toMatch(
      /\.crew-timeline\[data-pill\] \.crew-timeline-log \{\s*padding-block-end: var\(--crew-pill-reserve\);/
    );
    // The timeline keeps the reader's place when rows are added above: the browser must not too.
    expect(css).toMatch(/\[data-radix-scroll-area-viewport\] \{\s*overflow-anchor: none;/);
  });

  it('sets every message body on the 14/21 reading line (T-62, Q2-58)', () => {
    expect(css).toMatch(/\.crew-md,\s*\.crew-message-gutter-time \{\s*line-height: 21px;/);
  });
});
