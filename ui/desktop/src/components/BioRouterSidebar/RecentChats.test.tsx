import { act, fireEvent, render, screen, within } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { chatKindOf } from '../chats/chatKind';
import type { SessionSummary } from '../../api';
import { SidebarProvider } from '../ui/sidebar';
import RecentChats, { chatHoverDetail, formatTimeSinceLastWorked } from './RecentChats';
import { sidebarCopy } from './copy';
import { DEFAULT_SIDEBAR_CHAT_VIEW } from './sidebarChatView';

const now = Date.parse('2026-07-15T12:00:00.000Z');

beforeEach(() => {
  // The disclosure persists to localStorage, which survives between tests.
  window.localStorage.clear();
});

beforeAll(() => {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
});

function makeSession(index: number, referenceTime = now): SessionSummary {
  const updatedAt = new Date(referenceTime - index * 60_000).toISOString();
  return {
    id: `session-${index}`,
    name: `Chat ${index}`,
    created_at: updatedAt,
    updated_at: updatedAt,
    working_dir: `/workspace/project-${index}`,
    message_count: index,
    user_set_name: false,
  };
}

function renderRecentChats(props: Partial<ComponentProps<typeof RecentChats>> = {}) {
  const currentTime = Date.now();
  return render(
    <SidebarProvider>
      <RecentChats
        sessions={[
          makeSession(2, currentTime),
          makeSession(0, currentTime),
          makeSession(1, currentTime),
        ]}
        runningSessionIds={new Set(['session-1'])}
        hasMore={false}
        isLoadingMore={false}
        onLoadMore={vi.fn()}
        onOpen={vi.fn()}
        onViewAll={vi.fn()}
        view={DEFAULT_SIDEBAR_CHAT_VIEW}
        onViewChange={vi.fn()}
        {...props}
      />
    </SidebarProvider>
  );
}

describe('the date buckets', () => {
  /**
   * Coarse buckets, never a header per day (spec 3.4, F-07): the arranging
   * itself is tested in `sidebarChatView.test.ts`; this pins what the list
   * draws for it.
   */
  it('draws one quiet bucket label over the day, not a date per day', () => {
    renderRecentChats();
    const today = screen.getByText('Today');
    expect(today).toHaveClass('br-sidebar-bucket');
    expect(screen.queryByText(/^[A-Z][a-z]{2} \d{1,2}$/)).toBeNull();
  });
});

describe('sessionKind', () => {
  // `SessionSummary` exposes no kind/branch field, so the title is the only
  // signal available — see the note on `sessionKind`.
  it('reads the session kind off the title', () => {
    const kindOf = (name: string) => chatKindOf({ ...makeSession(0), name });

    expect(kindOf('Status check-in')).toBe('chat');
    expect(kindOf('Greeting 2 (branch 1)')).toBe('branch');
    expect(kindOf('Multiple sclerosis knowledge graph (branch 12)')).toBe('branch');
    expect(kindOf('app:spec-002-cohort-followup')).toBe('app');
    expect(kindOf('  app:padded  ')).toBe('app');
  });

  it('does not mistake prose that merely mentions a branch for a real branch', () => {
    expect(chatKindOf({ ...makeSession(0), name: 'Which git branch 2 use?' })).toBe('chat');
    expect(chatKindOf({ ...makeSession(0), name: 'Refactor the app: rename it' })).toBe('chat');
  });
});

describe('formatTimeSinceLastWorked', () => {
  it('renders concise elapsed time suitable for the sidebar summary', () => {
    expect(formatTimeSinceLastWorked(new Date(now - 36 * 60_000).toISOString(), now)).toBe(
      '36m ago'
    );
    expect(formatTimeSinceLastWorked(new Date(now - 3 * 24 * 60 * 60_000).toISOString(), now)).toBe(
      '3d ago'
    );
  });
});

/**
 * A keyboard user arriving on a row. The shared tooltip opens on focus only when
 * the Tab key moved it (Q2-56) — a focus a program restores opens nothing — so
 * the summary is reached the way a person reaches it: Tab down, focus, Tab up.
 */
function focusWithTab(element: HTMLElement) {
  fireEvent.keyDown(document.body, { key: 'Tab' });
  fireEvent.focus(element);
  fireEvent.keyUp(document.body, { key: 'Tab' });
}

describe('RecentChats', () => {
  it('opens individual chats, marks an ongoing chat, and exposes a compact summary on focus', async () => {
    const onOpen = vi.fn();
    renderRecentChats({ onOpen, activeSessionId: 'session-0' });

    const currentChat = screen.getByTestId('recent-chat-session-0');
    const ongoingChat = screen.getByTestId('recent-chat-session-1');
    expect(ongoingChat).toHaveAccessibleName('Open ongoing chat: Chat 1');
    // One authored row recipe (`sidebar.css`): 28px, 13px, muted at rest, the
    // accent rail on the current row. jsdom runs no CSS, so the class contract
    // is pinned here and the geometry in `sidebarGeometry.browser.test.ts`.
    expect(ongoingChat).toHaveClass('br-nav-row', 'br-chat-row');
    expect(ongoingChat.closest('ul')).toHaveClass('br-nav-list');
    expect(currentChat).toHaveAttribute('aria-current', 'page');
    expect(ongoingChat).not.toHaveAttribute('aria-current');
    expect(screen.getByTestId('running-chat-indicator-session-1')).toHaveClass('br-chat-row-ring');
    expect(ongoingChat).toHaveTextContent('Chat 1');
    expect(ongoingChat).not.toHaveTextContent('1 message');
    expect(screen.getByTestId('recents-disclosure')).toHaveTextContent(sidebarCopy.chats.header);

    fireEvent.click(currentChat);
    // One click, one real tab. The row hands over the NAME it is already
    // rendering, so the tab opens titled.
    expect(onOpen).toHaveBeenCalledWith('session-0', 'Chat 0', false);

    // Double click is not a distinct gesture: it is two opens of the same chat,
    // which the reducer collapses to an activate. Never a rename.
    onOpen.mockClear();
    fireEvent.doubleClick(currentChat);
    expect(onOpen.mock.calls.every((call) => call[0] === 'session-0')).toBe(true);
    expect(screen.queryByRole('textbox')).toBeNull();

    // Two lines at most: the title only when it is cut short (jsdom measures
    // nothing, so it is not), then `path · time · messages` in one line.
    focusWithTab(currentChat);
    const [summary] = await screen.findAllByTestId('recent-chat-summary-session-0');
    expect(summary).toHaveTextContent('/workspace/project-0 · Just now · 0 messages');
    expect(summary.querySelector('svg')).toBeNull();
  });

  it('preserves a user-chosen title that matches the legacy placeholder', () => {
    const onOpen = vi.fn();
    renderRecentChats({
      sessions: [{ ...makeSession(0), name: 'New Session', user_set_name: true }],
      onOpen,
    });

    fireEvent.click(screen.getByTestId('recent-chat-session-0'));

    expect(onOpen).toHaveBeenCalledWith('session-0', 'New Session', true);
  });

  it('truncates an overlong row title while preserving the full hover summary', async () => {
    const stored = 'app:ucsf-versa-gpt55-kb-visualizer-smoke-with-an-even-longer-suffix';
    const longSession = { ...makeSession(0), name: stored };
    renderRecentChats({ sessions: [longSession] });
    // An app's chat reads as the app's name, as in History (`historyRowTitle`, V1-R3-6).
    const longTitle = 'Ucsf versa gpt55 kb visualizer smoke with an even longer suffix';

    const row = screen.getByTestId('recent-chat-session-0');
    expect(screen.queryByText(stored)).toBeNull();
    const title = screen.getByText(longTitle);
    expect(row).toHaveClass('br-nav-row');
    expect(title).toHaveClass('br-nav-row-label');

    // A cut title earns the card's first line.
    Object.defineProperties(title, {
      scrollWidth: { configurable: true, value: 400 },
      clientWidth: { configurable: true, value: 180 },
    });
    focusWithTab(row);
    const [summary] = await screen.findAllByTestId('recent-chat-summary-session-0');
    expect(summary).toHaveTextContent(longTitle);
  });

  it('keeps the full chat history one click away from the Chats header', () => {
    const onViewAll = vi.fn();
    renderRecentChats({ onViewAll });

    // A 24px icon button named "All chats", in place of the "See all" link.
    const viewAllButton = screen.getByTestId('view-all-chat-history');
    expect(viewAllButton).toHaveAccessibleName(sidebarCopy.chats.allChats);
    expect(viewAllButton).not.toHaveTextContent('See all');
    expect(screen.getByRole('button', { name: sidebarCopy.chats.viewOptions })).toHaveAttribute(
      'aria-haspopup',
      'menu'
    );

    fireEvent.click(viewAllButton);
    expect(onViewAll).toHaveBeenCalledOnce();
  });

  it('reads Chats in sentence case, with no caps label and no See all', () => {
    renderRecentChats();
    expect(screen.queryByText('Recents')).toBeNull();
    expect(screen.queryByText('RECENTS')).toBeNull();
    expect(screen.queryByText('See all')).toBeNull();
    expect(screen.getByText(sidebarCopy.chats.header)).toBeInTheDocument();
  });

  it('keeps All chats reachable while the list is retracted, so history is never stranded', () => {
    renderRecentChats();

    fireEvent.click(screen.getByTestId('recents-disclosure'));

    expect(screen.getByTestId('view-all-chat-history')).toBeVisible();
  });

  it('keeps All chats beside the header when the list is empty', () => {
    renderRecentChats({ sessions: [] });

    expect(screen.getByTestId('recent-chat-scroll')).toHaveClass('br-sidebar-chats-scroll');
    expect(screen.getByText(sidebarCopy.chats.empty)).toBeInTheDocument();
    expect(screen.getByTestId('view-all-chat-history')).toBeInTheDocument();
  });

  it('retracts the history behind the Chats header', () => {
    renderRecentChats();

    const disclosure = screen.getByTestId('recents-disclosure');
    const scrollWell = screen.getByTestId('recent-chat-scroll');
    expect(disclosure).toHaveAttribute('aria-expanded', 'true');
    expect(disclosure).toHaveAttribute('aria-controls', scrollWell.id);
    expect(scrollWell).toBeVisible();
    expect(screen.getByTestId('recent-chat-session-0')).toBeVisible();

    fireEvent.click(disclosure);

    expect(disclosure).toHaveAttribute('aria-expanded', 'false');
    expect(scrollWell).not.toBeVisible();
    expect(screen.getByTestId('recent-chat-session-0')).not.toBeVisible();

    fireEvent.click(disclosure);

    expect(disclosure).toHaveAttribute('aria-expanded', 'true');
    expect(scrollWell).toBeVisible();
  });

  it('restores the retracted state from storage on the next mount', () => {
    const { unmount } = renderRecentChats();
    fireEvent.click(screen.getByTestId('recents-disclosure'));
    unmount();

    renderRecentChats();

    expect(screen.getByTestId('recents-disclosure')).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByTestId('recent-chat-scroll')).not.toBeVisible();
  });

  it('leads each row with a glyph for the session kind and accents the active one', () => {
    const sessions = [
      { ...makeSession(0), name: 'Status check-in' },
      { ...makeSession(1), name: 'Greeting 2 (branch 1)' },
      { ...makeSession(2), name: 'app:spec-002-cohort-followup' },
    ];
    renderRecentChats({ sessions, activeSessionId: 'session-1' });

    expect(screen.getByTestId('recent-chat-glyph-session-0')).toHaveAttribute(
      'data-chat-kind',
      'chat'
    );
    expect(screen.getByTestId('recent-chat-glyph-session-1')).toHaveAttribute(
      'data-chat-kind',
      'branch'
    );
    expect(screen.getByTestId('recent-chat-glyph-session-2')).toHaveAttribute(
      'data-chat-kind',
      'app'
    );

    // A 16px slot (`.br-chat-kind-icon`), the body muted, default ink on the
    // row the user is in; the lock badge alone wears the accent (spec 3.3).
    expect(screen.getByTestId('recent-chat-glyph-session-0')).toHaveClass(
      'br-chat-kind-icon',
      'text-text-muted'
    );
    expect(screen.getByTestId('recent-chat-glyph-session-1')).toHaveClass('text-text-default');
    expect(screen.getByTestId('recent-chat-glyph-session-1')).not.toHaveClass('text-accent-bar');
    // The icon library pins every glyph to one stroke weight (design.md §3.9).
    expect(screen.getByTestId('recent-chat-glyph-session-0')).toHaveAttribute(
      'stroke-width',
      '1.5'
    );
  });

  it('requests another page when the user scrolls near the end of the loaded chats', () => {
    const onLoadMore = vi.fn();
    renderRecentChats({ hasMore: true, onLoadMore });

    const scrollContainer = screen.getByTestId('recent-chat-scroll');
    Object.defineProperties(scrollContainer, {
      clientHeight: { configurable: true, value: 100 },
      scrollHeight: { configurable: true, value: 500 },
      scrollTop: { configurable: true, value: 350 },
    });

    fireEvent.scroll(scrollContainer);
    expect(onLoadMore).toHaveBeenCalledOnce();
  });

  // This block deliberately never names the badge component: Task 27's gate
  // greps src/components for that name and expects an exact file list.
  it('marks a private chat in the sidebar rail', () => {
    renderRecentChats({
      sessions: [{ ...makeSession(0), privacy_tier: 'private' }],
    });
    const glyph = screen.getByTestId('recent-chat-glyph-session-0');
    expect(glyph).toHaveAttribute('data-privacy', 'private');
    // ⚠ The tier is carried by the GLYPH's shape, not by a hue, so it survives
    // for anyone who cannot separate the two inks. A private plain chat is the
    // padlocked bubble; a public one is not.
    expect(glyph.getAttribute('aria-label')).toBe('Private chat');
  });

  it('leaves public and untiered chats unmarked on this 28px row', () => {
    renderRecentChats({
      sessions: [
        { ...makeSession(0), privacy_tier: 'public' },
        { ...makeSession(1) },
        { ...makeSession(2), privacy_tier: 'private' },
      ],
    });
    // Every row has a glyph now — the marker is which one, not whether one is
    // there. Exactly one row may claim the private tier, and an untiered row
    // must not: reading "no tier recorded" as private would mark half the
    // history, and reading it as private-looking is the same failure. Nor may
    // it claim Public, which is the same guess the other way round — it is
    // drawn as not yet known.
    const glyphs = [0, 1, 2].map((i) => screen.getByTestId(`recent-chat-glyph-session-${i}`));
    expect(glyphs.map((g) => g.getAttribute('data-privacy'))).toEqual([
      'public',
      'unknown',
      'private',
    ]);
    expect(glyphs.filter((g) => g.getAttribute('aria-label') === 'Private chat')).toHaveLength(1);
  });

  it('shows the privacy marker and the running indicator on the same row', () => {
    renderRecentChats({
      sessions: [{ ...makeSession(1), privacy_tier: 'private' }],
      runningSessionIds: new Set(['session-1']),
    });
    expect(screen.getByTestId('running-chat-indicator-session-1')).toBeInTheDocument();
    expect(screen.getByTestId('recent-chat-glyph-session-1')).toHaveAttribute(
      'data-privacy',
      'private'
    );
  });
});

describe('chatHoverDetail', () => {
  it('writes the folder with ~ for home, the time and the count on one line', () => {
    const session = { ...makeSession(3), working_dir: '/Users/me/lab/cohort' };
    expect(chatHoverDetail(session, '/Users/me', now)).toBe('~/lab/cohort · 3m ago · 3 messages');
  });
});

/**
 * R-30. Under Last activity a chat moves only when something happens in it, and opening one is
 * not that. The list draws the order the daemon gave it and keeps no recency of its own, so
 * making a chat the open one, or clicking its row, moves no row.
 */
describe('opening a chat is not activity', () => {
  const order = () =>
    Array.from(document.querySelectorAll('[data-row^="chat:"]')).map((row) =>
      row.getAttribute('data-row')
    );

  it('leaves every row where the daemon put it when another chat becomes the open one', () => {
    const currentTime = Date.now();
    const sessions = [
      makeSession(0, currentTime),
      makeSession(1, currentTime),
      makeSession(2, currentTime),
    ];
    const onOpen = vi.fn();
    const draw = (activeSessionId: string | null) => (
      <SidebarProvider>
        <RecentChats
          sessions={sessions}
          runningSessionIds={new Set()}
          hasMore={false}
          isLoadingMore={false}
          onLoadMore={vi.fn()}
          onOpen={onOpen}
          onViewAll={vi.fn()}
          view={DEFAULT_SIDEBAR_CHAT_VIEW}
          onViewChange={vi.fn()}
          activeSessionId={activeSessionId}
        />
      </SidebarProvider>
    );
    const { rerender } = render(draw(null));
    const asDrawn = order();
    expect(asDrawn).toEqual(['chat:session-0', 'chat:session-1', 'chat:session-2']);

    // The oldest chat is clicked, and the shell makes it the open one.
    fireEvent.click(screen.getByTestId('recent-chat-session-2'));
    expect(onOpen).toHaveBeenCalledWith('session-2', 'Chat 2', false);
    rerender(draw('session-2'));
    expect(screen.getByTestId('recent-chat-session-2')).toHaveAttribute('aria-current', 'page');
    expect(order()).toEqual(asDrawn);

    // Switching to another one moves nothing either.
    rerender(draw('session-1'));
    expect(order()).toEqual(asDrawn);
  });
});

/**
 * Vision V1-H2, the list's half, V1-R2-3 and V1-R3-3. A non-default view needs the whole list,
 * and the full read lands all at once, often under the pointer. The view is not drawn from part
 * of the list: drawn from its first page, a name sort showed the wrong 50 chats in name order and
 * reordered every one of them 0.2 to 0.4 s later, under a resting pointer. Until the read lands
 * the list draws the view it drew before, or, on a first load, nothing but "Loading chats…".
 */
describe('a full read that lands under the pointer', () => {
  const named = (index: number, name: string) => ({ ...makeSession(index), name });
  const order = () =>
    Array.from(document.querySelectorAll('[data-row^="chat:"]')).map((row) =>
      row.getAttribute('data-row')
    );
  const viewChanged = () =>
    document.querySelector('.br-sidebar-chat-groups')?.getAttribute('data-view-changed') ?? null;
  const byName = { groupBy: 'none', sortBy: 'name' } as const;
  const props = {
    runningSessionIds: new Set<string>(),
    onLoadMore: vi.fn(),
    onOpen: vi.fn(),
    onViewAll: vi.fn(),
    view: byName,
    onViewChange: vi.fn(),
  };
  type View = ComponentProps<typeof RecentChats>['view'];
  const reading = (sessions: SessionSummary[], view: View = byName) => (
    <SidebarProvider>
      <RecentChats
        {...props}
        view={view}
        sessions={sessions}
        hasMore
        isLoadingMore={false}
        isLoadingAll
      />
    </SidebarProvider>
  );
  const read = (sessions: SessionSummary[], view: View = byName) => (
    <SidebarProvider>
      <RecentChats
        {...props}
        view={view}
        sessions={sessions}
        hasMore={false}
        isLoadingMore={false}
        isLoadingAll={false}
      />
    </SidebarProvider>
  );

  it('draws no part of a stored view while it is read, then the complete list, held', () => {
    // A reload with None / Name stored: the first page has landed and the rest is being read.
    const firstPage = [named(0, 'Cohort'), named(1, 'Dose')];
    const { rerender } = render(reading(firstPage));
    expect(order()).toEqual([]);
    expect(screen.getByRole('status')).toHaveTextContent(sidebarCopy.chats.loading);

    const list = screen.getByTestId('recent-chat-scroll');
    fireEvent.pointerEnter(list);
    const renamed = [firstPage[0], named(1, 'Aardvark')];
    rerender(reading(renamed));
    expect(order()).toEqual([]);

    // The read lands with the pointer still over the list: the complete arrangement is the
    // first one drawn, at rest (no view-change fade: nothing was drawn before it).
    const complete = [...renamed, named(2, 'Atlas'), named(3, 'Biopsy'), named(4, 'Survey')];
    rerender(read(complete));
    const arranged = [
      'chat:session-1',
      'chat:session-2',
      'chat:session-3',
      'chat:session-0',
      'chat:session-4',
    ];
    expect(order()).toEqual(arranged);
    expect(viewChanged()).toBeNull();
    // The "Loading chats…" status went with the read: the list on screen is the whole list.
    expect(screen.queryByRole('status')).toBeNull();

    // From here the complete list is what the pointer holds: a live re-sort waits.
    rerender(read([...complete.slice(0, 4), named(4, 'Aaa')]));
    expect(order()).toEqual(arranged);

    fireEvent.pointerLeave(list);
    expect(order()).toEqual([
      'chat:session-4',
      'chat:session-1',
      'chat:session-2',
      'chat:session-3',
      'chat:session-0',
    ]);
  });

  it('keeps drawing the previous view after a switch until the read lands, then moves once', () => {
    // The default view with its first rows paged in, the pointer resting on the list.
    const currentTime = Date.now();
    const head = [
      { ...makeSession(0, currentTime), name: 'Survey' },
      { ...makeSession(1, currentTime), name: 'Cohort' },
      { ...makeSession(2, currentTime), name: 'Biopsy' },
    ];
    const { rerender } = render(
      <SidebarProvider>
        <RecentChats
          {...props}
          view={DEFAULT_SIDEBAR_CHAT_VIEW}
          sessions={head}
          hasMore
          isLoadingMore={false}
          isLoadingAll={false}
        />
      </SidebarProvider>
    );
    const asDrawn = ['chat:session-0', 'chat:session-1', 'chat:session-2'];
    expect(order()).toEqual(asDrawn);
    fireEvent.pointerEnter(screen.getByTestId('recent-chat-scroll'));

    // Sort by Name: the rows stay where they are while the rest is read, and the foot says so.
    rerender(reading(head));
    expect(order()).toEqual(asDrawn);
    expect(viewChanged()).toBeNull();
    expect(screen.getByTestId('recent-chat-loading')).toHaveTextContent(sidebarCopy.chats.loading);

    // The read lands: the complete name order, drawn once, as a view change.
    const complete = [...head, { ...makeSession(3, currentTime), name: 'Aardvark' }];
    rerender(read(complete));
    expect(order()).toEqual([
      'chat:session-3',
      'chat:session-2',
      'chat:session-1',
      'chat:session-0',
    ]);
    expect(viewChanged()).toBe('true');
    expect(screen.queryByTestId('recent-chat-loading')).toBeNull();
  });

  it('holds a first load from the rows it draws, not from the empty list before them', () => {
    const view = DEFAULT_SIDEBAR_CHAT_VIEW;
    const currentTime = Date.now();
    const draw = (sessions: SessionSummary[]) => (
      <SidebarProvider>
        <RecentChats
          {...props}
          view={view}
          sessions={sessions}
          hasMore={sessions.length === 0}
          isLoadingMore={sessions.length === 0}
        />
      </SidebarProvider>
    );
    // A reload with the pointer resting on the list: nothing has loaded yet.
    const { rerender } = render(draw([]));
    fireEvent.pointerEnter(screen.getByTestId('recent-chat-scroll'));

    const firstPage = [makeSession(0, currentTime), makeSession(1, currentTime)];
    rerender(draw(firstPage));
    expect(order()).toEqual(['chat:session-0', 'chat:session-1']);

    // A turn in the second chat raises it; under the pointer it waits. Held from the empty
    // list, every row counted as "arriving below nothing" and moved at once.
    const raised = { ...firstPage[1], updated_at: new Date(currentTime + 60_000).toISOString() };
    rerender(draw([firstPage[0], raised]));
    expect(order()).toEqual(['chat:session-0', 'chat:session-1']);

    fireEvent.pointerLeave(screen.getByTestId('recent-chat-scroll'));
    expect(order()).toEqual(['chat:session-1', 'chat:session-0']);
  });
});

/**
 * Vision V1-M9. Collapsing Chats (or closing the sidebar) hides a row without unmounting it, and
 * no pointer event tells the hover card its anchor went: it stayed open and floated to the
 * window's top-left over the titlebar controls until the pointer next moved.
 */
describe('the hover card goes with its row', () => {
  it('closes when the Chats list collapses', async () => {
    renderRecentChats();
    focusWithTab(screen.getByTestId('recent-chat-session-0'));
    await screen.findAllByTestId('recent-chat-summary-session-0');

    fireEvent.click(screen.getByTestId('recents-disclosure'));
    expect(screen.queryAllByTestId('recent-chat-summary-session-0')).toEqual([]);

    // Opening the list again does not bring back a card nobody asked for.
    fireEvent.click(screen.getByTestId('recents-disclosure'));
    expect(screen.queryAllByTestId('recent-chat-summary-session-0')).toEqual([]);
  });

  it('closes when the sidebar closes', async () => {
    renderRecentChats();
    focusWithTab(screen.getByTestId('recent-chat-session-0'));
    await screen.findAllByTestId('recent-chat-summary-session-0');

    fireEvent.keyDown(window, { key: 'b', metaKey: true });
    expect(screen.queryAllByTestId('recent-chat-summary-session-0')).toEqual([]);
  });
});

/**
 * Vision V1-R3-6 (inbox WS-HISTORY-3). The scheduler names a run's chat `Scheduled job: <job id>`
 * and the clock glyph already says "scheduled", so the row shows the job id, as History does
 * (`historyRowTitle`). Display only: the rename starts from the stored name.
 */
describe('a scheduled run says its kind once, in the glyph', () => {
  function renderScheduled() {
    const at = Date.now();
    renderRecentChats({
      sessions: [
        {
          ...makeSession(0, at),
          id: 'run',
          name: 'Scheduled job: daily-meditation',
          session_type: 'scheduled',
        },
        { ...makeSession(1, at), id: 'person', name: 'Scheduled job: notes', session_type: 'user' },
      ],
    });
  }
  const label = (id: string) =>
    screen.getByTestId(`recent-chat-${id}`).querySelector('.br-nav-row-label')?.textContent;

  it('shows the job id, and names it so, while a chat a person titled that way keeps its title', () => {
    renderScheduled();
    expect(label('run')).toBe('daily-meditation');
    expect(screen.getByTestId('recent-chat-run')).toHaveAttribute(
      'aria-label',
      sidebarCopy.chats.openChat('daily-meditation')
    );
    expect(screen.getByTestId('recent-chat-more-run')).toHaveAttribute(
      'aria-label',
      sidebarCopy.chats.moreActions('daily-meditation')
    );
    expect(label('person')).toBe('Scheduled job: notes');
  });

  it('starts a rename from the stored name', async () => {
    renderScheduled();
    const row = screen.getByTestId('recent-chat-run');
    row.focus();
    fireEvent.keyDown(row, { key: 'F2' });
    const editor = await screen.findByRole('textbox', { name: 'Rename chat daily-meditation' });
    expect(editor).toHaveValue('Scheduled job: daily-meditation');
    fireEvent.keyDown(editor, { key: 'Escape' });
  });

  it('names the shown title in the delete sentence', async () => {
    renderScheduled();
    fireEvent.contextMenu(screen.getByTestId('recent-chat-run'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Delete chat…' }));
    expect(
      await screen.findByText(`Delete "daily-meditation"? This can't be undone.`)
    ).toBeInTheDocument();
  });
});

describe('ACP chats', () => {
  const acpSessions = ['SPOKEtest', 'SPOKEdev'].map((project_name, index) => ({
    ...makeSession(index + 10),
    working_dir: '/shared',
    acp: { client: 'SPOKE Explorer', project_id: project_name, project_name },
  }));

  it('remembers the section and project disclosures without duplicating or hiding ordinary chats', () => {
    const props = { acpSessions, acpTotal: 153, acpHasMore: true };
    const first = renderRecentChats(props);
    const section = screen.getByRole('button', { name: 'ACP chats 153' });
    expect(section).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Chat 10')).toBeNull();
    expect(screen.getByText('Chat 0')).toBeVisible();
    fireEvent.click(section);
    expect(screen.getByText('Chat 10')).toBeVisible();
    expect(screen.getByText('Chat 11')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /SPOKE Explorer · SPOKEtest/ }));
    first.unmount();

    renderRecentChats(props);
    expect(screen.getByRole('button', { name: 'ACP chats 153' })).toHaveAttribute(
      'aria-expanded',
      'true'
    );
    expect(screen.queryByText('Chat 10')).toBeNull();
    expect(screen.getByText('Chat 11')).toBeVisible();
    expect(screen.getByText('Chat 0')).toBeVisible();
  });

  it('opens a collapsed project for the active chat rename shortcut and preserves privacy', async () => {
    renderRecentChats({
      activeSessionId: 'session-10',
      acpSessions: [{ ...acpSessions[0], privacy_tier: 'private', name: 'app:review' }],
    });
    fireEvent.keyDown(window, { code: 'KeyR', altKey: true, metaKey: true, ctrlKey: true });
    const editor = await screen.findByRole('textbox');
    expect(editor).toHaveValue('app:review');
    fireEvent.keyDown(editor, { key: 'Escape' });
    expect(screen.getByText('app:review')).toBeVisible();
    expect(screen.getByTestId('recent-chat-glyph-session-10')).toHaveAttribute(
      'data-privacy',
      'private'
    );
  });

  it('keeps focus on the first new row when the last ACP page removes Show more', () => {
    const page = (count: number) => (
      <SidebarProvider>
        <RecentChats
          sessions={[makeSession(1)]}
          acpSessions={acpSessions.slice(0, count)}
          acpTotal={2}
          acpHasMore={count < 2}
          onLoadMoreAcp={vi.fn()}
          runningSessionIds={new Set()}
          hasMore={false}
          isLoadingMore={false}
          onLoadMore={vi.fn()}
          onOpen={vi.fn()}
          onViewAll={vi.fn()}
          view={DEFAULT_SIDEBAR_CHAT_VIEW}
          onViewChange={vi.fn()}
        />
      </SidebarProvider>
    );
    const { rerender } = render(page(1));
    fireEvent.click(screen.getByRole('button', { name: 'ACP chats 2' }));
    const more = screen.getByRole('button', { name: 'Show more ACP chats' });
    act(() => more.focus());
    fireEvent.click(more);
    rerender(page(2));
    expect(screen.getByTestId('recent-chat-session-11')).toHaveFocus();
    expect(screen.queryByText('Show more ACP chats')).toBeNull();
  });

  it('includes ACP groups and rows in keyboard navigation and pages them independently', () => {
    const onOpen = vi.fn();
    const onLoadMore = vi.fn();
    const onLoadMoreAcp = vi.fn();
    renderRecentChats({
      sessions: [],
      acpSessions,
      acpTotal: 10,
      acpHasMore: true,
      onLoadMoreAcp,
      onLoadMore,
      onOpen,
    });
    expect(screen.queryByText(sidebarCopy.chats.empty)).toBeNull();
    const section = screen.getByRole('button', { name: 'ACP chats 10' });
    fireEvent.click(section);
    fireEvent.keyDown(section, { key: 'ArrowDown' });
    const project = screen.getByRole('button', { name: /SPOKE Explorer · SPOKEtest/ });
    expect(project).toHaveFocus();
    expect(project).toHaveAccessibleName(/1 loaded$/);
    expect(within(project).queryByText('1')).toBeNull();
    fireEvent.keyDown(project, { key: 'ArrowDown' });
    const row = screen.getByTestId('recent-chat-session-10');
    expect(row).toHaveFocus();
    fireEvent.click(row);
    expect(onOpen).toHaveBeenCalledWith('session-10', 'Chat 10', false);
    fireEvent.click(screen.getByRole('button', { name: 'Show more ACP chats' }));
    expect(onLoadMoreAcp).toHaveBeenCalledOnce();
    expect(onLoadMore).not.toHaveBeenCalled();
  });
});
