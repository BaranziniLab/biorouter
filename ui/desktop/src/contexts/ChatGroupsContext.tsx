import { retainTabGreetings } from '../components/common/Greeting';
import {
  createContext,
  useContext,
  useReducer,
  useMemo,
  useEffect,
  useRef,
  useState,
  useCallback,
} from 'react';
import { useLocation } from 'react-router-dom';
import {
  chatGroupsReducer,
  ChatGroupsAction,
  activeSessionIdOf,
  activeGroupOf,
  activeTabOf,
  findTabBySession,
} from '../components/chatGroups/chatGroupsReducer';
import {
  loadChatGroupsOrInitial,
  saveChatGroups,
  getWindowId,
} from '../components/chatGroups/chatGroupsStorage';
import {
  useChatGroupsUrlSync,
  UrlOpenRequest,
} from '../components/chatGroups/useChatGroupsUrlSync';
import { registerCloseActiveTab } from '../components/chatGroups/closeActiveTabRegistry';
import {
  registerNewTab,
  registerTabRequests,
  consumePendingNewTab,
  consumePendingTab,
  hasPendingNewChat,
  peekPendingTab,
  acknowledgeNewTabCommit,
  type TabRequest,
} from '../components/chatGroups/newTabRegistry';
import {
  forgetClosedTab,
  rememberClosedTabs,
  reopenPayload,
  tabsClosedBy,
} from '../components/chatGroups/closedTabs';
import { nextTabIndex, numberedTabIndex } from '../utils/tabCycle';
import {
  ChatGroupsState,
  ChatGroup,
  ChatTab,
  leafGroupIds,
} from '../components/chatGroups/chatGroupsTypes';
import { useRunningChats, defaultChatStreamRegistry } from '../hooks/chatStreamStore';
import { subscribeSessionNameChanges } from '../utils/sessionNameSync';
import { isSessionOnScreen } from '../components/chatGroups/browserCommands';
import {
  registerChatsOnScreen,
  registerWorkspaceCommands,
  drainPendingWorkspaceCommands,
  type WorkspaceCommand,
  type WorkspaceCommandResult,
} from '../components/chatGroups/workspaceCommandRegistry';
import {
  planWorkspaceCommand,
  type TabAnnotation,
} from '../components/chatGroups/workspaceCommandPlanner';
import { buildEchoFrame, sendWorkspaceEcho, sendWorkspaceLeft } from '../hooks/useWorkspaceChannel';
import {
  composerDraftKeyForTab,
  holdsUnsentMessage,
  retainTabComposerDrafts,
  retainExistingChatComposerDrafts,
  unsentComposerTabs,
} from '../utils/composerDrafts';
import { retainComposerQueues } from '../utils/composerQueues';
import { subscribeSessionRemoved } from '../utils/sessionListCache';
import { panelStore } from '../components/artifacts/panel/panelStore';
import { toastError, toastInfo, toastWarning } from '../toasts';

/**
 * BR-71 §5: a workspace `notify` carries a level, and it has to survive the trip
 * to the screen. The daemon stamps one on every frame (`workspace_extension.rs`
 * sends "info" for the cross-session actions autonomous mode must not perform
 * silently), so collapsing them onto one channel is not cosmetic: a failure
 * rendered as a green success check is a lie the user acts on, and an
 * informational notice about ANOTHER agent's action, dressed as a confirmation,
 * reads as "your thing worked".
 *
 * `toastService` has only success/error/loading, which is why this reaches for
 * the module-level helpers instead — the same ones MCPUIResourceRenderer uses.
 * Nothing in the app configures `toastService`'s silent/shouldThrow flags, so no
 * policy is being bypassed.
 */
function notifyToast(level: string | undefined): (props: { title: string; msg: string }) => void {
  switch (level?.toLowerCase()) {
    case 'error':
    case 'fatal':
    case 'critical':
      return toastError;
    case 'warn':
    case 'warning':
      return toastWarning;
    default:
      // Including no level at all: a notice, never a confirmation.
      return toastInfo;
  }
}

/**
 * A deleted chat's side panel goes with it, here and in the saved copy, and so do the person's
 * site answers for it, which main keeps and would otherwise give a chat later issued the same id
 * (context.md 4.1). Main hears of a deletion only from here. Subscribed once per window when this
 * module loads, not in the provider: the provider mounts with /pair only, and a chat is often
 * deleted from the sidebar or History while Home or another page is in front.
 */
function forgetDeletedChat(sessionId: string): void {
  forgetClosedTab(sessionId);
  panelStore.forgetChat(sessionId);
  void window.electron?.embeddedBrowser?.forgetChat?.(sessionId)?.catch(() => undefined);
}
const stopForgettingDeletedChats = subscribeSessionRemoved(forgetDeletedChat);
// `import.meta.hot` is undefined in production builds and under vitest.
if (import.meta.hot) import.meta.hot.dispose(stopForgettingDeletedChats);

/**
 * BR-71: a daemon-opened tab is a session this renderer is not driving, so it
 * attaches the observer stream rather than owning a /reply stream.
 * `observeSession` lands on ChatStreamController in Task 27; the optional shape
 * is what lets this executor compile and run against either version.
 */
type ObservableStream = { observeSession?: () => void };

interface ChatGroupsContextValue {
  state: ChatGroupsState;
  dispatch: (action: ChatGroupsAction) => void;
  activeGroup: ChatGroup | undefined;
  activeTab: ChatTab | undefined;
  activeSessionId: string;
  runningSessionIds: readonly string[];
  /** sessionId → badge / parent link pushed by a workspace `annotate_tab`. */
  tabAnnotations: Record<string, TabAnnotation>;
}

// Route changes unmount this provider; only a new renderer ends these lifetimes.
const liveTabsByWindow = new Map<string, Set<string>>();

export function resetLiveChatTabsForTests() {
  liveTabsByWindow.clear();
}

/** The tabs this window kept, as the chat page opens with them. */
function loadTabs(windowId: string): ChatGroupsState {
  return loadChatGroupsOrInitial(windowId, {
    keepSessionlessTab: (tabId) =>
      liveTabsByWindow.get(windowId)?.has(tabId) === true ||
      holdsUnsentMessage(composerDraftKeyForTab(tabId)),
  });
}

/**
 * Whether the chat page has a tab in that place. Asked from another page, where no provider is
 * mounted: a number with no tab does nothing, and does not open the chat page either.
 */
export function chatPageHasTab(place: number | 'last'): boolean {
  const tabs = activeGroupOf(loadTabs(getWindowId()))?.tabs ?? [];
  return numberedTabIndex(tabs.length, place) !== null;
}

/**
 * What a tab request does to these tabs, or null when it means nothing here. Places and steps are
 * those of the pane in use, counted as its strip draws them.
 */
function tabRequestAction(state: ChatGroupsState, request: TabRequest): ChatGroupsAction | null {
  if (request.kind === 'reopen') {
    return { type: 'openTab', payload: reopenPayload(state, request.tab) };
  }
  const group = activeGroupOf(state);
  if (!group) return null;
  const { tabs } = group;
  const index =
    request.kind === 'select'
      ? numberedTabIndex(tabs.length, request.place)
      : nextTabIndex(
          tabs.length,
          tabs.findIndex((tab) => tab.tabId === group.activeTabId),
          request.offset
        );
  return index === null ? null : { type: 'activateTab', tabId: tabs[index].tabId };
}

const ChatGroupsContext = createContext<ChatGroupsContextValue | null>(null);

/** Returns null outside a provider (the ChatContext pattern) — never throws. */
export function useChatGroups(): ChatGroupsContextValue | null {
  return useContext(ChatGroupsContext);
}

export function ChatGroupsProvider({ children }: { children: React.ReactNode }) {
  const windowIdRef = useRef<string>('');
  if (!windowIdRef.current) windowIdRef.current = getWindowId();

  // The navigation this provider mounts on. Read for its first state only.
  const mountLocation = useLocation();
  const [state, apply] = useReducer(chatGroupsReducer, windowIdRef.current, (windowId) => {
    const loaded = loadTabs(windowId);
    // An ARRIVAL (sidebar New chat, or a Cmd+T remembered while another route
    // was showing) lands in the FIRST state, so every pane mounts already
    // knowing which one is focused and only that pane's composer takes the
    // caret. Resolved after mount, the arrival raced the panes' own mount
    // focus, which moves the focus to whichever pane focused last: measured in
    // the dev app, the draft in the left pane was resumed and the right pane's
    // chat was left with the caret and the focus.
    //
    // The two dispatches that cash these requests in still run
    // (`useNewChatTabRequests`, `consumePendingNewTab` below). Resuming is
    // idempotent — once resumed, the tab with no chat is the one on screen in
    // the focused pane, and resuming again returns it — so they change nothing,
    // and they still consume the Cmd+T. Pure reads only: StrictMode calls this
    // initializer twice. A tab asked for by its number, or reopened, is the same.
    const arriving =
      (mountLocation.state as { newChat?: unknown } | null)?.newChat === true ||
      hasPendingNewChat();
    const opened = arriving
      ? chatGroupsReducer(loaded, {
          type: 'openTab',
          payload: { sessionId: '', resumeUnsent: true },
        })
      : loaded;
    const request = peekPendingTab();
    const action = request && tabRequestAction(opened, request);
    return action ? chatGroupsReducer(opened, action) : opened;
  });
  const stateRef = useRef(state);
  stateRef.current = state;

  // The reducer is pure, so what an action closes is remembered here, for Reopen closed tab.
  const dispatch = useCallback((action: ChatGroupsAction) => {
    rememberClosedTabs(tabsClosedBy(stateRef.current, action));
    apply(action);
  }, []);

  const running = useRunningChats();
  // `completedAt` must be filtered out, exactly as AppSidebar:139 does: the
  // registry keeps finished entries in the snapshot for ~1.6s so the sidebar can
  // play its completion flourish. Without this filter a chat that just finished
  // would keep pulsing in the strip, and the strip would disagree with the
  // sidebar about which chats are live.
  const runningSessionIds = useMemo(
    () => running.filter((entry) => !entry.completedAt).map((entry) => entry.sessionId),
    [running]
  );

  // Persist. The transient route cargo is stripped inside saveChatGroups, not
  // here, so no caller can forget.
  useEffect(() => {
    liveTabsByWindow.set(
      windowIdRef.current,
      new Set(Object.values(state.groups).flatMap((group) => group.tabs.map((tab) => tab.tabId)))
    );
    saveChatGroups(state, windowIdRef.current);
  }, [state]);

  // Run after unmount cleanups: closing composers save before owner cleanup
  // removes their drafts and staged images.
  useEffect(() => {
    const tabs = leafGroupIds(state.layout).flatMap((id) => state.groups[id].tabs);
    retainTabComposerDrafts(tabs.filter((tab) => !tab.sessionId).map((tab) => tab.tabId));
    retainExistingChatComposerDrafts(
      tabs.flatMap((tab) => (tab.sessionId ? [{ tabId: tab.tabId, sessionId: tab.sessionId }] : []))
    );
    // A chat's side panel keeps its tabs while the chat is closed here; its pages end. A new
    // chat's tab that closed before its first message takes its panel with it (panel.md 5).
    panelStore.retainOpenChats(
      tabs.flatMap((tab) => (tab.sessionId ? [tab.sessionId] : [])),
      tabs.map((tab) => tab.tabId)
    );
  }, [state]);

  // A chat's queued messages live as long as the chat is open in a tab here.
  // Closing the tab drops them (and their temp images), so opening the chat
  // again later can never send a message queued behind a turn long finished.
  // Same timing as the drafts above: after the commit's unmount cleanups, so a
  // composer closing with its tab has already parked what it held.
  // See `utils/composerQueues.ts`.
  useEffect(() => {
    retainComposerQueues(
      leafGroupIds(state.layout).flatMap((id) =>
        state.groups[id].tabs.map((tab) => tab.sessionId).filter(Boolean)
      )
    );
  }, [state]);

  // A session rename anywhere mirrors into the strip.
  useEffect(
    () =>
      subscribeSessionNameChanges((change) => {
        dispatch({
          type: 'renameTab',
          sessionId: change.sessionId,
          title: change.name,
          userSetName: change.userSetName,
        });
      }),
    [dispatch]
  );

  const handleUrlOpen = useCallback(
    (request: UrlOpenRequest) => {
      dispatch({
        type: 'openTab',
        payload: {
          sessionId: request.sessionId,
          // Born with the right name when the opener knew it (a Recents click),
          // rather than showing the placeholder until BaseChat finishes loading.
          // Undefined for a deep link / fresh chat — the reducer falls back to
          // DEFAULT_TAB_TITLE and the late rename still corrects it.
          title: request.title,
          userSetName: request.userSetName,
          pendingInitialMessage: request.initialMessage,
          pendingInitialAttachments: request.initialAttachments,
          // Where a started chat may go: its own tab, and never a tab holding a
          // message the person has not sent. Sampled here, at the dispatch,
          // because the reducer is pure.
          originTabId: request.originTabId,
          unsentTabs: unsentComposerTabs(),
        },
      });
    },
    [dispatch]
  );

  // Cmd+W / Ctrl+W. The keystroke arrives as an IPC message from the File menu's
  // "Close Tab" item (`applicationMenu.ts`), NOT as a renderer keydown. That is deliberate
  // and it is the only safe arrangement: an Electron menu accelerator is consumed
  // by the menu before the web contents ever sees the key, so a renderer keydown
  // listener could not have won the race against the `role: 'close'` item that
  // used to hold Cmd+W. The window would have closed regardless of what we did
  // here, taking every other tab with it.
  //
  // Returning `true` claims the keystroke. Returning false (no tabs left to
  // close) lets `shortcuts/useAppCommands.ts` go on down the ladder in
  // `utils/closeActiveTabCommand.ts`, which ends in closing the window: what a
  // macOS user expects from Cmd+W on a tabless window.
  const activeTabId = activeGroupOf(state)?.activeTabId ?? null;
  const activeTabIdRef = useRef(activeTabId);
  activeTabIdRef.current = activeTabId;

  useEffect(
    () =>
      registerCloseActiveTab(() => {
        const tabId = activeTabIdRef.current;
        if (!tabId) return false;
        dispatch({ type: 'closeTab', tabId });
        return true;
      }),
    [dispatch]
  );

  // Cmd+T / Ctrl+T. Arrives as IPC from the File menu's "New Chat" item
  // (`applicationMenu.ts`), for the same reason Cmd+W does — the menu owns the
  // accelerator and the renderer never sees the keydown.
  //
  // A new tab is a tab with no session: sessionId '' is what BaseChat renders
  // as its centered empty composer. The reducer's dedupe is gated on a truthy
  // sessionId, so an empty tab never collapses onto an existing one — Cmd+T
  // twice gives two blank tabs, exactly as a browser does. `title` is left
  // undefined so DEFAULT_TAB_TITLE applies; a Cmd+T tab has no name yet and
  // inventing a placeholder here would put the naming rule in two places.
  const openNewTab = useCallback(() => {
    dispatch({ type: 'openTab', payload: { sessionId: '' } });
  }, [dispatch]);

  useEffect(() => registerNewTab(openNewTab), [openNewTab]);

  // A Cmd+T that arrived while we were on another route (Settings, the Hub) was
  // remembered rather than dropped; `shortcuts/useAppCommands.ts` navigated here
  // for us and this is where the request is cashed in. consumePendingNewTab is
  // consume-once, so StrictMode's double mount opens one tab, not two.
  //
  // It is an ARRIVAL, so a tab already holding an unsent new chat is focused
  // rather than joined by a blank one (`OpenTabPayload.resumeUnsent`).
  useEffect(() => {
    if (consumePendingNewTab()) {
      dispatch({ type: 'openTab', payload: { sessionId: '', resumeUnsent: true } });
    }
  }, [dispatch]);

  // A tab's number, the next and the previous tab, and Reopen closed tab. The page's one listener
  // and the File menu ask for them (`shortcuts/useAppCommands.ts`), here or from another page.
  useEffect(() => {
    const take = (request: TabRequest): boolean => {
      const action = tabRequestAction(stateRef.current, request);
      if (action) dispatch(action);
      return action !== null || request.kind !== 'step';
    };
    const asked = consumePendingTab();
    if (asked) take(asked);
    return registerTabRequests(take);
  }, [dispatch]);

  // A Cmd+T dispatched to THIS mounted provider stays observable in the
  // registry (hasPendingNewTab) until the tab it asked for has actually
  // COMMITTED — otherwise the empty-pair redirect's stale zero-tab effect
  // (issue #38) could bounce the window Home in the gap between the dispatch
  // and the commit, discarding the tab with the unmounting provider. Keyed on
  // `state` so it runs on every commit; child effects (the redirect) run
  // first, then this acknowledgement retires the request once tabs exist.
  useEffect(() => {
    acknowledgeNewTabCommit(
      leafGroupIds(state.layout).reduce((count, id) => count + state.groups[id].tabs.length, 0)
    );
  }, [state]);

  // BR-71 §4.3: the daemon's workspace commands, executed here.
  //
  // Every DECISION (split refusal at MAX_GROUPS, focus etiquette, which side
  // effect a frame becomes) lives in the pure planner, which is unit-tested
  // against real reducer state. This is only the executor: dispatch the plan's
  // actions and perform its declared effects.
  const [tabAnnotations, setTabAnnotations] = useState<Record<string, TabAnnotation>>({});

  // A closed tab's annotation is forgotten, and its observer stream detached.
  // The map is keyed by session id and written straight from daemon frames, so
  // with no prune it only ever grows, for the life of the window, on input this
  // renderer does not control.
  //
  // The prune is deliberately scoped to sessions that HAD a tab and no longer
  // do, rather than to "every session without a tab right now": nothing orders
  // the daemon's frames, so an annotation can legitimately arrive before the tab
  // it describes, and the broader rule would delete it on the very next commit.
  const tabbedSessionsRef = useRef<ReadonlySet<string>>(new Set<string>());
  useEffect(() => {
    const tabbed = new Set(
      leafGroupIds(state.layout).flatMap((id) => state.groups[id].tabs.map((tab) => tab.sessionId))
    );
    const closed = [...tabbedSessionsRef.current].filter((id) => !tabbed.has(id));
    tabbedSessionsRef.current = tabbed;
    if (closed.length === 0) return;
    // The other end of the `observeSession()` below (§4.3: "until the tab
    // detaches or the user takes the session over"). That loop reconnects until
    // something stops it, and `getController` retains its controller for the
    // life of the renderer, so with no detach every daemon-opened tab leaves an
    // SSE subscription reconnecting forever for a chat nobody can see.
    //
    // `peekController`, so teardown never CREATES a controller; and
    // `releaseOwnership` detaches observers and abandons an unconsumed
    // Stop-and-Send lease, but does not cancel a daemon turn already running.
    for (const id of closed) defaultChatStreamRegistry.peekController(id)?.releaseOwnership();
    setTabAnnotations((prev) => {
      // Same object back when there is nothing to drop, so this never costs a
      // render on the ordinary tab close.
      if (!closed.some((id) => id in prev)) return prev;
      const next = { ...prev };
      for (const id of closed) delete next[id];
      return next;
    });
  }, [state]);

  useEffect(() => {
    const runPlan = (
      cmd: WorkspaceCommand
    ): WorkspaceCommandResult | Promise<WorkspaceCommandResult> => {
      const plan = planWorkspaceCommand(cmd, stateRef.current);
      // The plan is the WHOLE answer — nothing here is deferred to a later tick.
      // A split used to be finished off in a `queueMicrotask` that re-read
      // `stateRef`, on the theory that a new session's tab id does not exist
      // until `openTab` commits. It does not work: a frame arrives from
      // `ws.onmessage` on a macrotask, React commits on the Scheduler's own
      // macrotask, and the microtask therefore drains BEFORE the commit — so the
      // ref was pre-open, the lookup missed, the move was dropped, and the daemon
      // was told the window had split when it had not. The planner runs the
      // reducer itself to learn the id, and the move rides in this same batch.
      for (const action of plan.actions) dispatch(action);
      if (plan.openWindowSessionId) {
        // create-chat-window IPC: the session id goes in the resume-session
        // position (4th parameter — see preload.ts createChatWindow).
        window.electron?.createChatWindow?.(
          undefined,
          undefined,
          undefined,
          plan.openWindowSessionId
        );
      }
      if (plan.notify) {
        notifyToast(plan.notify.level)({ title: 'Workspace', msg: plan.notify.message });
      }
      if (plan.annotate) {
        const { sessionId, annotation } = plan.annotate;
        setTabAnnotations((prev) => ({ ...prev, [sessionId]: annotation }));
      }
      // Daemon-opened tabs are, by definition, sessions this renderer is not
      // driving: attach the observer stream (§4.3; Task 27) so the tab renders
      // live without owning a /reply stream.
      //
      // Only when the frame really produced a tab, though. `getController` is
      // not a lookup — it CREATES a ChatStreamController and retains it in a map
      // keyed by session id for the life of the renderer. Calling it for a
      // session that has no tab (an annotate for a chat this window never
      // opened, or an open_tab the planner refused at MAX_GROUPS) both starts a
      // stream for a chat that is nowhere on screen and leaks the controller,
      // once per frame, on input the daemon fully controls.
      if (cmd.session_id && plan.result.ok) {
        const opened = cmd.cmd === 'open_tab';
        const annotated =
          cmd.cmd === 'annotate_tab' && !!findTabBySession(stateRef.current, cmd.session_id);
        // BR-71 §3c. A tab the USER opened has no observer — nothing in this
        // renderer attaches one, because the tab is normally driven by its own
        // `/reply` stream and an idle tab has nothing to listen to. That stops
        // being true the moment another conversation can write into this one:
        // `workspace_send_prompt` makes the session change while this window is
        // looking straight at it, and with no observer the transcript sits
        // stale until a reload.
        //
        // The daemon sends this frame after the row is durable, and the
        // observer's FIRST frame is a full `UpdateConversation` snapshot from
        // the store — so the injected message renders whether or not the bus
        // publish beat the attach. That is deliberate: an ordering guarantee
        // between a broadcast and a socket handshake is not one worth relying on.
        const observed =
          cmd.cmd === 'observe' && !!findTabBySession(stateRef.current, cmd.session_id);
        if (opened || annotated || observed) {
          const stream = defaultChatStreamRegistry.getController(
            cmd.session_id
          ) as unknown as ObservableStream;
          stream.observeSession?.();
        }
      }
      return plan.result;
    };
    const dispose = registerWorkspaceCommands(runPlan);
    // Drain frames that arrived before this provider mounted (Settings-page
    // case — same rationale as consumePendingNewTab).
    for (const queued of drainPendingWorkspaceCommands()) runPlan(queued);
    return dispose;
  }, [dispatch]);

  // What the model asks of the side panel is answered at the app root (`panelCommands.ts`), also
  // while this provider is unmounted. Only which chats are on screen is known here.
  useEffect(
    () => registerChatsOnScreen((sessionId) => isSessionOnScreen(stateRef.current, sessionId)),
    []
  );

  const activeSessionId = activeSessionIdOf(state);
  useChatGroupsUrlSync({ activeSessionId, onOpen: handleUrlOpen });

  /**
   * ⚠ **`focused_session` has to mean FOCUSED, or the daemon cannot tell two
   * windows apart** (issue #78).
   *
   * The daemon chooses which window receives an `open_tab` with
   * `bridge::focused_or_recent()`, whose first branch takes the first bridge
   * whose echo carries a non-null `focused_session`. This effect used to put
   * the window's ACTIVE TAB in that field, with no OS-focus input anywhere on
   * the path — so every window holding a chat reported "focused", permanently,
   * and the tie fell through to `HashMap::values()` order: arbitrary, but
   * stable for the life of the process. That is exactly the reported symptom,
   * a spawned subagent tab landing in one particular *other* window each time.
   *
   * Tracking real focus makes that branch mean what it says. It does not
   * replace threading the originating window id through the spawn path, which
   * is the robust fix and stays open on #78 — it removes the ambiguity that
   * made the guess wrong in the ordinary case.
   */
  const [windowFocused, setWindowFocused] = useState(() =>
    typeof document === 'undefined' ? true : document.hasFocus()
  );
  useEffect(() => {
    const onFocus = () => setWindowFocused(true);
    const onBlur = () => setWindowFocused(false);
    window.addEventListener('focus', onFocus);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('blur', onBlur);
    };
  }, []);

  // The other half of §4.3: this window's layout, reported to the daemon so the
  // workspace tools can see what the user is actually looking at.
  // Keyed on `state`, so it runs on every commit — the same placement as
  // acknowledgeNewTabCommit. `activeSessionId` is '' for an empty active group.
  useEffect(() => {
    sendWorkspaceEcho(
      buildEchoFrame(windowIdRef.current, windowFocused ? activeSessionId || null : null, state)
    );
  }, [state, activeSessionId, windowFocused]);
  // Another page comes to the front: the chats stay in this window, none is the one in focus.
  useEffect(() => sendWorkspaceLeft, []);

  const value = useMemo<ChatGroupsContextValue>(
    () => ({
      state,
      dispatch,
      activeGroup: activeGroupOf(state),
      activeTab: activeTabOf(state),
      activeSessionId,
      runningSessionIds,
      tabAnnotations,
    }),
    [state, dispatch, activeSessionId, runningSessionIds, tabAnnotations]
  );

  useEffect(() => {
    retainTabGreetings(
      Object.values(state.groups).flatMap((group) => group.tabs.map((tab) => tab.tabId))
    );
  }, [state.groups]);

  return <ChatGroupsContext.Provider value={value}>{children}</ChatGroupsContext.Provider>;
}
