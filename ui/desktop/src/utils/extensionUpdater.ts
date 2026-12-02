import { readBoundedResponse } from './boundedDownload';
/** Select a published release for each package inventoried by the selected daemon.
 * The daemon owns its files, setup, rollback and enrollment throughout the update.
 */
import { createHash } from 'crypto';
import { readCheckedZip, type CheckedZip } from './safeZip';
import log from './logger';
import { isRegistryDocument, type RegistryFetchResult } from './registryCache';
import {
  checkBundleManifest,
  chooseExtensionRelease,
  cleanVersion,
  type InstalledManifest,
} from './extensionReleaseSource';
import bundledRegistry from '../components/baam/registry.fallback.json';

// ─── Types ────────────────────────────────────────────────────────────────────

interface ExtensionManifest extends InstalledManifest {
  display_name: string;
  description: string;
}

interface ExtensionUpdateInfo {
  name: string;
  displayName: string;
  currentVersion: string;
  latestVersion: string;
  downloadUrl: string;
  /** The release asset's file name, for the notices. */
  assetName: string;
  /** 64 lowercase hex digits: the digest GitHub published for the asset. */
  sha256: string;
  /** The installed manifest the bundle is held to. */
  installed: ExtensionManifest;
  folderName: string;
  installKey: string;
  /**
   * OP-P0-11: the daemon says the installed version's Python packages are
   * pinned by the `uv.lock` its bundle shipped. True when it does not say.
   */
  installedPinned: boolean;
}

export interface ExtensionUpdateEvent {
  type:
    | 'update-found'
    | 'update-start'
    | 'update-progress'
    | 'update-done'
    | 'update-held'
    | 'update-error'
    | 'all-done';
  ext?: string;
  displayName?: string;
  from?: string;
  to?: string;
  percent?: number;
  error?: string;
  updatedCount?: number;
  /**
   * OP-P0-11, on `update-done`: the new bundle shipped no `uv.lock`, so the
   * daemon resolved its packages during the update. Absent otherwise.
   */
  dependenciesUnpinned?: boolean;
  /**
   * OP-P0-11, on `all-done`: the display names of the updated extensions whose
   * new bundles shipped no `uv.lock`. Absent when there were none.
   */
  unpinned?: string[];
  /**
   * OP-P0-11, on `update-held`: the handle the person's acceptance names
   * ({@link acceptUnpinnedExtensionUpdate}). The release was not applied
   * because its bundle ships no `uv.lock` while the installed version's
   * packages are pinned by the one its author shipped.
   */
  heldId?: string;
}

// ─── Helpers ──────────────────────────────────────────────────────────────────

/**
 * Where the BAAM catalogue comes from. `main.ts` registers the live one (the
 * same document and last-good cache `registry:fetch` serves the Browse modal)
 * before the startup check is scheduled; the menu's own checks call
 * `runExtensionUpdateCheck()` with no argument and read the same loader.
 */
export type ExtensionUpdateRegistryLoader = () => Promise<RegistryFetchResult | null | undefined>;

let registryLoader: ExtensionUpdateRegistryLoader | undefined;

export function setExtensionUpdateRegistry(
  loader: ExtensionUpdateRegistryLoader | undefined
): void {
  registryLoader = loader;
}

/**
 * The catalogue for one check: the registered loader's document, or the
 * snapshot bundled with the app when there is no loader or it has nothing to
 * give (offline with no cache, a page that is not a catalogue). Falling back
 * matters: with no catalogue at all, a BAAM-listed extension would be treated
 * as unlisted and asked of `releases/latest`, which is exactly what its row
 * exists to prevent. A stale snapshot can never move an install backwards,
 * because only a newer version is ever installed.
 */
async function loadUpdateRegistry(): Promise<unknown> {
  if (registryLoader) {
    try {
      const result = await registryLoader();
      if (result && isRegistryDocument(result.registry)) return result.registry;
      log.warn(
        '[ExtensionUpdater] The marketplace catalog could not be read; using the one bundled with the app.',
        result?.error ?? ''
      );
    } catch (err) {
      log.warn(
        '[ExtensionUpdater] The marketplace catalog could not be read; using the one bundled with the app.',
        (err as Error).message
      );
    }
  }
  return bundledRegistry;
}

/** Fetch with a timeout and a User-Agent header (GitHub requires it). */
async function fetchJson<T>(url: string, timeoutMs = 15000): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const res = await fetch(url, {
      signal: controller.signal,
      headers: { 'User-Agent': 'Biorouter-ExtensionUpdater/1.0' },
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}: ${url}`);
    return (await res.json()) as T;
  } finally {
    clearTimeout(timer);
  }
}

/**
 * The largest bundle the updater reads. A bundle is held in memory whole so its
 * digest can be checked before anything is written, so an unbounded download is
 * unbounded memory. Extension bundles are megabytes; this leaves room for one
 * that ships a runtime.
 */
export const MAX_BUNDLE_BYTES = 256 * 1024 * 1024;

/**
 * Download a URL into memory, tracking progress, refusing more than `maxBytes`:
 * by the stated size before reading, and by the bytes received while reading,
 * since the stated size is the server's word.
 */
export async function downloadBytes(
  url: string,
  onProgress: (percent: number) => void,
  maxBytes = MAX_BUNDLE_BYTES
): Promise<Buffer> {
  const res = await fetch(url, {
    headers: { 'User-Agent': 'Biorouter-ExtensionUpdater/1.0' },
  });
  if (!res.ok) throw new Error(`Download failed: HTTP ${res.status}`);

  return readBoundedResponse(res, maxBytes, onProgress);
}

/**
 * Releases this run of the app refused for what the published bundle IS (its
 * manifest, or entries that cannot be extracted safely), keyed by the install
 * and the asset's digest. The same bytes are refused the same way at every
 * check, so the notice is shown once per run rather than at each startup and
 * menu check; a new release has a new digest and is judged afresh. A digest
 * mismatch or a network failure is not recorded: those can pass on a retry.
 */
const refusedReleases = new Set<string>();

function refusalKey(installKey: string, sha256: string): string {
  return `${installKey}\0${sha256}`;
}

/** A refusal that comes from the published bytes themselves. */
export class BundleRefusal extends Error {}

/**
 * The bundle's own `manifest.json`, parsed from the checked map (the one entry
 * the extraction writes there), or null when it has none it can read.
 */
function readBundleManifest(checked: CheckedZip): unknown {
  const entry = checked.file('manifest.json');
  if (!entry) return null;
  try {
    return JSON.parse(entry.data.toString('utf8'));
  } catch {
    return null;
  }
}

// ─── Core update flow ─────────────────────────────────────────────────────────

/** The file that pins a bundle's Python packages (`pinning::LOCK_FILE` in the daemon). */
const LOCK_FILE = 'uv.lock';

/**
 * OP-P0-11. Releases held because applying them would resolve the packages of
 * an install its author pinned, by `heldId`, until a person accepts one or the
 * app quits. A held release is not refused: it is offered again at the next
 * check, and the notice dedupes on its own text.
 */
const heldUpdates = new Map<string, { hostId: string; info: ExtensionUpdateInfo }>();

function heldIdFor(info: ExtensionUpdateInfo): string {
  return createHash('sha256').update(refusalKey(info.installKey, info.sha256)).digest('hex');
}

/** What the daemon says about an update it committed. */
export interface PackageUpdateResult {
  /**
   * OP-P0-11: the new bundle shipped no `uv.lock`, so its packages were
   * resolved during the update rather than pinned by its author.
   */
  dependenciesUnpinned?: boolean;
}

export interface PackageUpdateHost {
  id: string;
  notify: (event: ExtensionUpdateEvent) => void;
  inventory: () => Promise<
    Array<{
      manifest: ExtensionManifest;
      folderName: string;
      hasRenamedSibling: boolean;
      /**
       * OP-P0-11: the installed version's Python packages are pinned by the
       * `uv.lock` its bundle shipped. A daemon that does not say is read as
       * pinned, so an update that would unpin it waits for a person.
       */
      dependenciesPinned?: boolean;
    }>
  >;
  update: (
    bytes: Buffer,
    input: {
      folderName: string;
      installed: ExtensionManifest;
      version: string;
      sha256: string;
      /**
       * OP-P0-11: a person accepted that the new bundle ships no `uv.lock`, so
       * its packages are resolved during the update. Sent only from
       * {@link acceptUnpinnedExtensionUpdate}; the daemon refuses such an update
       * of a pinned install without it.
       */
      acceptUnpinned?: true;
    }
  ) => Promise<PackageUpdateResult | void>;
}

interface InstalledExtension {
  hasRenamedSibling: boolean;
  manifest: ExtensionManifest;
  installKey: string;
  /** The folder's name under `extensions/`, which can differ from the manifest's name. */
  folderName: string;
  dependenciesPinned?: boolean;
}

async function checkExtensionUpdate(
  { manifest, installKey, folderName, hasRenamedSibling, dependenciesPinned }: InstalledExtension,
  registry: unknown
): Promise<ExtensionUpdateInfo | null> {
  let decision;
  try {
    decision = await chooseExtensionRelease({
      folderName,
      hasRenamedSibling,
      manifest,
      registry,
      fetchJson: (url) => fetchJson<unknown>(url),
    });
  } catch (err) {
    log.warn(
      `[ExtensionUpdater] Cannot fetch release for ${manifest.name}:`,
      (err as Error).message
    );
    return null;
  }

  switch (decision.kind) {
    case 'up-to-date':
      return null;
    case 'skip':
      log.info(`[ExtensionUpdater] Not checking ${folderName}: ${decision.reason}.`);
      return null;
    case 'refuse':
      log.warn(`[ExtensionUpdater] Not updating ${manifest.name}: ${decision.reason}.`);
      return null;
    case 'update':
      break;
  }

  const { release } = decision;
  if (refusedReleases.has(refusalKey(installKey, release.sha256))) {
    log.info(
      `[ExtensionUpdater] Not updating ${manifest.name}: ${release.tag}/${release.assetName} was refused earlier in this run.`
    );
    return null;
  }
  log.info(
    `[ExtensionUpdater] ${manifest.name} ${manifest.version} → ${release.version} ` +
      `from ${release.from === 'registry' ? 'its marketplace entry' : 'the latest release'} ` +
      `(${release.tag}/${release.assetName}${release.prerelease ? ', a prerelease' : ''})`
  );
  return {
    name: manifest.name,
    displayName: manifest.display_name,
    currentVersion: cleanVersion(manifest.version),
    latestVersion: release.version,
    downloadUrl: release.downloadUrl,
    assetName: release.assetName,
    sha256: release.sha256,
    installed: manifest,
    folderName,
    installKey,
    installedPinned: dependenciesPinned !== false,
  };
}

/** Thrown before anything is written when a release must wait for a person (OP-P0-11). */
class HeldForUnpinning extends Error {}

/**
 * Apply one update. Returns null when it failed or was held, or what the
 * daemon said about the committed update.
 *
 * OP-P0-11: unless `acceptUnpinned` (a person accepted it), a release whose
 * bundle ships no `uv.lock` is not applied over an install whose packages are
 * pinned by the lock its author shipped. It is held, said with `update-held`,
 * and left for {@link acceptUnpinnedExtensionUpdate}: this updater runs with
 * nobody present, and resolving packages unreviewed is what the lock prevents.
 */
async function applyUpdate(
  info: ExtensionUpdateInfo,
  send: (e: ExtensionUpdateEvent) => void,
  host: PackageUpdateHost,
  acceptUnpinned = false
): Promise<{ dependenciesUnpinned: boolean } | null> {
  let dependenciesUnpinned = false;
  try {
    send({
      type: 'update-start',
      ext: info.name,
      displayName: info.displayName,
      from: info.currentVersion,
      to: info.latestVersion,
    });

    // Download
    const bytes = await downloadBytes(info.downloadUrl, (percent) => {
      send({ type: 'update-progress', ext: info.name, percent });
    });
    send({ type: 'update-progress', ext: info.name, percent: 100 });

    // Every check below runs before the install is touched, so a refused bundle
    // leaves nothing to restore. The digest first, before the archive is even
    // opened: until it matches, these bytes are not the release.
    const actual = createHash('sha256').update(bytes).digest('hex');
    if (actual !== info.sha256) {
      throw new Error(
        `The download does not match the checksum GitHub published for ${info.assetName}. Nothing was changed.`
      );
    }
    let checked: CheckedZip;
    try {
      // One read of the downloaded bytes, checked whole by the one archive
      // entry rule (`safeZip.ts`): a layout readers disagree about, an entry
      // that is not one plain ASCII path, a link, or a second spelling of a
      // file (`./manifest.json`, `MANIFEST.JSON`) refuses the bundle before the
      // backup is taken. The manifest below is read from this
      // map. The daemon validates the same bytes before writing them.
      checked = readCheckedZip(bytes);
    } catch (err) {
      throw new BundleRefusal(`${(err as Error).message}. Nothing was changed.`);
    }
    const candidate = readBundleManifest(checked);
    const mismatch = checkBundleManifest(info.installed, candidate, info.latestVersion);
    if (mismatch) throw new BundleRefusal(`${mismatch} Nothing was changed.`);
    // The lock is read off the checked map, as the daemon reads it off the
    // checked archive.
    if (!acceptUnpinned && info.installedPinned && !checked.file(LOCK_FILE)) {
      throw new HeldForUnpinning();
    }

    const result = await host.update(bytes, {
      folderName: info.folderName,
      installed: info.installed,
      version: info.latestVersion,
      sha256: info.sha256,
      ...(acceptUnpinned ? { acceptUnpinned: true as const } : {}),
    });
    dependenciesUnpinned = result?.dependenciesUnpinned === true;
  } catch (err) {
    if (err instanceof HeldForUnpinning) {
      const heldId = heldIdFor(info);
      heldUpdates.set(heldId, { hostId: host.id, info });
      log.warn(
        `[ExtensionUpdater] Not updating ${info.name} to ${info.latestVersion} without a person: ` +
          `its bundle ships no ${LOCK_FILE}, while the installed version's packages are pinned by the one its author shipped.`
      );
      send({
        type: 'update-held',
        ext: info.name,
        displayName: info.displayName,
        from: info.currentVersion,
        to: info.latestVersion,
        heldId,
      });
      return null;
    }
    if (err instanceof BundleRefusal) refusedReleases.add(refusalKey(info.installKey, info.sha256));
    const error = (err as Error).message;
    log.error(`[ExtensionUpdater] Failed to update ${info.name}:`, error);
    send({ type: 'update-error', ext: info.name, error });
    return null;
  }

  send({
    type: 'update-done',
    ext: info.name,
    displayName: info.displayName,
    to: info.latestVersion,
    // OP-P0-11: said to the window, not only in the daemon log.
    ...(dependenciesUnpinned ? { dependenciesUnpinned: true } : {}),
  });
  log.info(`[ExtensionUpdater] Updated ${info.name} → ${info.latestVersion}`);
  if (dependenciesUnpinned) {
    log.warn(
      `[ExtensionUpdater] ${info.name} ${info.latestVersion} ships no uv.lock, so its packages were resolved during the update.`
    );
  }
  return { dependenciesUnpinned };
}

// ─── Public entry point ───────────────────────────────────────────────────────

const checks = new Map<string, Promise<void>>();
let selectedHost: (() => PackageUpdateHost | undefined) | undefined;

export function setExtensionUpdateHost(resolve: () => PackageUpdateHost | undefined): void {
  selectedHost = resolve;
}

export function runExtensionUpdateCheck(): Promise<void> {
  const host = selectedHost?.();
  if (!host) return Promise.resolve();
  const key = host.id;
  const underway = checks.get(key);
  if (underway) return underway;
  const check: Promise<void> = checkInstalledExtensionUpdates(host).finally(() => {
    // An acceptance that started meanwhile registered itself after this check.
    if (checks.get(key) === check) checks.delete(key);
  });
  checks.set(key, check);
  return check;
}

async function checkInstalledExtensionUpdates(host: PackageUpdateHost): Promise<void> {
  const installed: InstalledExtension[] = (await host.inventory()).map((row) => ({
    ...row,
    installKey: JSON.stringify([host.id, row.folderName]),
  }));
  if (installed.length === 0) {
    log.info('[ExtensionUpdater] No installed extensions found.');
    return;
  }
  const registry = await loadUpdateRegistry();

  const send = host.notify;

  let updatedCount = 0;
  const unpinned: string[] = [];
  for (const extension of installed) {
    let updateInfo: ExtensionUpdateInfo | null = null;
    try {
      updateInfo = await checkExtensionUpdate(extension, registry);
    } catch (err) {
      // Network/parse error — skip silently (offline fallback)
      log.warn(`[ExtensionUpdater] Skipping ${extension.manifest.name}:`, (err as Error).message);
      continue;
    }

    if (!updateInfo) continue;

    send({
      type: 'update-found',
      ext: updateInfo.name,
      displayName: updateInfo.displayName,
      from: updateInfo.currentVersion,
      to: updateInfo.latestVersion,
    });
    const applied = await applyUpdate(updateInfo, send, host);
    if (!applied) continue;
    updatedCount++;
    if (applied.dependenciesUnpinned) unpinned.push(updateInfo.displayName || updateInfo.name);
  }

  send({ type: 'all-done', updatedCount, ...(unpinned.length > 0 ? { unpinned } : {}) });
  log.info(`[ExtensionUpdater] Done. ${updatedCount} extension(s) updated.`);
}

/**
 * OP-P0-11. A person accepted a held release (`update-held`): apply it, its
 * packages resolved during the update, and report it like any other update.
 * Sent once per acceptance; the release must still be the one held (the same
 * bytes, by digest) and the install still the one it was held over, which the
 * daemon checks again.
 */
export async function acceptUnpinnedExtensionUpdate(
  heldId: string
): Promise<{ ok: true } | { error: string }> {
  const held = heldUpdates.get(heldId);
  if (!held) {
    return {
      error:
        'This update is no longer waiting. Choose Check for Extension Updates to look for it again.',
    };
  }
  const host = selectedHost?.();
  if (!host) {
    return { error: 'The extension service is not available in this window.' };
  }
  if (host.id !== held.hostId) {
    return {
      error:
        'The window that found this update is not the one in front. Open it and choose Check for Extension Updates.',
    };
  }
  heldUpdates.delete(heldId);
  const underway = checks.get(host.id);
  const accepted = (async () => {
    await underway?.catch(() => undefined);
    const { info } = held;
    const applied = await applyUpdate(info, host.notify, host, true);
    if (!applied) return;
    host.notify({
      type: 'all-done',
      updatedCount: 1,
      ...(applied.dependenciesUnpinned ? { unpinned: [info.displayName || info.name] } : {}),
    });
  })().finally(() => {
    if (checks.get(host.id) === accepted) checks.delete(host.id);
  });
  checks.set(host.id, accepted);
  await accepted;
  return { ok: true };
}

/**
 * Called from main.ts after the app window is ready. The delay is supplied by the
 * caller so every startup task's timing lives in one place — see
 * `utils/startupSchedule.ts`.
 */
export function scheduleExtensionUpdateCheck(delayMs = 15_000): void {
  setTimeout(() => {
    runExtensionUpdateCheck().catch((err) => log.error('[ExtensionUpdater] Unhandled error:', err));
  }, delayMs);
}
