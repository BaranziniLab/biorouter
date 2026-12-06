import { useState, useEffect, type ReactNode } from 'react';
import { Button } from '../../ui/button';
import { Note } from '../../ui/note';
import { Progress } from '../../ui/progress';
import { SettingRow } from '../../ui/setting-row';
import {
  initialUpdaterState,
  isReadyPhase,
  reduceUpdaterEvent,
  stateFromSnapshot,
  UPDATE_PHASE_ORDER,
  type UpdaterState,
} from '../../../utils/updaterState';
import { aboutCopy } from './copy';
import { isBrowserSurface } from '../../../utils/surface';
import { ServeUpdateSection } from '../../serveUpdate/ServeUpdateEntryPoints';

// Always point users at the official Biorouter download website (the same place
// the startup update flow directs to) rather than the raw GitHub releases page.
const DOWNLOAD_WEBSITE_URL = 'https://biorouter.ucsf.edu/download';

/**
 * The Version row's status line. Whatever keeps the action busy is always said, whoever started
 * it: a ready update, a check under way and a download in progress (the startup check finds
 * updates before this panel opens, and a dimmed button with no reason beside it reads as
 * broken). The verdicts, "up to date" and a failure, answer a check made HERE, so they show
 * only after one.
 */
function statusLine(state: UpdaterState, checkRequested: boolean): ReactNode {
  switch (state.phase) {
    case 'downloaded':
      return aboutCopy.ready(state.latestVersion);
    case 'preparing':
      return aboutCopy.preparing(state.latestVersion);
    case 'installing':
      return aboutCopy.restarting;
    case 'checking':
      return aboutCopy.checking;
    case 'available':
      return (
        <span className="flex flex-col gap-1">
          <span>
            {aboutCopy.downloading(state.latestVersion)}{' '}
            <span className="tabular-nums">{state.percent}%</span>
          </span>
          <Progress
            size="thin"
            className="max-w-xs"
            label={aboutCopy.downloadingLabel(state.latestVersion)}
            value={state.percent}
            minVisiblePercent={4}
          />
        </span>
      );
    case 'up-to-date':
      return checkRequested ? aboutCopy.upToDate : undefined;
    case 'error':
      return checkRequested ? (
        <span className="text-text-danger">{aboutCopy.failed}</span>
      ) : undefined;
    default:
      return undefined;
  }
}

/**
 * Settings > App > About > Version: the version as the row's value, one action at the
 * trailing edge, and the update's progress as the row's status line (spec §3.13).
 *
 * Drives the same `electron-updater` pipeline as the startup modal: "Check for updates" asks
 * the main process to check GitHub; a newer release downloads in the background while the
 * status line counts it, then "Restart to update" replaces the button. No manual DMG.
 *
 * Returns a fragment: the row (and, after a failure, the error note under it) belong directly
 * to the About section's list.
 */
export default function UpdateSection() {
  // A `biorouter serve` page has no app version and no main-process updater: the
  // daemon reports its own and updates itself (SD-19).
  return isBrowserSurface() ? <ServeUpdateSection /> : <DesktopUpdateSection />;
}

function DesktopUpdateSection() {
  const [currentVersion, setCurrentVersion] = useState('');
  const [state, setState] = useState<UpdaterState>(initialUpdaterState);
  const [checkRequested, setCheckRequested] = useState(false);

  useEffect(() => {
    setCurrentVersion(window.electron.getVersion());

    if (!window.electron?.onUpdaterEvent) return;
    const dispose = window.electron.onUpdaterEvent((payload) => {
      setState((prev) => reduceUpdaterEvent(prev, payload));
    });

    // Recover any in-flight/ready update established before this panel opened.
    // Only an update in hand is adopted: a verdict ("up to date", a failure)
    // answers a check, and this panel shows those only for its own.
    window.electron
      .getUpdateState?.()
      ?.then((snapshot) => {
        if (!snapshot) return;
        const recovered = stateFromSnapshot(snapshot);
        if (recovered.phase !== 'available' && !isReadyPhase(recovered.phase)) return;
        setState((prev) =>
          UPDATE_PHASE_ORDER.indexOf(recovered.phase) > UPDATE_PHASE_ORDER.indexOf(prev.phase)
            ? recovered
            : prev
        );
      })
      .catch(() => {});

    return () => dispose?.();
  }, []);

  const checkForUpdates = async () => {
    setCheckRequested(true);
    setState((prev) => reduceUpdaterEvent(prev, { event: 'checking-for-update' }));
    try {
      const res = await window.electron.checkForUpdates();
      if (res?.error) {
        setState((prev) => reduceUpdaterEvent(prev, { event: 'error', data: res.error }));
      }
      // Success path: the main process emits update-available / -not-available
      // (and download-progress / -downloaded) through onUpdaterEvent.
    } catch (err) {
      setState((prev) =>
        reduceUpdaterEvent(prev, {
          event: 'error',
          data: err instanceof Error ? err.message : 'Unknown error',
        })
      );
    }
  };

  // Awaited: a refused install used to leave the button doing nothing at all.
  const [installRequested, setInstallRequested] = useState(false);
  const handleRestartAndUpdate = async () => {
    setInstallRequested(true);
    try {
      const result = await window.electron?.installUpdate?.();
      if (result && result.ok === false) {
        setState((prev) =>
          reduceUpdaterEvent(prev, {
            event: 'install-failed',
            data: { message: result.error || aboutCopy.failed },
          })
        );
      }
    } catch (err) {
      setState((prev) =>
        reduceUpdaterEvent(prev, {
          event: 'install-failed',
          data: { message: err instanceof Error ? err.message : String(err) },
        })
      );
    }
  };

  const { phase } = state;
  const busy = phase === 'checking' || phase === 'available' || phase === 'preparing';

  const status = statusLine(state, checkRequested || installRequested);

  // Each action names itself: the visible words are the accessible name (label in name).
  const action =
    phase === 'downloaded' || phase === 'installing' ? (
      <Button
        variant="secondary"
        size="sm"
        className={phase === 'installing' ? 'br-action-busy' : undefined}
        aria-disabled={phase === 'installing' || undefined}
        aria-busy={phase === 'installing' || undefined}
        onClick={phase === 'installing' ? undefined : handleRestartAndUpdate}
        aria-label={aboutCopy.restartToUpdate}
      >
        {aboutCopy.restartToUpdate}
      </Button>
    ) : (
      <Button
        variant="secondary"
        size="sm"
        className={busy ? 'br-action-busy' : undefined}
        // A check or download under way is `aria-busy`, not `disabled`: Chromium hands focus to
        // <body> the moment a focused button turns `disabled`, so a keyboard user who pressed
        // Enter here lost their place in the About list (vision round 3, V4-R3-4; the same class
        // as V3-R2-1). The press is ignored here instead, `.br-action-busy` (main.css) dims it,
        // and the status line beside it says what is going on.
        aria-disabled={busy || undefined}
        aria-busy={busy || undefined}
        onClick={busy ? undefined : checkForUpdates}
        aria-label={aboutCopy.checkForUpdates}
      >
        {aboutCopy.checkForUpdates}
      </Button>
    );

  return (
    <>
      <SettingRow
        data-setting-id="elsewhere.updates"
        label={aboutCopy.version}
        help={aboutCopy.versionHelp}
        value={currentVersion || aboutCopy.development}
        valueMono
        status={status}
        data-testid="settings-version-row"
      >
        {action}
      </SettingRow>

      {(checkRequested || installRequested) && phase === 'error' && state.error && (
        // The failure stays visible (principle 2), with the one way forward beside it. The
        // updater's message is a sentence, not code, so it is in the body face (D-33).
        <Note
          tone="danger"
          role="alert"
          className="mt-2"
          action={
            <Button
              variant="secondary"
              size="sm"
              onClick={() => window.open(DOWNLOAD_WEBSITE_URL, '_blank')}
            >
              {aboutCopy.downloadFromSite}
            </Button>
          }
        >
          <span className="break-words">{state.error}</span>
        </Note>
      )}
    </>
  );
}
