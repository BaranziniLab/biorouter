import { useCallback, useEffect, useMemo, useState, useRef } from 'react';
import {
  applySkillUpdates,
  checkSkillUpdates,
  checkSelectedSkillUpdates,
  claimSkillUpdateNotices,
  deleteSkillBackups,
  restoreSkillBackup,
  setSkillUpdateSettings,
  skillUpdateHistory,
  skillUpdatesStatus,
} from '../../api';
import type {
  BaamSummary,
  BackupEntry,
  HistoryLine,
  SkillNotice,
  SkillUpdateCheckResponse,
  SkillUpdateStatus,
  SkillUpdatesOverview,
  UpdateState,
} from '../../api';
import { userActionHeaders } from '../../utils/userAction';
import { isBrowserSurface } from '../../utils/surface';
import { SKILL_UPDATES_COPY } from './copy';

/**
 * The renderer's side of BAAM skill updates (docs/extensions/skill-updates.md).
 *
 * The daemon owns every decision: which folder is a BAAM skill, whether an update applies, what
 * a row says. This module reads its answers (`GET /skills/updates`) and sends a person's
 * choices, each with the user-action proof, because the person routes refuse without it
 * (`package_removal_allowed`, SD-21 on a keyless `biorouter serve`). A served page sends no
 * headers of its own: its person is proved by the document's cookie and Fetch Metadata.
 */

/**
 * The headers for a route only a person may use. The desktop proves the person with
 * `X-User-Action`. A served page sends nothing: `userActionHeaders` names the host's provider
 * in a browser (`X-Caller-Provider`), and a request naming a provider is a model, which these
 * routes refuse on every daemon. Sending it refused the page's person whenever the host had a
 * provider configured.
 */
export async function personHeaders(): Promise<Record<string, string>> {
  return isBrowserSurface() ? {} : userActionHeaders();
}

/** The states that wait for a person: the daemon's `UpdateState::needs_person`. */
export function needsPerson(state: UpdateState | null | undefined): boolean {
  return state === 'changedLocally' || state === 'failed';
}

/** The surface whose notices this renderer claims. */
export function noticeSurface(): 'desktop' | 'served' {
  return isBrowserSurface() ? 'served' : 'desktop';
}

/** The one line a row's InfoTip says about its state: the engine's sentence, else ours. */
export function stateLine(
  status: Pick<SkillUpdateStatus, 'state' | 'reason' | 'availableVersion'>
): string {
  if (status.reason) return status.reason;
  const line = SKILL_UPDATES_COPY.state[status.state];
  if (status.state === 'changedLocally' && status.availableVersion) {
    return `${SKILL_UPDATES_COPY.available(status.availableVersion)} ${line}`;
  }
  return line;
}

/** "Dec 5, 2026", in the reader's locale; the raw text when it is not a date. */
export function shortDate(time: string): string {
  const date = new Date(time);
  if (Number.isNaN(date.getTime())) return time;
  return date.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
}

/** One history line as a person reads it: "Dec 5, 2026 · Updated 1.1.0 to 1.2.0". */
export function historyLineText(line: HistoryLine): string {
  const result = SKILL_UPDATES_COPY.historyResult[line.result];
  const versions = SKILL_UPDATES_COPY.fromTo(line.from?.version ?? null, line.to?.version ?? null);
  return [shortDate(line.time), [result, versions].filter(Boolean).join(' ')].join(' · ');
}

/** "12 KB", "3.4 MB". */
export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** A backup as the restore menu names it. */
export function backupText(backup: BackupEntry): string {
  const reason = SKILL_UPDATES_COPY.backupReason[backup.meta.reason];
  return SKILL_UPDATES_COPY.restoreFrom(
    shortDate(backup.meta.time),
    `${reason} · ${sizeText(backup.size)}`
  );
}

/** Backups newest first, as the menu lists them. */
export function newestFirst(backups: BackupEntry[]): BackupEntry[] {
  return [...backups].sort((a, b) => b.meta.time.localeCompare(a.meta.time));
}

/** The error a generated call threw, as one line. */
export function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  return String(error);
}

export async function checkForSkillUpdates(): Promise<SkillUpdateCheckResponse> {
  const response = await checkSkillUpdates<true>({
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data;
}

/** A stale row may have been edited since rendering. Only the daemon may decide to proceed. */
export async function checkSelectedUpdates(ids: string[]): Promise<SkillUpdateCheckResponse> {
  if (!ids.length) throw new Error('Choose at least one skill to update.');
  const response = await checkSelectedSkillUpdates<true>({
    body: { ids },
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data;
}

export async function applyWaitingSkillUpdates(ids: string[]): Promise<SkillUpdatesOverview> {
  // Empty ids approve ALL waiting edits on the daemon.
  if (ids.length !== 1 || !ids[0]) throw new Error('Choose one skill to review.');
  const response = await applySkillUpdates<true>({
    body: { ids },
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data.overview;
}

export async function setSkillUpdates(
  id: string,
  updates: 'auto' | 'off',
  keep = false
): Promise<SkillUpdatesOverview> {
  const response = await setSkillUpdateSettings<true>({
    body: { id, updates, keep },
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data.overview;
}

export async function restoreSkill(id: string, backup?: string): Promise<SkillUpdatesOverview> {
  const response = await restoreSkillBackup<true>({
    body: { id, backup: backup ?? null },
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data.overview;
}

/** Delete saved copies of a skill: the one named, or every one. The skill is not touched. */
export async function deleteSavedCopies(
  id: string,
  backup?: string
): Promise<SkillUpdatesOverview> {
  const response = await deleteSkillBackups<true>({
    body: { id, backup: backup ?? null },
    headers: await personHeaders(),
    throwOnError: true,
  });
  return response.data.overview;
}

/**
 * The copies of the person's own edits among a skill's saved copies: the ones removing the skill
 * keeps (its routine copies go with it).
 */
export function editedCopies(backups: BackupEntry[] | null | undefined): BackupEntry[] {
  return (backups ?? []).filter((entry) => !entry.meta.routine);
}

/**
 * The saved copies no row shows: the copies of the person's edits a removal kept, those an older
 * build's removal left, and those of skills removed outside Biorouter. Listed so they can be put
 * back or deleted.
 */
export function leftoverCopies(
  byId: Map<string, SkillUpdateStatus>,
  installed: Set<string>
): SkillUpdateStatus[] {
  return [...byId.values()]
    .filter((status) => !installed.has(status.installId) && (status.backups?.length ?? 0) > 0)
    .sort((a, b) => a.installId.localeCompare(b.installId));
}

export async function readSkillUpdateHistory(skill?: string): Promise<HistoryLine[]> {
  const response = await skillUpdateHistory<true>({
    query: skill ? { skill } : {},
    throwOnError: true,
  });
  return response.data;
}

/**
 * Claim the notices this surface has not shown, marking them shown there. A refusal (no person
 * proof) or an unreachable daemon claims nothing, and the notices stay for the next surface that
 * can prove a person.
 */
export async function claimSkillNotices(): Promise<SkillNotice[]> {
  try {
    const response = await claimSkillUpdateNotices<true>({
      body: { surface: noticeSurface() },
      headers: await personHeaders(),
      throwOnError: true,
    });
    return response.data ?? [];
  } catch {
    return [];
  }
}

export interface SkillUpdates {
  /** True once the first read settles, failed or not. */
  ready: boolean;
  /** Every BAAM skill's status, by install folder name; empty until read. */
  byId: Map<string, SkillUpdateStatus>;
  /** The install ids that wait for a person. */
  waiting: string[];
  /** Replace what the page shows with an answer a route returned. */
  adopt: (overview: SkillUpdatesOverview) => void;
  reload: () => Promise<void>;
}

/**
 * The update status for the Skills page. Read again whenever `revision` moves: the catalog's
 * generation, which a run moves through its catalog event, so a row's state follows a run
 * another window or the schedule made without a refresh.
 */
export function useSkillUpdates(revision: number): SkillUpdates {
  const [overview, setOverview] = useState<SkillUpdatesOverview | null>(null);
  const [ready, setReady] = useState(false);
  const read = useRef(0);
  const adopt = useCallback((value: SkillUpdatesOverview) => {
    // A read started before the person's decision must never reinstate the old action.
    ++read.current;
    setOverview(value);
    setReady(true);
  }, []);
  const reload = useCallback(async () => {
    const request = ++read.current;
    try {
      const response = await skillUpdatesStatus<true>({ throwOnError: true });
      if (request === read.current) setOverview(response.data);
    } catch {
      // Quiet: the rows keep their versions from the catalog and lose only the state line.
    } finally {
      if (request === read.current) setReady(true);
    }
  }, []);
  useEffect(() => {
    void reload();
  }, [reload, revision]);
  const byId = useMemo(
    () => new Map((overview?.items ?? []).map((item) => [item.installId, item])),
    [overview]
  );
  const waiting = useMemo(
    () => (overview?.items ?? []).filter((item) => needsPerson(item.state)).map((i) => i.installId),
    [overview]
  );
  return { ready, byId, waiting, adopt, reload };
}

/** A catalog row's BAAM summary, if it has one. */
export type { BaamSummary };
