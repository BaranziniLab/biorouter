import { useEffect, useRef } from 'react';
import type { ModelRow, TargetProgress } from '../../api';
import { StatusPill } from '../onboarding/StatusPill';
import { catalogCopy } from '../settings/providers/copy';
import { Button } from '../ui/button';
import { ModelStatusChip } from './ModelStatusChip';
import { ProviderLine, lineFor } from './ProviderLine';
import { rowCopy } from './copy';
import { tierWords } from './tierWords';
import { shownCheck, shownState } from './useModelChecks';
import './models.css';

/**
 * Whether this page may press Check on a row: it is set up, nothing checks it now, and the daemon
 * gave this caller its details. A reduced row is a private one the caller has no private standing
 * for (a `biorouter serve` browser whose operator is Public); the daemon would refuse its check.
 */
export function canCheck(row: ModelRow, state: ModelRow['state']): boolean {
  return state !== 'not_set_up' && state !== 'checking' && !row.reduced;
}

/**
 * What a row's Check does: asks once more when the row's line warns (decision 10 as reversed:
 * the address is shown, and an address that is not the default is said again before a key goes
 * there), else starts at once, because the row already shows where the key goes and the click is
 * the person's.
 */
export function needsConfirm(row: ModelRow): boolean {
  return Boolean(row.destination?.note);
}

/**
 * Under a row's name: where its key goes, or why it cannot be checked from here. `showTier` puts
 * the row's tier and institution before the address, for a section with no catalog tab to say
 * them (the decision models).
 *
 * A row that is not set up sends no key, so it does not say whose saved key it would send (Baseten
 * shares one with its decision models, and was the one such row with a line more than the others).
 * A line that warns about the address stays: it is worth reading before a key is typed.
 */
export function RowLine({ row, showTier = false }: { row: ModelRow; showTier?: boolean }) {
  if (row.reduced) {
    return (
      <span className="br-model-row-note" data-testid={`model-row-note-${row.id}`}>
        {rowCopy.browserPrivate(row.id)}
      </span>
    );
  }
  const line = lineFor(row.destination);
  return (
    <ProviderLine
      {...line}
      note={row.state === 'not_set_up' && !line.warns ? null : line.note}
      tier={showTier ? tierWords(row) : null}
      testId={`provider-line-${row.id}`}
    />
  );
}

export interface ModelRowSlotProps {
  row: ModelRow;
  progress?: TargetProgress;
  /** The row's Check (and its readout card's Check again): the caller decides about the confirm. */
  onCheck: (row: ModelRow) => void;
  /** The inline confirm is open for this row: its Check waits on it. */
  confirming?: boolean;
  now?: number;
}

/** A row's status chip and its one Check button (models page design, "Sections"). */
export function ModelRowSlot({
  row,
  progress,
  onCheck,
  confirming = false,
  now,
}: ModelRowSlotProps) {
  const state = shownState(row, progress);
  const checkable = canCheck(row, state);
  return (
    <div className="br-model-row-slot">
      <ModelStatusChip
        id={row.id}
        name={row.display_name}
        state={state}
        check={shownCheck(row, progress)}
        progress={progress}
        onCheckAgain={checkable ? () => onCheck(row) : undefined}
        now={now}
      />
      {checkable ? (
        <Button
          type="button"
          size="xs"
          variant="ghost"
          onClick={() => onCheck(row)}
          disabled={confirming}
          aria-label={rowCopy.checkName(row.display_name)}
          data-testid={`model-check-${row.id}`}
        >
          {rowCopy.check}
        </Button>
      ) : null}
    </div>
  );
}

/**
 * The chips' column before the page has its rows: what the provider list already says of a set-up
 * row, where its chip is about to be, so the word changes in place and nothing on the row moves.
 */
export function PendingRowSlot() {
  return (
    <div className="br-model-row-slot">
      <span className="br-model-chip-pending">
        <StatusPill tone="success">{catalogCopy.configured}</StatusPill>
      </span>
    </div>
  );
}

export interface CheckConfirmProps {
  row: ModelRow;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * A row whose line warns, after its Check: the row expands in place to the provider with its tier
 * and institution, the warning (which names the address) and two buttons, with **Cancel** focused
 * so Enter does not send the key by accident. The tier words are said here even under a catalog
 * tab, because this is the last thing the person reads before the key goes somewhere unusual.
 */
export function CheckConfirm({ row, onConfirm, onCancel }: CheckConfirmProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    cancelRef.current?.focus();
  }, []);
  return (
    <div
      className="br-model-confirm br-fill-surface"
      role="group"
      aria-label={rowCopy.checkName(row.display_name)}
      data-testid={`model-confirm-${row.id}`}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault();
          onCancel();
        }
      }}
    >
      <p className="br-model-confirm__who" data-testid={`model-confirm-who-${row.id}`}>
        {row.display_name} · {tierWords(row)}
      </p>
      <p className="br-model-confirm__warning">{row.destination?.note}</p>
      <div className="br-model-confirm__actions">
        <Button
          ref={cancelRef}
          type="button"
          size="sm"
          variant="secondary"
          onClick={onCancel}
          data-testid={`model-confirm-cancel-${row.id}`}
        >
          {rowCopy.cancel}
        </Button>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          onClick={onConfirm}
          data-testid={`model-confirm-check-${row.id}`}
        >
          {rowCopy.checkAnyway}
        </Button>
      </div>
    </div>
  );
}
