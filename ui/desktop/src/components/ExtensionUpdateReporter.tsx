/**
 * ExtensionUpdateReporter.tsx
 *
 * Surfaces the background extension updater's results.
 *
 * The updater has been broadcasting `extension-update-event` on a startup timer
 * for some time and **nothing in the renderer listened**. An extension that
 * failed to update — usually on `uv sync`, i.e. a Python dependency that will not
 * build on this machine — failed silently and stayed on its old version, with the
 * only trace a line in a log file the user never opens.
 *
 * Renders nothing. It exists to turn those events into a toast, and to give a
 * failed update the same "Debug with Biorouter" way out that a failed install has.
 *
 * A second source reports BAAM skill updates (`useSkillUpdateNotices`): it reads
 * the daemon over HTTP rather than this Electron channel, so a served browser
 * gets it too, and the daemon remembers which notices each surface has shown.
 */
import { useEffect } from 'react';
import { toastError, toastService, toastWarning } from '../toasts';
import { useSkillUpdateNotices } from './skills/skillUpdateNotices';

/**
 * OP-P0-11: the sentence an update notice adds for the updated extensions whose
 * new bundles shipped no `uv.lock`, so the daemon resolved their packages
 * during the update rather than installing versions their authors pinned.
 */
function unpinnedUpdateNote(names: string[]): string {
  if (names.length === 0) return '';
  if (names.length === 1) {
    return `${names[0]} had no lock file, so its packages were resolved during the update.`;
  }
  const list = `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
  return `${list} had no lock files, so their packages were resolved during the update.`;
}

export default function ExtensionUpdateReporter() {
  useSkillUpdateNotices();
  useEffect(() => {
    // Optional-chained deliberately. This sits in the app shell, so a host that
    // does not provide the channel — headless/browser mode, a partially stubbed
    // `window.electron` in a test — would otherwise take the whole app down over
    // a notification nobody asked for.
    const dispose = window.electron?.onExtensionUpdateEvent?.((event) => {
      // OP-P0-11: the updater held a release that would resolve the packages
      // of an install its author pinned. Only the person's answer sends it.
      if (event.type === 'update-held' && event.heldId) {
        const name = event.displayName || event.ext || 'An extension';
        const heldId = event.heldId;
        toastWarning({
          title: `${name}${event.to ? ` ${event.to}` : ''} was not updated`,
          msg: 'This version has no lock file, so updating would resolve its packages instead of installing the versions its author pinned.',
          action: {
            label: 'Update anyway',
            onClick: async () => {
              const answer = await window.electron?.acceptUnpinnedExtensionUpdate?.(heldId);
              if (answer && 'error' in answer) {
                toastError({ title: `Could not update ${name}`, msg: answer.error });
              }
            },
          },
        });
        return;
      }

      if (event.type === 'update-error') {
        toastError({
          title: `Could not update ${event.displayName || event.ext || 'an extension'}`,
          msg: event.error || 'The update failed.',
          debugFailure: {
            kind: 'extension',
            name: event.ext || 'extension',
            displayName: event.displayName,
            // The updater re-runs `uv sync` after unpacking, and that is where
            // this fails in practice.
            command: 'uv sync',
          },
        });
        return;
      }

      // Successes are worth exactly one line, and only when something changed:
      // "0 extensions updated" on every launch is noise.
      if (event.type === 'all-done' && (event.updatedCount ?? 0) > 0) {
        const n = event.updatedCount ?? 0;
        const note = unpinnedUpdateNote(event.unpinned ?? []);
        toastService.success({
          title: 'Extensions updated',
          msg: `${n} extension${n === 1 ? '' : 's'} updated to the latest version.${note ? ` ${note}` : ''}`,
        });
      }
    });

    // Unsubscribe on unmount. This is NOT belt-and-braces: the comment that
    // used to sit here claimed the reporter was "mounted once, at the app
    // shell, for the life of the window", and that was false twice over. It
    // renders inside `AppLayout`, which sits under `ProviderGuard >
    // ChatProvider`, so the subtree remounts; and React.StrictMode is on in
    // dev, so even a single mount runs this effect twice (effect → cleanup →
    // effect). Every one of those mounts used to add an IPC listener that was
    // never removed, which is the `MaxListenersExceededWarning: 11
    // extension-update-event listeners` measured in #189 — every surviving
    // listener also fires its own duplicate toast.
    //
    // `dispose` is optional-chained for the same reason the subscribe call is:
    // a host without the channel returns nothing to call.
    //
    // One deliberate consequence: while the shell is unmounted — the user is on
    // `/welcome`, `/launcher` or `/configure-providers` — nothing is listening,
    // and an update event broadcast in that window is dropped rather than
    // queued. The leak used to paper over this, because a listener left behind
    // by an earlier mount kept firing into the `ToastContainer`, which lives
    // outside the shell. That is not a behaviour worth keeping a leak for: the
    // updater's own log still has the failure, and a toast for an extension the
    // user cannot see from the onboarding wall is not worth a duplicate for
    // every remount.
    return () => dispose?.();
  }, []);

  return null;
}
