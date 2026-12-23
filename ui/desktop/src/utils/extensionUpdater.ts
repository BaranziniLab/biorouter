import { readBoundedResponse } from './boundedDownload';
/** Select a published release for each package inventoried by the selected daemon.
 * The daemon owns its files, setup, rollback and enrollment throughout the update.
 */
import { createHash, createHmac, randomBytes } from 'crypto';
import { readCheckedZip, type CheckedZip } from './safeZip';
import log from './logger';
import { errorKind, errorTrace } from './logText';
import { isRegistryDocument, type RegistryFetchResult } from './registryCache';
import {
  checkBundleManifest,
  chooseExtensionRelease,
  cleanVersion,
  parseGitHubRepo,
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

/** Renderer view of a daemon install. Package sources, credentials and install inputs stay in main. */
export interface ExtensionUpdateRow {
  key: string;
  name: string;
  folderName: string;
  entryPoint?: string;
  repository?: string;
  registryId?: string;
  version: string;
  updateVersion?: string;
  held?: boolean;
  heldId?: string;
  checkFailed?: boolean;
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
export type ExtensionUpdateRegistryLoader = (
  signal?: AbortSignal
) => Promise<RegistryFetchResult | null | undefined>;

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
async function loadUpdateRegistry(signal: AbortSignal): Promise<unknown> {
  if (registryLoader) {
    try {
      const result = await registryLoader(signal);
      signal.throwIfAborted();
      if (result && isRegistryDocument(result.registry)) return result.registry;
      log.warn(
        '[ExtensionUpdater] The marketplace catalog could not be read; using the one bundled with the app.',
        result?.error ? errorKind(result.error) : ''
      );
    } catch (err) {
      // The app is quitting: the run ends here, with nothing to warn about.
      if (signal.aborted) throw err;
      log.warn(
        '[ExtensionUpdater] The marketplace catalog could not be read; using the one bundled with the app.',
        errorKind(err)
      );
    }
  }
  return bundledRegistry;
}

// ─── Stopping at quit ─────────────────────────────────────────────────────────

/**
 * One controller per update run underway (a check, or an update a person
 * accepted). Every network request of the run carries its signal, so quitting
 * the app ({@link abortExtensionUpdates}) ends them instead of leaving a stalled
 * request open while the app exits.
 */
const activeRuns = new Set<AbortController>();

/** Set once the app is really quitting; from then on no run starts. */
let quitting = false;

/** Scheduled checks' timers, each until it fires. */
const scheduledChecks = new Set<ReturnType<typeof setTimeout>>();

/** What a run's signal carries when the app quits. */
class UpdateRunStopped extends Error {
  constructor() {
    super('The extension update check stopped because Biorouter is quitting.');
    this.name = 'AbortError';
  }
}

/**
 * The app is really quitting: stop every update run underway and every
 * scheduled check, and start none for the rest of this process. Safe with
 * nothing running, and safe to repeat. A stopped run reports no error, and
 * nothing is written or installed after it stops. An update the daemon was
 * already applying is left to the daemon, which owns its rollback; if that
 * request then fails, the failure is not reported, and if it succeeds, it is.
 */
export function abortExtensionUpdates(): void {
  quitting = true;
  for (const timer of scheduledChecks) clearTimeout(timer);
  scheduledChecks.clear();
  if (activeRuns.size === 0) return;
  log.info('[ExtensionUpdater] Stopping the extension update check: Biorouter is quitting.');
  const runs = [...activeRuns];
  activeRuns.clear();
  for (const run of runs) run.abort(new UpdateRunStopped());
}

/**
 * Call {@link abortExtensionUpdates} when the app is really quitting. That is
 * `will-quit`, not `before-quit`: `before-quit` also fires for a quit that is
 * then deferred (main.ts waits there for dictation to restore the clipboard) or
 * cancelled (a window that refuses to close), and a cancelled quit must leave
 * updates on. `will-quit` comes once every window has closed, and no handler
 * in this app cancels it.
 */
export function stopExtensionUpdatesAtQuit(app: {
  on(event: 'will-quit', listener: () => void): unknown;
}): void {
  app.on('will-quit', () => abortExtensionUpdates());
}

/** A new run's controller, registered until `finish` is called. Already stopped once quitting. */
function startRun(): { signal: AbortSignal; finish: () => void } {
  const run = new AbortController();
  if (quitting) run.abort(new UpdateRunStopped());
  else activeRuns.add(run);
  return { signal: run.signal, finish: () => activeRuns.delete(run) };
}

/** A controller that aborts with `parent`. `dispose` detaches it when the request ends. */
function childOf(parent: AbortSignal | undefined): {
  controller: AbortController;
  dispose: () => void;
} {
  const controller = new AbortController();
  if (!parent) return { controller, dispose: () => {} };
  const onAbort = () => controller.abort(parent.reason);
  if (parent.aborted) onAbort();
  else parent.addEventListener('abort', onAbort, { once: true });
  return { controller, dispose: () => parent.removeEventListener('abort', onAbort) };
}

/** Fetch with a timeout and a User-Agent header (GitHub requires it). */
async function fetchJson<T>(url: string, signal?: AbortSignal, timeoutMs = 15000): Promise<T> {
  const { controller, dispose } = childOf(signal);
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
    dispose();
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
 * How long a bundle download may go with nothing arriving (no response, then
 * no bytes) before it is given up as stalled. An idle bound, not a total one:
 * a slow download that keeps delivering runs as long as it needs. A healthy
 * link, however slow, delivers something every few seconds, while TCP's
 * retransmission backoff during a brief outage can hold delivery for about
 * half a minute; one minute rides that out and still frees a dead connection.
 */
export const DOWNLOAD_IDLE_TIMEOUT_MS = 60_000;

/**
 * Download a URL into memory, tracking progress, refusing more than `maxBytes`:
 * by the stated size before reading, and by the bytes received while reading,
 * since the stated size is the server's word. Stops when `signal` aborts (with
 * its reason), or when nothing arrives for `idleTimeoutMs`.
 */
export async function downloadBytes(
  url: string,
  onProgress: (percent: number) => void,
  maxBytes = MAX_BUNDLE_BYTES,
  {
    signal,
    idleTimeoutMs = DOWNLOAD_IDLE_TIMEOUT_MS,
  }: { signal?: AbortSignal; idleTimeoutMs?: number } = {}
): Promise<Buffer> {
  const { controller, dispose } = childOf(signal);
  const stalled = new Error(
    `The download stalled: nothing arrived for ${Math.round(idleTimeoutMs / 1000)} seconds. Nothing was changed.`
  );
  let idle: ReturnType<typeof setTimeout> | undefined;
  const awaitData = () => {
    clearTimeout(idle);
    idle = setTimeout(() => controller.abort(stalled), idleTimeoutMs);
  };
  awaitData();
  try {
    const res = await fetch(url, {
      signal: controller.signal,
      headers: { 'User-Agent': 'Biorouter-ExtensionUpdater/1.0' },
    });
    if (!res.ok) throw new Error(`Download failed: HTTP ${res.status}`);
    awaitData();

    return await readBoundedResponse(res, maxBytes, onProgress, {
      signal: controller.signal,
      onData: awaitData,
    });
  } catch (err) {
    // The stall or the quit, not the fetch implementation's own abort error.
    if (controller.signal.aborted) throw controller.signal.reason;
    throw err;
  } finally {
    clearTimeout(idle);
    dispose();
  }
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
const accepting = new Set<string>();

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
  /** `signal` aborts when the app quits ({@link abortExtensionUpdates}). */
  inventory: (signal?: AbortSignal) => Promise<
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
  registry: unknown,
  signal: AbortSignal,
  onFailure?: () => void
): Promise<ExtensionUpdateInfo | null> {
  let decision;
  try {
    decision = await chooseExtensionRelease({
      folderName,
      hasRenamedSibling,
      manifest,
      registry,
      fetchJson: (url) => fetchJson<unknown>(url, signal),
    });
  } catch (err) {
    if (signal.aborted) throw err;
    log.warn(`[ExtensionUpdater] Cannot fetch release for ${manifest.name}:`, errorKind(err));
    onFailure?.();
    return null;
  }
  signal.throwIfAborted();

  switch (decision.kind) {
    case 'up-to-date':
      return null;
    case 'skip':
      log.info(`[ExtensionUpdater] Not checking ${folderName}: ${decision.reason}.`);
      return null;
    case 'refuse':
      onFailure?.();
      log.warn(`[ExtensionUpdater] Not updating ${manifest.name}: ${decision.reason}.`);
      return null;
    case 'update':
      break;
  }

  const { release } = decision;
  if (refusedReleases.has(refusalKey(installKey, release.sha256))) {
    onFailure?.();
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
 * Apply one update. Returns null for a hold, the reported error on failure,
 * or what the daemon said about the committed update.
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
  signal: AbortSignal,
  acceptUnpinned = false
): Promise<{ dependenciesUnpinned: boolean } | { error: string } | null> {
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
    const bytes = await downloadBytes(
      info.downloadUrl,
      (percent) => {
        send({ type: 'update-progress', ext: info.name, percent });
      },
      MAX_BUNDLE_BYTES,
      { signal }
    );
    signal.throwIfAborted();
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

    // The last point at which a stopped run leaves the install untouched. The
    // request below is not aborted once sent: the daemon owns the update and
    // its rollback from there.
    signal.throwIfAborted();
    const result = await host.update(bytes, {
      folderName: info.folderName,
      installed: info.installed,
      version: info.latestVersion,
      sha256: info.sha256,
      ...(acceptUnpinned ? { acceptUnpinned: true as const } : {}),
    });
    dependenciesUnpinned = result?.dependenciesUnpinned === true;
  } catch (err) {
    // The app is quitting: no error notice, and nothing held or recorded as
    // refused. This includes a daemon request that failed after the quit.
    if (signal.aborted) throw err;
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
    if (err instanceof BundleRefusal) {
      refusedReleases.add(refusalKey(info.installKey, info.sha256));
      heldUpdates.delete(heldIdFor(info));
      pending.get(host.id)?.delete(info.installKey);
    }
    const error = (err instanceof Error && err.message) || 'The extension update failed.';
    log.error(`[ExtensionUpdater] Failed to update ${info.name}:`, errorKind(err));
    send({ type: 'update-error', ext: info.name, error });
    return { error };
  }

  pending.get(host.id)?.delete(info.installKey);
  heldUpdates.delete(heldIdFor(info));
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

const checks = new Map<string, { work: Promise<void>; page?: boolean }>();

// A page read must wait for an install in flight. A page check and a startup check
// cannot satisfy one another: only the latter is allowed to apply updates as it goes.
async function pageOperation<T>(
  host: PackageUpdateHost,
  operation: (installed: InstalledExtension[], signal: AbortSignal) => Promise<T>
): Promise<T> {
  const previous = checks.get(host.id)?.work;
  const run = startRun();
  const result = (async () => {
    await previous?.catch(() => undefined);
    run.signal.throwIfAborted();
    const installed = await readInstalled(host, run.signal);
    return operation(installed, run.signal);
  })();
  const work = result.then(
    () => undefined,
    () => undefined
  );
  checks.set(host.id, { work, page: true });
  try {
    return await result;
  } finally {
    run.finish();
    if (checks.get(host.id)?.work === work) checks.delete(host.id);
  }
}

interface PageOffer {
  snapshot: string;
  key: string;
  version?: string;
  checkFailed: boolean;
}

const pending = new Map<string, Map<string, PageOffer>>();

// Bind the selection to the whole manifest without giving the renderer a
// reproducible digest of any private fields it contains.
const selectionSecret = randomBytes(32);

function fingerprint(parts: unknown[]): string {
  return createHmac('sha256', selectionSecret).update(JSON.stringify(parts)).digest('hex');
}

function snapshotOf(row: InstalledExtension): string {
  return fingerprint([
    row.installKey,
    row.manifest,
    row.hasRenamedSibling,
    row.dependenciesPinned !== false,
  ]);
}

function selectionKey(snapshot: string, info: ExtensionUpdateInfo): string {
  return fingerprint([snapshot, info.latestVersion, info.sha256, info.downloadUrl]);
}

function inventoryRows(
  host: PackageUpdateHost,
  installed: InstalledExtension[]
): ExtensionUpdateRow[] {
  const offers = pending.get(host.id);
  const holds = [...heldUpdates.values()].filter((held) => held.hostId === host.id).reverse();
  return installed.map((row) => {
    const { manifest, folderName, installKey } = row;
    const snapshot = snapshotOf(row);
    const offer = offers?.get(installKey);
    const current = offer?.snapshot === snapshot ? offer : undefined;
    const held = holds.find(
      ({ info }) =>
        info.installKey === installKey &&
        !row.hasRenamedSibling &&
        row.dependenciesPinned !== false &&
        JSON.stringify(info.installed) === JSON.stringify(manifest) &&
        (!current?.version || current.key === selectionKey(snapshot, info))
    )?.info;
    const repo = parseGitHubRepo(manifest.repository);
    const entry = manifest.entry_point;
    return {
      key: current?.key ?? snapshot,
      name: manifest.name,
      folderName,
      version: manifest.version,
      ...(typeof entry === 'string' && !/^(?:[a-z]:|[/\\])|(?:^|[/\\])\.\.(?:[/\\]|$)/i.test(entry)
        ? { entryPoint: entry }
        : {}),
      ...(repo ? { repository: `https://github.com/${repo.owner}/${repo.repo}` } : {}),
      ...(current?.version ? { updateVersion: current.version } : {}),
      ...(current?.checkFailed ? { checkFailed: true } : {}),
      ...(held ? { updateVersion: held.latestVersion, held: true, heldId: heldIdFor(held) } : {}),
    };
  });
}

export function extensionUpdateInventory(host: PackageUpdateHost): Promise<ExtensionUpdateRow[]> {
  return pageOperation(host, async (installed) => inventoryRows(host, installed));
}

export function checkExtensionUpdates(host: PackageUpdateHost): Promise<ExtensionUpdateRow[]> {
  return pageOperation(host, async (installed, signal) => {
    const offers = new Map<string, PageOffer>();
    const registry = installed.length ? await loadUpdateRegistry(signal) : undefined;
    for (const row of installed) {
      signal.throwIfAborted();
      const snapshot = snapshotOf(row);
      let checkFailed = false;
      const update = await checkExtensionUpdate(row, registry, signal, () => {
        checkFailed = true;
      });
      offers.set(row.installKey, {
        snapshot,
        key: update ? selectionKey(snapshot, update) : snapshot,
        version: update?.latestVersion,
        checkFailed,
      });
    }
    signal.throwIfAborted();
    pending.set(host.id, offers);
    return inventoryRows(host, installed);
  });
}

export async function applyExtensionUpdates(host: PackageUpdateHost, keys: unknown): Promise<void> {
  if (
    !Array.isArray(keys) ||
    !keys.length ||
    keys.some((key) => typeof key !== 'string' || !/^[a-f0-9]{64}$/.test(key)) ||
    new Set(keys).size !== keys.length
  ) {
    throw new Error('Select the extensions you want to update.');
  }
  const selected = new Set<string>(keys);
  await pageOperation(host, async (installed, signal) => {
    const rows = inventoryRows(host, installed);
    const expired = 'The selected updates have changed. Check for updates again.';
    const matched = new Set<string>();
    const chosen = installed.filter((_, index) => {
      const row = rows[index];
      if (!selected.has(row.key)) return false;
      if (!row.updateVersion || matched.has(row.key)) throw new Error(expired);
      matched.add(row.key);
      return !row.held;
    });
    if (!chosen.length || matched.size !== selected.size) throw new Error(expired);

    // Revalidate the entire selection before the first download. A new release, a
    // replacement asset or a different installed manifest requires another choice.
    const registry = await loadUpdateRegistry(signal);
    const updates: ExtensionUpdateInfo[] = [];
    for (const row of chosen) {
      signal.throwIfAborted();
      const info = await checkExtensionUpdate(row, registry, signal);
      if (!info || !selected.has(selectionKey(snapshotOf(row), info))) {
        pending.get(host.id)?.delete(row.installKey);
        throw new Error(expired);
      }
      updates.push(info);
    }

    let updatedCount = 0;
    const unpinned: string[] = [];
    for (const info of updates) {
      signal.throwIfAborted();
      const applied = await applyUpdate(info, host.notify, host, signal);
      if (!applied || 'error' in applied) continue;
      updatedCount++;
      if (applied.dependenciesUnpinned) unpinned.push(info.displayName || info.name);
    }
    host.notify({ type: 'all-done', updatedCount, ...(unpinned.length ? { unpinned } : {}) });
    if (updatedCount < updates.length) {
      throw new Error('Some updates could not be applied. Review the extension notices.');
    }
  });
}

let selectedHost: (() => PackageUpdateHost | undefined) | undefined;

export function setExtensionUpdateHost(resolve: () => PackageUpdateHost | undefined): void {
  selectedHost = resolve;
}

export function runExtensionUpdateCheck(): Promise<void> {
  if (quitting) return Promise.resolve();
  const host = selectedHost?.();
  if (!host) return Promise.resolve();
  const key = host.id;
  const underway = checks.get(key);
  if (underway && !underway.page) return underway.work;
  const run = startRun();
  const begin = () => {
    run.signal.throwIfAborted();
    return checkInstalledExtensionUpdates(host, run.signal);
  };
  const check: Promise<void> = (underway ? underway.work.then(begin) : begin())
    .catch((err) => {
      // A run stopped at quit ends quietly, whatever ended it; the app is
      // closing, and `abortExtensionUpdates` said so once.
      if (!run.signal.aborted) throw err;
    })
    .finally(() => {
      run.finish();
      // An acceptance that started meanwhile registered itself after this check.
      if (checks.get(key)?.work === check) checks.delete(key);
    });
  checks.set(key, { work: check });
  return check;
}

async function readInstalled(
  host: PackageUpdateHost,
  signal: AbortSignal
): Promise<InstalledExtension[]> {
  const installed: InstalledExtension[] = (await host.inventory(signal)).map((row) => ({
    ...row,
    installKey: JSON.stringify([host.id, row.folderName]),
  }));
  signal.throwIfAborted();
  return installed;
}

async function checkInstalledExtensionUpdates(
  host: PackageUpdateHost,
  signal: AbortSignal
): Promise<void> {
  const installed = await readInstalled(host, signal);
  if (installed.length === 0) {
    log.info('[ExtensionUpdater] No installed extensions found.');
    return;
  }
  const registry = await loadUpdateRegistry(signal);

  const send = host.notify;

  let updatedCount = 0;
  const unpinned: string[] = [];
  for (const extension of installed) {
    let updateInfo: ExtensionUpdateInfo | null = null;
    try {
      updateInfo = await checkExtensionUpdate(extension, registry, signal);
    } catch (err) {
      if (signal.aborted) throw err;
      // Network/parse error — skip silently (offline fallback)
      log.warn(`[ExtensionUpdater] Skipping ${extension.manifest.name}:`, errorKind(err));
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
    const applied = await applyUpdate(updateInfo, send, host, signal);
    if (!applied || 'error' in applied) continue;
    updatedCount++;
    if (applied.dependenciesUnpinned) unpinned.push(updateInfo.displayName || updateInfo.name);
  }

  send({ type: 'all-done', updatedCount, ...(unpinned.length > 0 ? { unpinned } : {}) });
  log.info(`[ExtensionUpdater] Done. ${updatedCount} extension(s) updated.`);
}

/**
 * The answer to an acceptance. `stopped`: the app is quitting, so nothing was
 * applied and the update is still held; it is neither a success nor an error,
 * and the window shows nothing for it. A reported error already reached the
 * window via update-error.
 */
export type AcceptUnpinnedResult =
  | { ok: true }
  | { stopped: true }
  | { error: string; reported?: true };

/**
 * OP-P0-11. A person accepted a held release (`update-held`): apply it, its
 * packages resolved during the update, and report it like any other update.
 * Sent once per acceptance; the release must still be the one held (the same
 * bytes, by digest) and the install still the one it was held over, which the
 * daemon checks again.
 */
export async function acceptUnpinnedExtensionUpdate(
  heldId: string,
  host = selectedHost?.()
): Promise<AcceptUnpinnedResult> {
  const held = heldUpdates.get(heldId);
  if (!held) {
    return {
      error:
        'This update is no longer waiting. Choose Check for Extension and Skill Updates to look for it again.',
    };
  }
  if (!host) {
    return { error: 'The extension service is not available in this window.' };
  }
  if (host.id !== held.hostId) {
    return {
      error:
        'The window that found this update is not the one in front. Open it and choose Check for Extension and Skill Updates.',
    };
  }
  // Quitting: nothing is applied and the update stays held.
  if (quitting) return { stopped: true };
  if (accepting.has(heldId)) return { error: 'This update is already in progress.' };
  // Keep the hold until commit so a failed install needs a fresh explicit
  // approval. A second click must not queue another attempt while we wait.
  accepting.add(heldId);
  const underway = checks.get(host.id)?.work;
  const run = startRun();
  let answer: AcceptUnpinnedResult = { stopped: true };
  const accepted = (async () => {
    await underway?.catch(() => undefined);
    run.signal.throwIfAborted();
    if (!heldUpdates.has(heldId)) {
      answer = { error: 'This update is no longer waiting. Check for updates again.' };
      return;
    }
    const { info } = held;
    const applied = await applyUpdate(info, host.notify, host, run.signal, true);
    if (!applied || 'error' in applied) {
      answer = {
        error: applied?.error ?? 'The update is still waiting for approval.',
        reported: true,
      };
      return;
    }
    answer = { ok: true };
    host.notify({
      type: 'all-done',
      updatedCount: 1,
      ...(applied.dependenciesUnpinned ? { unpinned: [info.displayName || info.name] } : {}),
    });
  })()
    .catch((err) => {
      if (!run.signal.aborted) throw err;
    })
    .finally(() => {
      run.finish();
      accepting.delete(heldId);
      if (checks.get(host.id)?.work === accepted) checks.delete(host.id);
    });
  checks.set(host.id, { work: accepted });
  await accepted;
  return answer;
}

/**
 * Called from main.ts after the app window is ready. The delay is supplied by the
 * caller so every startup task's timing lives in one place — see
 * `utils/startupSchedule.ts`.
 */
export function scheduleExtensionUpdateCheck(delayMs = 15_000): void {
  if (quitting) return;
  const timer = setTimeout(() => {
    scheduledChecks.delete(timer);
    runExtensionUpdateCheck().catch((err) =>
      log.error('[ExtensionUpdater] Unhandled error:', errorTrace(err))
    );
  }, delayMs);
  scheduledChecks.add(timer);
}
