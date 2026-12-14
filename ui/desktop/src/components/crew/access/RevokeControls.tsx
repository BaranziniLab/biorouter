import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import { AlertCircle, AlertTriangle, CheckCircle2 } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { Disclosure } from '../../ui/disclosure';
import { NOTE_DETAILS_LABEL, Note } from '../../ui/note';
import { cn } from '../../../utils';
import { accessCopy } from './copy';
import type { RevokeOutcome } from './useCrewGrants';

/**
 * The inline two-step confirmation (ui-redesign-spec, "Dialogs and confirmations": "Revoke chat
 * access — inline two-step"). No modal over the pane: the question replaces the control that asked
 * it, focus lands on the safe choice, and Escape keeps things as they were.
 *
 * `detail` is the one line of consequence under the question; anything more (the steps to take
 * first, say) goes in `details`, behind a closed Details disclosure, as `Note` and
 * `ConfirmationModal` fold it (design.md 9.16).
 */
export function InlineConfirm({
  question,
  detail,
  details,
  detailsLabel = NOTE_DETAILS_LABEL,
  confirmLabel,
  cancelLabel,
  onConfirm,
  onCancel,
  pending = false,
  className,
}: {
  question: string;
  detail?: string;
  /** More than the one line: folded behind a closed disclosure under `detail`. */
  details?: ReactNode;
  /** The disclosure's words, "Details" unless the detail has a better name. */
  detailsLabel?: string;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm(): void;
  onCancel(): void;
  pending?: boolean;
  className?: string;
}) {
  const questionId = useId();
  const keep = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    keep.current?.focus();
    keep.current?.closest('[data-crew-confirm]')?.scrollIntoView?.({ block: 'nearest' });
  }, []);
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'Escape') return;
    event.stopPropagation();
    onCancel();
  };
  return (
    <div
      role="group"
      aria-labelledby={questionId}
      className={cn('flex flex-col gap-2', className)}
      onKeyDown={onKeyDown}
      data-crew-confirm=""
      data-testid="crew-access-inline-confirm"
    >
      <p id={questionId} className="text-label text-text-default">
        {question}
      </p>
      {detail ? <p className="text-supporting text-text-muted">{detail}</p> : null}
      {details !== undefined && details !== null && details !== '' ? (
        <Disclosure label={detailsLabel}>
          {typeof details === 'string' ? (
            <p className="text-supporting text-text-muted">{details}</p>
          ) : (
            details
          )}
        </Disclosure>
      ) : null}
      <div className="flex flex-wrap items-center gap-2">
        <Button ref={keep} type="button" variant="ghost" size="sm" onClick={onCancel}>
          {cancelLabel}
        </Button>
        <Button type="button" size="sm" disabled={pending} onClick={onConfirm}>
          {confirmLabel}
        </Button>
      </div>
    </div>
  );
}

/**
 * The workspace confirmed a revoke this view saw waiting for it (F3): the daemon asked again by
 * itself once the connection was back. A status, not an alert — nothing is wrong any more. With
 * `onDismiss` it carries its own Dismiss: it stays until the person dismisses it or leaves the
 * surface that shows it (final polish NEW-4).
 */
export function RevocationConfirmedNote({
  className,
  onDismiss,
}: {
  className?: string;
  onDismiss?: () => void;
}) {
  return (
    <Note
      tone="success"
      icon={CheckCircle2}
      role="status"
      className={className}
      testId="crew-access-confirmed"
      action={
        onDismiss ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={accessCopy.confirmedDismissName}
            onClick={onDismiss}
          >
            {accessCopy.confirmedDismiss}
          </Button>
        ) : undefined
      }
    >
      {accessCopy.confirmed}
    </Note>
  );
}

/**
 * What a view saw of each revoke, per scope: `waited` once it saw the revoke waiting for the
 * workspace, `dismissed` once the person dismissed its "Confirmed." note. Keyed by the scope object
 * the caller names — the Chat access pane's intent — so it outlives a remount of the same surface,
 * and goes with it: a closed pane, or one opened anew, is a new intent and starts over.
 */
const confirmationMarks = new WeakMap<object, Map<string, 'waited' | 'dismissed'>>();

function marksFor(scope: object): Map<string, 'waited' | 'dismissed'> {
  let marks = confirmationMarks.get(scope);
  if (!marks) {
    marks = new Map();
    confirmationMarks.set(scope, marks);
  }
  return marks;
}

export interface ConfirmedAfterWait {
  /** Show "Confirmed.": this view saw the revoke waiting, and the daemon now says confirmed. */
  shown: boolean;
  /** The person dismissed the note: it does not come back for this revoke in this scope. */
  dismiss(): void;
}

/**
 * Whether a revoke this view saw waiting for the workspace has since been confirmed (F3): shown
 * from the moment `unconfirmed` turns false while `confirmed` holds, for the same `key` (a grant's
 * run), until the person dismisses it. A new key starts over, so a revoke confirmed at once (a 200)
 * never shows it.
 *
 * `scope` is what the memory lives as long as (final polish NEW-4). Live, "Confirmed." was on
 * screen for seven seconds: when Crew reconnected, the offline screen gave way to the channel, the
 * pane's body mounted again, and component state forgot it had ever waited. The Chat access pane
 * passes its pane intent, which lives across that remount and ends when the person closes the pane
 * or opens another. Without a scope the memory is this mount's own.
 */
export function useConfirmedAfterWait(
  key: string | null,
  unconfirmed: boolean,
  confirmed: boolean,
  scope?: object | null
): ConfirmedAfterWait {
  const [own] = useState<object>(() => ({}));
  const holder = scope ?? own;
  const [, changed] = useState(0);
  useEffect(() => {
    if (!key || !unconfirmed) return;
    const marks = marksFor(holder);
    if (marks.get(key) === 'waited') return;
    marks.set(key, 'waited');
    changed((value) => value + 1);
  }, [key, unconfirmed, holder]);
  const dismiss = useCallback(() => {
    if (!key) return;
    marksFor(holder).set(key, 'dismissed');
    changed((value) => value + 1);
  }, [key, holder]);
  const mark = key ? confirmationMarks.get(holder)?.get(key) : undefined;
  return { shown: Boolean(key) && mark === 'waited' && !unconfirmed && confirmed, dismiss };
}

/**
 * What a revoke came to, said once, where the person asked for it. Success is shown only for a
 * confirmed revoke (a 200); a 503 is "stopped on this device"; every other answer is "not revoked"
 * followed by the daemon's own words, and both failures offer Retry.
 */
export function RevokeResultNote({
  outcome,
  chat,
  onRetry,
  retrying = false,
  successActions,
  confirmation = 'offline',
  workspace = null,
  connectAction,
  actions,
  className,
}: {
  outcome: RevokeOutcome;
  /** The chat's title for the success sentence, or `null`. */
  chat: string | null;
  onRetry(): void;
  retrying?: boolean;
  /** Controls after a confirmed revoke (Open chat · Done). */
  successActions?: ReactNode;
  /**
   * For a revoke that stopped only on this device: whether its connection is back, so the daemon
   * is asking the workspace again by itself (`confirming`, F3), or not yet (`offline`). Retry
   * stays either way: it asks now.
   */
  confirmation?: 'confirming' | 'offline';
  /** The workspace, for a note that is the only word on a stopped revoke (AG-F11), or `null`. */
  workspace?: string | null;
  /**
   * A control that connects the grant's connection (a button, whose own click is the person's
   * connect), offered once a Retry found the workspace still out of reach.
   */
  connectAction?: ReactNode;
  /** More ways on, beside Retry, for a note that stands alone (AG-F11). */
  actions?: ReactNode;
  className?: string;
}) {
  // AG-F12: a Retry that answered "stopped on this device" again changed nothing on screen, and the
  // alert, its words unchanged, was not announced again. Each such answer is counted, so the note
  // says the workspace was checked just now, and is mounted afresh to be announced.
  const [checkedAgain, setCheckedAgain] = useState(0);
  const wasRetrying = useRef(false);
  useEffect(() => {
    if (retrying) {
      wasRetrying.current = true;
      return;
    }
    if (!wasRetrying.current) return;
    wasRetrying.current = false;
    if (outcome.kind === 'unconfirmed') setCheckedAgain((count) => count + 1);
  }, [retrying, outcome.kind]);
  if (outcome.kind === 'revoked') {
    return (
      <Note
        tone="success"
        icon={CheckCircle2}
        role="status"
        className={className}
        testId="crew-access-revoked"
      >
        <p>{accessCopy.revoked(chat)}</p>
        {successActions ? <div className="mt-2 flex flex-wrap gap-2">{successActions}</div> : null}
      </Note>
    );
  }
  const retry = (
    <Button type="button" variant="ghost" size="sm" disabled={retrying} onClick={onRetry}>
      {accessCopy.retry}
    </Button>
  );
  if (outcome.kind === 'unconfirmed') {
    const stillOut = confirmation === 'offline' && checkedAgain > 0;
    return (
      <Note
        key={stillOut ? `checked-${checkedAgain}` : 'first'}
        tone="warning"
        icon={AlertTriangle}
        role="alert"
        action={
          <div className="flex flex-wrap items-center gap-2">
            {retry}
            {stillOut ? connectAction : null}
            {actions}
          </div>
        }
        className={className}
        testId="crew-access-unconfirmed"
      >
        <span data-confirmation={confirmation}>
          {confirmation === 'confirming'
            ? accessCopy.confirming
            : stillOut
              ? `${accessCopy.stillUnreachable(workspace)} ${accessCopy.connectToConfirm}`
              : workspace
                ? accessCopy.unconfirmedIn(workspace)
                : accessCopy.unconfirmed}
        </span>
      </Note>
    );
  }
  return (
    <Note
      tone="danger"
      icon={AlertCircle}
      role="alert"
      action={retry}
      className={className}
      testId="crew-access-not-revoked"
    >
      <span>{accessCopy.notRevoked}</span> <span>{outcome.message}</span>
    </Note>
  );
}
