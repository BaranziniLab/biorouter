import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import { crewBrokerCode } from '../api/errors';
import {
  CrewHttpError,
  crewRequest,
  observeCrew,
  validatedPeople,
  type CrewConnection,
  type CrewMessage,
  type CrewMessageAuthor,
  type CrewMessagePeople,
  type ObservedRun,
  type Snapshot,
} from '../crewApi';
import {
  channelName,
  connectionNames,
  identityCopy,
  isMachineIdShaped,
  sanitizeDisplayText,
  teamName,
} from '../identity';
import { HISTORY_PAGE_SIZE } from '../timeline/groupMessages';
import { channelLossReason, channelLossText, type ChannelLossReason } from './channelLoss';
import { crewObservationCopy } from './copy';
import { postDestination, type CrewDraftState } from './crewSend';
import { isMembershipEnded } from './connectFailure';
import {
  forgetConnectionDrafts,
  forgetStashedDraft,
  rememberedLastChannel,
  stashDraft,
  stashedDraft,
  takeStashedDraft,
  type StashedNote,
} from './draftStash';
import {
  DRAFT_CLEARING_OBSERVATION_CODES,
  draftScope,
  draftScopeChanged,
  failureCode,
  isRecoverableObservationCode,
  mayBeConnectionLoss,
  observationFailureCode,
  observationFailureOutcome,
  observationFrameText,
  type DraftScope,
  type ObservationNames,
  type ScopeFrame,
} from './observationFailure';
import { connectionVerifiedThisSession, noteConnectionVerified } from './useCrewConnections';
import {
  forgetRememberedView,
  rememberedPaneIntent,
  rememberedView,
  rememberedViewMoved,
  rememberVerifiedView,
} from './viewMemory';
import type {
  CrewFrameLabels,
  CrewJoinStatus,
  ErrorDetails,
  ErrorSource,
  LostDraft,
  ObservedPrivacy,
  PaneIntent,
  SurfaceResetReason,
  VerifiedView,
} from './types';

/** The daemon's projected labels on a `state` frame, passed through when they are an object. */
export function frameLabels(frame: unknown): CrewFrameLabels | null {
  const labels =
    frame !== null && typeof frame === 'object' ? (frame as { labels?: unknown }).labels : null;
  return labels !== null && typeof labels === 'object' && !Array.isArray(labels)
    ? (labels as CrewFrameLabels)
    : null;
}

/**
 * `base` with the entries of `next` added, as a new map only when something changed, so a
 * directory memoized on it is not rebuilt for every frame that names the same authors.
 */
export function mergePeople(
  base: CrewMessagePeople | null,
  next: CrewMessagePeople | null | undefined
): CrewMessagePeople | null {
  if (!next) return base;
  const entries = Object.entries(next);
  const changed = entries.some(([id, author]) => {
    const known = base ? base[id] : undefined;
    return (
      !known ||
      known.username !== author.username ||
      known.display_name !== author.display_name ||
      known.active !== author.active
    );
  });
  if (!changed) return base;
  const merged: Record<string, CrewMessageAuthor> = Object.create(null);
  if (base) for (const [id, author] of Object.entries(base)) merged[id] = author;
  for (const [id, author] of entries) merged[id] = author;
  return merged;
}

/**
 * Broker refusals of an older page that say nothing about access, privacy or who is asking: the
 * page cannot be loaded as asked, and the verified view stays. `response_too_large` is retried
 * with a smaller page first.
 */
const LOCAL_HISTORY_BROKER_CODES: readonly string[] = [
  'response_too_large',
  'rate_limited',
  'quota_exceeded',
  'invalid_params',
  'invalid_request',
];

/**
 * An older page failed for a reason that leaves the verified view standing: the daemon could not
 * serve it (5xx), or the broker refused its size or shape. Anything else — access, privacy, the
 * person, a stale cursor (which is also what a message the viewer may no longer see looks like),
 * or a failure it cannot classify — still clears the view, as every observation failure does.
 */
export function isLocalHistoryFailure(failure: unknown): boolean {
  if (!(failure instanceof CrewHttpError)) return false;
  const code = failure.brokerCode ?? failure.code;
  if (code && DRAFT_CLEARING_OBSERVATION_CODES.includes(code)) return false;
  if (failure.brokerCode) return LOCAL_HISTORY_BROKER_CODES.includes(failure.brokerCode);
  return failure.status >= 500;
}

/**
 * The team to show for a verified view: the selected channel's team (a selection across teams is
 * never undone, Q2-10); else the team already shown while the view still has it; else, when
 * nothing is chosen yet, the team of the channel the person last chose (Q2-21) when the view
 * offers it open; else the view's first team by name.
 *
 * By name, not by the snapshot's order (setup F6): the snapshot lists teams by their random IDs,
 * so "the first team" was whichever ID sorted lowest.
 */
export function teamForView(
  snapshot: Pick<Snapshot, 'teams' | 'channels'>,
  current: string,
  channelId: string,
  remembered: string | null
): string {
  const hasTeam = (id: string) => snapshot.teams.some((item) => item.id === id);
  const selected = channelId ? snapshot.channels.find((item) => item.id === channelId) : undefined;
  if (selected && hasTeam(selected.team_id)) return selected.team_id;
  if (current && hasTeam(current)) return current;
  const last = remembered
    ? snapshot.channels.find((item) => item.id === remembered && !item.archived)
    : undefined;
  if (last && hasTeam(last.team_id)) return last.team_id;
  const [first] = [...snapshot.teams].sort(
    (a, b) =>
      teamName(a).localeCompare(teamName(b), undefined, { sensitivity: 'base' }) ||
      (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
  );
  return first?.id ?? '';
}

function sameList(a: readonly string[] | null, b: readonly string[] | null): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  return a.every((item, index) => item === b[index]);
}

// ---------------------------------------------------------------------------------------------
// Observing again by itself
// ---------------------------------------------------------------------------------------------

/**
 * The waits before each automatic re-observation after a recoverable end (a policy epoch moved,
 * a stale cursor…): 0.3 s, then 1 s, then 3 s. A verified `state` frame starts the count again.
 */
export const REOBSERVE_BACKOFF_MS: readonly number[] = [300, 1000, 3000];
/** The window the attempts are counted in. */
export const REOBSERVE_WINDOW_MS = 60_000;
/**
 * Every automatic re-observation in the window, verified or not. A stream that verifies and then
 * ends at once would otherwise reset the count forever; past this, the person decides.
 */
export const REOBSERVE_CEILING = 10;

export interface RecoveryBudget {
  /** When each re-observation since the last verified frame started. */
  attempts: number[];
  /** When every re-observation in the window started. */
  all: number[];
}

/**
 * The wait before the next automatic re-observation, recorded as taken; null once three have been
 * tried since the last verified frame, or the ceiling is reached, within the window.
 */
export function takeRecoveryDelay(budget: RecoveryBudget, now: number): number | null {
  budget.attempts = budget.attempts.filter((at) => now - at < REOBSERVE_WINDOW_MS);
  budget.all = budget.all.filter((at) => now - at < REOBSERVE_WINDOW_MS);
  if (
    budget.attempts.length >= REOBSERVE_BACKOFF_MS.length ||
    budget.all.length >= REOBSERVE_CEILING
  )
    return null;
  const delay = REOBSERVE_BACKOFF_MS[budget.attempts.length];
  budget.attempts.push(now);
  budget.all.push(now);
  return delay;
}

/** Sentences the observer writes itself, shown as they are rather than mapped by code. */
const OWN_FAILURES: readonly string[] = [
  crewObservationCopy.wrongConnection,
  crewObservationCopy.repeatedlyEnded,
];

/**
 * The code a channel-lost error is reported with (`source: 'observer'`), so a deliberate channel
 * or team selection can dismiss it and a connection problem screen never shows it (Q2-19).
 */
export const CHANNEL_LOST_ERROR_CODE = 'channel_lost';

/**
 * How long the view kept from before (Q4-04) may stay on screen once a fresh verified `state`
 * frame arrived without its channel's first page. The daemon sends that page right after the
 * state, so this only bounds a stream that stalls: then the live view shows, as it always did.
 */
export const RESTORED_VIEW_SETTLE_MS = 3_000;

/** A remembered view put on screen on arrival, until the fresh one replaces it (Q4-04). */
interface RestoredView {
  connectionId: string;
  channelId: string;
  view: VerifiedView;
}

/** The messages are all `channelId`'s: a list of another channel is never kept under it. */
function allInChannel(messages: readonly CrewMessage[], channelId: string): boolean {
  return messages.every((message) => message.channel_id === channelId);
}

/**
 * The live tail's opening page follows on from the window: it holds a message the window holds,
 * so nothing lies between them. The observer sends that page oldest first, so its first frame
 * alone decides.
 */
export function joinsWindow(
  window: readonly CrewMessage[],
  opening: readonly CrewMessage[]
): boolean {
  if (window.length === 0 || opening.length === 0) return false;
  const held = new Set(window.map((message) => message.id));
  return opening.some((message) => held.has(message.id));
}

/** The most lost drafts offered at once; the oldest goes first. */
export const LOST_DRAFT_MAX = 5;

/**
 * The most messages the channel's window holds (QA M6): older pages are added above the ones on
 * screen until it holds this many, and then the far end (the newest) gives way, and the window no
 * longer reaches the live tail.
 */
export const MESSAGE_WINDOW_MAX = 3 * HISTORY_PAGE_SIZE;

/** A page of the window being loaded: before its first message, or after its last. */
export type HistoryDirection = 'older' | 'newer';

/** How an observation ended that may have been a dropped connection. */
export interface ObservationEnd {
  /** The end's code (the broker's, when it named one). */
  code?: string;
  /** The plain sentence the connection bar shows if it was not a dropped connection after all. */
  text: string;
}

/** The workspace's display name and the selected channel's `#name`, for the plain sentences. */
function observationNames(
  view: Pick<Snapshot, 'workspace' | 'channels'> | null,
  connections: readonly CrewConnection[],
  connectionId: string,
  channelId: string
): ObservationNames {
  const named = sanitizeDisplayText(view?.workspace.name);
  const workspace =
    named && !isMachineIdShaped(named)
      ? named
      : (connectionNames(connections).get(connectionId) ?? identityCopy.unnamedWorkspace);
  const channel = channelId ? view?.channels.find((item) => item.id === channelId) : undefined;
  return { workspace, channel: channel ? channelName(channel) : null };
}

export interface CrewObservationContext {
  connectionId: string;
  channelId: string;
  teamId: string;
  setTeamId: Dispatch<SetStateAction<string>>;
  setChannelId: Dispatch<SetStateAction<string>>;
  generation: MutableRefObject<number>;
  /**
   * The saved connections. The selected one's status decides whether a recoverable end is observed
   * again by itself (only a connection the daemon calls connected), and its name is what the plain
   * sentences call a workspace that has not told its own name.
   */
  connections: readonly CrewConnection[];
  loadConnections(signal?: AbortSignal, current?: number): Promise<unknown>;
  setConnections: Dispatch<SetStateAction<CrewConnection[]>>;
  draft: CrewDraftState;
  reportError(message: string, source?: ErrorSource, code?: string, details?: ErrorDetails): void;
  dismissError(): void;
  /**
   * Put `next` in place of the error on show while it is still `message`, reported with `code`
   * (`replaceErrorIfShown`): a closed channel's sentence is made exact once a fresh view says why
   * it went (G7). Absent: the first sentence stays.
   */
  replaceError?(message: string, code: string, next: string): void;
  /**
   * The composer's note about the draft of `destination` (`postDestination`), when it shows one:
   * put aside with the draft, so it comes back with it (QA M5). Absent: none is kept.
   */
  composerNoteFor?(destination: string): StashedNote | null;
  closeSignIn(): void;
  setJoinStatus: Dispatch<SetStateAction<CrewJoinStatus | null>>;
  resetSurfaces(reason: SurfaceResetReason): void;
  /** A verified `state` frame arrived for this connection: its last connect failure is stale. */
  onVerifiedFrame(connectionId: string): void;
  keepLastVerifiedView: boolean;
  /**
   * The selected connection's join status: `joined` counts, like a verified view, as this app
   * session having known the computer (Q2-18).
   */
  joinStatus?: CrewJoinStatus | null;
  /**
   * The observation ended in a way a dropped connection explains — the daemon called the
   * connection connected, and the end is not the workspace's answer about access or identity
   * (`mayBeConnectionLoss`). The protected view is already cleared, the draft kept, and nothing
   * is reported yet: the controller reloads the saved record and either observes again quietly
   * (the daemon still or again calls it connected) or reports `end` with `observationFailure`
   * (live QA round 2, Q2-01). It never connects: re-dialling is the daemon's. Absent: every end is
   * reported at once, as before.
   */
  onConnectionLost?(connectionId: string, end: ObservationEnd): void;
  /**
   * Whether this window's own save of `connectionId` (`updateConnection`) is on its way. The
   * daemon disconnects, saves and connects again inside that one request (`CrewManager::update`),
   * so while it runs the saved record reads `disconnected` and the observer ends with
   * `policy_changed` or `observation_refused`: the save's doing, not a dropped connection. Such an
   * end is left to the save (`saveSettled`) rather than decided (T3-UI-15). Absent: never saving.
   */
  connectionSaving?(connectionId: string): boolean;
  /**
   * Open the details pane the person left open on this connection, when Crew comes back to its
   * remembered view (Q4-04). Absent: the pane stays closed.
   */
  reopenPane?(intent: PaneIntent): void;
}

export interface CrewObservation {
  snapshot: Snapshot | null;
  observedPrivacy: ObservedPrivacy | null;
  runs: ObservedRun[];
  messages: CrewMessage[];
  setMessages: Dispatch<SetStateAction<CrewMessage[]>>;
  messagesLoaded: boolean;
  setMessagesLoaded: Dispatch<SetStateAction<boolean>>;
  historyBefore: string | null;
  setHistoryBefore: Dispatch<SetStateAction<string | null>>;
  historyPage: MutableRefObject<string | null>;
  labels: CrewFrameLabels | null;
  /** The live tail's opening backlog has arrived (true), is arriving (false), or unknown. */
  backlogComplete: boolean | undefined;
  /** The full-page size of what is shown: the live tail's, or the older page's. */
  pageSize: number;
  /**
   * The window reaches the channel's first message: an older page came back short. Undefined
   * until one was asked for; the list's own length says it for the live tail alone.
   */
  reachesStart: boolean | undefined;
  /** A page being added to the window, if one is on its way. */
  historyLoading: HistoryDirection | null;
  /** Add the page before the window's first message above it (QA M6). */
  loadOlder(): void;
  /** Add the page after the window's last message below it, while it does not reach the tail. */
  loadNewer(): void;
  /** Authors the selected channel's message pages named. */
  people: CrewMessagePeople | null;
  /** The connected broker's capabilities, from the last `state` frame that carried any. */
  capabilities: readonly string[] | null;
  refreshError: string;
  /** The code the observation ended with (the broker's, when it named one), beside `refreshError`. */
  refreshErrorCode: string | null;
  /** A verified view ended for a recoverable reason and is being observed again by itself. */
  reverifying: boolean;
  /**
   * The selected connection's view ended while this window's save of it is on its way, and the
   * end is left to that save (T3-UI-15): the saved record's `disconnected` meanwhile is the save's
   * doing, not news.
   */
  awaitingSave: boolean;
  /**
   * How many verified `state` frames this observer has shown: a count that only grows. A post in
   * doubt waits for later ones before it says it could not be confirmed (QA R-4).
   */
  verifiedViews: number;
  lastVerified: VerifiedView | null;
  setSnapshot: Dispatch<SetStateAction<Snapshot | null>>;
  refresh(): Promise<void>;
  /** Stop observing on purpose (a disconnect): no error, nothing verified left. */
  stopObserving(): void;
  restartObservation(): void;
  clearProtectedState(): void;
  observationFailure(message: string, code?: string): void;
  /**
   * Keep the composer's body as the selected channel's unsent draft (`draftStash`), written
   * under its last verified view, before a selection clears it, with the message attempt that goes
   * with it (RENDERER-4). Attachments, references and context channels are never kept.
   */
  stashDraft(): void;
  /**
   * Put `channelId`'s kept draft back into the (just emptied) composer now, as the channel is
   * selected, rather than when its first verified frame arrives (Q4-05). Only while a verified view
   * of this connection is current, and only when nothing the draft was written under moved in it;
   * that channel's first frame checks the same again. Returns whether it did.
   */
  restoreDraft(channelId: string): boolean;
  /**
   * The channel whose remembered view (Q4-04) is on screen until its fresh first page arrives,
   * else null. The controller keeps the view verifying meanwhile, so a return draws that view
   * dimmed rather than a skeleton.
   */
  restoring: string | null;
  /** Unsent words of channels the person lost, offered for copying until dismissed (QA M10). */
  lostDrafts: readonly LostDraft[];
  dismissLostDraft(id: number): void;
  /**
   * Leave the end of `connectionId`'s observation to this window's save of it, which is on its way
   * (T3-UI-15): nothing is decided or reported for it, and `saveSettled` observes it again. The
   * loss handler calls this when its decision lands while such a save runs.
   */
  leaveEndToSave(connectionId: string): void;
  /**
   * This window's saves of `connectionId` are all back. An end left to them is observed again now,
   * unless something observed again or stopped observing since (the save's own `refresh()` does);
   * that new observation decides it by the saved record as it now stands.
   */
  saveSettled(connectionId: string): void;
}

/**
 * The verified view of the selected connection and channel, and the observer that keeps it.
 *
 * Frame validation, the generation guard that drops frames from a retired observer, and the throw
 * after three fast reconnects are as they were. What an observation's end does changed after live
 * QA round 1 (P0-1, T-07):
 * - A terminal frame always clears the protected view (the daemon sends `clear: true`).
 * - A recoverable end (`policy_changed`, `channel_access_changed`, `stale_cursor`, `scope_changed`)
 *   on a connection the daemon calls connected is observed again by itself, after 0.3, 1 and 3 s,
 *   keeping the draft and showing no error. Only when that fails does the bar say so, plainly.
 * - The draft is cleared only when what it was written under changed materially
 *   (`draftScopeChanged`) — never because the workspace policy epoch moved — or when access was
 *   lost (`observationFailureOutcome`). Either says so only when the composer held something.
 * The effects keep their original order — connection reset, channel reset, observer, history —
 * because each increments or reads the same generation counter.
 */
export function useCrewObservation(context: CrewObservationContext): CrewObservation {
  const {
    connectionId,
    channelId,
    teamId,
    setTeamId,
    setChannelId,
    generation,
    connections,
    loadConnections,
    setConnections,
    draft,
    reportError,
    dismissError,
    replaceError,
    composerNoteFor,
    closeSignIn,
    setJoinStatus,
    resetSurfaces,
    onVerifiedFrame,
    keepLastVerifiedView,
    joinStatus = null,
    onConnectionLost,
    connectionSaving,
    reopenPane,
  } = context;
  const {
    body,
    setBody,
    attachments,
    setAttachments,
    references,
    setReferences,
    contextChannels,
    setContextChannels,
    attemptFor,
    restoreBody,
    selectedSources,
    clearDraft,
  } = draft;

  const [runs, setRuns] = useState<ObservedRun[]>([]);
  const [observedPrivacy, setObservedPrivacy] = useState<ObservedPrivacy | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [labels, setLabels] = useState<CrewFrameLabels | null>(null);
  const [messages, setMessages] = useState<CrewMessage[]>([]);
  const [messagesLoaded, setMessagesLoaded] = useState(false);
  const [historyBefore, setHistoryBefore] = useState<string | null>(null);
  const [backlog, setBacklog] = useState<boolean | undefined>(undefined);
  const [livePageSize, setLivePageSize] = useState(HISTORY_PAGE_SIZE);
  const livePageSizeRef = useRef(HISTORY_PAGE_SIZE);
  useEffect(() => {
    livePageSizeRef.current = livePageSize;
  }, [livePageSize]);
  const [historyPageSize, setHistoryPageSize] = useState<number | null>(null);
  // The window of the channel's messages (QA M6): how many the live tail may keep (older pages
  // raise it), the channel's first message once an older page found it, and the page on its way.
  const windowLimit = useRef(HISTORY_PAGE_SIZE);
  /**
   * The channel's first message, found when an older page came back short, or undefined while no
   * page has found it. The window reaches the channel's start only while that message is still its
   * first: a claim about the list rather than a flag beside it, so a live arrival or a newer page
   * that pushes it out of a full window reopens "Older messages" by itself (MSG2-N1). As a flag, it
   * stayed true after 370 arrivals had pushed the first 100 messages out, and the channel intro
   * stood above message 101 with nothing to load the rest.
   */
  const [channelStart, setChannelStart] = useState<string | undefined>(undefined);
  const reachesStart = channelStart === undefined ? undefined : messages[0]?.id === channelStart;
  /**
   * A newer page reached the live tail and the observer is starting again to follow it
   * (MSG2-N2): its opening page is merged into the window rather than put in place of it, so the
   * reader stays where they were and the messages they had loaded stay loaded.
   */
  const rejoiningTail = useRef(false);
  const [historyLoading, setHistoryLoading] = useState<HistoryDirection | null>(null);
  const [pageRequest, setPageRequest] = useState<{
    id: number;
    direction: HistoryDirection;
  } | null>(null);
  const messagesNow = useRef<CrewMessage[]>([]);
  /**
   * The last page request added to the window: a request is answered once. Request IDs come from
   * `pageRequestIds`, which never goes back, because `answeredPage` does not either: while IDs were
   * counted from the request before (and so from 1 again after `resetWindow` set it to null), the
   * first Load older after a channel switch, or after a newer page reached the live tail, had an
   * ID already answered and was dropped with nothing on screen, and "Jump to first unread" waited
   * for it forever.
   */
  const answeredPage = useRef(0);
  const pageRequestIds = useRef(0);
  const resetWindow = useCallback(() => {
    windowLimit.current = HISTORY_PAGE_SIZE;
    rejoiningTail.current = false;
    setChannelStart(undefined);
    setHistoryLoading(null);
    setPageRequest(null);
  }, []);
  const [people, setPeople] = useState<CrewMessagePeople | null>(null);
  const [capabilities, setCapabilities] = useState<readonly string[] | null>(null);
  const [refreshError, setRefreshError] = useState('');
  const [refreshErrorCode, setRefreshErrorCode] = useState<string | null>(null);
  const [reverifying, setReverifying] = useState(false);
  const [verifiedViews, setVerifiedViews] = useState(0);
  const [lastVerified, setLastVerified] = useState<VerifiedView | null>(null);
  // Q4-04: the channel whose remembered view is on screen until its fresh first page arrives.
  const [restoring, setRestoring] = useState<string | null>(null);
  // QA M10: the words of channels the person lost, held only here until they dismiss the note.
  const [lostDrafts, setLostDrafts] = useState<LostDraft[]>([]);
  const lostDraftSequence = useRef(0);
  const offerLostDraft = useCallback((connection: string, channel: string | null, text: string) => {
    if (!text.trim()) return;
    lostDraftSequence.current += 1;
    const lost: LostDraft = {
      id: lostDraftSequence.current,
      connectionId: connection,
      channel,
      body: text,
    };
    // The same words for the same channel are offered once, whether they were in the composer
    // or kept aside for it (a draft put back is both until its channel's first view).
    setLostDrafts((list) =>
      list.some(
        (item) => item.connectionId === connection && item.channel === channel && item.body === text
      )
        ? list
        : [...list, lost].slice(-LOST_DRAFT_MAX)
    );
  }, []);
  const dismissLostDraft = useCallback(
    (id: number) => setLostDrafts((list) => list.filter((item) => item.id !== id)),
    []
  );
  /** A privacy or access change on `connection`: its lost channels' words go too, unoffered. */
  const forgetLostDrafts = useCallback(
    (connection: string) =>
      setLostDrafts((list) => list.filter((item) => item.connectionId !== connection)),
    []
  );
  const observer = useRef<AbortController | null>(null);
  const [observationRevision, setObservationRevision] = useState(0);
  const historyPage = useRef<string | null>(null);
  useEffect(() => {
    historyPage.current = historyBefore;
  }, [historyBefore]);
  useEffect(() => {
    messagesNow.current = messages;
  }, [messages]);

  // What async callbacks read: whether the composer holds anything, the saved connections, the
  // error on show, and the last verified snapshot (for names in the plain sentences only).
  const draftHasContent = useRef(false);
  useEffect(() => {
    draftHasContent.current = Boolean(
      body.trim() || attachments.length || references.length || contextChannels.length
    );
  }, [body, attachments, references, contextChannels]);
  const connectionsRef = useRef(connections);
  useEffect(() => {
    connectionsRef.current = connections;
  }, [connections]);
  // What the draft stash reads outside a render: the selection and its unsent body.
  const selection = useRef({ connectionId, channelId, body });
  useEffect(() => {
    selection.current = { connectionId, channelId, body };
  }, [connectionId, channelId, body]);
  const joinStatusRef = useRef(joinStatus);
  useEffect(() => {
    joinStatusRef.current = joinStatus;
  }, [joinStatus]);
  const onConnectionLostRef = useRef(onConnectionLost);
  useEffect(() => {
    onConnectionLostRef.current = onConnectionLost;
  }, [onConnectionLost]);
  const connectionSavingRef = useRef(connectionSaving);
  useEffect(() => {
    connectionSavingRef.current = connectionSaving;
  }, [connectionSaving]);
  /** This app session knew the connection's computer: a verified view, or a `joined` answer. */
  const verifiedHere = useCallback(
    (id: string) => connectionVerifiedThisSession(id) || joinStatusRef.current === 'joined',
    []
  );
  const refreshErrorRef = useRef(refreshError);
  useEffect(() => {
    refreshErrorRef.current = refreshError;
  }, [refreshError]);
  const lastFrame = useRef<{ connectionId: string; snapshot: Snapshot } | null>(null);
  /**
   * A channel closed before a fresh view could say why (`channel_access_changed`: the daemon read a
   * snapshot this window never got), with the sentence that closed it: the next verified view of
   * its connection decides whether it was deleted, and makes the sentence say so (G7).
   */
  const pendingLoss = useRef<{
    connectionId: string;
    channelId: string;
    named: string | null;
    before: Snapshot | null;
    shown: string;
    draftDiscarded: boolean;
  } | null>(null);
  const replaceErrorRef = useRef(replaceError);
  useEffect(() => {
    replaceErrorRef.current = replaceError;
  }, [replaceError]);
  const namesFor = useCallback((id: string, channel: string) => {
    const view = lastFrame.current?.connectionId === id ? lastFrame.current.snapshot : null;
    return observationNames(view, connectionsRef.current, id, channel);
  }, []);
  /**
   * The current verified `state` frame's scope (Q4-05): what a draft is checked against when it is
   * put back as its channel is selected. Null whenever no verified view is current.
   */
  const currentScopeFrame = useRef<ScopeFrame | null>(null);
  /** A draft put back on selection (Q4-05), checked again against its channel's first frame. */
  const restoredDraft = useRef<{
    connectionId: string;
    channelId: string;
    scope: DraftScope;
  } | null>(null);
  /** The remembered view put on screen on arrival (Q4-04), until its first fresh frame. */
  const restoredView = useRef<RestoredView | null>(null);
  /**
   * The connection whose remembered channel is about to be selected (Q4-04): the observer waits
   * for it rather than observe the workspace alone first and be replaced a render later.
   */
  const awaitingRestoredChannel = useRef<string | null>(null);
  /** The channel a selection just put its draft back into, for the channel effect to keep. */
  const selectedDraft = useRef<{ connectionId: string; channelId: string } | null>(null);
  const reopenPaneRef = useRef(reopenPane);
  useEffect(() => {
    reopenPaneRef.current = reopenPane;
  }, [reopenPane]);
  const composerNoteForRef = useRef(composerNoteFor);
  useEffect(() => {
    composerNoteForRef.current = composerNoteFor;
  }, [composerNoteFor]);
  /** The composer's note about the draft of `channel` on `connection`, to keep beside it. */
  const noteFor = useCallback(
    (connection: string, channel: string) =>
      composerNoteForRef.current?.(postDestination(connection, channel)) ?? null,
    []
  );
  /** Show a kept draft's note again as it comes back into the composer, in its own channel. */
  const tellNote = useCallback(
    (connection: string, channel: string, note: StashedNote | undefined) => {
      if (!note) return;
      reportError(note.message, 'composer', note.code, {
        destination: postDestination(connection, channel),
        transport: note.transport,
      });
    },
    [reportError]
  );

  /**
   * SECURITY-SENSITIVE (human review). Put `channel`'s kept draft back into the composer, which the
   * caller has just emptied (Q4-05): only while a verified view of this connection is current,
   * only when that view offers the channel, and only when nothing the draft was written under
   * moved in it (`draftScopeChanged` against the kept scope). The body only. The kept entry stays
   * until the channel's first frame takes it, so leaving again before then loses nothing; that
   * frame checks the scope once more (`restoredDraft`). The attempt kept with it comes back with
   * it, so sending it again goes under the key it was first sent with (RENDERER-4).
   */
  const putDraftBack = useCallback(
    (connection: string, channel: string): boolean => {
      const frame = currentScopeFrame.current;
      if (!connection || !channel || !frame || frame.connection_id !== connection) return false;
      if (!frame.snapshot.channels.some((item) => item.id === channel)) return false;
      const kept = stashedDraft(connection, channel);
      if (
        !kept ||
        kept.scope.connectionId !== connection ||
        draftScopeChanged(kept.scope, frame, channel, [])
      )
        return false;
      restoreBody(connection, channel, kept.body, kept.attempt);
      tellNote(connection, channel, kept.note);
      draftHasContent.current = true;
      restoredDraft.current = { connectionId: connection, channelId: channel, scope: kept.scope };
      return true;
    },
    [restoreBody, tellNote]
  );
  const restoreDraft = useCallback(
    (channel: string): boolean => {
      const connection = selection.current.connectionId;
      if (!putDraftBack(connection, channel)) return false;
      selectedDraft.current = { connectionId: connection, channelId: channel };
      return true;
    },
    [putDraftBack]
  );

  const verifiedScope = useRef<DraftScope | null>(null);
  /**
   * SECURITY-SENSITIVE (human review). The scope a draft of `channel` on `connection` was written
   * under: the verified view on screen while it was written, when that view is this connection's
   * and offers the channel, else the scope recorded from the last frame (which `stashDraft` takes
   * only when it is this very channel's). `verifiedScope` is recorded for the channel observed when
   * a frame arrives, so a draft written in a channel selected since, before that channel's own first
   * frame, had no scope of its own and was dropped when the person moved on: a post sent in that
   * second and then refused lost its words (MSG2-N3). The view on screen is what the words were
   * written under, and the draft still comes back only when nothing in it moved.
   */
  const scopeFor = useCallback((connection: string, channel: string): DraftScope | null => {
    const frame = currentScopeFrame.current;
    if (
      frame &&
      channel &&
      frame.connection_id === connection &&
      frame.snapshot.channels.some((item) => item.id === channel)
    )
      return draftScope(frame, channel, []);
    return verifiedScope.current;
  }, []);
  const stashCurrentDraft = useCallback(() => {
    const current = selection.current;
    stashDraft(
      current.connectionId,
      current.channelId,
      current.body,
      scopeFor(current.connectionId, current.channelId),
      attemptFor(current.connectionId, current.channelId),
      noteFor(current.connectionId, current.channelId)
    );
  }, [attemptFor, noteFor, scopeFor]);
  /**
   * SECURITY-SENSITIVE (human review). Every clearing of the protected view clears the view kept
   * across unmounts too (Q4-04), except a refresh's (and the moment a loss is being decided, which
   * clears it as a refresh does): those keep drawing the last verified copy, and the end that
   * caused a loss forgets the kept copy itself (`ended`).
   */
  const clearProtectedState = useCallback(
    (reason: SurfaceResetReason = 'protected-cleared') => {
      if (reason !== 'refresh') forgetRememberedView(selection.current.connectionId);
      currentScopeFrame.current = null;
      restoredView.current = null;
      setRestoring(null);
      setSnapshot(null);
      setObservedPrivacy(null);
      setRuns([]);
      setMessages([]);
      setMessagesLoaded(false);
      setLabels(null);
      setPeople(null);
      setBacklog(undefined);
      setCapabilities(null);
      setHistoryBefore(null);
      setHistoryPageSize(null);
      historyPage.current = null;
      resetWindow();
      setLastVerified(null);
      resetSurfaces(reason);
    },
    [resetSurfaces, resetWindow]
  );

  const clearProtectedView = useCallback(() => clearProtectedState(), [clearProtectedState]);

  // The automatic re-observation: its budget, the pending wait, and the connection reload before it.
  const recovery = useRef<{
    budget: RecoveryBudget;
    timer: ReturnType<typeof setTimeout> | undefined;
    load: AbortController | undefined;
    token: number;
  }>({ budget: { attempts: [], all: [] }, timer: undefined, load: undefined, token: 0 });
  /**
   * The connection whose verified view is being observed again by itself: it was connected when
   * the recovery began, so an end on the way back that finds it disconnected is a dropped
   * connection too, not a restart's offline connection.
   */
  const recoveringFrom = useRef<string | null>(null);
  const cancelRecovery = useCallback(() => {
    const pending = recovery.current;
    if (pending.timer !== undefined) clearTimeout(pending.timer);
    pending.timer = undefined;
    pending.load?.abort();
    pending.load = undefined;
    pending.token += 1;
  }, []);
  const scheduleReobservation = useCallback(
    (delay: number) => {
      cancelRecovery();
      const pending = recovery.current;
      const token = pending.token;
      pending.timer = setTimeout(() => {
        pending.timer = undefined;
        if (token !== pending.token) return;
        // Reload the saved connection first: a policy end can mean its binding moved, and the
        // reloaded status says whether observing again can help.
        const load = new AbortController();
        pending.load = load;
        void loadConnections(load.signal)
          .catch(() => undefined)
          .then(() => {
            if (token !== pending.token || load.signal.aborted) return;
            pending.load = undefined;
            setObservationRevision((revision) => revision + 1);
          });
      }, delay);
    },
    [cancelRecovery, loadConnections]
  );

  /**
   * An end left to this window's save of the connection (T3-UI-15), with the generation it left,
   * until the save is back. Nothing observes again meanwhile: a re-observation inside the save
   * reads the record `disconnected` and meets no transport, which is how a loss was decided there
   * and Workspace settings closed while its own Make private reconnected.
   */
  const endLeftToSave = useRef<{ connectionId: string; generation: number } | null>(null);
  /**
   * The connection whose view ended into this window's save of it, for what is drawn meanwhile:
   * the saved record reads `disconnected` inside the save, and that is the save's doing, so the
   * status says "Updating…" rather than "Offline" beside a Connect for a reconnect the save is
   * already making. Cleared once the save is back, a verified view arrives, a failure is shown, or
   * the person stops observing or picks another connection.
   */
  const [awaitingSave, setAwaitingSave] = useState<string | null>(null);
  const leaveEndToSave = useCallback(
    (id: string) => {
      cancelRecovery();
      recoveringFrom.current = null;
      endLeftToSave.current = { connectionId: id, generation: generation.current };
      setAwaitingSave(id);
    },
    [cancelRecovery, generation]
  );
  const saveSettled = useCallback(
    (id: string) => {
      setAwaitingSave((current) => (current === id ? null : current));
      const left = endLeftToSave.current;
      if (!left || left.connectionId !== id) return;
      endLeftToSave.current = null;
      // A refresh, a selection or a Disconnect since moved the generation: that decides instead.
      if (left.generation !== generation.current || selection.current.connectionId !== id) return;
      // Queued, not started: the save's caller usually refreshes as soon as it is back, and a
      // refresh cancels this (`cancelRecovery`), so the connection is observed once. A caller that
      // does not (a rename) gets it here, after the list is read again.
      scheduleReobservation(0);
    },
    [generation, scheduleReobservation]
  );

  const observationFailure = useCallback(
    (message: string, code?: string) => {
      cancelRecovery();
      clearProtectedState();
      const outcome = observationFailureOutcome(message, code, {
        draftHasContent: draftHasContent.current,
        deferRecoverableToReverification: true,
      });
      if (outcome.clearDraft) {
        // Access or privacy changed: no draft kept for this workspace may come back either, nor
        // the words of a lost channel wait to be copied (QA M10 offers them only for a channel lost).
        clearDraft();
        forgetConnectionDrafts(selection.current.connectionId);
        forgetLostDrafts(selection.current.connectionId);
      }
      recoveringFrom.current = null;
      setAwaitingSave(null);
      setReverifying(false);
      setRefreshErrorCode(code ?? null);
      setRefreshError(outcome.text);
    },
    [cancelRecovery, clearProtectedState, clearDraft, forgetLostDrafts]
  );
  const refresh = useCallback(async () => {
    cancelRecovery();
    observer.current?.abort();
    const controller = new AbortController();
    observer.current = controller;
    const current = ++generation.current;
    currentScopeFrame.current = null;
    setSnapshot(null);
    setObservedPrivacy(null);
    setRuns([]);
    setMessages([]);
    setMessagesLoaded(false);
    resetWindow();
    setLabels(null);
    setPeople(null);
    setBacklog(undefined);
    resetSurfaces('refresh');
    setRefreshError('');
    setRefreshErrorCode(null);
    setReverifying(false);
    try {
      await loadConnections(controller.signal, current);
      if (!controller.signal.aborted && generation.current === current)
        setObservationRevision((revision) => revision + 1);
    } catch (failure) {
      if (!controller.signal.aborted && generation.current === current)
        observationFailure(crewObservationCopy.connectionsRefreshFailed, failureCode(failure));
    }
  }, [cancelRecovery, generation, loadConnections, observationFailure, resetSurfaces, resetWindow]);
  const restartObservation = useCallback(
    () => setObservationRevision((revision) => revision + 1),
    []
  );
  const stopObserving = useCallback(() => {
    cancelRecovery();
    recoveringFrom.current = null;
    endLeftToSave.current = null;
    setAwaitingSave(null);
    observer.current?.abort();
    generation.current += 1;
    clearProtectedState();
    setRefreshError('');
    setRefreshErrorCode(null);
    setReverifying(false);
  }, [cancelRecovery, generation, clearProtectedState]);
  useEffect(
    () => () => {
      cancelRecovery();
      observer.current?.abort();
      generation.current += 1;
      // Leaving Crew keeps the unsent draft for when the person comes back (Q2-07).
      stashCurrentDraft();
    },
    [cancelRecovery, generation, stashCurrentDraft]
  );

  // A different connection: drop everything verified for the old one, and put its draft aside.
  const previousConnection = useRef(connectionId);
  useEffect(() => {
    const previous = previousConnection.current;
    previousConnection.current = connectionId;
    // The state still holds the old connection's channel and body in this commit.
    if (previous && previous !== connectionId)
      stashDraft(
        previous,
        channelId,
        body,
        scopeFor(previous, channelId),
        attemptFor(previous, channelId),
        noteFor(previous, channelId)
      );
    generation.current += 1;
    cancelRecovery();
    recoveringFrom.current = null;
    endLeftToSave.current = null;
    setAwaitingSave(null);
    recovery.current.budget = { attempts: [], all: [] };
    lastFrame.current = null;
    pendingLoss.current = null;
    setSnapshot(null);
    setMessages([]);
    setMessagesLoaded(false);
    setLabels(null);
    setPeople(null);
    setBacklog(undefined);
    setCapabilities(null);
    setLivePageSize(HISTORY_PAGE_SIZE);
    resetWindow();
    setChannelId('');
    setTeamId('');
    setBody('');
    setAttachments([]);
    setReferences([]);
    setRuns([]);
    setContextChannels([]);
    closeSignIn();
    dismissError();
    setRefreshError('');
    setRefreshErrorCode(null);
    setReverifying(false);
    setLastVerified(null);
    setJoinStatus(null);
    resetSurfaces('connection-changed');
    currentScopeFrame.current = null;
    restoredDraft.current = null;
    selectedDraft.current = null;
    restoredView.current = null;
    awaitingRestoredChannel.current = null;
    setRestoring(null);

    // Coming back to a connection this app session had verified (Q4-04): its remembered view is
    // drawn at once — dimmed and inert, as while re-verifying — on the channel it was on, with the
    // details pane the person left open, until the fresh view replaces it. Presentation only, and
    // only for a connection the daemon calls connected: anything else is about to be shown as it
    // is (offline, can't connect), and a remembered view would only flash before it.
    if (!keepLastVerifiedView || !connectionId) return;
    const kept = rememberedView(connectionId);
    if (!kept) return;
    const record = connectionsRef.current.find((item) => item.id === connectionId);
    const channel = kept.snapshot.channels.find((item) => item.id === kept.channelId);
    if (record?.status !== 'connected' || isMembershipEnded(record) || !channel) {
      forgetRememberedView(connectionId);
      return;
    }
    restoredView.current = { connectionId, channelId: kept.channelId, view: kept };
    awaitingRestoredChannel.current = connectionId;
    setLastVerified(kept);
    setTeamId(channel.team_id);
    setChannelId(kept.channelId);
    setRestoring(kept.channelId);
    const pane = rememberedPaneIntent(connectionId);
    if (pane) reopenPaneRef.current?.(pane);
  }, [connectionId]); // eslint-disable-line react-hooks/exhaustive-deps -- runs per connection only; every callee is stable
  // A different channel: leave any history page, and put the old channel's draft aside. A
  // selection has already put it aside and cleared it; this catches a channel that moved under
  // the person (their team's snapshot changed), whose body is still the old channel's here.
  // A selection that put the new channel's own draft back (Q4-05) has a body that is the NEW
  // channel's: it is neither put aside under the old channel nor cleared. Any other arrival on a
  // channel puts its draft back here, under the same rule, rather than when its first frame lands.
  const previousChannel = useRef({ connectionId, channelId });
  useEffect(() => {
    const previous = previousChannel.current;
    previousChannel.current = { connectionId, channelId };
    const selected = selectedDraft.current;
    selectedDraft.current = null;
    const keptBySelection =
      selected !== null &&
      selected.connectionId === connectionId &&
      selected.channelId === channelId;
    const pending = restoredDraft.current;
    if (pending && (pending.connectionId !== connectionId || pending.channelId !== channelId))
      restoredDraft.current = null;
    if (
      !keptBySelection &&
      previous.connectionId === connectionId &&
      previous.channelId !== channelId
    )
      stashDraft(
        connectionId,
        previous.channelId,
        body,
        scopeFor(connectionId, previous.channelId),
        attemptFor(connectionId, previous.channelId),
        noteFor(connectionId, previous.channelId)
      );
    historyPage.current = null;
    setHistoryBefore(null);
    setHistoryPageSize(null);
    resetWindow();
    setMessagesLoaded(false);
    setPeople(null);
    setBacklog(undefined);
    setLivePageSize(HISTORY_PAGE_SIZE);
    if (!keptBySelection) {
      setBody('');
      putDraftBack(connectionId, channelId);
    }
    setAttachments([]);
    setReferences([]);
    setContextChannels([]);
    resetSurfaces('channel-changed');
  }, [channelId]); // eslint-disable-line react-hooks/exhaustive-deps -- runs per channel only; every callee is stable

  // The daemon now calls the selected connection connected — a connect from a terminal, or a
  // host's bootstrap — while an observation error is still on show: observe again at once, rather
  // than leave the person to find Retry. Never for a membership the workspace ended.
  const savedRecord = connections.find((item) => item.id === connectionId);
  const savedStatus = savedRecord?.status;
  const savedEnded = isMembershipEnded(savedRecord);
  const statusSeen = useRef<{ connectionId: string; status: string | undefined }>({
    connectionId: '',
    status: undefined,
  });
  useEffect(() => {
    const seen = statusSeen.current;
    statusSeen.current = { connectionId, status: savedStatus };
    if (
      seen.connectionId !== connectionId ||
      seen.status === undefined ||
      seen.status === 'connected' ||
      savedStatus !== 'connected' ||
      savedEnded ||
      !refreshErrorRef.current
    )
      return;
    cancelRecovery();
    setRefreshError('');
    setRefreshErrorCode(null);
    setObservationRevision((revision) => revision + 1);
  }, [connectionId, savedStatus, savedEnded, cancelRecovery]);

  useEffect(() => {
    if (!connectionId) return;
    // The remembered channel is selected in this same commit (Q4-04): observe it, in the next
    // render, rather than the workspace alone now and the channel a moment later. Once only.
    if (!channelId && awaitingRestoredChannel.current === connectionId) {
      awaitingRestoredChannel.current = null;
      return;
    }
    awaitingRestoredChannel.current = null;
    // Whatever started this observation, it is the re-observation a pending wait was for.
    cancelRecovery();
    const controller = new AbortController();
    observer.current = controller;
    const current = ++generation.current;
    const active = () => !controller.signal.aborted && current === generation.current;
    let cursor: string | null = null;
    let immediateReconnects = 0;

    /**
     * The selected channel is gone for this person: close it, and its draft, and say so. `named`
     * is its `#name` from the last view that still had it; `reason` is why, as far as a fresh view
     * proved it (`channelLossReason`). Returns the sentence it reported, and whether it said the
     * draft's other contents went.
     */
    const loseChannel = (named: string | null, reason: ChannelLossReason) => {
      const hadContent = draftHasContent.current;
      // The words the person wrote for it are theirs: offered once, for copying, in a note of
      // their own (QA M10). Never put back into a composer.
      const words = selection.current.body.trim()
        ? selection.current.body
        : (stashedDraft(connectionId, channelId)?.body ?? '');
      offerLostDraft(connectionId, named, words);
      // No draft kept for a channel the person can no longer see may ever come back into it,
      // and no view kept across leaving Crew may draw it again (Q4-04).
      forgetStashedDraft(connectionId, channelId);
      forgetRememberedView(connectionId);
      restoredDraft.current = null;
      historyPage.current = null;
      setMessages([]);
      setMessagesLoaded(false);
      setBody('');
      setAttachments([]);
      setReferences([]);
      setContextChannels([]);
      setHistoryBefore(null);
      resetWindow();
      setPeople(null);
      setBacklog(undefined);
      resetSurfaces('channel-revoked');
      setChannelId('');
      const lostText = channelLossText(reason, named);
      // The words are in the note above the message box; anything else the draft held (files,
      // server paths) is gone, as the bar says when there were no words to offer.
      const draftDiscarded = hadContent && !words.trim();
      const shown = draftDiscarded ? `${lostText} ${crewObservationCopy.draftDiscarded}` : lostText;
      reportError(shown, 'observer', CHANNEL_LOST_ERROR_CODE);
      return { shown, draftDiscarded };
    };

    /**
     * The observation ended, by a terminal frame or a failure. A recoverable end on a connection
     * the daemon calls connected is observed again by itself — the draft kept, no error shown —
     * until the attempts run out. An end a dropped connection explains, on a connection believed
     * connected, goes to the controller, which reloads the record and may observe it again quietly
     * (Q2-01); it never connects. Anything else, and running out, is shown in plain words.
     */
    const ended = (code: string | undefined, text: string, ownFailure = false) => {
      generation.current += 1;
      // SECURITY-SENSITIVE (human review): every end clears cached room content (the daemon's
      // terminal frames say `clear: true`), so the view kept across leaving Crew goes with it,
      // whatever happens next (Q4-04). A fresh verified view writes it again.
      forgetRememberedView(connectionId);
      const status = connectionsRef.current.find((item) => item.id === connectionId)?.status;
      const recoverable = isRecoverableObservationCode(code);
      const lost = onConnectionLostRef.current;
      // Only a connection this app session had working is taken for dropped: a restart's first
      // list, or a computer still waiting to be let in, is shown as it is.
      const believedConnected =
        verifiedHere(connectionId) &&
        (status === 'connected' || recoveringFrom.current === connectionId);
      // SECURITY-SENSITIVE (human review). This window's own save of the connection is on its way
      // (T3-UI-15): the daemon drops the bridge, saves and connects again inside it, so an end a
      // reconnect explains is the save's, and the save's own list read and refresh settle it
      // (`saveSettled`). Nothing verified stays on screen and nothing is decided: no loss, no
      // error, no dialog closed. An answer about access or the person (`mayBeConnectionLoss`
      // false) is not the save's, and is shown below.
      if (
        !ownFailure &&
        verifiedHere(connectionId) &&
        mayBeConnectionLoss(code) &&
        connectionSavingRef.current?.(connectionId) === true
      ) {
        leaveEndToSave(connectionId);
        clearProtectedState('refresh');
        setRefreshError('');
        setRefreshErrorCode(null);
        setReverifying(true);
        return;
      }
      if (
        lost &&
        believedConnected &&
        !ownFailure &&
        mayBeConnectionLoss(code) &&
        !(recoverable && status === 'connected')
      ) {
        // Nothing verified stays on screen, as through a refresh; the draft stays, unsendable
        // until the next verified view checks it. No error yet: the controller decides.
        cancelRecovery();
        recoveringFrom.current = null;
        clearProtectedState('refresh');
        setRefreshError('');
        setRefreshErrorCode(null);
        setReverifying(true);
        lost(connectionId, { code, text });
        return;
      }
      if (recoverable && status === 'connected') {
        if (code === 'channel_access_changed' && channelId) {
          // The daemon checked the selected channel against a fresh snapshot and it was gone:
          // observing it again would only end the same way. Close it and observe the workspace.
          // That snapshot stayed in the daemon, so why it went is not known yet: the sentence is
          // one that is true either way, until the workspace's next view says (G7).
          const named = namesFor(connectionId, channelId).channel;
          const before =
            lastFrame.current?.connectionId === connectionId ? lastFrame.current.snapshot : null;
          clearProtectedState('channel-revoked');
          const lost = loseChannel(named, 'unknown');
          pendingLoss.current = { connectionId, channelId, named, before, ...lost };
          setReverifying(true);
          return;
        }
        const delay = takeRecoveryDelay(recovery.current.budget, Date.now());
        if (delay !== null) {
          recoveringFrom.current = connectionId;
          // `clear: true`: nothing verified stays on screen. The pane survives, as through a
          // refresh; the draft stays, and cannot be sent until the next view verifies it.
          clearProtectedState('refresh');
          setRefreshError('');
          setRefreshErrorCode(null);
          setReverifying(true);
          scheduleReobservation(delay);
          return;
        }
        observationFailure(
          crewObservationCopy.updatesStopped(namesFor(connectionId, channelId).workspace),
          code
        );
        return;
      }
      observationFailure(text, code);
    };

    void (async () => {
      while (active()) {
        const started = Date.now();
        const outcome = await observeCrew(
          connectionId,
          channelId || undefined,
          cursor,
          controller.signal,
          (frame) => {
            if (!active()) return;
            if (frame.type === 'state') {
              if (frame.connection_id !== connectionId)
                throw new Error(crewObservationCopy.wrongConnection);
              // SECURITY-SENSITIVE (human review): the draft is cleared before this view is shown
              // when what it was written under changed materially. A workspace policy epoch moving
              // on its own is not such a change (see `DraftScope`).
              // A draft put back as this channel was selected (Q4-05) was checked against the
              // view current then; its channel's first frame checks it again, as a draft that
              // waited for this frame would have been.
              const putBack = restoredDraft.current;
              if (putBack?.connectionId === connectionId && putBack.channelId === channelId)
                restoredDraft.current = null;
              if (
                draftScopeChanged(
                  verifiedScope.current,
                  frame,
                  channelId,
                  selectedSources.current
                ) ||
                (putBack?.connectionId === connectionId &&
                  putBack.channelId === channelId &&
                  draftScopeChanged(putBack.scope, frame, channelId, []))
              ) {
                const hadContent = draftHasContent.current;
                clearDraft();
                forgetConnectionDrafts(connectionId);
                forgetLostDrafts(connectionId);
                if (hadContent) reportError(crewObservationCopy.scopeChanged, 'observer');
              }
              // The view drawn from before leaving Crew (Q4-04) may stay only while nothing it
              // was verified under moved: otherwise it goes now, and so does what was kept.
              const restored = restoredView.current;
              if (restored?.connectionId === connectionId) {
                restoredView.current = null;
                if (
                  rememberedViewMoved(
                    restored.view,
                    {
                      snapshot: frame.snapshot,
                      observedPrivacy: {
                        mode: frame.connection_mode,
                        institutionId: frame.connection_institution_id ?? null,
                        policyEpoch: frame.connection_policy_epoch,
                      },
                    },
                    restored.channelId
                  )
                ) {
                  forgetRememberedView(connectionId);
                  setLastVerified(null);
                  setRestoring(null);
                }
              }
              verifiedScope.current = draftScope(frame, channelId, selectedSources.current);
              currentScopeFrame.current = frame;
              const revoked =
                Boolean(channelId) &&
                !frame.snapshot.channels.some((item) => item.id === channelId);
              // SECURITY-SENSITIVE (human review): a kept draft never outlives its channel —
              // one this view no longer offers is forgotten — and comes back only into its own
              // channel, only into an empty composer, and only when nothing it was written under
              // moved since (`draftScopeChanged` against the kept scope). The body only.
              const readable = new Set(frame.snapshot.channels.map((item) => item.id));
              // A channel that went while its words were kept aside: offer them, as a lost
              // channel's are (QA M10), named from the view that still had it.
              for (const lost of forgetConnectionDrafts(connectionId, (id) => readable.has(id)))
                offerLostDraft(
                  connectionId,
                  namesFor(connectionId, lost.channelId).channel,
                  lost.body
                );
              const kept =
                channelId && !revoked ? takeStashedDraft(connectionId, channelId) : undefined;
              if (
                kept &&
                !draftHasContent.current &&
                kept.scope.connectionId === frame.connection_id &&
                !draftScopeChanged(kept.scope, frame, channelId, [])
              ) {
                restoreBody(connectionId, channelId, kept.body, kept.attempt);
                tellNote(connectionId, channelId, kept.note);
                draftHasContent.current = true;
              }
              // Named from the last view that still had it: this one no longer does. Why it went is
              // read against that view too, for its team and whether it was archived (G7).
              const revokedName = revoked ? namesFor(connectionId, channelId).channel : null;
              const previousView =
                lastFrame.current?.connectionId === connectionId
                  ? lastFrame.current.snapshot
                  : null;
              const revokedReason = revoked
                ? channelLossReason(previousView, frame.snapshot, channelId)
                : 'unknown';
              // A channel closed before a view could say why: this first view of its workspace
              // since says, when it can, and the sentence on show becomes exact. Once only.
              const pending = pendingLoss.current;
              pendingLoss.current = null;
              if (
                pending?.connectionId === connectionId &&
                !frame.snapshot.channels.some((item) => item.id === pending.channelId)
              ) {
                const reason = channelLossReason(pending.before, frame.snapshot, pending.channelId);
                if (reason !== 'unknown') {
                  const text = channelLossText(reason, pending.named);
                  replaceErrorRef.current?.(
                    pending.shown,
                    CHANNEL_LOST_ERROR_CODE,
                    pending.draftDiscarded ? `${text} ${crewObservationCopy.draftDiscarded}` : text
                  );
                }
              }
              lastFrame.current = { connectionId, snapshot: frame.snapshot };
              recovery.current.budget.attempts = [];
              recoveringFrom.current = null;
              // A verified view answers an end left to a save (T3-UI-15): nothing is left to it.
              if (endLeftToSave.current?.connectionId === connectionId)
                endLeftToSave.current = null;
              setAwaitingSave((current) => (current === connectionId ? null : current));
              noteConnectionVerified(connectionId);
              setVerifiedViews((count) => count + 1);
              setReverifying(false);
              setObservedPrivacy({
                connectionId,
                mode: frame.connection_mode,
                institutionId: frame.connection_institution_id ?? null,
                policyEpoch: frame.connection_policy_epoch,
              });
              setConnections((items) =>
                items.map((item) =>
                  item.id === connectionId
                    ? {
                        ...item,
                        mode: frame.connection_mode,
                        institution_id: frame.connection_institution_id ?? null,
                        policy_epoch: frame.connection_policy_epoch,
                      }
                    : item
                )
              );
              setSnapshot(frame.snapshot);
              setLabels(frameLabels(frame));
              const frameCapabilities = frame.capabilities?.length ? frame.capabilities : null;
              setCapabilities((previous) =>
                sameList(previous, frameCapabilities) ? previous : frameCapabilities
              );
              setRuns(frame.runs);
              setRefreshError('');
              setRefreshErrorCode(null);
              onVerifiedFrame(connectionId);
              setTeamId((old) =>
                teamForView(frame.snapshot, old, channelId, rememberedLastChannel(connectionId))
              );
              if (revoked) {
                controller.abort();
                generation.current += 1;
                loseChannel(revokedName, revokedReason);
              }
            } else if (frame.type === 'messages' && frame.channel_id === channelId) {
              cursor = frame.cursor ?? null;
              const pageSize = frame.page_size;
              // Exact only on a reset. A reconnected observer restarts at the full page, but the
              // tail it extends was loaded at the smaller size, so keep the smallest since then.
              if (pageSize !== undefined)
                setLivePageSize((previous) =>
                  frame.reset ? pageSize : Math.min(previous, pageSize)
                );
              if (historyPage.current !== null) return;
              // A reset opens the live tail afresh: the window is its page again. Unless a newer
              // page has just brought the window back to the tail (MSG2-N2): the opening page then
              // joins the window, when it follows on from it. One that shares no message with the
              // window left a gap between them, and replaces it as any reset does.
              const rejoin =
                frame.reset &&
                rejoiningTail.current &&
                joinsWindow(messagesNow.current, frame.messages);
              if (frame.reset) rejoiningTail.current = false;
              if (frame.reset && !rejoin) {
                windowLimit.current = HISTORY_PAGE_SIZE;
                setChannelStart(undefined);
              }
              const limit = Math.max(HISTORY_PAGE_SIZE, windowLimit.current);
              setMessages((previous) => {
                const next = frame.reset && !rejoin ? [] : [...previous];
                for (const message of frame.messages) {
                  const index = next.findIndex((old) => old.id === message.id);
                  if (index < 0) next.push(message);
                  else next[index] = message;
                }
                // Older pages added above the tail stay while the window has room (QA M6). What
                // gives way at the top takes the channel's start with it (`reachesStart`).
                return next.length > limit ? next.slice(-limit) : next;
              });
              const framePeople = frame.people;
              setPeople((previous) =>
                mergePeople(frame.reset && !rejoin ? null : previous, framePeople)
              );
              // `remaining` counts down the page this frame came from; the page a reset opens is
              // the channel's backlog, so its last frame (`0`) is the end of the opening.
              const remaining = frame.remaining;
              if (remaining === 0) setBacklog(true);
              else if (remaining !== undefined && frame.reset) setBacklog(false);
              setMessagesLoaded(true);
            } else if (frame.type === 'reconnect') {
              cursor = frame.cursor ?? null;
            } else if (frame.type === 'error') {
              // The daemon's own sentence is never shown: it is the same jargon for every end.
              const code = typeof frame.code === 'string' ? frame.code : undefined;
              ended(
                code,
                observationFrameText(code, namesFor(connectionId, channelId), {
                  verifiedHere: verifiedHere(connectionId),
                })
              );
            }
          }
        );
        if (outcome !== 'reconnect' || !active()) return;
        immediateReconnects = Date.now() - started < 1000 ? immediateReconnects + 1 : 0;
        if (immediateReconnects >= 3) throw new Error(crewObservationCopy.repeatedlyEnded);
      }
    })().catch((failure: unknown) => {
      if (!active()) return;
      const code = observationFailureCode(failure);
      // A sentence this observer wrote itself (frames for another workspace, an observer that
      // keeps ending) is its own finding about the stream, never a dropped connection.
      const own = failure instanceof Error && OWN_FAILURES.includes(failure.message);
      ended(
        code,
        own
          ? (failure as Error).message
          : observationFrameText(code, namesFor(connectionId, channelId), {
              verifiedHere: verifiedHere(connectionId),
            }),
        own
      );
    });
    return () => {
      controller.abort();
      observer.current?.abort();
      observer.current = null;
      generation.current += 1;
    };
  }, [
    connectionId,
    channelId,
    observationRevision,
    observationFailure,
    cancelRecovery,
    scheduleReobservation,
    leaveEndToSave,
    clearProtectedState,
    namesFor,
    verifiedHere,
    clearDraft,
    restoreBody,
    tellNote,
    offerLostDraft,
    forgetLostDrafts,
    resetWindow,
    generation,
    selectedSources,
    reportError,
    resetSurfaces,
    onVerifiedFrame,
    setConnections,
    setTeamId,
    setChannelId,
    setBody,
    setAttachments,
    setReferences,
    setContextChannels,
  ]);

  // A page of the window (QA M6): the one before its first message, added above it, or the one
  // after its last, added below it. It asks for the page size the observer settled on, and halves it
  // while the broker answers `response_too_large`. The window keeps at most `MESSAGE_WINDOW_MAX`:
  // past that the far end gives way, and a window whose newest end gave way no longer reaches the
  // live tail (`historyBefore` names the first message after it, and live frames wait). A newer
  // page that comes back short has reached the tail: the window goes back to it. A failure that
  // says nothing about access leaves the window as it is, with the error in the connection bar;
  // any other clears the view.
  useEffect(() => {
    if (pageRequest === null || !connectionId || !channelId) return;
    if (pageRequest.id <= answeredPage.current) return;
    const { direction, id: requestId } = pageRequest;
    const list = messagesNow.current;
    const anchor = direction === 'older' ? list[0]?.sequence : list[list.length - 1]?.sequence;
    if (!anchor) return;
    const controller = new AbortController();
    const current = generation.current;
    const fresh = () => !controller.signal.aborted && current === generation.current;
    setHistoryLoading(direction);
    void (async () => {
      let limit = Math.max(1, Math.min(livePageSizeRef.current, HISTORY_PAGE_SIZE));
      for (;;) {
        try {
          const page = await crewRequest<{
            messages: CrewMessage[];
            cursor: string | null;
            people?: unknown;
          }>(
            connectionId,
            'messages.history',
            direction === 'older'
              ? { channel_id: channelId, limit, latest: true, before: anchor }
              : { channel_id: channelId, limit, after: anchor },
            false,
            controller.signal
          );
          if (!fresh()) return;
          answeredPage.current = requestId;
          const pagePeople = validatedPeople(page.people);
          const onScreen = messagesNow.current;
          const known = new Set(onScreen.map((message) => message.id));
          const added = page.messages.filter((message) => !known.has(message.id));
          setPeople((previous) => mergePeople(previous, pagePeople));
          setHistoryLoading(null);
          if (direction === 'older') {
            const merged = [...added, ...onScreen];
            if (page.messages.length < limit) setChannelStart(merged[0]?.id);
            if (merged.length <= MESSAGE_WINDOW_MAX) {
              // The live tail now grows under the pages added above it, up to the bound.
              windowLimit.current = MESSAGE_WINDOW_MAX;
              setMessages(merged);
              return;
            }
            // Full: the newest end gives way, and the window no longer reaches the live tail.
            const kept = merged.slice(0, MESSAGE_WINDOW_MAX);
            const boundary = merged[MESSAGE_WINDOW_MAX].sequence;
            historyPage.current = boundary;
            setHistoryBefore(boundary);
            setHistoryPageSize(limit);
            setMessages(kept);
            return;
          }
          // Newer: a short page has reached the live tail. It is added below like any other, so
          // reading goes on at its first message, and the window follows the tail from here: the
          // observer starts again and its opening page joins the window (`rejoiningTail`). Putting
          // the newest page in place of the window instead skipped whatever lay between the two
          // (MSG2-N2: the reader at message 600 landed on 670).
          if (page.messages.length < limit) {
            const merged = [...onScreen, ...added];
            historyPage.current = null;
            setHistoryBefore(null);
            setHistoryPageSize(null);
            windowLimit.current = MESSAGE_WINDOW_MAX;
            setMessages(merged.slice(-MESSAGE_WINDOW_MAX));
            rejoiningTail.current = true;
            setPageRequest(null);
            setObservationRevision((revision) => revision + 1);
            return;
          }
          // A full page: its last message is where the next one starts, so it marks the window's
          // end and is fetched again with it. What gives way at the top takes the channel's start
          // with it (`reachesStart`).
          const last = page.messages[page.messages.length - 1];
          const next = added.filter((message) => message.id !== last.id);
          const boundary = last.sequence;
          const merged = [...onScreen, ...next];
          historyPage.current = boundary;
          setHistoryBefore(boundary);
          setMessages(merged.slice(-MESSAGE_WINDOW_MAX));
          return;
        } catch (failure: unknown) {
          if (!fresh()) return;
          if (crewBrokerCode(failure) === 'response_too_large' && limit > 1) {
            limit = Math.max(1, Math.floor(limit / 2));
            continue;
          }
          answeredPage.current = requestId;
          setHistoryLoading(null);
          if (isLocalHistoryFailure(failure)) {
            const detail = failure instanceof Error ? failure.message : '';
            reportError(
              detail
                ? `${crewObservationCopy.historyFailed} ${detail}`
                : crewObservationCopy.historyFailed,
              'observer',
              failureCode(failure)
            );
            return;
          }
          observer.current?.abort();
          generation.current += 1;
          observationFailure(crewObservationCopy.historyFailed, observationFailureCode(failure));
          return;
        }
      }
    })();
    return () => {
      controller.abort();
      setHistoryLoading(null);
    };
  }, [
    pageRequest,
    connectionId,
    channelId,
    observationFailure,
    reportError,
    resetWindow,
    generation,
  ]);
  const loadOlder = useCallback(() => {
    pageRequestIds.current += 1;
    setPageRequest({ id: pageRequestIds.current, direction: 'older' });
  }, []);
  const loadNewer = useCallback(() => {
    pageRequestIds.current += 1;
    setPageRequest({ id: pageRequestIds.current, direction: 'newer' });
  }, []);

  // Presentation only: remember the last verified view so a re-verification can keep drawing it,
  // and so can coming back to Crew (`viewMemory`, Q4-04). A list is taken for the channel's only
  // once it has loaded and every message in it is that channel's: when the channel moves by
  // itself, the old channel's list is still in state for a render. Only a loaded live tail is
  // kept across leaving Crew, never an older page.
  useEffect(() => {
    if (!keepLastVerifiedView || !snapshot || observedPrivacy?.connectionId !== connectionId)
      return;
    const ours = allInChannel(messages, channelId);
    const view: VerifiedView = {
      connectionId,
      snapshot,
      observedPrivacy,
      runs,
      labels,
      teamId,
      channelId,
      messages: [],
      people: null,
    };
    const liveTail =
      Boolean(channelId) && messagesLoaded && ours && historyBefore === null && backlog !== false;
    // The live tail's last page only: older pages added above it (QA M6) are not kept across
    // leaving Crew, so what is kept stays as bounded as it was.
    rememberVerifiedView(
      view,
      liveTail ? { messages: messages.slice(-HISTORY_PAGE_SIZE), people } : null
    );
    setLastVerified((previous) => {
      const current = (messagesLoaded || !channelId) && ours;
      const same = previous?.connectionId === connectionId && previous.channelId === channelId;
      return {
        ...view,
        messages: current ? messages : same ? previous.messages : [],
        people: current ? people : same ? (previous.people ?? null) : null,
      };
    });
  }, [
    keepLastVerifiedView,
    connectionId,
    teamId,
    channelId,
    snapshot,
    observedPrivacy,
    runs,
    labels,
    people,
    messages,
    messagesLoaded,
    historyBefore,
    backlog,
  ]);

  // The remembered view (Q4-04) gives way once its channel's fresh opening page is in — or at once
  // when the channel changed — so the fresh view replaces it whole, with no skeleton between.
  useEffect(() => {
    if (restoring === null) return;
    if (restoring !== channelId || (messagesLoaded && historyBefore === null && backlog !== false))
      setRestoring(null);
  }, [restoring, channelId, messagesLoaded, historyBefore, backlog]);
  // …or a while after a fresh verified frame arrived without that page: a stalled stream.
  const freshView = snapshot !== null && observedPrivacy?.connectionId === connectionId;
  useEffect(() => {
    if (restoring === null || !freshView) return;
    const timer = setTimeout(() => setRestoring(null), RESTORED_VIEW_SETTLE_MS);
    return () => clearTimeout(timer);
  }, [restoring, freshView]);

  return {
    snapshot,
    observedPrivacy,
    runs,
    messages,
    setMessages,
    messagesLoaded,
    setMessagesLoaded,
    historyBefore,
    setHistoryBefore,
    historyPage,
    labels,
    backlogComplete: backlog,
    pageSize: historyBefore !== null ? (historyPageSize ?? HISTORY_PAGE_SIZE) : livePageSize,
    reachesStart,
    historyLoading,
    loadOlder,
    loadNewer,
    people,
    capabilities,
    refreshError,
    refreshErrorCode,
    reverifying,
    awaitingSave: awaitingSave !== null && awaitingSave === connectionId,
    verifiedViews,
    lastVerified,
    setSnapshot,
    refresh,
    stopObserving,
    restartObservation,
    clearProtectedState: clearProtectedView,
    observationFailure,
    stashDraft: stashCurrentDraft,
    restoreDraft,
    restoring,
    lostDrafts,
    dismissLostDraft,
    leaveEndToSave,
    saveSettled,
  };
}
