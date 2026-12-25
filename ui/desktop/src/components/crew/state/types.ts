import type {
  Channel,
  CrewConnection,
  CrewContextDraft,
  CrewMessage,
  CrewMessagePeople,
  CrewRemoteAccess,
  CrewWorkspaceDeleted,
  ObservedRun,
  Snapshot,
  Team,
} from '../crewApi';
import type * as Api from '../../../api/types.gen';
import type { ConnectFailureKind } from './connectFailure';
import type { ConnectionStatusKey, CrewScreen } from './crewStatus';

/** Options a layout passes to the controller. Each defaults to off; `CrewApp` turns both on. */
export interface CrewControllerOptions {
  /**
   * Open Sign in automatically after a user-initiated connect fails with
   * `crew_ssh_auth_required`. Default: false.
   */
  autoOpenSignIn?: boolean;
  /** Keep a presentation-only copy of the last verified view during refresh. Default: false. */
  keepLastVerifiedView?: boolean;
}

/** The connection privacy the observer verified for one connection. */
export interface ObservedPrivacy {
  connectionId: string;
  mode: 'private' | 'public';
  institutionId: string | null;
  policyEpoch: number;
}

/**
 * The daemon's projected labels from an observation `state` frame (naming slice S1a), passed
 * through untouched. The validator and the typed shape belong to `crewApi.ts`; read it there.
 */
export type CrewFrameLabels = Readonly<Record<string, unknown>>;

/**
 * A presentation-only copy of the last verified view of one connection. It is never used to
 * authorize, enable or send anything; `clearProtectedState` drops it with the live state.
 */
export interface VerifiedView {
  connectionId: string;
  snapshot: Snapshot;
  observedPrivacy: ObservedPrivacy;
  runs: ObservedRun[];
  labels: CrewFrameLabels | null;
  teamId: string;
  channelId: string;
  /** The selected channel's messages when they had loaded; otherwise an earlier copy or none. */
  messages: CrewMessage[];
  /** The authors those messages' pages named, including people who have left. Display only. */
  people?: CrewMessagePeople | null;
}

/** A file already uploaded and waiting in the composer. */
export interface DraftFile {
  id: string;
  name: string;
}
/** A server path shared by reference and waiting in the composer. */
export interface DraftReference {
  id: string;
  label: string;
}
export interface CrewDraft {
  body: string;
  attachments: DraftFile[];
  references: DraftReference[];
}

/** The body the daemon accepts for `POST /crew/connections` and `PATCH /crew/connections/{id}`. */
/**
 * `POST /crew/connections` and `PATCH …/{id}`: the body the daemon's spec declares (CROSSCUT-6),
 * with the agent access level of the open-workspaces contract (OW-6) until the spec declares it.
 * `remote_access` is sent only for `full`: the daemon's default is `folder`, so a body without it
 * means folder, and a daemon before the contract never sees a field it would refuse.
 */
export type SaveConnectionInput = Api.SaveConnection & { remote_access?: CrewRemoteAccess };

/** `POST /crew/devices/prepare`: the prepared (or recovered) hosting identity. */
export type PreparedDevice = Api.PreparedDevice;

export interface LastConnectFailure {
  kind: ConnectFailureKind;
  /** The daemon's text, unchanged. */
  message: string;
  /** The daemon's typed code, when it sent one. */
  code?: string;
  /** Bounded, redacted OpenSSH output for "Copy details" only. */
  detail?: string;
  /** Biorouter found it while connecting by itself: nobody pressed Connect (`failureOnShow`). */
  background?: true;
}

/** Join status reported by `GET /crew/connections/{id}/join` (naming slice S3a). */
export type CrewJoinStatus =
  | 'invited'
  | 'approved'
  | 'code_mismatch'
  | 'not_invited'
  | 'expired'
  | 'joined'
  | 'unsupported'
  /** Account ownership (AO-9): the account may join with no code; Join claims it. */
  | 'ready'
  /** Account ownership (AO-9): the workspace removed this account; only a new invitation helps. */
  | 'removed'
  | (string & {});

/**
 * What "Open a workspace on a server" starts with (account ownership, "Desktop"): the SSH login and
 * route it looks with, when another surface already knows them (the Host dialog's name-in-use
 * answer, a version notice's Update Crew). `check` starts looking at once.
 */
export interface OpenWorkspaceRoute {
  ssh_target: string;
  port?: number | null;
  identity_file?: string | null;
  proxy_jump?: string | null;
}

export type WorkspaceSettingsTab = 'general' | 'people' | 'privacy' | 'context' | 'agent-access';
export type DetailsTab = 'about' | 'members' | 'files' | 'access';

/** Every confirmation of the spec's confirmation table that is a dialog (not an inline two-step). */
export type ConfirmIntent =
  | { action: 'make-connection-public'; connectionId: string }
  | { action: 'allow-workspace-public' }
  | { action: 'make-workspace-private' }
  | { action: 'set-institution'; institutionId: string }
  | { action: 'remove-person'; principalId: string }
  | { action: 'archive-channel'; channelId: string }
  | { action: 'delete-channel'; channelId: string }
  | { action: 'delete-team'; teamId: string }
  | { action: 'delete-workspace'; connectionId: string }
  | { action: 'remove-channel-member'; channelId: string; principalId: string }
  | { action: 'remove-connection'; connectionId: string }
  | { action: 'stop-task'; runId: string };

/** Every dialog of the spec's dialog inventory. Areas open each other's dialogs through these. */
export type DialogIntent =
  | { kind: 'join' }
  | { kind: 'host' }
  /** Open a workspace on a server (account ownership): look for the account's workspaces there. */
  | { kind: 'open-workspace'; route?: OpenWorkspaceRoute; check?: boolean }
  | { kind: 'connection-settings'; connectionId: string }
  | { kind: 'workspace-settings'; tab?: WorkspaceSettingsTab }
  | { kind: 'invite-people' }
  | { kind: 'let-in'; username: string }
  | { kind: 'create-team' }
  | { kind: 'create-channel'; teamId: string }
  | {
      kind: 'add-people';
      target: 'team' | 'channel';
      targetId: string;
      /**
       * `members`: opened by a team menu's "Members of {team}…", so the dialog is that team's
       * member list first, for everyone, with Add people one step away for whoever may add
       * (QA Q4-35). Absent: the Add people dialog.
       */
      view?: 'members';
    }
  | { kind: 'transfer-ownership'; channelId: string; successorId?: string }
  | { kind: 'rename'; target: 'team' | 'channel' | 'workspace'; targetId: string }
  | { kind: 'edit-profile' }
  | { kind: 'keys' }
  | { kind: 'share-path' }
  /**
   * An open workspace's teams and channels the person is not in, each with Join (OW-2). With a
   * team, that team's channels only.
   */
  | { kind: 'browse-channels'; teamId?: string }
  /** Sign in is tracked by `signIn`; opening this intent is the same as `openSignIn()`. */
  | { kind: 'sign-in' }
  | { kind: 'confirm'; confirm: ConfirmIntent };
export type DialogKind = DialogIntent['kind'];

/**
 * What Ask my agent opens with when the composer opens it for `@agent` (OW-10): the task's words
 * without the trigger, the whole draft they came from (cleared on success only while it is still
 * that draft), and whether to open the model picker at once (the model was blocked or missing).
 * Memory only: `rememberPaneIntent` keeps no agent intent, so task words never reach storage.
 */
export interface AgentPaneSeed {
  task: string;
  draft: string;
  pickModel?: boolean;
}

/** The one non-modal details pane has one mode at a time. */
export type PaneIntent =
  | {
      mode: 'details';
      tab?: DetailsTab;
      decision?: { action: 'archive' | 'delete'; channelId: string; expectedName: string };
    }
  | { mode: 'agent'; seed?: AgentPaneSeed }
  | { mode: 'chat-access'; sessionId?: string };
export type PaneMode = PaneIntent['mode'];

export interface CrewUi {
  dialog: DialogIntent | null;
  pane: PaneIntent | null;
}

/**
 * Where an action error came from. `errorSlotFor` renders it there while that surface is mounted,
 * otherwise in the connection bar. `connect` is a failed connect or sign-in: the surface that
 * explains its classified cause (Sign in, a trust pane, "not set up") registers for it; a cause with
 * no surface of its own (unreachable, unclassified) falls back to the bar.
 */
export type ErrorSource =
  | 'composer'
  | `pane:${PaneMode}`
  | `dialog:${DialogKind}`
  | 'connect'
  | 'observer'
  | 'global';

export interface CrewActionError {
  message: string;
  code?: string;
  source: ErrorSource;
  /**
   * The connection and channel (`postDestination`) whose composer this error belongs to: a send
   * failure answers the draft of one channel, so another channel's composer never shows it
   * (QA M5, R-4).
   */
  destination?: string;
  /**
   * The link to the workspace failed, rather than the workspace answering: stale once the
   * connection verifies again, so it is dismissed then instead of staying under "Connected".
   */
  transport?: boolean;
  /**
   * What the person was doing when it failed, where the surface words it differently: `task-start`
   * is an agent task started from the composer with `@agent` (OW-10), which the composer leads with
   * "Couldn't start your agent." rather than "Couldn't send."
   */
  action?: 'task-start';
}

/**
 * A channel's unsent words the person can no longer send (QA M10): the channel was closed to them,
 * with the words in the composer or kept aside for it. They are offered once, in a note above the
 * message box with Copy draft, and live only in that note: dismissing it drops them, and they are
 * never put back into any composer.
 */
export interface LostDraft {
  id: number;
  connectionId: string;
  /** The channel as `#name`, from the last view that still had it; null when none named it. */
  channel: string | null;
  body: string;
}

/**
 * What an error may say beyond its words: the composer it belongs to, whether it is the link's, and
 * what the person was doing (`CrewActionError.action`).
 */
export interface ErrorDetails {
  destination?: string;
  transport?: boolean;
  action?: 'task-start';
}

/**
 * A pending-action key. A control disables only while its own action, or one that conflicts, runs.
 * Known keys: `send`, `run.start`, `run.cancel`, `grant`, `connect`, `disconnect`, `sign-in`,
 * `refresh`, `connection.save`, `connection.update`, `connection.remove`, `device.prepare`, and
 * `mutate:<method>` for broker mutations.
 */
export type ActionKey =
  | 'send'
  | 'run.start'
  | 'run.cancel'
  | 'grant'
  | 'connect'
  | 'disconnect'
  | 'sign-in'
  | 'refresh'
  | `mutate:${string}`
  | (string & {});

export interface ActOptions {
  /** Keep the current error while this action runs (a manual refresh, such as Refresh channel). */
  preserveError?: boolean;
}

/** Why the controller reset the surfaces a layout may have open. */
export type SurfaceResetReason =
  | 'refresh'
  | 'protected-cleared'
  | 'channel-changed'
  | 'channel-revoked'
  | 'connection-changed'
  | 'mutated'
  | 'run-started';
export type SurfaceResetListener = (reason: SurfaceResetReason) => void;

export interface SignInState {
  open: boolean;
  reason: 'user' | 'auto' | null;
}

export interface StartOwnedRunInput {
  prompt: string;
  provider: string;
  model: string;
  /** Additional channels the agent may read. The current channel is always included first. */
  contextChannels: string[];
  deliberateRestart?: boolean;
  /**
   * Clear the composer body in the same update as a successful start, for a caller whose Task and
   * draft are one field. No layout passes it: the agent pane keeps its own Task and calls
   * `clearBodyIfEquals(seed)` after a start.
   */
  clearBody?: boolean;
  /**
   * Which surface started it, and so where a failure is told: `pane` (the default) in Ask my
   * agent's slot, `composer` in the composer's note with its own lead (`@agent`, OW-10). Never sent
   * to the daemon.
   */
  surface?: 'pane' | 'composer';
}

/**
 * `@agent` from the composer (OW-10): the task's words without the trigger, the draft they came
 * from, the model the consent line showed (started exactly as shown, never re-read at Enter) and
 * the channels it reads besides this one.
 */
export interface AskAgentInput {
  prompt: string;
  draftBody: string;
  model: { provider: string; model: string };
  contextChannels: string[];
}

/**
 * Where a task start whose outcome is unknown went (RENDERER-5): the IDs, for comparing, and the
 * names as the rest of Crew shows them, for saying. The names are sanitized display names and are
 * never an ID: an object missing from the view reads "Untitled team" or `#untitled`.
 */
export interface UnknownRunDestination {
  connectionId: string;
  teamId: string;
  channelId: string;
  /** `#slug`, as `channelName` shows it. */
  channel: string;
  /** The team's name, as `teamName` shows it. */
  team: string;
}

export interface CrewController {
  // Connections
  connections: CrewConnection[];
  connectionId: string;
  /** The saved connection merged with the privacy the observer verified for it. */
  connection: CrewConnection | null;
  /** `loading` until the first `GET /crew/connections` answers; `failed` if it never has. */
  connectionsState: 'loading' | 'loaded' | 'failed';
  selectConnection(id: string): void;
  /**
   * Read the saved connections again, in the background: the workspace menu asks as it opens, so
   * it lists what the daemon has now (MSG2-N9). A failure keeps the list. Absent: the list is read
   * only by the controller's own schedule.
   */
  reloadConnections?(): void;
  /** POST, reload the list and select the saved connection. Throws on failure. */
  saveConnection(input: SaveConnectionInput): Promise<CrewConnection>;
  /**
   * Full-body PATCH (L18) and reload the list. Throws on failure. The daemon reconnects inside
   * it, so an observation end meanwhile is left to it and observed again once it is back, never
   * decided as a lost connection (T3-UI-15).
   */
  updateConnection(id: string, input: SaveConnectionInput): Promise<CrewConnection>;
  /** DELETE and reload the list. Throws on failure. */
  removeConnection(id: string): Promise<void>;
  /**
   * The host deletes the workspace on its server for everyone (OW-5): `POST …/workspace/delete`,
   * after which the daemon has removed the connection here too, and the list is read again. Throws
   * on failure. Absent on a stand-in controller.
   */
  deleteWorkspace?(
    id: string,
    input: { workspace_id: string; expected_name: string | null }
  ): Promise<CrewWorkspaceDeleted>;
  /**
   * A context document drafted from the server's fixed probe over this connection (OW-8): `POST
   * …/context/draft`. Nothing is saved. Throws on failure. Absent on a stand-in controller.
   */
  draftWorkspaceContext?(id: string): Promise<CrewContextDraft>;
  /** Prepare or recover the hosting identity. Throws on failure. */
  prepareHostingDevice(): Promise<PreparedDevice>;
  /**
   * POST connect, reload, refresh. A failure is recorded twice: classified in `lastConnectFailure`
   * and as an error from the `connect` source. Never throws.
   */
  connect(opts?: { userInitiated?: boolean }): Promise<void>;
  /**
   * POST disconnect, stop observing and clear the protected view. Never throws. Nothing is kept
   * to remember it by: a loss of live updates never connects (`reconnecting`), and the daemon's own
   * re-dial (D-KEEPALIVE) never follows a Disconnect, wherever it was made.
   */
  disconnect(): Promise<void>;
  /**
   * The selected connection's observation ended as a dropped connection would, and Crew is reading
   * its saved record again, or observing it again quietly because the daemon still (or again)
   * holds a bridge (live QA round 2, Q2-01): status "Reconnecting…", the connecting screen. Crew
   * never connects it by itself. Absent: false.
   */
  reconnecting?: boolean;
  /**
   * Since when the daemon is connecting the selected connection again by itself, in ms since the
   * epoch, while its `link` says so: the main area then says it, with the time and Connect, rather
   * than "offline" (RES2-N5). Null or absent otherwise. A stand-in without `link` has the time of
   * the first request answered `crew_reconnecting` (W2-DMN-6).
   */
  redialSince?: number | null;
  /**
   * What is on screen came about by itself (a drop, a change the daemon made) and not from
   * something the person just did: a screen that comes up leaves the keyboard alone. Absent: false.
   */
  cameByItself?: boolean;
  lastConnectFailure: LastConnectFailure | null;
  /** Classify and record a failure a layout observed (for example sign-in ending with a code). */
  reportConnectFailure(failure: unknown): void;

  // Observation
  /** The verified snapshot only. */
  snapshot: Snapshot | null;
  /** Presentation only; cleared by `clearProtectedState`. Always null unless the option is set. */
  lastVerified: VerifiedView | null;
  observedPrivacy: ObservedPrivacy | null;
  runs: ObservedRun[];
  messages: CrewMessage[];
  /** True once the selected channel's messages (or a history page) arrived after the last reset. */
  messagesLoaded: boolean;
  /** The sequence before which a history page is shown, or null for the live tail. */
  historyBefore: string | null;
  labels: CrewFrameLabels | null;
  /**
   * Whether the live tail's opening backlog has arrived, from the observer's `remaining`: true once
   * it has, false while the daemon says more is coming, and absent when the daemon does not say
   * (an older daemon), so the timeline falls back to timing the stream.
   */
  backlogComplete?: boolean;
  /**
   * The size of a full page of what is shown: the page the observer asks the broker for on the
   * live tail, or the one an older page was loaded with. It shrinks when the broker answers
   * `response_too_large`. Absent: `HISTORY_PAGE_SIZE`.
   */
  pageSize?: number;
  /**
   * Authors the selected channel's message pages named, by principal ID, including people who have
   * left the workspace. Display only; the snapshot wins where both name someone.
   */
  people?: CrewMessagePeople | null;
  /**
   * What the connected broker says it supports (for example `unique_names_v1`). Decides only which
   * controls to offer; the broker still refuses what it does not support. Absent or null: unknown.
   */
  capabilities?: readonly string[] | null;
  refreshError: string | null;
  /**
   * The code the observation ended with, beside `refreshError`: the broker's own refusal code when
   * the daemon passed one on (`unauthorized`, `stale_cursor`…), else the daemon's
   * (`observation_refused`, `policy_changed`…). The join probe asks by it, not by the words.
   */
  refreshErrorCode?: string | null;
  /**
   * Whether observing again could help the error on show. False when the person was removed from
   * the workspace, or a computer this app session saw verified is no longer known to it (Q2-18):
   * the connection bar then offers no Retry. Absent: true.
   */
  refreshErrorRetryable?: boolean;
  /**
   * A verified view ended for a recoverable reason (a policy epoch moved, a stale cursor…) and is
   * being observed again by itself: nothing is verified, nothing is wrong yet. Status "Updating…".
   */
  reverifying?: boolean;
  /** Unchanged order: connections before observe. */
  refresh(): Promise<void>;
  /**
   * The connection bar's Retry: read the saved connections first, then connect at once, as the
   * person, when the daemon no longer calls the connection connected; otherwise `refresh()`.
   * Absent: the bar falls back to `refresh()`.
   */
  retryUpdates?(): Promise<void>;
  /** Add the page before the window's first message above it (QA M6). */
  loadOlder(): void;
  /**
   * Add the page after the window's last message below it, while the window does not reach the
   * live tail. Absent on a stand-in controller.
   */
  loadNewer?(): void;
  /** The window reaches the channel's first message (an older page came back short). */
  reachesStart?: boolean;
  /** A page being added to the window, if one is on its way. */
  historyLoading?: 'older' | 'newer' | null;
  jumpToLatest(): void;

  // Selection
  teamId: string;
  channelId: string;
  team: Team | null;
  channel: Channel | null;
  /**
   * Show `id`'s team: its remembered or first open channel. Puts the composer's body aside for the
   * channel it was written in (memory only, restored on that channel's next verified view when
   * nothing it was written under moved) and remembers the channel chosen.
   */
  selectTeam(id: string): void;
  /**
   * Show channel `id`, and its team when that differs (a channel in another team is not undone).
   * Puts the body aside and remembers the channel, as `selectTeam` does.
   */
  selectChannel(id: string): void;

  // Actions, errors, pending
  act<T>(
    source: ErrorSource,
    key: ActionKey,
    fn: () => Promise<T>,
    options?: ActOptions
  ): Promise<T | undefined>;
  error: CrewActionError | null;
  /**
   * True when the current error renders in the slot of `source`: its own surface while that
   * registered surface is mounted, otherwise the connection bar, which asks for `global` (and
   * `observer`). Exactly one slot answers true for any error.
   */
  errorSlotFor(source: ErrorSource): boolean;
  /** A surface that can show its own errors registers while mounted; returns the unregister. */
  registerErrorSlot(source: ErrorSource): () => void;
  reportError(message: string, source?: ErrorSource, code?: string, details?: ErrorDetails): void;
  dismissError(): void;
  /**
   * Dismiss `error` only if it is still the one on show: a surface letting go of the error it
   * showed never takes a newer one with it. Absent on a stand-in controller.
   */
  dismissErrorIfShown?(error: CrewActionError): void;
  isPending(key: ActionKey): boolean;
  /** The coarse view: true while any action is pending. */
  busy: boolean;
  request<T = unknown>(
    method: string,
    params?: Record<string, unknown>,
    opts?: { mutation?: boolean; signal?: AbortSignal }
  ): Promise<T>;
  /** request (as a mutation) → refresh (unless `refresh: false`) → close the dialog. Throws. */
  mutate<T = unknown>(
    method: string,
    params: Record<string, unknown>,
    opts?: { refresh?: boolean }
  ): Promise<T>;
  /** `channel.read` without a refresh (L12). Throws. */
  markRead(channelId: string, sequence: string): Promise<void>;

  // Composer (single flight and idempotency unchanged)
  draft: CrewDraft;
  setBody(body: string): void;
  addAttachment(file: DraftFile): void;
  removeAttachment(id: string): void;
  addReference(reference: DraftReference): void;
  removeReference(id: string): void;
  /** Additional context channels for Ask my agent and chat access; cleared with the draft. */
  contextChannels: string[];
  setContextChannels(ids: string[]): void;
  send(): Promise<void>;
  clearBodyIfEquals(seed: string): void;
  /**
   * Unsent words of channels the person lost access to on this connection (QA M10), offered for
   * copying in a note above the message box until dismissed. Never put back into a composer.
   * Absent on a stand-in controller.
   */
  lostDrafts?: readonly LostDraft[];
  dismissLostDraft?(id: number): void;

  // Owned runs (module-scoped unknown-outcome lock, C10)
  /**
   * Records its error under `pane:agent`, or the composer's for `surface: 'composer'`; resolves
   * true only when the start was accepted.
   */
  startOwnedRun(input: StartOwnedRunInput): Promise<boolean>;
  /**
   * Start the person's agent from the composer (`@agent`, `/agent`, `/task`; OW-10): the same
   * request as Ask my agent's, with its errors in the composer. On success the submitted words
   * leave the draft and words typed since stay. Absent on a stand-in controller, where the composer
   * opens Ask my agent instead.
   */
  askAgent?(input: AskAgentInput): Promise<boolean>;
  /** Where a start whose outcome is unknown went, while that lock holds; else null. */
  unknownRunDestination: UnknownRunDestination | null;
  inspectedPriorRun: boolean;
  setInspectedPriorRun(value: boolean): void;
  /** POST cancel, then refresh. Records its error under `global`; never throws. */
  cancelRun(runId: string): Promise<void>;

  // Chat grants (from ?sessionId)
  grantSessionId: string | null;
  /**
   * POST a read-and-post grant for a chat (default: `grantSessionId`) in the selected channel,
   * pinned to the verified privacy epochs. Does nothing without a chat. Throws; callers choose the
   * error source.
   */
  grantSession(input: { contextChannels: string[]; sessionId?: string }): Promise<void>;

  // Sign in
  signIn: SignInState;
  openSignIn(): void;
  closeSignIn(): void;
  /** Close, reload connections and refresh. Never a second POST connect. */
  onSignedIn(): void;

  // UI intents, so areas open each other's surfaces without importing each other
  ui: CrewUi;
  openDialog(intent: DialogIntent): void;
  closeDialog(): void;
  openPane(intent: PaneIntent): void;
  closePane(): void;
  /** Listen for the controller closing surfaces (refresh, lost access, a finished mutation…). */
  subscribeSurfaceReset(listener: SurfaceResetListener): () => void;

  // Join (S3a)
  joinStatus: CrewJoinStatus | null;
  /** A layout that polls `GET …/join` reports the answer for the selected connection here. */
  setJoinStatus(status: CrewJoinStatus | null): void;

  // Derived (pure functions in crewStatus.ts, exported for tests)
  status: ConnectionStatusKey | null;
  screen: CrewScreen;
  /** Null until the observer verified this connection's privacy. */
  effectivePrivacy: 'private' | 'public' | null;
  /** `host_principal_id` (S1) when present, else `actor.uid === host_uid`. */
  isHost: boolean;
}
