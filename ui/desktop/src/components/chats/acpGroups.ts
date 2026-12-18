import { useCallback, useState } from 'react';
import type { SessionSummary } from '../../api';
import { folderName, homeFolder, normalizeFolder } from '../../utils/folderPath';

export const ACP_CHATS = 'From other apps';

type AcpSource = Pick<SessionSummary, 'acp' | 'working_dir'>;

export function acpProjectLabel({ acp, working_dir }: AcpSource): string {
  if (!acp) return '';
  const folder = normalizeFolder(working_dir);
  const home = homeFolder();
  return (
    acp.project_name ||
    acp.project_id ||
    (folder !== normalizeFolder(home) ? folderName(folder, home) : '')
  );
}

export function acpGroupLabel(session: AcpSource): string {
  if (!session.acp) return '';
  const project = acpProjectLabel(session);
  return project ? `${session.acp.client} · ${project}` : session.acp.client;
}

export function acpGroupKey({ acp, working_dir }: AcpSource): string {
  if (!acp) return '';
  const project = acp.project_id
    ? ['id', acp.project_id]
    : acp.project_name
      ? ['name', acp.project_name]
      : ['folder', normalizeFolder(working_dir)];
  return JSON.stringify([acp.client, ...project]);
}

/** First appearance decides group order and the current display name for a stable project. */
export function groupAcpChats<T extends AcpSource>(sessions: readonly T[]) {
  const groups = new Map<string, { key: string; label: string; sessions: T[] }>();
  for (const session of sessions) {
    const key = acpGroupKey(session);
    if (!key) continue;
    const group = groups.get(key);
    if (group) group.sessions.push(session);
    else groups.set(key, { key, label: acpGroupLabel(session), sessions: [session] });
  }
  return Array.from(groups.values());
}

const SECTION = 'section';
const MAX_SAVED_GROUPS = 200;

function readChoices(storageKey: string): string[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '[]');
    return Array.isArray(raw) ? raw.filter((key) => typeof key === 'string') : [];
  } catch {
    return [];
  }
}

function flip(keys: string[], key: string) {
  return keys.includes(key) ? keys.filter((item) => item !== key) : [...keys, key];
}

/** The section starts closed and its groups open. A query gets its own all-open view. */
export function useAcpExpansion(surface: 'history' | 'sidebar', query: string) {
  const storageKey = `biorouter:${surface}-acp-expansion`;
  const [choices, setChoices] = useState(() => readChoices(storageKey));
  const [search, setSearch] = useState<{ query: string; closed: string[] }>({ query, closed: [] });
  if (search.query !== query) setSearch({ query, closed: [] });

  const isExpanded = useCallback(
    (key = SECTION) =>
      query ? !search.closed.includes(key) : choices.includes(key) === (key === SECTION),
    [choices, query, search]
  );
  const save = useCallback(
    (next: string[]) => {
      const groups = next.filter((item) => item !== SECTION).slice(-MAX_SAVED_GROUPS);
      if (next.includes(SECTION)) groups.push(SECTION);
      setChoices(groups);
      try {
        localStorage.setItem(storageKey, JSON.stringify(groups));
      } catch {
        // The choice still applies in this pane when storage is blocked or full.
      }
    },
    [storageKey]
  );
  const toggle = useCallback(
    (key = SECTION) => {
      if (query) {
        setSearch((current) => ({ query, closed: flip(current.closed, key) }));
      } else {
        save(flip(choices, key));
      }
    },
    [choices, query, save]
  );
  const expandGroup = useCallback(
    (key: string) => {
      const keep = (item: string) => item !== key && item !== SECTION;
      if (query) {
        setSearch((current) => ({ query, closed: current.closed.filter(keep) }));
      } else if (!isExpanded() || !isExpanded(key)) {
        save([...choices.filter(keep), SECTION]);
      }
    },
    [choices, isExpanded, query, save]
  );
  return { isExpanded, toggle, expandGroup };
}
