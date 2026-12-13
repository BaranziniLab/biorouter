import { useCallback, useEffect, useRef, useState } from 'react';
import type { CatalogDelta, SettingDelta } from '../api';
import {
  forgetSettings,
  recall,
  remember,
  type LastKnownKey,
} from '../components/settings/lastKnown';
import { isSettingId, type SettingId } from './registry.generated';

/**
 * A setting moved outside this window (agent-settings design, "Live propagation").
 *
 * The daemon announces a change it made, or one it saw under it (a hand edit, a
 * `biorouter configure` run), as a `SettingDelta` on the catalog feed. A daemon-owned delta
 * carries no value: this window re-reads the config once, forgets what it last heard for the
 * setting, and fires this event, so an open Settings row reads the new value in place.
 * Window-owned and main-owned deltas carry a value and are the window applier's to apply; they
 * are not handled here.
 */
export const SETTING_CHANGED_EVENT = 'biorouter-setting-changed';

/** One setting that moved: its registry id, and for a keyed family the key. */
export interface SettingChange {
  id: SettingId;
  key?: string;
  /** For a chat-scoped setting, the one chat whose value changed. */
  sessionId?: string;
  /** The journal's id, when a chat made the change. */
  changeId?: string;
}

export interface SettingChangedDetail {
  /** Every registry id that moved, once each. */
  ids: SettingId[];
  changes: SettingChange[];
}

/** `approvals.tool_permission[developer__shell]` → the id and the key. */
export function parseSettingDeltaId(raw: string): { id: string; key?: string } {
  const open = raw.indexOf('[');
  if (open < 0 || !raw.endsWith(']')) return { id: raw };
  return { id: raw.slice(0, open), key: raw.slice(open + 1, -1) };
}

/** Every setting delta a catalog poll carries, in order. */
export function settingDeltasOf(delta: CatalogDelta): SettingDelta[] {
  return (delta.changes ?? []).flatMap((change) => change.settings ?? []);
}

/**
 * The daemon-owned changes among `deltas`, each id known to this build's registry, once each.
 * An id this build does not know (a newer daemon) is dropped: there is no row to update.
 */
export function daemonSettingChanges(deltas: readonly SettingDelta[]): SettingChange[] {
  const seen = new Set<string>();
  const out: SettingChange[] = [];
  for (const delta of deltas) {
    if (delta.owner !== 'daemon') continue;
    const { id, key } = parseSettingDeltaId(delta.id);
    if (!isSettingId(id)) continue;
    const sessionId = delta.sessionId ?? undefined;
    const address = `${id}[${key ?? ''}]@${sessionId ?? ''}`;
    if (seen.has(address)) continue;
    seen.add(address);
    out.push({
      id,
      ...(key === undefined ? {} : { key }),
      ...(sessionId === undefined ? {} : { sessionId }),
      ...(delta.changeId ? { changeId: delta.changeId } : {}),
    });
  }
  return out;
}

export interface SettingDeltaHandlers {
  /**
   * Re-read the daemon's config, once for the whole poll. Resolves when the cache is current or
   * the read failed (a failed read is the caller's to report; the rows still re-read).
   */
  rereadConfig: () => Promise<void>;
  /** Defaults to the window event; injected in tests. */
  announce?: (detail: SettingChangedDetail) => void;
}

/**
 * Apply the daemon-owned setting deltas of one catalog poll: forget what this window last heard
 * for each, re-read the config once, then tell the rows. Returns what was announced, or `null`
 * when nothing here concerned this window (no config read is made then).
 */
export async function handleSettingDeltas(
  deltas: readonly SettingDelta[],
  handlers: SettingDeltaHandlers
): Promise<SettingChangedDetail | null> {
  const changes = daemonSettingChanges(deltas);
  if (changes.length === 0) return null;
  const ids = [...new Set(changes.map((change) => change.id))];
  forgetSettings(ids);
  await handlers.rereadConfig();
  const detail: SettingChangedDetail = { ids, changes };
  (handlers.announce ?? announceSettingChanges)(detail);
  return detail;
}

/** Fire {@link SETTING_CHANGED_EVENT} on this window. */
export function announceSettingChanges(detail: SettingChangedDetail): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent<SettingChangedDetail>(SETTING_CHANGED_EVENT, { detail }));
}

/**
 * Whether an announcement moved any of `ids` as seen from `sessionId`. A chat-scoped change
 * concerns only its own chat: a row for another chat, or for no chat, does not re-read for it.
 */
export function settingChangeConcerns(
  detail: SettingChangedDetail,
  ids: readonly SettingId[],
  sessionId?: string | null
): boolean {
  return detail.changes.some(
    (change) =>
      ids.includes(change.id) && (change.sessionId === undefined || change.sessionId === sessionId)
  );
}

/** Call `onChange` whenever any of `ids` moves (for a chat-scoped id, in `sessionId`). */
export function useSettingChanged(
  ids: SettingId | readonly SettingId[],
  onChange: (detail: SettingChangedDetail) => void,
  sessionId?: string | null
): void {
  const list = typeof ids === 'string' ? [ids] : ids;
  const key = list.join('\n');
  const handler = useRef(onChange);
  handler.current = onChange;
  useEffect(() => {
    const wanted = key.split('\n') as SettingId[];
    const listener = (event: Event) => {
      const detail = (event as CustomEvent<SettingChangedDetail>).detail;
      if (detail && settingChangeConcerns(detail, wanted, sessionId)) handler.current(detail);
    };
    window.addEventListener(SETTING_CHANGED_EVENT, listener);
    return () => window.removeEventListener(SETTING_CHANGED_EVENT, listener);
  }, [key, sessionId]);
}

/**
 * A number that goes up each time any of `ids` moves outside this window. A row that reads a
 * setting puts it in its read effect's dependencies, so the open row reads the new value in place.
 */
export function useSettingRevision(
  ids: SettingId | readonly SettingId[],
  sessionId?: string | null
): number {
  const [revision, setRevision] = useState(0);
  useSettingChanged(ids, () => setRevision((n) => n + 1), sessionId);
  return revision;
}

export interface SettingValueOptions {
  /** The window's last-heard slot, when the row has one (a head start on the next visit). */
  lastKnown?: LastKnownKey;
  /** For a chat-scoped id: the chat this row shows. */
  sessionId?: string | null;
}

export interface SettingValue<T> {
  /** `undefined` until a read has answered (or a last-heard value seeds it). */
  value: T | undefined;
  /** Record a value the person just set here (written through to the last-heard slot). */
  set: (value: T) => void;
  /** Read it again now. */
  reread: () => Promise<void>;
}

/**
 * The value of one registered setting, read with the row's own `read`, and read again whenever
 * the daemon announces that it moved (a chat changed it, or a hand edit did). A failed read keeps
 * what the last one said.
 */
export function useSettingValue<T>(
  id: SettingId,
  read: () => Promise<T>,
  options: SettingValueOptions = {}
): SettingValue<T> {
  const { lastKnown, sessionId } = options;
  const [value, setValue] = useState<T | undefined>(() =>
    lastKnown === undefined ? undefined : recall<T>(lastKnown)
  );
  const readRef = useRef(read);
  readRef.current = read;
  // Only the newest read may land: an older answer that arrives late must not replace it.
  const ticket = useRef(0);

  const reread = useCallback(async () => {
    const mine = ++ticket.current;
    try {
      const next = await readRef.current();
      if (mine !== ticket.current) return;
      if (lastKnown !== undefined) remember(lastKnown, next);
      setValue(next);
    } catch (error) {
      console.warn(`Could not read the setting ${id}:`, error);
    }
  }, [id, lastKnown]);

  const set = useCallback(
    (next: T) => {
      // A value the person set wins over any read still in flight.
      ticket.current += 1;
      if (lastKnown !== undefined) remember(lastKnown, next);
      setValue(next);
    },
    [lastKnown]
  );

  useEffect(() => {
    void reread();
  }, [reread]);

  useSettingChanged(id, () => void reread(), sessionId);

  return { value, set, reread };
}
