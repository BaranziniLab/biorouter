import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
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
/** How many of the page's ended jobs are kept for their results; running ones are always kept. */
export const KEPT_ENDED_JOBS = 8;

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
  /**
   * Every check job this page started, oldest first, while they run and after they end. The daemon
   * runs jobs side by side, so a row's Check pressed during Check all is a second job, not a
   * replacement for the first.
   */
  jobs: CheckJobView[];
  /** The newest of them, or `null` before the first. */
  job: CheckJobView | null;
  /** One of the page's jobs is still running. */
  running: boolean;
  /** Rows the daemon left out of the last start, with why. */
  leftOut: LeftOut[];
  refresh: () => Promise<void>;
  /** Start one job over these target ids. */
  start: (targets: string[]) => Promise<void>;
  /** Stop every job of the page's that is still running. */
  stop: () => Promise<void>;
  /** The newest page job's progress for a row, from the newest job that holds the row's target. */
  progressFor: (row: ModelRow) => TargetProgress | undefined;
}

/** Keep every running job and the newest ended ones, so the list cannot grow without bound. */
export function keepJobs(jobs: readonly CheckJobView[]): CheckJobView[] {
  const ended = jobs.filter((job) => job.done);
  const drop = new Set(
    ended.slice(0, Math.max(0, ended.length - KEPT_ENDED_JOBS)).map((j) => j.id)
  );
  return jobs.filter((job) => !drop.has(job.id));
}

/** A job's progress for a row, read from the newest job that holds the row's target. */
export function progressIn(
  jobs: readonly CheckJobView[],
  row: ModelRow
): TargetProgress | undefined {
  for (let index = jobs.length - 1; index >= 0; index -= 1) {
    const found = jobs[index].targets.find((progress) => sameTarget(progress.target, row.target));
    if (found) return found;
  }
  return undefined;
}

/**
 * The Models page's one source of truth: `GET /models/status`, re-read on a `models` change on
 * the catalog feed (or a truncated one) and when one of the page's own checks ends, and every
 * check job the page started, each read back until it ends. Every request carries
 * `userActionHeaders()`, because a private row comes back reduced without the proof (models page
 * design, "Proofs, door by door").
 *
 * The page keeps a list of its jobs, not one: the daemon runs jobs side by side, so a row's Check
 * (or a provider dialog's save) during Check all starts a second job. With one slot the second
 * replaced the first, the first job's rows lost their Checking… chips, and the band's Stop
 * cancelled only the second while the first went on sending keys.
 */
export function useModelChecks(): ModelChecks {
  const [rows, setRows] = useState<ModelRow[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<CheckJobView[]>([]);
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

  const job = jobs.length > 0 ? jobs[jobs.length - 1] : null;
  const running = jobs.some((candidate) => !candidate.done);
  /** The running jobs' ids, which the poll and Stop work on. */
  const runningIds = useMemo(
    () => jobs.filter((candidate) => !candidate.done).map((candidate) => candidate.id),
    [jobs]
  );

  // Read each running job back until it ends, then read the rows once more for the results. The
  // effect runs again after every answer (the list is replaced), which is what paces the polling.
  useEffect(() => {
    if (runningIds.length === 0) return;
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      const answers = await Promise.all(
        runningIds.map(async (id) => {
          try {
            const answer = await checkJob({
              path: { id },
              headers: await userActionHeaders(),
              throwOnError: true,
            });
            return { id, view: answer.data ?? null, gone: false };
          } catch {
            // The job is gone (a daemon restart): stop waiting on it and show what the rows say.
            return { id, view: null, gone: true };
          }
        })
      );
      if (cancelled || !mounted.current) return;
      setJobs((current) =>
        current.map((candidate) => {
          const read = answers.find((answer) => answer.id === candidate.id);
          if (!read) return candidate;
          if (read.gone) return { ...candidate, done: true };
          return read.view ?? candidate;
        })
      );
      if (answers.some((answer) => answer.gone || answer.view?.done)) void refresh();
    }, JOB_POLL_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [runningIds, jobs, refresh]);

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
      const started = answer.data.job;
      setJobs((current) =>
        keepJobs([...current.filter((candidate) => candidate.id !== started.id), started])
      );
      setLeftOut(answer.data.left_out ?? []);
    } catch (error) {
      if (mounted.current) setActionError(modelsPageCopy.startFailed(failureText(error)));
    }
  }, []);

  const stop = useCallback(async () => {
    if (runningIds.length === 0) return;
    setActionError(null);
    // Every running job is stopped, not only the newest: a person pressing Stop means all of it.
    let answers: PromiseSettledResult<Awaited<ReturnType<typeof cancelCheckJob>>>[];
    try {
      const headers = await userActionHeaders();
      answers = await Promise.allSettled(
        runningIds.map((id) => cancelCheckJob({ path: { id }, headers, throwOnError: true }))
      );
    } catch (error) {
      if (mounted.current) setActionError(modelsPageCopy.stopFailed(failureText(error)));
      return;
    }
    if (!mounted.current) return;
    const stopped = new Map<string, CheckJobView>();
    const failures: unknown[] = [];
    for (const answer of answers) {
      if (answer.status === 'rejected') failures.push(answer.reason);
      else if (answer.value.data) stopped.set(answer.value.data.id, answer.value.data);
    }
    if (stopped.size > 0) {
      setJobs((current) => current.map((candidate) => stopped.get(candidate.id) ?? candidate));
    }
    if (failures.length > 0) setActionError(modelsPageCopy.stopFailed(failureText(failures[0])));
    void refresh();
  }, [runningIds, refresh]);

  const progressFor = useCallback((row: ModelRow) => progressIn(jobs, row), [jobs]);

  const clearActionError = useCallback(() => setActionError(null), []);

  return {
    rows,
    loadError,
    actionError,
    clearActionError,
    jobs,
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
