import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import {
  findSessionAccess,
  grantDestinationLabel,
  sessionGrantState,
  type CrewSessionGrant,
} from '../api/grants';
import type { CrewPersonRead } from '../account/api';
import type * as Api from '../../../api/types.gen';
import { optionalText, wireOf } from '../api/parse';
import { CrewHttpError, crewHttp } from '../crewApi';
import { isBrowserSurface } from '../../../utils/surface';
import { identityCopy, sanitizeDisplayText } from '../identity';
import {
  CONNECT_FAILURE_CODES,
  classifyConnectFailure,
  isMembershipEnded,
} from '../state/connectFailure';
import { comesBackByItself } from '../state/crewLink';
import { accessCopy } from './copy';
import { CREW_READ_CONSENT_EVENT } from '../../toolCallCopy';
import { crewTurnRefusalOf, type CrewTurnRefusalKind } from './crewTurnRefusal';
import { changeMayConcernChat, useCrewChanged } from '../state/useCrewChanges';
import { onGrantsChanged, revocationUnconfirmed, useUnconfirmedRevokeWatch } from './useCrewGrants';

/**
 * A chat's Crew access, seen from the ordinary chat (outside the Crew view).
 *
 * The daemon already refuses every turn of a chat whose grant was revoked or ran out ("Crew run was
 * revoked; request a fresh human grant"), and it keeps refusing whatever this module says. What was
 * missing was a person-readable reason in the chat itself, so the chat can say why before the next
 * turn fails, offer the two ways forward, and show — while access is active — that the chat is
 * connected and where Revoke is. Nothing here authorizes anything: a lookup that fails renders
 * nothing and blocks nothing.
 */

export type ChatCrewAccessState =
  /** Not looked up yet, or the lookup failed: show nothing, block nothing. */
  | 'unknown'
  /** No saved Crew connection holds a grant for this chat. */
  | 'none'
  | 'active'
  /**
   * The grant is active, but the connection it was made on is disconnected: the chat's next turn
   * fails with "Crew connection is disconnected" until the person connects in Crew (Q2-08). It
   * holds nothing — connecting is all it takes — and for the extension menu it is still active.
   */
  | 'offline'
  | 'revoked'
  | 'expired'
  /**
   * A task's grant after the task: it ended with the task (T-25), which is how a task that did its
   * work ends, so it is not "revoked" and nothing went wrong (Q2-09). The chat is held all the same.
   */
  | 'finished';

/**
 * A workspace a chat without a Crew grant may read as the person (account ownership AO-12's read
 * consent). It lasts until it is taken back, so the chat shows it, with Revoke.
 */
export interface ChatPersonRead {
  connectionId: string;
  /** The workspace as this computer names the connection. */
  workspace: string;
  /** Unix seconds. */
  grantedAt: number | null;
}

/** Why a chat's workspace is down, as far as what the person can expect goes. */
export type ChatOfflineCause = 'network' | 'reconnecting' | 'sign-in' | 'other';

/** How long after the card is answered the daemon has recorded the consent it gave. */
export const READ_CONSENT_SETTLE_MS = 400;

export interface ChatCrewAccess {
  sessionId: string | null;
  state: ChatCrewAccessState;
  grant: CrewSessionGrant | null;
  /**
   * Where the chat posts: the channel's name as the person saw it when granting, else as the Crew
   * view last showed it, else "a channel in {workspace}", else "a Crew channel".
   */
  destination: string;
  /**
   * The grant's workspace as this computer can name it (the name recorded with the grant, else the
   * saved connection's), or `null`. Optional for callers that build this by hand.
   */
  workspace?: string | null;
  /**
   * Why an `offline` chat's connection is down: `network` when the network failed, `reconnecting`
   * when Crew is connecting it again by itself for any other reason. The rest wait for the person:
   * `sign-in` where a sign-in settles it, else `other` ({@link offlineCauseOf}). `null` unless
   * `state` is `offline`.
   */
  offlineCause: ChatOfflineCause | null;
  /**
   * Why an `expired` chat's access ended: `settings` when Crew's settings or the workspace's
   * policy moved since the grant (the daemon refuses its turns with "Crew settings changed since
   * access was granted", D-1), else `time`. `null` unless `state` is `expired`.
   */
  expiredBecause: 'time' | 'settings' | null;
  /** The grant was stopped on this device and the workspace has not confirmed it yet. */
  unconfirmed: boolean;
  /**
   * While `unconfirmed`: `confirming` when the grant's connection is up — the daemon asks the
   * workspace again by itself, so the note says "Confirming with the workspace…" rather than
   * telling a connected person to reconnect (F3) — else `offline`. `null` otherwise.
   */
  confirmation: 'confirming' | 'offline' | null;
  /** The daemon calls the grant's connection connected (false when there is no grant). */
  connectionUp: boolean;
  /**
   * The daemon says the workspace confirmed the grant's revoke, or itself ended the run (either
   * way nothing there honours it any more, F3).
   */
  revocationConfirmed: boolean;
  /**
   * The daemon refuses this chat's turns: hold the composer with the reason beside it. True for
   * `revoked`, `expired` and `finished`, including the moment after a revoke this window saw
   * confirmed and before the daemon's list says so.
   */
  blocksComposer: boolean;
  /**
   * The workspaces the chat may read as the person without a grant (AO-12's read consent). Only a
   * chat with no grant has any. Optional for callers that build this by hand.
   */
  reads?: readonly ChatPersonRead[];
  /** Look the grant up again now. */
  refetch(): void;
}

// ── Channel names seen in the Crew view ──────────────────────────────────────────────────────
// The grant list names a channel by ID only, and the ordinary chat has no workspace snapshot to
// read its name from. The Crew view records the labels of channels that hold grants while it shows
// them; the chat reads them back. Process memory, never persisted: a channel name is workspace
// content, and after a restart the chat names the workspace instead until Crew is opened again.

const channelLabelMemory = new Map<string, string>();
const MAX_REMEMBERED_LABELS = 200;
const labelKey = (connectionId: string, channelId: string) => `${connectionId}\n${channelId}`;

/** Record the label of each channel a grant names, as the Crew view shows it. */
export function rememberChannelLabels(
  connectionId: string,
  labels: ReadonlyMap<string, string>,
  channelIds: Iterable<string>
): void {
  for (const channelId of channelIds) {
    const label = labels.get(channelId);
    if (!label) continue;
    const key = labelKey(connectionId, channelId);
    channelLabelMemory.delete(key);
    channelLabelMemory.set(key, label);
  }
  while (channelLabelMemory.size > MAX_REMEMBERED_LABELS) {
    const oldest = channelLabelMemory.keys().next().value;
    if (oldest === undefined) break;
    channelLabelMemory.delete(oldest);
  }
}

export function rememberedChannelLabel(connectionId: string, channelId: string): string | null {
  return channelLabelMemory.get(labelKey(connectionId, channelId)) ?? null;
}

/** For tests: forget every remembered channel label. */
export function forgetChannelLabels(): void {
  channelLabelMemory.clear();
}

// ── The per-chat answer, shared with controls that must not fetch on their own ──────────────
// The model picker reads this so a chat with Crew access says up front that its model is fixed
// (`SwitchModelModal`). It only ever reads what the chat's own lookup published.

type Listener = () => void;
const published = new Map<string, { token: object; state: ChatCrewAccessState }>();

/**
 * What a reader is told: whether the grant stands, not how the bar words it. An offline chat's
 * grant is still active, so it is published as active.
 */
function publishedState(state: ChatCrewAccessState): ChatCrewAccessState {
  return state === 'offline' ? 'active' : state;
}
const listeners = new Set<Listener>();

function publish(sessionId: string, token: object, state: ChatCrewAccessState | null) {
  const current = published.get(sessionId);
  if (state === null) {
    if (current?.token !== token) return;
    published.delete(sessionId);
  } else {
    if (current?.token === token && current.state === state) return;
    published.set(sessionId, { token, state });
  }
  for (const listener of [...listeners]) listener();
}

function subscribe(listener: Listener) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * The Crew access state the chat for `sessionId` last looked up, or `null` when no chat for it is
 * open. Never fetches.
 */
export function useChatCrewAccessState(
  sessionId: string | null | undefined
): ChatCrewAccessState | null {
  return useSyncExternalStore(
    subscribe,
    () => (sessionId ? (published.get(sessionId)?.state ?? null) : null),
    () => null
  );
}

// ── The lookup ───────────────────────────────────────────────────────────────────────────────

interface SavedConnection {
  id: string;
  name: string;
  /** The daemon's word for the connection now (`connected`, `disconnected`), when it gave one. */
  status?: string;
  /**
   * The connection's policy epoch now. A grant made under another epoch is refused by the daemon
   * ("Crew settings changed since access was granted", D-1), whatever its list says.
   */
  policyEpoch?: number;
  /** Why it is down, in the daemon's words (`last_error`). Never shown: only classified. */
  lastError?: string;
  /** The typed reason beside `last_error`, when the daemon has one (`last_error_code`). */
  lastErrorCode?: string;
  /** How the daemon keeps it connected. A stand-in without it keeps the older rules. */
  link?: Pick<Api.CrewLink, 'state' | 'reason'>;
}

function savedConnections(result: unknown): SavedConnection[] {
  const listed = wireOf<Api.CrewConnectionList>(result)?.connections;
  const rows: unknown[] = Array.isArray(listed) ? listed : [];
  return rows.flatMap((wire): SavedConnection[] => {
    const row = wireOf<Api.CrewConnectionView>(wire);
    if (!row) return [];
    const id = optionalText(row.id);
    if (!id) return [];
    const connection: SavedConnection = { id, name: sanitizeDisplayText(row.name) };
    const status = optionalText(row.status);
    if (status) connection.status = status;
    if (typeof row.policy_epoch === 'number' && Number.isSafeInteger(row.policy_epoch))
      connection.policyEpoch = row.policy_epoch;
    const lastError = optionalText(row.last_error);
    if (lastError) connection.lastError = lastError;
    const lastErrorCode = optionalText(row.last_error_code);
    if (lastErrorCode) connection.lastErrorCode = lastErrorCode;
    const link = wireOf<Api.CrewLink>(row.link);
    const linkState = optionalText(link?.state) as Api.CrewLinkState | undefined;
    if (linkState)
      connection.link = {
        state: linkState,
        reason: (optionalText(link?.reason) as Api.CrewLinkReason | undefined) ?? null,
      };
    return [connection];
  });
}

/** Whether the daemon says the connection `connectionId` is down (only an explicit answer). */
function isDisconnected(connections: readonly SavedConnection[], connectionId: string): boolean {
  return connections.find((item) => item.id === connectionId)?.status === 'disconnected';
}

/**
 * Why a disconnected connection is down, for the chat's offline bar (live QA round 4, Q4-06).
 *
 * The daemon's `link` decides when there is one: `network` once its first tries failed for the
 * network, `reconnecting` while it goes on for any other reason, `sign-in` where the server wants
 * a password or a code or refused sign-ins earlier, and `other` where it waits for the person
 * otherwise, so the bar keeps "until you connect".
 *
 * Without a `link`, `network` only when something says the network failed: the daemon's last answer
 * classifies as unreachable (`classifyConnectFailure`, the Crew view's own reading), or this
 * computer has no network at all (`navigator.onLine`) and the answer carries no typed reason of
 * another kind. Everything else is `other`: a connection with no last answer (a person's
 * Disconnect, a restart), a membership the workspace ended, and every sign-in, host-key or other
 * failure. The daemon's saved answer for an SSH drop is
 * its untyped message ("Crew SSH failure [ssh_eof; child_before_cleanup=exit_255]…"), which the
 * classifier reads as sign-in, as it must for a daemon without codes: a network drop is recognised
 * from it only by a typed `crew_ssh_unreachable` or by the computer being offline.
 */
export function offlineCauseOf(
  connection: Pick<SavedConnection, 'lastError' | 'lastErrorCode' | 'link'> | undefined,
  online: boolean
): ChatOfflineCause {
  if (connection?.link) {
    const { state, reason } = connection.link;
    if (state === 'needs_you' && (reason === 'sign_in_needed' || reason === 'refused_earlier'))
      return 'sign-in';
    if (!comesBackByItself(connection)) return 'other';
    return state === 'retrying' && reason === 'network' ? 'network' : 'reconnecting';
  }
  if (!connection?.lastError) return 'other';
  const code = connection.lastErrorCode;
  if (isMembershipEnded({ last_error_code: code })) return 'other';
  const failure = classifyConnectFailure(new CrewHttpError(connection.lastError, 0, code));
  if (failure.kind === 'unreachable') return 'network';
  const typed =
    code !== undefined && Object.prototype.hasOwnProperty.call(CONNECT_FAILURE_CODES, code);
  return !online && !typed ? 'network' : 'other';
}

function subscribeOnline(listener: () => void) {
  window.addEventListener('online', listener);
  window.addEventListener('offline', listener);
  return () => {
    window.removeEventListener('online', listener);
    window.removeEventListener('offline', listener);
  };
}

const readOnline = () => typeof navigator === 'undefined' || navigator.onLine !== false;

/** Whether this computer says it has a network: an answer that changes, so it is watched. */
function useOnline(): boolean {
  return useSyncExternalStore(subscribeOnline, readOnline, () => true);
}

/** A revoke this window saw land, for one grant: its chat, connection and run. */
interface SeenRevoke {
  sessionId: string;
  connectionId: string;
  runId: string;
}

/** A turn of this chat the daemon refused for its Crew access, seen live, for one grant (D-1). */
interface SeenRefusal extends SeenRevoke {
  kind: CrewTurnRefusalKind;
}

/** What the chat's last turn error says, for {@link useChatCrewAccess}. */
export interface ChatTurnErrorText {
  message?: string | null;
  technicalDetails?: string | null;
}

export interface ChatCrewAccessOptions {
  /**
   * The chat's current turn error. A Crew refusal that APPEARS while the chat is open — a turn
   * the daemon just refused because the grant stopped, or because Crew's settings moved since it
   * (D-1) — holds the chat at once and reads the grant again. One already on screen when the chat
   * opened is history: it may predate a grant made since, so it holds nothing.
   */
  turnError?: ChatTurnErrorText | null;
}

interface Lookup {
  sessionId: string;
  failed: boolean;
  connections: SavedConnection[];
  grant: CrewSessionGrant | null;
  /** This chat's read consents, from the same grant lists. */
  reads: CrewPersonRead[];
}

/**
 * Where a grant posts, as precisely as this computer can name it: the label the daemon recorded
 * when the person granted access, then the label the Crew view last showed for the channel, then
 * the workspace (the recorded name first, then the saved connection's), then "a Crew channel".
 */
export function chatDestination(
  grant: CrewSessionGrant | null,
  connections: readonly SavedConnection[] = []
): string {
  if (!grant) return accessCopy.chatDestinationUnknown;
  const recorded = sanitizeDisplayText(grantDestinationLabel(grant));
  if (recorded) return recorded;
  const remembered = rememberedChannelLabel(grant.connection_id, grant.channel_id);
  if (remembered) return remembered;
  const workspace =
    sanitizeDisplayText(grant.labels?.workspace) ||
    connections.find((connection) => connection.id === grant.connection_id)?.name;
  return workspace
    ? accessCopy.chatDestinationWorkspace(workspace)
    : accessCopy.chatDestinationUnknown;
}

const MAX_TIMER_MS = 2_147_483_647;

/**
 * How often a watched chat that holds a grant re-reads the saved connections (Q3-04): an outage
 * shows as the offline bar within this long, with no focus event needed.
 */
export const CONNECTION_WATCH_MS = 15_000;

/** Whether two reads of the saved connections say the same thing about every connection. */
function sameConnections(a: readonly SavedConnection[], b: readonly SavedConnection[]): boolean {
  return (
    a.length === b.length &&
    a.every(
      (item, index) =>
        item.id === b[index].id &&
        item.name === b[index].name &&
        item.status === b[index].status &&
        item.policyEpoch === b[index].policyEpoch &&
        item.lastError === b[index].lastError &&
        item.lastErrorCode === b[index].lastErrorCode &&
        item.link?.state === b[index].link?.state &&
        item.link?.reason === b[index].link?.reason
    )
  );
}

/**
 * Look up the Crew grant of one chat across the saved connections: when the chat opens, whenever a
 * grant changes through any Biorouter surface, when a turn ends while the chat holds a grant, and
 * when the window regains focus (a grant changed from the CLI). The one timer that flips an active
 * grant to expired fires at the moment the daemon's `expires_at` passes.
 *
 * While the chat holds a grant that stands (active or offline) and the window is visible, it also
 * re-reads the saved connections — only `GET /crew/connections`, never the grants — every
 * {@link CONNECTION_WATCH_MS}, and at once when the network comes or goes or the window becomes
 * visible again. Live QA round 3 (Q3-04) left an open, focused chat showing its live "Crew ·
 * #general" chip and Revoke for six minutes into an outage, because nothing read the connection
 * again until the window was refocused. A chat without a grant, or a hidden window, reads nothing
 * on a timer. A read that fails changes nothing: a missed read is not an outage.
 */
export function useChatCrewAccess(
  sessionId: string | null | undefined,
  options: ChatCrewAccessOptions = {}
): ChatCrewAccess {
  const id = sessionId || null;
  const [lookup, setLookup] = useState<Lookup | null>(null);
  const [nonce, setNonce] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [, setMarks] = useState(0);
  const [seenRevoke, setSeenRevoke] = useState<SeenRevoke | null>(null);
  const [seenRefusal, setSeenRefusal] = useState<SeenRefusal | null>(null);
  const shownGrant = useRef<CrewSessionGrant | null>(null);
  const token = useRef({});
  const refetch = useCallback(() => setNonce((value) => value + 1), []);

  useEffect(() => {
    // A browser opened with `biorouter serve` has no Crew (SD-8): the daemon refuses every Crew
    // route there, so nothing is asked and the chat stays 'unknown', showing and blocking
    // nothing, as the Crew view, its attention dot and the change feed do.
    if (!id || isBrowserSurface()) return;
    const controller = new AbortController();
    void (async () => {
      let next: Lookup;
      try {
        const connections = savedConnections(
          await crewHttp<unknown>('/connections', 'GET', undefined, controller.signal)
        );
        const access = connections.length
          ? await findSessionAccess(
              connections.map((connection) => connection.id),
              id,
              controller.signal
            )
          : { grant: null, reads: [] };
        next = {
          sessionId: id,
          failed: false,
          connections,
          grant: access.grant,
          reads: access.reads,
        };
      } catch {
        next = { sessionId: id, failed: true, connections: [], grant: null, reads: [] };
      }
      if (controller.signal.aborted) return;
      setNow(Date.now());
      setLookup(next);
    })();
    return () => controller.abort();
  }, [id, nonce]);

  const current = lookup && lookup.sessionId === id ? lookup : null;
  const hasConnections = Boolean(current && current.connections.length > 0);
  const hasGrant = Boolean(current?.grant);

  // A revoke of this chat's grant, from this chat's own bar or any other surface, holds the chat
  // at once: the daemon's list is read again, but until it answers the chat must not look usable,
  // and Enter must say why (live QA round 2, Q2-73). Only a revoke that stopped the grant counts —
  // a refused one leaves it active — and only for the grant shown when it landed: a grant made
  // afterwards is a new run, and a 'granted' announcement forgets it outright.
  useEffect(() => {
    if (!id) return;
    return onGrantsChanged((detail) => {
      if (detail.sessionId !== id) return;
      if (detail.change === 'revoked' || detail.change === 'unconfirmed') {
        const shown = shownGrant.current;
        if (shown && shown.connection_id === detail.connectionId)
          setSeenRevoke({ sessionId: id, connectionId: shown.connection_id, runId: shown.run_id });
      } else if (detail.change === 'granted') {
        setSeenRevoke(null);
        setSeenRefusal(null);
      }
      setMarks((value) => value + 1);
      refetch();
    });
  }, [id, refetch]);

  useEffect(() => {
    if (!id || !hasConnections) return;
    const onFocus = () => refetch();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [id, hasConnections, refetch]);

  // Crew changed somewhere (this chat's own `crew__change`, another chat, another window, the
  // terminal): read this chat's grant and read consents again (WI-15), unless every change names
  // another chat. Also before this computer has a connection, so a chat that saves the first one
  // (`crew__change setup`) shows it at once. That costs little: the window shares one poller, and
  // with no connection the read is the connection list alone.
  useCrewChanged(
    (delta) => {
      if (id && changeMayConcernChat(delta, id)) refetch();
    },
    { enabled: Boolean(id) }
  );

  useEffect(() => {
    if (!id || !hasGrant) return;
    const onTurnFinished = () => refetch();
    window.addEventListener('message-stream-finished', onTurnFinished);
    return () => window.removeEventListener('message-stream-finished', onTurnFinished);
  }, [id, hasGrant, refetch]);

  // The person allowed this chat's read consent on its card (AO-12): read again once the daemon
  // has recorded it, and once more when the turn ends, so the chat shows what it now holds.
  useEffect(() => {
    if (!id) return;
    let timer: number | undefined;
    let pending = false;
    const onConsent = (event: Event) => {
      const detail = (event as CustomEvent<{ sessionId?: unknown }>).detail;
      if (detail?.sessionId !== id) return;
      pending = true;
      window.clearTimeout(timer);
      timer = window.setTimeout(refetch, READ_CONSENT_SETTLE_MS);
    };
    const onTurnFinished = () => {
      if (!pending) return;
      pending = false;
      refetch();
    };
    window.addEventListener(CREW_READ_CONSENT_EVENT, onConsent);
    window.addEventListener('message-stream-finished', onTurnFinished);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener(CREW_READ_CONSENT_EVENT, onConsent);
      window.removeEventListener('message-stream-finished', onTurnFinished);
    };
  }, [id, refetch]);

  const grant = current?.grant ?? null;
  const grantConnectionId = grant?.connection_id ?? null;
  useEffect(() => {
    shownGrant.current = grant;
  }, [grant]);

  // A Crew refusal that appears while this chat is open is about the grant shown now (D-1): the
  // chat holds at once, and the grant is read again — the daemon records a run the workspace
  // ended as stopped. The error the chat opened with is only remembered, never acted on.
  const refusal = crewTurnRefusalOf(options.turnError);
  const refusalKind = refusal?.kind ?? null;
  const refusalKey = refusal ? `${refusal.kind}\n${refusal.message}` : null;
  const lastRefusal = useRef<{ sessionId: string | null; key: string | null } | null>(null);
  useEffect(() => {
    const previous = lastRefusal.current;
    lastRefusal.current = { sessionId: id, key: refusalKey };
    if (!id || !refusalKind || !refusalKey) return;
    if (!previous || previous.sessionId !== id || previous.key === refusalKey) return;
    const shown = shownGrant.current;
    if (shown && shown.session_id === id)
      setSeenRefusal({
        sessionId: id,
        connectionId: shown.connection_id,
        runId: shown.run_id,
        kind: refusalKind,
      });
    refetch();
  }, [id, refusalKind, refusalKey, refetch]);
  const revokedHere = Boolean(
    grant &&
    seenRevoke &&
    seenRevoke.sessionId === id &&
    seenRevoke.connectionId === grant.connection_id &&
    seenRevoke.runId === grant.run_id
  );
  const refusedHere =
    grant &&
    seenRefusal &&
    seenRefusal.sessionId === id &&
    seenRefusal.connectionId === grant.connection_id &&
    seenRefusal.runId === grant.run_id
      ? seenRefusal.kind
      : null;
  // The daemon refuses a grant made under another policy epoch than its connection's now (D-1).
  const grantConnection = grant
    ? current?.connections.find((item) => item.id === grant.connection_id)
    : undefined;
  const settingsMoved = Boolean(
    grant &&
    typeof grantConnection?.policyEpoch === 'number' &&
    grant.policy_epoch !== grantConnection.policyEpoch
  );
  const listedState = grant ? sessionGrantState(grant, now) : null;
  const grantState =
    listedState !== 'active'
      ? listedState
      : revokedHere || refusedHere === 'revoked'
        ? 'revoked'
        : refusedHere || settingsMoved
          ? 'expired'
          : listedState;
  const expiredBecause: ChatCrewAccess['expiredBecause'] =
    grantState !== 'expired'
      ? null
      : grant?.revocation === 'ended_by_workspace' ||
          refusedHere === 'settings-changed' ||
          (listedState === 'active' && settingsMoved)
        ? 'settings'
        : 'time';
  const expiresAt = grant?.expires_at;

  useEffect(() => {
    if (grantState !== 'active' || typeof expiresAt !== 'number') return;
    const wait = expiresAt * 1000 - Date.now();
    if (wait > MAX_TIMER_MS) return;
    const timer = window.setTimeout(() => setNow(Date.now()), Math.max(0, wait) + 50);
    return () => window.clearTimeout(timer);
  }, [grantState, expiresAt]);

  const unconfirmed = grantState === 'revoked' && grant ? revocationUnconfirmed(grant) : false;
  // Follow the daemon's own confirmation (F3): it asks the workspace again whenever the
  // connection comes back, which nothing in this window causes.
  useUnconfirmedRevokeWatch(Boolean(id) && unconfirmed, refetch);
  let state: ChatCrewAccessState;
  if (!id || !current || current.failed) state = 'unknown';
  else if (!grant || !grantState) state = 'none';
  else if (grantState === 'active')
    state = isDisconnected(current.connections, grant.connection_id) ? 'offline' : 'active';
  // A task's grant that stopped only on this device is still a revoke to confirm, with Retry.
  else if (grant.kind === 'task' && !unconfirmed) state = 'finished';
  else state = grantState;

  // Watch the connection while the grant stands and the chat is watched (Q3-04).
  const watching = Boolean(id) && (state === 'active' || state === 'offline');
  useEffect(() => {
    if (!id || !watching || !grantConnectionId) return;
    let timer: number | undefined;
    let reading: AbortController | null = null;
    const visible = () => document.visibilityState === 'visible';
    const read = () => {
      reading?.abort();
      const request = new AbortController();
      reading = request;
      void crewHttp<unknown>('/connections', 'GET', undefined, request.signal).then(
        (result) => {
          if (request.signal.aborted) return;
          const connections = savedConnections(result);
          // The grant's connection is gone from the list: read the grant again, as on open.
          if (!connections.some((item) => item.id === grantConnectionId)) {
            refetch();
            return;
          }
          setLookup((previous) =>
            previous &&
            previous.sessionId === id &&
            !previous.failed &&
            !sameConnections(previous.connections, connections)
              ? { ...previous, connections }
              : previous
          );
        },
        () => undefined
      );
    };
    const stop = () => {
      if (timer !== undefined) window.clearInterval(timer);
      timer = undefined;
    };
    const start = () => {
      stop();
      if (visible()) timer = window.setInterval(read, CONNECTION_WATCH_MS);
    };
    const onVisibility = () => {
      if (visible()) {
        read();
        start();
      } else {
        stop();
        reading?.abort();
      }
    };
    const onNetwork = () => {
      if (visible()) read();
    };
    start();
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('online', onNetwork);
    window.addEventListener('offline', onNetwork);
    return () => {
      stop();
      reading?.abort();
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('online', onNetwork);
      window.removeEventListener('offline', onNetwork);
    };
  }, [id, watching, grantConnectionId, refetch]);

  const shared = publishedState(state);
  useEffect(() => {
    if (!id) return;
    const owner = token.current;
    publish(id, owner, shared);
    return () => publish(id, owner, null);
  }, [id, shared]);

  const destination = useMemo(
    () => chatDestination(grant, current?.connections ?? []),
    [grant, current]
  );
  const workspace = grant
    ? sanitizeDisplayText(grant.labels?.workspace) ||
      current?.connections.find((item) => item.id === grant.connection_id)?.name ||
      null
    : null;
  const reads = useMemo<ChatPersonRead[]>(
    () =>
      current && !current.grant
        ? current.reads.map((read) => ({
            connectionId: read.connectionId,
            workspace:
              sanitizeDisplayText(
                current.connections.find((item) => item.id === read.connectionId)?.name
              ) || identityCopy.unnamedWorkspace,
            grantedAt: read.grantedAt,
          }))
        : [],
    [current]
  );
  const online = useOnline();
  const offlineCause =
    state === 'offline' && grant
      ? offlineCauseOf(
          current?.connections.find((item) => item.id === grant.connection_id),
          online
        )
      : null;

  return {
    sessionId: id,
    state,
    grant,
    destination,
    workspace,
    offlineCause,
    expiredBecause: state === 'expired' ? expiredBecause : null,
    unconfirmed,
    confirmation: unconfirmed
      ? grantConnection?.status === 'connected'
        ? 'confirming'
        : 'offline'
      : null,
    connectionUp: grantConnection?.status === 'connected',
    revocationConfirmed:
      grant?.revocation === 'confirmed' || grant?.revocation === 'ended_by_workspace',
    blocksComposer: state === 'revoked' || state === 'expired' || state === 'finished',
    reads,
    refetch,
  };
}
