import { useCallback, useEffect, useRef, useState } from 'react';
import { listSidebarSessions, type SessionSummary } from '../../api';
import type { RunningChatEntry } from '../../hooks/chatStreamStore';
import { ChatState } from '../../types/chatState';
import { userActionHeaders } from '../../utils/userAction';
import { laterActivity, subscribeSessionNameChanges } from '../../utils/sessionNameSync';
import { subscribeSessionListChanges, subscribeSessionRemoved } from '../../utils/sessionListCache';
import { SESSION_META_CHANGED_EVENT } from '../../utils/sessionMetaSubscription';
import {
  settleRowsReadDuringFetch,
  subscribeSessionRowChanges,
  type SessionRowFacts,
} from '../../utils/sessionRowSync';

export const SIDEBAR_SESSION_PAGE_SIZE = 10;
/** A non-default view's first page and its head refreshes. */
export const SIDEBAR_SESSION_FULL_PAGE_SIZE = 50;
/**
 * How many chats a non-default view reads at most. It is also the server's page
 * maximum (`MAX_SIDEBAR_SESSION_LIMIT` in `routes/session.rs`), so the rest of
 * the list arrives in ONE request (R-28).
 */
export const SIDEBAR_SESSION_LOAD_ALL_CAP = 2_000;

/**
 * How long after a chat is opened the list reads its head a second time. The
 * first read follows the open by 250 ms. Opening a chat used to raise its
 * `updated_at` when the resume bound its model, and that could land after the
 * first read. Since R-30 opening is not activity and the daemon stamps nothing
 * on an open, so the second read normally finds the same order. It stays
 * because it costs one head page and because a daemon from before R-30 (an
 * older `biorouter serve` host or dev binary) still stamps the open.
 */
const OPEN_REFRESH_FOLLOW_UP_MS = 2_000;

/**
 * How long after a turn starts in a chat this list has not read yet it reads
 * the head a second time. The first read follows the start by 250 ms, and the
 * daemon can store the person's message after it (a cold chat waits for its
 * extensions first), so the chat is not yet first in the daemon's order.
 */
const TURN_START_REFRESH_FOLLOW_UP_MS = 2_000;

const NO_TURNS: ReadonlySet<string> = new Set();

export interface SidebarSessionsOptions {
  /**
   * Read every chat, not just the pages scrolled into view. The server pages in
   * `updated_at` order only, so any view that sorts by name or creation, or
   * groups by folder, must hold the whole list before it arranges it: over the
   * first 10 rows it would be wrong in a way nobody could see. After the first
   * page, the rest is asked for in ONE request of up to
   * {@link SIDEBAR_SESSION_LOAD_ALL_CAP} rows (R-28). It was 40 requests of 50,
   * one after another: 3.0 s for 2,000 chats against an idle debug daemon, where
   * one request takes 0.2 s. A daemon from before that change still clamps the
   * page to 50, and the same loop then reads it page by page as before.
   *
   * ⚠ The pages are read into a buffer and shown ONCE, when the last has landed
   * (vision V1-H2). Published page by page, a name-sorted list reshuffled its top
   * rows with every arrival, under the pointer, for as long as the read took, and
   * each arrival re-rendered every row already held, which is most of why it took
   * a minute and a half for 2,000 chats.
   */
  loadAll?: boolean;
  /**
   * The chat the person is in. Opening or resuming a chat used to raise its
   * `updated_at` on the daemon without announcing a list change, so a list that
   * only re-read on a finished turn or a new chat put it under September while
   * History, fetched fresh, put it under Today (round 1, V1-M8). Since R-30
   * opening moves nothing, so a change of this finds the order the list already
   * had, and the list itself moves no row for it. It still re-reads the head,
   * which keeps the list right against a daemon from before R-30 and picks up a
   * turn, or a rename from the terminal, made elsewhere. A rename made in this
   * app moves its row at once and needs no open (the name channel's
   * `activityAt`). Leaving for a page that is not a chat reads nothing.
   */
  openSessionId?: string | null;
  /**
   * The chats with a turn in progress in this window ({@link sessionsInTurn}).
   * Running a turn is activity (R-30), so under "Last activity" a running chat
   * moves to the top, and it moves when the turn STARTS: the list raises the
   * row's `updated_at` to the moment it saw the turn begin, with no request,
   * as a saved rename does. The list used to re-read only when a turn
   * finished, so a running chat sat where it was, spinner and all, for the
   * whole turn (final check, 2026-10-12). The raise is kept over every page
   * read while the turn runs, because a head page the daemon answered before
   * it stored the person's message carries the old time; when the turn ends it
   * is dropped, and the read that follows a finished turn carries the daemon's
   * own time. A chat the list has not read yet is brought in by a head read.
   * The move still waits while the pointer is over the list (RecentChats'
   * hold, `applyHeldArrangement`).
   */
  turnSessionIds?: ReadonlySet<string>;
}

/**
 * The chats with a turn in progress, from the running registry's entries: not
 * finished, and not restarting the agent. A restart (a folder change) draws the
 * spinner but is not a turn. Whether a folder change stamps the chat is the
 * daemon's to decide (R-30: it does for an empty chat), so the list leaves
 * that row to the daemon's own order rather than raising it here.
 */
export function sessionsInTurn(entries: readonly RunningChatEntry[]): Set<string> {
  return new Set(
    entries
      .filter((entry) => !entry.completedAt && entry.chatState !== ChatState.RestartingAgent)
      .map((entry) => entry.sessionId)
  );
}

/**
 * Raise each running chat's `updated_at` to its turn's start (the later of the
 * two), so a page read before the daemon stored the turn's message does not
 * move the chat back down. Returns `rows` itself when nothing changes.
 */
export function applyTurnRaises(
  rows: SessionSummary[],
  raises: ReadonlyMap<string, string>
): SessionSummary[] {
  if (raises.size === 0) return rows;
  let changed = false;
  const next = rows.map((row) => {
    const raise = raises.get(row.id);
    if (!raise) return row;
    const updatedAt = laterActivity(row.updated_at, raise);
    if (updatedAt === row.updated_at) return row;
    changed = true;
    return { ...row, updated_at: updatedAt };
  });
  return changed ? next : rows;
}

/**
 * `session` with its classification patched in place (a declassification, or a
 * raise announced by a chat store). The daemon's reason the chat is public
 * (`public_because`, DR-33) belonged to the old classification, so it goes with
 * it; the next page read brings back whatever is true now.
 */
export function withPrivacyTier(
  session: SessionSummary,
  privacy_tier: SessionSummary['privacy_tier']
): SessionSummary {
  if (session.public_because == null) return { ...session, privacy_tier };
  const { public_because: _stale, ...rest } = session;
  return { ...rest, privacy_tier };
}

/** The head re-reads of every mounted list in this window ({@link refreshSidebarChats}). */
const refreshRequests = new Set<() => void>();

/**
 * Ask every sidebar chat list in this window to read its head again now.
 *
 * For a saved change that moves a chat or changes its hover note without
 * changing which chats exist or how they are classified, which none of the
 * list's other ears hear. Saving a chat's decision settings is the case it is
 * for: the save is activity (D-3), so the chat now sorts first, and it may
 * write or clear the record that makes the chat public by its decision model
 * (DR-33), which is what `public_because` reads. Call it after the save has
 * landed; a read that outran the write would find the old row.
 *
 * This window only. Another window reads its head when it comes to the front
 * (`focus`), so its row catches up then. The read is the ordinary debounced
 * head read, so a burst of calls costs one request.
 */
export function refreshSidebarChats(): void {
  for (const request of [...refreshRequests]) request();
}

export interface SidebarSessionsState {
  total: number;
  sessions: SessionSummary[];
  hasMore: boolean;
  isLoading: boolean;
  /**
   * True while a `loadAll` view's list is read for the FIRST time: until then it
   * holds only the pages the default view scrolled through, and any arrangement
   * of them but the default one is wrong (vision V1-R3-3). A list read to its end
   * (or to the cap) once stays whole: a later re-read of the tail, which a head
   * refresh asks for when the daemon has more rows than the head page, only
   * brings in a row that newly appeared with an old date, so it is not reported.
   */
  isLoadingAll: boolean;
  loadMore: () => void;
}

export function appendSessionPage(
  current: SessionSummary[],
  incoming: SessionSummary[]
): SessionSummary[] {
  const merged = [...current];
  const positions = new Map(merged.map((session, index) => [session.id, index]));

  for (const session of incoming) {
    const existingIndex = positions.get(session.id);
    if (existingIndex === undefined) {
      positions.set(session.id, merged.length);
      merged.push(session);
    } else {
      merged[existingIndex] = session;
    }
  }

  return merged;
}

/** A rename announced while a page request was in flight. */
export interface NameDuringLoad {
  name: string;
  userSetName: boolean;
  /** Set when the daemon saved it: the rename's activity time (R-30). */
  activityAt?: string;
}

/**
 * Re-apply the renames that outran a page: the name, and for a saved rename the
 * later of the page's `updated_at` and the rename's, so a page issued before
 * the rename neither restores the old name nor moves the chat back down.
 */
export function applyNamesDuringLoad(
  rows: SessionSummary[],
  names: ReadonlyMap<string, NameDuringLoad>
): SessionSummary[] {
  if (names.size === 0) return rows;
  return rows.map((row) => {
    const later = names.get(row.id);
    return later
      ? {
          ...row,
          name: later.name,
          user_set_name: later.userSetName,
          updated_at: laterActivity(row.updated_at, later.activityAt),
        }
      : row;
  });
}

export default function useSidebarSessions(
  options: SidebarSessionsOptions = {}
): SidebarSessionsState {
  return useSidebarSessionPages('regular', options);
}

export function useAcpSidebarSessions(
  options: Omit<SidebarSessionsOptions, 'loadAll'> = {}
): SidebarSessionsState {
  return useSidebarSessionPages('acp', options);
}

function useSidebarSessionPages(
  origin: 'regular' | 'acp',
  options: SidebarSessionsOptions
): SidebarSessionsState {
  const [total, setTotal] = useState<number | null>(null);
  const loadAll = options.loadAll ?? false;
  const openSessionId = options.openSessionId ?? null;
  const turnSessionIds = options.turnSessionIds ?? NO_TURNS;
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [hasMore, setHasMore] = useState(true);
  const [isLoading, setIsLoading] = useState(true);
  // Set once a read has reached the end of the list or the cap (see
  // `isLoadingAll`), and never cleared: rows are only added or removed by id
  // after that, so the list stays whole. A failed read does not set it.
  const [readToEnd, setReadToEnd] = useState(false);
  const sessionsRef = useRef<SessionSummary[]>([]);
  const nextCursorRef = useRef<string | null>(null);
  const hasMoreRef = useRef(true);
  const hasLoadedRef = useRef(false);
  const loadingRef = useRef(false);
  const mountedRef = useRef(true);
  // `loadAll`'s reader. `pendingAllRef` holds the rows it has read and not yet
  // shown (null when no read is running), and the subscriptions below patch it
  // exactly as they patch the shown list, so a rename, a removal or a privacy
  // change that lands mid-read is not undone when the buffer is shown. A head
  // refresh asked for mid-read cannot run beside it (one request at a time) and
  // must not be lost, so it waits in `refreshQueuedRef` and runs after.
  const loadAllRef = useRef(loadAll);
  loadAllRef.current = loadAll;
  const drainingRef = useRef(false);
  const pendingAllRef = useRef<SessionSummary[] | null>(null);
  const refreshQueuedRef = useRef(false);
  // Row reads delivered while a page request was in flight, settled against
  // that page's answer. See `settleRowsReadDuringFetch`: without it, a head
  // refresh issued before a turn raised a chat and answered after the raise was
  // patched in would draw the chat public again.
  const rowsReadDuringLoadRef = useRef(new Map<string, SessionRowFacts>());
  // Renames delivered while a page request was in flight. A page issued before
  // the rename carries the chat's old name and, for a saved rename, its old
  // `updated_at`; merging it as it is would put both back (R-30).
  const namesDuringLoadRef = useRef(new Map<string, NameDuringLoad>());
  // The chats with a turn running, by id, with the time the list saw the turn
  // start (see `turnSessionIds`). Applied to every page as it is merged.
  const turnRaisesRef = useRef(new Map<string, string>());
  const turnFollowUpRef = useRef<number | undefined>(undefined);
  // Read by `loadPage` at request time, so a view change takes effect on the
  // next page without re-creating the loader (and its subscriptions).
  const pageSizeRef = useRef(loadAll ? SIDEBAR_SESSION_FULL_PAGE_SIZE : SIDEBAR_SESSION_PAGE_SIZE);
  pageSizeRef.current = loadAll ? SIDEBAR_SESSION_FULL_PAGE_SIZE : SIDEBAR_SESSION_PAGE_SIZE;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (turnFollowUpRef.current !== undefined) {
        window.clearTimeout(turnFollowUpRef.current);
        turnFollowUpRef.current = undefined;
      }
    };
  }, []);

  const loadPage = useCallback(
    async (reset: boolean) => {
      if (loadingRef.current) {
        if (reset && drainingRef.current) refreshQueuedRef.current = true;
        return;
      }
      if (!reset && !hasMoreRef.current) return;

      const cursor = reset ? null : nextCursorRef.current;
      loadingRef.current = true;
      rowsReadDuringLoadRef.current.clear();
      namesDuringLoadRef.current.clear();
      setIsLoading(true);

      try {
        // With the user's proof: without it the daemon pages a view with every
        // private chat omitted (issue #56, QA 2026-09-10 M1). Every page carries
        // it, the `loadAll` pages included: a page without it would read as the
        // person's private chats vanishing when they changed the view.
        const response = await listSidebarSessions<true>({
          query: { origin, limit: pageSizeRef.current, ...(cursor ? { cursor } : {}) },
          headers: await userActionHeaders(),
          throwOnError: true,
        });
        const page = response.data;
        // Older daemons ignore origin and return the ordinary list for both requests.
        if (origin === 'acp' && page.total == null) {
          hasMoreRef.current = false;
          setHasMore(false);
          return;
        }
        setTotal(page.total ?? null);
        const previous = sessionsRef.current;
        const completeHead = reset && page.total != null && !page.has_more;
        const mergedSessions = appendSessionPage(
          completeHead ? [] : previous,
          applyTurnRaises(
            applyNamesDuringLoad(
              settleRowsReadDuringFetch(page.sessions, rowsReadDuringLoadRef.current, false),
              namesDuringLoadRef.current
            ),
            turnRaisesRef.current
          )
        );
        const pageHasMore =
          page.total == null
            ? page.has_more || (reset && hasLoadedRef.current && hasMoreRef.current)
            : page.has_more && mergedSessions.length < page.total;

        sessionsRef.current = mergedSessions;
        setSessions(mergedSessions);
        // Keep the tail cursor across a head refresh unless an entire new
        // page arrived. In that case resuming at the old cursor could skip
        // chats between the new head and the old one.
        const gap =
          page.total != null && mergedSessions.length === previous.length + page.sessions.length;
        if (!pageHasMore) nextCursorRef.current = null;
        else if (!reset || gap || !nextCursorRef.current) {
          nextCursorRef.current = page.next_cursor ?? null;
        }
        hasMoreRef.current = pageHasMore;
        hasLoadedRef.current = true;
        setHasMore(pageHasMore);
        if (!pageHasMore) setReadToEnd(true);
      } catch {
        hasMoreRef.current = false;
        setHasMore(false);
      } finally {
        loadingRef.current = false;
        setIsLoading(false);
      }
    },
    [origin]
  );

  // The debounced head refresh, for the effects that are not the subscriptions
  // below (a change of the open chat).
  const scheduleRefreshRef = useRef<() => void>(() => {});

  useEffect(() => {
    void loadPage(true);

    let refreshTimer: number | undefined;
    const scheduleRefresh = () => {
      if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
      refreshTimer = window.setTimeout(() => {
        refreshTimer = undefined;
        void loadPage(true);
      }, 250);
    };
    scheduleRefreshRef.current = scheduleRefresh;

    // A rename patches the row's name in place. A rename the daemon has SAVED
    // (`activityAt`) is activity in the chat (R-30), so it also raises the
    // row's `updated_at` and the chat sorts to the top under "Last activity" at
    // once, with no request and without waiting for an unrelated refresh (the
    // list is arranged from `updated_at`, `sidebarChatView.ts`). A chat this
    // list does not hold yet is past the pages read so far; the head re-read
    // brings it in, now that the daemon lists it first.
    const unsubscribeNames = subscribeSessionNameChanges(
      ({ sessionId, name, userSetName, activityAt }) => {
        const isRenamed = (session: SessionSummary) => session.id === sessionId;
        const listed =
          sessionsRef.current.some(isRenamed) || (pendingAllRef.current?.some(isRenamed) ?? false);
        const rename = (rows: SessionSummary[]) =>
          rows.map((session) =>
            isRenamed(session)
              ? {
                  ...session,
                  name,
                  user_set_name: userSetName,
                  updated_at: laterActivity(session.updated_at, activityAt),
                }
              : session
          );
        if (loadingRef.current) {
          const earlier = namesDuringLoadRef.current.get(sessionId);
          namesDuringLoadRef.current.set(sessionId, {
            name,
            userSetName,
            activityAt: activityAt ?? earlier?.activityAt,
          });
        }
        if (pendingAllRef.current) pendingAllRef.current = rename(pendingAllRef.current);
        const renamedSessions = rename(sessionsRef.current);
        sessionsRef.current = renamedSessions;
        setSessions(renamedSessions);
        if (activityAt && !listed) scheduleRefresh();
      }
    );

    // Membership changes — a session created, DIVERGED, deleted or imported, in
    // THIS window or any sibling. Diverge creates a session purely over HTTP and
    // dispatches no `session-created` window event (and those are per-renderer
    // anyway), so before this the branch never entered the sidebar list until an
    // unrelated turn happened to finish. Now every list change re-reads.
    const unsubscribeList = subscribeSessionListChanges(scheduleRefresh);

    // M11. A removal is the one membership change the nudge above cannot carry:
    // `appendSessionPage` merges a re-read INTO what we hold and has no removal
    // branch, so a deleted chat survived every refresh and cleared only on a
    // renderer reload. Splice it out by id instead — exact, and with no risk of
    // evicting a live chat that merely fell out of the first page.
    //
    // ⚠ **Nothing is adjusted alongside it, and that is the keyset's doing.**
    // This handler arrived while the page resumed from an OFFSET, and it had to
    // decrement that offset by one: the server's list had lost the same row, so
    // a position left alone would make the next `loadMore` skip a chat. A
    // cursor names the sort key of the last row a page RETURNED, so it is a
    // boundary compared against values, not a count of rows — the row it names
    // does not have to exist for the comparison to put the next page in the
    // right place, including when the deleted row is that very one.
    const unsubscribeRemoved = subscribeSessionRemoved((sessionId) => {
      if (pendingAllRef.current) {
        pendingAllRef.current = pendingAllRef.current.filter((session) => session.id !== sessionId);
      }
      const remaining = sessionsRef.current.filter((session) => session.id !== sessionId);
      if (remaining.length === sessionsRef.current.length) return;
      sessionsRef.current = remaining;
      setSessions(remaining);
      setTotal((count) => (count === null ? null : Math.max(0, count - 1)));
    });

    // A chat's classification changed in place — a declassification, or a raise
    // a chat store announced, here or in another window (`sessionRowSync`).
    // Patched by id, for the same reason the removal above is: `loadPage(true)`
    // re-reads only the HEAD of the keyset, and a declassified chat is usually
    // months old and nowhere near it. Until 2026-09-13 the daemon stamped
    // `updated_at` on a declassification, so the next head refresh happened to
    // carry the chat (moved to the top, which was the bug); with the chat left
    // where it belongs, only this reaches its row.
    const unsubscribeRows = subscribeSessionRowChanges((facts) => {
      const { sessionId, privacy_tier } = facts;
      if (loadingRef.current) rowsReadDuringLoadRef.current.set(sessionId, facts);
      if (pendingAllRef.current) {
        pendingAllRef.current = pendingAllRef.current.map((session) =>
          session.id === sessionId && session.privacy_tier !== privacy_tier
            ? withPrivacyTier(session, privacy_tier)
            : session
        );
      }
      let changed = false;
      const next = sessionsRef.current.map((session) => {
        if (session.id !== sessionId || session.privacy_tier === privacy_tier) return session;
        changed = true;
        return withPrivacyTier(session, privacy_tier);
      });
      if (!changed) return;
      sessionsRef.current = next;
      setSessions(next);
    });

    // Other writers raise `updated_at` without announcing a list change: a turn
    // in another window, a rename from the terminal, a row rewritten by the CLI
    // or a schedule (the session-meta channel reports those for the chats this
    // window has open), and this window coming back to the front. A rename made
    // in any window of this app is announced (the name channel above), and
    // opening a chat is not activity at all since R-30. A head page is cheap (a
    // 10 to 50 row read), and `scheduleRefresh` coalesces a burst into one.
    const onVisible = () => {
      if (!document.hidden) scheduleRefresh();
    };

    refreshRequests.add(scheduleRefresh);
    window.addEventListener('session-created', scheduleRefresh);
    window.addEventListener('message-stream-finished', scheduleRefresh);
    window.addEventListener(SESSION_META_CHANGED_EVENT, scheduleRefresh);
    window.addEventListener('focus', scheduleRefresh);
    document.addEventListener('visibilitychange', onVisible);

    return () => {
      unsubscribeNames();
      unsubscribeList();
      unsubscribeRemoved();
      unsubscribeRows();
      refreshRequests.delete(scheduleRefresh);
      if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
      window.removeEventListener('session-created', scheduleRefresh);
      window.removeEventListener('message-stream-finished', scheduleRefresh);
      window.removeEventListener(SESSION_META_CHANGED_EVENT, scheduleRefresh);
      window.removeEventListener('focus', scheduleRefresh);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [loadPage]);

  // A chat opened (or switched to) used to raise its `updated_at` (the resume's
  // model bind stamped it); since R-30 it does not, so these reads normally find
  // the same order, and nothing here moves a row for the open itself. They are
  // kept for a daemon from before R-30 and for a turn, or a rename from the
  // terminal, made elsewhere while this window was away. Read the head now, and
  // once more after the resume has had time to finish.
  const openedRef = useRef(openSessionId);
  useEffect(() => {
    if (openedRef.current === openSessionId) return;
    openedRef.current = openSessionId;
    if (!openSessionId) return;
    scheduleRefreshRef.current();
    const followUp = window.setTimeout(
      () => scheduleRefreshRef.current(),
      OPEN_REFRESH_FOLLOW_UP_MS
    );
    return () => window.clearTimeout(followUp);
  }, [openSessionId]);

  // A turn started in a chat: raise its row now (see `turnSessionIds`). The set
  // is rebuilt whenever a running entry changes (thinking, then streaming), so
  // a start is an id the list holds no raise for, not a new set.
  useEffect(() => {
    const raises = turnRaisesRef.current;
    for (const sessionId of [...raises.keys()]) {
      if (!turnSessionIds.has(sessionId)) raises.delete(sessionId);
    }
    const started = [...turnSessionIds].filter((sessionId) => !raises.has(sessionId));
    if (started.length === 0) return;
    const at = new Date().toISOString();
    for (const sessionId of started) raises.set(sessionId, at);

    if (pendingAllRef.current) {
      pendingAllRef.current = applyTurnRaises(pendingAllRef.current, raises);
    }
    const raised = applyTurnRaises(sessionsRef.current, raises);
    if (raised !== sessionsRef.current) {
      sessionsRef.current = raised;
      setSessions(raised);
    }

    // A chat past the pages read so far: the head read brings it in once the
    // daemon lists it first, which it does when it has stored the message.
    const listed = (sessionId: string) =>
      sessionsRef.current.some((session) => session.id === sessionId) ||
      (pendingAllRef.current?.some((session) => session.id === sessionId) ?? false);
    if (started.every(listed)) return;
    scheduleRefreshRef.current();
    if (turnFollowUpRef.current !== undefined) window.clearTimeout(turnFollowUpRef.current);
    turnFollowUpRef.current = window.setTimeout(() => {
      turnFollowUpRef.current = undefined;
      scheduleRefreshRef.current();
    }, TURN_START_REFRESH_FOLLOW_UP_MS);
  }, [turnSessionIds]);

  const loadMore = useCallback(() => {
    void loadPage(false);
  }, [loadPage]);

  // `loadAll`: the rest of the list, read into a buffer and shown once (see
  // `loadAll`). Each request asks for everything the cap leaves room for, so a
  // current daemon answers in one; a page that comes back short of that with
  // more to come (an older daemon's 50-row maximum) is followed by the next,
  // from its cursor, until the server has no more or the cap is reached. The
  // read never asks past the cap (V1-L9).
  const drainAllPages = useCallback(async () => {
    if (loadingRef.current || !hasMoreRef.current) return;
    loadingRef.current = true;
    drainingRef.current = true;
    rowsReadDuringLoadRef.current.clear();
    namesDuringLoadRef.current.clear();
    pendingAllRef.current = [];
    setIsLoading(true);

    let cursor = nextCursorRef.current;
    let more: boolean = hasMoreRef.current;
    let failed = false;
    try {
      while (more && loadAllRef.current && mountedRef.current) {
        const read = sessionsRef.current.length + (pendingAllRef.current?.length ?? 0);
        const room = SIDEBAR_SESSION_LOAD_ALL_CAP - read;
        if (room <= 0) break;
        // With the user's proof on every page, as `loadPage` sends it.
        const response = await listSidebarSessions<true>({
          query: {
            origin,
            limit: room,
            ...(cursor ? { cursor } : {}),
          },
          headers: await userActionHeaders(),
          throwOnError: true,
        });
        const page = response.data;
        setTotal(page.total ?? null);
        pendingAllRef.current = appendSessionPage(
          pendingAllRef.current ?? [],
          applyTurnRaises(
            applyNamesDuringLoad(
              settleRowsReadDuringFetch(page.sessions, rowsReadDuringLoadRef.current, false),
              namesDuringLoadRef.current
            ),
            turnRaisesRef.current
          )
        );
        cursor = page.next_cursor ?? null;
        more = page.has_more;
      }
    } catch {
      // As `loadPage` does: a failed page ends the list where it is.
      more = false;
      failed = true;
    } finally {
      const fetched = pendingAllRef.current ?? [];
      pendingAllRef.current = null;
      loadingRef.current = false;
      drainingRef.current = false;
      if (mountedRef.current) {
        const merged = appendSessionPage(sessionsRef.current, fetched);
        sessionsRef.current = merged;
        nextCursorRef.current = cursor;
        hasMoreRef.current = more;
        setSessions(merged);
        setHasMore(more);
        if (!failed && (!more || merged.length >= SIDEBAR_SESSION_LOAD_ALL_CAP)) {
          setReadToEnd(true);
        }
        setIsLoading(false);
        if (refreshQueuedRef.current) {
          refreshQueuedRef.current = false;
          void loadPage(true);
        }
      }
    }
  }, [loadPage, origin]);

  const wantsMoreForAll = loadAll && hasMore && sessions.length < SIDEBAR_SESSION_LOAD_ALL_CAP;
  useEffect(() => {
    if (!wantsMoreForAll || isLoading) return;
    void drainAllPages();
  }, [wantsMoreForAll, isLoading, drainAllPages]);

  return {
    sessions,
    total: total ?? sessions.length,
    hasMore,
    isLoading,
    isLoadingAll: wantsMoreForAll && !readToEnd,
    loadMore,
  };
}
