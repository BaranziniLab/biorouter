import { useState } from 'react';
import { undoSettingChange } from '../../../api';
import { toastError } from '../../../toasts';
import { userActionHeaders } from '../../../utils/userAction';
import { Button } from '../../ui/button';
import {
  type SettingsRowChange,
  type SettingsToolRow,
  settingsRowSection,
  settingsSectionHash,
} from './settingsToolRow';

/** What the row's buttons say. */
export const SETTINGS_ROW_COPY = {
  undo: 'Undo',
  undoName: (label: string) => `Undo the change to ${label}`,
  undone: 'Undone',
  open: 'Open in Settings',
  failed: 'Could not undo',
} as const;

/** The plain-text sentence a refused Undo answers with, or a fallback. */
function refusalOf(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error.trim().slice(0, 300);
  if (error instanceof Error && error.message) return error.message;
  return 'The change was not undone.';
}

/**
 * The buttons of a `settings__change` row in a live chat: Undo for each change that applied,
 * and Open in Settings on the section the call named. History, a run's detail and a shared
 * transcript draw none (`ToolCallWithResponse` mounts this only with `liveChat`).
 */
export function SettingsToolRowActions({
  row,
  sessionId,
}: {
  row: SettingsToolRow;
  sessionId: string;
}) {
  const [busy, setBusy] = useState<string | null>(null);
  const [undone, setUndone] = useState<ReadonlySet<string>>(new Set());
  const section = settingsRowSection(row);
  const many = row.changes.length > 1;

  const undo = async (change: SettingsRowChange) => {
    setBusy(change.changeId);
    try {
      const answer = await undoSettingChange({
        path: { session_id: sessionId, change_id: change.changeId },
        headers: await userActionHeaders(),
      });
      if (answer.error === undefined && answer.response?.ok) {
        setUndone((current) => new Set([...current, change.changeId]));
      } else {
        toastError({ title: SETTINGS_ROW_COPY.failed, msg: refusalOf(answer.error) });
      }
    } catch (error) {
      toastError({ title: SETTINGS_ROW_COPY.failed, msg: refusalOf(error) });
    } finally {
      setBusy(null);
    }
  };

  return (
    <span className="inline-flex flex-wrap items-center gap-2" data-settings-tool-row="">
      {row.changes.map((change) =>
        undone.has(change.changeId) ? (
          <span key={change.changeId} className="text-text-muted">
            {SETTINGS_ROW_COPY.undone}
          </span>
        ) : (
          <Button
            key={change.changeId}
            type="button"
            size="sm"
            variant="link"
            aria-label={SETTINGS_ROW_COPY.undoName(change.label)}
            disabled={busy === change.changeId}
            data-settings-change-id={change.changeId}
            onClick={() => void undo(change)}
          >
            {many ? `${SETTINGS_ROW_COPY.undo} ${change.label}` : SETTINGS_ROW_COPY.undo}
          </Button>
        )
      )}
      {section ? (
        <Button
          type="button"
          size="sm"
          variant="link"
          data-settings-section={section}
          onClick={() => {
            window.location.hash = settingsSectionHash(section);
          }}
        >
          {SETTINGS_ROW_COPY.open}
        </Button>
      ) : null}
    </span>
  );
}
