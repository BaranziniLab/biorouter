import kebabCase from 'lodash/kebabCase';
import { sameExtension } from '../../utils/extensionRenames';
import { parseGitHubRepo, parseReleaseDownload } from '../../utils/extensionReleaseSource';
import type { FixedExtensionEntry } from '../ConfigContext';
import { registryCredit } from '../baam/credits';
import {
  effectivePrivacy,
  extensionProvenance,
  type BaamRegistry,
  type RegistryExtension,
} from '../baam/registry';
import type { LibraryItem } from '../library';
import {
  installedBundleFolder,
  type useManagedExtensions,
} from '../settings/extensions/ExtensionsSection';
import { EXTENSION_ROW_COPY as copy } from '../settings/extensions/copy';
import {
  classifyExtension,
  extensionPairingRefused,
  isBundledPrivateExtension,
} from '../settings/extensions/extensionPrivacy';
import {
  getFriendlyTitle,
  getSubtitle,
  isBuiltInExtension,
} from '../settings/extensions/subcomponents/ExtensionList';
import { nameToKey } from '../settings/extensions/utils';
import { reviewHeldUpdate } from './heldUpdate';
import type { useExtensionUpdates } from './useExtensionUpdates';

type Management = ReturnType<typeof useManagedExtensions>;
type Updates = ReturnType<typeof useExtensionUpdates>;

export function extensionItemId(extension: FixedExtensionEntry) {
  return isBuiltInExtension(extension)
    ? 'builtin:' + nameToKey(extension.name)
    : 'local:' + (extension.removalId ?? extension.name);
}

export function matchingExtensions(entries: FixedExtensionEntry[], entry: RegistryExtension) {
  return entries.filter((ext) =>
    [entry.extension_name, entry.id, entry.name].some(
      (name) => name && sameExtension(ext.name, name)
    )
  );
}

function affiliation(registry: BaamRegistry, entry?: RegistryExtension) {
  if (!Array.isArray(entry?.affiliation)) return undefined;
  const names = entry.affiliation
    .filter((id) => typeof id === 'string')
    .map((id) => {
      const name = registry.institutions?.[id];
      return typeof name === 'string' ? name : id;
    });
  return names.length ? names.join(', ') : undefined;
}

function repository(value?: string) {
  const repo = parseGitHubRepo(value);
  return repo ? `https://github.com/${repo.owner}/${repo.repo}` : undefined;
}

function links(entry?: RegistryExtension) {
  if (!entry) return {};
  const download =
    parseReleaseDownload(entry.download, entry.filename) && entry.filename.endsWith('.brxt')
      ? { filename: entry.filename, url: entry.download }
      : undefined;
  return {
    download,
    sourceUrl: repository(entry.github),
    tags: Array.isArray(entry.tags) ? entry.tags.filter((tag) => typeof tag === 'string') : [],
  };
}

/** The installed version, then what happens to it next. A held or failed check is its own notice. */
function releaseLines(row: Updates['inventory'][number]) {
  const [version, update] = [row.version, row.updateVersion].map((text) => text?.replace(/^v/, ''));
  const next =
    update && update !== version
      ? update + ' is available.'
      : window.electron?.applyExtensionUpdates && (row.registryId || row.repository)
        ? 'Updates in the background.'
        : undefined;
  return [version, next].filter((line): line is string => Boolean(line));
}

function editable(extension: FixedExtensionEntry) {
  return extension.type === 'builtin' || !('bundled' in extension && extension.bundled);
}

export function bundleListing(
  ext: FixedExtensionEntry,
  rows: Updates['inventory'],
  registry: BaamRegistry | null,
  installed: ReadonlyMap<string, string>
) {
  const folder = installedBundleFolder(ext);
  if (!folder || ext.type !== 'stdio') return {};
  const inventory = rows.find(
    (row) =>
      row.folderName === folder &&
      sameExtension(row.name, ext.name) &&
      (!row.entryPoint || row.entryPoint === ext.args[ext.args.length - 1])
  );
  const source = repository(inventory?.repository);
  const id = inventory?.registryId ?? (!source ? installed.get(folder) : undefined);
  const matches = registry?.extensions.filter(
    (item) =>
      sameExtension(item.extension_name ?? item.id, ext.name) &&
      (id
        ? item.id === id
        : source && repository(item.github)?.toLowerCase() === source.toLowerCase())
  );
  return { inventory, entry: matches?.length === 1 ? matches[0] : undefined };
}

export function extensionLibrary(
  management: Management,
  updates: Updates,
  registry: BaamRegistry | null,
  install: (entry: RegistryExtension) => void,
  installed: ReadonlyMap<string, string>
) {
  const { extensions, defaultProvider, credits, onToggle, onConfigure, onRemove } = management;
  const updateKeys: string[] = [];
  const owned = extensions.map((ext): LibraryItem => {
    const builtIn = isBuiltInExtension(ext);
    const { inventory, entry } = bundleListing(ext, updates.inventory, registry, installed);
    const name = entry?.name ?? getFriendlyTitle(ext);
    const tier = registry ? effectivePrivacy(registry, ext.name) : classifyExtension(ext.name);
    const enforcementUnconfirmed = tier === 'private' && !isBundledPrivateExtension(ext.name);
    const credit = entry ? registryCredit(credits, 'extensions', entry.id) : null;
    const provenance =
      builtIn && tier === 'public'
        ? copy.builtInProvenance
        : registry
          ? extensionProvenance(registry, ext.name)
          : undefined;
    const refused = defaultProvider && extensionPairingRefused(ext.name, defaultProvider.tier);
    const eligible =
      inventory?.updateVersion &&
      !inventory.held &&
      !inventory.checkFailed &&
      window.electron?.applyExtensionUpdates
        ? inventory
        : undefined;
    if (eligible) updateKeys.push(eligible.key);
    const heldId = inventory?.held && inventory.heldId;

    return {
      id: extensionItemId(ext),
      registryId: entry?.id,
      source: builtIn ? 'builtin' : entry || inventory ? 'installed' : 'personal',
      group: inventory && !entry ? 'Other installed bundles' : undefined,
      name,
      version:
        inventory?.version &&
        entry &&
        inventory.version.replace(/^v/, '') !== entry.version.replace(/^v/, '')
          ? inventory.version
          : (entry?.version ?? inventory?.version),
      description: getSubtitle(ext).description ?? '',
      keywords: [ext.name],
      enabled: ext.enabled,
      onToggle: (enabled) => (enabled === ext.enabled ? undefined : onToggle(ext)),
      toggleLabel: name,
      tier,
      enforcementUnconfirmed,
      tierHelp: provenance,
      affiliation: registry ? affiliation(registry, entry) : undefined,
      notice:
        refused || inventory?.held || inventory?.checkFailed ? (
          <>
            {refused && (
              <strong className="font-semibold">
                {copy.unavailableHelp(ext.enabled, defaultProvider.name, enforcementUnconfirmed)}
              </strong>
            )}
            {inventory?.held && (
              <span>
                Update held. This release has no lock file. Review the update notice before changing
                pinned packages.
              </span>
            )}
            {inventory?.checkFailed && <span>Could not check for updates.</span>}
          </>
        ) : undefined,
      credit,
      release: inventory && releaseLines(inventory),
      license: entry?.license,
      facts: [
        ['Name', ext.name],
        ['Type', ext.type],
      ],
      sections:
        'available_tools' in ext && ext.available_tools?.length
          ? [{ title: 'Available tools', items: ext.available_tools }]
          : undefined,
      ...links(entry),
      primary: eligible
        ? {
            label: 'Update',
            action: 'update',
            disabled: updates.busy,
            onSelect: () => updates.run([eligible.key]),
          }
        : heldId
          ? {
              label: 'Review update…',
              action: null,
              closeCard: true,
              disabled: updates.busy,
              onSelect: () => reviewHeldUpdate(heldId, name, inventory?.updateVersion),
            }
          : undefined,
      updateVersion: eligible?.updateVersion,
      menu: editable(ext)
        ? [
            { label: copy.configure, action: 'configure', onSelect: () => onConfigure(ext) },
            ...(!builtIn
              ? [
                  { kind: 'separator' as const },
                  {
                    label: copy.remove,
                    action: 'delete' as const,
                    destructive: true,
                    onSelect: () => onRemove(ext),
                  },
                ]
              : []),
          ]
        : [],
      rowId: 'extension-' + kebabCase(ext.name),
      rowAttributes: { 'data-extension-row': '', 'data-extension-name': ext.name },
    };
  });
  const market =
    registry?.extensions.map((entry): LibraryItem => {
      const matches = matchingExtensions(extensions, entry);
      const copies = owned.filter((item) => item.registryId === entry.id);
      const confirmed = copies.length === 1 ? copies[0] : undefined;
      const configured = confirmed
        ? extensions.find((ext) => extensionItemId(ext) === confirmed.id)
        : undefined;
      const key = entry.extension_name ?? entry.name;
      const tier = effectivePrivacy(registry, key);
      const enforcementUnconfirmed = tier === 'private' && !isBundledPrivateExtension(key);
      const asset = links(entry);
      const conflict = !confirmed && matches.length > 0;
      const unavailable =
        defaultProvider && tier === 'private' && defaultProvider.tier === 'public';
      return {
        id: 'market:' + entry.id,
        registryId: entry.id,
        source: 'market',
        name: entry.name,
        description: entry.description,
        version: entry.version,
        keywords: [entry.id, entry.extension_name ?? ''],
        installed: Boolean(confirmed),
        tier,
        enforcementUnconfirmed,
        tierHelp: extensionProvenance(registry, key),
        affiliation: affiliation(registry, entry),
        credit: registryCredit(credits, 'extensions', entry.id),
        notice:
          conflict || unavailable || (!asset.download && !confirmed) ? (
            <>
              {unavailable && (
                <strong className="font-semibold">
                  {copy.unavailableHelp(false, defaultProvider.name, enforcementUnconfirmed)}
                </strong>
              )}
              {conflict && (
                <span>
                  A configured extension already uses this name. Check its source in Yours before
                  installing.
                </span>
              )}
              {!asset.download && !confirmed && (
                <span>There is no verified release link for this listing.</span>
              )}
            </>
          ) : undefined,
        release: [entry.version.replace(/^v/, '')],
        license: entry.license,
        facts: [['Publisher', entry.organization]],
        ...asset,
        primary:
          configured && editable(configured)
            ? {
                label: copy.configure,
                action: null,
                closeCard: true,
                onSelect: () => onConfigure(configured),
              }
            : confirmed
              ? undefined
              : conflict && matches.length === 1 && editable(matches[0])
                ? {
                    label: 'Review configuration…',
                    action: null,
                    closeCard: true,
                    onSelect: () => onConfigure(matches[0]),
                  }
                : {
                    label: 'Install',
                    action: null,
                    closeCard: true,
                    disabled: conflict || !asset.download,
                    onSelect: () => install(entry),
                  },
      };
    }) ?? [];
  return { items: [...owned, ...market], updateKeys: [...new Set(updateKeys)] };
}
