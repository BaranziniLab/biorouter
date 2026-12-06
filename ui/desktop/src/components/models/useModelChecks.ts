import { useCallback, useEffect, useRef, useState } from 'react';
import {
  cancelCheckJob,
  checkJob,
  modelsStatus,
  startChecks,
  type CatalogDelta,
  type CheckJobView,
  type CheckTarget,
  type LeftOut,
  type ModelRow,
  type TargetProgress,
} from '../../api';
import { userActionHeaders } from '../../utils/userAction';
import { CATALOG_CHANGED_EVENT } from '../../utils/catalogSubscription';
import { errorMessage } from '../../utils/conversionUtils';
import { modelsPageCopy } from './copy';

/** How often a running check job is read back. */
export const JOB_POLL_MS = 750;
/** How often the rows are read while a check the page did not start is running. */
export const BUSY_STATUS_POLL_MS = 2000;

/** The daemon answers a refusal in plain text, which the client throws as the body itself. */
export function failureText(error: unknown, fallback = 'The request failed.'): string {
  if (typeof error === 'string' && error.trim()) return error.trim();
  return errorMessage(error, fallback);
}

/** `CheckTarget::id` (model_setup/mod.rs): the id `POST /models/checks` takes. */
export function targetId(target: CheckTarget): string {
  switch (target.kind) {
    case 'chat':
      return target.model ? `chat/${target.provider}/${target.model}` : `chat/${target.provider}`;
    case 'coding_agent':
      return `agent/${target.provider}`;
    case 'decision':
      return `decision/${target.provider}/${target.model ?? ''}`;
    case 'speech':
      return `speech/${target.model ?? ''}`;
  }
}

/** Whether a job's target is this row's: a chat check may name the model the row does not. */
export function sameTarget(a: CheckTarget, b: CheckTarget): boolean {
  if (a.kind !== b.kind || a.provider !== b.provider) return false;
  return a.kind === 'chat' || a.kind === 'coding_agent' || (a.model ?? '') === (b.model ?? '');
}

/** A delta the Models page must re-read on: a model change, or a buffer it fell behind. */
export function catalogTouchesModels(delta: CatalogDelta | null | undefined): boolean {
  if (!delta) return true;
  return Boolean(delta.truncated) || (delta.changes ?? []).some((change) => change.models);
}

export interface ModelChecks {
  /** `null` until the first answer. */
  rows: ModelRow[] | null;
  /** The last read failed (the rows on screen, if any, are the previous answer). */
  loadError: string | null;
  /** The last start or stop failed, in the daemon's words. */
  actionError: string | null;
  clearActionError: () => void;
  /** The check job this page started, while it runs and after it ends. */
  job: CheckJobView | null;
  /** The page's job is still running. */
  running: boolean;
  /** Rows the daemon left out of the last start, with why. */
  leftOut: LeftOut[];
  refresh: () => Promise<void>;
  /** Start one job over these target ids. */
  start: (targets: string[]) => Promise<void>;
  /** Stop the page's job. */
  stop: () => Promise<void>;
  /** The page job's progress for a row, while it holds the row's target. */
  progressFor: (row: ModelRow) => TargetProgress | undefined;
}

/**
 * The Models page's one source of truth: `GET /models/status`, re-read on a `models` change on
 * the catalog feed (or a truncated one) and when the page's own check ends, and the check job the
 * page started, read back until it ends. Every request carries `userActionHeaders()`, because a
 * private row comes back reduced without the proof (models page design, "Proofs, door by door").
 */
export function useModelChecks(): ModelChecks {
  const [rows, setRows] = useState<ModelRow[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [job, setJob] = useState<CheckJobView | null>(null);
  const [leftOut, setLeftOut] = useState<LeftOut[]>([]);
  const mounted = useRef(true);
  /** Each read is numbered, so an older answer never lands over a newer one. */
  const readNumber = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const refresh = useCallback(async () => {
    const mine = ++readNumber.current;
    try {
      const answer = await modelsStatus({ headers: await userActionHeaders(), throwOnError: true });
      if (!mounted.current || mine !== readNumber.current) return;
      setRows(answer.data?.rows ?? []);
      setLoadError(null);
    } catch (error) {
      if (!mounted.current || mine !== readNumber.current) return;
      setLoadError(failureText(error));
      setRows((current) => current ?? []);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // A provider, decision or speech model setting written anywhere (this page, a chat's card, a
  // terminal) publishes a `models` change; the rows follow it without a reload.
  useEffect(() => {
    const onChange = (event: Event) => {
      if (catalogTouchesModels((event as CustomEvent<CatalogDelta | undefined>).detail)) {
        void refresh();
      }
    };
    window.addEventListener(CATALOG_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(CATALOG_CHANGED_EVENT, onChange);
  }, [refresh]);

  const jobId = job?.id ?? null;
  const running = job !== null && !job.done;

  // Read the page's job back until it ends, then read the rows once more for the results.
  useEffect(() => {
    if (!jobId || !running) return;
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      try {
        const answer = await checkJob({
          path: { id: jobId },
          headers: await userActionHeaders(),
          throwOnError: true,
        });
        if (cancelled || !mounted.current || !answer.data) return;
        setJob(answer.data);
        if (answer.data.done) void refresh();
      } catch {
        // The job is gone (a daemon restart): stop waiting on it and show what the rows say.
        if (cancelled || !mounted.current) return;
        setJob((current) => (current ? { ...current, done: true } : current));
        void refresh();
      }
    }, JOB_POLL_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [jobId, running, job, refresh]);

  // A check this page did not start (a chat's, a terminal's) shows as Checking… on its row; read
  // the rows again until it ends, so the row moves on without a reload.
  const othersChecking = !running && (rows ?? []).some((row) => row.state === 'checking');
  useEffect(() => {
    if (!othersChecking) return;
    const timer = window.setTimeout(() => void refresh(), BUSY_STATUS_POLL_MS);
    return () => window.clearTimeout(timer);
  }, [othersChecking, rows, refresh]);

  const start = useCallback(async (targets: string[]) => {
    if (targets.length === 0) return;
    setActionError(null);
    try {
      const answer = await startChecks({
        body: { targets },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      if (!mounted.current || !answer.data) return;
      setJob(answer.data.job);
      setLeftOut(answer.data.left_out ?? []);
    } catch (error) {
      if (mounted.current) setActionError(modelsPageCopy.startFailed(failureText(error)));
    }
  }, []);

  const stop = useCallback(async () => {
    if (!jobId) return;
    setActionError(null);
    try {
      const answer = await cancelCheckJob({
        path: { id: jobId },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      if (!mounted.current) return;
      if (answer.data) setJob(answer.data);
      void refresh();
    } catch (error) {
      if (mounted.current) setActionError(modelsPageCopy.stopFailed(failureText(error)));
    }
  }, [jobId, refresh]);

  const progressFor = useCallback(
    (row: ModelRow) => {
      if (!job) return undefined;
      return job.targets.find((progress) => sameTarget(progress.target, row.target));
    },
    [job]
  );

  const clearActionError = useCallback(() => setActionError(null), []);

  return {
    rows,
    loadError,
    actionError,
    clearActionError,
    job,
    running,
    leftOut,
    refresh,
    start,
    stop,
    progressFor,
  };
}

/**
 * A row's state as the page shows it: Checking… while the page's job still holds its target, and
 * the job's own result the moment it lands, before the rows are read again.
 */
export function shownState(row: ModelRow, progress: TargetProgress | undefined): ModelRow['state'] {
  if (!progress) return row.state;
  if (progress.phase !== 'done' && progress.phase !== 'stopped') return 'checking';
  // "Settings changed while checking": the result was not kept, so the rows say what holds.
  if (progress.note || !progress.result)
    return row.state === 'checking' ? 'not_checked' : row.state;
  switch (progress.result?.outcome) {
    case 'passed':
      return 'works';
    case 'warning':
      return 'limited';
    case 'failed':
      return row.state === 'signed_out' ? 'signed_out' : 'needs_attention';
    default:
      return row.state === 'checking' ? 'not_checked' : row.state;
  }
}

/** The check a row's readout shows: the page job's result once it lands, else the row's last. */
export function shownCheck(row: ModelRow, progress: TargetProgress | undefined) {
  if (progress?.result && !progress.note) return progress.result;
  return row.last_check ?? null;
}
