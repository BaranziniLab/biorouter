/**
 * DependencySetupModal.tsx
 *
 * Shown automatically when the startup dependency check finds missing tools.
 * Lets the user install each missing dependency individually from inside the app,
 * with live output streaming and re-check after install.
 *
 * Dismissed state is stored in sessionStorage so re-opening the app re-checks
 * again (user may have installed things in the meantime).
 */

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactElement,
} from 'react';
import { Button } from './ui/button';
import { Spinner } from './ui/spinner';
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/Tooltip';
import { InfoTip } from './ui/info-tip';
import { Disclosure } from './ui/disclosure';
import { ArrowRight, Check, X } from './icons/app-icons';
import { InlineCodeText } from './settings/providers/subcomponents/InlineCodeText';
import type { DependencyInfo, DependencyEvent } from '../utils/dependencyChecker';
import { ModalShell } from './ModalShell';
import { launchDependencyDebugSession } from '../utils/launchDependencyDebug';
import { fitsInfoTip } from '../utils/proseFold';
import { isDictationRunning, subscribeDictationRunning } from './dictation/dictationSession';

type InstallState = 'idle' | 'running' | 'done' | 'error' | 'installed';

/**
 * A real command: not empty, not a shell COMMENT. One definition for the row's Install button, the
 * batch and the coral count, so the number on "Install all", the one-coral decision and the
 * buttons on screen can never disagree.
 *
 * Two shapes carry no installer. On an unknown Linux distro the desktop's own fallback is
 * `# Install <dep> via your system package manager`, a shell comment: running it exits 0 and the
 * tool is then reported as "the installer finished successfully but is still not detectable",
 * which reads as a broken installer rather than as no installer. And the bundled CLI reports no
 * command at all for a tool it has no installer for (an unknown distro, `llama-server` on Linux),
 * which arrives here as an empty string.
 */
export function hasInstaller(info: Pick<DependencyInfo, 'installCmd'>): boolean {
  const cmd = info.installCmd.trim();
  return cmd.length > 0 && !cmd.startsWith('#');
}

/** Whether a dependency can be installed by the "Install all" button. */
export function isBatchInstallable(dep: {
  info: DependencyInfo;
  installState: InstallState;
}): boolean {
  if (dep.info.installed || dep.installState === 'done') return false;
  return hasInstaller(dep.info);
}

/**
 * The line under a row's name while nothing has run: the command it will run, in mono, or, for a
 * row with no installer, what to do instead, in prose. A shell comment is printed as its text
 * (no `#`). An empty command with a download page needs no line, because Download is the action;
 * with no page either, the row says the sentence `buildInstallInfo` writes for that case, so it is
 * never a name with no text and no action.
 */
function installLine(
  info: Pick<DependencyInfo, 'installCmd' | 'displayName' | 'downloadUrl'>
): { text: string; command: boolean } | null {
  if (hasInstaller(info)) return { text: info.installCmd, command: true };
  const note = info.installCmd.trim().replace(/^#+\s*/, '');
  if (note) return { text: note, command: false };
  if (info.downloadUrl) return null;
  return { text: `Install ${info.displayName} via your system package manager`, command: false };
}

/**
 * The dialog's words (owner, 2026-11-13: one line up front, the detail on hover). The subtitle is
 * one clause; what to do about it is the title's InfoTip. The sudo note is the Install button's
 * InfoTip, and the button is described by it.
 */
export const DEPENDENCY_COPY = {
  requiredSubtitle: 'These tools are required for Biorouter features.',
  requiredTip: 'Install them to continue.',
  optionalSubtitle: 'These optional tools add Biorouter features.',
  optionalTip: 'Install them now, or dismiss this and install them later.',
  tipLabel: 'these tools',
  sudoTipLabel: 'installing with sudo',
  sudoTip: 'Requires sudo. You may be prompted for your password in a terminal.',
  /** The disclosure under a row whose install note is too long for an InfoTip. */
  installNoteDetails: (name: string) => `How to install ${name}`,
} as const;

/**
 * A free-text install note split at its first sentence: the sentence stays on the row. The rest is
 * its InfoTip when it fits one (two sentences, about 160 characters; design.md 9.16), and a Details
 * disclosure under the row when it does not. A note of one sentence stays whole. Every word is
 * kept, in order, between the parts.
 */
export function splitInstallNote(note: string): {
  lead: string;
  tip: string | null;
  details: string | null;
} {
  const match = /^(.+?[.!?])\s+(\S[\s\S]*)$/.exec(note.trim());
  if (!match) return { lead: note.trim(), tip: null, details: null };
  const rest = match[2].trim();
  return fitsInfoTip(rest)
    ? { lead: match[1], tip: rest, details: null }
    : { lead: match[1], tip: null, details: rest };
}

/** An id an element may carry, from a dependency's name. */
const idFor = (prefix: string, name: string) => `${prefix}-${name.replace(/[^a-zA-Z0-9_-]/g, '-')}`;

interface DepState {
  info: DependencyInfo;
  installState: InstallState;
  output: string;
  errorMsg: string;
}

const DEBUG_HELP = 'Open a new chat with this error and let Biorouter work it out';

/**
 * A row's finished state, drawn from the icon registry (it was a Unicode ✓ / ✗). The glyph is the
 * state's only mark beside the name, so it carries a name of its own.
 */
function StatusGlyph({ state }: { state: 'done' | 'error' }) {
  return state === 'done' ? (
    <Check role="img" aria-label="Installed" className="size-4 shrink-0 text-text-success" />
  ) : (
    <X role="img" aria-label="Failed" className="size-4 shrink-0 text-text-danger" />
  );
}

/**
 * Help for a button, in a Tooltip and never in `title=`: `AppTooltipLayer` copies a title into
 * `aria-label`, which renamed "Download" to "Open download page" (spec 2.6, WCAG 2.5.3).
 */
function HelpTooltip({ help, children }: { help: string; children: ReactElement }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent>{help}</TooltipContent>
    </Tooltip>
  );
}

type CliStatus = {
  bundled: string | null;
  onPath: boolean;
  pathLocation: string | null;
  bundledVersion: string | null;
  pathVersion: string | null;
  needsUpdate: boolean;
  brokenOnPath: boolean;
};

const cliNeedsAttention = (s: CliStatus | null): boolean =>
  !!s && !!s.bundled && (!s.onPath || s.needsUpdate || s.brokenOnPath);

const cliDismissKey = (s: CliStatus): string =>
  `cli-update-dismissed:${s.pathVersion ?? 'none'}->${s.bundledVersion ?? 'unknown'}`;

const startupDismissed = () => sessionStorage.getItem('cli-install-dismissed') === '1';

function canPromptForCli(s: CliStatus): boolean {
  return cliNeedsAttention(s) && !startupDismissed() && !localStorage.getItem(cliDismissKey(s));
}

function missingDependencyRows(deps: DependencyInfo[]): DepState[] {
  // A timed-out probe established nothing about whether the tool is installed.
  return deps
    .filter((info) => !info.installed && !info.timedOut)
    .map((info) => ({ info, installState: 'idle', output: '', errorMsg: '' }));
}

export default function DependencySetupModal() {
  const [deps, setDeps] = useState<DepState[]>([]);
  const [visible, setVisible] = useState(false);
  const dictating = useSyncExternalStore(subscribeDictationRunning, isDictationRunning);
  const [pendingDeps, setPendingDeps] = useState<DepState[] | null>(null);
  const [pendingCli, setPendingCli] = useState<CliStatus | null>(null);
  const cliRequest = useRef(0);
  const invalidateCliRequest = useCallback(() => {
    cliRequest.current++;
  }, []);
  const outputRefs = useRef<Record<string, HTMLDivElement | null>>({});
  // `dep:install` returns as soon as the child is SPAWNED — completion arrives
  // later as a push event. "Install all" has to wait on the event, or every
  // installer starts at once and two package managers fight over the same lock.
  const installWaiters = useRef<Record<string, () => void>>({});

  const settleInstall = (dep: string) => {
    const resolve = installWaiters.current[dep];
    if (resolve) {
      delete installWaiters.current[dep];
      resolve();
    }
  };

  // If this modal goes away mid-batch, the push events stop arriving and every
  // waiter still parked would never settle — leaving "Install all"'s loop
  // suspended forever on a component that no longer exists. Release them.
  useEffect(() => {
    const waiters = installWaiters.current;
    return () => {
      Object.keys(waiters).forEach((dep) => {
        const resolve = waiters[dep];
        delete waiters[dep];
        resolve();
      });
    };
  }, []);

  // Biorouter CLI install state (the bundled `biorouter` onto PATH).
  const [cli, setCli] = useState<CliStatus | null>(null);
  const [cliState, setCliState] = useState<InstallState>('idle');
  const [cliOutput, setCliOutput] = useState('');
  const [cliError, setCliError] = useState('');
  const [cliCommand, setCliCommand] = useState<string | undefined>(undefined);

  // Recheck at commit: a press can start dictation after the result arrived but before React
  // processes it. An automatic scrim would then cover the composer's Stop button.
  useLayoutEffect(() => {
    if (dictating || isDictationRunning()) return;
    if (pendingDeps) {
      setPendingDeps(null);
      // The startup probe may finish after Dismiss, or wait here while the person dictates.
      const rows = startupDismissed()
        ? pendingDeps.filter(({ info }) => info.required !== false)
        : pendingDeps;
      if (rows.length > 0) {
        setDeps(rows);
        setVisible(true);
      }
    }
    if (pendingCli) {
      setPendingCli(null);
      if (canPromptForCli(pendingCli)) {
        setCli(pendingCli);
        setVisible(true);
      }
    }
  }, [dictating, pendingDeps, pendingCli]);

  // On startup, offer to install/upgrade the CLI if it isn't callable from a
  // terminal or is older than what this app ships (once per launch).
  useEffect(() => {
    let cancelled = false;
    const request = ++cliRequest.current;
    window.electron
      .cliStatus()
      .then((s) => {
        if (!cancelled && request === cliRequest.current && s && canPromptForCli(s)) {
          setPendingCli(s);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // The toolbar CLI button dispatches this event when the CLI isn't installed
  // (or is stale) — re-open the modal with the install/update card even if it
  // was dismissed earlier this session.
  useEffect(() => {
    const handler = () => {
      const request = ++cliRequest.current;
      setPendingCli(null);
      window.electron
        .cliStatus()
        .then((s) => {
          if (request !== cliRequest.current || !s) return;
          if (cliNeedsAttention(s)) {
            setCli(s);
            setCliState('idle');
            setVisible(true);
          }
        })
        .catch(() => {});
    };
    window.addEventListener('biorouter:open-cli-install', handler);
    return () => {
      invalidateCliRequest();
      window.removeEventListener('biorouter:open-cli-install', handler);
    };
  }, [invalidateCliRequest]);

  const handleInstallCli = async () => {
    if (cliState === 'running') return;
    setCliState('running');
    setCliError('');
    let res: Awaited<ReturnType<typeof window.electron.installCli>>;
    try {
      res = await window.electron.installCli();
    } catch (error) {
      setCliError(error instanceof Error ? error.message : 'CLI installation failed');
      setCliState('error');
      return;
    }
    if (!res.success) {
      setCliError(res.error);
      setCliCommand(res.command);
      setCliState('error');
      return;
    }
    setCliOutput(res.output);
    // Verify with a fresh probe rather than assuming success: if a stale
    // `biorouter` sits earlier on PATH than where we just installed, it keeps
    // shadowing the update and the version won't actually change. Tell the user
    // exactly which file to remove instead of falsely reporting success.
    const fresh = (await window.electron.cliStatus().catch(() => null)) as CliStatus | null;
    if (fresh && cliNeedsAttention(fresh)) {
      setCli(fresh);
      setCliState('error');
      setCliError(
        fresh.pathLocation && fresh.needsUpdate
          ? `Updated the bundled copy, but an older \`biorouter\` (${
              fresh.pathVersion ?? 'unknown'
            }) still takes priority on your PATH at ${fresh.pathLocation}. Remove it (e.g. \`rm ${
              fresh.pathLocation
            }\`), then reopen this app.`
          : 'Installed, but the CLI is not resolving on PATH yet. Open a new terminal and try again.'
      );
      return;
    }
    // Success — reflect the now-matching on-PATH binary.
    setCli((c) =>
      c
        ? {
            ...c,
            onPath: true,
            needsUpdate: false,
            brokenOnPath: false,
            pathVersion: c.bundledVersion,
          }
        : c
    );
    setCliState('done');
  };

  // Listen for the push event from main process
  useEffect(() => {
    const handler = (_event: Electron.IpcRendererEvent, ...args: unknown[]) => {
      const payload = args[0] as DependencyEvent;
      if (payload.type === 'check-results' && payload.deps) {
        const missing = missingDependencyRows(payload.deps);
        if (!payload.manual) {
          setPendingDeps(missing);
        } else {
          setPendingDeps(null);
          if (missing.length > 0) {
            setDeps(missing);
            setVisible(true);
          }
        }
      }

      if (payload.type === 'install-start' && payload.dep) {
        setDeps((prev) =>
          prev.map((d) =>
            d.info.name === payload.dep
              ? { ...d, installState: 'running' as InstallState, output: '', errorMsg: '' }
              : d
          )
        );
      }

      if (payload.type === 'install-output' && payload.dep) {
        setDeps((prev) =>
          prev.map((d) =>
            d.info.name === payload.dep ? { ...d, output: d.output + (payload.output ?? '') } : d
          )
        );
        // Auto-scroll
        const el = outputRefs.current[payload.dep];
        if (el) el.scrollTop = el.scrollHeight;
      }

      if ((payload.type === 'install-done' || payload.type === 'recheck-results') && payload.dep) {
        settleInstall(payload.dep);
        setDeps((prev) =>
          prev.map((d) => {
            if (d.info.name !== payload.dep) return d;
            if (payload.installed) {
              return {
                ...d,
                installState: 'done' as InstallState,
                info: { ...d.info, installed: true, version: payload.version ?? null },
              };
            }
            return {
              ...d,
              installState: 'error' as InstallState,
              errorMsg:
                'Install completed but tool still not detected. Try opening a new terminal and re-running Biorouter.',
            };
          })
        );
      }

      if (payload.type === 'install-error' && payload.dep) {
        settleInstall(payload.dep);
        setDeps((prev) =>
          prev.map((d) =>
            d.info.name === payload.dep
              ? {
                  ...d,
                  installState: 'error' as InstallState,
                  errorMsg: payload.error ?? 'Unknown error',
                }
              : d
          )
        );
      }
    };

    return window.electron.on('dependency-event', handler);
  }, []);

  // Auto-dismiss when all are installed
  useEffect(() => {
    if (deps.length > 0 && deps.every((d) => d.installState === 'done' || d.info.installed)) {
      const t = setTimeout(() => setVisible(false), 1500);
      return () => clearTimeout(t);
    }
    return undefined;
  }, [deps]);

  /** Resolves when the install reaches a terminal state, not when it starts. */
  const handleInstall = async (depName: string): Promise<void> => {
    // Guard on the LIVE waiter map, not on `deps`.
    //
    // `handleInstallAll` calls this closure repeatedly across the whole batch, so
    // its `deps` is frozen at the render where the button was clicked and still
    // reads "idle" for a dependency the user has since started by hand from its
    // own row. That let two package managers run at once and fight over one lock,
    // and orphaned the first install's waiter. The ref is the only view of what is
    // actually in flight right now.
    if (installWaiters.current[depName]) return;
    if (deps.some((dep) => dep.info.name === depName && dep.installState === 'running')) return;

    const finished = new Promise<void>((resolve) => {
      installWaiters.current[depName] = resolve;
    });

    try {
      const res = await window.electron.installDependency(depName);
      if (res && 'error' in res) throw new Error(res.error);
    } catch (error) {
      settleInstall(depName);
      setDeps((prev) =>
        prev.map((dep) =>
          dep.info.name === depName
            ? {
                ...dep,
                installState: 'error',
                errorMsg: error instanceof Error ? error.message : 'Dependency installation failed',
              }
            : dep
        )
      );
      return;
    }

    await finished;
  };

  const handleOpenUrl = (url: string) => {
    if (url) window.electron.openExternal(url);
  };

  // Hand the failure to a fresh chat with shell access. New window, not this
  // one — the user hit this mid-task and should not lose the chat they were in.
  const handleDebugDependency = (dep: DepState) => {
    void launchDependencyDebugSession({
      kind: 'dependency',
      name: dep.info.name,
      displayName: dep.info.displayName,
      command: dep.info.installCmd,
      output: dep.output,
      error: dep.errorMsg,
      downloadUrl: dep.info.downloadUrl,
      requiresSudo: dep.info.requiresSudo,
    });
  };

  const handleDebugCli = () => {
    void launchDependencyDebugSession({
      kind: 'cli',
      name: 'biorouter',
      displayName: 'Biorouter CLI',
      command: cliCommand ?? 'biorouter setup-path',
      output: cliOutput,
      error: cliError,
    });
  };

  // One click for the whole list. Each install streams its own output and fails
  // independently, so a dependency that needs a hand does not stop the others.
  const handleInstallAll = async () => {
    // Same predicate as `installableCount`, so the button's number and what the
    // batch actually attempts can never disagree.
    const pending = deps.filter(isBatchInstallable);
    for (const dep of pending) {
      await handleInstall(dep.info.name);
    }
  };

  const showCli = cliNeedsAttention(cli) && cliState !== 'done';
  // Fixing an existing entry (stale version or broken/dangling) vs a first
  // install. `needsUpdate` implies it's on PATH; `brokenOnPath` means an entry
  // exists but won't run.
  const cliIsUpdate = !!cli && (cli.needsUpdate || cli.brokenOnPath);
  const cliButtonLabel = cli?.brokenOnPath ? 'Reinstall' : cliIsUpdate ? 'Update' : 'Install';
  const cliProgressLabel = cli?.brokenOnPath
    ? 'Reinstalling…'
    : cliIsUpdate
      ? 'Updating…'
      : 'Installing…';
  const isBusy = cliState === 'running' || deps.some((dep) => dep.installState === 'running');
  const installableCount = deps.filter(isBatchInstallable).length;
  if (!visible || (deps.length === 0 && !cli)) return null;

  const allDone =
    deps.length > 0 && deps.every((d) => d.installState === 'done' || d.info.installed);
  // One coral button per view (spec principle 7). "Install all" is the primary whenever it is
  // shown; otherwise the one install action on screen is, and with two or more single actions
  // and no batch none of them is: every row action is `secondary`. The conditions are the ones
  // each button below renders on.
  const showInstallAll = installableCount > 1 && !allDone;
  const cliButtonShown = showCli && cliState !== 'running';
  const rowInstallsShown = deps.filter(
    (d) =>
      !(d.installState === 'done' || d.info.installed) &&
      d.installState !== 'running' &&
      hasInstaller(d.info)
  ).length;
  const singlePrimary = !showInstallAll && rowInstallsShown + (cliButtonShown ? 1 : 0) === 1;
  const installVariant = singlePrimary ? 'default' : 'secondary';
  // `required: false` marks a tool only some features use (the Rust toolchain,
  // today). The header used to call every listed tool required and say "Install
  // them to continue" when only optional ones were missing, while `biorouter
  // doctor` called the same tool optional.
  const anyRequired = deps.some((d) => d.info.required !== false);
  const handleDismiss = () => {
    if (isBusy) return;
    sessionStorage.setItem('cli-install-dismissed', '1');
    if (cli && cliIsUpdate) localStorage.setItem(cliDismissKey(cli), '1');
    invalidateCliRequest();
    setPendingCli(null);
    setCli(null);
    setDeps([]);
    setVisible(false);
  };

  return (
    <ModalShell
      open={visible}
      onOpenChange={(open) => !open && handleDismiss()}
      // A report with a list: width L. An install in flight makes it
      // `required`, so a backdrop click cannot walk away from a running
      // subprocess whose output is only visible here.
      size="lg"
      purpose={isBusy ? 'required' : 'form'}
      scrollBody
      title={
        deps.length === 0 && cliIsUpdate
          ? cli?.brokenOnPath
            ? 'Repair the Biorouter CLI'
            : 'Update the Biorouter CLI'
          : 'Install missing dependencies'
      }
      // What to do about the tools listed, beside the title; the subtitle says what they are.
      titleInfo={
        deps.length === 0 && cliIsUpdate ? undefined : (
          <InfoTip
            label={DEPENDENCY_COPY.tipLabel}
            help={anyRequired ? DEPENDENCY_COPY.requiredTip : DEPENDENCY_COPY.optionalTip}
          />
        )
      }
      subtitle={
        // The one sentence that says why (FR-S-7): the footer used to repeat it ("Biorouter
        // features may be limited…", "Updating keeps the terminal CLI in sync…"). A command in it
        // is drawn as code, not as Markdown backticks.
        <InlineCodeText
          text={
            deps.length === 0 && cliIsUpdate
              ? cli?.brokenOnPath
                ? 'The `biorouter` on your PATH no longer runs. Reinstall it from this app.'
                : 'Your terminal `biorouter` is older than this app. Update it to match.'
              : anyRequired
                ? DEPENDENCY_COPY.requiredSubtitle
                : DEPENDENCY_COPY.optionalSubtitle
          }
        />
      }
      footer={
        <div className="flex w-full min-w-0 items-center justify-between gap-3">
          {allDone && (
            <p className="min-w-0 text-supporting text-text-muted">All dependencies installed.</p>
          )}
          {/* The footer every dialog on this path draws (FR-R2-2): the way out first, the primary
              at the trailing edge, both on the dialog footer's 32px rung (FR-R1-11). */}
          <div className="ml-auto flex shrink-0 items-center gap-2">
            <Button variant="secondary" onClick={handleDismiss} disabled={isBusy}>
              {allDone ? 'Done' : 'Dismiss'}
            </Button>
            {showInstallAll && (
              <Button variant="default" onClick={handleInstallAll} disabled={isBusy}>
                Install all ({installableCount})
              </Button>
            )}
          </div>
        </div>
      }
    >
      {/* Dep list */}
      <div className="flex flex-col gap-3 py-3">
        {/* Biorouter CLI install card */}
        {(showCli || cliState === 'done') && (
          <div
            // A fill, never an outline (R-27): the status tints carry the state, the 1px border
            // stays transparent so forced colours still draw each box.
            className={`br-fill-surface rounded-container border border-transparent px-4 py-3 ${
              cliState === 'done'
                ? 'bg-background-success/10'
                : cliState === 'error'
                  ? 'bg-background-danger/10'
                  : 'biorouter-modal-panel'
            }`}
          >
            <div className="flex items-center justify-between">
              <div>
                <p className="text-label flex items-center gap-1.5">
                  {cliState === 'done' && <StatusGlyph state="done" />}
                  {cliState === 'error' && <StatusGlyph state="error" />}
                  {cliState === 'running' && <Spinner size={14} className="text-text-muted" />}
                  Biorouter CLI
                </p>
                <p className="text-supporting text-text-muted mt-0.5">
                  {cliState === 'done' ? (
                    <InlineCodeText text="Installed. Open a new terminal and run `biorouter`." />
                  ) : cli?.brokenOnPath ? (
                    <InlineCodeText text="The `biorouter` on your PATH won’t run. Reinstall it." />
                  ) : cliIsUpdate ? (
                    <span className="inline-flex flex-wrap items-center gap-x-1">
                      Update {cli?.pathVersion ?? 'older'}
                      {/* The arrow reads as "to": it stands between the two versions. */}
                      <ArrowRight role="img" aria-label="to" className="size-3.5 shrink-0" />
                      {cli?.bundledVersion ?? 'latest'} to match this app.
                    </span>
                  ) : (
                    <InlineCodeText text="Call `biorouter` from any terminal." />
                  )}
                </p>
              </div>
              {cliState !== 'running' && cliState !== 'done' && (
                <Button
                  variant={installVariant}
                  size="sm"
                  disabled={isBusy}
                  onClick={handleInstallCli}
                >
                  {cliButtonLabel}
                </Button>
              )}
              {cliState === 'running' && (
                <span className="text-supporting text-text-muted">{cliProgressLabel}</span>
              )}
            </div>
            {/* Install output is code: mono at the code role, 12/20. */}
            {cliOutput && (
              <div className="mt-2 font-mono text-code text-text-muted bg-background-well rounded-inner p-2 max-h-28 overflow-y-auto whitespace-pre-wrap break-all">
                {cliOutput}
              </div>
            )}
            {cliState === 'error' && cliError && (
              <div className="mt-2 flex min-w-0 items-start justify-between gap-3">
                <p className="min-w-0 text-supporting text-text-danger">
                  <InlineCodeText text={cliError} />
                </p>
                <HelpTooltip help={DEBUG_HELP}>
                  <Button
                    variant="secondary"
                    size="sm"
                    className="shrink-0"
                    onClick={handleDebugCli}
                  >
                    Debug with Biorouter
                  </Button>
                </HelpTooltip>
              </div>
            )}
          </div>
        )}

        {deps.map(({ info, installState, output, errorMsg }) => {
          const installed = installState === 'done' || info.installed;
          const line = !installed && installState === 'idle' ? installLine(info) : null;
          // A note in prose keeps its first sentence on the row; the rest is its InfoTip, or a
          // Details disclosure under it when it is longer than an InfoTip holds.
          const note = line && !line.command ? splitInstallNote(line.text) : null;
          const showSudo = Boolean(info.requiresSudo) && !installed && installState !== 'running';
          const sudoTipId = idFor('dep-sudo', info.name);
          return (
            <div
              key={info.name}
              className={`br-fill-surface rounded-container border border-transparent px-4 py-3 ${
                installed
                  ? 'bg-background-success/10'
                  : installState === 'error'
                    ? 'bg-background-danger/10'
                    : 'biorouter-modal-panel'
              }`}
            >
              <div className="flex items-center justify-between">
                <div>
                  <p className="text-label flex items-center gap-1.5">
                    {installed && <StatusGlyph state="done" />}
                    {installState === 'error' && <StatusGlyph state="error" />}
                    {installState === 'running' && (
                      <Spinner size={14} className="text-text-muted" />
                    )}
                    {info.displayName}
                    {info.required === false && (
                      <span className="text-supporting font-normal text-text-muted">
                        (optional)
                      </span>
                    )}
                  </p>
                  {installed && info.version && (
                    <p className="text-supporting text-text-muted mt-0.5">{info.version}</p>
                  )}
                  {/* The command Install runs is code (mono, 12/20); a note is prose. */}
                  {line?.command && (
                    <p className="text-code text-text-muted font-mono mt-0.5 break-all">
                      {line.text}
                    </p>
                  )}
                  {note && (
                    <p className="flex min-w-0 flex-wrap items-center text-supporting text-text-muted mt-0.5">
                      <span className="min-w-0">{note.lead}</span>
                      {note.tip ? (
                        <InfoTip label={`installing ${info.displayName}`} help={note.tip} />
                      ) : null}
                    </p>
                  )}
                  {note?.details ? (
                    <Disclosure label={DEPENDENCY_COPY.installNoteDetails(info.displayName)}>
                      <p className="text-supporting text-text-muted">{note.details}</p>
                    </Disclosure>
                  ) : null}
                </div>
                <div className="flex items-center gap-2 shrink-0 ml-3">
                  {!installed && info.downloadUrl && installState !== 'running' && (
                    <HelpTooltip help="Open download page">
                      <Button
                        variant="ghost"
                        size="sm"
                        className="text-text-muted"
                        onClick={() => handleOpenUrl(info.downloadUrl)}
                      >
                        Download
                      </Button>
                    </HelpTooltip>
                  )}
                  {/* Only a row with a real command offers Install (`hasInstaller`). A row
                      in `error` keeps it as the retry: only a command that ran can fail. */}
                  {!installed && installState !== 'running' && hasInstaller(info) && (
                    <Button
                      variant={installVariant}
                      size="sm"
                      // Disabled while ANY install is running. A live row button
                      // during a batch let the user start a second installer for a
                      // dependency the batch had not reached yet, so two package
                      // managers contended for one lock.
                      disabled={isBusy}
                      onClick={() => handleInstall(info.name)}
                      aria-describedby={showSudo ? sudoTipId : undefined}
                    >
                      Install
                    </Button>
                  )}
                  {/* The sudo note was a warning line under every such row; it is the Install
                      button's InfoTip now, and the button's description (owner, 2026-11-13). */}
                  {showSudo && (
                    <InfoTip
                      id={sudoTipId}
                      label={DEPENDENCY_COPY.sudoTipLabel}
                      help={DEPENDENCY_COPY.sudoTip}
                    />
                  )}
                  {installState === 'running' && (
                    <span className="text-supporting text-text-muted">Installing…</span>
                  )}
                </div>
              </div>

              {/* Live output */}
              {output && (
                <div
                  ref={(el) => {
                    outputRefs.current[info.name] = el;
                  }}
                  className="mt-2 font-mono text-code text-text-muted bg-background-well rounded-inner p-2 max-h-28 overflow-y-auto whitespace-pre-wrap break-all"
                >
                  {output}
                </div>
              )}

              {/* Error — always paired with the escape hatch. An error string on
                  its own is a dead end; Biorouter can already read the output,
                  probe the machine and fix it. */}
              {installState === 'error' && errorMsg && (
                <div className="mt-2 flex min-w-0 items-start justify-between gap-3">
                  <p className="min-w-0 text-supporting text-text-danger">{errorMsg}</p>
                  <HelpTooltip help={DEBUG_HELP}>
                    <Button
                      variant="secondary"
                      size="sm"
                      className="shrink-0"
                      onClick={() =>
                        handleDebugDependency({ info, installState, output, errorMsg })
                      }
                    >
                      Debug with Biorouter
                    </Button>
                  </HelpTooltip>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </ModalShell>
  );
}
