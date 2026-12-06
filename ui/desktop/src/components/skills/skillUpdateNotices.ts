import { useEffect } from 'react';
import type { CatalogDelta, SkillNotice } from '../../api';
import { toastError, toastWarning } from '../../toasts';
import { CATALOG_CHANGED_EVENT } from '../../utils/catalogSubscription';
import { claimSkillNotices } from './skillUpdates';
import { SKILL_UPDATES_COPY } from './copy';

/**
 * Notices about BAAM skill updates, said once per surface (docs/extensions/skill-updates.md,
 * "Notices, said once").
 *
 * The daemon decides what to say and remembers where it was said: this asks it, with the
 * person's proof, for the notices this surface has not shown (`POST /skills/updates/notices/claim`),
 * which marks them shown here, and shows only what comes back. So two windows, a relaunch or a
 * served browser never say the same thing twice, and a caller without a person's proof cannot use
 * a notice up. It reads the daemon over HTTP, so the served page gets it too.
 *
 * It asks on mount, and again when a catalog change carries a skill row that says an update is
 * waiting (`updateAvailable`) or failed (`updateFailed`). An automatic update that went through
 * says nothing at all.
 */

/** Whether a catalog delta carries a skill update notice. */
export function deltaHasSkillNotice(delta: CatalogDelta | undefined): boolean {
  return (delta?.changes ?? []).some((change) =>
    (change.skills ?? []).some(
      (row) => row.change === 'updateAvailable' || row.change === 'updateFailed'
    )
  );
}

/** Open Settings > Skills. The app uses a hash router, so this needs no router hook. */
export function openSkillsSettings(): void {
  if (typeof window !== 'undefined') window.location.hash = '#/skills';
}

/**
 * Show claimed notices: one warning for skills held because the person changed them, with
 * Review, and one error for failures, with "Debug with Biorouter". Several of a kind become one
 * toast.
 */
export function showSkillNotices(notices: SkillNotice[]): void {
  const changed = notices.filter((notice) => notice.kind === 'changed');
  const failed = notices.filter((notice) => notice.kind === 'failed');
  if (changed.length > 0) {
    toastWarning({
      title: SKILL_UPDATES_COPY.noticeChangedTitle(changed.length),
      msg: changed.map((notice) => notice.text).join(' '),
      action: { label: SKILL_UPDATES_COPY.noticeReview, onClick: openSkillsSettings },
    });
  }
  if (failed.length > 0) {
    const ids = failed.map((notice) => notice.installId);
    toastError({
      title: SKILL_UPDATES_COPY.noticeFailedTitle(failed.length),
      msg: failed.map((notice) => notice.text).join(' '),
      debugFailure: {
        kind: 'skill',
        name: ids.join(' '),
        command: `biorouter skill update ${ids.join(' ')}`,
      },
    });
  }
}

/** Claim and show this surface's notices on mount and when a run makes new ones. */
export function useSkillUpdateNotices(): void {
  useEffect(() => {
    // ⚠ No "cancelled" gate on showing: a claim marks its notices shown on this surface, so a
    // claim that returns after an unmount (React.StrictMode runs this effect twice in dev) must
    // still show them, or they are lost here for good. The toast container outlives the shell.
    let inFlight = false;
    const claim = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const notices = await claimSkillNotices();
        if (notices.length > 0) showSkillNotices(notices);
      } finally {
        inFlight = false;
      }
    };
    void claim();
    const onCatalogChanged = (event: Event) => {
      if (deltaHasSkillNotice((event as CustomEvent<CatalogDelta>).detail)) void claim();
    };
    window.addEventListener(CATALOG_CHANGED_EVENT, onCatalogChanged);
    return () => window.removeEventListener(CATALOG_CHANGED_EVENT, onCatalogChanged);
  }, []);
}
