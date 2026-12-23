import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { ChevronRight, History, Home, NewChat, Settings } from '../icons/app-icons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { announceSameRouteReset } from '../../hooks/useSameRouteReset';
import { keyAria, keyHint } from '../../shortcuts/hint';
import { pageCommandOf } from '../../shortcuts/pages';
import {
  Sidebar,
  useSidebar,
  SIDEBAR_OVERLAY_BODY_CLASS,
  SidebarContent,
  SidebarFooter,
  SidebarMenu,
  SidebarMenuItem,
  SidebarMenuButton,
  SidebarGroup,
  SidebarGroupContent,
} from '../ui/sidebar';
import { ShellRail, type RailItem } from './ShellRail';
import { useCrewColumn } from '../crew/CrewColumnSlot';
import SidebarViewMenu from './SidebarViewMenu';
import { ViewOptions, View, navigateToRoute } from '../../utils/navigationUtils';
import { useChatContext } from '../../contexts/ChatContext';
import { DEFAULT_CHAT_TITLE } from '../../contexts/ChatContext';
import EnvironmentBadge from './EnvironmentBadge';
import { useRunningChats } from '../../hooks/chatStreamStore';
import { preloadSessionList } from '../../utils/sessionListCache';
import { preloadHomeActivity } from '../../utils/homeInsightsCache';
import SidebarUpdateButton from './SidebarUpdateButton';
import DaemonRestartNotice from './DaemonRestartNotice';
import { Badge } from '../ui/badge';
import { attentionBadgeText } from '../crew/attention/crewAttention';
import { useCrewAttention } from '../crew/attention/useCrewAttention';
import { useCrewOnlineSignal } from '../crew/state/crewTryNow';
import { crewSelectRouteState } from '../crew/state/useCrewConnections';
import RecentChats from './RecentChats';
import useSidebarSessions, { sessionsInTurn, useAcpSidebarSessions } from './useSidebarSessions';
import { sidebarCopy } from './copy';
import { isDefaultSidebarChatView } from './sidebarChatView';
import { useSidebarChatView } from './useSidebarChatView';
import { isBrowserSurface } from '../../utils/surface';
import { hasUsableModel, useDictationStatus } from '../dictation/dictationStore';
import { DICTIONARY_LABELS } from '../dictionary/copy';
import { useDictionaryWaitingCount } from '../dictionary/useDictionary';
import { StatusDot } from '../ui/status-dot';
import { homeFolder } from '../../utils/folderPath';
import './sidebar.css';

function preloadHome(): void {
  preloadHomeActivity();
  preloadSessionList();
}

interface SidebarProps {
  onSelectSession: (sessionId: string) => void;
  refreshTrigger?: number;
  children?: React.ReactNode;
  setView?: (view: View, viewOptions?: ViewOptions) => void;
  currentPath?: string;
}

interface NavigationItem {
  type: 'item';
  path: string;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
}

const settingsItem: NavigationItem = {
  type: 'item',
  path: '/settings',
  label: 'Settings',
  icon: Settings,
};

const primaryItems: NavigationItem[] = [
  {
    type: 'item',
    path: '/',
    label: 'Home',
    icon: Home,
  },
  {
    type: 'item',
    path: '/pair',
    label: 'New chat',
    icon: NewChat,
  },
  {
    type: 'item',
    path: '/crew',
    label: 'Crew',
    icon: ENTITY_ICONS.crew,
  },
  {
    type: 'item',
    path: '/sessions',
    label: 'History',
    icon: History,
  },
];

const DICTIONARY_PATH = '/dictionary';

/**
 * The eight component destinations. Dictionary can be hidden by managed policy.
 * **Models** is last (models page design, decision 2): the page where every model
 * Biorouter uses is set up and checked, drawn with the one model glyph every model
 * chip uses (`ENTITY_ICONS.model`).
 *
 * `/applications` is labelled "Applications", the noun for what Application
 * Drafter builds (owner ruling, 2026-11-19). It read "Built apps" for a while,
 * to keep it apart from a second row, "Apps" (`/apps`), which listed the UI
 * resources installed MCP extensions advertised. That feature was removed in
 * September 2026, so the plain noun has nothing left to be confused with.
 */
const componentItems: NavigationItem[] = [
  {
    type: 'item',
    path: '/workflows',
    label: 'Workflows',
    icon: ENTITY_ICONS.workflow,
  },
  {
    type: 'item',
    path: '/schedules',
    label: 'Scheduler',
    icon: ENTITY_ICONS.schedule,
  },
  {
    type: 'item',
    path: '/extensions',
    label: 'Extensions',
    icon: ENTITY_ICONS.extension,
  },
  {
    type: 'item' as const,
    path: '/skills',
    label: 'Skills',
    icon: ENTITY_ICONS.skill,
  },
  {
    type: 'item' as const,
    path: '/knowledge',
    label: 'Knowledge',
    icon: ENTITY_ICONS.knowledge,
  },
  {
    type: 'item' as const,
    path: DICTIONARY_PATH,
    label: 'Dictionary',
    icon: ENTITY_ICONS.dictionary,
  },
  {
    type: 'item' as const,
    path: '/applications',
    label: 'Applications',
    icon: ENTITY_ICONS.application,
  },
  {
    type: 'item' as const,
    path: '/models',
    label: 'Models',
    icon: ENTITY_ICONS.model,
  },
];

const COMPONENTS_EXPANDED_STORAGE_KEY = 'biorouter:sidebar-components-expanded';

/**
 * Set once, the first time this profile sees a verified speech model, when the
 * disclosure opens itself so **Dictionary** can be found (DD-67). A later
 * collapse sticks, because the reveal never runs again.
 */
const DICTIONARY_REVEALED_STORAGE_KEY = 'biorouter:dictionary-revealed';

function readDictionaryRevealed(): boolean {
  try {
    return window.localStorage.getItem(DICTIONARY_REVEALED_STORAGE_KEY) === 'true';
  } catch {
    // Blocked storage: never reveal, rather than reveal on every launch.
    return true;
  }
}

function readStoredComponentsExpanded(): boolean {
  try {
    return window.localStorage.getItem(COMPONENTS_EXPANDED_STORAGE_KEY) === 'true';
  } catch {
    return false;
  }
}

const AppSidebar: React.FC<SidebarProps> = ({ currentPath }) => {
  const navigate = useNavigate();
  const { showRail, open, setOpen } = useSidebar();
  const crewColumn = useCrewColumn();
  const showCrew = currentPath === '/crew' && !isBrowserSurface();
  const [searchParams] = useSearchParams();
  const chatContext = useChatContext();
  const runningChats = useRunningChats();
  const [chatView, setChatView] = useSidebarChatView();
  // Any view but the default sorts or groups the whole list, so it reads every
  // page first (spec 3.4 "Paging"); the default keeps lazy 10-row paging.
  const currentSessionId = currentPath === '/pair' ? searchParams.get('resumeSessionId') : null;
  // A chat whose turn starts moves to the top under "Last activity" then, not
  // when the turn finishes (see `turnSessionIds`).
  const turnSessionIds = useMemo(() => sessionsInTurn(runningChats), [runningChats]);
  const { sessions, hasMore, isLoading, isLoadingAll, loadMore } = useSidebarSessions({
    loadAll: !isDefaultSidebarChatView(chatView),
    openSessionId: currentSessionId,
    turnSessionIds,
  });
  const acp = useAcpSidebarSessions({ openSessionId: currentSessionId, turnSessionIds });
  const runningSessionIds = useMemo(
    () =>
      new Set(runningChats.filter((entry) => !entry.completedAt).map((entry) => entry.sessionId)),
    [runningChats]
  );
  // The one rule for writing a folder (utils/folderPath.ts): `~` only while the daemon is this
  // machine's, so a folder group, its path and a chat's hover card read as the composer footer,
  // History and the terminal dock write the same folder. It changes labels, never group keys.
  const homeDir = homeFolder();

  // Dictionary (DD-67). The status store is only read here, never loaded: it loads on the
  // first sign of dictation (a composer's focus, a microphone), so the sidebar sends nothing
  // when it mounts. Until it has loaded the row shows; managed `dictionary: false` hides it.
  const { status: dictationStatus } = useDictationStatus();
  const dictionaryAllowed = dictationStatus?.policy.dictionary.allowed !== false;
  const showDictionary = dictionaryAllowed;
  // The count reads `GET /dictionary/entries?status=suggested` only once the store says the
  // dictionary is allowed, on focus and every 60 s while the window is visible.
  const dictionaryWaiting = useDictionaryWaitingCount(
    showDictionary && dictationStatus?.policy.dictionary.allowed === true
  );
  const modelReady = !!dictationStatus && hasUsableModel(dictationStatus);
  const visibleComponentItems = useMemo(
    () => componentItems.filter((entry) => entry.path !== DICTIONARY_PATH || showDictionary),
    [showDictionary]
  );

  useEffect(() => {
    const currentItem = [...primaryItems, ...componentItems, settingsItem].find(
      (item) => item.path === currentPath
    );

    const titleBits = ['Biorouter'];

    if (
      currentPath === '/pair' &&
      chatContext?.chat?.name &&
      chatContext.chat.name !== DEFAULT_CHAT_TITLE
    ) {
      titleBits.push(chatContext.chat.name);
    } else if (currentPath === '/sessions') {
      titleBits.push(sidebarCopy.documentTitle.history);
    } else if (currentPath !== '/' && currentItem) {
      titleBits.push(currentItem.label);
    }

    // A middle dot, not a spaced hyphen used as punctuation (F-26).
    document.title = titleBits.join(sidebarCopy.documentTitle.separator);
  }, [currentPath, chatContext?.chat?.name]);

  const handleNavigation = (path: string) => {
    // A rail action lives outside the column's own choice handler.
    if (showRail && open && document.body.classList.contains(SIDEBAR_OVERLAY_BODY_CLASS)) {
      setOpen(false);
    }
    if (path === '/pair') {
      chatContext?.resetChat();
      navigateToRoute(navigate, '/pair', { newChat: true });
      return;
    }

    // Re-selecting the destination you are already on used to do NOTHING.
    // React Router reconciles a same-path navigation rather than remounting
    // the route element, so a page holding sub-state — a schedule's run detail,
    // and the session history nested inside that — stayed exactly where it was
    // and only the in-page Back escaped. The row is lit the whole time, which
    // is this rail telling the user "you are here"; pressing it should get them
    // here, not leave them three levels down with no visible way out.
    if (path === currentPath) {
      announceSameRouteReset(path);
      return;
    }

    navigateToRoute(navigate, path);
  };

  // Crew's workspaces may be reachable again once the network is back, whatever page shows.
  useCrewOnlineSignal();

  // Crew's unread messages across every connected workspace, and a notification when one
  // arrives while this window is not showing Crew in front (M2). A clicked notification opens
  // Crew on that workspace and channel (WI-16), with the request a chat's "Open in Crew" makes:
  // it selects them, whichever Crew showed, and connects nothing. Crew already open is told too.
  const crewUnread = useCrewAttention({
    onCrewRoute: currentPath === '/crew',
    onOpenChannel: (connectionId, channelId) => {
      const state = crewSelectRouteState({ connectionId, channelId });
      if (state) navigateToRoute(navigate, '/crew', state);
      else if (currentPath !== '/crew') handleNavigation('/crew');
    },
  });

  // A click opens the chat as its own tab; if it is already open anywhere the
  // reducer dedupes and just activates it. This is a cross-route entry, so it
  // keeps today's PUSH navigation — only in-strip tab clicks use replace, which
  // is what keeps Back returning you to wherever you came from INTO /pair.
  // `title` rides along in route state so the tab opens already named. It is
  // only ever a HINT: the URL alone still opens the chat (a deep link, a
  // reload, an external nav carry no state), and BaseChat's load still renames
  // the tab authoritatively. The summary carries `userSetName`, so a literal
  // user-chosen legacy placeholder is never mistaken for an automatic title.
  const handleOpenChat = (sessionId: string, title?: string, userSetName?: boolean) => {
    // NB: the 3rd arg of navigateToRoute IS the route state itself,
    // not an options bag — `{ state: … }` here would nest it one level deep and
    // silently do nothing.
    navigateToRoute(
      navigate,
      `/pair?resumeSessionId=${sessionId}`,
      title ? { title, userSetName } : undefined
    );
  };

  const crewCount = showCrew ? (crewColumn?.badge ?? crewUnread) : crewUnread;
  const destination = (entry: NavigationItem): RailItem => {
    const unread =
      entry.path === '/crew' ? crewCount : entry.path === DICTIONARY_PATH ? dictionaryWaiting : 0;
    const isAction = entry.path === '/pair';
    return {
      ...entry,
      active: !isAction && entry.path === currentPath,
      unread,
      accessibleLabel:
        unread === 0
          ? entry.label
          : entry.path === DICTIONARY_PATH
            ? `${entry.label}, ${DICTIONARY_LABELS.waiting(unread)}`
            : `${entry.label}, ${unread} unread`,
      testId: `sidebar-${entry.label.toLowerCase().replace(/\s+/g, '-')}-button`,
      command: isAction
        ? 'chat.new'
        : entry.path === settingsItem.path
          ? 'settings.open'
          : pageCommandOf(entry.path),
      onSelect: () => handleNavigation(entry.path),
      onPreload: entry.path === '/' ? preloadHome : undefined,
    };
  };
  const primary = primaryItems.map(destination);
  const components = visibleComponentItems.map(destination);
  const settings = destination(settingsItem);

  const renderMenuItem = (entry: RailItem) => {
    const Icon = entry.icon;
    const newChat = entry.path === '/pair';
    const hint = newChat && keyHint('chat.new');
    return (
      <SidebarMenuItem key={entry.path}>
        <SidebarMenuButton
          data-testid={newChat && showRail ? 'sidebar-new-chat-row' : entry.testId}
          onClick={(event) => {
            entry.onSelect();
            if (newChat && event.detail > 0) event.currentTarget.blur();
          }}
          aria-label={entry.accessibleLabel}
          aria-current={entry.active ? 'page' : undefined}
          aria-keyshortcuts={entry.command && keyAria(entry.command)}
          onFocus={entry.onPreload}
          onPointerEnter={entry.onPreload}
          isActive={entry.active}
          className="br-nav-row no-drag"
        >
          <Icon className="br-nav-row-icon" />
          <span className="br-nav-row-label">{entry.label}</span>
          {hint && (
            <span className="br-nav-row-hint" aria-hidden="true">
              {hint}
            </span>
          )}
          {entry.unread > 0 && (
            <Badge tone="neutral" className="br-nav-row-badge tabular-nums" aria-hidden="true">
              {attentionBadgeText(entry.unread)}
            </Badge>
          )}
        </SidebarMenuButton>
      </SidebarMenuItem>
    );
  };

  const [isComponentsExpanded, setIsComponentsExpanded] = useState(readStoredComponentsExpanded);
  const toggleComponents = useCallback(() => {
    setIsComponentsExpanded((wasExpanded) => {
      const nextExpanded = !wasExpanded;
      try {
        window.localStorage.setItem(COMPONENTS_EXPANDED_STORAGE_KEY, String(nextExpanded));
      } catch {
        // Persisting is best-effort; the disclosure still opens.
      }
      return nextExpanded;
    });
  }, []);

  // A lit row inside a collapsed section is an invisible one. When the user IS
  // on one of these destinations the group opens regardless of the stored
  // preference — and does NOT overwrite it, so navigating away collapses back to
  // whatever they chose.
  const isOnComponentRoute = visibleComponentItems.some((entry) => entry.path === currentPath);
  const showComponentChildren = isComponentsExpanded || isOnComponentRoute;

  // The reveal (DD-67): the first time this profile sees a verified speech model, the
  // disclosure opens once and remembers it, so the person finds Dictionary right after the
  // install that makes it useful. The marker is written in the same step, so a later collapse
  // sticks.
  useEffect(() => {
    if (!modelReady || !showDictionary || readDictionaryRevealed()) return;
    try {
      window.localStorage.setItem(DICTIONARY_REVEALED_STORAGE_KEY, 'true');
      window.localStorage.setItem(COMPONENTS_EXPANDED_STORAGE_KEY, 'true');
    } catch {
      // Best effort: the disclosure still opens for this window.
    }
    setIsComponentsExpanded(true);
  }, [modelReady, showDictionary]);
  // Suggestions waiting behind a collapsed group show as a dot on the disclosure.
  const componentsDot = !showComponentChildren && dictionaryWaiting > 0;

  return (
    <>
      {showRail ? (
        <ShellRail primary={primary} components={components} settings={settings} />
      ) : (
        <span role="img" aria-label="Biorouter" className="sr-only" />
      )}
      <Sidebar id="conversations-column" variant="inset" collapsible="offcanvas">
        <SidebarContent className="gap-0 overflow-hidden">
          {(!showRail || !showCrew) && (
            <div className="br-sidebar-brand" data-testid="sidebar-titlebar-band">
              {!showCrew && <SidebarViewMenu view={chatView} onViewChange={setChatView} />}
            </div>
          )}
          {(!showRail || !showCrew) && (
            <SidebarGroup className="br-nav-group">
              <SidebarGroupContent>
                <SidebarMenu className="br-nav-list">
                  {primary
                    .filter((entry) => !showRail || entry.path === '/pair')
                    .map(renderMenuItem)}
                  {!showRail && (
                    <>
                      <SidebarMenuItem>
                        <SidebarMenuButton
                          data-testid="sidebar-components-disclosure"
                          aria-expanded={showComponentChildren}
                          aria-controls="sidebar-components-group"
                          aria-label={
                            componentsDot
                              ? `${sidebarCopy.components}, ${DICTIONARY_LABELS.waiting(dictionaryWaiting)}`
                              : undefined
                          }
                          onClick={toggleComponents}
                          className="br-nav-row no-drag"
                        >
                          <ChevronRight aria-hidden="true" className="br-nav-chevron" />
                          <span className="br-nav-row-label">{sidebarCopy.components}</span>
                          {componentsDot ? (
                            <StatusDot tone="warning" className="mr-1 shrink-0" />
                          ) : null}
                        </SidebarMenuButton>
                      </SidebarMenuItem>

                      {showComponentChildren && (
                        <SidebarMenuItem>
                          <ul
                            id="sidebar-components-group"
                            data-testid="sidebar-components-group"
                            className="br-nav-list"
                          >
                            {components.map(renderMenuItem)}
                          </ul>
                        </SidebarMenuItem>
                      )}
                    </>
                  )}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          )}
          {showCrew ? (
            <div ref={crewColumn?.setHost} className="br-crew-column-host" />
          ) : (
            <RecentChats
              sessions={sessions}
              acpSessions={acp.sessions}
              acpTotal={acp.total}
              acpHasMore={acp.hasMore}
              acpIsLoading={acp.isLoading}
              onLoadMoreAcp={acp.loadMore}
              activeSessionId={currentSessionId}
              runningSessionIds={runningSessionIds}
              hasMore={hasMore}
              isLoadingMore={isLoading}
              isLoadingAll={isLoadingAll}
              onLoadMore={loadMore}
              onOpen={handleOpenChat}
              view={chatView}
              homeDir={homeDir}
            />
          )}
        </SidebarContent>
        <SidebarFooter data-testid="sidebar-footer" className="br-sidebar-footer">
          <DaemonRestartNotice detached={!open} />
          <SidebarMenu className="br-nav-list">
            <SidebarUpdateButton />
            {!showRail && renderMenuItem(settings)}
          </SidebarMenu>
          {!showRail && <EnvironmentBadge />}
        </SidebarFooter>
      </Sidebar>
    </>
  );
};

export default AppSidebar;
