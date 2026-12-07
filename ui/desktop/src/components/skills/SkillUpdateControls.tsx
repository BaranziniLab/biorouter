import type { BaamSummary, SkillUpdateStatus } from '../../api';
import { Button } from '../ui/button';
import { InfoTip } from '../ui/info-tip';
import type { RowActionItem } from '../ui/row-actions';
import { SKILL_UPDATES_COPY } from './copy';
import { backupText, historyLineText, needsPerson, newestFirst, stateLine } from './skillUpdates';

/**
 * The update parts of a skill or bundle row (docs/extensions/skill-updates.md, "Desktop and
 * served page"). A BAAM item shows its version in quiet text and nothing else while it is
 * current; the InfoTip beside it holds the state's one line and the latest history line. Only an
 * item that waits for the person (`changedLocally`, `failed`) shows a line and actions in the row.
 */

/** What a row knows about its updates: the catalog's summary and the last run's status. */
export interface RowUpdates {
  /** The install folder name in Biorouter's own skills root. */
  installId: string;
  summary: BaamSummary | null;
  status: SkillUpdateStatus | null;
  /** The folder has no receipt but is named like a BAAM skill. */
  replaceable: boolean;
}

/** The handlers a row's update controls call. */
export interface RowUpdateHandlers {
  onCheck: () => void;
  onApply: (installId: string) => void;
  onKeep: (installId: string) => void;
  onSetUpdates: (installId: string, updates: 'auto' | 'off') => void;
  onRestore: (installId: string, backup: string) => void;
  onReplace: (installId: string) => void;
  /** Delete every saved copy, after the person confirms. */
  onDeleteSaved: (installId: string) => void;
}

/** Whether the row waits for the person. */
export function rowWaits(updates: RowUpdates | null): boolean {
  return Boolean(updates?.status && needsPerson(updates.status.state));
}

/** The line a waiting row shows in place of its description. */
export function waitingLine(updates: RowUpdates): string {
  return updates.status ? stateLine(updates.status) : '';
}

/**
 * The quiet version and the InfoTip, after the row's name. A bundle row already says its version
 * in its summary line, so it passes `showVersion={false}`.
 */
export function UpdateVersion({
  name,
  updates,
  showVersion = true,
}: {
  name: string;
  updates: RowUpdates | null;
  showVersion?: boolean;
}) {
  if (!updates) return null;
  const { summary, status } = updates;
  // A folder named like a BAAM skill that nothing ties to BAAM says why it never updates.
  if (!summary && status?.state !== 'notTracked') return null;
  const version = showVersion ? (summary?.version ?? status?.installedVersion ?? null) : null;
  const lines = [
    status ? stateLine(status) : SKILL_UPDATES_COPY.automatic,
    status?.latest ? historyLineText(status.latest) : null,
  ].filter((line): line is string => Boolean(line));
  return (
    <>
      {version && (
        <span
          className="shrink-0 text-supporting tabular-nums text-text-muted"
          data-testid="skill-update-version"
        >
          {SKILL_UPDATES_COPY.version(version)}
        </span>
      )}
      <InfoTip
        label={SKILL_UPDATES_COPY.infoLabel(name)}
        help={lines.join(' ')}
        className="shrink-0"
        data-testid="skill-update-info"
      />
    </>
  );
}

/** The row's action and "Keep my version", for a waiting item. */
export function WaitingActions({
  name,
  updates,
  handlers,
}: {
  name: string;
  updates: RowUpdates | null;
  handlers: RowUpdateHandlers;
}) {
  if (!updates || !rowWaits(updates)) return null;
  const status = updates.status!;
  const isSwitch = status.action === 'switch';
  return (
    <div className="flex shrink-0 items-center gap-1.5" data-testid="skill-update-actions">
      <Button
        size="sm"
        variant="secondary"
        aria-label={
          isSwitch ? SKILL_UPDATES_COPY.switchNamed(name) : SKILL_UPDATES_COPY.updateNamed(name)
        }
        onClick={() => handlers.onApply(updates.installId)}
      >
        {isSwitch ? SKILL_UPDATES_COPY.switch : SKILL_UPDATES_COPY.update}
      </Button>
      {status.state === 'changedLocally' && (
        <Button
          size="sm"
          variant="ghost"
          aria-label={SKILL_UPDATES_COPY.keepMineNamed(name)}
          onClick={() => handlers.onKeep(updates.installId)}
        >
          {SKILL_UPDATES_COPY.keepMine}
        </Button>
      )}
    </div>
  );
}

/**
 * The row menu's update items: Check for updates, Stop or Resume automatic updates, Restore
 * previous version (each backup, newest first) and Delete saved copies, and Replace with the BAAM
 * version for a folder without a receipt that is named like a BAAM skill. Empty for a row that is
 * not BAAM's.
 */
export function updateMenuItems(
  updates: RowUpdates | null,
  handlers: RowUpdateHandlers
): RowActionItem[] {
  if (!updates) return [];
  const items: RowActionItem[] = [];
  const { installId, summary, status } = updates;
  const tracked = Boolean(summary || (status && status.state !== 'notTracked'));
  if (tracked) {
    items.push({ label: SKILL_UPDATES_COPY.checkNow, onSelect: handlers.onCheck });
    const stopped = (summary?.updates ?? status?.updates) === 'off';
    if (summary || status?.managed === false) {
      items.push(
        stopped
          ? {
              label: SKILL_UPDATES_COPY.resume,
              onSelect: () => handlers.onSetUpdates(installId, 'auto'),
              testId: 'skill-update-resume',
            }
          : {
              label: SKILL_UPDATES_COPY.stop,
              onSelect: () => handlers.onSetUpdates(installId, 'off'),
              testId: 'skill-update-stop',
            }
      );
    }
  }
  const backups = newestFirst(status?.backups ?? []);
  if (backups.length > 0) {
    items.push({ kind: 'label', label: SKILL_UPDATES_COPY.restore });
    for (const backup of backups) {
      items.push({
        label: backupText(backup),
        onSelect: () => handlers.onRestore(installId, backup.name),
        testId: 'skill-update-restore',
      });
    }
    items.push({
      label: SKILL_UPDATES_COPY.deleteSaved,
      onSelect: () => handlers.onDeleteSaved(installId),
      testId: 'skill-update-delete-saved',
    });
  }
  if (!summary && updates.replaceable) {
    items.push({
      label: SKILL_UPDATES_COPY.replace,
      onSelect: () => handlers.onReplace(installId),
      testId: 'skill-update-replace',
    });
  }
  return items.length > 0 ? [{ kind: 'separator' }, ...items] : [];
}
