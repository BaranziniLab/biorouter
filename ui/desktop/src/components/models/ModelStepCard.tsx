import { useState, type ReactNode } from 'react';
import { RuntimeButton, RuntimePrompt } from '../../a2ui/RuntimePrompt';
import { dismissModelStep, type ActionRequired, type ModelStepRequest } from '../../api';
import { userActionHeaders } from '../../utils/userAction';
import {
  dependencyForTarget,
  installsOnTheDaemonsComputer,
  useOnRequestInstall,
} from '../../utils/onRequestInstall';
import { openInBrowser } from '../../utils/openInBrowser';
import { InfoTip } from '../ui/info-tip';
import { CommandBlock, CodingAgentBody, useCodingAgents } from '../onboarding/codingAgentControls';
import { AccountSignIn, cliName } from '../onboarding/AccountSignIn';
import { isSignInAccount } from '../../utils/accountSignIn';
import { EmbeddedTerminal } from '../crew/onboarding/parts';
import { sanitizeDisplayText } from '../crew/identity/displayText';
import {
  useCardEnding,
  useStreamedCrewStep,
  type CardEnding,
} from '../crew/chat/streamedCrewSteps';
import { modelStepCopy } from './ModelStepCard.copy';

type Install = Extract<ModelStepRequest, { kind: 'install' }>;
type SignIn = Extract<ModelStepRequest, { kind: 'signIn' }>;

/** Where a card stands, as this window saw it. */
type Seen = 'waiting' | 'dismissing' | 'dismissed' | 'gone';

/**
 * Dismiss a model step card (`POST /action-required/model-step/dismiss`). The parked call is
 * released as not done. It names a chat, so the request carries `userActionHeaders()` and the
 * daemon asks `session_reach`. Answers whether the daemon still had the card.
 */
export async function dismissStep(sessionId: string, id: string): Promise<boolean> {
  try {
    const response = await dismissModelStep({
      headers: await userActionHeaders(),
      body: { id, session_id: sessionId },
    });
    return (response.data as { status?: string } | undefined)?.status === 'dismissed';
  } catch {
    return false;
  }
}

/** A title with what it is about folded behind an info icon, and the card's body. */
function Frame({
  kind,
  title,
  helpLabel,
  help,
  children,
}: {
  kind: string;
  title: string;
  helpLabel?: string;
  help?: string;
  children?: ReactNode;
}) {
  return (
    <RuntimePrompt title="Model setup">
      <div
        className="biorouter-message-content br-action-card br-fill-surface br-enter text-body"
        data-testid="model-step-card"
        data-model-step={kind}
      >
        <div className="text-label text-text-default">
          <span>{title}</span>
          {helpLabel && help ? (
            <>
              {' '}
              <InfoTip label={helpLabel} help={help} />
            </>
          ) : null}
        </div>
        {children}
      </div>
    </RuntimePrompt>
  );
}

/** One muted line. */
function Line({ children, status }: { children: ReactNode; status?: boolean }) {
  return (
    <p className="text-supporting text-text-muted" role={status ? 'status' : undefined}>
      {children}
    </p>
  );
}

/** The fixed line a card draws where nothing waits on it (WI-17). */
export function ModelStepEnded({ kind, ending }: { kind: string; ending?: CardEnding }) {
  return (
    <p
      className="biorouter-message-content text-supporting text-text-muted"
      data-testid="model-step-ended"
      data-model-step={kind}
      data-ending={ending}
    >
      {ending ? modelStepCopy.ended[ending] : modelStepCopy.notWaiting}
    </p>
  );
}

/** **Not now**, and what the card says once the person used it. */
function useDismiss(sessionId: string, id: string) {
  const [seen, setSeen] = useState<Seen>('waiting');
  const dismiss = async () => {
    setSeen('dismissing');
    setSeen((await dismissStep(sessionId, id)) ? 'dismissed' : 'gone');
  };
  const said =
    seen === 'dismissed' ? modelStepCopy.dismissed : seen === 'gone' ? modelStepCopy.gone : null;
  return { seen, dismiss, said, acting: seen === 'waiting' || seen === 'dismissing' };
}

function NotNow({ onClick, disabled }: { onClick: () => void; disabled?: boolean }) {
  return (
    <RuntimeButton
      action="dismiss"
      type="button"
      variant="secondary"
      size="sm"
      disabled={disabled}
      onPress={() => onClick()}
    >
      {modelStepCopy.notNow}
    </RuntimeButton>
  );
}

/**
 * An install card. ⚠ The command shown is main's own entry for the target, read from `dep:check`,
 * and **Install** asks main to run that entry by name (`dep:install`), so what the card shows is
 * what runs. Main runs it only on the computer the daemon runs on (`BIOROUTER_LOCAL_BACKEND`);
 * elsewhere, where main has no entry, and for a command that needs `sudo`, the card shows a
 * command to run in a terminal and no Install button.
 */
function InstallStep({ sessionId, id, step }: { sessionId: string; id: string; step: Install }) {
  const name = sanitizeDisplayText(step.displayName) || modelStepCopy.thisTool;
  const dep = dependencyForTarget(step.target);
  const here = installsOnTheDaemonsComputer();
  const { info, read, run, start } = useOnRequestInstall(dep, here);
  const [terminal, setTerminal] = useState(false);
  const { seen, dismiss, said, acting } = useDismiss(sessionId, id);

  const own = here && info ? info : null;
  const command = own ? own.installCmd : (step.commandForServer ?? '');
  const sudo = own ? own.requiresSudo : step.requiresSudo;
  const downloadUrl = (own ? own.downloadUrl : step.downloadUrl) || '';
  const runnable = own !== null && command !== '' && !sudo;
  const busy = seen === 'dismissing' || run.state === 'running';

  let lead: ReactNode;
  if (!read) {
    lead = <Line>{modelStepCopy.reading}</Line>;
  } else if (runnable) {
    lead = <Line>{modelStepCopy.runsHere}</Line>;
  } else if (!command && downloadUrl) {
    lead = <Line>{modelStepCopy.downloadLead}</Line>;
  } else {
    lead = (
      <p className="flex flex-wrap items-center text-supporting text-text-muted">
        <span>{modelStepCopy.runItYourself}</span>
        {sudo ? (
          <InfoTip label={modelStepCopy.sudoHelpLabel} help={modelStepCopy.sudoHelp} />
        ) : null}
      </p>
    );
  }

  return (
    <Frame
      kind="install"
      title={modelStepCopy.installTitle(name)}
      helpLabel={modelStepCopy.installHelpLabel}
      help={modelStepCopy.installHelp}
    >
      {lead}
      {read && command ? <CommandBlock command={command} /> : null}
      {acting && read && run.state !== 'done' ? (
        <div className="flex flex-wrap items-center gap-2">
          {runnable ? (
            <RuntimeButton
              action="install"
              type="button"
              size="sm"
              disabled={busy}
              onPress={() => void start()}
              data-testid="model-step-install"
            >
              {run.state === 'running' ? modelStepCopy.installing : modelStepCopy.install}
            </RuntimeButton>
          ) : null}
          {!runnable && command && sudo && own ? (
            <RuntimeButton
              action="toggleTerminal"
              type="button"
              variant="secondary"
              size="sm"
              aria-expanded={terminal}
              onPress={() => setTerminal((open) => !open)}
            >
              {terminal ? modelStepCopy.hideTerminal : modelStepCopy.openTerminal}
            </RuntimeButton>
          ) : null}
          {!command && downloadUrl ? (
            <RuntimeButton
              action="openDownloadPage"
              type="button"
              size="sm"
              onPress={() => void openInBrowser(downloadUrl)}
            >
              {modelStepCopy.openDownloadPage}
            </RuntimeButton>
          ) : null}
          <NotNow disabled={busy} onClick={() => void dismiss()} />
        </div>
      ) : null}
      {run.state === 'done' ? <Line status>{modelStepCopy.installed}</Line> : null}
      {run.state === 'failed' ? (
        <Line status>
          {modelStepCopy.installFailed}
          {run.error ? ` ${sanitizeDisplayText(run.error)}` : ''}
        </Line>
      ) : null}
      {said ? <Line status>{said}</Line> : null}
      {terminal ? <EmbeddedTerminal onClose={() => setTerminal(false)} /> : null}
    </Frame>
  );
}

/**
 * A sign-in card: the coding agent's own signed-out body (the vendor's command, a terminal and
 * **I've signed in**), read from the daemon's status. The sign-in stays the person's, in their
 * own terminal; the card holds no input. Where main does not run on the daemon's computer, the
 * card shows only the command to run there.
 */
function SignInStep({ sessionId, id, step }: { sessionId: string; id: string; step: SignIn }) {
  // A card for a stored account signs that account in, into its own folder. The id is checked
  // here and again by main, which builds the command itself; the card never runs what it carries.
  const account = (step as SignIn & { account?: string | null }).account;
  if (account) {
    return isSignInAccount(account) ? (
      <AccountSignInStep sessionId={sessionId} id={id} account={account} />
    ) : (
      <Frame kind="signIn" title={modelStepCopy.unknownTitle}>
        <Line>{modelStepCopy.unknownLead}</Line>
      </Frame>
    );
  }
  return <MainSignInStep sessionId={sessionId} id={id} step={step} />;
}

/**
 * A sign-in card for a stored Claude Code or Codex account: the account's name, the exact command
 * and the shared sign-in body, whose **Sign in** sends main only the account id.
 */
function AccountSignInStep({
  sessionId,
  id,
  account,
}: {
  sessionId: string;
  id: string;
  account: string;
}) {
  const provider = account.slice(0, account.indexOf('@'));
  const [name, setName] = useState<string | null>(null);
  const [signedIn, setSignedIn] = useState(false);
  const { seen, dismiss, said, acting } = useDismiss(sessionId, id);
  const shown = name ?? modelStepCopy.accountFallback(cliName(provider), account);
  return (
    <Frame
      kind="signIn"
      title={modelStepCopy.signInTitle(shown)}
      helpLabel={modelStepCopy.signInHelpLabel}
      help={modelStepCopy.signInHelp}
    >
      {signedIn ? (
        <Line status>{modelStepCopy.signedIn}</Line>
      ) : (
        <AccountSignIn
          account={account}
          name={shown}
          provider={provider}
          onStatus={(status) => {
            setName(sanitizeDisplayText(status.displayName) || null);
            setSignedIn(status.state === 'signed_in');
          }}
        />
      )}
      {acting && !signedIn ? (
        <div className="flex flex-wrap items-center gap-2">
          <NotNow disabled={seen === 'dismissing'} onClick={() => void dismiss()} />
        </div>
      ) : null}
      {said ? <Line status>{said}</Line> : null}
    </Frame>
  );
}

/** The main account's sign-in card: the coding agent's own signed-out body. */
function MainSignInStep({ sessionId, id, step }: { sessionId: string; id: string; step: SignIn }) {
  const controls = useCodingAgents(() => {});
  const { seen, dismiss, said, acting } = useDismiss(sessionId, id);
  const here = installsOnTheDaemonsComputer();
  const agent = controls.agents?.find((candidate) => candidate.kind === step.agent);
  const name = agent?.displayName ?? cliName(step.agent);
  const signedIn = agent?.auth.state === 'signed_in_subscription';

  let body: ReactNode;
  if (!agent) {
    body = <Line>{modelStepCopy.reading}</Line>;
  } else if (signedIn) {
    body = <Line status>{modelStepCopy.signedIn}</Line>;
  } else if (here) {
    body = <CodingAgentBody agent={agent} controls={controls} />;
  } else {
    body = (
      <>
        <Line>{modelStepCopy.runItYourself}</Line>
        <CommandBlock command={agent.loginCommand} />
      </>
    );
  }

  return (
    <Frame
      kind="signIn"
      title={modelStepCopy.signInTitle(name)}
      helpLabel={modelStepCopy.signInHelpLabel}
      help={modelStepCopy.signInHelp}
    >
      {body}
      {acting && !signedIn ? (
        <div className="flex flex-wrap items-center gap-2">
          <NotNow disabled={seen === 'dismissing'} onClick={() => void dismiss()} />
        </div>
      ) : null}
      {said ? <Line status>{said}</Line> : null}
    </Frame>
  );
}

/**
 * A model setup step in a chat (models page design PR 5): installing a model runtime or a coding
 * agent, or signing in to a coding agent, which `models__change` asked for.
 *
 * ⚠ The card is the ask, never the answer. It holds no input, and the only thing it posts back is
 * a dismissal: the call that parked it probes the daemon's own computer for the tool, and takes
 * the card down once it is found.
 *
 * ⚠ **A card draws its buttons only while the daemon waits on it** (WI-17), exactly as a Crew
 * step does: this window received it on the chat's live stream, the daemon has not said it ended,
 * and the turn still runs. Read back from a transcript it draws one fixed line.
 */
export default function ModelStepCard({
  sessionId,
  actionRequiredContent,
  turnActive,
}: {
  sessionId: string;
  actionRequiredContent: ActionRequired & { type: 'actionRequired' };
  /** Whether the chat's turn is still running: false on every read-only surface. */
  turnActive: boolean;
}) {
  const data = actionRequiredContent.data;
  const id = data.actionType === 'modelStep' ? data.id : '';
  const streamed = useStreamedCrewStep(sessionId, id);
  const ending = useCardEnding(sessionId, id);
  if (data.actionType !== 'modelStep') return null;
  // Typed as the daemon's union, read as unknown: a newer daemon may send a step this app has
  // never heard of, and that falls through to fixed words.
  const step = data.step as ModelStepRequest | undefined;
  const kind = step?.kind === 'install' || step?.kind === 'signIn' ? step.kind : 'unknown';
  const waits = streamed && ending === undefined && turnActive;
  if (!waits) return <ModelStepEnded kind={kind} ending={streamed ? ending : undefined} />;
  switch (step?.kind) {
    case 'install':
      return <InstallStep sessionId={sessionId} id={id} step={step} />;
    case 'signIn':
      return <SignInStep sessionId={sessionId} id={id} step={step} />;
    default:
      return (
        <Frame kind="unknown" title={modelStepCopy.unknownTitle}>
          <Line>{modelStepCopy.unknownLead}</Line>
        </Frame>
      );
  }
}
