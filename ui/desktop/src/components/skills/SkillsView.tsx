import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { PageHeader } from '../Layout/PageHeader';
import { ReadableContent } from '../Layout/ReadableContent';
import { Button } from '../ui/button';
import { Switch } from '../ui/switch';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { EmptyState } from '../ui/empty-state';
import { FilterInput } from '../ui/filter-input';
import { InfoTip, isTheRowsOwnClick } from '../ui/info-tip';
import { Note } from '../ui/note';
import { ScrollArea } from '../ui/scroll-area';
import { Skeleton } from '../ui/skeleton';
import {
  RowActionMenuItems,
  RowActions,
  RowContextMenu,
  type RowActionItem,
} from '../ui/row-actions';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { Plus, ChevronRight, MoreHorizontal } from '../icons/app-icons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import SkillItem from './SkillItem';
import BuiltInBadge from '../ui/BuiltInBadge';
import AddSkillModal from './AddSkillModal';
import CustomSkillModal from './CustomSkillModal';
import BrowseSkillsModal from '../baam/BrowseSkillsModal';
import { toastSuccess, toastError, toastInfo } from '../../toasts';
import { installSkillPackage, removeSkillPackage } from '../../api';
import type {
  CatalogBundle,
  CatalogSkill,
  SkillUpdateStatus,
  SkillUpdatesOverview,
} from '../../api';
import {
  keptOffNotice,
  movedChoicesNotice,
  skillCatalogToggleKey,
  useSkillCatalog,
  type SkillCatalogEntry,
} from './useSkillCatalog';
import { isBrowseQuery, rankCatalogEntries } from './searchCatalog';
import { withoutStagingNonce } from './skillUtils';
import { extensionDisplayName } from '../settings/extensions/extensionDisplayName';
import { SKILLS_COPY, SKILL_UPDATES_COPY } from './copy';
import SkillUpdateHistoryDialog from './SkillUpdateHistoryDialog';
import {
  UpdateVersion,
  WaitingActions,
  rowWaits,
  updateMenuItems,
  waitingLine,
  type RowUpdateHandlers,
  type RowUpdates,
} from './SkillUpdateControls';
import {
  applyWaitingSkillUpdates,
  checkForSkillUpdates,
  deleteSavedCopies,
  editedCopies,
  errorText,
  leftoverCopies,
  newestFirst,
  restoreSkill,
  setSkillUpdates,
  useSkillUpdates,
} from './skillUpdates';
import ArtifactViewer from '../artifacts/ArtifactViewer';
import { useArtifactPanel } from '../artifacts/useArtifactPanel';
import { useIsMobile } from '../../hooks/use-mobile';
import { CreditTip } from '../baam/CreditTip';
import {
  bundleCredit,
  skillCredit,
  useMarketplaceCredits,
  type CreditsView,
  type ItemCredit,
} from '../baam/credits';
import { CREDITS_COPY } from '../baam/copy';

/**
 * Settings → Skills.
 *
 * ⚠ **The inventory is the daemon's** (#113). This view used to scan
 * `BIOROUTER_SKILLS_DIR` and `OTHER_SKILL_DIRS` itself — three roots against the
 * backend's seven — so BiorOffice's Word/Excel/PowerPoint skills and
 * MarkItDown's converter were loaded by the model and had no row here at all.
 * There is no scanner left; `useSkillCatalog` fetches, and everything below
 * groups what it returns.
 *
 * Deletion goes to the importer's remover, which renames the directory aside
 * before deleting it — so a package leaves in one step rather than emptying out
 * under a catalog scan in flight.
 */
type Group = {
  key: string;
  title: string;
  entries: SkillCatalogEntry[];
};

export default function SkillsView() {
  const catalog = useSkillCatalog(null);
  const movedNotice = movedChoicesNotice(catalog);
  // Settings writes the machine-wide preference, so a skill an old bundle keeps
  // off machine-wide is named here with the bundle (J-P06).
  const keptOff = keptOffNotice(catalog);
  const { entries, reload, setEnabled } = catalog;

  const [isAddModalOpen, setIsAddModalOpen] = useState(false);
  const [isCustomModalOpen, setIsCustomModalOpen] = useState(false);
  const [isBrowseModalOpen, setIsBrowseModalOpen] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<SkillCatalogEntry | null>(null);
  const [isDeleting, setIsDeleting] = useState(false);
  const [searchTerm, setSearchTerm] = useState('');
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  // Where each row came from, in the BAAM page's words; null until it arrives.
  const credits = useMarketplaceCredits();
  // BAAM skill updates (docs/extensions/skill-updates.md): read again whenever the catalog
  // moves, which every update run makes it do.
  const updates = useSkillUpdates(catalog.generation);
  const [reviewOnly, setReviewOnly] = useState(false);
  const [isHistoryOpen, setIsHistoryOpen] = useState(false);
  // The install id whose saved copies wait for "Delete" to be confirmed.
  const [pendingDeleteSaved, setPendingDeleteSaved] = useState<string | null>(null);
  const [isDeletingSaved, setIsDeletingSaved] = useState(false);
  const waitingIds = useMemo(() => new Set(updates.waiting), [updates.waiting]);
  useEffect(() => {
    // Nothing left to review: the filter has nothing to show, so it lets go.
    if (reviewOnly && waitingIds.size === 0) setReviewOnly(false);
  }, [reviewOnly, waitingIds]);
  // The side panel "Show provenance" opens an item's PROVENANCE.md in, the same panel and hook
  // History mounts. Never resizes the window: this is a settings page, not a workspace.
  const artifactPanel = useArtifactPanel({ isMobile: useIsMobile(), allowWindowResize: false });
  const { splitPaneRef, artifact: presentedArtifact, openArtifact } = artifactPanel;
  const showProvenance = useCallback(
    (path: string) => void openArtifact({ kind: 'file', title: 'PROVENANCE.md', path }),
    [openArtifact]
  );

  const toggle = useCallback(
    async (entry: SkillCatalogEntry, enabled: boolean) => {
      const result = await setEnabled([skillCatalogToggleKey(entry)], enabled);
      if (!result.ok) {
        toastError({
          title: displayNameOf(entry),
          msg: SKILLS_COPY.notSaved(result.error),
        });
      } else if (result.notApplied) {
        // Saved, but an old bundle still keeps it off: the switch reads off
        // again, and this says why. Not an error, so not red.
        toastInfo({ title: SKILLS_COPY.keptOffTitle, msg: result.notApplied });
      }
    },
    [setEnabled]
  );

  const groups = useMemo((): Group[] => {
    // One matcher, shared with the composer's picker, the Browse modals and the
    // model's own search — see `searchCatalog.ts`. The filter here used to ask
    // whether the WHOLE query occurred inside one field (QA finding F5).
    // `typeahead`: the word being typed matches the start of a name, so `gg` finds
    // `ggplot` instead of a "No matching skills" that reads as broken (V3-23).
    const ranked = rankCatalogEntries(entries, searchTerm, { typeahead: true }).hits.map(
      (hit) => hit.entry
    );
    // "Review" narrows the list to the skills that wait for the person.
    const visible = reviewOnly
      ? ranked.filter((entry) => {
          const id = biorouterInstallIdOf(entry);
          return id !== null && waitingIds.has(id);
        })
      : ranked;

    // ⚠ **A search is one ranked list, not the provenance headings.** The
    // headings are a grouping, and a grouping discards the rank: a Biorouter
    // skill matching one word of the query would sit above a project skill
    // matching all of them. `BrowseSkillsModal` resolved the same tension the
    // same way, down to the "Matches" heading.
    if (!isBrowseQuery(searchTerm)) {
      return visible.length > 0
        ? [{ key: 'matches', title: SKILLS_COPY.groups.matches, entries: visible }]
        : [];
    }

    const biorouter = visible.filter((e) => sourceOf(e).kind === 'biorouter');
    const project = visible.filter((e) => sourceOf(e).kind === 'project');
    const other = visible.filter((e) => ['claudeHome', 'agentsHome'].includes(sourceOf(e).kind));

    // One group per extension, so a bundled skill says which extension it came
    // from rather than appearing among the user's own installs.
    const byExtension = new Map<string, SkillCatalogEntry[]>();
    for (const entry of visible) {
      const source = sourceOf(entry);
      if (source.kind !== 'extension') continue;
      const label = source.extension ?? source.label;
      byExtension.set(label, [...(byExtension.get(label) ?? []), entry]);
    }

    const out: Group[] = [];
    if (biorouter.length)
      out.push({
        key: 'biorouter',
        title: SKILLS_COPY.groups.biorouter,
        entries: biorouter,
      });
    // The heading names the extension the way every other surface does (principle 10: names, not
    // ids): the config key the catalog reports (`cdwagent`) is read through the one resolver, so
    // it says `CDWAgent` to a screen reader as well as, in caps, to the eye. The groups sit in
    // the order they read, which is not always the order of their keys.
    const extensionGroups = [...byExtension].map(([extension, extensionEntries]) => ({
      key: `extension:${extension}`,
      title: SKILLS_COPY.groups.extension(extensionDisplayName(extension)),
      entries: extensionEntries,
    }));
    extensionGroups.sort((a, b) => a.title.localeCompare(b.title));
    out.push(...extensionGroups);
    if (other.length)
      out.push({
        key: 'other',
        title: SKILLS_COPY.groups.other,
        entries: other,
      });
    if (project.length)
      out.push({
        key: 'project',
        title: SKILLS_COPY.groups.project,
        entries: project,
      });
    return out;
  }, [entries, searchTerm, reviewOnly, waitingIds]);

  const total = groups.reduce((sum, group) => sum + group.entries.length, 0);

  const confirmDelete = async () => {
    if (!pendingDelete) return;
    setIsDeleting(true);
    const entry = pendingDelete;
    try {
      await removeSkillPackage<true>({
        body: {
          id: installedIdOf(entry),
          sourceRoot: sourceRootOf(entry),
        },
        throwOnError: true,
      });
      toastSuccess({
        title: displayNameOf(entry),
        msg: entry.kind === 'bundle' ? SKILLS_COPY.packageRemoved : SKILLS_COPY.skillDeleted,
      });
      await reload(true);
    } catch (err) {
      toastError({
        title: SKILLS_COPY.deleteFailed,
        msg: err instanceof Error ? err.message : SKILLS_COPY.deleteFailedFallback,
      });
    } finally {
      setIsDeleting(false);
      setPendingDelete(null);
    }
  };

  /**
   * Every spelling under which Browse skills may recognise something already on
   * disk — the frontmatter name, the folder, and a bundle's display name.
   *
   * ⚠ **Plus the de-nonced alias of each.** Until `utils/registryDownload`, a
   * marketplace download was staged as `<12 hex>-<asset>.zip` and the importer
   * read that stem as the package id for any archive declaring no name of its
   * own — which every BAAM bundle is. So a `single-cell` bundle installed as
   * `d92c1c985d54-single-cell`, matched none of the registry ids the modal
   * compares against, and was offered for install again on every visit. New
   * installs no longer carry the nonce; this alias is what stops the ones
   * already on disk from being re-installed indefinitely. It adds a name, it
   * never removes one: the package keeps the identity it was installed under.
   */
  const installedIds = useMemo(
    () =>
      new Set(
        entries
          .flatMap((entry) =>
            entry.kind === 'single'
              ? [entry.skill.name, lastPathComponent(entry.skill.slug)]
              : [entry.bundle.name, entry.bundle.displayName]
          )
          .flatMap((value) => [value, withoutStagingNonce(value)])
          .filter((value): value is string => Boolean(value))
          .map((value) => value.toLowerCase())
      ),
    [entries]
  );

  const openFolder = (directory: string) => void window.electron.openDirectoryInExplorer(directory);

  /**
   * A row's updates: only a skill or bundle in Biorouter's own root can be BAAM's, and the
   * engine reads no other root. `replaceable` is a folder without a receipt named like a BAAM
   * skill, which the row may replace with the BAAM version.
   */
  const rowUpdatesOf = (entry: SkillCatalogEntry): RowUpdates | null => {
    const installId = biorouterInstallIdOf(entry);
    if (installId === null) return null;
    const summary = (entry.kind === 'single' ? entry.skill.baam : entry.bundle.baam) ?? null;
    const status = updates.byId.get(installId) ?? null;
    const builtin = entry.kind === 'single' ? entry.skill.builtin : entry.bundle.builtin;
    const replaceable =
      !summary &&
      !builtin &&
      (Boolean(credits?.skills?.[installId]) || status?.state === 'notTracked');
    if (!summary && !status && !replaceable) return null;
    return { installId, summary, status, replaceable };
  };

  const nameOfInstallId = useCallback(
    (installId: string) => {
      const entry = entries.find((e) => biorouterInstallIdOf(e) === installId);
      return entry ? displayNameOf(entry) : installId;
    },
    [entries]
  );

  const { adopt: adoptOverview, reload: reloadUpdates } = updates;
  const updateHandlers = useMemo((): RowUpdateHandlers => {
    // A person's change: the answer replaces the rows' states at once, and the catalog is read
    // again for the versions. A refusal or failure is said, in the error's own words.
    const change = async (
      installId: string,
      work: () => Promise<SkillUpdatesOverview | void>,
      said?: string
    ) => {
      try {
        const overview = await work();
        if (overview) adoptOverview(overview);
        else await reloadUpdates();
        if (said) toastInfo({ title: nameOfInstallId(installId), msg: said });
      } catch (err) {
        toastError({
          title: SKILL_UPDATES_COPY.actionFailed(nameOfInstallId(installId)),
          msg: errorText(err),
        });
      } finally {
        await reload(true);
      }
    };
    return {
      onCheck: () => void checkSkillUpdatesNow(adoptOverview, () => reload(true)),
      onApply: (installId) => void change(installId, () => applyWaitingSkillUpdates([installId])),
      onKeep: (installId) => void change(installId, () => setSkillUpdates(installId, 'off', true)),
      onSetUpdates: (installId, mode) =>
        void change(installId, () => setSkillUpdates(installId, mode)),
      onRestore: (installId, backup) =>
        void change(installId, () => restoreSkill(installId, backup), SKILL_UPDATES_COPY.restored),
      onReplace: (installId) =>
        void change(
          installId,
          async () => {
            // The ordinary install by registry id: the folder is replaced and kept as a backup,
            // and the release lands with a receipt, so it updates from now on.
            await installSkillPackage<true>({
              body: { registryId: installId },
              throwOnError: true,
            });
          },
          SKILL_UPDATES_COPY.replaced
        ),
      onDeleteSaved: (installId) => setPendingDeleteSaved(installId),
    };
  }, [adoptOverview, reloadUpdates, nameOfInstallId, reload]);

  /** Every saved copy of the confirmed install id goes; the skill itself is not touched. */
  const confirmDeleteSaved = async () => {
    const installId = pendingDeleteSaved;
    if (!installId) return;
    setIsDeletingSaved(true);
    try {
      adoptOverview(await deleteSavedCopies(installId));
      toastInfo({ title: nameOfInstallId(installId), msg: SKILL_UPDATES_COPY.deletedSaved });
    } catch (err) {
      toastError({
        title: SKILL_UPDATES_COPY.actionFailed(nameOfInstallId(installId)),
        msg: errorText(err),
      });
    } finally {
      setIsDeletingSaved(false);
      setPendingDeleteSaved(null);
      await reload(true);
    }
  };
  const pendingSavedCount = pendingDeleteSaved
    ? (updates.byId.get(pendingDeleteSaved)?.backups?.length ?? 0)
    : 0;
  // A row's routine copies go with it; the saved copies of the person's edits stay, listed
  // under the copies of removed skills, and the confirmation says so.
  const pendingDeleteId = pendingDelete ? biorouterInstallIdOf(pendingDelete) : null;
  const pendingDeleteCopies = pendingDeleteId
    ? editedCopies(updates.byId.get(pendingDeleteId)?.backups).length
    : 0;

  /** Saved copies of skills no row shows any more, so they can be put back or deleted. */
  const leftovers = useMemo(() => {
    const installed = new Set(
      entries.map(biorouterInstallIdOf).filter((id): id is string => id !== null)
    );
    return leftoverCopies(updates.byId, installed);
  }, [entries, updates.byId]);

  /**
   * Browse skills matches installed rows by the registry id their receipts name, and offers
   * Update on a row whose update waits for the person.
   */
  const installedRegistryIds = useMemo(() => {
    const ids = new Set<string>();
    for (const entry of entries) {
      const summary = entry.kind === 'single' ? entry.skill.baam : entry.bundle.baam;
      if (summary?.registryId) ids.add(summary.registryId.toLowerCase());
    }
    return ids;
  }, [entries]);
  const waitingByRegistryId = useMemo(() => {
    const out = new Map<string, string>();
    for (const id of updates.waiting) {
      const status = updates.byId.get(id);
      if (status?.registryId) out.set(status.registryId.toLowerCase(), id);
    }
    return out;
  }, [updates.waiting, updates.byId]);

  return (
    <MainPanelLayout removeTopPadding>
      {/* The split the side panel needs, built like History's: a column holding the band and the
          list, the panel beside it. `splitPaneRef` goes here because rung 2 measures this box;
          the `data-preview-area` marks are how the grid places the pieces (`main.css`, RUNG 2). */}
      <div
        ref={splitPaneRef}
        {...artifactPanel.splitPaneProps}
        className="relative flex min-h-0 min-w-0 flex-1"
      >
        <div data-preview-area="column" className="flex min-h-0 min-w-0 flex-1 flex-col">
          <div data-preview-area="header" className="flex-shrink-0">
            {/* The band (spec 3.11): title, help, count, the filter and one Add
            menu. It sits OUTSIDE the reading column, so its hairline runs edge
            to edge; only the body below takes the column.

            ⚠ **It also sits OUTSIDE the scroller.** A band inside the scrolling
            box leaves with the first screenful of a long list, and the band IS
            the window's drag region on this route (`routeOwnsTopBand`): with it
            gone there is nothing to drag the window by, and the filter and the
            Add menu go with it. Workflows and the Scheduler pin theirs the same
            way. */}
            <PageHeader
              title={SKILLS_COPY.title}
              info={SKILLS_COPY.info}
              adornment={entries.length > 0 ? entries.length : undefined}
              actions={
                <>
                  {/* ⚠ **One character is a real query here.** The shared
                  matcher's short-term rule (`baam/search.ts`) holds a term
                  under three characters to whole WORDS, so `R` finds the R
                  skills and not every row holding the letter. The filter
                  reports every keystroke; the old find bar's two-character
                  floor once put that query out of reach. */}
                  <FilterInput
                    value={searchTerm}
                    onValueChange={setSearchTerm}
                    label={SKILLS_COPY.filterLabel}
                  />
                  <AddSkillMenu
                    onBrowse={() => setIsBrowseModalOpen(true)}
                    onFromSource={() => setIsAddModalOpen(true)}
                    onWrite={() => setIsCustomModalOpen(true)}
                  />
                  <SkillsPageMenu
                    onCheck={updateHandlers.onCheck}
                    onHistory={() => setIsHistoryOpen(true)}
                  />
                </>
              }
            />
          </div>

          <div data-preview-area="body" className="flex min-h-0 flex-1 flex-col">
            <div data-preview-area="transcript" className="flex min-h-0 flex-1 flex-col">
              <ReadableContent size="chat" className="relative min-h-0 flex-1 px-6">
                <ScrollArea className="h-full">
                  <div className="relative py-4">
                    {catalog.error && (
                      <Note tone="danger" role="alert" className="mb-4">
                        {catalog.error}
                      </Note>
                    )}
                    {movedNotice && (
                      <Note tone="neutral" className="mb-4" testId="skills-moved-notice">
                        {movedNotice}
                      </Note>
                    )}
                    {keptOff && (
                      <Note tone="neutral" className="mb-4" testId="skills-kept-off-notice">
                        <span className="inline-flex flex-wrap items-center">
                          <span>{keptOff}</span>
                          <InfoTip
                            label={SKILLS_COPY.keptOffTipLabel}
                            help={SKILLS_COPY.keptOffTip}
                          />
                        </span>
                      </Note>
                    )}
                    {/* One strip for every skill that waits for the person; Review narrows the
                        list to them (docs/extensions/skill-updates.md). */}
                    {waitingIds.size > 0 && (
                      <Note
                        tone="warning"
                        className="mb-4"
                        testId="skill-updates-strip"
                        action={
                          <Button
                            size="sm"
                            variant="secondary"
                            aria-pressed={reviewOnly}
                            onClick={() => setReviewOnly((on) => !on)}
                          >
                            {reviewOnly ? SKILL_UPDATES_COPY.showAll : SKILL_UPDATES_COPY.review}
                          </Button>
                        }
                      >
                        {SKILL_UPDATES_COPY.needYou(waitingIds.size)}
                      </Note>
                    )}

                    {/* ⚠ Guarded on an EMPTY list, not on `loading` alone. `reload` sets
                  `loading` after every install, delete and `catalog:changed`
                  rescan as well as on first load, so a bare `loading` branch
                  would swap the whole list for skeletons every time a switch
                  was flipped. The three branches stay mutually exclusive
                  without it: skeletons and the empty state both require
                  `total === 0`, and the empty state additionally requires the
                  load to have finished. */}
                    {catalog.loading && !catalog.error && total === 0 && (
                      <div className="biorouter-list-shell br-rows-flat" aria-hidden>
                        <SkillRowSkeleton />
                        <SkillRowSkeleton />
                        <SkillRowSkeleton />
                      </div>
                    )}

                    <div className="flex flex-col gap-6">
                      {groups.map((group) => (
                        <SkillGroup
                          key={group.key}
                          title={group.title}
                          count={group.entries.length}
                        >
                          {group.entries.map((entry) => {
                            // ⚠ Per ENTRY, not per group. A skill an installed
                            // extension supplies is not the user's to delete (the
                            // extension would put it back), and under a query every
                            // provenance is in one "Matches" list, so a flag on the
                            // group would offer Delete on rows that must not have it.
                            const fromExtension = sourceOf(entry).kind === 'extension';
                            return entry.kind === 'bundle' ? (
                              <BundleRow
                                key={entry.key}
                                bundle={entry.bundle}
                                credit={creditOfBundle(credits, entry.bundle)}
                                onShowProvenance={
                                  entry.bundle.creditsFile
                                    ? () => showProvenance(entry.bundle.creditsFile as string)
                                    : undefined
                                }
                                skills={catalog.skills}
                                enabled={entry.enabled}
                                expanded={expanded.has(entry.key)}
                                onExpandToggle={() =>
                                  setExpanded((current) => {
                                    const next = new Set(current);
                                    if (next.has(entry.key)) next.delete(entry.key);
                                    else next.add(entry.key);
                                    return next;
                                  })
                                }
                                onOpen={() => openFolder(entry.bundle.directory)}
                                onDelete={fromExtension ? undefined : () => setPendingDelete(entry)}
                                onToggle={(enabled) => void toggle(entry, enabled)}
                                updates={rowUpdatesOf(entry)}
                                updateHandlers={updateHandlers}
                              />
                            ) : (
                              <SkillItem
                                key={entry.key}
                                skill={entry.skill}
                                credit={skillCredit(credits, entry.skill)}
                                onShowProvenance={
                                  entry.skill.creditsFile
                                    ? () => showProvenance(entry.skill.creditsFile as string)
                                    : undefined
                                }
                                enabled={entry.enabled}
                                onOpen={() => openFolder(entry.skill.directory)}
                                onDelete={fromExtension ? undefined : () => setPendingDelete(entry)}
                                onShare={() => void copySkill(entry.skill)}
                                onToggle={(enabled) => void toggle(entry, enabled)}
                                updates={rowUpdatesOf(entry)}
                                updateHandlers={updateHandlers}
                              />
                            );
                          })}
                        </SkillGroup>
                      ))}
                      {!searchTerm && !reviewOnly && leftovers.length > 0 && (
                        <LeftoverCopies
                          leftovers={leftovers}
                          onRestore={updateHandlers.onRestore}
                          onDelete={(installId) => setPendingDeleteSaved(installId)}
                        />
                      )}
                    </div>

                    {!catalog.loading &&
                      !catalog.error &&
                      total === 0 &&
                      (searchTerm ? (
                        <EmptyState
                          icon={ENTITY_ICONS.skill}
                          title={SKILLS_COPY.noMatchTitle}
                          description={SKILLS_COPY.noMatchDescription}
                          compact
                        />
                      ) : (
                        <EmptyState
                          icon={ENTITY_ICONS.skill}
                          title={SKILLS_COPY.emptyTitle}
                          description={SKILLS_COPY.emptyDescription}
                          actions={
                            <Button variant="link" onClick={() => setIsBrowseModalOpen(true)}>
                              {SKILLS_COPY.browse}
                            </Button>
                          }
                        />
                      ))}
                  </div>
                </ScrollArea>
              </ReadableContent>
            </div>
          </div>
        </div>
        {presentedArtifact && <ArtifactViewer {...artifactPanel.viewerProps} />}
      </div>

      {isAddModalOpen && (
        <AddSkillModal onClose={() => setIsAddModalOpen(false)} onSaved={() => void reload(true)} />
      )}
      {isCustomModalOpen && (
        <CustomSkillModal
          // `null` until the catalog has been read (the daemon's generations start at 1), and
          // when the last read failed: a name it cannot check is not written.
          skills={catalog.error || catalog.generation === 0 ? null : catalog.skills}
          onClose={() => setIsCustomModalOpen(false)}
          onSaved={() => void reload(true)}
        />
      )}
      {isBrowseModalOpen && (
        <BrowseSkillsModal
          onClose={() => setIsBrowseModalOpen(false)}
          onInstalled={() => void reload(true)}
          installedIds={installedIds}
          installedRegistryIds={installedRegistryIds}
          waitingByRegistryId={waitingByRegistryId}
          onUpdate={(installId) => updateHandlers.onApply(installId)}
        />
      )}
      {isHistoryOpen && <SkillUpdateHistoryDialog onClose={() => setIsHistoryOpen(false)} />}

      <ConfirmationModal
        isOpen={pendingDelete !== null}
        title={
          pendingDelete?.kind === 'bundle'
            ? SKILLS_COPY.confirmDeletePackageTitle(pendingDelete.bundle.displayName)
            : SKILLS_COPY.confirmDeleteSkillTitle(pendingDelete ? displayNameOf(pendingDelete) : '')
        }
        message={[
          pendingDelete?.kind === 'bundle'
            ? SKILLS_COPY.confirmDeletePackageMessage(pendingDelete.bundle.skills.length)
            : SKILLS_COPY.confirmDeleteSkillMessage,
          pendingDeleteCopies > 0
            ? SKILLS_COPY.confirmDeleteKeepsEditedCopies(pendingDeleteCopies)
            : '',
        ]
          .filter(Boolean)
          .join(' ')}
        confirmLabel={
          pendingDelete?.kind === 'bundle'
            ? SKILLS_COPY.confirmDeletePackage
            : SKILLS_COPY.confirmDelete
        }
        cancelLabel={SKILLS_COPY.cancel}
        confirmVariant="destructive"
        isSubmitting={isDeleting}
        onConfirm={confirmDelete}
        onCancel={() => setPendingDelete(null)}
      />
      <ConfirmationModal
        isOpen={pendingDeleteSaved !== null}
        title={SKILL_UPDATES_COPY.deleteSavedTitle(
          pendingDeleteSaved ? nameOfInstallId(pendingDeleteSaved) : ''
        )}
        message={SKILL_UPDATES_COPY.deleteSavedMessage(pendingSavedCount)}
        confirmLabel={SKILL_UPDATES_COPY.deleteSavedConfirm}
        cancelLabel={SKILLS_COPY.cancel}
        confirmVariant="destructive"
        isSubmitting={isDeletingSaved}
        onConfirm={confirmDeleteSaved}
        onCancel={() => setPendingDeleteSaved(null)}
      />
    </MainPanelLayout>
  );
}

/**
 * The band's one primary action: a menu of the three ways a skill arrives.
 * Text-only, like every view menu (spec 2.6).
 */
function AddSkillMenu({
  onBrowse,
  onFromSource,
  onWrite,
}: {
  onBrowse: () => void;
  onFromSource: () => void;
  onWrite: () => void;
}) {
  const items: RowActionItem[] = [
    { label: SKILLS_COPY.browse, onSelect: onBrowse },
    { label: SKILLS_COPY.fromSource, onSelect: onFromSource },
    { label: SKILLS_COPY.write, onSelect: onWrite },
  ];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button>
          <Plus aria-hidden />
          {SKILLS_COPY.add}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <RowActionMenuItems items={items} />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The page's `⋯`: Check for skill updates and Update history. Text-only, like the Add menu.
 */
function SkillsPageMenu({ onCheck, onHistory }: { onCheck: () => void; onHistory: () => void }) {
  const items: RowActionItem[] = [
    { label: SKILL_UPDATES_COPY.checkAll, onSelect: onCheck },
    { label: SKILL_UPDATES_COPY.history, onSelect: onHistory, testId: 'skill-update-history-open' },
  ];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          shape="round"
          aria-label={SKILL_UPDATES_COPY.pageMenu}
          data-testid="skills-page-menu"
        >
          <MoreHorizontal aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <RowActionMenuItems items={items} />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * A person's "Check for updates": the daemon checks BAAM now and applies clean updates at once.
 * Nothing is said when a skill changed (its row shows it); a check that found nothing, could not
 * reach BAAM, or waits for a running chat says so in one line.
 */
async function checkSkillUpdatesNow(
  adopt: (overview: SkillUpdatesOverview) => void,
  reload: () => Promise<unknown>
) {
  try {
    const answer = await checkForSkillUpdates();
    adopt(answer.overview);
    const { report } = answer;
    if (answer.deferred) {
      toastInfo({ title: SKILL_UPDATES_COPY.checkedTitle, msg: SKILL_UPDATES_COPY.deferred });
    } else if (report.source !== 'live' && !report.acted) {
      toastInfo({ title: SKILL_UPDATES_COPY.checkedTitle, msg: SKILL_UPDATES_COPY.offline });
    } else if (report.changed.length === 0 && answer.overview.needsYou === 0 && !report.failed) {
      toastInfo({ title: SKILL_UPDATES_COPY.checkedTitle, msg: SKILL_UPDATES_COPY.checkedNothing });
    }
  } catch (err) {
    toastError({ title: SKILL_UPDATES_COPY.checkedTitle, msg: errorText(err) });
  } finally {
    await reload();
  }
}

/**
 * One provenance group: a caps label carrying its count (Crew's form, no dot),
 * then the rows. The label is inset to the rows' text so the two share a left
 * edge.
 */
function SkillGroup({
  title,
  count,
  children,
}: {
  title: string;
  count: number;
  children: React.ReactNode;
}) {
  const headingId = useId();
  return (
    <section aria-labelledby={headingId} className="min-w-0">
      <h2 id={headingId} className="mb-1 truncate px-3 text-caps text-text-muted">
        {title} <span className="tabular-nums">{count}</span>
      </h2>
      {/* Told apart by space and the hover wash, not a line under each row
          (R-27; `.br-rows-flat` is the shared opt-out, main.css). */}
      <div className="biorouter-list-shell br-rows-flat">{children}</div>
    </section>
  );
}

/**
 * Saved copies of skills that are no longer installed: one row each, with Put back (the newest
 * copy) and Delete. Shown only while there are some.
 */
function LeftoverCopies({
  leftovers,
  onRestore,
  onDelete,
}: {
  leftovers: SkillUpdateStatus[];
  onRestore: (installId: string, backup: string) => void;
  onDelete: (installId: string) => void;
}) {
  const headingId = useId();
  return (
    <section aria-labelledby={headingId} className="min-w-0" data-testid="skill-leftover-copies">
      <h2 id={headingId} className="mb-1 flex items-center px-3 text-caps text-text-muted">
        <span className="truncate">
          {SKILL_UPDATES_COPY.leftoverTitle}{' '}
          <span className="tabular-nums">{leftovers.length}</span>
        </span>
        <InfoTip label={SKILL_UPDATES_COPY.leftoverTitle} help={SKILL_UPDATES_COPY.leftoverInfo} />
      </h2>
      <div className="biorouter-list-shell br-rows-flat">
        {leftovers.map((status) => {
          const newest = newestFirst(status.backups ?? [])[0];
          return (
            <div
              key={status.installId}
              className="biorouter-list-row flex items-center gap-3 px-3 py-2"
            >
              <div className="min-w-0 flex-1">
                <div className="truncate text-body text-text-default">{status.installId}</div>
                <div className="truncate text-supporting text-text-muted">
                  {SKILL_UPDATES_COPY.leftoverCount(status.backups?.length ?? 0)}
                </div>
              </div>
              <Button
                size="sm"
                variant="secondary"
                aria-label={SKILL_UPDATES_COPY.leftoverRestoreNamed(status.installId)}
                disabled={!newest}
                onClick={() => newest && onRestore(status.installId, newest.name)}
              >
                {SKILL_UPDATES_COPY.leftoverRestore}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                aria-label={SKILL_UPDATES_COPY.leftoverDeleteNamed(status.installId)}
                onClick={() => onDelete(status.installId)}
              >
                {SKILL_UPDATES_COPY.deleteSavedConfirm}
              </Button>
            </div>
          );
        })}
      </div>
    </section>
  );
}

// ---------------------------------------------------------------------------

/**
 * Loading is rows that are the shape of rows, not a "Loading skills…" line in
 * the middle of an empty column — the same construction the Scheduler uses.
 */
function SkillRowSkeleton() {
  return (
    <div className="biorouter-list-row flex items-center gap-3 px-3 py-2.5">
      <div className="min-w-0 flex-1">
        <Skeleton className="h-4 w-40" />
        <Skeleton className="mt-1 h-3 w-64" />
      </div>
    </div>
  );
}

function sourceOf(entry: SkillCatalogEntry) {
  return entry.kind === 'single' ? entry.skill.source : entry.bundle.source;
}

function sourceRootOf(entry: SkillCatalogEntry): string {
  return entry.kind === 'single' ? entry.skill.sourceRoot : entry.bundle.sourceRoot;
}

function displayNameOf(entry: SkillCatalogEntry): string {
  return entry.kind === 'single' ? entry.skill.name : entry.bundle.displayName;
}

/**
 * The directory name to remove.
 *
 * ⚠ The **installed directory**, not the frontmatter name. A skill stored in
 * `run-gwas/` may declare `name: gwas-pipeline`, and the two are allowed to
 * differ — removing by the declared name would miss it.
 */
function installedIdOf(entry: SkillCatalogEntry): string {
  return entry.kind === 'single' ? lastPathComponent(entry.skill.slug) : entry.bundle.name;
}

/** The install id, for a row in Biorouter's own skills root; null for every other root. */
function biorouterInstallIdOf(entry: SkillCatalogEntry): string | null {
  return sourceOf(entry).kind === 'biorouter' ? installedIdOf(entry) : null;
}

function lastPathComponent(slug: string): string {
  return slug.split('/').pop() ?? slug;
}

async function copySkill(skill: CatalogSkill) {
  try {
    const result = await window.electron.readFile(`${skill.directory}/SKILL.md`);
    if (!result.found || !result.file) throw new Error('SKILL.md could not be read');
    await navigator.clipboard.writeText(result.file);
    toastSuccess({ title: skill.name, msg: SKILLS_COPY.copied });
  } catch {
    toastError({ title: SKILLS_COPY.copyFailed, msg: SKILLS_COPY.copyFailedMessage });
  }
}

/** A bundle's credit, by its own front matter, else its folder, its de-nonced folder or its name. */
function creditOfBundle(credits: CreditsView | null, bundle: CatalogBundle): ItemCredit | null {
  return bundleCredit(credits, bundle, [withoutStagingNonce(bundle.name)]);
}

interface BundleRowProps {
  bundle: CatalogBundle;
  /** Where the package came from (`baam/credits.ts`): an InfoTip after its name. */
  credit?: ItemCredit | null;
  /** Open the package's PROVENANCE.md in the side panel; omitted when it has none. */
  onShowProvenance?: () => void;
  skills: CatalogSkill[];
  enabled: boolean;
  expanded: boolean;
  onExpandToggle: () => void;
  onOpen: () => void;
  onDelete?: () => void;
  onToggle: (enabled: boolean) => void;
  /** Its BAAM updates, for a bundle in Biorouter's own root (`SkillUpdateControls`). */
  updates?: RowUpdates | null;
  updateHandlers?: RowUpdateHandlers;
}

/**
 * One package, expandable.
 *
 * #115 asks for "one expandable bundle in the UI with component details"
 * rather than N unrelated rows. Collapsed, the row is the package's name and
 * one line, "{n} skills · {version}"; the entry point and the members appear
 * only when it is open (spec 3.11). The text block is the disclosure, so the
 * name keeps the left edge every other row's name has.
 */
function BundleRow({
  bundle,
  credit = null,
  onShowProvenance,
  skills,
  enabled,
  expanded,
  onExpandToggle,
  onOpen,
  onDelete,
  onToggle,
  updates = null,
  updateHandlers,
}: BundleRowProps) {
  const titleId = useId();
  const membersId = useId();
  const declaredMembers = new Set(bundle.skills);
  const members = skills.filter(
    (skill) =>
      skill.sourceRoot === bundle.sourceRoot &&
      skill.bundle === bundle.name &&
      declaredMembers.has(skill.name)
  );
  const entryPoint = bundle.package?.entryPoint ?? null;
  // ⚠ From the daemon, not from a list here. Rust owns the seeder, so Rust owns
  // the answer — the same rule `SkillItem` follows for a skill row. A bundle
  // needs its own answer because this is a different control over a different
  // directory; `CatalogSkill.builtin` gates Delete on a member and reaches
  // nothing here.
  //
  // ⚠ Defence in depth: the one shipped bundle is a Context, and
  // `pickerBundles` removes Contexts before this component sees a row, so on
  // today's data this cannot fire. It is here for a seeded bundle that is not
  // a Context — and the refusal that actually holds on every surface lives in
  // the daemon, in `skill_package::refuse_shipped`.
  const builtin = bundle.builtin;
  const menu: RowActionItem[] = [
    { label: SKILLS_COPY.openFolder, onSelect: onOpen },
    ...(onShowProvenance
      ? ([
          { label: CREDITS_COPY.showProvenance, onSelect: onShowProvenance },
        ] satisfies RowActionItem[])
      : []),
    ...(updateHandlers ? updateMenuItems(updates, updateHandlers) : []),
    ...(onDelete && !builtin
      ? ([
          { kind: 'separator' },
          {
            label: SKILLS_COPY.delete,
            onSelect: onDelete,
            destructive: true,
            testId: 'skill-row-delete',
          },
        ] satisfies RowActionItem[])
      : []),
  ];
  return (
    <RowContextMenu items={menu}>
      <div className="biorouter-list-row px-3 py-2.5" data-skill-row="bundle">
        <div className="flex items-center gap-3">
          {/* The text block opens the package in place, as it always has: the name is the
              disclosure's button, and a press on the line under it reaches the same toggle
              through the block's own click. The credit glyph sits after the name, outside the
              button (an InfoTip never sits inside a control), as on a skill row. */}
          <div
            className="min-w-0 flex-1 cursor-pointer"
            onClick={(event) => {
              if (isTheRowsOwnClick(event)) onExpandToggle();
            }}
          >
            {/* ⚠ `min-w-0` on the name, `shrink-0` on the badge, the chevron and the glyph: a
                flex item's `min-width: auto` is its min-content width, so a long package name
                would otherwise push them out. */}
            <div className="flex min-w-0 items-center gap-1.5">
              {/* A bare text button rather than the `Button` primitive: the row's TRAILING
                  actions are the buttons; this is the row's own name, opening in place. */}
              <button
                type="button"
                onClick={onExpandToggle}
                aria-expanded={expanded}
                aria-controls={expanded ? membersId : undefined}
                aria-label={
                  expanded
                    ? SKILLS_COPY.collapse(bundle.displayName)
                    : SKILLS_COPY.expand(bundle.displayName)
                }
                className="biorouter-focus-surface flex min-w-0 cursor-pointer items-center gap-1.5 rounded-inner text-left"
              >
                <span id={titleId} className="min-w-0 truncate text-label text-text-default">
                  {bundle.displayName}
                </span>
                {builtin && <BuiltInBadge />}
                <ChevronRight
                  aria-hidden
                  className={`h-4 w-4 shrink-0 text-text-muted transition-transform duration-[var(--dur-fast-max)] ease-[var(--ease-out)] ${
                    expanded ? 'rotate-90' : ''
                  }`}
                />
              </button>
              <UpdateVersion name={bundle.displayName} updates={updates} showVersion={false} />
              <CreditTip credit={credit} name={bundle.displayName} className="shrink-0" />
            </div>
            {/* NOT `font-mono`: a version and a count are chrome, not data. A bundle that waits
                for the person says why in place of its summary. */}
            <span className="block truncate text-supporting text-text-muted">
              {updates && rowWaits(updates)
                ? waitingLine(updates)
                : SKILLS_COPY.bundleSummary(
                    bundle.skills.length,
                    updates?.summary?.version ?? bundle.package?.version
                  )}
            </span>
          </div>
          {updateHandlers && (
            <WaitingActions name={bundle.displayName} updates={updates} handlers={updateHandlers} />
          )}
          <RowActions menu={menu} menuLabel={SKILLS_COPY.moreActionsNamed(bundle.displayName)} />
          <Switch checked={enabled} onCheckedChange={onToggle} aria-labelledby={titleId} />
        </div>

        {expanded && (
          <div id={membersId} className="mt-2 flex flex-col gap-1">
            {entryPoint && (
              <p className="text-supporting text-text-muted">
                {SKILLS_COPY.entryPoint(entryPoint)}
              </p>
            )}
            {/* Skill NAMES, so the body font, like every other skill-name
                render in the app (D-31: mono for data, sans for chrome). */}
            <ul className="flex flex-col gap-1">
              {members.map((member) => {
                const group = groupOf(bundle, member.name);
                return (
                  <li key={member.name} className="min-w-0 truncate text-supporting">
                    <span className="text-text-default">{member.name}</span>
                    {group && <span className="text-text-muted"> · {group}</span>}
                    {member.description && (
                      <span className="text-text-muted"> · {member.description}</span>
                    )}
                  </li>
                );
              })}
            </ul>
          </div>
        )}
      </div>
    </RowContextMenu>
  );
}

function groupOf(bundle: CatalogBundle, name: string): string | null {
  const groups = (bundle.package?.groups ?? {}) as Record<string, unknown>;
  for (const [group, names] of Object.entries(groups)) {
    if (Array.isArray(names) && names.includes(name)) return group;
  }
  return null;
}
