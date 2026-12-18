import { Fragment, useCallback, useEffect, useId, useMemo, useState, useRef } from 'react';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { LibraryPage, useLibraryRegistry, type LibraryItem, type LibrarySection } from '../library';
import { CapabilityDefault } from '../settings/capabilities/CapabilitiesSection';
import { contextConfigKey } from '../settings/contexts/contexts';
import { useConfig } from '../ConfigContext';
import { installRegistrySkill, type InstallResult } from '../baam/installSkill';
import { marketplaceDetails } from './MarketplaceSkillDetails';
import { installedToast } from '../baam/installCopy';
import { iconNoteOf, withIconNote } from '../baam/installReport';
import type { RegistrySkill } from '../baam/registry';
import { Button } from '../ui/button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { InfoTip } from '../ui/info-tip';
import { Note } from '../ui/note';
import { Skeleton } from '../ui/skeleton';
import type { RowActionItem } from '../ui/row-actions';
import AddSkillModal from './AddSkillModal';
import CustomSkillModal from './CustomSkillModal';
import BrowseSkillsModal from '../baam/BrowseSkillsModal';
import { toastSuccess, toastError, toastInfo } from '../../toasts';
import { installSkillPackage, removeSkillPackage } from '../../api';
import type {
  CatalogBundle,
  ImportResult,
  CatalogSkill,
  Removal,
  SkillUpdateStatus,
  SkillUpdatesOverview,
} from '../../api';
import {
  bundleAbout,
  bundleChoice,
  bundleCountText,
  bundleSwitchState,
  keptOffNotice,
  movedChoicesNotice,
  skillCatalogToggleKey,
  useSkillCatalog,
  type SkillCatalogEntry,
} from './useSkillCatalog';
import { withoutStagingNonce } from './skillUtils';
import { homeFolder, tildePath } from '../../utils/folderPath';
import { extensionDisplayName } from '../settings/extensions/extensionDisplayName';
import { SKILLS_COPY, SKILL_UPDATES_COPY, ADD_SKILL_COPY } from './copy';
import SkillUpdateHistoryDialog from './SkillUpdateHistoryDialog';
import {
  releaseLines,
  rowWaits,
  updateMenuItems,
  waitingLine,
  type RowUpdateHandlers,
  type RowUpdates,
} from './SkillUpdateControls';
import {
  applyWaitingSkillUpdates,
  checkForSkillUpdates,
  checkSelectedUpdates,
  stateLine,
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
import { useReplayPanelKey } from '../artifacts/panel/usePanel';
import { useIsMobile } from '../../hooks/use-mobile';
import {
  registryCredit,
  bundleCredit,
  skillCredit,
  useMarketplaceCredits,
  type CreditsView,
  type ItemCredit,
} from '../baam/credits';

/**
 * The Skills page.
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
export default function SkillsView() {
  const catalog = useSkillCatalog(null);
  const movedNotice = movedChoicesNotice(catalog);
  // Settings writes the machine-wide preference, so a skill an old bundle keeps
  // off machine-wide is named here with the bundle (J-P06).
  const keptOff = keptOffNotice(catalog);
  const { entries, reload, setEnabled } = catalog;

  const [isAddModalOpen, setIsAddModalOpen] = useState(false);
  const [replacementPlan, setReplacementPlan] =
    useState<Extract<ImportResult, { status: 'needsChoice' }>>();
  const [isCustomModalOpen, setIsCustomModalOpen] = useState(false);
  const [isBrowseModalOpen, setIsBrowseModalOpen] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<SkillCatalogEntry | null>(null);
  const [isDeleting, setIsDeleting] = useState(false);
  const { config, upsert } = useConfig();
  const { load, loading, refresh } = useLibraryRegistry();
  const market = load?.registry.skills ?? [];
  const [openRequest, setOpenRequest] = useState<{ id: string }>();
  const [choice, setChoice] = useState<{
    id: string;
    plan: NonNullable<InstallResult['needsChoice']>;
  }>();
  const running = useRef(new Set<string>());
  const [pending, setPending] = useState<string[]>([]);
  const runOnce = useCallback(async (keys: string[], operation: () => Promise<unknown>) => {
    if (!keys.length || keys.some((key) => running.current.has(key))) return;
    keys.forEach((key) => running.current.add(key));
    setPending([...running.current]);
    try {
      await operation();
    } finally {
      keys.forEach((key) => running.current.delete(key));
      setPending([...running.current]);
    }
  }, []);
  const [failure, setFailure] = useState<{ id: string; reason: string }>();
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
  const panelKey = useReplayPanelKey('view:skills');
  const artifactPanel = useArtifactPanel({
    panelKey,
    isMobile: useIsMobile(),
    allowWindowResize: false,
  });
  const { splitPaneRef, presented, openArtifact } = artifactPanel;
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

  const focusAfterDelete = useRef<HTMLElement[]>([]);
  const confirmDelete = async () => {
    if (!pendingDelete) return;
    setIsDeleting(true);
    const entry = pendingDelete;
    const rows = Array.from(
      splitPaneRef.current?.querySelectorAll<HTMLElement>(
        '[data-skill-row]:not([data-skill-row="member"])'
      ) ?? []
    );
    const index = rows.findIndex((row) => row.dataset.libraryId === ownedId(entry));
    try {
      await removeSkillPackage<true>({
        body: {
          id: installedIdOf(entry),
          sourceRoot: sourceRootOf(entry),
        },
        throwOnError: true,
      });
      if (index >= 0)
        focusAfterDelete.current = [rows[index + 1], rows[index - 1]].flatMap((row) =>
          Array.from(row?.querySelectorAll<HTMLElement>('[data-library-open]') ?? [])
        );
      toastSuccess({
        title: displayNameOf(entry),
        msg:
          removalOf(entry) === 'link'
            ? SKILLS_COPY.linkRemoved
            : entry.kind === 'bundle'
              ? SKILLS_COPY.packageRemoved
              : SKILLS_COPY.skillDeleted,
      });
      await reload(true);
      const scroll = splitPaneRef.current?.querySelector<HTMLElement>('[data-library-scroll]');
      if (scroll) focusAfterDelete.current.push(scroll);
    } catch (err) {
      toastError({
        title: SKILLS_COPY.deleteFailed,
        msg: errorText(err) || SKILLS_COPY.deleteFailedFallback,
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
  const aliases = useMemo(() => {
    const result = new Map<string, SkillCatalogEntry[]>();
    for (const entry of entries) {
      const names =
        entry.kind === 'single'
          ? [entry.skill.name, lastPathComponent(entry.skill.slug)]
          : [entry.bundle.name, entry.bundle.displayName];
      for (const key of new Set(
        names
          .flatMap((name) => [name, withoutStagingNonce(name)])
          .map((value) => value?.toLowerCase())
      )) {
        if (key) result.set(key, [...(result.get(key) ?? []), entry]);
      }
    }
    return result;
  }, [entries]);
  const installedIds = useMemo(() => new Set(aliases.keys()), [aliases]);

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
    const prior = updates.byId.get(installId);
    const status =
      prior && (!summary || !prior.registryId || summary.registryId === prior.registryId)
        ? prior
        : null;
    const { builtin, removal } = entry.kind === 'single' ? entry.skill : entry.bundle;
    // A link, or a folder of links, is not a folder BAAM installed, so nothing updates it.
    if (builtin || (removal && removal !== 'folder')) return null;
    const replaceable =
      !summary &&
      (market.some((skill) => skill.id === installId) ||
        Boolean(credits?.skills?.[installId]) ||
        status?.state === 'notTracked');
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
  const updateHandlers = useMemo(() => {
    // A person's change: the answer replaces the rows' states at once, and the catalog is read
    // again for the versions. A refusal or failure is said, in the error's own words.
    const change = async (
      installId: string,
      work: () => Promise<SkillUpdatesOverview | void>,
      said?: string
    ) =>
      runOnce([installId], async () => {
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
      });
    return {
      onCheck: () =>
        runOnce(['updates:check'], () => checkSkillUpdatesNow(adoptOverview, () => reload(true))),
      onApply: (installId) => change(installId, () => applyWaitingSkillUpdates([installId])),
      onKeep: (installId) => change(installId, () => setSkillUpdates(installId, 'off', true)),
      onSetUpdates: (installId, mode) =>
        void change(installId, () => setSkillUpdates(installId, mode)),
      onRestore: (installId, backup) =>
        void change(installId, () => restoreSkill(installId, backup), SKILL_UPDATES_COPY.restored),
      onReplace: (installId) =>
        void change(installId, async () => {
          // The ordinary install by registry id: the folder is replaced and kept as a backup,
          // and the release lands with a receipt, so it updates from now on.
          const { data } = await installSkillPackage<true>({
            body: { registryId: installId },
            throwOnError: true,
          });
          if (data.status === 'needsChoice') {
            setReplacementPlan(data);
            return;
          }
          toastSuccess(
            withIconNote(
              installedToast(
                data.installed.map((unit) => ({
                  name: unit.displayName,
                  skills: unit.skills.length,
                  isPackage: unit.kind === 'bundle',
                  replaced: unit.replaced,
                }))
              ),
              iconNoteOf(data.installed)
            )
          );
        }),
      onDeleteSaved: (installId) => setPendingDeleteSaved(installId),
    } satisfies RowUpdateHandlers;
  }, [adoptOverview, reloadUpdates, nameOfInstallId, reload, runOnce]);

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
  const pendingLink = pendingDelete && removalOf(pendingDelete) === 'link';
  const pendingDeleteCopies = pendingDeleteId
    ? editedCopies(updates.byId.get(pendingDeleteId)?.backups).length
    : 0;

  /** Saved copies of skills no row shows any more, so they can be put back or deleted. */
  const leftovers = useMemo(() => {
    const installed = new Set(
      entries.map(biorouterInstallIdOf).filter((id): id is string => id !== null)
    );
    return catalog.error || !catalog.generation ? [] : leftoverCopies(updates.byId, installed);
  }, [entries, updates.byId, catalog.error, catalog.generation]);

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

  const refreshCatalog = async () => {
    await reload(true);
    await reloadUpdates();
  };

  const install = async (skill: RegistrySkill, answer?: 'individual' | 'bundle') => {
    setFailure(undefined);
    try {
      let result: InstallResult;
      if (answer && choice?.id === skill.id) {
        const { data } = await installSkillPackage<true>({
          body: { planId: choice.plan.planId, choice: answer },
          throwOnError: true,
        });
        result =
          data.status === 'needsChoice'
            ? {
                name: skill.name,
                ok: false,
                needsChoice: {
                  planId: data.planId,
                  reason: data.preview.ambiguity?.reason ?? 'Choose how to install this package.',
                  components: data.preview.components.map((c) => c.name),
                },
              }
            : {
                name: skill.name,
                ok: true,
                installed: data.installed.map((unit) => ({
                  name: unit.displayName,
                  kind: unit.kind,
                  skills: unit.skills,
                  replaced: unit.replaced === true,
                  ...(unit.iconNote ? { iconNote: unit.iconNote } : {}),
                })),
              };
      } else {
        result = await installRegistrySkill(skill);
      }
      if (result.needsChoice) {
        setChoice({ id: skill.id, plan: result.needsChoice });
        setOpenRequest({ id: marketId(skill) });
        return;
      }
      if (!result.ok || !result.installed?.length)
        throw new Error(result.error || ADD_SKILL_COPY.installFailed);
      setChoice(undefined);
      toastSuccess(
        withIconNote(
          installedToast(
            result.installed.map((unit) => ({
              name: unit.name,
              skills: unit.skills.length,
              isPackage: unit.kind === 'bundle',
              replaced: unit.replaced,
            }))
          ),
          iconNoteOf(result.installed)
        )
      );
      await refreshCatalog();
    } catch (error) {
      setFailure({ id: skill.id, reason: errorText(error) });
      toastError({ title: skill.name, msg: errorText(error) });
    }
  };

  const targetedUpdate = (ids: string[]) =>
    runOnce(ids, async () => {
      try {
        const { report, overview, deferred } = await checkSelectedUpdates(ids);
        adoptOverview(overview);
        const remaining = overview.items.filter(
          (item) => ids.includes(item.installId) && !report.changed.includes(item.installId)
        );
        if (deferred || report.deferred) {
          toastInfo({ title: SKILL_UPDATES_COPY.checkedTitle, msg: SKILL_UPDATES_COPY.deferred });
        } else if (remaining.length) {
          const msg = remaining
            .map((item) => nameOfInstallId(item.installId) + ' · ' + stateLine(item))
            .join(' ');
          if (report.failed) toastError({ title: SKILL_UPDATES_COPY.checkedTitle, msg });
          else toastInfo({ title: SKILL_UPDATES_COPY.checkedTitle, msg });
        }
      } catch (error) {
        toastError({
          title: SKILL_UPDATES_COPY.actionFailed(ids.map(nameOfInstallId).join(', ')),
          msg: errorText(error),
        });
      } finally {
        await reload(true);
      }
    });

  /** One row: a skill, a bundle, or with `home` a member inside its bundle. */
  const ownedItem = (entry: SkillCatalogEntry, home?: CatalogBundle): LibraryItem => {
    const record = entry.kind === 'single' ? entry.skill : entry.bundle;
    const name = displayNameOf(entry);
    const source = record.source;
    const fromExtension = source.kind === 'extension';
    const extension = fromExtension && extensionDisplayName(source.extension ?? source.label);
    const origin = extension
      ? SKILLS_COPY.groups.extension(extension)
      : source.kind === 'project'
        ? SKILLS_COPY.groups.project
        : source.kind === 'biorouter'
          ? SKILLS_COPY.groups.biorouter
          : SKILLS_COPY.groups.other;
    const credit =
      entry.kind === 'single'
        ? skillCredit(credits, entry.skill)
        : creditOfBundle(credits, entry.bundle);
    // A bundle is updated and removed whole, so its members offer neither.
    const row = home ? null : rowUpdatesOf(entry);
    const removal = home ? 'none' : removalOf(entry);
    const status = row?.status;
    const registryId = row?.summary?.registryId;
    const listing = registryId ? market.find((skill) => skill.id === registryId) : undefined;
    const menu: RowActionItem[] = [
      {
        label: SKILLS_COPY.openFolder,
        action: 'open',
        onSelect: () => openFolder(record.directory),
      },
    ];
    if (entry.kind === 'single')
      menu.push({
        label: SKILLS_COPY.copySkillMd,
        action: 'copy',
        onSelect: () => void copySkill(entry.skill),
      });
    const provenance = record.creditsFile;
    menu.push(...updateMenuItems(row, updateHandlers));
    if (removal !== 'none') {
      menu.push(
        { kind: 'separator' },
        {
          label: removal === 'link' ? SKILLS_COPY.removeLink : SKILLS_COPY.delete,
          action: 'delete',
          onSelect: () => setPendingDelete(entry),
          destructive: true,
          testId: 'skill-row-delete',
        }
      );
    }
    const edited = status?.state === 'changedLocally';
    const waiting = row && rowWaits(row);
    const active = row?.summary?.updates !== 'off' && status?.updates !== 'off';
    const retry = status?.state === 'failed' && !status.managed && active;
    const ordinary =
      status &&
      status.managed &&
      Boolean(row?.summary && status.registryId && status.shape) &&
      status.updates === 'auto' &&
      active &&
      (status.state === 'updateListed' || status.state === 'failed');

    const description =
      entry.kind === 'single' ? entry.skill.description : bundleAbout(entry.bundle);
    const members = entry.kind === 'bundle' && entry.members?.length ? entry.members : undefined;
    const version = entry.kind === 'bundle' ? entry.bundle.package?.version : undefined;
    const entryPoint = entry.kind === 'bundle' ? entry.bundle.package?.entryPoint : undefined;
    const line = waiting ? waitingLine(row) : description;
    // Where it came from, when that is not the ordinary place and nothing here says it yet.
    const from = extension
      ? !saysExtension(extension, name, line) && extension
      : entry.kind === 'single' && !home && source.kind !== 'biorouter' && origin;
    return {
      id: ownedId(entry),
      registryId,
      name,
      source: record.builtin
        ? 'builtin'
        : registryId || fromExtension || status?.managed || reviewOnly
          ? 'installed'
          : 'personal',
      group: home
        ? (groupOf(home, name) ?? undefined)
        : fromExtension
          ? SKILLS_COPY.groups.extensions
          : reviewOnly && !registryId && !status?.managed
            ? 'Personal'
            : undefined,
      category: listing?.category,
      version: row?.summary?.version ?? undefined,
      // A member answers to its bundle's name too, so both words of "hyperframes media" find it.
      keywords: [
        ...(home ? [home.displayName, home.name] : []),
        ...(listing?.keywords ?? []),
        origin,
      ],
      tags: listing?.tags,
      description,
      waiting: waiting ? line : undefined,
      prefix:
        [entry.kind === 'bundle' && bundleCountText(entry), edited ? 'Edited copy' : from]
          .filter(Boolean)
          .join(' · ') || undefined,
      enabled: entry.enabled,
      toggleLabel: name,
      onToggle: (enabled) => toggle(entry, enabled),
      members: members?.map((member) => ownedItem(member, record as CatalogBundle)),
      switchState: members && entry.kind === 'bundle' ? bundleSwitchState(entry.bundle) : undefined,
      fold: entry.kind === 'bundle' ? 'bundle:' + bundleChoice(entry.bundle) : undefined,
      rowAttributes: { 'data-skill-row': home ? 'member' : entry.kind },
      menu,
      hint: edited
        ? 'Updating saves a backup of your edits. Keeping your version stops automatic updates until you resume them.'
        : undefined,
      busy: row && pending.includes(row.installId) ? 'Updating…' : undefined,
      updateVersion: ordinary ? status.availableVersion || SKILL_UPDATES_COPY.update : undefined,
      primary: retry
        ? {
            label: SKILL_UPDATES_COPY.checkNow,
            action: 'check-updates',
            onSelect: updateHandlers.onCheck,
          }
        : ordinary
          ? {
              label: SKILL_UPDATES_COPY.update,
              action: 'update',
              onSelect: () => targetedUpdate([status.installId]),
            }
          : row && edited && active
            ? {
                label:
                  status?.action === 'switch'
                    ? SKILL_UPDATES_COPY.switch
                    : SKILL_UPDATES_COPY.update,
                action: 'update',
                onSelect: () => updateHandlers.onApply(row.installId),
              }
            : undefined,
      secondary:
        row && edited && active
          ? {
              label: SKILL_UPDATES_COPY.keepMine,
              action: null,
              onSelect: () => updateHandlers.onKeep(row.installId),
            }
          : undefined,
      credit,
      sourceUrl: listing && marketplaceDetails(listing)?.sourceUrl,
      release: releaseLines(row, version),
      license: listing?.license,
      facts: [
        ...(entryPoint ? [[SKILLS_COPY.entryPoint, entryPoint] as [string, string]] : []),
        ...(entry.kind === 'single' && entry.skill.slash
          ? [[SKILLS_COPY.command, entry.skill.slash] as [string, string]]
          : []),
        ['Origin', origin],
        ['Folder', record.directory],
      ],
      download: listing && downloadOf(listing),
      onProvenance: provenance ? () => showProvenance(provenance) : undefined,
      sections:
        entry.kind === 'bundle' && !members ? membersOf(entry.bundle, catalog.skills) : undefined,
    };
  };

  const visibleEntries = entries.filter(
    (entry) => !reviewOnly || waitingIds.has(biorouterInstallIdOf(entry) ?? '')
  );
  const owned = visibleEntries.map((entry) => ownedItem(entry));
  const ordinaryIds = visibleEntries.filter((_, i) => owned[i].updateVersion).map(installedIdOf);
  const contexts: LibraryItem[] = reviewOnly
    ? []
    : catalog.contexts.map(({ context, entry }) => {
        const key = contextConfigKey(context.id);
        const value = (config as Record<string, unknown> | null)?.[key];
        const item =
          entry &&
          sourceOf(entry).kind === 'biorouter' &&
          (entry.kind === 'single' ? entry.skill.builtin : entry.bundle.builtin)
            ? ownedItem(entry)
            : undefined;
        return {
          ...item,
          // One switch for all of it, so its skills stay a list in its card.
          prefix: undefined,
          id: 'context:' + context.id,
          source: 'builtin',
          name: context.label,
          description: context.description,
          rowAttributes: item ? { 'data-skill-row': 'context' } : undefined,
          toggleLabel: context.label,
          enabled: typeof value === 'boolean' ? value : true,
          onToggle: async (enabled) => {
            try {
              await upsert(key, enabled, false);
            } catch (error) {
              toastError({ title: context.label, msg: SKILLS_COPY.notSaved(errorText(error)) });
            }
          },
        };
      });
  const marketItems: LibraryItem[] = reviewOnly
    ? []
    : market.map((skill) => {
        const reference = marketplaceDetails(skill);
        const tracked = installedRegistryIds.has(skill.id.toLowerCase());
        const matches = tracked
          ? owned.filter((item) => item.registryId?.toLowerCase() === skill.id.toLowerCase())
          : [
              ...new Set([
                ...(aliases.get(skill.id.toLowerCase()) ?? []),
                ...(aliases.get(skill.name.toLowerCase()) ?? []),
              ]),
            ]
              .map((entry) => owned.find((item) => item.id === ownedId(entry)))
              .filter((item): item is LibraryItem => Boolean(item));
        const installed = matches.length > 0;
        const plan = choice?.id === skill.id ? choice.plan : undefined;
        const disabled = Boolean(catalog.error) || catalog.generation === 0 || isBrowseModalOpen;
        return {
          id: marketId(skill),
          registryId: skill.id,
          source: 'market',
          installed,
          name: skill.name,
          description: skill.description,
          category: skill.category,
          tags: skill.tags,
          keywords: [...(skill.keywords ?? []), skill.type, ...(reference?.members ?? [])],
          hint: installed ? (
            <div className="flex flex-wrap items-center gap-1">
              {!tracked && (
                <p>A local copy has the same name. Its source may differ from this listing.</p>
              )}
              {matches.map((item) => (
                <Button
                  key={item.id}
                  variant="link"
                  size="sm"
                  onClick={() => setOpenRequest({ id: item.id })}
                >
                  Show {item.name} in Yours
                </Button>
              ))}
            </div>
          ) : undefined,
          sourceUrl: reference?.sourceUrl,
          sections: reference?.members.length
            ? [{ title: SKILLS_COPY.marketMembers, items: reference.members }]
            : undefined,
          busy: pending.includes(marketId(skill)) ? 'Installing…' : undefined,
          primary: installed
            ? undefined
            : {
                label: plan ? ADD_SKILL_COPY.installBundle : 'Install',
                action: null,
                disabled,
                onSelect: () =>
                  runOnce([marketId(skill)], () => install(skill, plan ? 'bundle' : undefined)),
              },
          secondary:
            !installed && plan
              ? {
                  label: ADD_SKILL_COPY.installSeparately,
                  action: null,
                  disabled,
                  onSelect: () => runOnce([marketId(skill)], () => install(skill, 'individual')),
                }
              : undefined,
          notice:
            plan && !installed ? (
              <p>
                {plan.reason} {plan.components.join(', ')}
              </p>
            ) : undefined,
          facts: [
            [
              'Type',
              reference?.members.length ? skill.type.replace(/^\d+ skills? · /, '') : skill.type,
            ],
          ],
          release: reference && [SKILLS_COPY.marketVersion(reference.version)],
          license: skill.license,
          download: downloadOf(skill),
          credit: registryCredit(credits, 'skills', skill.id),
          error: !installed && failure?.id === skill.id ? failure.reason : undefined,
        };
      });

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
          <LibraryPage
            kind="skill"
            items={[...owned, ...contexts, ...marketItems]}
            registry={load}
            marketLoading={loading}
            // The first read of updates too: it can move a row to Local and to the front.
            loading={(catalog.loading && !entries.length) || !updates.ready}
            loadingContent={
              <div className="flex flex-col gap-2" role="status" aria-label="Loading skills">
                <Skeleton className="h-[60px] w-full" />
                <Skeleton className="h-[60px] w-full" />
              </div>
            }
            hideEmptyPrompt={Boolean(catalog.error)}
            reviewOnly={reviewOnly}
            headerActions={<CapabilityDefault capability="skills" />}
            info={SKILLS_COPY.info}
            filterLabel={SKILLS_COPY.filterLabel}
            moreLabel={SKILL_UPDATES_COPY.pageMenu}
            addActions={[
              {
                label: SKILLS_COPY.fromSource,
                action: 'install-source',
                onSelect: () => setIsAddModalOpen(true),
              },
              {
                label: SKILLS_COPY.write,
                action: 'new',
                onSelect: () => setIsCustomModalOpen(true),
              },
              {
                label: SKILLS_COPY.bulk,
                action: 'install-many',
                onSelect: () => setIsBrowseModalOpen(true),
                disabled: Boolean(catalog.error) || catalog.generation === 0 || pending.length > 0,
              },
            ]}
            pageActions={[
              {
                label: SKILL_UPDATES_COPY.checkAll,
                action: 'check-updates',
                onSelect: updateHandlers.onCheck,
                disabled: pending.includes('updates:check'),
              },
              {
                label: SKILL_UPDATES_COPY.history,
                action: 'history',
                onSelect: () => setIsHistoryOpen(true),
                testId: 'skill-update-history-open',
              },
            ]}
            updateAll={
              ordinaryIds.length
                ? {
                    label:
                      ordinaryIds.length === 1 ? 'Update 1' : 'Update all ' + ordinaryIds.length,
                    action: null,
                    disabled: ordinaryIds.some((id) => pending.includes(id)),
                    onSelect: () => targetedUpdate(ordinaryIds),
                  }
                : undefined
            }
            onRefresh={() => {
              refresh();
              void refreshCatalog();
            }}
            onCreate={() => setIsCustomModalOpen(true)}
            openRequest={openRequest}
            revealId={reviewOnly ? owned[0]?.id : undefined}
            notices={
              <>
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
                      <InfoTip label={SKILLS_COPY.keptOffTipLabel} help={SKILLS_COPY.keptOffTip} />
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
              </>
            }
            afterYours={
              !reviewOnly &&
              leftovers.length > 0 && (
                <LeftoverCopies
                  leftovers={leftovers}
                  onRestore={updateHandlers.onRestore}
                  onDelete={setPendingDeleteSaved}
                />
              )
            }
          />
        </div>
        {presented && <ArtifactViewer {...artifactPanel.viewerProps} surface="replay" />}
      </div>

      {(isAddModalOpen || replacementPlan) && (
        <AddSkillModal
          initialChoice={replacementPlan}
          onClose={() => {
            setIsAddModalOpen(false);
            setReplacementPlan(undefined);
          }}
          onSaved={() => void refreshCatalog()}
        />
      )}
      {isCustomModalOpen && (
        <CustomSkillModal
          // `null` until the catalog has been read (the daemon's generations start at 1), and
          // when the last read failed: a name it cannot check is not written.
          skills={catalog.error || catalog.generation === 0 ? null : catalog.skills}
          onClose={() => setIsCustomModalOpen(false)}
          onSaved={() => void refreshCatalog()}
        />
      )}
      {isBrowseModalOpen && (
        <BrowseSkillsModal
          onClose={() => setIsBrowseModalOpen(false)}
          onInstalled={() => void refreshCatalog()}
          installedIds={installedIds}
          installedRegistryIds={installedRegistryIds}
          waitingByRegistryId={waitingByRegistryId}
          onUpdate={(installId) => {
            const entry = entries.find((e) => biorouterInstallIdOf(e) === installId);
            if (entry) {
              setIsBrowseModalOpen(false);
              setReviewOnly(false);
              setOpenRequest({ id: ownedId(entry) });
            }
          }}
        />
      )}
      {isHistoryOpen && <SkillUpdateHistoryDialog onClose={() => setIsHistoryOpen(false)} />}

      <ConfirmationModal
        isOpen={pendingDelete !== null}
        title={
          pendingLink
            ? SKILLS_COPY.confirmRemoveLinkTitle(displayNameOf(pendingDelete))
            : pendingDelete?.kind === 'bundle'
              ? SKILLS_COPY.confirmDeletePackageTitle(pendingDelete.bundle.displayName)
              : SKILLS_COPY.confirmDeleteSkillTitle(
                  pendingDelete ? displayNameOf(pendingDelete) : ''
                )
        }
        message={[
          pendingLink
            ? SKILLS_COPY.confirmRemoveLinkMessage(
                tildePath(sourceRootOf(pendingDelete), homeFolder())
              )
            : pendingDelete?.kind === 'bundle'
              ? SKILLS_COPY.confirmDeletePackageMessage(pendingDelete.bundle.skills.length)
              : SKILLS_COPY.confirmDeleteSkillMessage,
          pendingDeleteCopies > 0
            ? SKILLS_COPY.confirmDeleteKeepsEditedCopies(pendingDeleteCopies)
            : '',
        ]
          .filter(Boolean)
          .join(' ')}
        confirmLabel={
          pendingLink
            ? SKILLS_COPY.confirmRemoveLink
            : pendingDelete?.kind === 'bundle'
              ? SKILLS_COPY.confirmDeletePackage
              : SKILLS_COPY.confirmDelete
        }
        cancelLabel={SKILLS_COPY.cancel}
        confirmVariant="destructive"
        isSubmitting={isDeleting}
        onCloseAutoFocus={(event) => {
          const next = focusAfterDelete.current.find((node) => node.isConnected);
          focusAfterDelete.current = [];
          if (next) {
            event.preventDefault();
            next.focus();
          }
        }}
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

function sourceOf(entry: SkillCatalogEntry) {
  return entry.kind === 'single' ? entry.skill.source : entry.bundle.source;
}

/** Whether a row names a skill's extension already: in the skill's name, or early in its line. */
function saysExtension(extension: string, name: string, line: string) {
  const plain = (text: string) => text.toLowerCase().replace(/[^a-z0-9]+/g, ' ');
  return [name, line.slice(0, extension.length + 24)].some((text) =>
    plain(text).includes(plain(extension))
  );
}

function sourceRootOf(entry: SkillCatalogEntry): string {
  return entry.kind === 'single' ? entry.skill.sourceRoot : entry.bundle.sourceRoot;
}

/** What may be removed, as the daemon says: the folder, only the link to it, or nothing. */
function removalOf(entry: SkillCatalogEntry): Removal {
  const { removal, builtin, source } = entry.kind === 'single' ? entry.skill : entry.bundle;
  return removal ?? (builtin || source.kind === 'extension' ? 'none' : 'folder');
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

function marketId(skill: RegistrySkill) {
  return 'market:' + skill.id;
}

function downloadOf(skill: RegistrySkill) {
  return { filename: skill.filename, url: skill.download };
}

function ownedId(entry: SkillCatalogEntry) {
  return JSON.stringify([entry.kind, sourceRootOf(entry), entry.key]);
}

/** What a built-in Context that is a bundle holds. Its one switch is the Context's, so they are a list. */
function membersOf(bundle: CatalogBundle, skills: CatalogSkill[]): LibrarySection[] {
  const declared = new Set(bundle.skills);
  const members = skills.filter(
    (skill) =>
      skill.sourceRoot === bundle.sourceRoot &&
      skill.bundle === bundle.name &&
      declared.has(skill.name)
  );
  return [
    {
      title: SKILLS_COPY.title,
      items: members.map((member) => (
        <Fragment key={member.name}>
          {member.name}
          <span className="br-library-aside">
            {[groupOf(bundle, member.name), member.description]
              .filter(Boolean)
              .map((text) => ' · ' + text)
              .join('')}
          </span>
        </Fragment>
      )),
    },
  ];
}

function groupOf(bundle: CatalogBundle, name: string): string | null {
  const groups = (bundle.package?.groups ?? {}) as Record<string, unknown>;
  for (const [group, names] of Object.entries(groups)) {
    if (Array.isArray(names) && names.includes(name)) return group;
  }
  return null;
}
