import { useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { Hash, Inbox, KeyRound, Server, Trash2, Users } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { CopyField } from '../../ui/copy-field';
import { EmptyState } from '../../ui/empty-state';
import {
  connectionNames,
  personFromProjection,
  personLabel,
  teamName,
  usePeopleDirectory,
  workspaceName,
} from '../identity';
import { connectErrorText } from '../channel/ConnectionBar';
import { connectionBarCopy } from '../channel/copy';
import type { Invitation, Snapshot } from '../crewApi';
import { serverLabel } from '../sidebar/sidebarView';
import { isTrustFailure, savedFailureKind, type ConnectFailureKind } from '../state/connectFailure';
import { crewObservationCopy } from '../state/copy';
import { useCrew } from '../state/CrewControllerContext';
import { comesBackByItself, waitsForApproval } from '../state/crewLink';
import { canFocus, focusIsLost, restoreFocusSoon } from '../state/focusReturn';
import type { CrewController } from '../state/types';
import { emptyCopy } from './copy';
import { useJoinContext } from './joinContext';
import { attemptTime, brokerStartCommand, sshUsername } from './joinText';
import { NameSuggestionNote } from './NameSuggestionNote';
import { SetupCard, SetupScreen, SetupMark } from './parts';
import { SetupChecklist } from './SetupChecklist';

/**
 * The main-area states outside a channel that are not a join, trust or setup problem: connecting,
 * offline, sign-in needed, no team yet and no open channel. Each says where the person is and
 * offers the one action that moves them on.
 */

/** The snapshot to draw from: the verified one, else (while re-verifying) the last verified one. */
function viewOf(crew: CrewController): Snapshot | null {
  return crew.snapshot ?? crew.lastVerified?.snapshot ?? null;
}

/**
 * The server a connection reaches, for "Connecting to {server}…" and "Sign in to {server}": the
 * person's own SSH alias for it when the daemon found one (D-ALIAS), else its host — the one
 * on-screen name for a saved connection's server (`serverLabel`, Q4-34).
 */
function useServer(): string {
  const { connection } = useCrew();
  return serverLabel(connection) || connection?.name || '';
}

/** The connection's local label: its name, or `name — server` when two share a name. */
function useConnectionLabel(): string {
  const { connection, connections } = useCrew();
  if (!connection) return '';
  return connectionNames(connections).get(connection.id) ?? connection.name;
}

/**
 * When each connection's last connect attempt started, as the connecting card saw it arrive: every
 * connect Crew shows passes through that card (the main area is `connecting` while one runs and
 * nothing verified is on screen), whoever started it — the offline card's Connect, the workspace
 * menu, a chat's "Connect in Crew". Recorded when the card mounts, so the offline card that
 * replaces it once the attempt failed already finds it. Presentation only: the offline card's
 * "Tried again at …" reads it (Q4-07), and nothing decides anything from it.
 */
const connectTriedAt = new Map<string, number>();

/** Tests only: forget every recorded attempt. */
export function resetConnectAttemptsForTests(): void {
  connectTriedAt.clear();
}

/**
 * Marks an element that only holds keyboard focus while the control that had it is gone (the
 * connecting card's title, Q4-09). `focusOnceMounted` treats focus there as unclaimed, so it still
 * moves on to the channel once it opens.
 */
const FOCUS_HOLD = 'data-crew-focus-hold';

/** The props that make an element a focus hold; spread them onto it. */
export interface FocusHoldProps<T extends HTMLElement> {
  ref: RefObject<T | null>;
  tabIndex: -1;
  className: string;
  'data-crew-focus-hold': '';
}

/**
 * A place for keyboard focus to stand while a wait replaces the control that had it (Q4-09): the
 * connecting card's title, and any screen a connect passes through on its way to the channel (the
 * main area's `checking` skeleton). Spread the result onto an element that states the wait; when it
 * mounts with focus lost (on `<body>`, or on an element that just left), focus moves to it before
 * paint, so no frame has focus on the page. Never a Tab stop and never ringed (`tabindex="-1"`,
 * `.crew-onboard-focus-hold`), and `focusOnceMounted` treats it as unclaimed, so focus still moves
 * on to the channel once it opens. It takes nothing from a control that has focus.
 */
export function useFocusHold<T extends HTMLElement>(): FocusHoldProps<T> {
  const ref = useRef<T>(null);
  useLayoutEffect(() => {
    if (focusIsLost()) ref.current?.focus();
  }, []);
  return { ref, tabIndex: -1, className: 'crew-onboard-focus-hold', [FOCUS_HOLD]: '' };
}

export function ConnectingCard() {
  const { connectionId } = useCrew();
  const server = useServer();
  // Connect unmounts itself (the offline screen, the join card's Reconnect): hold focus on this
  // card's title rather than let it fall to `<body>` for as long as the connect takes (Q4-09).
  const hold = useFocusHold<HTMLSpanElement>();

  useEffect(() => {
    if (connectionId) connectTriedAt.set(connectionId, Date.now());
  }, [connectionId]);

  return (
    <SetupScreen>
      <SetupCard
        title={<span {...hold}>{emptyCopy.connecting(server)}</span>}
        testId="crew-connecting"
      >
        <SetupMark />
      </SetupCard>
    </SetupScreen>
  );
}

/**
 * Without the daemon's `link`, the failures it keeps retrying by itself: a network failure, and an
 * SSH failure it could not classify. A sign-in, host-key or setup failure is final until a person
 * acts, so "Crew keeps trying" is never said for one (Q4-06).
 */
const RETRIED_FAILURES: readonly ConnectFailureKind[] = ['unreachable', 'ssh_failed'];

/** Where focus lands once Connect has left with the offline screen: the channel, when it opens. */
export const CONNECTED_FOCUS_TARGETS: readonly string[] = [
  '.crew-app h1 button',
  '.crew-app textarea[aria-label^="Message"]',
];

/**
 * A screen the person's own act led to (a Connect that failed, a Disconnect, a dialog that closed)
 * replaced what had focus: put it on the one thing to do here rather than leave it on the page
 * (Q2-20). A screen that came up by itself takes nothing: it replaced the composer, and the next
 * Enter of someone typing would press this button.
 */
function useFocusOnArrival(target: RefObject<HTMLElement | null>) {
  const byItself = useRef(useCrew().cameByItself === true);
  useEffect(() => {
    if (!byItself.current && focusIsLost()) target.current?.focus();
  }, [target]);
}

export function OfflineState() {
  const {
    connect,
    isPending,
    connectionId,
    lastConnectFailure,
    connection,
    isHost,
    openDialog,
    redialSince,
  } = useCrew();
  const workspace = useConnectionLabel();
  const server = useServer();
  const joinContext = useJoinContext(connectionId);
  const link = connection?.link;
  // Why it is offline, when this computer knows: the last connect's answer, else the daemon's own
  // saved code (W2-DMN-5). While Biorouter still tries by itself its `link` has the reason, and the
  // saved code may be from a try before the last.
  const cause =
    lastConnectFailure?.kind ??
    (comesBackByItself(connection) ? undefined : savedFailureKind(connection));
  const connectRef = useRef<HTMLButtonElement>(null);
  const pending = isPending('connect');
  const triedId = useId();
  // Re-read the attempt record when a connect ends with this screen still up.
  const [, noteAttempt] = useState(0);
  // After a failed connect of this connection: when it last tried, and why it failed, so a repeat
  // click that fails the same way still visibly did something (Q4-07). Read-only: the controller
  // decides nothing from it.
  const triedAt = connectionId ? (connectTriedAt.get(connectionId) ?? null) : null;
  const own = lastConnectFailure?.background ? null : lastConnectFailure;
  const tried =
    own && triedAt !== null
      ? emptyCopy.triedAgain(
          attemptTime(triedAt),
          emptyCopy.failureReason(own.kind, server || workspace)
        )
      : null;

  useFocusOnArrival(connectRef);

  // A stopped workspace server (R-7): its host gets the line that starts it; a member, whom to ask;
  // and where this computer cannot tell which it is, both. A refused key (F5): the login to check.
  const brokerStopped = cause === 'broker_not_running';
  const hosts = isHost ? true : (joinContext.hosts ?? null);
  const hostName = joinContext.hostDisplayName ?? joinContext.hostUsername ?? null;
  const folder =
    joinContext.workspaceName ?? (connection?.name && hosts ? connection.name : null) ?? null;
  const startLine = brokerStopped && hosts !== false ? brokerStartCommand(folder) : null;
  const keyRefused = cause === 'ssh_key_refused';
  // The daemon is dialling it again by itself (RES2-N5): one state for the wait, with its time.
  const redialing = typeof redialSince === 'number' && !keyRefused;
  // The first tries failed and it goes on, more and more slowly. The network says so in its own
  // words; anything else in the daemon's sentence, when that says more than the title.
  const retrying = link?.state === 'retrying' && !keyRefused;
  const unreachable = cause === 'unreachable';
  // Found by itself: the person's own Connect brings the trust screen (`deriveCrewScreen`).
  const unverified = lastConnectFailure?.background === true && isTrustFailure(cause);
  const said = connectErrorText(
    savedFailureKind(connection),
    connection?.last_error ?? '',
    server || workspace
  );
  const title = keyRefused
    ? emptyCopy.keyRefusedTitle(server || workspace)
    : redialing
      ? emptyCopy.redialTitle(workspace)
      : retrying
        ? unreachable
          ? emptyCopy.cantReachTitle(server || workspace)
          : emptyCopy.cantConnectTitle(server || workspace)
        : unverified
          ? emptyCopy.unverifiedTitle(server || workspace)
          : emptyCopy.offlineTitle(workspace);
  const description = keyRefused
    ? emptyCopy.keyRefusedBody(
        server || workspace,
        sshUsername(connection?.ssh_target) ?? joinContext.username ?? null
      )
    : redialing
      ? emptyCopy.redialBody(attemptTime(redialSince))
      : retrying
        ? unreachable
          ? emptyCopy.keepsTrying
          : [said === connectionBarCopy.cantConnect(server || workspace) ? '' : said]
              .concat(emptyCopy.keepsTryingAnyway)
              .filter(Boolean)
              .join(' ')
        : waitsForApproval(connection)
          ? emptyCopy.waitsForApprovalBody(server || workspace)
          : unverified
            ? emptyCopy.unverifiedBody
            : emptyCopy.offlineBody;
  // After the person's own try, that Crew goes on, unless the screen says so above it.
  const keepsOn = own
    ? link
      ? link.state === 'reconnecting'
      : RETRIED_FAILURES.includes(own.kind)
    : false;
  const goesOn =
    !tried || !keepsOn || brokerStopped
      ? null
      : own?.kind === 'unreachable'
        ? emptyCopy.keepsTrying
        : emptyCopy.keepsTryingAnyway;

  const actions = (
    <div className="crew-onboard-offline-actions">
      <Button
        ref={connectRef}
        type="button"
        // Not `disabled` while connecting: a disabled control drops focus to the page.
        aria-disabled={pending || undefined}
        // Focus lands back here after a failed attempt: a screen reader hears when it tried.
        aria-describedby={tried ? triedId : undefined}
        className="crew-onboard-waiting"
        onClick={(event) => {
          if (pending) return;
          const origin = event.currentTarget;
          if (connectionId) connectTriedAt.set(connectionId, Date.now());
          void connect({ userInitiated: true }).then(() => {
            // Still here (the connect failed and this screen stayed): focus stays on it, and
            // the line reports the attempt it just made.
            if (origin.isConnected) {
              noteAttempt((count) => count + 1);
              return;
            }
            // Connect left with this screen: land on the channel once it opens (Q2-20).
            restoreFocusSoon(null, CONNECTED_FOCUS_TARGETS);
            focusOnceMounted(origin, CONNECTED_FOCUS_TARGETS);
          });
        }}
      >
        {redialing ? emptyCopy.redialAction : emptyCopy.offlineAction(workspace)}
      </Button>
      {cause === 'ssh_key_refused' && connectionId ? (
        <Button
          type="button"
          variant="link"
          className="h-auto p-0 text-supporting"
          onClick={() => openDialog({ kind: 'connection-settings', connectionId })}
        >
          {emptyCopy.connectionSettings}
        </Button>
      ) : null}
      {tried ? (
        <p
          id={triedId}
          className="text-supporting text-text-muted"
          data-testid="crew-offline-tried"
        >
          {tried}
          {goesOn ? ` ${goesOn}` : null}
        </p>
      ) : null}
    </div>
  );

  // A card rather than the plain empty state: the host's start line is a command to copy.
  if (brokerStopped) {
    return (
      <SetupScreen>
        <SetupCard
          icon={Server}
          title={emptyCopy.brokerStoppedTitle(server || workspace)}
          testId="crew-broker-stopped"
        >
          <p className="text-body text-text-default">
            {hosts === true
              ? emptyCopy.brokerStoppedHost
              : hosts === false
                ? emptyCopy.brokerStoppedMember(hostName)
                : emptyCopy.brokerStoppedUnknown(workspace)}
          </p>
          {startLine ? (
            <>
              {/* One line, scrolling sideways rather than wrapping mid-path, as the Host
                  dialog's start commands do. */}
              <CopyField
                multiline
                className="crew-onboard-command"
                label={emptyCopy.brokerStartLabel}
                value={startLine}
              />
              <p className="text-supporting text-text-muted">{emptyCopy.brokerStartFolder}</p>
            </>
          ) : null}
          {actions}
        </SetupCard>
      </SetupScreen>
    );
  }

  return (
    <SetupScreen>
      <EmptyState
        icon={keyRefused ? KeyRound : Server}
        title={title}
        description={description}
        actions={actions}
      />
    </SetupScreen>
  );
}

/**
 * The host deleted the workspace (OW-5, L6): the one thing left is removing it from this
 * computer, through the same confirmation the connection bar and Connection settings use. Nothing
 * here connects, and a server that is gone on purpose gets no start line. The connection bar says
 * nothing more while this screen is up.
 */
export function WorkspaceDeletedState() {
  const { connectionId, openDialog } = useCrew();
  const workspace = useConnectionLabel();
  const removeRef = useRef<HTMLButtonElement>(null);
  useFocusOnArrival(removeRef);
  return (
    <SetupScreen>
      <EmptyState
        icon={Trash2}
        title={crewObservationCopy.workspaceDeleted(workspace)}
        description={emptyCopy.deletedBody}
        actions={
          connectionId ? (
            <Button
              ref={removeRef}
              type="button"
              variant="secondary"
              onClick={() =>
                openDialog({
                  kind: 'confirm',
                  confirm: { action: 'remove-connection', connectionId },
                })
              }
            >
              {crewObservationCopy.removeFromComputer}
            </Button>
          ) : undefined
        }
      />
    </SetupScreen>
  );
}

export function SignInNeededState() {
  const { openSignIn, signIn } = useCrew();
  const server = useServer();
  return (
    <SetupScreen>
      <EmptyState
        icon={KeyRound}
        title={emptyCopy.signInTitle(server)}
        description={emptyCopy.signInBody}
        actions={
          <Button type="button" disabled={signIn.open} onClick={openSignIn}>
            {emptyCopy.signInAction}
          </Button>
        }
      />
    </SetupScreen>
  );
}

/** The channel composer a person lands in once a team's channel opens. */
const COMPOSER_SELECTOR = 'textarea[aria-label^="Message #"]';

/** How long focus waits for the joined team's channel to open before it gives up. */
export const LANDING_FOCUS_TIMEOUT_MS = 10_000;

let stopLandingFocus: (() => void) | null = null;

/**
 * "Join {team}" unmounts itself: the invitation card is replaced by the team's channel, and focus
 * would fall to `<body>` (T-15). Once the composer mounts, put focus there, unless the person has
 * already put it somewhere themselves (then nothing moves). Returns a stop.
 */
export function focusComposerOnceMounted(origin: HTMLElement | null): () => void {
  return focusOnceMounted(origin, [COMPOSER_SELECTOR]);
}

/**
 * A control that unmounts itself as it acts (Join {team}, Connect): once the first of `selectors`
 * mounts, put focus on it, unless the person has already put focus somewhere themselves (then
 * nothing moves). Gives up after `LANDING_FOCUS_TIMEOUT_MS`. Returns a stop.
 */
export function focusOnceMounted(
  origin: HTMLElement | null,
  selectors: readonly string[]
): () => void {
  stopLandingFocus?.();
  if (typeof document === 'undefined' || typeof MutationObserver === 'undefined') return () => {};
  let stopped = false;
  const observer = new MutationObserver(() => {
    attempt();
  });
  const timer = setTimeout(() => stop(), LANDING_FOCUS_TIMEOUT_MS);
  function stop() {
    if (stopped) return;
    stopped = true;
    observer.disconnect();
    clearTimeout(timer);
    if (stopLandingFocus === stop) stopLandingFocus = null;
  }
  /**
   * Focus was not moved by the person: it is on nothing, still on the button pressed, or on a card
   * title that only held it while that button was gone (Q4-09).
   */
  function unclaimed(): boolean {
    const active = document.activeElement;
    return (
      !active ||
      active === document.body ||
      !active.isConnected ||
      active === origin ||
      active.hasAttribute(FOCUS_HOLD)
    );
  }
  function attempt() {
    if (stopped) return;
    if (!unclaimed()) {
      stop();
      return;
    }
    for (const selector of selectors) {
      const target = document.querySelector<HTMLElement>(selector);
      if (!canFocus(target)) continue;
      target.focus();
      stop();
      return;
    }
  }
  stopLandingFocus = stop;
  attempt();
  if (!stopped) observer.observe(document.body, { childList: true, subtree: true });
  return stop;
}

/** A team invitation addressed to the viewer that has not expired. */
function pendingTeamInvitation(view: Snapshot): Invitation | null {
  return (
    view.invitations.find(
      (invitation) =>
        invitation.kind === 'team' &&
        invitation.principal_id === view.actor.id &&
        invitation.expired !== true
    ) ?? null
  );
}

/**
 * A verified workspace with no team. The host gets the setup checklist; someone with a team
 * invitation gets "Join {team}"; any other member is told whom to ask, with Create a team as the
 * quiet alternative. Nothing is enabled from the last verified view while it re-verifies.
 */
export function NoTeamState() {
  const crew = useCrew();
  const view = viewOf(crew);
  const directory = usePeopleDirectory(view, crew.labels);
  const live = Boolean(crew.snapshot);
  if (!view) return null;
  if (crew.isHost) {
    return (
      <SetupScreen>
        <SetupChecklist force />
      </SetupScreen>
    );
  }
  const workspace = workspaceName(view.workspace, directory.host);
  const invitation = pendingTeamInvitation(view);
  if (invitation) {
    const team = invitation.target_name
      ? teamName({ id: invitation.target_id, name: invitation.target_name })
      : emptyCopy.aTeam;
    const inviter =
      personFromProjection(invitation.inviter) ?? directory.byId(invitation.inviter_id);
    const accepting = crew.isPending('mutate:invitation.accept');
    return (
      <SetupScreen>
        <ArrivalNameOffer />
        <EmptyState
          icon={Inbox}
          title={emptyCopy.invitedTitle(team)}
          description={
            inviter
              ? emptyCopy.invitedBody(personLabel(inviter, 'inline', directory))
              : emptyCopy.invitedBodyUnknown
          }
          actions={
            <Button
              type="button"
              disabled={!live || accepting}
              onClick={(event) => {
                const origin = event.currentTarget;
                void crew
                  .act('global', 'mutate:invitation.accept', async () => {
                    await crew.mutate('invitation.accept', { invitation_id: invitation.id });
                    return true;
                  })
                  .then((joined) => {
                    if (joined) focusComposerOnceMounted(origin);
                  });
              }}
            >
              {emptyCopy.invitedAction(team)}
            </Button>
          }
        />
      </SetupScreen>
    );
  }
  const host = directory.host
    ? personLabel(directory.host, 'inline', directory)
    : emptyCopy.yourHost;
  return (
    <SetupScreen>
      <ArrivalNameOffer />
      <EmptyState
        icon={Users}
        title={emptyCopy.memberTitle(workspace)}
        description={emptyCopy.memberBody(host)}
        actions={
          <Button
            type="button"
            variant="outline"
            disabled={!live}
            onClick={() => crew.openDialog({ kind: 'create-team' })}
          >
            {emptyCopy.memberAction}
          </Button>
        }
      />
    </SetupScreen>
  );
}

/**
 * The server-account name offer on the screens a new member lands on before any channel (DW-01):
 * "You're in {workspace}", "You're invited to {team}" and a team with no open channel. The spec
 * places it right after joining (naming design D2), and the composer, its only other home for a
 * member, is not there until a channel is. One offer: answering it anywhere answers it everywhere
 * (`useNameSuggestion`), so it shows once.
 */
function ArrivalNameOffer() {
  return (
    <div className="crew-onboard-offer">
      <NameSuggestionNote />
    </div>
  );
}

/** A team with no open channel (fixes L15: it offers Create channel). */
export function NoChannelState() {
  const crew = useCrew();
  const view = viewOf(crew);
  if (!view) return null;
  const team = view.teams.find((item) => item.id === crew.teamId) ?? view.teams[0] ?? null;
  const live = Boolean(crew.snapshot);
  return (
    <SetupScreen>
      <ArrivalNameOffer />
      <EmptyState
        icon={Hash}
        title={emptyCopy.noChannelTitle(teamName(team))}
        description={emptyCopy.noChannelBody}
        actions={
          <Button
            type="button"
            disabled={!live || !team}
            onClick={() => team && crew.openDialog({ kind: 'create-channel', teamId: team.id })}
          >
            {emptyCopy.noChannelAction}
          </Button>
        }
      />
    </SetupScreen>
  );
}
