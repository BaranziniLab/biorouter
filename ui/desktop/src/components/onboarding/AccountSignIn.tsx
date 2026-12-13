import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { ModalShell } from '../ModalShell';
import { Button } from '../ui/button';
import { CopyField } from '../ui/copy-field';
import { InfoTip } from '../ui/info-tip';
import { Note } from '../ui/note';
import { errorMessage } from '../../utils/conversionUtils';
import { installsOnTheDaemonsComputer } from '../../utils/onRequestInstall';
import { isBrowserSurface } from '../../utils/surface';
import { typedSignInCommand } from '../../utils/accountSignIn';
import { sanitizeDisplayText } from '../crew/identity/displayText';
import { accountSignInCopy } from './copy';
import { fetchAccountStatus, signOutAccount, type CodingAgentAccount } from './codingAgentStatus';

// xterm is only loaded when a sign-in pane opens.
const AccountSignInTerminal = lazy(() => import('./AccountSignInTerminal'));

/** How often a sign-in wait asks the daemon about the one account, and for how long. */
export const SIGN_IN_POLL_MS = 3_000;
export const SIGN_IN_WAIT_MS = 15 * 60_000;

/** The CLI's own name for a provider id. */
export function cliName(provider: string): string {
  return provider === 'codex' ? 'Codex' : 'Claude Code';
}

/** Capitalised plan, as the version line writes it: "max" is "Max". */
function planWord(plan: string | null | undefined): string | null {
  const words = (plan ?? '').replace(/[_-]+/g, ' ').trim();
  return words ? `${words.charAt(0).toUpperCase()}${words.slice(1)}` : null;
}

/**
 * The one line an account's state reads as. The full address appears only when the daemon gave
 * it, which it does only to the person's own page; otherwise the hint.
 */
export function accountStateLine(status: CodingAgentAccount): string {
  const cli = cliName(status.provider);
  switch (status.state) {
    case 'not_checked':
      return accountSignInCopy.notChecked;
    case 'not_installed':
      return accountSignInCopy.notInstalled(cli);
    case 'not_signed_in':
      return accountSignInCopy.notSignedIn;
    case 'signed_in': {
      const who =
        sanitizeDisplayText(status.address ?? status.hint ?? '') || accountSignInCopy.someone;
      return accountSignInCopy.signedInAs(who, planWord(status.plan));
    }
    case 'signed_in_api_key':
      return accountSignInCopy.apiKey(cli, accountSignInCopy.planOf(status.provider));
    default:
      return accountSignInCopy.unknown;
  }
}

/**
 * Whether the Sign in button can work here: the desktop app, whose main process runs on the
 * daemon's computer, with a bundled CLI beside the daemon. A `biorouter serve` page, an external
 * backend and a copy without the CLI show the command as text instead.
 */
function useSignInLine(account: string): { canRun: boolean; line: string } {
  const [state, setState] = useState(() => ({
    canRun: false,
    line: typedSignInCommand(account),
  }));
  useEffect(() => {
    let current = true;
    const ask = typeof window === 'undefined' ? undefined : window.electron?.accountSignInLine;
    if (isBrowserSurface() || !installsOnTheDaemonsComputer() || typeof ask !== 'function') {
      setState({ canRun: false, line: typedSignInCommand(account) });
      return;
    }
    void ask(account)
      .then((answer) => {
        if (!current) return;
        setState({
          canRun: answer.available && typeof window.electron?.startAccountSignIn === 'function',
          line: answer.line || typedSignInCommand(account),
        });
      })
      .catch(() => {
        if (current) setState({ canRun: false, line: typedSignInCommand(account) });
      });
    return () => {
      current = false;
    };
  }, [account]);
  return state;
}

/**
 * The sign-in pane, in a dialog: a terminal whose program is the sign-in, and the account's state,
 * read every three seconds while the pane is open (for at most fifteen minutes). Only this one
 * account is read.
 */
export function AccountSignInDialog({
  account,
  name,
  provider,
  onClose,
  onStatus,
}: {
  account: string;
  name: string;
  provider: string;
  onClose: () => void;
  onStatus: (status: CodingAgentAccount) => void;
}) {
  const [status, setStatus] = useState<CodingAgentAccount | null>(null);
  const [waiting, setWaiting] = useState(true);
  const [ended, setEnded] = useState(false);
  const onStatusRef = useRef(onStatus);
  useEffect(() => {
    onStatusRef.current = onStatus;
  }, [onStatus]);
  const signedIn = status?.state === 'signed_in';

  useEffect(() => {
    if (signedIn || !waiting) return;
    let current = true;
    const started = Date.now();
    const timer = window.setInterval(() => {
      if (Date.now() - started > SIGN_IN_WAIT_MS) {
        setWaiting(false);
        return;
      }
      void fetchAccountStatus(account)
        .then((next) => {
          if (!current) return;
          setStatus(next);
          onStatusRef.current(next);
        })
        .catch(() => {});
    }, SIGN_IN_POLL_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [account, signedIn, waiting]);

  const vendor = accountSignInCopy.vendor(provider);
  return (
    <ModalShell
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      size="lg"
      title={accountSignInCopy.dialogTitle(name)}
      testId="account-sign-in-dialog"
      footer={
        <div className="flex w-full justify-end">
          <Button type="button" variant={signedIn ? 'default' : 'secondary'} onClick={onClose}>
            {signedIn ? accountSignInCopy.done : accountSignInCopy.close}
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-2 py-2">
        <Suspense fallback={null}>
          <AccountSignInTerminal account={account} onExit={() => setEnded(true)} />
        </Suspense>
        <p className="text-supporting text-text-muted" role="status">
          {status && status.state !== 'not_signed_in' && status.state !== 'not_checked'
            ? accountStateLine(status)
            : waiting
              ? accountSignInCopy.waiting(vendor)
              : accountSignInCopy.stoppedWaiting}
        </p>
        {ended && !signedIn ? (
          <p className="text-supporting text-text-muted">{accountSignInCopy.ended}</p>
        ) : null}
      </div>
    </ModalShell>
  );
}

/**
 * A stored Claude Code or Codex account's sign-in body, shared by the account dialog, the account
 * row and a chat's sign-in card: its state in one line, the exact command, **Sign in** where the
 * terminal can run it, and **Check again**.
 *
 * ⚠ **Sign in sends main the account id and nothing else** (`startAccountSignIn`), never a
 * command, and never through `runInTerminal`, which types a string into whatever a pane runs.
 *
 * A main account (a bare provider id) never reaches this body: its folder is the person's own,
 * so signing it in or out stays their act, in their own terminal.
 */
export function AccountSignIn({
  account,
  name,
  provider,
  initialStatus,
  onStatus,
}: {
  account: string;
  /** "Claude Code (Lab)". */
  name: string;
  provider: string;
  initialStatus?: CodingAgentAccount | null;
  /** Every new reading of the account, a sign-in included. */
  onStatus?: (status: CodingAgentAccount) => void;
}) {
  const { canRun, line } = useSignInLine(account);
  const [status, setStatus] = useState<CodingAgentAccount | null>(initialStatus ?? null);
  const [checking, setChecking] = useState(false);
  const [pane, setPane] = useState(false);
  const [confirmingSignOut, setConfirmingSignOut] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const onStatusRef = useRef(onStatus);
  useEffect(() => {
    onStatusRef.current = onStatus;
  }, [onStatus]);

  const take = useCallback((next: CodingAgentAccount) => {
    setStatus(next);
    onStatusRef.current?.(next);
  }, []);

  const recheck = useCallback(async () => {
    setChecking(true);
    setError(null);
    try {
      take(await fetchAccountStatus(account));
    } catch (failure) {
      setError(errorMessage(failure, accountSignInCopy.unknown));
    } finally {
      setChecking(false);
    }
  }, [account, take]);

  // One reading when the body first shows, unless the caller already had one.
  const readOnce = useRef(Boolean(initialStatus));
  useEffect(() => {
    if (readOnce.current) return;
    readOnce.current = true;
    void recheck();
  }, [recheck]);

  const signOut = async () => {
    setChecking(true);
    setError(null);
    try {
      take(await signOutAccount(account));
      setConfirmingSignOut(false);
    } catch (failure) {
      setError(
        typeof failure === 'string'
          ? failure
          : errorMessage(failure, accountSignInCopy.signOutFailed)
      );
    } finally {
      setChecking(false);
    }
  };

  const state = status?.state;
  const signedIn = state === 'signed_in';
  // A folder that holds something to sign out: a plan the person did not mean (the same vendor
  // account twice), or an API key.
  const offersSignOut =
    !status?.main &&
    (state === 'signed_in_api_key' || (signedIn && Boolean(status?.sameAccountAs)));
  const showsCommand = !signedIn && state !== 'not_installed';
  const vendor = accountSignInCopy.vendor(provider);
  // A Claude Code sign-in on macOS is a Keychain item named after the folder's path.
  const help =
    provider === 'claude_code' && window.electron?.platform === 'darwin'
      ? `${accountSignInCopy.help(vendor)} ${accountSignInCopy.helpMovingSignsOut}`
      : accountSignInCopy.help(vendor);

  return (
    <div className="space-y-2" data-testid={`account-sign-in-${account}`}>
      <p
        className="flex min-w-0 flex-wrap items-center text-supporting text-text-muted"
        role="status"
      >
        <span className="min-w-0">
          {status
            ? accountStateLine(status)
            : checking
              ? accountSignInCopy.checking
              : accountSignInCopy.notChecked}
        </span>
        <InfoTip label={accountSignInCopy.helpLabel} help={help} />
      </p>
      {status?.sameAccountAs ? (
        <Note tone="warning" role="status" testId="account-same-as">
          {accountSignInCopy.sameAccount(sanitizeDisplayText(status.sameAccountAs))}
        </Note>
      ) : null}
      {status?.state === 'unknown' && status.detail ? (
        <p className="break-words text-supporting text-text-muted">
          {sanitizeDisplayText(status.detail)}
        </p>
      ) : null}
      {showsCommand ? (
        <>
          {!canRun ? (
            <p className="text-supporting text-text-muted">{accountSignInCopy.runItYourself}</p>
          ) : null}
          <CopyField value={line} label={accountSignInCopy.commandLabel} />
        </>
      ) : null}
      {confirmingSignOut ? (
        <Note
          tone="neutral"
          role="status"
          action={
            <div className="flex gap-2">
              <Button
                type="button"
                size="sm"
                variant="secondary"
                onClick={() => setConfirmingSignOut(false)}
              >
                {accountSignInCopy.cancel}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="destructive"
                disabled={checking}
                onClick={() => void signOut()}
              >
                {accountSignInCopy.signOutConfirm}
              </Button>
            </div>
          }
        >
          {accountSignInCopy.signOutMessage(name)}
        </Note>
      ) : null}
      <div className="flex flex-wrap items-center gap-2 pt-1">
        {canRun && showsCommand ? (
          <Button
            type="button"
            size="sm"
            onClick={() => setPane(true)}
            data-testid={`account-sign-in-start-${account}`}
          >
            {accountSignInCopy.signIn}
          </Button>
        ) : null}
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={checking}
          onClick={() => void recheck()}
        >
          {checking ? accountSignInCopy.checking : accountSignInCopy.recheck}
        </Button>
        {offersSignOut && !confirmingSignOut ? (
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => setConfirmingSignOut(true)}
          >
            {accountSignInCopy.signOut}
          </Button>
        ) : null}
      </div>
      {error ? (
        <p role="alert" className="text-supporting text-text-muted">
          {sanitizeDisplayText(error)}
        </p>
      ) : null}
      {pane ? (
        <AccountSignInDialog
          account={account}
          name={name}
          provider={provider}
          onStatus={take}
          onClose={() => {
            setPane(false);
            void recheck();
          }}
        />
      ) : null}
    </div>
  );
}
