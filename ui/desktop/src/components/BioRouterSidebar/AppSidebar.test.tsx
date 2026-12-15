import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionSummary } from '../../api';
import { ChatProvider } from '../../contexts/ChatContext';
import type { ChatType } from '../../types/chat';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';
import {
  SIDEBAR_OVERLAY_BODY_CLASS,
  SidebarInset,
  SidebarProvider,
  SidebarTrigger,
  useSidebar,
} from '../ui/sidebar';

const mocks = vi.hoisted(() => ({
  listSessions: vi.fn(),
  listSidebarSessions: vi.fn(),
  listDictionaryEntries: vi.fn(),
}));

vi.mock('../../api', () => ({
  listSessions: mocks.listSessions,
  listSidebarSessions: mocks.listSidebarSessions,
  listDictionaryEntries: mocks.listDictionaryEntries,
}));

vi.mock('../../hooks/chatStreamStore', () => ({
  useRunningChats: () => [],
}));

vi.mock('./SidebarUpdateButton', () => ({
  default: () => null,
}));

import AppSidebar from './AppSidebar';
import { SAME_ROUTE_RESET_EVENT } from '../../hooks/useSameRouteReset';
import type { DictationStatus } from '../dictation/dictationApi';
import { refreshDictationStatus, resetDictationStoreForTests } from '../dictation/dictationStore';
import { fakeStatusApi, speechStatus } from '../dictation/dictationTestKit';
import { resetDictionaryStoreForTests } from '../dictionary/useDictionary';

const session: SessionSummary = {
  id: 'session-1',
  name: 'Inspect latest cohort',
  created_at: '2026-07-14T12:00:00.000Z',
  updated_at: '2026-07-15T12:00:00.000Z',
  working_dir: '/workspace/cohort-study',
  message_count: 4,
  user_set_name: true,
};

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

beforeEach(() => {
  vi.stubGlobal('innerWidth', 800);
  mocks.listSessions.mockResolvedValue({ data: { sessions: [session] } });
  mocks.listSidebarSessions.mockResolvedValue({
    data: { sessions: [session], has_more: false, next_cursor: null },
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

function DrawerToggle() {
  return useSidebar().isMobile ? <SidebarTrigger /> : null;
}

function SidebarHarness() {
  const location = useLocation();
  const [chat, setChat] = useState<ChatType>({
    sessionId: 'previous-session',
    name: 'Existing chat',
    messages: [],
    workflow: null,
  });

  return (
    <ChatProvider chat={chat} setChat={setChat}>
      <SidebarProvider>
        <DrawerToggle />
        <AppSidebar currentPath={location.pathname} onSelectSession={vi.fn()} />
      </SidebarProvider>
      <output data-testid="location-state">{`${location.pathname}${location.search}`}</output>
      <output data-testid="chat-session">{chat.sessionId || 'empty'}</output>
      <output data-testid="route-state">{JSON.stringify(location.state)}</output>
    </ChatProvider>
  );
}

describe('AppSidebar chat navigation', () => {
  it('labels the standard navigation action New chat, creates an empty route, and keeps recent history one click away', async () => {
    render(
      <MemoryRouter initialEntries={['/pair?resumeSessionId=previous-session']}>
        <SidebarHarness />
      </MemoryRouter>
    );

    expect(screen.getByTestId('sidebar-history-button')).toHaveAccessibleName('History');
    const newSessionButton = screen.getByTestId('sidebar-new-chat-button');
    const homeButton = screen.getByTestId('sidebar-home-button');
    const settingsButton = screen.getByTestId('sidebar-settings-button');
    expect(screen.queryByTestId('sidebar-biorouter-wordmark')).toBeNull();
    expect(screen.getByRole('img', { name: 'Biorouter' })).toHaveClass('sr-only');
    const footer = document.querySelector('[data-sidebar="footer"]');
    const primaryMenu = homeButton.closest('[data-sidebar="menu"]');

    expect(newSessionButton).toHaveTextContent('New chat');
    expect(newSessionButton).toHaveClass('br-nav-row');
    const band = screen.getByTestId('sidebar-titlebar-band');
    expect(band).toHaveClass('br-sidebar-brand');
    expect(band).toContainElement(screen.getByTestId('sidebar-view-options'));
    expect(homeButton.closest('[data-sidebar="group"]')).toHaveClass('br-nav-group');
    expect(homeButton.querySelector('svg')).toHaveClass('br-nav-row-icon');

    // Astryx §4.1.3 REVERSED THIS PAIR. Home is first because it is where the
    // rail returns you; New chat is beneath it because it is the one thing
    // the rail does.
    expect(band.compareDocumentPosition(homeButton)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(homeButton.compareDocumentPosition(newSessionButton)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING
    );
    expect(homeButton).toHaveClass('br-nav-row');
    expect(primaryMenu).toHaveClass('br-nav-list');
    expect(primaryMenu).toContainElement(newSessionButton);
    // New chat's shortcut is a hint the row shows on hover or focus only.
    expect(newSessionButton.querySelector('.br-nav-row-hint')).toHaveAttribute(
      'aria-hidden',
      'true'
    );
    // The ten nav tooltips that could never show are gone (F-10).
    expect(newSessionButton.closest('[data-slot="tooltip-trigger"]')).toBeNull();
    expect(footer).toContainElement(settingsButton);
    expect(settingsButton).toHaveClass('br-nav-row');
    expect(screen.queryByTestId('sidebar-nav-divider')).toBeNull();
    expect(screen.queryByTestId('sidebar-footer-divider')).toBeNull();
    expect(footer).toHaveClass('br-sidebar-footer');
    // §4.1.2 — no "MENU" header. 32px labelling something self-evident.
    expect(screen.queryByText('Menu')).toBeNull();
    expect(screen.queryByTestId('sidebar-menu-label')).toBeNull();
    expect(screen.queryByText('Chats')).toBeNull();
    expect(screen.queryByText('Recents')).toBeNull();
    expect(screen.queryByTestId('view-all-chat-history')).toBeNull();
    expect(await screen.findByTestId('recent-chat-session-1')).toBeInTheDocument();

    fireEvent.click(newSessionButton);
    expect(screen.getByTestId('location-state')).toHaveTextContent('/pair');
    expect(screen.getByTestId('route-state')).toHaveTextContent('newChat');
    expect(screen.getByTestId('chat-session')).toHaveTextContent('empty');

    fireEvent.click(screen.getByTestId('recent-chat-session-1'));
    expect(screen.getByTestId('location-state')).toHaveTextContent(
      '/pair?resumeSessionId=session-1'
    );
    expect(screen.getByTestId('route-state')).toHaveTextContent('"userSetName":true');

    fireEvent.click(screen.getByTestId('sidebar-history-button'));
    expect(screen.getByTestId('location-state')).toHaveTextContent('/sessions');

    fireEvent.click(settingsButton);
    expect(screen.getByTestId('location-state')).toHaveTextContent('/settings');
  });
});

describe('AppSidebar — the Components disclosure', () => {
  const renderSidebar = (path = '/pair') =>
    render(
      <MemoryRouter initialEntries={[path]}>
        <SidebarHarness />
      </MemoryRouter>
    );

  beforeEach(() => {
    window.localStorage.clear();
  });

  it('collapses by default below the rail threshold', () => {
    renderSidebar();
    expect(screen.getByTestId('sidebar-home-button')).toBeInTheDocument();
    expect(screen.getByTestId('sidebar-new-chat-button')).toBeInTheDocument();
    expect(screen.getByTestId('sidebar-components-disclosure')).toBeInTheDocument();
    expect(screen.queryByTestId('sidebar-components-group')).toBeNull();
    expect(screen.queryByTestId('sidebar-workflows-button')).toBeNull();
    expect(screen.queryByTestId('sidebar-knowledge-button')).toBeNull();
  });

  it('opens on click, and its children are rows like any other, at the same edge', () => {
    renderSidebar();
    const disclosure = screen.getByTestId('sidebar-components-disclosure');
    expect(disclosure).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(disclosure);
    expect(disclosure).toHaveAttribute('aria-expanded', 'true');
    // The chevron is the group's mark and the only thing that moves (Crew's
    // team header): it turns 90° in CSS keyed on `aria-expanded`.
    expect(disclosure.querySelector('svg')).toHaveClass('br-nav-chevron');

    const workflows = screen.getByTestId('sidebar-workflows-button');
    expect(screen.getByTestId('sidebar-components-group')).toContainElement(workflows);
    expect(screen.getByTestId('sidebar-components-group')).toHaveClass('br-nav-list');
    // No indent (F-11): the children sit on the same icon and label columns as
    // every other row, at the same height and type.
    expect(workflows).toHaveClass('br-nav-row');
    expect(workflows).not.toHaveClass('pl-9');
    expect(workflows.className).toBe(screen.getByTestId('sidebar-home-button').className);
  });

  it('remembers being opened', () => {
    const first = renderSidebar();
    fireEvent.click(screen.getByTestId('sidebar-components-disclosure'));
    expect(screen.getByTestId('sidebar-workflows-button')).toBeInTheDocument();
    first.unmount();

    renderSidebar();
    expect(screen.getByTestId('sidebar-workflows-button')).toBeInTheDocument();
  });

  it('opens itself when the current route is one of its children — without overwriting the preference', () => {
    // A lit row inside a collapsed section is an invisible one, so being ON a
    // component route forces the group open. It must NOT persist that: leaving
    // the route has to collapse back to whatever the user chose.
    const onRoute = renderSidebar('/knowledge');
    expect(screen.getByTestId('sidebar-knowledge-button')).toBeInTheDocument();
    expect(window.localStorage.getItem('biorouter:sidebar-components-expanded')).toBeNull();
    onRoute.unmount();

    renderSidebar('/pair');
    expect(screen.queryByTestId('sidebar-knowledge-button')).toBeNull();
  });
});

describe('AppSidebar — actions do not stay lit (§4.1.3)', () => {
  it('never gives New chat the selected wash, even standing on /pair', () => {
    render(
      <MemoryRouter initialEntries={['/pair']}>
        <SidebarHarness />
      </MemoryRouter>
    );
    const newSession = screen.getByTestId('sidebar-new-chat-button');
    // A destination keeps the wash because you are still there. New chat
    // fires and the view moves on, so a lit row would claim a location that is
    // no longer true — which is how a two-row rail came to show two selections.
    expect(newSession).toHaveAttribute('data-active', 'false');
    expect(screen.getByTestId('sidebar-home-button')).toHaveAttribute('data-active', 'false');
  });

  it('still lights Home when Home is where you are', () => {
    render(
      <MemoryRouter initialEntries={['/']}>
        <SidebarHarness />
      </MemoryRouter>
    );
    expect(screen.getByTestId('sidebar-home-button')).toHaveAttribute('data-active', 'true');
  });

  it('drops focus after a POINTER click and keeps it after a keyboard activation', () => {
    render(
      <MemoryRouter initialEntries={['/pair']}>
        <SidebarHarness />
      </MemoryRouter>
    );
    const newSession = screen.getByTestId('sidebar-new-chat-button');

    newSession.focus();
    // `detail > 0` is the mouse/touch signature.
    fireEvent.click(newSession, { detail: 1 });
    expect(document.activeElement).not.toBe(newSession);

    newSession.focus();
    // Enter and Space report detail 0. Blurring here would strand a Tab user
    // mid-rail with no visible focus and nowhere obvious to resume from.
    fireEvent.click(newSession, { detail: 0 });
    expect(document.activeElement).toBe(newSession);
  });
});

/**
 * Defect 3.3. Clicking a sidebar item you are already on did nothing at all:
 * react-router reconciles a same-path navigation rather than remounting, so a
 * page holding sub-state (a schedule's run detail) stayed exactly where it was
 * and only the in-page Back escaped. The row is lit — the user reads that as
 * "this is the destination" and expects the destination, not the sub-view they
 * drilled into.
 */
describe('clicking the sidebar item you are already on', () => {
  // Scheduler lives behind the collapsed `Components` disclosure.
  beforeEach(() => {
    window.localStorage.setItem('biorouter:sidebar-components-expanded', 'true');
  });

  it('announces a reset for that route instead of being a dead click', () => {
    const seen: string[] = [];
    const listener = (event: Event) =>
      seen.push((event as CustomEvent<{ path: string }>).detail.path);
    window.addEventListener(SAME_ROUTE_RESET_EVENT, listener);

    try {
      render(
        <MemoryRouter initialEntries={['/schedules']}>
          <SidebarHarness />
        </MemoryRouter>
      );

      fireEvent.click(screen.getByTestId('sidebar-scheduler-button'));

      expect(seen).toEqual(['/schedules']);
    } finally {
      window.removeEventListener(SAME_ROUTE_RESET_EVENT, listener);
    }
  });

  // Navigating somewhere else is a navigation, not a reset — otherwise every
  // arrival would clear state the destination is entitled to keep.
  it('says nothing when the click is a real navigation', () => {
    const seen: string[] = [];
    const listener = () => seen.push('reset');
    window.addEventListener(SAME_ROUTE_RESET_EVENT, listener);

    try {
      render(
        <MemoryRouter initialEntries={['/']}>
          <SidebarHarness />
        </MemoryRouter>
      );

      fireEvent.click(screen.getByTestId('sidebar-scheduler-button'));

      expect(seen).toEqual([]);
      expect(screen.getByTestId('location-state')).toHaveTextContent('/schedules');
    } finally {
      window.removeEventListener(SAME_ROUTE_RESET_EVENT, listener);
    }
  });
});

/**
 * The real rail in the overlay a narrow window gets, driven by the keyboard the way Erin drove
 * it in live QA round 4. The toggle sits before the panel, as the titlebar's does.
 */
function OverlayHarness() {
  const location = useLocation();
  const [chat, setChat] = useState<ChatType>({
    sessionId: 'previous-session',
    name: 'Existing chat',
    messages: [],
    workflow: null,
  });

  return (
    <ChatProvider chat={chat} setChat={setChat}>
      <SidebarProvider defaultOpen={false}>
        <SidebarTrigger />
        <AppSidebar currentPath={location.pathname} onSelectSession={vi.fn()} />
        <SidebarInset>
          <main>
            <p>{`Page ${location.pathname}`}</p>
          </main>
        </SidebarInset>
      </SidebarProvider>
    </ChatProvider>
  );
}

describe('AppSidebar in the overlay, by keyboard', () => {
  beforeEach(() => {
    document.body.classList.add(SIDEBAR_OVERLAY_BODY_CLASS);
  });

  afterEach(() => {
    document.body.classList.remove(SIDEBAR_OVERLAY_BODY_CLASS);
  });

  const toggle = () => screen.getByRole('button', { name: 'Toggle sidebar' });
  const sidebarState = () =>
    document.querySelector('[data-slot="sidebar"]')?.getAttribute('data-state');

  const openOverlayFromToggle = async (user: ReturnType<typeof userEvent.setup>) => {
    toggle().focus();
    await user.keyboard('{Enter}');
    expect(sidebarState()).toBe('expanded');
    expect(toggle()).toHaveFocus();
  };

  // Q4-53: each row's tooltip ("Go back to the main chat screen") is for the collapsed icon rail.
  // In the overlay it was hidden but still opened on focus, and took the first Escape.
  it('closes with one Escape after tabbing onto Home, and hands focus to the toggle', async () => {
    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={['/crew']}>
        <OverlayHarness />
      </MemoryRouter>
    );
    await openOverlayFromToggle(user);

    await user.tab();
    expect(screen.getByTestId('sidebar-home-button')).toHaveFocus();
    expect(document.querySelectorAll('[data-slot="tooltip-content"]')).toHaveLength(0);

    await user.keyboard('{Escape}');
    expect(sidebarState()).toBe('collapsed');
    expect(toggle()).toHaveFocus();
  });

  // Q4-54: choosing Crew used to hand focus back to the toggle, so Erin arrived in Crew with
  // her place up in the titlebar. The page takes it now.
  it('hands focus to the page, not the toggle, when Crew is chosen', async () => {
    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={['/']}>
        <OverlayHarness />
      </MemoryRouter>
    );
    await openOverlayFromToggle(user);

    await user.tab();
    expect(screen.getByTestId('sidebar-view-options')).toHaveFocus();
    await user.tab();
    await user.tab();
    await user.tab();
    expect(screen.getByTestId('sidebar-crew-button')).toHaveFocus();

    await user.keyboard('{Enter}');
    expect(screen.getByText('Page /crew')).toBeInTheDocument();
    expect(sidebarState()).toBe('collapsed');
    expect(screen.getByRole('main')).toHaveFocus();
    expect(toggle()).not.toHaveFocus();
  });
});

/**
 * A hint names a key that works here. In a page `biorouter serve` gives a browser, Ctrl+T opens the
 * browser's own tab, so New chat has another key there and the row says that one.
 */
describe('New chat’s shortcut hint', () => {
  afterEach(() => {
    delete document.documentElement.dataset.biorouterSurface;
  });

  it('is the key a browser leaves to the page, never the browser’s own', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    render(
      <MemoryRouter initialEntries={['/']}>
        <SidebarHarness />
      </MemoryRouter>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Toggle sidebar' }));
    const newChat = screen.getByTestId('sidebar-new-chat-button');
    expect(newChat.querySelector('.br-nav-row-hint')).toHaveTextContent(/^Ctrl\+Shift\+O$/);
    expect(screen.queryByText('Ctrl+T')).toBeNull();
    expect(screen.queryByText('⌘T')).toBeNull();
    expect(screen.getByRole('dialog')).toHaveAttribute('id', 'conversations-column');
    const disclosure = screen.getByTestId('sidebar-components-disclosure');
    const before = disclosure.getAttribute('aria-expanded');
    fireEvent.click(disclosure);
    expect(disclosure.getAttribute('aria-expanded')).not.toBe(before);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(await screen.findByTestId('recent-chat-session-1')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('sidebar-history-button'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(screen.getByTestId('location-state')).toHaveTextContent('/sessions');
  });

  it('is drawn in the desktop app, where the menu accelerator opens a chat', async () => {
    render(
      <MemoryRouter initialEntries={['/']}>
        <SidebarHarness />
      </MemoryRouter>
    );

    const hint = screen.getByTestId('sidebar-new-chat-button').querySelector('.br-nav-row-hint');
    expect(hint).not.toBeNull();
    expect(hint).toHaveTextContent(window.electron?.platform === 'darwin' ? '⌘T' : 'Ctrl+T');
    expect(await screen.findByTestId('recent-chat-session-1')).toBeInTheDocument();
  });
});

describe('the pages’ keys', () => {
  it('are numbered in the order the rail draws the pages', () => {
    vi.stubGlobal('innerWidth', 1400);
    const { container } = render(
      <MemoryRouter initialEntries={['/']}>
        <SidebarHarness />
      </MemoryRouter>
    );
    const rail = container.querySelector('.shell-rail')!;
    const keys = [...rail.querySelectorAll<HTMLElement>('[data-shortcut]')].map(
      ({ dataset }) => [dataset.label, dataset.shortcut] as const
    );
    const numbered = keys.filter(([, key]) => /\d$/.test(key!));
    const mac = window.electron?.platform === 'darwin';
    expect(numbered).toEqual(
      ['Home', 'Crew', 'History', 'Workflows', 'Scheduler', 'Extensions', 'Skills'].map(
        (page, index) => [page, mac ? `⌥⌘${index + 1}` : `Alt+${index + 1}`]
      )
    );
  });
});

/**
 * DD-67: **Dictionary** sits in the Components group after Knowledge and before Applications. The
 * group is collapsed by default, so the first verified speech model opens it once; a later
 * collapse sticks. While suggestions wait the row shows their count and a collapsed group a dot.
 * The sidebar reads the dictation status store but never loads it, so it sends nothing on mount.
 */
describe('AppSidebar: Dictionary', () => {
  const renderSidebar = (path = '/pair') =>
    render(
      <MemoryRouter initialEntries={[path]}>
        <SidebarHarness />
      </MemoryRouter>
    );

  const componentLabels = () =>
    [...screen.getByTestId('sidebar-components-group').querySelectorAll('.br-nav-row-label')].map(
      (label) => label.textContent
    );

  async function loadStatus(status: DictationStatus) {
    resetDictationStoreForTests(fakeStatusApi(() => status).api);
    await act(async () => {
      await refreshDictationStatus();
    });
  }

  const noModel = () =>
    speechStatus({ active_model: null }, { installed: false, id: 'whisper-small.en-q8_0' });

  beforeEach(() => {
    window.localStorage.clear();
    resetDictionaryStoreForTests();
    resetDictationStoreForTests(fakeStatusApi(() => null).api);
    mocks.listDictionaryEntries.mockReset();
    mocks.listDictionaryEntries.mockResolvedValue({
      data: JSON.stringify({ entries: [], next_cursor: null }),
      response: new Response('{}', { status: 200 }),
    });
  });

  afterEach(() => {
    resetDictationStoreForTests();
    resetDictionaryStoreForTests();
    delete document.documentElement.dataset.biorouterSurface;
  });

  it('sits after Knowledge and before Applications, with its own glyph and test id', () => {
    window.localStorage.setItem('biorouter:sidebar-components-expanded', 'true');
    renderSidebar();
    expect(componentLabels()).toEqual([
      'Workflows',
      'Scheduler',
      'Extensions',
      'Skills',
      'Knowledge',
      'Dictionary',
      'Applications',
      'Models',
    ]);
    expect(screen.getByTestId('sidebar-dictionary-button')).toHaveClass('br-nav-row');
    // Reading the status store is not loading it: nothing went out when the sidebar mounted.
    expect(mocks.listDictionaryEntries).not.toHaveBeenCalled();
  });

  it('ends with Models, drawn with the model glyph, on the /models route', () => {
    window.localStorage.setItem('biorouter:sidebar-components-expanded', 'true');
    renderSidebar('/models');
    const labels = componentLabels();
    expect(labels[labels.length - 1]).toBe('Models');
    const models = screen.getByTestId('sidebar-models-button');
    expect(models).toHaveClass('br-nav-row');
    expect(models).toHaveAttribute('aria-current', 'page');
    // ENTITY_ICONS.model, the glyph every model chip uses.
    expect(models.querySelector('svg')).toHaveClass('lucide-brain');
  });

  it('opens the group on the Dictionary route, as on any component route', () => {
    renderSidebar('/dictionary');
    expect(screen.getByTestId('sidebar-dictionary-button')).toHaveAttribute('aria-current', 'page');
    expect(window.localStorage.getItem('biorouter:sidebar-components-expanded')).toBeNull();
  });

  it('appears on a serve browser and remains hidden under managed policy', async () => {
    window.localStorage.setItem('biorouter:sidebar-components-expanded', 'true');
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const browser = renderSidebar();
    fireEvent.click(screen.getByRole('button', { name: 'Toggle sidebar' }));
    expect(componentLabels()).toContain('Dictionary');
    browser.unmount();
    delete document.documentElement.dataset.biorouterSurface;

    const policy = speechStatus();
    policy.policy = {
      ...policy.policy,
      managed: true,
      dictionary: { allowed: false, reason: null },
    };
    await loadStatus(policy);
    renderSidebar();
    expect(componentLabels()).not.toContain('Dictionary');
    expect(mocks.listDictionaryEntries).not.toHaveBeenCalled();
  });

  it('opens the group once after the first verified model install; a later collapse sticks', async () => {
    await loadStatus(noModel());
    const first = renderSidebar();
    expect(screen.queryByTestId('sidebar-components-group')).toBeNull();

    // The install lands: the status store reads a usable model.
    await loadStatus(speechStatus());
    first.unmount();
    renderSidebar();
    await waitFor(() =>
      expect(screen.getByTestId('sidebar-dictionary-button')).toBeInTheDocument()
    );
    expect(window.localStorage.getItem('biorouter:dictionary-revealed')).toBe('true');
    expect(window.localStorage.getItem('biorouter:sidebar-components-expanded')).toBe('true');

    // The person collapses it, and it stays collapsed with the model still installed.
    fireEvent.click(screen.getByTestId('sidebar-components-disclosure'));
    expect(screen.queryByTestId('sidebar-components-group')).toBeNull();
    renderSidebar();
    expect(screen.queryAllByTestId('sidebar-components-group')).toHaveLength(0);
  });

  it('reveals while the sidebar is showing, the moment the install is verified', async () => {
    let current = noModel();
    resetDictationStoreForTests(fakeStatusApi(() => current).api);
    await act(async () => {
      await refreshDictationStatus();
    });
    renderSidebar();
    expect(screen.queryByTestId('sidebar-components-group')).toBeNull();
    current = speechStatus();
    await act(async () => {
      await refreshDictationStatus();
    });
    expect(await screen.findByTestId('sidebar-dictionary-button')).toBeInTheDocument();
  });

  it('shows the waiting count on the row and a dot on the collapsed group', async () => {
    mocks.listDictionaryEntries.mockResolvedValue({
      data: JSON.stringify({
        entries: [
          { id: 'a', status: 'suggested' },
          { id: 'b', status: 'suggested' },
        ],
        next_cursor: null,
      }),
      response: new Response('{}', { status: 200 }),
    });
    window.localStorage.setItem('biorouter:dictionary-revealed', 'true');
    await loadStatus(speechStatus());
    renderSidebar();
    const disclosure = screen.getByTestId('sidebar-components-disclosure');
    await waitFor(() =>
      expect(disclosure).toHaveAttribute('aria-label', 'Components, 2 suggestions waiting')
    );
    expect(disclosure.querySelector('[data-slot="status-dot"]')).not.toBeNull();
    expect(mocks.listDictionaryEntries.mock.calls[0][0].query).toEqual({ status: 'suggested' });

    fireEvent.click(disclosure);
    const row = screen.getByTestId('sidebar-dictionary-button');
    expect(row).toHaveAttribute('aria-label', 'Dictionary, 2 suggestions waiting');
    expect(within(row).getByText('2')).toBeInTheDocument();
    // Open, the group shows the count on the row itself, and the dot goes.
    expect(disclosure.querySelector('[data-slot="status-dot"]')).toBeNull();
  });
});
