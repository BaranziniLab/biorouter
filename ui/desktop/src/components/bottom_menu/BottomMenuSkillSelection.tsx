import * as React from 'react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  bundleAbout,
  bundleCounts,
  bundleCountText,
  bundleSwitchState,
  keptOffNotice,
  movedChoicesNotice,
  nextEnabled,
  skillCatalogToggleKey,
  useSkillCatalog,
  type SkillCatalogBundleEntry,
  type SkillCatalogEntry,
  type SkillCatalogSkillEntry,
} from '../skills/useSkillCatalog';
import { matchCatalog } from '../skills/searchCatalog';
import { rankEntries, SKILL_NOISE, Weight, type SearchField } from '../baam/search';
import { useConfig } from '../ConfigContext';
import { contextConfigKey, type ContextMeta } from '../settings/contexts/contexts';
import { toastInfo, toastService } from '../../toasts';
import BuiltInBadge from '../ui/BuiltInBadge';
import { InfoTip } from '../ui/info-tip';
import { uiCopy } from '../ui/copy';
import { SKILLS_COPY, TOOLS_COPY } from './copy';
import { SKILLS_COPY as SKILL_LIST_COPY } from '../skills/copy';
import {
  PickerBundle,
  PickerDisclosure,
  PickerPanel,
  PickerRow,
  useBuiltInDisclosure,
} from './PickerPanel';

/** What the skills list needs from its picker state (see `useSkillPicker`). */
export interface SkillPicker {
  sessionId: string | null;
  /** Enabled skills, the chip's share of the Tools count. */
  activeCount: number;
  /**
   * Whether `activeCount` is this chat's: the catalog has answered (or failed)
   * since the chat came into view. Until then the Tools chip shows no number
   * (V2-R7-3).
   */
  answered: boolean;
  query: string;
  setQuery: (query: string) => void;
  entries: SkillCatalogEntry[];
  toggle: (entry: SkillCatalogEntry) => void;
  /**
   * The open bundles by key, each with the rows it shows: all of its skills, or the ones the
   * search found. Optional, like `contexts`: a picker built by hand has closed rows.
   */
  opened?: ReadonlyMap<string, SkillCatalogSkillEntry[]>;
  setOpened?: (entry: SkillCatalogBundleEntry, open: boolean) => void;
  bulk: { label: string; onClick: () => void } | null;
  emptyText: string;
  /**
   * The shipped Contexts, behind a disclosure after the installed skills.
   * Optional so a picker built by hand need not describe them; absent means the
   * section is not drawn (in a chat, until its catalog has answered).
   */
  contexts?: BuiltInContexts;
  /**
   * One line when choices saved under a skill's old name now decide the skill
   * that replaced it (`movedChoicesNotice`). Optional, like `contexts`, so a
   * picker built by hand need not describe it.
   */
  movedNotice?: string | null;
  /**
   * On Home only: one line naming the bundle that keeps a skill off for every
   * new chat, which its own switch cannot clear (`keptOffNotice`). In a chat the
   * chat's own choice decides, so there it is always absent.
   */
  keptOffNotice?: string | null;
}

/** The "Built-in contexts" section of the list (owner, 2026-11-13). */
export interface BuiltInContexts {
  /** The Contexts the search matches; `CONTEXTS` order while browsing. */
  rows: ContextRow[];
  /** How many are on, whatever the search. */
  onCount: number;
  expanded: boolean;
  setExpanded: (expanded: boolean) => void;
  toggle: (row: ContextRow) => void;
}

export interface ContextRow {
  context: ContextMeta;
  /**
   * In a chat, the catalog row the switch writes (a skill, or the
   * `knowledge-bases` bundle); `null` when the catalog lists none. Unused on
   * Home, where the switch is the Context's config key.
   */
  entry: SkillCatalogEntry | null;
  checked: boolean;
  /** In a chat, nothing in its catalog to switch. */
  unavailable: boolean;
  /** A Home write for this row is still in flight. */
  busy: boolean;
}

/** What a person reads on a Context row, then its id: the matcher's fields. */
function contextSearchFields(row: ContextRow): SearchField[] {
  return [
    [row.context.label, Weight.Name],
    [row.context.id, Weight.Name],
    [row.context.description, Weight.Prose],
  ];
}

/**
 * The composer's skill list: state and toggles, without any trigger.
 *
 * ⚠ **Every toggle here goes to the daemon and waits for its answer** (#113).
 * The session branch used to write React state and raise a success toast
 * reading "<skill> enabled for this chat" without calling anything. A control
 * that reports intent as if it were state is worse than no control, so a
 * refusal puts the switch back and says why. There is no success toast at all
 * now (decision 6.9): the switch is the confirmation.
 *
 * The inventory is fetched rather than scanned, for the reason recorded on
 * `useSkillCatalog`: a three-root scan omitted skills bundled inside installed
 * extensions, which the backend has always loaded.
 *
 * @param open whether the list is on screen. Opening it asks the daemon to
 *   rescan, the cheapest honest moment to notice an install made elsewhere.
 */
export function useSkillPicker(sessionId: string | null, { open }: { open: boolean }): SkillPicker {
  const [searchQuery, setSearchQuery] = useState('');
  const catalog = useSkillCatalog(sessionId);
  const { entries, reload, setEnabled } = catalog;

  useEffect(() => {
    if (open) void reload(true);
  }, [open, reload]);

  const applyToggle = useCallback(
    async (keys: string[], enabled: boolean) => {
      const result = await setEnabled(keys, enabled);
      if (result.ok) {
        // Saved, but an old bundle still keeps it off for new chats: the switch
        // reads off again, and this says why. Not an error, so not red.
        if (result.notApplied) {
          toastInfo({ title: SKILL_LIST_COPY.keptOffTitle, msg: result.notApplied });
        }
        return;
      }
      // The reason travels back with the result rather than through hook
      // state, which this callback's captured render would have read stale.
      toastService.error({
        title: SKILLS_COPY.updateFailedTitle,
        msg: SKILLS_COPY.updateFailed(result.error),
      });
    },
    [setEnabled]
  );

  const toggle = useCallback(
    (entry: SkillCatalogEntry) => {
      void applyToggle([skillCatalogToggleKey(entry)], nextEnabled(entry));
    },
    [applyToggle]
  );

  // One matcher, shared with the Skills page, the Browse modals and the
  // model's own search — see `skills/searchCatalog.ts`. This filter used to ask
  // whether the WHOLE query occurred inside one field (QA finding F5), so a
  // phrase naming two installed skills found neither. The list is flat, so the
  // ranking reaches it directly: best match first, catalog order when nothing
  // is typed.
  //
  // ⚠ It also feeds "Enable all", which writes every row left on screen — so a
  // filter that leaks (`R` matching the letter anywhere) is a bulk write over
  // rows the user never asked about, not just a long list.
  const matches = useMemo(() => matchCatalog(entries, searchQuery), [entries, searchQuery]);

  // Bundles are closed until a person opens one, or a search finds something inside it. What the
  // person chose is kept per search, so clearing a search leaves the list as it was.
  const [chosen, setChosen] = useState<ReadonlyMap<string, boolean>>(new Map());
  const [wasOpen, setWasOpen] = useState(open);
  if (wasOpen !== open) {
    setWasOpen(open);
    if (!open) setChosen(new Map());
  }
  const search = searchQuery.trim();
  const opened = useMemo(() => {
    const rows = new Map<string, SkillCatalogSkillEntry[]>();
    for (const { entry, members } of matches) {
      if (entry.kind !== 'bundle' || !entry.members) continue;
      if (chosen.get(JSON.stringify([search, entry.key])) ?? !!members)
        rows.set(entry.key, members ?? entry.members);
    }
    return rows;
  }, [matches, chosen, search]);
  const setOpened = useCallback(
    (entry: SkillCatalogBundleEntry, next: boolean) =>
      setChosen((prev) => new Map(prev).set(JSON.stringify([search, entry.key]), next)),
    [search]
  );

  const rows = useMemo(() => matches.map(({ entry }) => entry), [matches]);
  // What "Enable all" reaches: each row, and for a bundle found by its members only those.
  const filteredEntries = useMemo(
    () => matches.flatMap(({ entry, members }): SkillCatalogEntry[] => members ?? [entry]),
    [matches]
  );

  const activeCount = useMemo(() => entries.filter((e) => e.enabled).length, [entries]);

  // Whether the catalog has answered for THIS chat (V2-R7-3). `useSkillCatalog`
  // keeps what it last held (the previous chat's view, or an empty one at
  // first) until the new chat's read commits, and `loading` cannot say which
  // read settled. So the chat counts as answered once a view, or an error,
  // newer than the one it came into view with has been committed.
  const [openedOn, setOpenedOn] = useState(() => ({ sessionId, entries, error: catalog.error }));
  if (openedOn.sessionId !== sessionId) {
    setOpenedOn({ sessionId, entries, error: catalog.error });
  }
  const answered =
    openedOn.sessionId === sessionId &&
    (entries !== openedOn.entries || (catalog.error !== null && catalog.error !== openedOn.error));
  const visibleEnabledCount = useMemo(
    () => filteredEntries.filter((e) => e.enabled).length,
    [filteredEntries]
  );

  const handleBulkToggle = useCallback(() => {
    if (filteredEntries.length === 0) return;
    const targetEnabled = visibleEnabledCount === 0;
    const keys = [
      ...new Set(
        filteredEntries.filter((e) => e.enabled !== targetEnabled).map(skillCatalogToggleKey)
      ),
    ];
    if (keys.length === 0) return;
    void applyToggle(keys, targetEnabled);
  }, [applyToggle, filteredEntries, visibleEnabledCount]);

  const emptyText = catalog.error
    ? catalog.error
    : catalog.loading
      ? SKILLS_COPY.loading
      : searchQuery
        ? SKILLS_COPY.noMatch
        : SKILLS_COPY.empty;

  /**
   * The shipped Contexts, each with its state (owner, 2026-11-13).
   *
   * - **In a chat** the switch is the per-chat override, `POST /skills/session`
   *   through `setEnabled`, keyed by the skill's name or, for Knowledge, the
   *   bundle's (`skillCatalogToggleKey`). Its state is the catalog's composed
   *   `effective`, in which this chat's own choice beats Settings → Contexts in
   *   both directions (`compose_state`).
   * - **On Home** there is no chat to hold an override, so the switch writes the
   *   Context's config key, exactly as Settings → Contexts does, and the scope
   *   line already says "New chats". Its state is the machine-wide catalog's
   *   answer, which also honours the key Knowledge inherits from `update-soul`.
   *
   * ⚠ Never part of `activeCount`, "Enable all" or the ranked `entries`: on
   * Home those write `skills-config.json`, whose `disabled[]` would make
   * `loadSkill` refuse a Context (see `contexts.ts`).
   */
  const { config, upsert } = useConfig();
  const [homePending, setHomePending] = useState<ReadonlyMap<string, boolean>>(new Map());
  // Home writes for the same key land in the order they were made.
  const homeQueue = useRef<Promise<unknown>>(Promise.resolve());
  const homeTokens = useRef(new Map<string, number>());
  const catalogAnswered = catalog.generation > 0;

  const contextRows = useMemo<ContextRow[]>(
    () =>
      catalog.contexts.map(({ context, entry }) => {
        if (!sessionId) {
          // Before the catalog answers, the key as Settings reads it: absent is on.
          const stored = (config as Record<string, unknown> | undefined)?.[
            contextConfigKey(context.id)
          ];
          return {
            context,
            entry: null,
            checked:
              homePending.get(context.id) ??
              entry?.enabled ??
              (typeof stored === 'boolean' ? stored : true),
            unavailable: false,
            busy: homePending.has(context.id),
          };
        }
        return {
          context,
          entry,
          checked: entry?.enabled ?? false,
          unavailable: entry === null,
          busy: false,
        };
      }),
    [catalog.contexts, sessionId, homePending, config]
  );

  const toggleContext = useCallback(
    (row: ContextRow) => {
      const next = !row.checked;
      if (sessionId) {
        if (row.entry) void applyToggle([skillCatalogToggleKey(row.entry)], next);
        return;
      }
      const id = row.context.id;
      const token = (homeTokens.current.get(id) ?? 0) + 1;
      homeTokens.current.set(id, token);
      setHomePending((prev) => new Map(prev).set(id, next));
      const run = async () => {
        try {
          await upsert(contextConfigKey(id), next, false);
          // The catalog reads the key fresh on every view.
          await reload();
        } catch (error) {
          toastService.error({
            title: SKILLS_COPY.updateFailedTitle,
            msg: SKILLS_COPY.updateFailed(
              error instanceof Error ? error.message : 'the request failed.'
            ),
          });
        } finally {
          if (homeTokens.current.get(id) === token) {
            setHomePending((prev) => {
              const rest = new Map(prev);
              rest.delete(id);
              return rest;
            });
          }
        }
      };
      const queued = homeQueue.current.then(run, run);
      homeQueue.current = queued;
    },
    [applyToggle, reload, sessionId, upsert]
  );

  const matchingContexts = useMemo(
    () =>
      rankEntries(searchQuery, SKILL_NOISE, contextRows, contextSearchFields).hits.map(
        (hit) => hit.entry
      ),
    [contextRows, searchQuery]
  );
  const [contextsExpanded, setContextsExpanded] = useBuiltInDisclosure(
    open,
    searchQuery.trim() !== '' && matchingContexts.length > 0
  );

  return {
    sessionId,
    activeCount,
    answered,
    query: searchQuery,
    setQuery: setSearchQuery,
    entries: rows,
    toggle,
    opened,
    setOpened,
    bulk:
      filteredEntries.length > 0
        ? {
            label:
              visibleEnabledCount === 0
                ? SKILLS_COPY.enableAll(filteredEntries.length)
                : SKILLS_COPY.disableAll(visibleEnabledCount),
            onClick: handleBulkToggle,
          }
        : null,
    emptyText,
    movedNotice: movedChoicesNotice(catalog),
    keptOffNotice: sessionId ? null : keptOffNotice(catalog),
    // In a chat, not before its catalog has answered: until then every row
    // would read as missing.
    contexts:
      sessionId && !catalogAnswered
        ? undefined
        : {
            rows: matchingContexts,
            onCount: contextRows.filter((row) => row.checked).length,
            expanded: contextsExpanded,
            setExpanded: setContextsExpanded,
            toggle: toggleContext,
          },
  };
}

/** The skills list inside the Tools popover. */
export function SkillsPanel({
  picker,
  inputRef,
}: {
  picker: SkillPicker;
  inputRef?: React.Ref<HTMLInputElement>;
}) {
  const contexts = picker.contexts;
  // Drawn while browsing, and under a search only when it matches a Context.
  const showContexts = !!contexts && (picker.query.trim() === '' || contexts.rows.length > 0);
  // A search that found only Contexts is not "No skills found".
  const onlyContextsMatch =
    showContexts && picker.query.trim() !== '' && picker.entries.length === 0;
  return (
    <PickerPanel
      data-testid="tools-skills-panel"
      listLabel={SKILLS_COPY.listLabel}
      searchPlaceholder={SKILLS_COPY.search}
      query={picker.query}
      onQueryChange={picker.setQuery}
      scopeLabel={picker.sessionId ? TOOLS_COPY.scope.thisChat : TOOLS_COPY.scope.newChats}
      scopeHelp={picker.sessionId ? SKILLS_COPY.helpChat : SKILLS_COPY.helpNewChats}
      bulk={picker.bulk}
      emptyText={onlyContextsMatch ? null : picker.emptyText}
      inputRef={inputRef}
      trailing={
        showContexts || picker.movedNotice || picker.keptOffNotice ? (
          <>
            {picker.movedNotice && (
              <p
                data-testid="tools-skills-moved-notice"
                className="px-2 py-1 text-supporting text-text-muted"
              >
                {picker.movedNotice}
              </p>
            )}
            {picker.keptOffNotice && (
              <div
                data-testid="tools-skills-kept-off-notice"
                className="flex min-w-0 items-center px-2 py-1 text-supporting text-text-muted"
              >
                <p className="min-w-0">{picker.keptOffNotice}</p>
                <InfoTip
                  label={SKILL_LIST_COPY.keptOffTipLabel}
                  help={SKILL_LIST_COPY.keptOffTip}
                />
              </div>
            )}
            {showContexts && (
              <PickerDisclosure
                data-testid="tools-builtin-contexts"
                label={SKILLS_COPY.contextsLabel}
                summary={SKILLS_COPY.contextsSummary(contexts.onCount)}
                open={contexts.expanded}
                onOpenChange={contexts.setExpanded}
              >
                {contexts.rows.map((row) => (
                  <PickerRow
                    key={row.context.id}
                    name={row.context.label}
                    checked={row.checked}
                    disabled={row.unavailable}
                    busy={row.busy}
                    onToggle={() => contexts.toggle(row)}
                    note={row.unavailable ? SKILLS_COPY.contextUnavailable : undefined}
                    description={row.context.description}
                  />
                ))}
              </PickerDisclosure>
            )}
          </>
        ) : undefined
      }
    >
      {picker.entries.map((entry) => {
        const row = <SkillRow key={entry.key} entry={entry} onToggle={picker.toggle} />;
        if (entry.kind === 'single' || !entry.members?.length || !picker.setOpened) return row;
        const members = picker.opened?.get(entry.key);
        return (
          <PickerBundle
            key={entry.key}
            name={entry.bundle.displayName}
            count={entry.members.length}
            open={!!members}
            onOpenChange={(open) => picker.setOpened?.(entry, open)}
            row={row}
          >
            {members?.map((member) => (
              <SkillRow key={member.key} entry={member} onToggle={picker.toggle} />
            ))}
          </PickerBundle>
        );
      })}
    </PickerPanel>
  );
}

function SkillRow({
  entry,
  onToggle,
}: {
  entry: SkillCatalogEntry;
  onToggle: (entry: SkillCatalogEntry) => void;
}) {
  if (entry.kind === 'single') {
    const { skill, enabled } = entry;
    // `label` is the extension's own name when the skill was bundled inside one:
    // provenance the picker could not show while it scanned only three roots.
    const from = skill.source.kind === 'extension' ? skill.source.label : undefined;
    return (
      <PickerRow
        name={skill.name}
        checked={enabled}
        onToggle={() => onToggle(entry)}
        badge={skill.builtin ? <BuiltInBadge /> : undefined}
        meta={from}
        // A shipped skill with no description still explains its badge.
        description={skill.description || (skill.builtin ? uiCopy.builtInHelp : undefined)}
      />
    );
  }

  // A bundle: how much of it is on beside its name, and what it is in the tooltip.
  const state = bundleSwitchState(entry.bundle);
  const { total, on } = bundleCounts(entry);
  return (
    <PickerRow
      name={entry.bundle.displayName}
      checked={state === 'on'}
      switchState={state}
      onToggle={() => onToggle(entry)}
      meta={bundleCountText(entry)}
      digits={state === 'some' ? `${on}/${total}` : `${total}`}
      description={bundleAbout(entry.bundle) || undefined}
    />
  );
}
