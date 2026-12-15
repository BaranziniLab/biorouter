import { applicationUserDataDirectory } from './applicationDataProfile';
// Second, right after the user data folder is chosen and before any module registers an IPC
// handler: record which channels run, so a main-thread stall can say what was running
// (utils/ipcActivity.ts). utils/workflowHash.ts registers its handlers at import time.
import './utils/ipcActivityInstall';
import { developmentProfileRoot } from './developmentProfile';
import {
  createCrewDaemonTerminal,
  sharedOpening,
  type CrewAuthenticationOpen,
  type CrewDaemonTerminalTarget,
} from './crewDaemonTerminal';
import { crewBrokerDirectory, saveCrewBroker } from './crewBrokerExport';
import { closeNativeSecretPrompt, promptNativeSecret } from './nativeSecretPrompt';
import { writeConversationId, writeSelectedText } from './utils/conversationClipboard';
import type {
  MenuItemConstructorOptions,
  OpenDialogOptions,
  OpenDialogReturnValue,
  Rectangle,
} from 'electron';
import {
  app,
  App,
  BrowserWindow,
  clipboard,
  dialog,
  globalShortcut,
  ipcMain,
  Menu,
  MenuItem,
  nativeImage,
  nativeTheme,
  Notification,
  powerMonitor,
  powerSaveBlocker,
  screen,
  session,
  shell,
  systemPreferences,
  Tray,
  webContents as electronWebContents,
} from 'electron';
import { pathToFileURL, format as formatUrl, URLSearchParams } from 'node:url';
import { Buffer } from 'node:buffer';
import { isIP } from 'node:net';
import dns from 'node:dns/promises';
import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import { createRequire } from 'node:module';
import started from 'electron-squirrel-startup';
import path from 'node:path';
import os from 'node:os';
import { spawn, type ChildProcess } from 'child_process';
import AdmZip from 'adm-zip';
import {
  readCheckedZip,
  readBoundedFile,
  MAX_BUNDLE_BYTES,
  type CheckedZip,
} from './utils/safeZip';
import { ReviewedBrxt } from './utils/reviewedBrxt';
import { installedExtensionName, sameExtension } from './utils/extensionRenames';
import 'dotenv/config';
import {
  checkServerStatus,
  startBiorouterd,
  externalBackendUrlFromEnv,
  getBiorouterCliBinaryPath,
  getBiorouterdBinaryPath,
  type BiorouterdResult,
  type SharedDaemonLink,
} from './biorouterd';
import { loadNodePtyFrom, type NodePtyModule } from './nodePtyLoader';
import {
  TerminalSessionRegistry,
  maxTerminalSessionsPerOwner,
  terminalSessionLimitMessage,
  type RegisteredTerminalSession,
} from './terminalSessionRegistry';
import {
  createDaemonReattachController,
  getSharedBackend,
  isSharedDaemonEnabled,
  resetSharedBackend,
} from './biorouterdSingleton';
import {
  StripBandRegistry,
  detachRefusal,
  electronScreenGeometry,
  grabOffsetFromWire,
  normalizeToDip,
  resolveDropTargetForRawPoint,
  screenPointFromWire,
  screenPointToWire,
  TabDragBroker,
  tornOffWindowBoundsForRawPoint,
  type Rect as DragRect,
  type ScreenGeometry,
} from './windowDrag';
import {
  doubleClickWindowAction,
  WindowMoveDragController,
  type MovableWindow,
} from './titlebarWindowGesture';
import {
  DragGhostWindowController,
  GHOST_OPAQUE_INSET,
  GHOST_PROBE_SCRIPT,
  GHOST_TRANSPARENT_INSET,
  ghostWindowDataUrl,
  ghostWindowHtml,
  type GhostSpec,
  type GhostWindowHandle,
} from './dragGhostWindow';
import { CopilotPermissionSettings } from './utils/copilotPermissionSettings';
import { setDictationBusy } from './utils/dictationBusy';
import { ROSETTA_BEFORE_MACOS15_KEY, rosettaBeforeMacOS15 } from './components/dictation/rosetta';
import {
  DICTIONARY_ADD_TERM_CHANNEL,
  DICTIONARY_OFFERED_CHANNEL,
  isDictionaryOffered,
  setDictionaryOffered,
  spellingMenuEntries,
} from './components/dictionary/contextMenu';
import { showDictationModelsFolder } from './utils/dictationModelsFolder';
import {
  FAKE_MIC_WAV_ENV,
  fakeMicrophoneSwitches,
  micSettingsUrl,
  normalizeMicAccessStatus,
} from './utils/micPermissionSettings';
import { expandTilde, reinterpretTildeAsAbsolute } from './utils/pathUtils';
import { friendlyArtifactFileError } from './utils/artifactFileErrors';
import {
  assertSafeRasterImageDimensions,
  readFileHandleBounded,
  validateOfficeDocumentShape,
  validatedOfficeZip,
} from './utils/artifactPreviewLimits';
import { artifactSourceRevision } from './utils/artifactSourceRevision';
import { sanitizeUntrustedLabel } from './utils/untrustedText';
import {
  CrewSheetGate,
  DEV_AUTO_CONFIRM_SHARE_ENV,
  holdCrewSheet,
  parseCrewPickerRequest,
  parseCrewShareRequest,
  resolveDevAutoConfirmShare,
  selectCrewTransferFile,
  shareDroppedFile,
} from './utils/crewSharePath';
import { CREW_SHARE_DROPPED_FILE_CHANNEL } from './utils/crewSharePathBridge';
import { EXPORT_PICKER_OPTIONS, exportAppToFolder, replacePrompt } from './utils/appExport';
import {
  AttentionBadges,
  AttentionThrottle,
  attentionNotificationAllowed,
  parseAttentionRequest,
} from './components/crew/attention/attentionMain';
import { prepareArtifactHtml } from './utils/offlineArtifact';
import { REMOTE_IMAGE_CHANNEL } from './utils/remoteImage';
import { fetchRemoteImage } from './utils/remoteImageFetch';
import {
  canonicalizeForContainmentAsync,
  createPreviewAllowlist,
  isFilePathAllowedForPreview,
  previewFileRoots,
} from './utils/pathContainment';
import { mapWithConcurrency } from './utils/mapWithConcurrency';
import { writeFileWithinRoots } from './utils/writeFileWithinRoots';
import { NativeSaveFileGrants } from './utils/nativeSaveFileGrants';
import { attachedDaemonKey } from './utils/attachedDaemonKey';
import { findBrxtArgument, isBrxtFile } from './utils/launchArguments';
import log, { logStartupFailure } from './utils/logger';
import { reportFatalStartupError } from './utils/fatalStartupError';
import { ensureWinShims } from './utils/winShims';
import { addRecentDir, loadRecentDirs } from './utils/recentDirs';
import {
  EnvToggles,
  loadSettings,
  saveSettings,
  updateEnvironmentVariables,
} from './utils/settings';
import { followWindowButtons, windowButtonPosition } from './utils/windowButtons';
import { isWindowCanvasMode, windowCanvas } from './utils/windowCanvas';
import * as crypto from 'crypto';
// import electron from "electron";
import * as yaml from 'yaml';
import windowStateKeeper from 'electron-window-state';
import {
  getUpdateAvailable,
  openUpdateSettings,
  popUpTrayMenu,
  registerUpdateIpcHandlers,
  setChatWindowPredicate,
  setTrayRef,
  setupAutoUpdater,
  updateTrayMenu,
  setDictationAnywhereTrayActions,
} from './utils/autoUpdater';
import { UPDATES_ENABLED } from './updates';
import { startMainThreadWatchdog } from './utils/mainThreadWatchdog';
import { menuBarWindows, revealFromMenuBar } from './utils/menuBarReveal';
import {
  STARTUP_UPDATER_SETUP_DELAY_MS,
  STARTUP_DEPENDENCY_CHECK_DELAY_MS,
  STARTUP_EXTENSION_CHECK_DELAY_MS,
} from './utils/startupSchedule';
import './utils/workflowHash';
import { parseWorkflowDeeplink, type WorkflowDeeplinkData } from './utils/workflowDeeplink';
import {
  registerDependencyIpcHandlers,
  setupDependencyChecker,
  triggerDependencyCheck,
  invalidateDependencyCache,
  runProbe,
  SPAWN_ENV,
} from './utils/dependencyChecker';
import {
  acceptUnpinnedExtensionUpdate,
  applyExtensionUpdates,
  checkExtensionUpdates,
  extensionUpdateInventory,
  runExtensionUpdateCheck,
  setExtensionUpdateHost,
  type PackageUpdateHost,
  scheduleExtensionUpdateCheck,
  setExtensionUpdateRegistry,
  stopExtensionUpdatesAtQuit,
} from './utils/extensionUpdater';
import {
  isAllowedArtifactFrameNavigation,
  isAllowedRendererPermission,
  isAppOrigin,
  shouldOpenExternalNavigation,
} from './utils/permissionPolicy';
import { readLaptopDictationPolicy } from './utils/managedDictationPolicy';
import { effectiveBackendUrl, remoteHttpBackendUrl } from './utils/remoteDictationHttp';
import { dictationMessage } from './components/dictation/copy';
import { parseThemeAppearance, resolveAppearance } from './utils/themeAppearance';
import { SettingChangeLedger } from './settings/mainSettingChanges';
import type { ThemeAppearance, ThemeAppearanceView } from './utils/themeAppearance';
import {
  ARTIFACT_WRAPPER_CSP,
  injectArtifactHostTheme,
  wrapArtifactForBrowser,
} from './utils/artifactSecurity';
import { readGitArtifactTree } from './utils/artifactGit';
import {
  captureValidatedRegion,
  copyImageFileToClipboard,
  copyRegionToClipboard,
} from './utils/regionCapture';
import { PanelReadGrants, agentPanelRequestFields } from './utils/panelReadGrants';
import { admitPanelWatch, createPanelWatcher, type PanelWatchTarget } from './utils/panelWatcher';
import { listPanelFolder, resolveTypedPanelPath } from './utils/panelFolder';
import {
  captureEmbeddedBrowser,
  claimEmbeddedBrowser,
  clearEmbeddedBrowserData,
  controlEmbeddedBrowser,
  createEmbeddedBrowser,
  destroyEmbeddedBrowser,
  destroyEmbeddedBrowsersForWindow,
  dismissEmbeddedBrowserNotice,
  embeddedBrowserBookmarks,
  embeddedBrowserImportTargets,
  embeddedBrowserSearchEngine,
  embeddedBrowserSuggestions,
  findInEmbeddedBrowser,
  forgetChatSiteAnswers,
  navigateEmbeddedBrowser,
  openExternalBrowserNavigation,
  readEmbeddedBrowserText,
  registerEmbeddedBrowserOwnerTeardown,
  releaseEmbeddedBrowser,
  setEmbeddedBrowserBookmark,
  setEmbeddedBrowserBounds,
  setEmbeddedBrowserVisible,
  showEmbeddedBrowserDownload,
  stopFindInEmbeddedBrowser,
  zoomEmbeddedBrowser,
  type EmbeddedBrowserBounds,
} from './utils/embeddedBrowser';
import { registerPanelPages } from './utils/panelPages';
import { configureBrowserTestHosts, reserveLocalPort } from './browser/localNetwork';
import { cancelAgentBrowserOperation, runAgentBrowserOperation } from './browser/agent/driver';
import {
  BROWSER_AGENT_OPS,
  type BrowserAgentOp,
  type BrowserAgentRequest,
} from './browser/agent/types';
import { configureBrowserTestDownloads } from './browser/downloads';
import { browserTestHooksEnabled } from './browser/testHooks';
import { chromeImportSource } from './browser/chromeImport/appSource';
import {
  createChromeImportService,
  validImportRequest,
  type ChromeImportService,
} from './browser/chromeImport/service';
import type { ImportConfirmationText } from './browser/chromeImport/confirm';
import { heicToPng } from './utils/heicConvert';
import {
  captureEmbeddedDictationTarget,
  focusedEmbeddedViewId,
  managedAppHasFocusedField,
  type EmbeddedDictationTarget,
} from './utils/embeddedBrowser';
import {
  DEFAULT_ANYWHERE_SETTINGS,
  HELD_FOR_RETRY_MS,
  INITIAL_ANYWHERE_STATE,
  REVIEW_TEXT_MS,
  anywhereClipboardTarget,
  copyAndVerify,
  copyShownReview,
  anywhereSurface,
  capturesInsertTarget,
  captureWindowStaysWarm,
  defaultInsertSettings,
  deliverAnywhereTranscript,
  deliverPreviewTranscript,
  dictationTestSeams,
  heldLastDictation,
  historyBroadcastDelay,
  holdsLastDictation,
  lastDictationBeforeExpiry,
  queuesAnywhereStart,
  reviewHandOff,
  wordCount,
  REVIEW_COPY_FAILED,
  insertLogLine,
  insertTargetFrom,
  keepsFailedRecording,
  parseInsertSettings,
  textInsertWanted,
  nextAnywhereState,
  parseAnywhereSettings,
  reviewTextBeforeExpiry,
  sameAnywhereStart,
  switchKeepsStart,
  switchGovernsSource,
  canStartAnywhere,
  anywhereAtRest,
  currentAnywhereSettingsRequest,
  usableAnywhereTrigger,
  deliverSettingsWhenReady,
  afterAnywhereSettingsWriteFailure,
  type AnywhereDelivery,
  type AnywhereSource,
  type AnywhereSurface,
  type InsertLogEntry,
  type InsertSettings,
  type InsertTarget,
  type LastDictation,
} from './utils/dictationAnywhere';
import type { Transcript } from './components/dictation/dictationApi';
import { FnKeyService, fnKeyHelperPath, type FnKeys, type FnKeyStatus } from './utils/fnKeyHelper';
import {
  TextInsertService,
  namesTextInsertTestPasteboard,
  textInsertHelperArgs,
  textInsertHelperPath,
} from './utils/textInsertHelper';
import {
  defaultFnKeySettings,
  fnActive,
  fnDictationRunning,
  formatFnTrace,
  parseFnKeySettings,
  planFnIntent,
  type FnAction,
  type FnKeySettings,
  type FnKeyView,
  type FnLatch,
  type FnWorld,
} from './utils/dictationFnKey';
import type { FnIntent, FnNote } from './utils/fnGesture';
import {
  DictationIndicator,
  INDICATOR_SIZE,
  indicatorModeFor,
  indicatorPalette,
  parseIndicatorReport,
  type DictationActivityReport,
} from './utils/dictationIndicator';
import {
  bindManagedAppPreviewBackend,
  fetchDaemonAppOrigin,
} from './utils/managedAppPreviewBackend';
import {
  findDefaultBrowser,
  launchFile,
  openAppInSystemBrowser,
  openPageInBrowser,
  runFile,
  type DefaultBrowserOpener,
} from './utils/appBrowserLaunch';
import {
  localAppLinkId,
  localAppPageId,
  managedAppPreviewScope,
  type ManagedAppPreviewBackend,
} from './utils/managedAppPreviewPolicy';
import { IMAGE_BLOB_URL_THRESHOLD_BYTES, IMAGE_MIME_TYPES } from './utils/imageFormats';
import {
  agentCaptureDir,
  biorouterConfigDir,
  unsandboxedConfigDirCandidates,
} from './utils/biorouterPaths';
import { describeLegacyFolderNotice, legacyFolderNotice } from './utils/appFolder';
import { fetchRegistryWithLastGood } from './utils/registryCache';
import { readBoundedResponse } from './utils/boundedDownload';
import { stagedAssetPath } from './utils/registryDownload';
import { readArtifactDirectoryTree } from './utils/artifactDirectory';
import { isSignInAccount, signInLaunch } from './utils/accountSignIn';
import { editMenuItems } from './utils/nativeContextMenu';
import {
  diagnosticsArchiveBytes,
  diagnosticsArchiveFilename,
  type DiagnosticsArchivePayload,
} from './utils/diagnosticsExport';
import { Client, createClient, createConfig, formDataBodySerializer } from './api/client';
import * as devtoolsInstaller from 'electron-devtools-installer';
import { installReactDevTools } from './utils/reactDevTools';
import {
  adoptBiorouterVersion,
  biorouterVersion,
  registerAppVersionIpc,
} from './utils/biorouterVersion';

// Before anything reads the version: a launch handed `.vite/build/main.js` directly reports
// Electron's own version, and electron-updater reads it when first used.
adoptBiorouterVersion(app);

// Updater functions (moved here to keep updates.ts minimal for release replacement)
function shouldSetupUpdater(): boolean {
  // Setup updater if either the flag is enabled OR dev updates are enabled
  return UPDATES_ENABLED || process.env.ENABLE_DEV_UPDATES === 'true';
}

// Define temp directory for pasted images
const biorouterTempDir = path.join(app.getPath('temp'), 'biorouter-pasted-images');

function resolveImagePath(filename: string): string | undefined {
  return [
    path.join(process.resourcesPath, 'images', filename),
    path.join(process.cwd(), 'src', 'images', filename),
    path.join(__dirname, '..', 'images', filename),
    path.join(__dirname, 'images', filename),
    path.join(process.cwd(), 'images', filename),
  ].find((candidate) => fsSync.existsSync(candidate));
}

function expandBiorouterPath(filePath: string): string {
  // `reinterpretTildeAsAbsolute` recovers `~/ws/…` when the chat's working
  // directory is outside the home tree; it is a no-op whenever the home reading
  // exists, so it can never redirect a path that already works.
  const expandedPath = reinterpretTildeAsAbsolute(filePath, expandTilde(filePath), (candidate) =>
    fsSync.existsSync(candidate)
  );
  const pathRoot = process.env.BIOROUTER_PATH_ROOT;
  if (!pathRoot || !pathRoot.trim()) return expandedPath;

  // Both spellings of "the real config directory" are redirected — see
  // `unsandboxedConfigDirCandidates`. Under a default XDG setup they are one
  // and the same, so this loop runs once and behaves exactly as the single
  // hardcoded join it replaced.
  for (const configDir of unsandboxedConfigDirCandidates()) {
    if (expandedPath === configDir || expandedPath.startsWith(configDir + path.sep)) {
      return path.join(pathRoot, 'config', path.relative(configDir, expandedPath));
    }
  }
  return expandedPath;
}

/**
 * @param sessionWorkingDir the working directory of the window making the
 *   request, when known. **Must come from the main process's own record of the
 *   window** (see `windowWorkingDirs`), never from an IPC argument — a renderer
 *   that could name its own root would void the boundary entirely, which is why
 *   the "paths the task touched" registry mentioned below was rejected.
 */
export function allowedFileRoots(sessionWorkingDir?: string): string[] {
  // Thin wrapper: the SET lives in utils/pathContainment.ts so it is testable
  // (nothing can import main.ts under vitest). The comment about why a
  // renderer-declared "paths the task touched" registry was rejected still
  // applies — `sessionWorkingDir` must come from `windowWorkingDirs`, which
  // main populates itself when it builds the window.
  return previewFileRoots({
    sessionWorkingDir,
    home: os.homedir(),
    userData: app.getPath('userData'),
    appTemp: app.getPath('temp'),
    systemTemp: os.tmpdir(),
    platform: process.platform,
    pathRootOverride: process.env.BIOROUTER_PATH_ROOT,
  });
}

/** The biorouter config.yaml path in the main process. Resolved by
 *  `utils/biorouterPaths.ts`, which is the ONE derivation in this process —
 *  it honours the BIOROUTER_PATH_ROOT redirect and, unlike the hardcoded join
 *  that used to sit here, `XDG_CONFIG_HOME` and the Windows layout too. */
function biorouterConfigYamlPath(): string {
  return path.join(biorouterConfigDir(), 'config.yaml');
}

// The preview allowlist must know the permission mode, but MUST read it from the
// config file in the MAIN process — never trust a renderer IPC message to
// declare it, or a compromised renderer could unlock the whole filesystem.
// Cached briefly so a burst of preview reads does not re-parse the file; a
// settings change is picked up within the TTL. Fail-closed: an unreadable
// config yields '' (not 'auto'), keeping the narrow home/temp allowlist.
let cachedBiorouterMode: { value: string; at: number } | null = null;
const BIOROUTER_MODE_CACHE_MS = 1500;

function readBiorouterMode(): string {
  const now = Date.now();
  if (cachedBiorouterMode && now - cachedBiorouterMode.at <= BIOROUTER_MODE_CACHE_MS) {
    return cachedBiorouterMode.value;
  }
  let value = '';
  try {
    const raw = fsSync.readFileSync(biorouterConfigYamlPath(), 'utf8');
    const parsed = yaml.parse(raw) as Record<string, unknown> | null;
    const mode = parsed?.BIOROUTER_MODE;
    if (typeof mode === 'string') value = mode.trim().toLowerCase();
  } catch {
    value = '';
  }
  cachedBiorouterMode = { value, at: now };
  return value;
}

export function isFullyAutomaticMode(): boolean {
  return readBiorouterMode() === 'auto';
}

export function isAllowedFilePath(resolvedPath: string, sessionWorkingDir?: string): boolean {
  // Symlink-aware containment + Directive 2 mode-aware scope: Fully-Automatic
  // mode admits any non-sensitive path (parity with the backend, which lets the
  // agent write anywhere); sensitive paths stay denied regardless of mode. See
  // utils/pathContainment.ts.
  //
  // A sensitive path stays denied even when it IS the working directory: the
  // widening adds a root to the allowlist, it does not bypass
  // `isSensitivePreviewPath`. Pointing a chat at ~/.ssh does not make it
  // readable.
  //
  // On Windows a UNC path (`\\host\share\…`) outside these roots is refused
  // first, in every mode, before any `realpath` or `lstat` could connect to the
  // host it names (`reachesUnchosenNetworkHost`; OP-P0-09 review).
  return isFilePathAllowedForPreview(resolvedPath, allowedFileRoots(sessionWorkingDir), {
    fullyAutomatic: isFullyAutomaticMode(),
  });
}

/**
 * {@link isAllowedFilePath} for a batch of paths from one window: the same
 * roots, the same mode and the same rules, answered without blocking the main
 * thread (`createPreviewAllowlist`). `check-file-paths` asks about up to 512
 * paths at once, on every transcript mount and again every 2 s for each path
 * still missing; answered one `isAllowedFilePath` at a time, that was about 11
 * `fs.realpathSync` walks a path before the handler's first await.
 */
function previewAllowlistForBatch(
  sessionWorkingDir?: string
): (resolvedPath: string) => Promise<boolean> {
  return createPreviewAllowlist(allowedFileRoots(sessionWorkingDir), {
    fullyAutomatic: isFullyAutomaticMode(),
  });
}

/**
 * Per-window working directory, as the MAIN process recorded it when it built
 * the window. This is the trusted source for `isAllowedFilePath`'s widening —
 * `windowWorkingDir` is computed in `createChat` from the launch argument, not
 * received over IPC.
 */
const windowWorkingDirs = new Map<number, string>();

/** Windows whose daemon this app started itself (`biorouterdResult.managed`), not an external one. */
const localBackendWindows = new Set<number>();

/** The working directory of the window that sent `event`, if it has one. */
export function workingDirForSender(event: { sender: Electron.WebContents }): string | undefined {
  const win = BrowserWindow.fromWebContents(event.sender);
  return win ? windowWorkingDirs.get(win.id) : undefined;
}

/**
 * Files and folders the person picked in the side panel's dialog or dropped on it, per window
 * (context.md 6.1). Kept across a reload of the page, gone when the window closes, never saved.
 * ⚠ Never a root of `allowedFileRoots`: `write-file` shares that list, and a grant never writes.
 */
const panelReadGrants = new PanelReadGrants();

/** The side panel's watched files and folders (context.md 5), one set per window. */
const panelWatcher = createPanelWatcher((windowId, paths) => {
  const window = BrowserWindow.fromId(windowId);
  if (!window || window.isDestroyed() || window.webContents.isDestroyed()) return;
  window.webContents.send('panel-files:changed', { paths });
});
/** The newest `panel-files:watch` of each window, so a slow admission never replaces a newer set. */
const panelWatchGenerations = new Map<number, number>();

/**
 * The side panel's one read rule (context.md 6.1): the preview allowlist, or a path the person
 * picked or dropped in THIS window's panel. Used by every panel read: `read-artifact-file`,
 * `check-file-paths`, `open-directory-in-explorer`, `copy-image-file` and `panel-files:*`.
 * `read-file` is not the panel's and keeps the allowlist alone.
 *
 * `allowlisted` is the allowlist's answer, asked at each call site, so every handler still states
 * the containment it takes (`main.openPath.test.ts` reads that text). A grant counts only for the
 * window's own page (`appFrameOwner`), never for a page or a popup.
 */
async function isPanelReadable(
  event: Electron.IpcMainInvokeEvent,
  resolvedPath: string,
  allowlisted: boolean
): Promise<boolean> {
  if (allowlisted) return true;
  const owner = appFrameOwner(event);
  if (!owner) return false;
  return panelReadGrants.covers(owner.id, resolvedPath);
}

/** {@link isPanelReadable} for a batch: the allowlist answered off the main thread. */
function panelReadableForBatch(
  event: Electron.IpcMainInvokeEvent
): (resolvedPath: string) => Promise<boolean> {
  const allowlisted = previewAllowlistForBatch(workingDirForSender(event));
  return async (resolvedPath) =>
    isPanelReadable(event, resolvedPath, await allowlisted(resolvedPath));
}

/**
 * True only for a directory that is genuinely a *folder* — something a file
 * manager opens and nothing else.
 *
 * `stats.isDirectory()` on its own is not that test. A macOS package
 * (`.app`, `.pkg`, `.workflow`, `.rtfd`, …) stats as a directory, and `open`ing
 * one LAUNCHES or installs it, so a bare `isDirectory()` waves every bundle
 * straight through to execution. Rather than carry a list of package
 * extensions — a denylist, which fails open on the one nobody thought of —
 * anything carrying an extension is treated as not-a-plain-folder and takes the
 * confirmation below. The folders this handler actually opens (a working
 * directory, a skill directory, a knowledge base) have no extension, so the
 * common path is unchanged.
 */
async function isPlainDirectory(resolvedPath: string): Promise<boolean> {
  try {
    const stats = await fs.stat(resolvedPath);
    return stats.isDirectory() && path.extname(resolvedPath) === '';
  } catch {
    return false;
  }
}

/**
 * Native confirmation before a path is handed to the OS's default handler.
 *
 * The asymmetry this removes: `open-external` will not let a URL reach the
 * system browser without `validateExternalBrowserTarget` AND a dialog naming
 * the destination, while a FILE reached the system browser — or a shell, or an
 * installer — with no check at all. Once handed over, a generated `.html` runs
 * as `file://` with no CSP and no sandbox, which is precisely what the artifact
 * panel's own iframe exists to prevent. The path is chosen by the agent, so the
 * user is the one who decides.
 *
 * Same shape as `confirmPublicExternalNavigation`: name the exact target,
 * default to Cancel.
 */
async function confirmSystemHandlerOpen(
  event: { sender: Electron.WebContents },
  resolvedPath: string
): Promise<boolean> {
  const options: Electron.MessageBoxOptions = {
    type: 'question',
    buttons: ['Cancel', 'Open'],
    defaultId: 0,
    cancelId: 0,
    noLink: true,
    message: 'Open this with the app your system uses for it?',
    detail:
      `${resolvedPath}\n\n` +
      'Biorouter hands this to your operating system, which decides what runs. ' +
      'A web page opened this way runs outside the app sandbox.',
  };
  const window = BrowserWindow.fromWebContents(event.sender);
  const result =
    window && !window.isDestroyed()
      ? await dialog.showMessageBox(window, options)
      : await dialog.showMessageBox(options);
  return result.response === 1;
}

/**
 * Reject addresses that only exist inside the user's machine or LAN: the
 * biorouterd loopback API, cloud metadata at 169.254.169.254, printers, routers.
 */
export function isPrivateAddress(address: string): boolean {
  const family = isIP(address);
  if (family === 4) {
    const [a, b] = address.split('.').map(Number);
    if (a === 0 || a === 127 || a === 10) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    if (a === 169 && b === 254) return true; // link-local, incl. cloud metadata
    if (a === 100 && b >= 64 && b <= 127) return true; // CGNAT
    if (a >= 224) return true; // multicast / reserved / broadcast
    return false;
  }
  if (family === 6) {
    const addr = address.toLowerCase();
    if (addr === '::' || addr === '::1') return true;
    if (addr.startsWith('fe8') || addr.startsWith('fe9')) return true;
    if (addr.startsWith('fea') || addr.startsWith('feb')) return true; // fe80::/10
    if (addr.startsWith('fc') || addr.startsWith('fd')) return true; // fc00::/7 ULA
    const mapped = addr.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
    if (mapped) return isPrivateAddress(mapped[1]);
    return false;
  }
  return false;
}

/** Throws unless `candidate` is an http(s) URL whose host resolves off-machine. */
async function assertPublicHttpUrl(candidate: string): Promise<URL> {
  const parsed = new URL(candidate);
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('Invalid URL protocol. Only HTTP and HTTPS are allowed.');
  }
  const host = parsed.hostname.replace(/^\[|\]$/g, '');
  if (isIP(host)) {
    if (isPrivateAddress(host)) throw new Error(`Blocked non-public address: ${host}`);
    return parsed;
  }
  const resolved = await dns.lookup(host, { all: true });
  if (resolved.some((entry) => isPrivateAddress(entry.address))) {
    throw new Error(`Blocked non-public address for host: ${host}`);
  }
  return parsed;
}

/** Largest artifact the previewer will read into memory. */
const ARTIFACT_PREVIEW_MAX_BYTES = 16 * 1024 * 1024;
const OFFICE_TEXT_MAX_CHARS = 100_000;

function decodeOfficeXmlText(value: string): string {
  return value
    .replace(/<w:tab\s*\/?\s*>/g, '\t')
    .replace(/<w:br\s*\/?\s*>/g, '\n')
    .replace(/<\/w:p>|<\/a:p>|<\/row>/g, '\n')
    .replace(/<[^>]+>/g, '')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, '&')
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

function extractOfficeText(
  zip: AdmZip,
  format: 'docx' | 'xlsx' | 'pptx'
): { text: string; truncated: boolean } {
  let text = '';
  if (format === 'docx') {
    const names = zip
      .getEntries()
      .map((entry) => entry.entryName)
      .filter((name) =>
        /^word\/(document|header\d+|footer\d+|footnotes|endnotes)\.xml$/.test(name)
      );
    text = names
      .map((name) => decodeOfficeXmlText(zip.getEntry(name)?.getData().toString('utf8') ?? ''))
      .filter(Boolean)
      .join('\n\n');
  } else if (format === 'pptx') {
    const slides = zip
      .getEntries()
      .map((entry) => entry.entryName)
      .filter((name) => /^ppt\/slides\/slide\d+\.xml$/.test(name))
      .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
    text = slides
      .map(
        (name, index) =>
          `[Slide ${index + 1}]\n${decodeOfficeXmlText(zip.getEntry(name)?.getData().toString('utf8') ?? '')}`
      )
      .join('\n\n');
  } else {
    const sharedXml = zip.getEntry('xl/sharedStrings.xml')?.getData().toString('utf8') ?? '';
    const shared = [...sharedXml.matchAll(/<si\b[^>]*>([\s\S]*?)<\/si>/g)].map((match) =>
      decodeOfficeXmlText(match[1])
    );
    const sheets = zip
      .getEntries()
      .map((entry) => entry.entryName)
      .filter((name) => /^xl\/worksheets\/sheet\d+\.xml$/.test(name))
      .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
    const rows: string[] = [];
    for (const [sheetIndex, name] of sheets.entries()) {
      rows.push(`[Sheet ${sheetIndex + 1}]`);
      const xml = zip.getEntry(name)?.getData().toString('utf8') ?? '';
      for (const cell of xml.matchAll(/<c\b([^>]*)>([\s\S]*?)<\/c>/g)) {
        if (rows.length >= 10_000) break;
        const reference = cell[1].match(/\br="([^"]+)"/)?.[1] ?? '?';
        const kind = cell[1].match(/\bt="([^"]+)"/)?.[1];
        const raw = cell[2].match(/<v>([\s\S]*?)<\/v>/)?.[1];
        const inline = cell[2].match(/<is>([\s\S]*?)<\/is>/)?.[1];
        const value =
          kind === 's' && raw ? shared[Number(raw)] : decodeOfficeXmlText(inline ?? raw ?? '');
        if (value) rows.push(`${reference}: ${value}`);
      }
    }
    text = rows.join('\n');
  }

  return {
    text: text.slice(0, OFFICE_TEXT_MAX_CHARS),
    truncated: text.length > OFFICE_TEXT_MAX_CHARS,
  };
}

/** Only http(s) may be handed to the OS opener. */
export function isExternallyOpenableUrl(candidate: string): boolean {
  if (candidate.length > 8 * 1024) return false;
  try {
    const url = new URL(candidate);
    return (
      (url.protocol === 'http:' || url.protocol === 'https:') &&
      url.username === '' &&
      url.password === ''
    );
  } catch {
    return false;
  }
}

function rendererEntryUrl(): URL {
  return MAIN_WINDOW_VITE_DEV_SERVER_URL
    ? new URL(MAIN_WINDOW_VITE_DEV_SERVER_URL)
    : pathToFileURL(path.join(__dirname, `../renderer/${MAIN_WINDOW_VITE_NAME}/index.html`));
}

/**
 * The partition every Biorouter window renders in — the main window and the
 * launcher both name it in `webPreferences`.
 *
 * ⚠ **A `persist:` partition is a different `Session` object, and a hook on
 * `session.defaultSession` does not reach it.** That is not a subtlety, it is
 * the whole reason this constant exists. Until September 2026 the app's
 * permission handlers, its CSP response header, its proxy configuration and its
 * `Origin` rewrite were all installed on `defaultSession` while both windows
 * rendered here, so **none of them governed the app's own renderer**. The only
 * window left on `defaultSession` is the drag ghost (`createGhostWindow`), which
 * loads a `data:` URL with no preload and no node — a session whose sole content
 * is a transparent drag chip was carrying four security hooks.
 *
 * `utils/embeddedBrowser.ts` had already measured and written down the same
 * fact for its own partition; the app's own windows were the ones that had not.
 *
 * The value is a literal in two `webPreferences` objects and in
 * `appSessions()`, and `src/rendererSessionHooks.test.ts` asserts those three
 * can never drift apart.
 */
const RENDERER_PARTITION = 'persist:biorouter';

/**
 * Every session the app's own hooks belong on.
 *
 * ⚠ **Deliberately NOT `app.on('session-created')`.** That fires for every
 * session this process creates, which includes the live browser's
 * `persist:biorouter-embedded-browser` and each ephemeral
 * `biorouter-managed-app-<uuid>` — both of which install their own, different
 * rules on purpose. Handing them `default-src 'self'` would break every page the
 * embedded browser exists to show. The app's policy belongs on the app's own
 * sessions, named.
 *
 * `session.fromPartition` creates the session if it does not exist yet, so
 * calling this before the first window is what guarantees the hooks are in place
 * before that window's first request.
 */
function appSessions(): Electron.Session[] {
  return [session.defaultSession, session.fromPartition(RENDERER_PARTITION)];
}

// Image entries are spread in from `utils/imageFormats` rather than written out
// here. This map is the one that decides `kind: 'image'` (via the
// `startsWith('image/')` test in the artifact read handler), so a format missing
// from it is a format the panel silently treats as an opaque binary — which is
// exactly how `bmp`, `ico` and `avif` came to be unsupported despite Chromium
// having decoded all three for years.
const ARTIFACT_MIME_TYPES: Record<string, string> = {
  ...Object.fromEntries(
    Object.entries(IMAGE_MIME_TYPES).map(([extension, mime]) => [`.${extension}`, mime])
  ),
  '.css': 'text/css',
  '.csv': 'text/csv',
  '.htm': 'text/html',
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.json': 'application/json',
  '.ipynb': 'application/x-ipynb+json',
  '.md': 'text/markdown',
  '.pdf': 'application/pdf',
  '.docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  '.pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
  '.xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  '.py': 'text/x-python',
  '.r': 'text/x-r',
  '.rs': 'text/rust',
  '.sh': 'text/x-shellscript',
  '.sql': 'application/sql',
  '.toml': 'text/toml',
  '.ts': 'text/typescript',
  '.tsx': 'text/typescript',
  '.txt': 'text/plain',
  '.xml': 'application/xml',
  '.yaml': 'application/yaml',
  '.yml': 'application/yaml',
};

function mimeTypeForArtifactPath(filePath: string): string {
  const ext = path.extname(filePath).toLowerCase();
  return ARTIFACT_MIME_TYPES[ext] || 'application/octet-stream';
}

function documentFormatForArtifactPath(filePath: string) {
  const formats = {
    '.pdf': 'pdf',
    '.docx': 'docx',
    '.xlsx': 'xlsx',
    '.pptx': 'pptx',
  } as const;
  return formats[path.extname(filePath).toLowerCase() as keyof typeof formats] ?? null;
}

function isTextArtifact(mimeType: string, buffer: Buffer): boolean {
  if (
    mimeType.startsWith('text/') ||
    mimeType.includes('json') ||
    mimeType.includes('xml') ||
    mimeType.includes('yaml') ||
    mimeType.includes('sql')
  ) {
    return true;
  }
  return !buffer.subarray(0, Math.min(buffer.length, 512)).includes(0);
}

// Function to ensure the temporary directory exists
async function ensureTempDirExists(): Promise<string> {
  try {
    // Check if the path already exists
    try {
      const stats = await fs.stat(biorouterTempDir);

      // If it exists but is not a directory, remove it and recreate
      if (!stats.isDirectory()) {
        await fs.unlink(biorouterTempDir);
        await fs.mkdir(biorouterTempDir, { recursive: true, mode: 0o700 });
      }

      // Startup cleanup: remove old files and any symlinks
      const files = await fs.readdir(biorouterTempDir);
      const now = Date.now();
      const MAX_AGE = 24 * 60 * 60 * 1000; // 24 hours in milliseconds

      for (const file of files) {
        const filePath = path.join(biorouterTempDir, file);
        try {
          const fileStats = await fs.lstat(filePath);

          // Always remove symlinks
          if (fileStats.isSymbolicLink()) {
            console.warn(
              `[Main] Found symlink in temp directory during startup: ${filePath}. Removing it.`
            );
            await fs.unlink(filePath);
            continue;
          }

          // Remove old files (older than 24 hours)
          if (fileStats.isFile()) {
            const fileAge = now - fileStats.mtime.getTime();
            if (fileAge > MAX_AGE) {
              console.log(
                `[Main] Removing old temp file during startup: ${filePath} (age: ${Math.round(fileAge / (60 * 60 * 1000))} hours)`
              );
              await fs.unlink(filePath);
            }
          }
        } catch (fileError) {
          // If we can't stat the file, try to remove it anyway
          console.warn(`[Main] Could not stat file ${filePath}, attempting to remove:`, fileError);
          try {
            await fs.unlink(filePath);
          } catch (unlinkError) {
            console.error(`[Main] Failed to remove problematic file ${filePath}:`, unlinkError);
          }
        }
      }
    } catch (error) {
      if (error && typeof error === 'object' && 'code' in error && error.code === 'ENOENT') {
        // Directory doesn't exist, create it
        await fs.mkdir(biorouterTempDir, { recursive: true, mode: 0o700 });
      } else {
        throw error;
      }
    }

    await fs.chmod(biorouterTempDir, 0o700);

    console.log('[Main] Temporary directory for pasted images ensured:', biorouterTempDir);
  } catch (error) {
    console.error('[Main] Failed to create temp directory:', biorouterTempDir, error);
    throw error; // Propagate error
  }
  return biorouterTempDir;
}

/**
 * The folder the daemon reads an agent's captures from (M1): `browser_screenshot` and a
 * `workspace_read_panel` capture. It is Biorouter's state folder, resolved as the daemon resolves
 * it, never Electron's temporary folder, which a profile (`--user-data-dir`, a development
 * profile) moves while the daemon's stays. Private to this user; the daemon deletes each file
 * once it has read it, and anything older than a day is swept here.
 */
async function ensureAgentCaptureDir(): Promise<string> {
  const dir = agentCaptureDir();
  await fs.mkdir(dir, { recursive: true, mode: 0o700 });
  const stats = await fs.lstat(dir);
  if (!stats.isDirectory() || stats.isSymbolicLink()) {
    throw new Error(`The capture folder is not a plain directory: ${dir}`);
  }
  await fs.chmod(dir, 0o700);
  const now = Date.now();
  for (const name of await fs.readdir(dir).catch(() => [] as string[])) {
    const file = path.join(dir, name);
    const entry = await fs.lstat(file).catch(() => null);
    if (entry && (entry.isSymbolicLink() || now - entry.mtime.getTime() > 24 * 60 * 60 * 1000)) {
      await fs.unlink(file).catch(() => {});
    }
  }
  return dir;
}

async function configureProxy() {
  const httpsProxy = process.env.HTTPS_PROXY || process.env.https_proxy;
  const httpProxy = process.env.HTTP_PROXY || process.env.http_proxy;
  const noProxy = process.env.NO_PROXY || process.env.no_proxy || '';

  const proxyUrl = httpsProxy || httpProxy;

  if (proxyUrl) {
    console.log('[Main] Configuring proxy');
    // Both app sessions, for the reason `appSessions()` documents: a proxy set
    // on `defaultSession` alone never reached the window the user is looking at.
    // Chromium keeps its implicit loopback bypass unless the bypass list names
    // `<-loopback>`, so the renderer's own daemon traffic stays direct.
    await Promise.all(
      appSessions().map((ses) =>
        ses.setProxy({
          proxyRules: proxyUrl,
          proxyBypassRules: noProxy,
        })
      )
    );
    console.log('[Main] Proxy configured successfully');
  }
}

if (started) app.quit();

// Global safety net: turn uncaught exceptions / unhandled rejections in the
// main process into logged diagnostics instead of bare brk #0 aborts. The
// default Node behavior tears the process down with no readable cause line
// in the crash report, which is what every recent Biorouter crash report
// has looked like. Logging here doesn't *prevent* the crash, but it
// guarantees the next .ips will have actionable context.
process.on('uncaughtException', (err, origin) => {
  try {
    log.error(`[Main] uncaughtException (${origin}):`, err);
  } catch {
    /* logger itself may be torn down — swallow */
  }
});
process.on('unhandledRejection', (reason) => {
  try {
    log.error('[Main] unhandledRejection:', reason);
  } catch {
    /* logger itself may be torn down — swallow */
  }
});

if (process.env.ENABLE_PLAYWRIGHT) {
  const cdpPort = process.env.PLAYWRIGHT_CDP_PORT ?? '9222';
  console.log(`[Main] Enabling Playwright remote debugging on port ${cdpPort}`);
  app.commandLine.appendSwitch('remote-debugging-port', cdpPort);
}

// Dictation tests (DD-65): a development build hears the WAV named by
// BIOROUTER_TEST_FAKE_MIC_WAV instead of a microphone. Never in a packaged app,
// and never the switch that also fakes the permission prompt, which bypasses the
// session's permission handler (utils/micPermissionSettings.ts). Appended at load,
// before `ready`, like the switch above, so the media stack starts with them.
for (const fakeMic of fakeMicrophoneSwitches({
  isPackaged: app.isPackaged,
  wavPath: process.env[FAKE_MIC_WAV_ENV],
  platform: process.platform,
  existingDisabledFeatures: app.commandLine.getSwitchValue('disable-features'),
})) {
  if (fakeMic.value === undefined) app.commandLine.appendSwitch(fakeMic.name);
  else app.commandLine.appendSwitch(fakeMic.name, fakeMic.value);
}

// Register as the handler for biorouter:// deep links.
//
// On macOS this maps the scheme to the *running bundle's* identifier. In a dev
// tree that bundle is `node_modules/electron/dist/Electron.app`
// (`com.github.Electron`) — a bare Electron shell with no app to run. Claiming
// the scheme from there permanently steals `biorouter://` from the installed
// app, and every subsequent link launches the shell, which exits immediately.
// So on macOS we only register from a packaged build.
//
// Windows/Linux resolve the handler by executable path rather than bundle id,
// and Electron's documented dev form (execPath + the app entry point) launches
// the real app, so registering there is both safe and useful.
if (process.env.BIOROUTER_DEV_PROFILE_ROOT || applicationUserDataDirectory) {
  // An alternate profile must not claim the installed app's URL scheme.
} else if (process.platform === 'darwin') {
  if (app.isPackaged) {
    app.setAsDefaultProtocolClient('biorouter');
  } else {
    log.info(
      '[Main] Dev build on macOS: skipping biorouter:// registration so the installed app keeps the scheme'
    );
  }
} else if (app.isPackaged || !process.argv[1]) {
  app.setAsDefaultProtocolClient('biorouter');
} else {
  app.setAsDefaultProtocolClient('biorouter', process.execPath, [path.resolve(process.argv[1])]);
}

// Set as soon as we know a deep link is driving this launch, so appMain() does
// not also open an empty window. Declared here because the Windows/Linux argv
// path below claims the launch synchronously.
let openUrlHandledLaunch = false;

/** Deep links that open their own window rather than reusing an existing one. */
const WINDOW_OWNING_DEEPLINK_HOSTS = ['bot', 'workflow', 'diverge'];

// Apply single instance lock on Windows and Linux where it's needed for deep links
// macOS uses the 'open-url' event instead
let gotTheLock = true;
if (
  process.platform !== 'darwin' ||
  process.env.BIOROUTER_DEV_PROFILE_ROOT ||
  applicationUserDataDirectory
) {
  gotTheLock = app.requestSingleInstanceLock();

  if (!gotTheLock) {
    app.quit();
  } else {
    app.on('second-instance', (_event, commandLine) => {
      const protocolUrl = commandLine.find((arg) => arg.startsWith('biorouter://'));
      if (protocolUrl) {
        let parsedUrl: URL;
        try {
          parsedUrl = new URL(protocolUrl);
        } catch (error) {
          log.error('[Main] Ignoring malformed deep link:', protocolUrl, error);
          return;
        }
        // Diverge: always open the branch in a fresh, focused window.
        if (parsedUrl.hostname === 'diverge') {
          app.whenReady().then(() => openDivergedWindow(parsedUrl));
          return;
        }
        // If it's a bot/workflow URL, handle it directly by creating a new window
        if (parsedUrl.hostname === 'bot' || parsedUrl.hostname === 'workflow') {
          app.whenReady().then(async () => {
            const recentDirs = loadRecentDirs();
            const openDir = recentDirs.length > 0 ? recentDirs[0] : null;

            const deeplinkData = parseWorkflowDeeplink(protocolUrl);
            const scheduledJobId = parsedUrl.searchParams.get('scheduledJob');

            createChat(
              app,
              undefined,
              openDir || undefined,
              undefined,
              undefined,
              undefined,
              deeplinkData?.config,
              scheduledJobId || undefined,
              undefined,
              deeplinkData?.parameters
            );
          });
          return; // Skip the rest of the handler
        }

        // For non-bot URLs, continue with normal handling
        handleProtocolUrl(protocolUrl);
      }

      const brxtArg = findBrxtArgument(commandLine);
      if (brxtArg) {
        app.whenReady().then(() => handleBrxtFileOpen(brxtArg));
      }

      // Only focus existing windows for non-bot/workflow URLs
      const existingWindows = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow);
      if (existingWindows.length > 0) {
        const mainWindow = existingWindows[0];
        if (mainWindow.isMinimized()) {
          mainWindow.restore();
        }
        mainWindow.focus();
      }
    });
  }

  // Handle protocol URLs on Windows and Linux startup
  const protocolUrl = process.argv.find((arg) => arg.startsWith('biorouter://'));
  if (protocolUrl) {
    try {
      if (WINDOW_OWNING_DEEPLINK_HOSTS.includes(new URL(protocolUrl).hostname)) {
        openUrlHandledLaunch = true;
      }
    } catch (error) {
      log.error('[Main] Ignoring malformed deep link argument:', protocolUrl, error);
    }
    app.whenReady().then(() => {
      handleProtocolUrl(protocolUrl);
    });
  }

  // Check if launched with a .brxt file argument (Windows/Linux double-click)
  const brxtArg = findBrxtArgument(process.argv.slice(1));
  if (brxtArg) {
    app.whenReady().then(() => handleBrxtFileOpen(brxtArg));
  }
}

let firstOpenWindow: BrowserWindow;
let pendingDeepLink: string | null = null;
let pendingBrxtFilePath: string | null = null;

/**
 * A window-owning deep link claims the launch, so appMain() will not open its
 * own window. If the link then fails to produce one — a malformed URL, a
 * backend that won't start — the app would sit running with nothing on screen,
 * which is indistinguishable from "clicking the link quit Biorouter". Always
 * leave the user with a window.
 */
async function ensureWindowAfterDeepLink(openDir?: string | null) {
  if (menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow).length > 0) return;
  log.warn('[Main] Deep link produced no window; opening a plain one instead');
  await createNewWindow(app, openDir || undefined);
}

async function handleProtocolUrl(url: string) {
  if (!url) return;

  pendingDeepLink = url;

  let parsedUrl: URL;
  try {
    parsedUrl = new URL(url);
  } catch (error) {
    log.error('[Main] Ignoring malformed deep link:', url, error);
    pendingDeepLink = null;
    await ensureWindowAfterDeepLink();
    return;
  }
  const recentDirs = loadRecentDirs();
  const openDir = recentDirs.length > 0 ? recentDirs[0] : null;

  // Diverge: always open the branch in a fresh, focused window.
  if (parsedUrl.hostname === 'diverge') {
    pendingDeepLink = null;
    try {
      await openDivergedWindow(parsedUrl);
    } catch (error) {
      log.error('[Main] Failed to open diverge deep link:', error);
    }
    await ensureWindowAfterDeepLink(openDir);
    return;
  }

  if (parsedUrl.hostname === 'bot' || parsedUrl.hostname === 'workflow') {
    // processProtocolUrl always opens its own window for these, so don't create
    // a throwaway one first — that left a stray empty window on cold launches.
    try {
      await processProtocolUrl(parsedUrl, null);
    } catch (error) {
      log.error('[Main] Failed to open workflow deep link:', error);
    }
    await ensureWindowAfterDeepLink(openDir);
  } else {
    // For other URL types, reuse an existing chat window if available
    const existingWindows = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow);
    if (existingWindows.length > 0) {
      firstOpenWindow = existingWindows[0];
      if (firstOpenWindow.isMinimized()) {
        firstOpenWindow.restore();
      }
      firstOpenWindow.focus();
    } else {
      firstOpenWindow = await createChat(app, undefined, openDir || undefined);
    }

    if (firstOpenWindow) {
      const webContents = firstOpenWindow.webContents;
      if (webContents.isLoadingMainFrame()) {
        webContents.once('did-finish-load', async () => {
          await processProtocolUrl(parsedUrl, firstOpenWindow);
        });
      } else {
        await processProtocolUrl(parsedUrl, firstOpenWindow);
      }
    }
  }
}

// `window` is null for bot/workflow URLs, which always open a window of their own.
async function processProtocolUrl(parsedUrl: URL, window: BrowserWindow | null) {
  const recentDirs = loadRecentDirs();
  const openDir = recentDirs.length > 0 ? recentDirs[0] : null;

  if (parsedUrl.hostname === 'extension') {
    window?.webContents.send('add-extension', pendingDeepLink);
  } else if (parsedUrl.hostname === 'sessions') {
    window?.webContents.send('open-shared-session', pendingDeepLink);
  } else if (parsedUrl.hostname === 'bot' || parsedUrl.hostname === 'workflow') {
    const deeplinkData = parseWorkflowDeeplink(pendingDeepLink ?? parsedUrl.toString());
    const scheduledJobId = parsedUrl.searchParams.get('scheduledJob');

    // Opens its own window; the `window` argument is deliberately unused here.
    // Awaited so callers can tell whether a window actually appeared.
    await createChat(
      app,
      undefined,
      openDir || undefined,
      undefined,
      undefined,
      undefined,
      deeplinkData?.config,
      scheduledJobId || undefined,
      undefined,
      deeplinkData?.parameters
    );
    pendingDeepLink = null;
  }
}

let windowDeeplinkURL: string | null = null;

app.on('open-url', async (_event, url) => {
  if (process.platform !== 'win32') {
    let parsedUrl: URL;
    try {
      parsedUrl = new URL(url);
    } catch (error) {
      log.error('[Main] Ignoring malformed deep link:', url, error);
      return;
    }

    log.info('[Main] Received open-url event:', url);

    // On a cold launch macOS emits open-url before `ready`, so this handler and
    // appMain both wait on the same whenReady() promise — and appMain's
    // continuation was queued first. Claim the launch *now*, synchronously,
    // otherwise appMain sees the flag still false and opens a redundant empty
    // window alongside the one this handler is about to create.
    if (!app.isReady() && WINDOW_OWNING_DEEPLINK_HOSTS.includes(parsedUrl.hostname)) {
      openUrlHandledLaunch = true;
    }

    await app.whenReady();

    const recentDirs = loadRecentDirs();
    const openDir = recentDirs.length > 0 ? recentDirs[0] : null;

    // Diverge: always open the branch in a fresh, focused window.
    if (parsedUrl.hostname === 'diverge') {
      log.info('[Main] Detected diverge URL, opening branch in a new window');
      openUrlHandledLaunch = true;
      try {
        await openDivergedWindow(parsedUrl);
      } catch (error) {
        log.error('[Main] Failed to open diverge deep link:', error);
      }
      await ensureWindowAfterDeepLink(openDir);
      return;
    }

    // Handle bot/workflow URLs by directly creating a new window
    if (parsedUrl.hostname === 'bot' || parsedUrl.hostname === 'workflow') {
      log.info('[Main] Detected bot/workflow URL, creating new chat window');
      openUrlHandledLaunch = true;
      const deeplinkData = parseWorkflowDeeplink(url);
      if (deeplinkData) {
        windowDeeplinkURL = url;
      }
      const scheduledJobId = parsedUrl.searchParams.get('scheduledJob');

      try {
        await createChat(
          app,
          undefined,
          openDir || undefined,
          undefined,
          undefined,
          undefined,
          deeplinkData?.config,
          scheduledJobId || undefined,
          undefined,
          deeplinkData?.parameters
        );
      } catch (error) {
        log.error('[Main] Failed to open workflow deep link:', error);
      } finally {
        windowDeeplinkURL = null;
      }
      await ensureWindowAfterDeepLink(openDir);
      return;
    }

    // For extension/session URLs, store the deep link for processing after React is ready
    pendingDeepLink = url;
    log.info('[Main] Stored pending deep link for processing after React ready:', url);

    const existingWindows = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow);
    if (existingWindows.length > 0) {
      firstOpenWindow = existingWindows[0];
      if (firstOpenWindow.isMinimized()) firstOpenWindow.restore();
      firstOpenWindow.focus();
      if (parsedUrl.hostname === 'extension') {
        firstOpenWindow.webContents.send('add-extension', pendingDeepLink);
        pendingDeepLink = null;
      } else if (parsedUrl.hostname === 'sessions') {
        firstOpenWindow.webContents.send('open-shared-session', pendingDeepLink);
        pendingDeepLink = null;
      }
    } else {
      openUrlHandledLaunch = true;
      firstOpenWindow = await createChat(app, undefined, openDir || undefined);
    }
  }
});

// Handle macOS drag-and-drop onto dock icon
app.on('will-finish-launching', () => {
  if (process.platform === 'darwin') {
    app.setAboutPanelOptions({
      applicationName: 'Biorouter',
      applicationVersion: biorouterVersion(app),
    });
  }
});

// Handle drag-and-drop onto dock icon
app.on('open-file', async (event, filePath) => {
  event.preventDefault();
  if (isBrxtFile(filePath)) {
    if (app.isReady()) {
      handleBrxtFileOpen(filePath);
    } else {
      app.whenReady().then(() => handleBrxtFileOpen(filePath));
    }
    return;
  }
  await handleFileOpen(filePath);
});

// Handle multiple files/folders (macOS only)
if (process.platform === 'darwin') {
  // Use type assertion for non-standard Electron event
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  app.on('open-files' as any, async (event: any, filePaths: string[]) => {
    event.preventDefault();
    for (const filePath of filePaths) {
      await handleFileOpen(filePath);
    }
  });
}

async function handleFileOpen(filePath: string) {
  try {
    if (!filePath || typeof filePath !== 'string') {
      return;
    }

    const stats = fsSync.lstatSync(filePath);
    let targetDir = filePath;

    // If it's a file, use its parent directory
    if (stats.isFile()) {
      targetDir = path.dirname(filePath);
    }

    // Add to recent directories
    addRecentDir(targetDir);

    // Create new window for the directory
    const newWindow = await createChat(app, undefined, targetDir);

    // Focus the new window
    if (newWindow) {
      newWindow.show();
      newWindow.focus();
      newWindow.moveTop();
    }
  } catch (error) {
    console.error('Failed to handle file open:', error);

    // Show user-friendly error notification
    new Notification({
      title: 'Biorouter',
      body: `Could not open directory: ${path.basename(filePath)}`,
    }).show();
  }
}

declare var MAIN_WINDOW_VITE_DEV_SERVER_URL: string;
declare var MAIN_WINDOW_VITE_NAME: string;

// State for environment variable toggles
let envToggles: EnvToggles = loadSettings().envToggles;

// Parse command line arguments
const parseArgs = () => {
  let dirPath = null;

  // Remove first two elements in dev mode (electron and script path)
  const args = !dirPath && app.isPackaged ? process.argv : process.argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--dir' && i + 1 < args.length) {
      dirPath = args[i + 1];
      break;
    }
  }

  return { dirPath };
};

interface BundledConfig {
  defaultProvider?: string;
  defaultModel?: string;
  predefinedModels?: string;
  baseUrlShare?: string;
  version?: string;
}

const getBundledConfig = (): BundledConfig => {
  //{env-macro-start}//
  //needed when biorouter is bundled for a specific provider
  //{env-macro-end}//
  return {
    defaultProvider: process.env.BIOROUTER_DEFAULT_PROVIDER,
    defaultModel: process.env.BIOROUTER_DEFAULT_MODEL,
    predefinedModels: process.env.BIOROUTER_PREDEFINED_MODELS,
    baseUrlShare: process.env.BIOROUTER_BASE_URL_SHARE,
    version: process.env.BIOROUTER_VERSION,
  };
};

const { defaultProvider, defaultModel, predefinedModels, baseUrlShare, version } =
  getBundledConfig();

const GENERATED_SECRET = crypto.randomBytes(32).toString('hex');

const getServerSecret = (settings: ReturnType<typeof loadSettings>): string => {
  if (settings.externalBiorouterd?.enabled && settings.externalBiorouterd.secret) {
    return settings.externalBiorouterd.secret;
  }
  if (process.env.BIOROUTER_EXTERNAL_BACKEND) {
    return 'test';
  }
  return GENERATED_SECRET;
};

/**
 * Issue #56 DR-16: the proof that a request to raise a chat's privacy
 * capability came from the person at the keyboard rather than from the model.
 *
 * 32 random bytes per launch. The RAW key never leaves this process except
 * across the IPC bridge to the renderer, which sends it as `X-User-Action` on
 * the tier-raising calls; the daemon is handed only its SHA-256 digest, on
 * stdin (see `biorouterd.ts`). Not the environment and not argv, because AR-11
 * measured both to be recoverable in-process — which is why open question 23
 * refuses an env-var escape hatch outright.
 *
 * ⚠ What this does NOT close: a caller who can read THIS process, or who can
 * start their own `biorouterd` with a key they chose, is unaffected. Both are
 * the same-machine-caller problem Open question 20 carries; neither is made
 * worse here.
 */
const GENERATED_USER_ACTION_KEY = crypto.randomBytes(32).toString('hex');

/**
 * Deliberately public on the external-backend path: `just debug-server`
 * publishes the digest of this same constant, so `just debug-ui` keeps working.
 * It weakens nothing in the shipped app, whose key is 32 random bytes per
 * launch. See Open question 23.
 */
const DEV_USER_ACTION_KEY = 'biorouter-dev-user-action';

const getUserActionKey = (settings: ReturnType<typeof loadSettings>): string => {
  // A backend the app did not start has whatever user-proof its launcher chose.
  // Absent, this returns '' and every raise fails closed — the right default.
  if (settings.externalBiorouterd?.enabled) {
    return settings.externalBiorouterd.userActionKey ?? '';
  }
  if (process.env.BIOROUTER_EXTERNAL_BACKEND) {
    return DEV_USER_ACTION_KEY;
  }
  return GENERATED_USER_ACTION_KEY;
};

let appConfig = {
  BIOROUTER_DEFAULT_PROVIDER: defaultProvider,
  BIOROUTER_DEFAULT_MODEL: defaultModel,
  BIOROUTER_PREDEFINED_MODELS: predefinedModels,
  BIOROUTER_API_HOST: 'http://127.0.0.1',
  BIOROUTER_WORKING_DIR: '',
  // The person's home folder, so the renderer can write a path as `~/…` (the sidebar's hover card
  // and folder groups, the terminal dock's working directory). Display only: nothing reads it
  // to decide what a chat may touch.
  BIOROUTER_HOME_DIR: os.homedir(),
  BIOROUTER_DEV_PROFILE_NAME: process.env.BIOROUTER_DEV_PROFILE_NAME || '',
  BIOROUTER_DEV_PROFILE_ROOT: process.env.BIOROUTER_DEV_PROFILE_ROOT || '',
  // If BIOROUTER_ALLOWLIST_WARNING env var is not set, defaults to false (strict blocking mode)
  BIOROUTER_ALLOWLIST_WARNING: process.env.BIOROUTER_ALLOWLIST_WARNING === 'true',
};

const windowMap = new Map<number, BrowserWindow>();
/**
 * A chat window, as opposed to the dictation windows (the hidden capture window, a dismissed review
 * card, the indicator), which are BrowserWindows too. Every path that brings Biorouter forward or
 * asks whether a window is open uses this one test (`utils/menuBarReveal.ts`).
 */
const isChatWindow = (win: BrowserWindow): boolean => windowMap.has(win.id);
setChatWindowPredicate(isChatWindow);
const copilotPermissionSettings = new CopilotPermissionSettings();
const biorouterdClients = new Map<number, Client>();

/**
 * The daemon an update check acts on: the initiating window's, or the only one when no window has
 * focus, with the proof of a person that daemon was started with. Shared by the extension updater
 * and the skill check the same menu item starts, so both act on one daemon.
 */
function selectUpdateOwner(): { client: Client; id: string; proof: string } | undefined {
  const windows = BrowserWindow.getAllWindows().filter((win) => biorouterdClients.has(win.id));
  const targets = new Set(windows.map((win) => biorouterdClients.get(win.id)?.getConfig().baseUrl));
  const owner = BrowserWindow.getFocusedWindow() ?? (targets.size === 1 ? windows[0] : undefined);
  const client = owner && biorouterdClients.get(owner.id);
  const id = client?.getConfig().baseUrl;
  if (!owner || !client || !id) return undefined;
  const proof = attachedDaemonKey(windowDaemons, owner.id, 'userActionKey', () =>
    getUserActionKey(loadSettings())
  );
  if (!proof) return undefined;
  return { client, id, proof };
}

/**
 * "Check for Extension and Skill Updates": the extension updater, and a BAAM skill check on the
 * same daemon (`POST /skills/updates/check`, docs/extensions/skill-updates.md). The proof makes it
 * a person's check, so updates apply at once rather than waiting for a running chat. What changed
 * reaches every window through the catalog's events and the notices the daemon keeps; a failure
 * here is logged, because the daemon's own schedule checks again.
 */
function runExtensionAndSkillUpdateCheck(): void {
  void runExtensionUpdateCheck();
  const target = selectUpdateOwner();
  if (!target) return;
  void target.client
    .post({
      url: '/skills/updates/check',
      headers: { 'X-User-Action': target.proof },
      throwOnError: true,
    })
    .catch((error: unknown) => log.warn('[SkillUpdates] the check from the menu failed:', error));
}

// The initiating window selects the owner of both the inventory and every byte written.
setExtensionUpdateHost(() => {
  const target = selectUpdateOwner();
  return target && packageUpdateHost(target.client, target.id, target.proof);
});

function packageUpdateHost(client: Client, id: string, proof: string): PackageUpdateHost {
  return {
    id,
    notify(event) {
      for (const win of BrowserWindow.getAllWindows()) {
        if (!win.isDestroyed() && biorouterdClients.get(win.id)?.getConfig().baseUrl === id) {
          win.webContents.send('extension-update-event', event);
        }
      }
    },
    async inventory(signal) {
      const { data } = await client
        .get<
          { 200: { installed: Awaited<ReturnType<PackageUpdateHost['inventory']>> } },
          unknown,
          true
        >({ url: '/headless/brxt/installed', throwOnError: true, signal })
        .catch(() => {
          signal?.throwIfAborted();
          throw new Error('Could not read installed extensions from this window’s daemon.');
        });
      return data.installed;
    },
    async update(bytes, input) {
      // `input` carries `acceptUnpinned` only when a person accepted a held update (OP-P0-11).
      const result = await postPackageBytes(client, '/headless/brxt/upload-update', bytes, input, {
        'X-User-Action': proof,
      });
      // OP-P0-11: the new bundle shipped no uv.lock, so the daemon resolved its packages during
      // the update. The updater says so in its notice.
      return { dependenciesUnpinned: result.dependenciesUnpinned === true };
    },
  };
}

function extensionUpdateSender(event: Electron.IpcMainInvokeEvent): PackageUpdateHost {
  const owner = appFrameOwner(event);
  const client = owner && biorouterdClients.get(owner.id);
  const daemon = owner && windowDaemons.get(owner.id);
  const id = client?.getConfig().baseUrl;
  if (!client || !id || !daemon?.userActionKey || daemon.baseUrl.replace(/\/$/, '') !== id) {
    throw new Error('The extension service is not available in this window.');
  }
  return packageUpdateHost(client, id, daemon.userActionKey);
}

ipcMain.handle('extension-update:inventory', (event) =>
  extensionUpdateInventory(extensionUpdateSender(event))
);
ipcMain.handle('extension-update:check', (event) =>
  checkExtensionUpdates(extensionUpdateSender(event))
);
ipcMain.handle('extension-update:apply', (event, keys: unknown) =>
  applyExtensionUpdates(extensionUpdateSender(event), keys)
);

// A background extension update check must not hold network requests open while the app exits,
// and none starts once it is quitting. Stopped at `will-quit`, because a `before-quit` can still be
// deferred or cancelled.
stopExtensionUpdatesAtQuit(app);

// OP-P0-11: the person's answer to a held update notice. The updater keeps what it held; the
// renderer names it and nothing else.
ipcMain.handle('extension-update:accept-unpinned', async (event, heldId: unknown) => {
  if (typeof heldId !== 'string') return { error: 'No held update was named.' };
  try {
    return acceptUnpinnedExtensionUpdate(heldId, extensionUpdateSender(event));
  } catch {
    return { error: 'The extension service is not available in this window.' };
  }
});

/**
 * What each window's daemon client was created with: the address it talks to, the secret it
 * sends, the proof of a person that daemon was started with, and the attach result. Authentication,
 * opening and exporting an app read this record: a person can save Settings ▸ External
 * Backend under a running window, and the secret and key the settings name then belong to a
 * daemon this window is not attached to (`openAppForWindow`, `apps:export`).
 */
const windowDaemons = new Map<
  number,
  { baseUrl: string; secretKey: string; userActionKey: string; result: BiorouterdResult }
>();
/** Each window's managed app preview backend, once bound (`bindWindowAppPreview`). */
const managedAppPreviewBackends = new Map<number, ManagedAppPreviewBackend>();
/** The binding each window's backend is being made by: what a caller awaits. */
const managedAppPreviewBindings = new Map<number, Promise<ManagedAppPreviewBackend | undefined>>();
/**
 * The window a Save or Open panel may be attached to, or `undefined` for an app-modal panel. On
 * macOS AppKit neither shows nor queues a panel asked for while the window already has a sheet,
 * and the promise never settles (FILES-F2), so a panel asked for then is shown on its own.
 */
function panelParent(window: BrowserWindow | null | undefined): BrowserWindow | undefined {
  if (!window || window.isDestroyed()) return undefined;
  return crewSheetGate.hasSheet(window.id) ? undefined : window;
}

const trackArtifactPreviewFrames = (contents: Electron.WebContents) => {
  const frameIds = new Set<string>();
  contents.on('frame-created', (_event, { frame }) => {
    if (frame?.name === 'biorouter-artifact-preview') {
      frameIds.add(`${frame.processId}:${frame.routingId}`);
    }
  });
  return (frame: Electron.WebFrameMain | null | undefined) => {
    let current = frame;
    while (current) {
      if (
        current.name === 'biorouter-artifact-preview' ||
        frameIds.has(`${current.processId}:${current.routingId}`)
      ) {
        return true;
      }
      current = current.parent;
    }
    return false;
  };
};

// A backend must outlive any single dependent window, so it is ref-counted and
// killed only when the LAST window using it closes. It was written for an
// inherited IPC handler that opened a second window sharing the launcher's
// client: closing the chat window tore down a backend that window was still
// using, and nothing respawned it. That handler is gone and every window now
// retains its own backend, so the count is 1 in practice — the mechanism is kept
// because a release path that assumed sole ownership would be wrong the day a
// shared-backend window returns. `app.on('will-quit')` in biorouterd.ts still
// sweeps every backend on quit, so nothing leaks on exit.
const windowBackends = new Map<number, ChildProcess>(); // windowId -> its backend
const backendRefCounts = new Map<ChildProcess, number>(); // backend -> live windows

const retainBackend = (windowId: number, proc: ChildProcess) => {
  windowBackends.set(windowId, proc);
  backendRefCounts.set(proc, (backendRefCounts.get(proc) ?? 0) + 1);
};

const releaseBackend = (windowId: number) => {
  const proc = windowBackends.get(windowId);
  if (!proc) return;
  windowBackends.delete(windowId);
  const remaining = (backendRefCounts.get(proc) ?? 1) - 1;
  if (remaining > 0) {
    backendRefCounts.set(proc, remaining);
    return; // other windows still depend on this backend
  }
  backendRefCounts.delete(proc);
  if (typeof proc === 'object' && 'kill' in proc) {
    proc.kill(); // last dependent window closed -> safe to terminate
  }
};

// Track power save blockers per window
const windowPowerSaveBlockers = new Map<number, number>(); // windowId -> blockerId
// Track pending initial messages per window
const pendingInitialMessages = new Map<number, string>(); // windowId -> initialMessage

interface ChatWindowOptions {
  initialBounds?: Rectangle;
  show?: boolean;
  manageWindowState?: boolean;
  /** Canonical title for the resumed session, carried in the URL so the tab is
   *  born with the real name (e.g. a diverge branch name) instead of the
   *  "New chat" placeholder it would otherwise show until the session loads. */
  resumeSessionTitle?: string;
}

// A secure prompt's dialog is its own process (zenity, osascript, PowerShell). Close it when the
// app quits, so a SIGTERM during the prompt does not leave a dialog on screen with no app behind
// it. `appWillQuit` also tells the fatal startup handler not to open an error dialog for a prompt
// that was closed only because the app is quitting.
let appWillQuit = false;
app.on('will-quit', () => {
  appWillQuit = true;
  closeNativeSecretPrompt();
});
process.once('exit', closeNativeSecretPrompt);

// ─── Reattaching after the shared daemon restarts (R-1) ───────────────────────────────────────
//
// The shared daemon outlives the app, and a restart (a crash, `biorouter crew daemon stop`, a
// CLI that started a new one) always brings a new instance, which the proxy refuses to follow.
// This is the one place that notices and reattaches the same local address to the new instance,
// on its own and without asking anything. Every window is told where things stand over
// `daemon-connection`; only when reconnecting keeps failing does a window say so and offer Try
// Again and Quit and Reopen.

// M2: the dock badge across windows, and the one limit on Crew notifications.
const crewAttentionBadges = new AttentionBadges();
const crewAttentionThrottle = new AttentionThrottle();
const applyCrewAttentionBadge = (count: number) => {
  try {
    app.setBadgeCount(count);
  } catch (error) {
    log.warn('[crew-attention] could not set the badge count:', error);
  }
};

/** The attachment the controller reconnects through; set by the first shared `createChat`. */
let sharedDaemonLink: SharedDaemonLink | undefined;
const wiredDaemonLinks = new WeakSet<SharedDaemonLink>();

/**
 * T3-SH-10. The window a main-process prompt belongs to: the focused one, else the first one
 * on screen. `undefined` only when none is showing.
 *
 * ⚠ A prompt with NO parent is an app-modal alert, and on macOS `showMessageBox` runs it on the
 * main thread's modal loop: every window stops painting and answering until someone finds it
 * (MainThreadWatchdog measured 74 s and 42 s for the reattach prompt below, and CDP could not
 * even list targets). Given a window it is a sheet on that window, and the app keeps running.
 * A hidden window is never the parent: a sheet on it would be a prompt nobody can see.
 */
function promptParentWindow(): BrowserWindow | undefined {
  const focused = BrowserWindow.getFocusedWindow();
  if (focused && !focused.isDestroyed()) return focused;
  return BrowserWindow.getAllWindows().find(
    (window) => !window.isDestroyed() && window.isVisible()
  );
}

/** `dialog.showMessageBox` as a sheet on {@link promptParentWindow} whenever there is one. */
function showWindowPrompt(options: Electron.MessageBoxOptions) {
  const parent = promptParentWindow();
  return parent ? dialog.showMessageBox(parent, options) : dialog.showMessageBox(options);
}

/**
 * R-31: on Windows, when both Biorouter's folder and the one earlier releases
 * used exist, the current one is used and anything saved in the other since
 * the update is hidden. The daemon only logs that; this says it to the person,
 * naming the folder, once per launch until they ask not to hear it again for
 * that folder. Runs after the first window (so it is a sheet on it), and only
 * in the instance that holds the single-instance lock. Never throws.
 */
async function noticeHiddenLegacyFolder(): Promise<void> {
  try {
    const notice = legacyFolderNotice({
      platform: process.platform,
      env: process.env,
      homedir: os.homedir(),
    });
    if (!notice) return;
    log.warn(
      `[Main] both ${notice.current} and ${notice.legacy} (the folder earlier releases used) exist; using ${notice.current}`
    );
    if (loadSettings().dismissedFolderNotices?.includes(notice.legacy)) return;
    const words = describeLegacyFolderNotice(notice);
    const { response, checkboxChecked } = await showWindowPrompt({
      type: 'warning',
      title: words.title,
      message: words.message,
      detail: words.detail,
      buttons: words.buttons,
      defaultId: 1,
      cancelId: 1,
      checkboxLabel: words.checkboxLabel,
      noLink: true,
    });
    if (response === 0) void shell.openPath(notice.legacy);
    if (checkboxChecked) {
      const settings = loadSettings();
      settings.dismissedFolderNotices = [
        ...new Set([...(settings.dismissedFolderNotices ?? []), notice.legacy]),
      ];
      saveSettings(settings);
    }
  } catch (error) {
    log.error('[Main] could not check for a hidden older Biorouter folder:', error);
  }
}

const daemonReattach = createDaemonReattachController({
  reportFailure: async (message) => {
    const { response } = await showWindowPrompt({
      type: 'error',
      title: 'Could not reconnect',
      message: "Biorouter couldn't reconnect to its background service.",
      detail: `${message}\n\nQuit and reopen Biorouter to connect again.`,
      buttons: ['Quit and Reopen', 'Close'],
      defaultId: 0,
      cancelId: 1,
      noLink: true,
    });
    return response === 0 ? 'restart' : 'close';
  },
  reconnect: async () => {
    if (!sharedDaemonLink) throw new Error('Biorouter is not attached to a background service.');
    await sharedDaemonLink.reconnect();
  },
  restart: () => {
    app.relaunch();
    app.exit(0);
  },
  broadcast: (state) => {
    for (const window of BrowserWindow.getAllWindows())
      if (!window.isDestroyed()) window.webContents.send('daemon-connection', state);
  },
});

/**
 * The lifetime of every managed app preview on the shared daemon: aborted when that daemon is
 * lost, renewed when one answers. A shared daemon outlives this app, so its handle never
 * reports an exit, and a preview left open across a restart reached the new instance without
 * that instance's access cookie and showed its refusal ("Open this application from Biorouter").
 */
let sharedAppPreviewLifetime = new AbortController();
/** The instance `sharedAppPreviewLifetime` was opened for, once one has answered. */
let sharedAppPreviewInstance: string | undefined;

/**
 * Bind `window`'s managed app preview backend to the daemon its client talks to, replacing
 * any earlier binding (W2-HRD-1).
 *
 * A per-window daemon serves apps where the window reaches it. A shared daemon does not: the
 * window talks to the desktop's local proxy, which refuses every request without the desktop's
 * secret, and the daemon serves apps on its own listener, whose port is new on every start. So
 * that listener is asked for first, and until it answers the window has no preview backend: a
 * link to an app then shows as an external page, rather than as a preview sent to the proxy.
 */
const bindWindowAppPreview = (window: BrowserWindow) => {
  const windowId = window.id;
  const daemon = windowDaemons.get(windowId);
  const binding = (async () => {
    if (!daemon || window.isDestroyed()) return undefined;
    if (!daemon.result.sharedDaemon)
      return bindManagedAppPreviewBackend(daemon.result, window, daemon.secretKey);
    const lifetime = sharedAppPreviewLifetime.signal;
    const appOrigin = await fetchDaemonAppOrigin(daemon.baseUrl, daemon.secretKey);
    if (!appOrigin || window.isDestroyed()) return undefined;
    return bindManagedAppPreviewBackend(
      daemon.result,
      window,
      daemon.secretKey,
      appOrigin,
      lifetime
    );
  })();
  managedAppPreviewBindings.set(windowId, binding);
  void binding.then((backend) => {
    if (managedAppPreviewBindings.get(windowId) !== binding) return;
    if (backend && !window.isDestroyed()) managedAppPreviewBackends.set(windowId, backend);
    else managedAppPreviewBackends.delete(windowId);
    // BB-06: the daemon's own app listener is reserved too (a shared daemon's differs from
    // the proxy's port).
    for (const origin of [backend?.baseUrl, backend?.appOrigin]) {
      try {
        if (origin) reserveLocalPort(new URL(origin).port);
      } catch {
        // Not a URL: nothing to reserve.
      }
    }
  });
  return binding;
};

/**
 * `window`'s managed app preview backend, once its binding settles.
 *
 * A shared daemon's binding that found no app listener (the daemon was busy or restarting as
 * the window opened) is tried again here, once per ask. Otherwise the window had no preview
 * backend until the daemon next restarted, and every app link in it opened as an external page.
 * Not while the daemon is lost: the binding after it answers is `rebindSharedAppPreviews`'.
 */
const windowAppPreviewBackend = async (
  window: BrowserWindow
): Promise<ManagedAppPreviewBackend | undefined> => {
  const backend = await managedAppPreviewBindings.get(window.id);
  if (
    backend ||
    window.isDestroyed() ||
    !windowDaemons.get(window.id)?.result.sharedDaemon ||
    sharedAppPreviewLifetime.signal.aborted
  )
    return backend;
  return bindWindowAppPreview(window);
};

/**
 * A shared daemon answered as `instanceId`. Previews bound to an earlier instance, or revoked
 * by a loss, are replaced: the new instance listens on another port and sets other cookies.
 */
const rebindSharedAppPreviews = (instanceId: string) => {
  if (!sharedAppPreviewLifetime.signal.aborted && sharedAppPreviewInstance === instanceId) return;
  sharedAppPreviewLifetime.abort();
  sharedAppPreviewLifetime = new AbortController();
  sharedAppPreviewInstance = instanceId;
  for (const [windowId, daemon] of windowDaemons) {
    const window = BrowserWindow.fromId(windowId);
    if (daemon.result.sharedDaemon && window && !window.isDestroyed())
      void bindWindowAppPreview(window);
  }
};

/** Watch a shared attachment, once. */
const watchSharedDaemon = (link: SharedDaemonLink) => {
  sharedDaemonLink = link;
  if (wiredDaemonLinks.has(link)) return;
  wiredDaemonLinks.add(link);
  link.onConnection((event) => {
    if (event.kind === 'lost') {
      log.warn(`[daemon] the attached instance was lost (${event.reason})`);
      // Open previews show "The application backend stopped" and close, rather than reach a daemon
      // that is gone or, after a restart, one that does not know their cookie.
      sharedAppPreviewLifetime.abort();
      void daemonReattach.lost();
    } else {
      daemonReattach.answered();
      rebindSharedAppPreviews(event.instanceId);
    }
  });
};

const createChat = async (
  app: App,
  initialMessage?: string,
  dir?: string,
  _version?: string,
  resumeSessionId?: string,
  viewType?: string,
  workflowDeeplink?: string, // Raw deeplink decoded on server
  scheduledJobId?: string, // Scheduled job ID if applicable
  workflowId?: string,
  workflowParameters?: Record<string, string>, // Workflow parameter values from deeplink URL
  windowOptions?: ChatWindowOptions
) => {
  updateEnvironmentVariables(envToggles);

  const settings = loadSettings();
  const serverSecret = getServerSecret(settings);
  const userActionKey = getUserActionKey(settings);

  // BR-54 Slice A: share ONE daemon across all windows (default). The daemon is
  // already a session-keyed singleton, so its spawn cwd is just a fallback —
  // start it at the home dir and let each window carry its own working directory
  // to its session via REQUEST_DIR / BIOROUTER_WORKING_DIR (`windowWorkingDir`
  // below), which is unchanged. Set BIOROUTER_SHARED_DAEMON=0 to revert to the
  // previous per-window daemon.
  const useSharedDaemon = isSharedDaemonEnabled();
  const windowWorkingDir = path.resolve(path.normalize(dir || app.getPath('home')));

  // The daemon's WebSocket gates admit a page only from the daemon's own
  // origin and, beside it, the one renderer its launcher declares (QA-D F7;
  // `routes::RENDERER_ORIGIN_ENV`). We are that launcher, and we know which of
  // the two renderers we loaded: in dev it is vite's page on another port, and
  // packaged it is a `file:` URL, whose WebSocket `Origin` Chromium serializes
  // as exactly `file://`.
  //
  // ⚠ The packaged case is DECLARED rather than assumed. `routes/workspace.rs`
  // used to admit `file://` by name on every daemon, which meant a local `.html`
  // opened in a browser cleared that gate on a `biorouter serve` host too. The
  // literal is hardcoded because `new URL('file:///…').origin` is `'null'` in
  // Node — not what the browser sends, and refused by name.
  const rendererEntry = rendererEntryUrl();
  const daemonEnv = {
    BIOROUTER_PATH_ROOT: process.env.BIOROUTER_PATH_ROOT,
    BIOROUTER_RENDERER_ORIGIN:
      rendererEntry.protocol === 'file:' ? 'file://' : rendererEntry.origin,
  };

  const biorouterdResult = useSharedDaemon
    ? await getSharedBackend(startBiorouterd, {
        app,
        serverSecret,
        userActionKey,
        dir: app.getPath('home'),
        env: daemonEnv,
        externalBiorouterd: settings.externalBiorouterd,
      })
    : await startBiorouterd({
        app,
        serverSecret,
        userActionKey,
        dir: dir || app.getPath('home'),
        env: daemonEnv,
        externalBiorouterd: settings.externalBiorouterd,
      });

  const { baseUrl, process: biorouterdProcess, errorLog } = biorouterdResult;
  // BB-06: the daemon (or the local proxy in front of a shared one) is never a page the
  // browser may open, for anyone.
  try {
    reserveLocalPort(new URL(baseUrl).port);
  } catch {
    // A malformed base URL fails the readiness check below on its own.
  }
  // A new window after the shared daemon restarted would otherwise open onto a proxy that
  // refuses every request, fail its readiness check and quit the app: reconnect first (R-1).
  let daemonAttached = true;
  if (biorouterdResult.sharedDaemon) {
    watchSharedDaemon(biorouterdResult.sharedDaemon);
    if (daemonReattach.state() !== 'attached' || (await biorouterdResult.sharedDaemon.probe()))
      daemonAttached = await daemonReattach.lost();
  }
  // Per-window working dir — NOT the shared daemon's spawn cwd. In the
  // per-window (non-shared) path this equals biorouterdResult.workingDir.
  const workingDir = windowWorkingDir;

  const mainWindowState = windowStateKeeper({
    // First-launch size (windowStateKeeper remembers the user's own size after
    // that). Sized so the Home view opens with the usage heatmap AND the recent
    // chats both visible above the composer, rather than the heatmap alone.
    defaultWidth: 1440,
    defaultHeight: 1000,
  });
  const initialBounds = windowOptions?.initialBounds;
  const initialWidth = initialBounds?.width ?? mainWindowState.width;

  const mainWindow = new BrowserWindow({
    titleBarStyle: process.platform === 'darwin' ? 'hidden' : 'default',
    trafficLightPosition:
      process.platform === 'darwin' ? windowButtonPosition(initialWidth) : undefined,
    // NO `vibrancy`, and an OPAQUE background that is the app's own canvas.
    //
    // The window's native background is what shows wherever the renderer's last
    // frame does not reach: during a live resize or a shrink that lands a step
    // ahead of its frame, and for as long as a loaded GPU process is late with
    // one. It used to be the `vibrancy: 'window'` material over Electron's
    // default `#FFF`, so those moments painted a flat band with no app pixels in
    // it — white across a dark app, a blank hole where panes and tabs belong on
    // a light one. The measurements, before and after, are in
    // docs/desktop-ui/window-scaling-regressions.md ("Unpainted window area").
    //
    // ⚠ BOTH halves, each measured alone: without vibrancy but with the default
    // background the band stayed white, and a canvas background under vibrancy
    // left the material on top of it. The material was never visible otherwise
    // — the page paints its canvas edge to edge and the sidebar is opaque, so
    // steady-state captures before and after match — so it is not the look; do
    // not restore it for "the sidebar vibrancy". `backgroundColor` without
    // `transparent` keeps the standard window: rounded corners, traffic lights
    // and drag regions are untouched. The renderer keeps the colour in step with
    // the theme over `theme:appearance` (utils/windowCanvas.ts), and
    // utils/windowCanvas.test.ts guards all of it.
    backgroundColor: windowCanvas(themeAppearanceNow()),
    frame: process.platform !== 'darwin',
    x: initialBounds?.x ?? mainWindowState.x,
    y: initialBounds?.y ?? mainWindowState.y,
    width: initialWidth,
    height: initialBounds?.height ?? mainWindowState.height,
    // DERIVED, not chosen: `WINDOW_MIN_WIDTH` in components/Layout/yieldLadder.ts,
    // the narrowest window that still holds a two-pane split with each pane at
    // the chat floor (2 x 360 + the 1px splitter = 721). `useContentSize` is on,
    // so this is content width, which is the number the renderer sees.
    // `styles/measures.test.ts` pins this literal to that constant.
    //
    // It was 1048, the 288px default sidebar plus the 760px chat measure, so
    // that Home's usage card and its heat map could never be squeezed. The owner
    // changed the rule (2026-11-19): as the window narrows the sidebar folds
    // first (rung 1, at 1120), and then the composer narrows, the way a split
    // pane's composer does. Home's usage card is not squeezed instead: it shows
    // only at its whole measure and steps aside below it
    // (components/sessions/homeUsageFit.ts). With the sidebar docked the column
    // still has its whole measure at every sidebar width, because
    // SIDEBAR_MAX_WIDTH + 760 = 1120 = SIDEBAR_COMPACT_WIDTH (pinned too).
    //
    // Below 930px the renderer's `useIsMobile` is true, but the desktop keeps
    // the overlay sidebar there (components/ui/sidebar.tsx): the drawer is the
    // layout of a narrow browser, and the titlebar reserve every band keys on
    // belongs to the overlay.
    //
    // ⚠ This is a *minimum window size*, not a content `max-width` — it is not
    // the flat pixel cap that docs/desktop-ui/window-scaling-regressions.md
    // warns about. It puts a floor under the window; it does nothing to a wide
    // one, where `--measure-page` still tracks the pane as a percentage.
    //
    // The height axis is deliberately NOT raised to fit the usage card. A
    // minHeight that seated it whole lands around 700-800px, which is unusable
    // on a 1280x800 display once the menu bar and Dock are taken out. Home's
    // card yields instead: where it cannot leave the 24px gap above the
    // composer it drops its heat map, then steps aside.
    minWidth: 721,
    minHeight: 600,
    resizable: true,
    useContentSize: true,
    show: windowOptions?.show ?? true,
    icon: resolveImagePath(
      process.platform === 'win32'
        ? 'icon.ico'
        : process.platform === 'darwin'
          ? 'icon.icns'
          : 'icon.png'
    ),
    webPreferences: {
      spellcheck: settings.spellcheckEnabled ?? true,
      preload: path.join(__dirname, 'preload.js'),
      webSecurity: true,
      // Throttle timers/rAF/reconciliation in backgrounded windows. This is
      // Electron's default; set explicitly so a future window-pooling change
      // can't silently lose it (each project window is a full renderer process).
      backgroundThrottling: true,
      nodeIntegration: false,
      contextIsolation: true,
      additionalArguments: [
        JSON.stringify({
          ...appConfig,
          BIOROUTER_API_HOST: baseUrl,
          BIOROUTER_LOCAL_BACKEND: biorouterdResult.managed,
          // MSG-CPU-ROSETTA: the Intel build under Rosetta on a macOS before 15
          // (`components/dictation/rosetta.ts`), which only this process can read.
          [ROSETTA_BEFORE_MACOS15_KEY]: rosettaBeforeMacOS15(
            process.platform,
            app.runningUnderARM64Translation === true,
            process.getSystemVersion()
          ),
          BIOROUTER_WORKING_DIR: workingDir,
          REQUEST_DIR: dir,
          BIOROUTER_BASE_URL_SHARE: baseUrlShare,
          BIOROUTER_VERSION: version,
          workflowId: workflowId,
          workflowDeeplink: workflowDeeplink,
          workflowParameters: workflowParameters,
          scheduledJobId: scheduledJobId,
        }),
      ],
      partition: RENDERER_PARTITION,
    },
  });

  if (process.platform === 'darwin') followWindowButtons(mainWindow, initialWidth);
  copilotPermissionSettings.bindWindow(mainWindow, Boolean(settings.externalBiorouterd?.enabled));
  {
    const sheetWindowId = mainWindow.id;
    mainWindow.on('sheet-begin', () => crewSheetGate.sheetBegan(sheetWindowId));
    mainWindow.on('sheet-end', () => crewSheetGate.sheetEnded(sheetWindowId));
    mainWindow.once('closed', () => {
      crewSheetGate.forget(sheetWindowId);
      applyCrewAttentionBadge(crewAttentionBadges.forget(sheetWindowId));
    });
  }

  if (!app.isPackaged) {
    // Resolved from whatever shape the bundler gives the CommonJS module, and never able to
    // throw: a failed dev tools install is one log line, not a window that never opens.
    void installReactDevTools(devtoolsInstaller, mainWindow.webContents.session, log);
  }

  const biorouterdClient = createClient(
    createConfig({
      baseUrl,
      headers: {
        'Content-Type': 'application/json',
        'X-Secret-Key': serverSecret,
      },
    })
  );
  biorouterdClients.set(mainWindow.id, biorouterdClient);
  windowDaemons.set(mainWindow.id, {
    baseUrl,
    secretKey: serverSecret,
    userActionKey,
    result: biorouterdResult,
  });
  {
    const daemonWindowId = mainWindow.id;
    mainWindow.once('closed', () => {
      windowDaemons.delete(daemonWindowId);
      managedAppPreviewBindings.delete(daemonWindowId);
    });
  }
  void bindWindowAppPreview(mainWindow);
  // With a shared daemon the backend is app-lifetime (killed only in
  // startBiorouterd's own `will-quit` sweep), so windows must NOT ref-count it —
  // closing one window must not tear the daemon out from under the others. The
  // per-window ref-count is only for the (opt-out) per-window daemon path.
  if (!useSharedDaemon) {
    retainBackend(mainWindow.id, biorouterdProcess);
  }

  // A window opened while reconnecting keeps failing opens anyway: its sidebar says what
  // happened and offers Try Again, where a failed readiness check would quit the app.
  const serverReady = daemonAttached ? await checkServerStatus(biorouterdClient, errorLog) : true;
  if (!serverReady) {
    const isUsingExternalBackend = settings.externalBiorouterd?.enabled;

    if (isUsingExternalBackend) {
      const response = dialog.showMessageBoxSync({
        type: 'error',
        title: 'External backend unreachable',
        message: `Could not connect to external backend at ${settings.externalBiorouterd?.url}`,
        detail: 'The external biorouterd server may not be running.',
        buttons: ['Disable External Backend & Retry', 'Quit'],
        defaultId: 0,
        cancelId: 1,
      });

      if (response === 0) {
        const updatedSettings = {
          ...settings,
          externalBiorouterd: {
            enabled: false,
            url: settings.externalBiorouterd?.url || '',
            secret: settings.externalBiorouterd?.secret || '',
          },
        };
        saveSettings(updatedSettings);
        // The shared daemon was started against the now-disabled external
        // config; forget it so the retry starts a fresh local daemon.
        resetSharedBackend();
        mainWindow.destroy();
        return createChat(app, initialMessage, dir);
      }
    } else {
      dialog.showMessageBoxSync({
        type: 'error',
        title: 'Biorouter failed to start',
        message: 'The backend server failed to start.',
        detail: errorLog.join('\n'),
        buttons: ['OK'],
      });
    }
    app.quit();
  }

  if (windowOptions?.manageWindowState !== false) {
    mainWindowState.manage(mainWindow);
  }

  mainWindow.webContents.session.setSpellCheckerLanguages(['en-US', 'en-GB']);
  mainWindow.webContents.on('context-menu', (_event, params) => {
    const menu = new Menu();

    // The spelling part (DD-68, `components/dictionary/contextMenu.ts`): the
    // suggestions, Electron's own **Add to spelling dictionary**, and **Add to
    // Biorouter dictionary…**, which sends `{text, x, y}` to this window so the
    // renderer can tell which pane the word was in and open the term dialog.
    // Nothing here writes to the Biorouter dictionary, and no term is copied
    // into the operating system's spellchecker. A window whose status store read
    // managed `dictionary: false` is not offered the Biorouter item.
    const offerBiorouter = isDictionaryOffered(mainWindow.webContents.id);
    for (const entry of spellingMenuEntries(params, offerBiorouter)) {
      switch (entry.kind) {
        case 'replace':
          menu.append(
            new MenuItem({
              label: entry.label,
              click: () => mainWindow.webContents.replaceMisspelling(entry.label),
            })
          );
          break;
        case 'spelling':
          menu.append(
            new MenuItem({
              label: entry.label,
              click: () =>
                mainWindow.webContents.session.addWordToSpellCheckerDictionary(entry.word),
            })
          );
          break;
        case 'biorouter':
          menu.append(
            new MenuItem({
              label: entry.label,
              click: () => {
                if (!mainWindow.isDestroyed()) {
                  mainWindow.webContents.send(DICTIONARY_ADD_TERM_CHANNEL, entry.payload);
                }
              },
            })
          );
          break;
        case 'separator':
          menu.append(new MenuItem({ type: 'separator' }));
          break;
      }
    }
    for (const item of editMenuItems(params)) menu.append(new MenuItem(item));

    if (menu.items.length > 0) {
      menu.popup();
    }
  });

  // Handle new window creation for links.
  //
  // Deny by default. An `allow` here would open a BrowserWindow that inherits
  // this window's webPreferences -- including the preload IPC bridge -- and
  // non-http(s) schemes (`data:`, `blob:`, `about:`) receive no CSP, since the
  // CSP is injected by onHeadersReceived. Agent-authored artifact HTML must
  // never reach such a window.
  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    if (shouldOpenExternalNavigation(url, rendererEntryUrl())) {
      void openExternalBrowserNavigation(mainWindow, url);
    }
    return { action: 'deny' };
  });

  // Handle new-window events (alternative approach for external links)
  // Use type assertion for non-standard Electron event
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  mainWindow.webContents.on('new-window' as any, function (event: any, url: string) {
    event.preventDefault();
    // Unlike setWindowOpenHandler above, this legacy path used to hand any
    // scheme -- including file:// and custom protocols -- to the OS opener.
    if (shouldOpenExternalNavigation(url, rendererEntryUrl())) {
      void openExternalBrowserNavigation(mainWindow, url);
    }
  });

  // Nothing in this app navigates the top frame away from its own origin. A
  // file:// or data: navigation would keep the preload bridge and get no CSP.
  const blockOffOriginNavigation = (event: Electron.Event, url: string) => {
    if (isAppOrigin(url, rendererEntryUrl())) return;
    log.warn('[Main] Blocked off-origin navigation to', url);
    event.preventDefault();
    if (isExternallyOpenableUrl(url)) {
      void openExternalBrowserNavigation(mainWindow, url);
    }
  };
  mainWindow.webContents.on('will-navigate', blockOffOriginNavigation);
  const isArtifactPreviewFrame = trackArtifactPreviewFrames(mainWindow.webContents);
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  mainWindow.webContents.on('will-frame-navigate' as any, (event: any) => {
    if (event.isMainFrame) {
      blockOffOriginNavigation(event, event.url);
      return;
    }
    if (isArtifactPreviewFrame(event.frame) && !isAllowedArtifactFrameNavigation(event.url)) {
      log.warn('[Main] Blocked artifact frame navigation to', event.url);
      event.preventDefault();
    }
  });

  const windowId = mainWindow.id;
  const url = MAIN_WINDOW_VITE_DEV_SERVER_URL
    ? new URL(MAIN_WINDOW_VITE_DEV_SERVER_URL)
    : pathToFileURL(path.join(__dirname, `../renderer/${MAIN_WINDOW_VITE_NAME}/index.html`));

  let appPath = '/';
  const routeMap: Record<string, string> = {
    chat: '/',
    pair: '/pair',
    settings: '/settings',
    sessions: '/sessions',
    schedules: '/schedules',
    workflows: '/workflows',
    permission: '/permission',
    ConfigureProviders: '/configure-providers',
    sharedSession: '/shared-session',
    welcome: '/welcome',
  };

  if (viewType) {
    appPath = routeMap[viewType] || '/';
  }
  if (
    appPath === '/' &&
    (workflowDeeplink !== undefined || workflowId !== undefined || initialMessage)
  ) {
    appPath = '/pair';
  }

  let searchParams = new URLSearchParams();
  if (resumeSessionId) {
    searchParams.set('resumeSessionId', resumeSessionId);
    // A fresh window has no react-router location.state, so the tab title must
    // ride the URL. useChatGroupsUrlSync reads it as the opening tab's title.
    if (windowOptions?.resumeSessionTitle) {
      searchParams.set('resumeSessionTitle', windowOptions.resumeSessionTitle);
    }
    if (appPath === '/') {
      appPath = '/pair';
    }
  }
  // Only add workflowId to URL for the non-deeplink case (saved workflows launched from UI)
  // For deeplinks, the workflow object is passed via appConfig, not URL params
  if (workflowId) {
    searchParams.set('workflowId', workflowId);
    if (appPath === '/') {
      appPath = '/pair';
    }
  }

  // The initial message CANNOT ride the URL: it is delivered as IPC only after
  // the renderer signals react-ready (pendingInitialMessages below). Until that
  // round trip completes the window sits on a bare /pair with zero tabs and no
  // route state, which the empty-pair redirect (issue #38) would read as a
  // stale deep link and bounce Home before the cargo ever arrives. This marker
  // is the synchronous bootstrap flag the redirect can see from the very first
  // render; it disappears when App.tsx's set-initial-message handler navigates
  // to /pair with the real route state.
  if (initialMessage) {
    searchParams.set('initialMessagePending', 'true');
  }

  // Biorouter's react app uses HashRouter, so the path + search params follow a #/
  url.hash = `${appPath}?${searchParams.toString()}`;
  let formattedUrl = formatUrl(url);
  log.info('Opening URL: ', formattedUrl);
  mainWindow.loadURL(formattedUrl);

  // If we have an initial message, store it to send after React is ready
  if (initialMessage) {
    pendingInitialMessages.set(mainWindow.id, initialMessage);
  }

  // Set up local keyboard shortcuts that only work when the window is focused
  mainWindow.webContents.on('before-input-event', (event, input) => {
    // ⌘R reloads; ⌘⌥R is "Rename chat" in the renderer (spec 3.4), so it must pass through.
    if (input.key === 'r' && input.meta && !input.alt) {
      mainWindow.reload();
      event.preventDefault();
    }

    if (input.key === 'i' && input.alt && input.meta) {
      mainWindow.webContents.openDevTools();
      event.preventDefault();
    }
  });

  mainWindow.on('app-command', (e, cmd) => {
    if (cmd === 'browser-backward') {
      mainWindow.webContents.send('mouse-back-button-clicked');
      e.preventDefault();
    }
  });

  // Handle mouse back button (button 3)
  // Use type assertion for non-standard Electron event
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  mainWindow.webContents.on('mouse-up' as any, function (_event: any, mouseButton: number) {
    // MouseButton 3 is the back button.
    if (mouseButton === 3) {
      mainWindow.webContents.send('mouse-back-button-clicked');
    }
  });

  windowMap.set(windowId, mainWindow);
  // Whether this window's daemon is the one this app started, recorded from main's own launch
  // result: a speech model folder on an external backend is on another computer, so Settings'
  // Show in Finder opens nothing there (`dictation:show-models-folder`).
  if (biorouterdResult.managed) localBackendWindows.add(windowId);
  // Recorded here, from main's own `windowWorkingDir`, so the preview allowlist
  // can admit the folder the user chose for THIS chat without ever trusting a
  // renderer to name it.
  windowWorkingDirs.set(windowId, workingDir);

  // ── Tab tear-off: keep the strip-band registry's view of this window honest.
  //
  // Z-ORDER HAS NO SOURCE IN ELECTRON (design D3). There is no z-order query and
  // `getAllWindows()` order is not documented as one, so focus recency stands in
  // for it — which only works if something actually raises. Without these five
  // listeners the "topmost window wins" rule silently degrades to REGISTRATION
  // order, and is wrong the first time a user clicks between two windows.
  //
  // `hidden` is the other half: a minimised or hidden window is neither a merge
  // target nor an OCCLUDER, so it must not shadow a visible window behind it.
  // Window MOVES need no listener here — see refreshRegisteredContentBounds.
  mainWindow.on('focus', () => stripBandRegistry.raise(windowId));
  mainWindow.on('show', () => {
    stripBandRegistry.setHidden(windowId, false);
    stripBandRegistry.raise(windowId);
  });
  mainWindow.on('restore', () => {
    stripBandRegistry.setHidden(windowId, false);
    stripBandRegistry.raise(windowId);
  });
  mainWindow.on('hide', () => stripBandRegistry.setHidden(windowId, true));
  mainWindow.on('minimize', () => stripBandRegistry.setHidden(windowId, true));

  // `closed` is not enough on its own: a reload or a renderer crash keeps the
  // window and kills the drag. See registerTabDragOwnerTeardown.
  registerTabDragOwnerTeardown(mainWindow, windowId);
  registerEmbeddedBrowserOwnerTeardown(mainWindow);
  registerPanelFilesOwner(mainWindow, windowId);

  // Handle window closure
  mainWindow.on('closed', () => {
    windowMap.delete(windowId);
    anywhereSettingsReadyWindows.delete(windowId);
    anywhereSettingsPendingNavigation.delete(windowId);
    managedAppPreviewBackends.delete(windowId);
    windowWorkingDirs.delete(windowId);
    localBackendWindows.delete(windowId);
    // A closed window stops being a merge target on the very next pointermove
    // (design §6), and cannot be left holding a caret nobody will clear.
    forgetWindowFromTabDrag(windowId, 'window closed');

    // Embedded browser views are children of this window's contentView, not of
    // the React tree, so nothing in the renderer unmounts them.
    destroyEmbeddedBrowsersForWindow(mainWindow);

    // Clean up pending initial message
    pendingInitialMessages.delete(windowId);

    if (windowPowerSaveBlockers.has(windowId)) {
      const blockerId = windowPowerSaveBlockers.get(windowId)!;
      try {
        powerSaveBlocker.stop(blockerId);
        console.log(
          `[Main] Stopped power save blocker ${blockerId} for closing window ${windowId}`
        );
      } catch (error) {
        console.error(
          `[Main] Failed to stop power save blocker ${blockerId} for window ${windowId}:`,
          error
        );
      }
      windowPowerSaveBlockers.delete(windowId);
    }

    // Kill this window's backend only if no other window still shares it.
    releaseBackend(windowId);
  });
  return mainWindow;
};

/**
 * Open a diverged (branched) session in a NEW, focused window, leaving every
 * existing window exactly in place. Backs the `biorouter://diverge` deeplink
 * (CLI/TUI `/diverge`) and mirrors the in-app Diverge button. The new window is
 * offset from the focused one so the user can see it's a distinct, second
 * window rather than a silent in-place clone.
 */
async function openDivergedWindow(parsedUrl: URL): Promise<void> {
  const sessionId = parsedUrl.searchParams.get('session_id') || undefined;
  if (!sessionId) {
    log.error('[Main] diverge deeplink missing session_id:', parsedUrl.toString());
    return;
  }
  const recentDirs = loadRecentDirs();
  const dir =
    parsedUrl.searchParams.get('dir') ||
    (recentDirs.length > 0 ? recentDirs[0] : undefined) ||
    undefined;

  await openDivergedChatWindow(sessionId, dir);
}

function branchWindowBounds(anchor?: BrowserWindow | null): Rectangle | undefined {
  if (!anchor || anchor.isDestroyed()) return undefined;

  const anchorBounds = anchor.getBounds();
  const display = screen.getDisplayMatching(anchorBounds);
  const workArea = display.workArea;
  const width = Math.min(anchorBounds.width, workArea.width);
  const height = Math.min(anchorBounds.height, workArea.height);
  let x = anchorBounds.x + 40;
  let y = anchorBounds.y + 40;

  if (x + width > workArea.x + workArea.width) {
    x = Math.max(workArea.x, anchorBounds.x - 40);
  }
  if (y + height > workArea.y + workArea.height) {
    y = Math.max(workArea.y, anchorBounds.y - 40);
  }

  return { x, y, width, height };
}

async function openDivergedChatWindow(
  sessionId: string,
  dir?: string,
  sourceWindow?: BrowserWindow | null,
  title?: string
): Promise<void> {
  const anchor = BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0];
  const bounds = branchWindowBounds(sourceWindow ?? anchor);
  const win = await createChat(
    app,
    undefined,
    dir,
    undefined,
    sessionId,
    'pair',
    undefined,
    undefined,
    undefined,
    undefined,
    {
      ...(bounds ? { initialBounds: bounds, show: false, manageWindowState: false } : {}),
      ...(title ? { resumeSessionTitle: title } : {}),
    }
  );
  if (win) {
    win.show();
    win.focus();
    win.moveTop();
  }
}

// ═══════════════════════════════════════════════════════════════════════════
// TAB TEAR-OFF AND MERGE — the main-process half of the gesture (Phase 3).
//
// docs/design/astryx-adoption/tab-tear-off-and-merge.md. The pure geometry is
// `windowDrag.ts`; everything here is the Electron it needs plus the ownership
// rules it cannot express. Main is in this at all for one reason: while the
// mouse button is held, the OS delivers every pointer event to the SOURCE
// window. The window being dragged over receives nothing (measured in Phase 0
// with real OS input), so it cannot hit-test itself, and `getBounds()` has no
// renderer equivalent. Main is the only party that can answer "which window is
// under this point".
// ═══════════════════════════════════════════════════════════════════════════

const stripBandRegistry = new StripBandRegistry();

/** Built lazily: Electron's `screen` module is only usable after `app` is ready. */
let cachedScreenGeometry: ScreenGeometry | null = null;
function tabDragGeometry(): ScreenGeometry {
  if (!cachedScreenGeometry) cachedScreenGeometry = electronScreenGeometry(screen);
  return cachedScreenGeometry;
}

/**
 * Who is showing a merge caret, who is holding the pointer, and which merges are
 * still unanswered. The rules live in `windowDrag.ts` where they can be tested;
 * this supplies the Electron they need and nothing else.
 */
const tabDragBroker = new TabDragBroker({
  resolveWindow: (windowId) => {
    const win = windowMap.get(windowId);
    if (!win) return null;
    return {
      webContentsId: win.isDestroyed() ? -1 : win.webContents.id,
      isAlive: () => !win.isDestroyed(),
      send: (channel, payload) => {
        if (!win.isDestroyed()) win.webContents.send(channel, payload);
      },
    };
  },
});

/**
 * THE GHOST THAT FOLLOWS THE CURSOR ONTO THE DESKTOP (issue #75, design Phase 4b).
 *
 * The rules — placement, markup, lifecycle — are in `dragGhostWindow.ts`, which
 * imports no Electron so they can be tested. This is only the Electron they
 * need: read the source window's DOM ghost, build one window, tell the source
 * renderer to hide its own `<div>` ghost while ours is up.
 *
 * THE WINDOW RECIPE IS THE LAUNCHER'S, MINUS THE PARTS THAT WOULD END THE
 * GESTURE. `createLauncher` below is already frameless, darwin-transparent,
 * always-on-top and off the taskbar, which is most of what is wanted. Three
 * differences, and each is load-bearing:
 *
 *   - `focusable: false` + `setIgnoreMouseEvents(true)` + `showInactive()`. The
 *     source window holds the pointer capture that IS the drag; raising or
 *     focusing any window drops it and the gesture dies in mid-air. The launcher
 *     wants focus (it destroys itself on blur); this must never take it.
 *   - NO `vibrancy`. The design flags it as a hazard, and a 30px chip does not
 *     want a blurred backdrop of whatever it is flying over.
 *   - `hasShadow: false`. The window is bigger than the chip (transparent slack
 *     for the outline and the CSS shadow), so a NATIVE shadow would trace that
 *     larger rectangle and draw a box around a ghost that has no box.
 */
async function createDragGhostWindow(
  bounds: DragRect,
  spec: GhostSpec
): Promise<GhostWindowHandle | null> {
  const transparent = process.platform === 'darwin';
  const ghost = new BrowserWindow({
    x: bounds.x,
    y: bounds.y,
    width: bounds.width,
    height: bounds.height,
    show: false,
    frame: false,
    transparent,
    backgroundColor: transparent ? '#00000000' : spec.style.background,
    hasShadow: false,
    focusable: false,
    skipTaskbar: true,
    alwaysOnTop: true,
    resizable: false,
    movable: false,
    minimizable: false,
    maximizable: false,
    fullscreenable: false,
    acceptFirstMouse: false,
    webPreferences: {
      // NO PRELOAD, no node, no app bundle. The page is a static chip; giving it
      // the app's preload would put every IPC door this process exposes behind a
      // window created inside a pointer gesture, for a document that has nothing
      // to say.
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
      devTools: false,
      spellcheck: false,
    },
  });
  // Click-through: the cursor is mid-drag and every event belongs to the source
  // window. A ghost that swallowed one would end the gesture under itself.
  ghost.setIgnoreMouseEvents(true);
  // Above the source window AND above other apps' windows — the ghost is drawn
  // over the desktop the user is dragging across, not over ours alone.
  ghost.setAlwaysOnTop(true, 'screen-saver');

  // Attached BEFORE the load: `ready-to-show` can fire while `loadURL`'s promise
  // is still settling, and a listener added afterwards would wait for an event
  // that has already gone by until the timeout rescued it.
  const painted = new Promise<void>((resolve) => {
    ghost.once('ready-to-show', () => resolve());
    setTimeout(resolve, 250);
  });
  try {
    await ghost.loadURL(ghostWindowDataUrl(ghostWindowHtml(spec, { transparent })));
    await painted;
  } catch (error) {
    log.warn('[tab-drag] ghost window failed to load:', error);
    if (!ghost.isDestroyed()) ghost.destroy();
    return null;
  }
  if (ghost.isDestroyed()) return null;

  return {
    setPosition: (x, y) => {
      if (!ghost.isDestroyed()) ghost.setPosition(x, y, false);
    },
    // showInactive, NEVER show(): `show()` activates, and activation is exactly
    // the focus theft that ends the drag.
    show: () => {
      if (!ghost.isDestroyed()) ghost.showInactive();
    },
    destroy: () => {
      if (!ghost.isDestroyed()) ghost.destroy();
    },
  };
}

const dragGhostWindows = new DragGhostWindowController(
  {
    probeSource: async (sourceWindowId) => {
      const win = windowMap.get(sourceWindowId);
      if (!win || win.isDestroyed()) return null;
      try {
        return await win.webContents.executeJavaScript(GHOST_PROBE_SCRIPT, false);
      } catch (error) {
        // A reloading or dying renderer. The controller falls back to defaults
        // rather than showing nothing.
        log.warn('[tab-drag] ghost probe failed:', error);
        return null;
      }
    },
    createWindow: (_sourceWindowId, bounds, spec) => createDragGhostWindow(bounds, spec),
    notifySource: (sourceWindowId, active) => {
      const win = windowMap.get(sourceWindowId);
      if (!win || win.isDestroyed()) return;
      win.webContents.send('tab-drag:ghost-window', { active });
    },
    onError: (message, error) => log.warn(`[tab-drag] ${message}:`, error),
  },
  { inset: process.platform === 'darwin' ? GHOST_TRANSPARENT_INSET : GHOST_OPAQUE_INSET }
);

/**
 * `tab-drag:commit`'s payload as it arrives — every field still unproven.
 *
 * `point` and `grabOffset` are `unknown` rather than their wire shapes on
 * purpose: they are geometry, and geometry only enters this process through
 * `screenPointFromWire`/`grabOffsetFromWire`. Typing them here would let a
 * future edit reach past the converters again.
 */
interface TabDragCommitRequestWire {
  point?: unknown;
  grabOffset?: unknown;
  tab?: {
    sessionId?: string;
    title?: string;
    userSetName?: boolean;
    cwd?: string;
    workflowId?: string;
  };
  isOnlyTab?: boolean;
}

/** A renderer-supplied band list, made safe to store. */
function sanitizeStripBands(input: unknown): DragRect[] {
  if (!Array.isArray(input)) return [];
  const bands: DragRect[] = [];
  // A split window has at most MAX_GROUPS strips; the cap is a bound on what a
  // compromised renderer can make main hold, not a layout rule.
  for (const raw of input.slice(0, 16)) {
    const band = raw as Partial<DragRect>;
    if (
      typeof band?.x !== 'number' ||
      typeof band?.y !== 'number' ||
      typeof band?.width !== 'number' ||
      typeof band?.height !== 'number'
    ) {
      continue;
    }
    if (![band.x, band.y, band.width, band.height].every(Number.isFinite)) continue;
    bands.push({ x: band.x, y: band.y, width: band.width, height: band.height });
  }
  return bands;
}

/**
 * Re-read every registered window's content rect from the live `BrowserWindow`.
 *
 * Bands are viewport-relative and change only when the layout does, so the
 * renderer re-registers them itself. The CONTENT RECT is different: a window
 * dragged to a new position by its title bar fires no renderer resize at all, so
 * a stored rect goes stale with nothing to invalidate it — and a stale rect
 * means a merge resolved against where a window USED to be. Refreshing on every
 * move costs one `getContentBounds()` per window per pointermove and removes the
 * whole class of staleness, which no amount of renderer-side reporting could.
 */
function refreshRegisteredContentBounds(): void {
  for (const [windowId, win] of windowMap) {
    const entry = stripBandRegistry.get(windowId);
    if (!entry) continue;
    if (win.isDestroyed()) {
      stripBandRegistry.remove(windowId);
      continue;
    }
    // `register` preserves stackOrder and hidden — see its doc comment. This is
    // a measurement update, not a raise.
    stripBandRegistry.register(windowId, {
      contentBounds: win.getContentBounds(),
      bands: entry.bands,
    });
  }
}

/**
 * A window has stopped being able to take part in a drag — it closed, its render
 * process died, or a reload replaced its document.
 *
 * ALL THREE MATTER, and only the first was handled. `tab-drag:end` is sent by
 * the SOURCE renderer's unmount cleanup, and a document swap runs no React
 * effect cleanups at all — so a source that was reloaded (Cmd+R is wired to
 * `mainWindow.reload()` in `createChat`) or crashed never sends it, and the
 * target window it had pointed at kept painting an insertion caret forever. This
 * is the same failure `registerTerminalOwnerTeardown` exists for, and it is
 * fixed the same way.
 */
function forgetWindowFromTabDrag(windowId: number, reason: string): void {
  stripBandRegistry.remove(windowId);
  const wasInDrag =
    tabDragBroker.previewWindow === windowId ||
    tabDragBroker.dragSourceWindow === windowId ||
    tabDragBroker.pendingMergeCount > 0 ||
    dragGhostWindows.sourceWindow === windowId;
  tabDragBroker.forgetWindow(windowId);
  // A ghost window outlives nothing. Its source is the only thing that would
  // ever have told it to go away, so a source that crashed, reloaded or closed
  // would otherwise strand a click-through chip on top of every other app, with
  // no gesture behind it and no way for the user to dismiss it.
  dragGhostWindows.releaseIfSource(windowId, reason);
  if (wasInDrag) log.info(`[tab-drag] released window ${windowId}:`, reason);
}

/**
 * Free a chat window from any in-flight drag once its document goes away.
 *
 * Mirrors `registerTerminalOwnerTeardown` line for line, including the two
 * filters that were each learned from a real bug there: `isSameDocument`,
 * because the app is a hash router and `#/pair -> #/settings` fires this event
 * too; and `isAppOrigin`, because `did-start-navigation` fires before the
 * navigation throttles that cancel an off-origin navigation, so a navigation
 * that never commits would otherwise tear the drag down.
 */
function registerTabDragOwnerTeardown(win: BrowserWindow, windowId: number): void {
  win.webContents.on('did-start-navigation', (details) => {
    if (!details.isMainFrame || details.isSameDocument) return;
    if (!isAppOrigin(details.url, rendererEntryUrl())) return;
    forgetWindowFromTabDrag(windowId, 'document replaced');
  });
  win.webContents.on('render-process-gone', () =>
    forgetWindowFromTabDrag(windowId, 'render process gone')
  );
}

const createLauncher = () => {
  const launcherWindow = new BrowserWindow({
    width: 600,
    height: 80,
    frame: false,
    transparent: process.platform === 'darwin',
    backgroundColor: process.platform === 'darwin' ? '#00000000' : '#ffffff',
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      nodeIntegration: false,
      contextIsolation: true,
      additionalArguments: [JSON.stringify(appConfig)],
      partition: RENDERER_PARTITION,
    },
    skipTaskbar: true,
    alwaysOnTop: true,
    resizable: false,
    movable: true,
    minimizable: false,
    maximizable: false,
    fullscreenable: false,
    hasShadow: true,
    vibrancy: process.platform === 'darwin' ? 'window' : undefined,
  });

  // Center on screen
  const primaryDisplay = screen.getPrimaryDisplay();
  const { width, height } = primaryDisplay.workAreaSize;
  const windowBounds = launcherWindow.getBounds();

  launcherWindow.setPosition(
    Math.round(width / 2 - windowBounds.width / 2),
    Math.round(height / 3 - windowBounds.height / 2)
  );

  // Load launcher window content
  const url = MAIN_WINDOW_VITE_DEV_SERVER_URL
    ? new URL(MAIN_WINDOW_VITE_DEV_SERVER_URL)
    : pathToFileURL(path.join(__dirname, `../renderer/${MAIN_WINDOW_VITE_NAME}/index.html`));

  url.hash = '/launcher';
  launcherWindow.loadURL(formatUrl(url));

  // Destroy window when it loses focus
  launcherWindow.on('blur', () => {
    launcherWindow.destroy();
  });

  // Also destroy on escape key
  launcherWindow.webContents.on('before-input-event', (event, input) => {
    if (input.key === 'Escape') {
      launcherWindow.destroy();
      event.preventDefault();
    }
  });

  return launcherWindow;
};

// Track tray instance
let tray: Tray | null = null;

const destroyTray = () => {
  if (tray) {
    tray.destroy();
    tray = null;
  }
};

const disableTray = () => {
  const settings = loadSettings();
  settings.showMenuBarIcon = false;
  saveSettings(settings);
};

const createTray = () => {
  destroyTray();

  const possiblePaths = [
    path.join(process.resourcesPath, 'images', 'iconTemplate.png'),
    path.join(process.cwd(), 'src', 'images', 'iconTemplate.png'),
    path.join(__dirname, '..', 'images', 'iconTemplate.png'),
    path.join(__dirname, 'images', 'iconTemplate.png'),
    path.join(process.cwd(), 'images', 'iconTemplate.png'),
  ];

  const iconPath = possiblePaths.find((p) => fsSync.existsSync(p));

  if (!iconPath) {
    console.warn('[Main] Tray icon not found. App will continue without system tray.');
    disableTray();
    return;
  }

  try {
    tray = new Tray(iconPath);
    setTrayRef(tray, isChatWindow);
    updateTrayMenu(getUpdateAvailable());

    if (process.platform === 'win32' || process.platform === 'darwin') {
      tray.on('click', showWindow);
    }
    if (process.platform === 'darwin') {
      tray.on('right-click', () => {
        popUpTrayMenu();
      });
    }
  } catch (error) {
    console.error('[Main] Tray creation failed. App will continue without system tray.', error);
    disableTray();
    tray = null;
  }
};

const showWindow = async () => {
  const windows = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow);

  if (windows.length === 0) {
    log.info('No chat window is open, creating a new one...');
    const recentDirs = loadRecentDirs();
    const openDir = recentDirs.length > 0 ? recentDirs[0] : null;
    await createChat(app, undefined, openDir || undefined);
    return;
  }

  windows.forEach((win) => revealFromMenuBar(win, process.platform));
};

const buildRecentFilesMenu = () => {
  const recentDirs = loadRecentDirs();
  return recentDirs.map((dir) => ({
    label: dir,
    click: () => {
      createChat(app, undefined, dir);
    },
  }));
};

const openDirectoryDialog = async (): Promise<OpenDialogReturnValue> => {
  // Get the current working directory from the focused window
  let defaultPath: string | undefined;
  const currentWindow = BrowserWindow.getFocusedWindow();

  if (currentWindow) {
    try {
      const currentWorkingDir = await currentWindow.webContents.executeJavaScript(
        `window.appConfig ? window.appConfig.get('BIOROUTER_WORKING_DIR') : null`
      );

      if (currentWorkingDir && typeof currentWorkingDir === 'string') {
        // Verify the directory exists before using it as default
        try {
          const stats = fsSync.lstatSync(currentWorkingDir);
          if (stats.isDirectory()) {
            defaultPath = currentWorkingDir;
          }
        } catch (error) {
          if (error && typeof error === 'object' && 'code' in error) {
            const fsError = error as { code?: string; message?: string };
            if (
              fsError.code === 'ENOENT' ||
              fsError.code === 'EACCES' ||
              fsError.code === 'EPERM'
            ) {
              console.warn(
                `Current working directory not accessible (${fsError.code}): ${currentWorkingDir}, falling back to home directory`
              );
              defaultPath = os.homedir();
            } else {
              console.warn(
                `Unexpected filesystem error (${fsError.code}) for directory ${currentWorkingDir}:`,
                fsError.message
              );
              defaultPath = os.homedir();
            }
          } else {
            console.warn(`Unexpected error checking directory ${currentWorkingDir}:`, error);
            defaultPath = os.homedir();
          }
        }
      }
    } catch (error) {
      console.warn('Failed to get current working directory from window:', error);
    }
  }

  if (!defaultPath) {
    defaultPath = os.homedir();
  }

  const result = (await dialog.showOpenDialog({
    properties: ['openFile', 'openDirectory', 'createDirectory'],
    defaultPath: defaultPath,
  })) as unknown as OpenDialogReturnValue;

  if (!result.canceled && result.filePaths.length > 0) {
    const selectedPath = result.filePaths[0];

    // If a file was selected, use its parent directory
    let dirToAdd = selectedPath;
    try {
      const stats = fsSync.lstatSync(selectedPath);

      // Reject symlinks for security
      if (stats.isSymbolicLink()) {
        console.warn(`Selected path is a symlink, using parent directory for security`);
        dirToAdd = path.dirname(selectedPath);
      } else if (stats.isFile()) {
        dirToAdd = path.dirname(selectedPath);
      }
    } catch {
      console.warn(`Could not stat selected path, using parent directory`);
      dirToAdd = path.dirname(selectedPath); // Fallback to parent directory
    }

    addRecentDir(dirToAdd);

    let deeplinkData: WorkflowDeeplinkData | undefined = undefined;
    if (windowDeeplinkURL) {
      deeplinkData = parseWorkflowDeeplink(windowDeeplinkURL);
    }
    // Create a new window with the selected directory
    await createChat(
      app,
      undefined,
      dirToAdd,
      undefined,
      undefined,
      undefined,
      deeplinkData?.config,
      undefined,
      undefined,
      deeplinkData?.parameters
    );
  }
  return result;
};

// Global error handler
const handleFatalError = (error: Error) => {
  const windows = BrowserWindow.getAllWindows();
  windows.forEach((win) => {
    win.webContents.send('fatal-error', error.message || 'An unexpected error occurred');
  });
};

function sanitizeErrorForLogging(err: unknown): string {
  const msg = err instanceof Error ? err.message + '\n' + (err.stack || '') : String(err);
  return msg
    .replace(/sk-[a-zA-Z0-9]{20,}/g, 'sk-***')
    .replace(/[Aa]pi[_-]?[Kk]ey[=:]\s*\S+/g, 'api_key=***')
    .replace(/[Bb]earer\s+\S+/g, 'Bearer ***');
}

process.on('uncaughtException', (error) => {
  console.error('Uncaught Exception:', sanitizeErrorForLogging(error));
  handleFatalError(error);
});

process.on('unhandledRejection', (error) => {
  console.error('Unhandled Rejection:', sanitizeErrorForLogging(error));
  handleFatalError(error instanceof Error ? error : new Error(String(error)));
});

ipcMain.on('react-ready', (event) => {
  log.info('React ready event received');

  // Get the window that sent the react-ready event
  const window = BrowserWindow.fromWebContents(event.sender);
  const windowId = window?.id;

  // Send any pending initial message for this window
  if (windowId && pendingInitialMessages.has(windowId)) {
    const initialMessage = pendingInitialMessages.get(windowId)!;
    log.info('Sending pending initial message to window:', initialMessage);
    window.webContents.send('set-initial-message', initialMessage);
    pendingInitialMessages.delete(windowId);
  }

  if (pendingDeepLink && window) {
    log.info('Processing pending deep link:', pendingDeepLink);
    try {
      const parsedUrl = new URL(pendingDeepLink);
      if (parsedUrl.hostname === 'extension') {
        log.info('Sending add-extension IPC to ready window');
        window.webContents.send('add-extension', pendingDeepLink);
      } else if (parsedUrl.hostname === 'sessions') {
        log.info('Sending open-shared-session IPC to ready window');
        window.webContents.send('open-shared-session', pendingDeepLink);
      }
      pendingDeepLink = null;
    } catch (error) {
      log.error('Error processing pending deep link:', error);
      pendingDeepLink = null;
    }
  } else {
    log.info('No pending deep link to process');
  }

  if (pendingBrxtFilePath && window) {
    const filePath = pendingBrxtFilePath;
    pendingBrxtFilePath = null;
    log.info('Sending pending .brxt file to ready window:', filePath);
    window.webContents.send('open-brxt-file', filePath);
  }

  log.info('React ready - window is prepared for deep links');
});

ipcMain.handle('copy-conversation-id', (event, id: unknown) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  writeConversationId(
    {
      isAppWindow:
        !!win && !win.isDestroyed() && windowMap.has(win.id) && win.webContents === event.sender,
      isMainFrame: event.senderFrame === event.sender.mainFrame,
    },
    id,
    (text) => clipboard.writeText(text)
  );
});

ipcMain.handle('copy-selected-text', (event, id: unknown) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  writeSelectedText(
    {
      isAppWindow:
        !!win && !win.isDestroyed() && windowMap.has(win.id) && win.webContents === event.sender,
      isMainFrame: event.senderFrame === event.sender.mainFrame,
    },
    id,
    (text) => clipboard.writeText(text)
  );
});

/**
 * Whether an app-initiated window grow may animate (spec 3.16, Windows). The OS
 * animates it, except when the person turned on Reduce Motion: then the grow is
 * instant and the preview's own entrance (which already honours the setting in
 * the renderer) is the only motion. The main process has no CSS media query to
 * lean on, so it asks the system directly. A failure to ask answers "animate",
 * the behaviour this replaced.
 */
function windowResizeMayAnimate(): boolean {
  try {
    return !systemPreferences.getAnimationSettings().prefersReducedMotion;
  } catch {
    return true;
  }
}

ipcMain.handle('window:ensure-content-width', (event, minWidth: number) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  if (!win || !Number.isFinite(minWidth)) {
    return { expanded: false, width: 0, height: 0 };
  }

  const currentContentBounds = win.getContentBounds();
  if (currentContentBounds.width >= minWidth || win.isMaximized() || win.isFullScreen()) {
    return {
      expanded: false,
      width: currentContentBounds.width,
      height: currentContentBounds.height,
    };
  }

  const windowBounds = win.getBounds();
  const display = screen.getDisplayMatching(windowBounds);
  const maxContentWidth = Math.max(720, display.workArea.width);
  const targetContentWidth = Math.min(Math.ceil(minWidth), maxContentWidth);

  // Grow only, never shrink: the early return above leaves a wide enough
  // window alone.
  const animate = windowResizeMayAnimate();
  win.setContentSize(targetContentWidth, currentContentBounds.height, animate);

  const nextWindowBounds = win.getBounds();
  const maxX = display.workArea.x + display.workArea.width - nextWindowBounds.width;
  const maxY = display.workArea.y + display.workArea.height - nextWindowBounds.height;
  const adjustedX =
    maxX < display.workArea.x
      ? display.workArea.x
      : Math.min(Math.max(nextWindowBounds.x, display.workArea.x), maxX);
  const adjustedY =
    maxY < display.workArea.y
      ? display.workArea.y
      : Math.min(Math.max(nextWindowBounds.y, display.workArea.y), maxY);

  if (adjustedX !== nextWindowBounds.x || adjustedY !== nextWindowBounds.y) {
    win.setBounds({ ...nextWindowBounds, x: adjustedX, y: adjustedY }, animate);
  }

  const nextContentBounds = win.getContentBounds();
  return {
    expanded: nextContentBounds.width > currentContentBounds.width,
    width: nextContentBounds.width,
    height: nextContentBounds.height,
  };
});

// ── The tab band's titlebar gestures ─────────────────────────────────────────
// Drag the empty part of the band to move the window; double-click it to zoom.
//
// ⚠ NOT `-webkit-app-region`, and that is the whole design. The empty area is
// empty because the tabs are not there YET, so a `drag` rect over it has a
// geometry that follows the tab list — and Blink only re-collects app-region
// rects on a paint lifecycle, so until that reaches this process macOS routes
// with the previous set and a just-created tab sits inside a stale drag rect.
// That regression is measured and pinned in
// `components/chatGroups/ChatTabStrip.appRegion.test.tsx`; the renderer half of
// this replacement is `useTabBandWindowGesture.ts`, the rules are in
// `titlebarWindowGesture.ts`.
const windowMoveDrag = new WindowMoveDragController({
  // DIP already, unlike a MouseEvent's `screenX` — so no coordinate crosses the
  // wire and `normalizeToDip` is not in the picture.
  cursorPoint: () => screen.getCursorScreenPoint(),
  schedule: (fn, ms) => setInterval(fn, ms),
  cancelScheduled: (timer) => {
    if (timer) clearInterval(timer as ReturnType<typeof setInterval>);
  },
});

function movableWindowFor(event: Electron.IpcMainEvent): MovableWindow | null {
  const win = BrowserWindow.fromWebContents(event.sender);
  // ONLY CHAT WINDOWS MOVE THIS WAY. Every window that loads `preload.js` can
  // reach this channel — launcher, artifact, app preview — and only a chat
  // window has a tab band to press, so a message from any of the others is a
  // window the gesture has no business moving. `windowMap` is exactly the set
  // `createChat` builds, which is the same membership test
  // `tab-drag:register-bands` uses for the same reason.
  if (!win || win.isDestroyed() || !windowMap.has(win.id)) return null;
  const sender = event.sender;
  return {
    id: win.id,
    // THE RENDERER COUNTS AS PART OF "ALIVE". It is the only thing that can
    // report the button coming up, so a window whose renderer has gone or
    // crashed must stop following the cursor even though the window itself is
    // perfectly healthy.
    isAlive: () => !win.isDestroyed() && !sender.isDestroyed() && !sender.isCrashed(),
    isFullScreen: () => win.isFullScreen(),
    isMaximized: () => win.isMaximized(),
    unmaximize: () => win.unmaximize(),
    getBounds: () => win.getBounds(),
    setPosition: (x, y) => win.setPosition(x, y),
  };
}

ipcMain.on('window:drag-start', (event) => {
  const win = movableWindowFor(event);
  if (!win) return;
  windowMoveDrag.begin(win);
});

ipcMain.on('window:drag-end', (event) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  // Named, so a stale end from a window that is no longer the one being dragged
  // cannot cancel someone else's drag. The renderer sends this from four
  // redundant places on purpose.
  //
  // NO `windowMap` TEST HERE, unlike the two channels above and below, and that
  // is deliberate: this only ever STOPS a drag, `end` ignores an id that is not
  // the one being dragged, and a window outside `windowMap` could never have
  // started one. Gating it would be a way to STRAND a drag, never a way to
  // prevent one — including for a window that leaves the map mid-press.
  windowMoveDrag.end(win?.id);
});

ipcMain.on('window:toggle-zoom', (event) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  // Chat windows only, for the reason spelled out on `movableWindowFor`: a
  // channel that resizes any window that loaded `preload.js` is broader than
  // the one gesture it exists for.
  if (!win || win.isDestroyed() || !windowMap.has(win.id)) return;
  // The press that opened this double-click also opened a drag. Ending it here
  // rather than trusting the renderer's `pointerup` to have landed first means
  // the timer can never be re-positioning the window against bounds that the
  // zoom below has already replaced.
  windowMoveDrag.end(win.id);
  // Leaving full screen belongs to the green button and to the menu, never to a
  // double-click on the titlebar — matching every other macOS window.
  if (win.isFullScreen()) return;

  let macPreference: string | null = null;
  if (process.platform === 'darwin') {
    try {
      // Desktop & Dock → "Double-click a window's title bar to". Unset by
      // default, and unset means Zoom.
      macPreference = systemPreferences.getUserDefault(
        'AppleActionOnDoubleClick',
        'string'
      ) as string;
    } catch {
      macPreference = null;
    }
  }

  const action = doubleClickWindowAction(process.platform, macPreference);
  if (action === 'none') return;
  if (action === 'minimize') {
    win.minimize();
    return;
  }
  if (win.isMaximized()) win.unmaximize();
  else win.maximize();
});

/**
 * Ask the person, over `window`, to copy app `appId`'s one-time link for a default browser that
 * cannot read a launch page, and put it on the clipboard on a yes (`openAppInSystemBrowser`).
 */
const appLinkToCopy = (window: BrowserWindow, appId: string) => ({
  confirm: async () => {
    if (window.isDestroyed()) return false;
    const { response } = await dialog.showMessageBox(window, {
      type: 'info',
      buttons: ['Cancel', 'Copy link'],
      defaultId: 1,
      cancelId: 0,
      noLink: true,
      message: `Copy a link to open “${appId}”?`,
      detail:
        'Your default browser is a snap, and its sandbox cannot read the page Biorouter uses to ' +
        'open applications in it. Copy a link instead, and paste it into the browser’s address bar. ' +
        'It works once, within five minutes.',
    });
    return response === 1;
  },
  copy: (link: string) => clipboard.writeText(link),
});

/**
 * Open app `appId` in the system browser for `window` (W2-HRD-1). Every way an app is opened in
 * the browser comes here: Applications' "Launch in browser", and an app link the renderer asks
 * `open-external` to open.
 *
 * The one-time launch link is minted on the daemon this window talks to, with the secret this
 * window's client was created with (`windowDaemons`). For a daemon Biorouter runs, the browser is
 * then sent to that daemon's own listener: for a shared daemon the window talks to a local proxy
 * that refuses a browser, which answered every launch with an empty 403 ("Access to 127.0.0.1 was
 * denied"). The link reaches the browser through a page only this account can read, opened in the
 * default web browser, never on an opener's command line; or, for a browser that cannot read that
 * page, through the clipboard once the person agrees (`appLinkToCopy`). See
 * `utils/appBrowserLaunch`.
 */
const openAppForWindow = async (window: BrowserWindow, appId: unknown): Promise<void> => {
  const daemon = windowDaemons.get(window.id);
  if (!daemon) throw new Error('The local daemon is not available.');
  if (typeof appId !== 'string') throw new Error('That is not an application name.');
  // The listener learned at attach, for a daemon too old to name its own in the launch answer.
  const backend = daemon.result.managed ? await windowAppPreviewBackend(window) : undefined;
  const opener: DefaultBrowserOpener = {
    platform: process.platform,
    applicationForProtocol: (url) => app.getApplicationInfoForProtocol(url),
    run: runFile,
    launch: launchFile,
    openPath: (target) => shell.openPath(target),
  };
  const browser = await findDefaultBrowser(opener);
  await openAppInSystemBrowser({
    baseUrl: daemon.baseUrl,
    appId,
    secretKey: daemon.secretKey,
    daemonListener: daemon.result.managed,
    appOrigin: backend?.appOrigin,
    directory: path.join(app.getPath('userData'), 'app-launch'),
    openPage: (page) => openPageInBrowser(page, browser, opener),
    // A snap browser (stock Ubuntu's Firefox and Chromium) cannot read the launch page, and the
    // handoff "succeeded" while it showed "Access denied". The person takes the link over instead.
    copyLink: browser.kind === 'confined' ? appLinkToCopy(window, appId) : undefined,
  });
};

/**
 * The renderer's "Open in browser" (artifact panel, live preview toolbar, link cards).
 *
 * A link to one of this machine's apps is routed BEFORE the public-site path, which refuses
 * every literal IP and used to drop such a link with nothing but a log line. Such a link is
 * never handed to the browser as it is: the browser holds no access cookie, so the daemon would
 * answer "Open this application from Biorouter", and its port can be one an earlier run of the daemon
 * had. It names the app, which is opened through a fresh launch link (`openAppForWindow`), and
 * the answer says what went wrong, for the renderer to show. Any other URL answers nothing.
 */
ipcMain.handle('open-external', async (event, url: string) => {
  try {
    const window = BrowserWindow.fromWebContents(event.sender);
    if (!window) return undefined;
    const appId = localAppLinkId(url);
    if (appId) {
      try {
        await openAppForWindow(window, appId);
        return { ok: true };
      } catch (error) {
        log.warn('[apps] could not open an app link in the browser:', error);
        return {
          ok: false,
          message:
            error instanceof Error && error.message
              ? error.message
              : 'Could not open the application in your browser.',
        };
      }
    }
    await openExternalBrowserNavigation(window, url);
  } catch (err) {
    console.error('open-external blocked:', err);
  }
  return undefined;
});

// Applications' "Launch in browser" (W2-HRD-1). The renderer names the app and nothing else:
// `openAppForWindow` mints the link here and throws the reason it could not, which
// Applications shows.
ipcMain.handle('apps:open-in-browser', async (event, appId: unknown) => {
  const owner = BrowserWindow.fromWebContents(event.sender);
  if (!owner) throw new Error('The local daemon is not available.');
  await openAppForWindow(owner, appId);
});

ipcMain.handle('directory-chooser', async () => {
  return dialog.showOpenDialog({
    properties: ['openDirectory', 'createDirectory'],
    defaultPath: os.homedir(),
  });
});

// Applications ▸ Export (`utils/appExport.ts`). The folder is picked FIRST and a cancel sends
// nothing; this window's daemon builds the export (with the proof of a person, so a private
// knowledge base the person asked for can travel) and answers a zip, unpacked into
// `<folder>/<app id>` with its launchers executable. A folder already there is replaced only on
// a yes, and moved to the Trash. The renderer never names a path.
ipcMain.handle('apps:export', async (event, appId: unknown, request: unknown) => {
  const owner = BrowserWindow.fromWebContents(event.sender);
  const daemon = owner ? windowDaemons.get(owner.id) : undefined;
  if (!owner || !daemon) return { status: 'failed', message: 'The local daemon is not available.' };
  return exportAppToFolder(appId, request, {
    baseUrl: daemon.baseUrl,
    secretKey: daemon.secretKey,
    // The key this window's daemon was attached with, as its secret is: one read from the
    // settings now could be another daemon's, and every private base asked for would be left
    // out as if no person had asked.
    userActionKey: daemon.userActionKey,
    chooseDirectory: async () => {
      const parent = panelParent(owner);
      const options = { ...EXPORT_PICKER_OPTIONS, defaultPath: app.getPath('desktop') };
      const picked = parent
        ? await dialog.showOpenDialog(parent, options)
        : await dialog.showOpenDialog(options);
      return picked.canceled ? undefined : picked.filePaths[0];
    },
    confirmReplace: async (target) => {
      const parent = panelParent(owner);
      const prompt = replacePrompt(target);
      const answer = parent
        ? await dialog.showMessageBox(parent, prompt)
        : await dialog.showMessageBox(prompt);
      return answer.response === 0;
    },
    trash: (target) => shell.trashItem(target),
  });
});

ipcMain.handle('add-recent-dir', (_event, dir: string) => {
  if (!dir || typeof dir !== 'string') return;
  const normalized = path.resolve(dir);
  if (!path.isAbsolute(normalized)) return;
  addRecentDir(normalized);
});

// Handle scheduling engine settings
ipcMain.handle('get-settings', () => {
  try {
    return loadSettings();
  } catch (error) {
    console.error('Error getting settings:', error);
    return null;
  }
});

ipcMain.handle('save-settings', (_event, settings) => {
  if (typeof settings !== 'object' || settings === null || Array.isArray(settings)) {
    console.error('save-settings: invalid settings object received');
    return;
  }
  try {
    saveSettings(settings);
    return true;
  } catch (error) {
    console.error('Error saving settings:', error);
    return false;
  }
});

ipcMain.handle('get-secret-key', (event) => {
  const windowId = BrowserWindow.fromWebContents(event.sender)?.id;
  return attachedDaemonKey(windowDaemons, windowId, 'secretKey', () =>
    getServerSecret(loadSettings())
  );
});

// Issue #56 DR-16. The renderer IS the user's surface, so it is the one holder
// of the raw key besides this process. It attaches it to the three tier-raising
// requests only — never as a default header on every request, which would make
// the proof as ambient as the daemon secret it is meant to be stronger than.
ipcMain.handle('get-user-action-key', (event) => {
  const windowId = BrowserWindow.fromWebContents(event.sender)?.id;
  return attachedDaemonKey(windowDaemons, windowId, 'userActionKey', () =>
    getUserActionKey(loadSettings())
  );
});

ipcMain.handle('get-biorouterd-host-port', async (event) => {
  const windowId = BrowserWindow.fromWebContents(event.sender)?.id;
  if (!windowId) {
    return null;
  }
  const client = biorouterdClients.get(windowId);
  if (!client) {
    return null;
  }
  return client.getConfig().baseUrl || null;
});

/**
 * Main's one-write-per-change rule for a chat's change to a main-owned setting
 * (`settings/mainSettingChanges.ts`): every window applies it with the change id and main carries
 * it out once, recording it only after the write succeeded.
 */
const settingChanges = new SettingChangeLedger();

// Handle menu bar icon visibility
ipcMain.handle('set-menu-bar-icon', async (_event, show: boolean, changeId?: unknown) =>
  settingChanges.once(
    'set-menu-bar-icon',
    changeId,
    show,
    () => setMenuBarIconNow(show),
    (ok) => ok === true,
    () => true
  )
);

function setMenuBarIconNow(show: boolean): boolean {
  try {
    const settings = loadSettings();
    settings.showMenuBarIcon = show;
    saveSettings(settings);

    if (show) {
      createTray();
    } else {
      destroyTray();
    }
    return true;
  } catch (error) {
    console.error('Error setting menu bar icon:', error);
    return false;
  }
}

ipcMain.handle('get-menu-bar-icon-state', () => {
  try {
    const settings = loadSettings();
    return settings.showMenuBarIcon ?? true;
  } catch (error) {
    console.error('Error getting menu bar icon state:', error);
    return true;
  }
});

// Handle dock icon visibility (macOS only)
ipcMain.handle('set-dock-icon', async (_event, show: boolean, changeId?: unknown) =>
  settingChanges.once(
    'set-dock-icon',
    changeId,
    show,
    () => setDockIconNow(show),
    (ok) => ok === true,
    () => true
  )
);

function setDockIconNow(show: boolean): boolean {
  try {
    if (process.platform !== 'darwin') return false;

    const settings = loadSettings();
    settings.showDockIcon = show;
    saveSettings(settings);

    if (show) {
      app.dock?.show();
    } else {
      // Only hide the dock if we have a menu bar icon to maintain accessibility
      if (settings.showMenuBarIcon) {
        app.dock?.hide();
        setTimeout(() => {
          focusWindow();
        }, 50);
      }
    }
    return true;
  } catch (error) {
    console.error('Error setting dock icon:', error);
    return false;
  }
}

ipcMain.handle('get-dock-icon-state', () => {
  try {
    if (process.platform !== 'darwin') return true;
    const settings = loadSettings();
    return settings.showDockIcon ?? true;
  } catch (error) {
    console.error('Error getting dock icon state:', error);
    return true;
  }
});

ipcMain.handle('open-copilot-permission-settings', async (event, permission: unknown) => {
  const owner = BrowserWindow.fromWebContents(event.sender);
  if (!owner || owner.isDestroyed() || event.senderFrame !== event.sender.mainFrame) {
    throw new Error('Open permission settings from the Biorouter desktop window.');
  }
  const url = copilotPermissionSettings.urlForWindow(owner, process.platform, permission);
  await shell.openExternal(url);
});

// ── Dictation (DD-65) ───────────────────────────────────────────────────────
// The renderer is the only desktop process that records. These answer only a
// Biorouter window's main frame: no artifact or preview frame may ask about, or
// open, the microphone settings.
function isDictationSender(event: Electron.IpcMainInvokeEvent | Electron.IpcMainEvent): boolean {
  const win = BrowserWindow.fromWebContents(event.sender);
  return (
    !!win &&
    !win.isDestroyed() &&
    windowMap.has(win.id) &&
    win.webContents === event.sender &&
    event.senderFrame === event.sender.mainFrame
  );
}

// The dictation test seams (DESIGN 3.12), read once and only in an unpackaged app: the fn trace,
// a file in place of the clipboard, and the insert log. `dictationTestSeams` answers "none" for a
// packaged app whatever its environment holds, and main spells none of the variables itself.
const dictationSeams = dictationTestSeams(app, process.env, path.isAbsolute);
// A run that names a test pasteboard for the insertion helper (unpackaged only) is a live test:
// the helper posts no paste then, and the copy paths write no clipboard unless the clipboard
// seam names a file (`anywhereClipboard`).
const insertTestPasteboard = namesTextInsertTestPasteboard(app);

/**
 * A preview a dictation inserts into. `anyView` is fn's route (DESIGN 4.1): the focused managed
 * app preview or in-app browser tab, always with public terms. Without it, the app preview's own
 * **Dictate into this application** button, which only a managed app preview shows.
 */
type AnywherePreviewTarget = { owner: BrowserWindow; viewId: string; anyView?: boolean };

let anywhereCaptureWindow: BrowserWindow | null = null;
let anywhereReviewWindow: BrowserWindow | null = null;
let anywhereCaptureReady = false;
let anywherePendingStart: {
  source: AnywhereSource;
  privateConfirmed: boolean;
  generation: number;
  pressedAtEpochMs: number;
  awaitingRemoteConsent: boolean;
  settingsRevision: number;
  /** Where the text goes, for the dictation history; settled before the page gets its start. */
  surface: AnywhereSurface;
} | null = null;
/**
 * A stop that came while this generation was still arming and its start had not reached the
 * capture page (fn released early): the start goes out with a stop right behind it, so what the
 * microphone hears is transcribed rather than dropped.
 */
let anywhereStopWhenStarted: number | null = null;
let anywhereGeneration = 0;
let externalPaste: AbortController | null = null;
let anywhereCaptureOpening: Promise<BrowserWindow | null> | null = null;
let anywhereReviewOpening: Promise<BrowserWindow | null> | null = null;
let anywhereCaptureIdleTimer: ReturnType<typeof setTimeout> | null = null;
let anywhereCaptureBlocker: number | null = null;
let anywhereStartSentGeneration: number | null = null;
let anywhereState = INITIAL_ANYWHERE_STATE;
let anywhereSettings = DEFAULT_ANYWHERE_SETTINGS;
let anywhereShortcut: string | null = null;
let anywhereSettingsRevision = 0;
let anywhereOffRequested = false;
let anywhereSettingsSaveFailed = false;
let anywhereSettingsQueue: Promise<void> = Promise.resolve();
let anywhereSettingsNavigationIntent = 0;
let anywhereSettingsOpening: Promise<BrowserWindow | null> | null = null;
const anywhereSettingsReadyWindows = new Set<number>();
const anywhereSettingsPendingNavigation = new Map<number, number>();
let anywhereReviewText: string | null = null;
let anywhereReviewExpiresAt: number | null = null;
let anywhereReviewRevision = 0;
let anywhereReviewMessage = '';
let anywhereReviewPrivateChoice: ((include: boolean | null) => void) | null = null;
let anywhereReviewTimer: ReturnType<typeof setTimeout> | null = null;
let anywherePreviewTarget: EmbeddedDictationTarget | null = null;
let anywhereGuestCancellation: Promise<boolean> | null = null;
let anywhereGuestDelivery: { target: EmbeddedDictationTarget; held: LastDictation } | null = null;
let anywhereFinishedGeneration: number | null = null;
// A failed tray or shortcut dictation whose recording the capture page keeps for **Retry**
// (owner decision, 2026-11-13; `keepsFailedRecording`), as the composer keeps one. Main owns the
// hold: it ends at `HELD_FOR_RETRY_MS`, when Retry runs, when the card closes or shows something
// else, when a new dictation starts and when the switch turns off, and then the page drops the
// audio (`drop`). The capture window stays open while it lasts, since closing it loses the audio.
let anywhereHeld: {
  generation: number;
  source: AnywhereSource;
  expiresAt: number;
  timer: ReturnType<typeof setTimeout>;
} | null = null;
// Whether the card's current sentence is the failure the held recording belongs to.
let anywhereReviewRetry = false;
// **Copy last dictation** (F10, F15, DD-102): the last text Biorouter typed into another app, or a
// review card's that a new start closed, for what is left of five minutes. In main's memory only;
// only the tray item's click writes it to the clipboard (`copyLastDictation`).
let lastDictation: LastDictation | null = null;
let lastDictationTimer: ReturnType<typeof setTimeout> | null = null;

function anywhereStorePath(): string {
  return path.join(biorouterConfigDir(), 'dictation', 'anywhere.json');
}

async function readAnywhereSettings() {
  try {
    anywhereSettings = parseAnywhereSettings(
      JSON.parse(await fs.readFile(anywhereStorePath(), 'utf8'))
    );
  } catch {
    anywhereSettings = DEFAULT_ANYWHERE_SETTINGS;
  }
  return anywhereSettings;
}

async function writeAnywhereSettings(settings: typeof DEFAULT_ANYWHERE_SETTINGS) {
  const filename = anywhereStorePath();
  await fs.mkdir(path.dirname(filename), { recursive: true, mode: 0o700 });
  const temporary = `${filename}.${process.pid}.tmp`;
  await fs.writeFile(temporary, JSON.stringify(settings), { mode: 0o600 });
  await fs.rename(temporary, filename);
  anywhereSettings = settings;
  anywhereSettingsSaveFailed = false;
}

function anywhereSnapshot() {
  const laptopPolicy = laptopDictationPolicy();
  return {
    ...anywhereSettings,
    enabled: anywhereSettings.enabled && !anywhereOffRequested,
    saveFailed: anywhereSettingsSaveFailed,
    captureAllowed: laptopPolicy.enabled && laptopPolicy.capture,
    capturePolicyReason: laptopPolicy.enabled ? 'MSG-POLICY-CAPTURE' : 'MSG-POLICY',
    tray: tray !== null,
    gnomeWayland:
      process.platform === 'linux' &&
      process.env.XDG_CURRENT_DESKTOP?.includes('GNOME') === true &&
      process.env.XDG_SESSION_TYPE === 'wayland',
    shortcutTaken: Boolean(
      !anywhereOffRequested &&
      anywhereSettings.shortcut &&
      anywhereShortcut !== anywhereSettings.shortcut
    ),
  };
}

function clearAnywhereReview() {
  if (anywhereReviewTimer) clearTimeout(anywhereReviewTimer);
  anywhereReviewTimer = null;
  anywhereReviewText = null;
  anywhereReviewExpiresAt = null;
  anywhereReviewRevision += 1;
  if (anywhereReviewWindow && !anywhereReviewWindow.isDestroyed()) {
    anywhereReviewWindow.webContents.send('dictation:anywhere:review', anywhereReviewPayload());
  }
}

function anywhereReviewPayload() {
  return {
    message: anywhereReviewMessage,
    text:
      reviewTextBeforeExpiry(anywhereReviewText, anywhereReviewExpiresAt, Date.now()) ?? undefined,
    expiresAt: anywhereReviewExpiresAt,
    revision: anywhereReviewRevision,
    confirmPrivate: anywhereReviewPrivateChoice !== null,
    retry: anywhereReviewRetry && anywhereHeld !== null,
  };
}

function closeCaptureAfterIdle() {
  if (anywhereCaptureIdleTimer) clearTimeout(anywhereCaptureIdleTimer);
  const win = anywhereCaptureWindow;
  const generation = anywhereGeneration;
  anywhereCaptureIdleTimer = setTimeout(() => {
    if (
      win &&
      win === anywhereCaptureWindow &&
      generation === anywhereGeneration &&
      anywhereAtRest(anywhereState.phase) &&
      anywhereHeld === null &&
      !captureStaysWarm() &&
      !win.isDestroyed()
    )
      win.close();
    anywhereCaptureIdleTimer = null;
  }, 15_000);
}

/**
 * While fn may dictate into other apps the capture window stays open between dictations, so the
 * next hold starts recording at once instead of waiting for the whole page to load.
 */
function captureStaysWarm(): boolean {
  return captureWindowStaysWarm({
    platform: process.platform,
    fnEnabled: fnKeySettings.enabled,
    fnOtherApps: fnKeySettings.otherApps,
    anywhereOn: anywhereSettings.enabled && !anywhereOffRequested,
  });
}

/** Keep a failed recording for **Retry** until `HELD_FOR_RETRY_MS` passes. */
function holdAnywhereRecording(generation: number, source: AnywhereSource, expiresAt: number) {
  dropAnywhereHeld();
  const timer = setTimeout(
    () => {
      if (anywhereHeld?.timer === timer) endAnywhereHold();
    },
    Math.max(0, expiresAt - Date.now())
  );
  anywhereHeld = { generation, source, expiresAt, timer };
}

/** Drop a held recording: the capture page zeroes the audio, and an idle window may close. */
function dropAnywhereHeld(): boolean {
  const held = anywhereHeld;
  if (!held) return false;
  clearTimeout(held.timer);
  anywhereHeld = null;
  if (anywhereCaptureWindow && !anywhereCaptureWindow.isDestroyed())
    anywhereCaptureWindow.webContents.send('dictation:anywhere:capture-command', { type: 'drop' });
  if (anywhereAtRest(anywhereState.phase)) closeCaptureAfterIdle();
  return true;
}

/** The hold ended while the card shows its failure: the sentence stays, without **Retry**. */
function endAnywhereHold() {
  if (!dropAnywhereHeld()) return;
  anywhereReviewRetry = false;
  anywhereReviewRevision += 1;
  if (anywhereReviewWindow && !anywhereReviewWindow.isDestroyed())
    anywhereReviewWindow.webContents.send('dictation:anywhere:review', anywhereReviewPayload());
}

/** Hold `held` for **Copy last dictation** until it expires; it replaces any held before. */
function holdLastDictation(held: LastDictation) {
  clearLastDictation();
  const wait = held.expiresAt - Date.now();
  if (wait <= 0) return;
  lastDictation = held;
  lastDictationTimer = setTimeout(clearLastDictation, wait);
  updateTrayMenu(getUpdateAvailable());
}

/** Let the held text go: at its expiry, at quit, and when Dictate into other apps turns off. */
function clearLastDictation() {
  if (lastDictationTimer) clearTimeout(lastDictationTimer);
  lastDictationTimer = null;
  if (!lastDictation) return;
  lastDictation = null;
  updateTrayMenu(getUpdateAvailable());
}

/**
 * The tray's **Copy last dictation**: the person's click, the one place the held text is written
 * to the clipboard (or its test file). A copy the clipboard did not keep shows on the review card.
 */
function copyLastDictation() {
  const held = lastDictation;
  const text = lastDictationBeforeExpiry(held, Date.now());
  if (!held || text === null) {
    clearLastDictation();
    return;
  }
  if (copyDictationToClipboard(text))
    notifyAnywhere(
      dictationMessage('MSG-CLIPBOARD-COPIED', {
        n: String(wordCount(text)),
        key: anywherePasteKey(),
      })
    );
  else void showAnywhereRecovery(REVIEW_COPY_FAILED, held, () => lastDictation === held);
}

/**
 * A new start from fn or the global shortcut closes the review card (F15), so a card left up never
 * stands between the person and the next dictation: its text, if any, moves to **Copy last
 * dictation** with the time it had left, and a private-terms question it asked is answered "no".
 */
function closeAnywhereReviewForStart() {
  const card = anywhereReviewWindow;
  if (!card || card.isDestroyed() || !card.isVisible()) return;
  const handed = reviewHandOff(anywhereReviewText, anywhereReviewExpiresAt, Date.now());
  if (handed) holdLastDictation(handed);
  const choice = anywhereReviewPrivateChoice;
  anywhereReviewPrivateChoice = null;
  choice?.(null);
  anywhereReviewRetry = false;
  anywhereReviewMessage = '';
  clearAnywhereReview();
  card.hide();
}

function stopAnywherePowerBlocker() {
  if (anywhereCaptureBlocker !== null) powerSaveBlocker.stop(anywhereCaptureBlocker);
  anywhereCaptureBlocker = null;
}

function notifyAnywhere(body: string) {
  new Notification({ title: 'Biorouter', body }).show();
}

/** The paste shortcut the dictation notifications name. */
function anywherePasteKey(): string {
  return process.platform === 'darwin' ? '⌘V' : 'Ctrl+V';
}

/**
 * The clipboard the copy paths write and read back: the system's, or in an unpackaged app the
 * file the clipboard test seam names, or, in a run that names only a test pasteboard, none at all
 * (the review card then holds the text), so a live test never touches the person's.
 */
function anywhereClipboard(): { write: (text: string) => void; read: () => string } {
  const target = anywhereClipboardTarget(dictationSeams, insertTestPasteboard);
  if (target.kind === 'system')
    return { write: (text) => clipboard.writeText(text), read: () => clipboard.readText() };
  if (target.kind === 'none') return { write: () => undefined, read: () => '' };
  const { file } = target;
  return {
    write: (text) => fsSync.writeFileSync(file, text, { mode: 0o600 }),
    read: () => {
      try {
        return fsSync.readFileSync(file, 'utf8');
      } catch {
        return '';
      }
    },
  };
}

/** One line per insertion attempt in the unpackaged insert log; never the text. */
function appendInsertLog(entry: InsertLogEntry): void {
  const file = dictationSeams.insertLog;
  if (file === null) return;
  try {
    fsSync.appendFileSync(file, `${insertLogLine(entry)}\n`, { mode: 0o600 });
  } catch {
    // A test seam never fails a dictation.
  }
}

function registerAnywhereShortcut() {
  if (anywhereShortcut) globalShortcut.unregister(anywhereShortcut);
  anywhereShortcut = null;
  if (anywhereOffRequested || !anywhereSettings.enabled || !anywhereSettings.shortcut) return true;
  if (
    process.platform === 'linux' &&
    process.env.XDG_CURRENT_DESKTOP?.includes('GNOME') &&
    process.env.XDG_SESSION_TYPE === 'wayland'
  )
    return false;
  let registered = false;
  try {
    registered = globalShortcut.register(
      anywhereSettings.shortcut,
      () => void startAnywhere('shortcut', false)
    );
  } catch {
    return false;
  }
  if (registered) anywhereShortcut = anywhereSettings.shortcut;
  return registered;
}

async function anywhereDaemon() {
  const owner = BrowserWindow.getAllWindows().find(
    (win) =>
      windowDaemons.has(win.id) && win !== anywhereCaptureWindow && win !== anywhereReviewWindow
  );
  if (owner) {
    const daemon = windowDaemons.get(owner.id);
    const client = biorouterdClients.get(owner.id);
    if (daemon && client) return { daemon, client, owner };
  }
  const settings = loadSettings();
  const serverSecret = getServerSecret(settings);
  const userActionKey = getUserActionKey(settings);
  const rendererEntry = rendererEntryUrl();
  const result = await getSharedBackend(startBiorouterd, {
    app,
    serverSecret,
    userActionKey,
    dir: app.getPath('home'),
    env: {
      BIOROUTER_PATH_ROOT: process.env.BIOROUTER_PATH_ROOT,
      BIOROUTER_RENDERER_ORIGIN:
        rendererEntry.protocol === 'file:' ? 'file://' : rendererEntry.origin,
    },
    externalBiorouterd: settings.externalBiorouterd,
  });
  const client = createClient(
    createConfig({
      baseUrl: result.baseUrl,
      headers: { 'Content-Type': 'application/json', 'X-Secret-Key': serverSecret },
    })
  );
  return {
    daemon: { baseUrl: result.baseUrl, secretKey: serverSecret, userActionKey, result },
    client,
    owner: null,
  };
}

type AnywhereBackendIdentity = { managed: boolean; url: string | null };

function anywhereBackendIdentity(): AnywhereBackendIdentity | null {
  const owner = BrowserWindow.getAllWindows().find(
    (win) =>
      windowDaemons.has(win.id) && win !== anywhereCaptureWindow && win !== anywhereReviewWindow
  );
  const attached = owner && windowDaemons.get(owner.id);
  if (attached)
    return { managed: attached.result.managed, url: effectiveBackendUrl(attached.baseUrl) };
  const settings = loadSettings();
  const raw = settings.externalBiorouterd?.enabled
    ? settings.externalBiorouterd.url
    : process.env.BIOROUTER_EXTERNAL_BACKEND
      ? externalBackendUrlFromEnv(process.env)
      : null;
  if (raw) {
    const url = effectiveBackendUrl(raw);
    return url ? { managed: false, url } : null;
  }
  return settings.externalBiorouterd?.enabled ? null : { managed: true, url: null };
}

function sameAnywhereBackend(expected: AnywhereBackendIdentity): boolean {
  const actual = anywhereBackendIdentity();
  return actual !== null && actual.managed === expected.managed && actual.url === expected.url;
}

/** Whether `win` was opened on the backend `backend` names, so its streams go there. */
function windowOnAnywhereBackend(win: BrowserWindow, backend: AnywhereBackendIdentity): boolean {
  const daemon = windowDaemons.get(win.id);
  return Boolean(
    daemon &&
    daemon.result.managed === backend.managed &&
    (backend.managed || effectiveBackendUrl(daemon.baseUrl) === backend.url)
  );
}

async function anywhereAvailability(
  expected: AnywhereBackendIdentity
): Promise<'ready' | 'policy' | 'no-model'> {
  if (!laptopDictationCaptureAllowed()) return 'policy';
  const bound = await anywhereDaemon();
  if (
    !bound ||
    bound.daemon.result.managed !== expected.managed ||
    (!expected.managed && effectiveBackendUrl(bound.daemon.baseUrl) !== expected.url)
  )
    return 'policy';
  try {
    const response = await fetch(`${bound.daemon.baseUrl}/dictation/status`, {
      headers: {
        'X-Secret-Key': bound.daemon.secretKey,
        'X-User-Action': bound.daemon.userActionKey,
      },
    });
    if (!response.ok) return 'policy';
    const status = (await response.json()) as {
      policy?: { enabled?: { allowed?: boolean }; capture?: { allowed?: boolean } };
      active_model?: string | null;
      models?: Array<{ id: string; installed: boolean }>;
    };
    if (!status.policy?.enabled?.allowed || !status.policy.capture?.allowed) return 'policy';
    if (
      !status.active_model ||
      !status.models?.some((model) => model.id === status.active_model && model.installed)
    )
      return 'no-model';
    return 'ready';
  } catch {
    return 'policy';
  }
}

async function createAnywhereWindow(
  hash: 'dictation-capture' | 'dictation-review'
): Promise<BrowserWindow | null> {
  const bound = await anywhereDaemon();
  if (!bound) return null;
  const { daemon, client, owner } = bound;
  const hidden = hash === 'dictation-capture';
  const win = new BrowserWindow({
    width: hidden ? 1 : 480,
    height: hidden ? 1 : 300,
    show: false,
    focusable: !hidden,
    skipTaskbar: hidden,
    // The card's canvas before its page paints, in main's appearance (DD-99), so it never shows
    // a white frame in dark mode; `announceThemeAppearance` keeps it current while it is open.
    ...(hidden ? {} : { backgroundColor: windowCanvas(themeAppearanceNow()) }),
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      nodeIntegration: false,
      contextIsolation: true,
      webSecurity: true,
      backgroundThrottling: false,
      session: owner?.webContents.session ?? session.defaultSession,
      additionalArguments: [
        JSON.stringify({
          ...appConfig,
          BIOROUTER_API_HOST: daemon.baseUrl,
          BIOROUTER_LOCAL_BACKEND: daemon.result.managed,
        }),
      ],
    },
  });
  // These two windows show Biorouter's own pages and nothing else, so the main frame that
  // `isDictationCaptureSender` and `isDictationReviewSender` admit is always this app's renderer.
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', (event, target) => {
    if (!isAppOrigin(target, rendererEntryUrl())) event.preventDefault();
  });
  if (hash === 'dictation-capture') anywhereCaptureWindow = win;
  else anywhereReviewWindow = win;
  windowDaemons.set(win.id, daemon);
  biorouterdClients.set(win.id, client);
  if (hidden)
    win.webContents.on('render-process-gone', () => {
      if (!win.isDestroyed()) win.close();
    });
  win.once('closed', () => {
    windowDaemons.delete(win.id);
    biorouterdClients.delete(win.id);
    if (anywhereCaptureWindow === win) {
      anywhereCaptureWindow = null;
      anywhereCaptureReady = false;
      if (anywhereCaptureIdleTimer) clearTimeout(anywhereCaptureIdleTimer);
      anywhereCaptureIdleTimer = null;
      if (
        anywhereState.phase === 'arming' ||
        anywhereState.phase === 'recording' ||
        anywhereState.phase === 'transcribing'
      )
        cancelAnywhere();
      // The held recording went with the page; the card loses **Retry**.
      endAnywhereHold();
    }
    if (anywhereReviewWindow === win) {
      anywhereReviewWindow = null;
      const resolve = anywhereReviewPrivateChoice;
      anywhereReviewPrivateChoice = null;
      resolve?.(null);
      // Closing the card dismisses its **Retry**, so the recording goes too.
      anywhereReviewRetry = false;
      dropAnywhereHeld();
    }
  });
  try {
    const url = rendererEntryUrl();
    url.hash = `/${hash}`;
    await win.loadURL(formatUrl(url));
    return win;
  } catch {
    if (!win.isDestroyed()) win.close();
    return null;
  }
}

/**
 * What main lends `deliverAnywhereTranscript` for one finished dictation: the insertion helper,
 * the clipboard (or its test file), notifications and the review card.
 */
function anywhereDelivery(current: () => boolean): AnywhereDelivery {
  const board = anywhereClipboard();
  const host =
    (anywhereCaptureWindow && windowDaemons.get(anywhereCaptureWindow.id)?.baseUrl) ||
    'this computer';
  return {
    insert: async (pid, text) => {
      if (!textInsertService || !current()) return { ok: false, reason: 'failed' };
      const attempt = new AbortController();
      externalPaste = attempt;
      try {
        return await textInsertService.insert(pid, text, attempt.signal);
      } finally {
        if (externalPaste === attempt) externalPaste = null;
      }
    },
    write: board.write,
    read: board.read,
    notify: notifyAnywhere,
    review: async (message, text) => {
      await showAnywhereRecovery(
        message,
        text ? heldLastDictation(text, Date.now()) : null,
        current
      );
    },
    pasteKey: anywherePasteKey(),
    oldBackendMessage: `The Biorouter service on ${host} is a version without local dictation. Update it to ${app.getVersion()} or later, or turn off Use external server in the desktop app under Settings > Advanced.`,
    log: dictationSeams.insertLog === null ? undefined : appendInsertLog,
  };
}

/**
 * A preview dictation's text into the field that had focus: the app preview's own button inserts
 * into a managed app preview only; fn's route (`anyView`) also into an in-app browser tab. When the
 * field is gone the review card holds the text.
 */
async function insertIntoAnywherePreview(
  target: EmbeddedDictationTarget,
  text: string,
  current: () => boolean
) {
  const delivery = { target, held: heldLastDictation(text, Date.now()) };
  anywhereGuestDelivery = delivery;
  try {
    await deliverPreviewTranscript(text, current, {
      insert: target.insert,
      log: appendInsertLog,
      review: () =>
        showAnywhereRecovery(
          'Biorouter could not confirm the full insertion. Check the field before using the text on this card.',
          delivery.held,
          current
        ),
    });
  } finally {
    if (anywhereGuestDelivery === delivery) anywhereGuestDelivery = null;
  }
}

async function showAnywhereRecovery(
  message: string,
  held: LastDictation | null,
  current: () => boolean
): Promise<void> {
  const shown = await showAnywhereReview(
    message,
    held?.text,
    false,
    false,
    current,
    held?.expiresAt
  ).catch(() => false);
  if (shown || !current()) return;
  if (held && held.expiresAt > Date.now() && tray) {
    holdLastDictation(held);
    notifyAnywhere('The dictation review could not open. Use Copy last dictation in the tray.');
  } else {
    notifyAnywhere('The dictation review could not open.');
  }
}

async function showAnywhereReview(
  message: string,
  text: string | null = null,
  confirmPrivate = false,
  retry = false,
  current: () => boolean = () => true,
  expiresAt = Date.now() + REVIEW_TEXT_MS
): Promise<boolean> {
  if (!current()) return false;
  // **Retry** belongs to the one failure it was shown for: anything else the card shows next
  // takes it away, and with it the held recording, which nothing could then reach.
  anywhereReviewRetry = retry;
  if (!retry) dropAnywhereHeld();
  clearAnywhereReview();
  const openingRevision = anywhereReviewRevision;
  if (!anywhereReviewWindow || anywhereReviewWindow.isDestroyed() || anywhereReviewOpening) {
    anywhereReviewOpening ??= createAnywhereWindow('dictation-review').finally(() => {
      anywhereReviewOpening = null;
    });
    const opened = await anywhereReviewOpening.catch(() => null);
    if (!opened || opened.isDestroyed()) {
      if (confirmPrivate && openingRevision === anywhereReviewRevision) {
        const resolve = anywhereReviewPrivateChoice;
        anywhereReviewPrivateChoice = null;
        resolve?.(null);
      }
      return false;
    }
  }
  if (!current() || openingRevision !== anywhereReviewRevision || (text && expiresAt <= Date.now()))
    return false;
  anywhereReviewText = text;
  anywhereReviewExpiresAt = text ? expiresAt : null;
  anywhereReviewMessage = message;
  anywhereReviewRevision += 1;
  if (!confirmPrivate) anywhereReviewPrivateChoice = null;
  if (text) anywhereReviewTimer = setTimeout(clearAnywhereReview, expiresAt - Date.now());
  anywhereReviewWindow?.show();
  anywhereReviewWindow?.focus();
  anywhereReviewWindow?.webContents.send('dictation:anywhere:review', anywhereReviewPayload());
  return true;
}

async function promptAnywherePrivateTerms(): Promise<boolean | null> {
  const message =
    "Your private dictionary terms may appear in this text, and Biorouter cannot keep them away from public models or from other institutions' models once you paste or post it. Include them?";
  return await new Promise<boolean | null>((resolve) => {
    anywhereReviewPrivateChoice = resolve;
    void showAnywhereReview(message, null, true);
  });
}

function deliverPendingAnywhereSettings(win: BrowserWindow) {
  const request = anywhereSettingsPendingNavigation.get(win.id);
  if (request === undefined) return;
  if (
    !deliverSettingsWhenReady(
      request,
      anywhereSettingsNavigationIntent,
      anywhereSettingsReadyWindows.has(win.id),
      windowMap.get(win.id) === win && !win.isDestroyed()
    )
  )
    return;
  anywhereSettingsPendingNavigation.delete(win.id);
  win.webContents.send('set-view', 'models', 'dictation');
}

async function openAnywhereSettings() {
  const request = ++anywhereSettingsNavigationIntent;
  let win = BrowserWindow.getAllWindows().find((candidate) => windowMap.has(candidate.id));
  if (!win) {
    anywhereSettingsOpening ??= createNewWindow(app).finally(() => {
      anywhereSettingsOpening = null;
    });
    win = (await anywhereSettingsOpening.catch(() => null)) ?? undefined;
  }
  if (!win || win.isDestroyed() || request !== anywhereSettingsNavigationIntent) return;
  win.show();
  win.focus();
  anywhereSettingsPendingNavigation.set(win.id, request);
  deliverPendingAnywhereSettings(win);
}

ipcMain.on('dictation:anywhere:settings-ready', (event) => {
  if (!isDictationSender(event)) return;
  const win = BrowserWindow.fromWebContents(event.sender);
  if (!win) return;
  anywhereSettingsReadyWindows.add(win.id);
  deliverPendingAnywhereSettings(win);
});

/** Hidden capture shares its app session with the owner. A consent key contains only a digest. */
const anywhereRemoteAcknowledged = new Set<string>();

async function anywhereViewerHasAcknowledged(
  win: BrowserWindow,
  keyValue: string
): Promise<boolean> {
  const storageKey = JSON.stringify('biorouter:dictation-viewer');
  const value = JSON.stringify(keyValue);
  const script = `(() => { try {
    const viewer = JSON.parse(localStorage.getItem(${storageKey}) || '{}');
    return Array.isArray(viewer.ackHosts) && viewer.ackHosts.includes(${value});
  } catch { return false; } })()`;
  try {
    return (await win.webContents.executeJavaScript(script, true)) === true;
  } catch {
    return false;
  }
}

async function acknowledgeAnywhereViewer(win: BrowserWindow, keyValue: string): Promise<void> {
  const storageKey = JSON.stringify('biorouter:dictation-viewer');
  const value = JSON.stringify(keyValue);
  const script = `(() => { try {
    const viewer = JSON.parse(localStorage.getItem(${storageKey}) || '{}');
    const previous = Array.isArray(viewer.ackHosts)
      ? viewer.ackHosts.filter((item) => typeof item === 'string' && item !== ${value} && !item.includes('?') && !item.includes('@')) : [];
    localStorage.setItem(${storageKey}, JSON.stringify({ ...viewer, ackHosts: [...previous, ${value}].slice(-64) }));
  } catch { /* A later recording asks again when storage is unavailable. */ } })()`;
  try {
    await win.webContents.executeJavaScript(script, true);
  } catch {
    // The confirmed recording may proceed; a later recording asks again.
  }
}

async function confirmAnywhereRemote(
  backend: AnywhereBackendIdentity,
  stillCurrent: () => boolean,
  requestConsent: () => boolean
): Promise<string | null> {
  if (backend.managed) return '';
  if (!backend.url) return null;
  const address = new URL(backend.url);
  const remoteHttp = remoteHttpBackendUrl(backend.url);
  const kind = remoteHttp ? 'http' : 'disclosure';
  const digest = crypto.createHash('sha256').update(backend.url).digest('hex');
  const keyValue = `remote-${kind}:sha256:${digest}`;
  if (anywhereRemoteAcknowledged.has(keyValue)) return keyValue;
  const viewer = BrowserWindow.getAllWindows().find((candidate) => {
    if (
      candidate.isDestroyed() ||
      (candidate !== anywhereCaptureWindow && !windowMap.has(candidate.id))
    )
      return false;
    const bound = windowDaemons.get(candidate.id);
    return (
      bound?.result.managed === backend.managed &&
      (backend.managed || effectiveBackendUrl(bound.baseUrl) === backend.url)
    );
  });
  if (viewer && (await anywhereViewerHasAcknowledged(viewer, keyValue))) {
    if (!stillCurrent() || !sameAnywhereBackend(backend) || !laptopDictationCaptureAllowed())
      return null;
    anywhereRemoteAcknowledged.add(keyValue);
    return keyValue;
  }
  if (!stillCurrent() || !sameAnywhereBackend(backend) || !laptopDictationCaptureAllowed())
    return null;
  if (!requestConsent()) return null;
  const options = {
    type: 'warning' as const,
    message: dictationMessage('MSG-DISCLOSE-REMOTE', { host: address.host }),
    detail: remoteHttp ? dictationMessage('MSG-REMOTE-HTTP', { host: remoteHttp.host }) : undefined,
    buttons: ['Continue', 'Cancel'],
    defaultId: 1,
    cancelId: 1,
  };
  const parent = BrowserWindow.getAllWindows().find(
    (candidate) => windowMap.has(candidate.id) && candidate.isVisible() && !candidate.isDestroyed()
  );
  try {
    const answer = parent
      ? await dialog.showMessageBox(parent, options)
      : await dialog.showMessageBox(options);
    if (
      answer.response !== 0 ||
      !stillCurrent() ||
      !sameAnywhereBackend(backend) ||
      !laptopDictationCaptureAllowed()
    )
      return null;
    anywhereRemoteAcknowledged.add(keyValue);
    return keyValue;
  } catch {
    return null;
  }
}

// Dictate into other apps governs the tray item and the global shortcut only. Dictate into
// this app starts whether or not it is on (owner decision, 2026-11-10), and the tray's Stop
// and copy still ends a preview dictation while the switch is off.
async function startAnywhere(
  source: AnywhereSource,
  privateConfirmed: boolean,
  preview?: AnywherePreviewTarget,
  /** fn down began this start: while it answers true for its generation, a refusal is silent. */
  quiet?: (generation: number) => boolean
) {
  if (anywhereGuestCancellation || textInsertService?.cancellingPaste()) return false;
  const switchOn = anywhereSettings.enabled && !anywhereOffRequested;
  if (source === 'shortcut' && !switchOn) return false;
  const pressedAtEpochMs = performance.timeOrigin + performance.now();
  // The global shortcut and fn's preview route carry public dictionary terms only.
  if (source === 'shortcut' || preview?.anyView) privateConfirmed = false;
  const settings = loadSettings();
  if (
    privateConfirmed &&
    (settings.externalBiorouterd?.enabled || process.env.BIOROUTER_EXTERNAL_BACKEND) &&
    !getUserActionKey(settings)
  )
    return false;
  if (source === 'tray' && !tray) {
    await showAnywhereReview(
      "Biorouter's menu bar icon is off, so Dictate to clipboard is not in its menu. Choose a shortcut below, or turn on Show in menu bar in Settings > On this Mac."
    );
    return false;
  }
  if (anywhereState.phase === 'arming') {
    cancelAnywhere();
    return true;
  }
  if (anywhereState.phase === 'recording') {
    anywhereState = nextAnywhereState(anywhereState, { type: 'stop' });
    anywhereCaptureWindow?.webContents.send('dictation:anywhere:capture-command', { type: 'stop' });
    updateTrayMenu(getUpdateAvailable());
    return true;
  }
  // The last dictation still transcribes: this one waits, one deep, and `beginQueuedAnywhere`
  // starts it the moment that transcript arrives (F13). Its paste then waits in the helper's own
  // queue behind the last one's, which puts the clipboard back first.
  if (queuesAnywhereStart(anywhereState.phase, source, switchOn, anywhereState.queued)) {
    if (!laptopDictationCaptureAllowed()) return false;
    anywhereState = nextAnywhereState(anywhereState, { type: 'start', source, privateConfirmed });
    updateTrayMenu(getUpdateAvailable());
    return true;
  }
  if (!canStartAnywhere(anywhereState.phase, source, switchOn) || !laptopDictationCaptureAllowed())
    return false;
  const generation = ++anywhereGeneration;
  const previewAsked = preview
    ? captureEmbeddedDictationTarget(
        preview.owner,
        preview.viewId,
        preview.anyView ? 'fn' : 'toolbar'
      )
    : null;
  const settingsRevision = anywhereSettingsRevision;
  anywhereState = nextAnywhereState(anywhereState, { type: 'start', source, privateConfirmed });
  // A new dictation ends the last one's hold; the page gets `drop` before this one's `start`.
  endAnywhereHold();
  if (source === 'shortcut') closeAnywhereReviewForStart();
  anywherePendingStart = {
    source,
    privateConfirmed,
    generation,
    pressedAtEpochMs,
    awaitingRemoteConsent: false,
    settingsRevision,
    surface: anywhereSurface(source, false),
  };
  // The app in front now is the one the text goes into (DD-97): asked before anything else is
  // awaited, so a consent prompt or a slow status check cannot move it. Only the global shortcut
  // and fn in another app ask; the tray and a preview never type into another app.
  anywhereInsertTarget = null;
  const frontAsked =
    capturesInsertTarget(source, insertSettings.enabled) && textInsertService
      ? textInsertService.front()
      : null;
  if (anywhereCaptureIdleTimer) clearTimeout(anywhereCaptureIdleTimer);
  anywhereCaptureIdleTimer = null;
  const current = () => {
    const valid = sameAnywhereStart(
      source,
      generation,
      anywhereGeneration,
      anywhereState.phase,
      anywherePendingStart?.generation ?? null,
      settingsRevision,
      anywhereSettingsRevision,
      anywhereSettings.enabled && !anywhereOffRequested
    );
    if (!valid && generation === anywhereGeneration && anywhereState.phase === 'arming')
      cancelAnywhere();
    return valid;
  };
  const backend = anywhereBackendIdentity();
  if (!backend) {
    cancelAnywhere();
    return false;
  }
  if (previewAsked) {
    const target = await previewAsked;
    if (!current()) {
      target?.revoke();
      return false;
    }
    if (!target) {
      anywherePendingStart = null;
      anywhereState = nextAnywhereState(anywhereState, {
        type: 'refuse',
        reason: 'capture-failed',
      });
      return false;
    }
    anywherePreviewTarget = target;
  } else {
    anywherePreviewTarget = null;
  }
  const consentKey = await confirmAnywhereRemote(backend, current, () => {
    const pending = anywherePendingStart;
    if (pending?.generation !== generation || anywhereStopWhenStarted === generation) return false;
    pending.awaitingRemoteConsent = true;
    return true;
  });
  if (
    !current() ||
    !sameAnywhereBackend(backend) ||
    !laptopDictationCaptureAllowed() ||
    consentKey === null
  ) {
    if (current()) cancelAnywhere();
    return false;
  }
  if (anywherePendingStart?.generation === generation)
    anywherePendingStart.awaitingRemoteConsent = false;
  const availability = await anywhereAvailability(backend);
  if (!current() || !sameAnywhereBackend(backend) || !laptopDictationCaptureAllowed()) {
    if (current()) cancelAnywhere();
    return false;
  }
  if (availability !== 'ready') {
    anywherePendingStart = null;
    anywhereState = nextAnywhereState(anywhereState, {
      type: 'refuse',
      reason: availability === 'no-model' ? 'no-model' : 'policy',
    });
    if (availability === 'no-model' && !quiet?.(generation))
      void showAnywhereReview('Set up a speech model in Models > Speech models.');
    return false;
  }
  if (frontAsked) {
    // Long answered by now (the helper reads it at once, and gives up after 300 ms).
    const front = await frontAsked;
    if (!current()) return false;
    anywhereInsertTarget = insertTargetFrom(front, process.pid, generation);
    if (anywherePendingStart?.generation === generation)
      anywherePendingStart.surface = anywhereSurface(source, anywhereInsertTarget !== null);
  }
  if (!anywhereCaptureWindow || anywhereCaptureWindow.isDestroyed()) {
    anywhereCaptureReady = false;
    anywhereCaptureOpening ??= createAnywhereWindow('dictation-capture').finally(() => {
      anywhereCaptureOpening = null;
    });
    const opened = await anywhereCaptureOpening.catch(() => null);
    if (!current()) {
      if (opened && !opened.isDestroyed()) closeCaptureAfterIdle();
      return false;
    }
    anywhereCaptureWindow = opened;
  }
  if (!current()) return false;
  if (!anywhereCaptureWindow) {
    anywhereState = nextAnywhereState(anywhereState, { type: 'refuse', reason: 'capture-failed' });
    return false;
  }
  const captureWindow = anywhereCaptureWindow;
  if (!windowOnAnywhereBackend(captureWindow, backend)) {
    if (current()) cancelAnywhere();
    return false;
  }
  if (consentKey) await acknowledgeAnywhereViewer(captureWindow, consentKey);
  if (
    !current() ||
    !sameAnywhereBackend(backend) ||
    captureWindow.isDestroyed() ||
    !laptopDictationCaptureAllowed()
  ) {
    if (current()) cancelAnywhere();
    return false;
  }
  anywhereCaptureBlocker = powerSaveBlocker.start('prevent-app-suspension');
  sendAnywhereStartIfReady();
  updateTrayMenu(getUpdateAvailable());
  return true;
}

let anywhereNativeCancellation: Promise<boolean> | null = null;

function cancelAnywhere() {
  if (anywhereGuestCancellation || anywhereNativeCancellation) return;
  const generation = ++anywhereGeneration;
  externalPaste?.abort();
  const target = anywherePreviewTarget;
  const delivery = anywhereGuestDelivery?.target === target ? anywhereGuestDelivery : null;
  const committing = target?.revoke() ?? null;
  anywhereCaptureWindow?.webContents.send('dictation:anywhere:capture-command', { type: 'cancel' });
  anywherePreviewTarget = null;
  anywhereInsertTarget = null;
  anywhereStopWhenStarted = null;
  anywherePendingStart = null;
  anywhereStartSentGeneration = null;
  stopAnywherePowerBlocker();
  endAnywhereHold();
  const finish = () => {
    anywhereGuestCancellation = null;
    anywhereNativeCancellation = null;
    anywhereState = nextAnywhereState(anywhereState, { type: 'cancel' });
    closeCaptureAfterIdle();
    updateTrayMenu(getUpdateAvailable());
  };
  const nativeStopped = textInsertService?.cancellingPaste();
  if (nativeStopped) {
    anywhereNativeCancellation = nativeStopped;
    void nativeStopped.then((restored) => {
      if (!restored) notifyAnywhere('Biorouter could not confirm that the clipboard was restored.');
      finish();
    });
    return;
  }
  if (committing) {
    anywhereGuestCancellation = committing;
    void committing.then((landed) => {
      finish();
      if (!delivery || generation !== anywhereGeneration) return;
      appendInsertLog({
        route: 'app_preview',
        method: 'embedded',
        bundle: null,
        result: landed ? 'inserted' : 'refused',
        chars: delivery.held.text.length,
      });
      broadcastDictationHistoryChanged();
      if (landed) {
        notifyAnywhere('The dictation reached the field before it was canceled.');
      } else {
        void showAnywhereRecovery(
          'Biorouter could not confirm the insertion. Check the field before using the text on this card.',
          delivery.held,
          () => generation === anywhereGeneration
        );
      }
    });
  } else finish();
}

// The two other windows a dictation IPC handler answers, each the main frame of a window
// `createAnywhereWindow` opened itself: the hidden capture window and the review card. Every
// `dictation:*` handler's first statement is one of these checks or `isDictationSender`
// (`components/dictation/dictationSourceGuards.test.ts`).
function isDictationCaptureSender(
  event: Electron.IpcMainEvent | Electron.IpcMainInvokeEvent
): boolean {
  return Boolean(
    anywhereCaptureWindow &&
    !anywhereCaptureWindow.isDestroyed() &&
    event.sender === anywhereCaptureWindow.webContents &&
    event.senderFrame === event.sender.mainFrame
  );
}

function isDictationReviewSender(
  event: Electron.IpcMainEvent | Electron.IpcMainInvokeEvent
): boolean {
  return Boolean(
    anywhereReviewWindow &&
    !anywhereReviewWindow.isDestroyed() &&
    event.sender === anywhereReviewWindow.webContents &&
    event.senderFrame === event.sender.mainFrame
  );
}

function sendAnywhereStartIfReady() {
  const pending = anywherePendingStart;
  if (
    !anywhereCaptureReady ||
    !anywhereCaptureWindow ||
    !pending ||
    anywhereCaptureBlocker === null ||
    pending.generation !== anywhereGeneration ||
    !switchKeepsStart(
      pending.source,
      pending.settingsRevision,
      anywhereSettingsRevision,
      anywhereSettings.enabled && !anywhereOffRequested
    ) ||
    anywhereStartSentGeneration === pending.generation ||
    (anywhereState.phase !== 'arming' && anywhereState.phase !== 'transcribing')
  )
    return;
  anywhereStartSentGeneration = pending.generation;
  const { source, privateConfirmed, generation, pressedAtEpochMs, surface } = pending;
  anywhereCaptureWindow.webContents.send('dictation:anywhere:capture-command', {
    type: 'start',
    source,
    privateConfirmed,
    generation,
    pressedAtEpochMs,
    surface,
  });
  // A stop that came while this start was on its way (stop when started): the page stops the
  // moment its microphone is open, and transcribes what it heard.
  if (anywhereStopWhenStarted === generation && anywhereState.phase === 'arming') {
    anywhereStopWhenStarted = null;
    anywhereState = nextAnywhereState(anywhereState, { type: 'stop' });
    updateTrayMenu(getUpdateAvailable());
  }
  if (anywhereState.phase === 'transcribing')
    anywhereCaptureWindow.webContents.send('dictation:anywhere:capture-command', { type: 'stop' });
}

ipcMain.on('dictation:anywhere:capture-ready', (event) => {
  if (!isDictationCaptureSender(event)) return;
  anywhereCaptureReady = true;
  sendAnywhereStartIfReady();
});

ipcMain.on('dictation:anywhere:capture-reply', async (event, reply: unknown) => {
  if (!isDictationCaptureSender(event)) return;
  if (!reply || typeof reply !== 'object') return;
  const result = reply as Record<string, unknown>;
  if (result.generation !== anywhereGeneration) return;
  const generation = anywhereGeneration;
  const source = anywhereState.source;
  if (!source || (anywhereFinishedGeneration === generation && result.type !== 'cancelled')) return;
  const current = () =>
    generation === anywhereGeneration &&
    (!switchGovernsSource(source) || (anywhereSettings.enabled && !anywhereOffRequested));
  if (result.type === 'started') {
    anywhereState = nextAnywhereState(anywhereState, { type: 'capture-ready' });
  } else if (result.type === 'finished') {
    stopAnywherePowerBlocker();
    anywherePendingStart = null;
    const transcript = result.transcript;
    if (
      !transcript ||
      typeof transcript !== 'object' ||
      typeof (transcript as { text?: unknown }).text !== 'string'
    )
      return;
    const typed = transcript as Transcript;
    anywhereFinishedGeneration = generation;
    if (!current()) return;
    // The app this dictation types into, if it kept one when it started (DD-97).
    const insertTarget =
      anywhereInsertTarget?.generation === result.generation ? anywhereInsertTarget : null;
    anywhereInsertTarget = null;
    if (anywherePreviewTarget && (typed.no_speech || !typed.text.trim())) {
      anywherePreviewTarget.revoke();
      anywherePreviewTarget = null;
      notifyAnywhere(dictationMessage('MSG-CLIPBOARD-NOTHING'));
    } else if (anywherePreviewTarget) {
      const target = anywherePreviewTarget;
      await insertIntoAnywherePreview(target, typed.text, current);
      if (anywherePreviewTarget === target) {
        target.revoke();
        anywherePreviewTarget = null;
      }
    } else {
      // Typed into the app that was in front, or copied when there is none or it cannot take it;
      // the review card only when the clipboard did not keep the copy. A paste nothing can
      // confirm leaves its text for **Copy last dictation** (F10).
      const delivered = await deliverAnywhereTranscript(
        typed,
        insertTarget,
        anywhereDelivery(current),
        current
      );
      if (current() && holdsLastDictation(delivered))
        holdLastDictation(heldLastDictation(typed.text, Date.now()));
    }
    if (!current()) return;
    // The daemon keeps this dictation in the history: an open History tab anywhere reads again.
    broadcastDictationHistoryChanged();
    // A start that waited for this transcript begins now (F13).
    const queued = anywhereState.queued;
    anywhereState = nextAnywhereState(anywhereState, { type: 'finish' });
    closeCaptureAfterIdle();
    if (queued) beginQueuedAnywhere();
  } else if (result.type === 'failed') {
    stopAnywherePowerBlocker();
    anywherePendingStart = null;
    anywherePreviewTarget?.revoke();
    anywherePreviewTarget = null;
    // The failure card takes focus, so a Retry's text is copied rather than typed somewhere else.
    anywhereInsertTarget = null;
    anywhereState = nextAnywhereState(anywhereState, { type: 'refuse', reason: 'capture-failed' });
    // A transcription failure the page kept the recording for offers **Retry** while it is held
    // (owner decision, 2026-11-13). A refusal before capture, a microphone that never started and
    // a preview dictation have nothing held, and keep the plain sentence.
    const now = Date.now();
    const expiresAt = typeof result.heldExpiresAt === 'number' ? result.heldExpiresAt : 0;
    const retry =
      result.held === true &&
      expiresAt > now &&
      expiresAt <= now + HELD_FOR_RETRY_MS &&
      keepsFailedRecording(source, true);
    if (retry) holdAnywhereRecording(anywhereGeneration, source, expiresAt);
    else if (result.held === true)
      anywhereCaptureWindow?.webContents.send('dictation:anywhere:capture-command', {
        type: 'drop',
      });
    void showAnywhereReview(
      'Biorouter could not finish dictation. Try again.',
      null,
      false,
      retry,
      current
    );
    if (!retry) closeCaptureAfterIdle();
  } else if (result.type === 'cancelled') {
    cancelAnywhere();
  }
  updateTrayMenu(getUpdateAvailable());
});

// ── The dictation history, current in every window (F18, DD-102) ─────────────
// After each finished dictation (the hidden capture page's, and any window's, which says so with
// `dictation:transcribed`), main tells every Biorouter window, with no payload, at most every
// 250 ms; each History tab reads the listing again half a second later (`dictationSession.ts`).
const HISTORY_CHANGED_MIN_MS = 250;
let historyChangedAt = -Infinity;
let historyChangedTimer: ReturnType<typeof setTimeout> | null = null;

function broadcastDictationHistoryChanged(): void {
  // One send is already due: it covers this change too.
  if (historyChangedTimer) return;
  const send = () => {
    historyChangedTimer = null;
    historyChangedAt = performance.now();
    for (const win of windowMap.values()) {
      if (!win.isDestroyed()) win.webContents.send('dictation:history:changed');
    }
  };
  const wait = historyBroadcastDelay(historyChangedAt, performance.now(), HISTORY_CHANGED_MIN_MS);
  if (wait === 0) send();
  else historyChangedTimer = setTimeout(send, wait);
}

ipcMain.on('dictation:transcribed', (event) => {
  if (!isDictationSender(event)) return;
  broadcastDictationHistoryChanged();
});

ipcMain.handle('dictation:anywhere:get', async (event) => {
  if (!isDictationSender(event)) return null;
  return anywhereSnapshot();
});

ipcMain.handle('dictation:anywhere:set', async (event, raw: unknown, changeId?: unknown) => {
  if (!isDictationSender(event)) return null;
  return await settingChanges.once(
    'dictation:anywhere:set',
    changeId,
    raw,
    () => setAnywhereSettingsNow(raw),
    (view) => view.enabled === parseAnywhereSettings(raw).enabled,
    () => anywhereSnapshot()
  );
});

async function setAnywhereSettingsNow(raw: unknown) {
  const requestRevision = ++anywhereSettingsRevision;
  const next = parseAnywhereSettings(raw);
  if (!next.enabled) {
    anywhereOffRequested = true;
    // Off ends a tray or shortcut dictation at once; a preview dictation goes on. A recording
    // held for **Retry** is always a tray or shortcut one, so it goes too.
    if (switchGovernsSource(anywhereState.source)) cancelAnywhere();
    endAnywhereHold();
    clearLastDictation();
    registerAnywhereShortcut();
    updateTrayMenu(getUpdateAvailable());
  }
  if (next.enabled && !laptopDictationCaptureAllowed()) return anywhereSnapshot();
  const enableBackend = next.enabled ? anywhereBackendIdentity() : null;
  if (next.enabled && (!enableBackend || (await anywhereAvailability(enableBackend)) !== 'ready'))
    return anywhereSnapshot();
  const apply = async () => {
    if (!currentAnywhereSettingsRequest(requestRevision, anywhereSettingsRevision))
      return anywhereSnapshot();
    const previous = anywhereSettings;
    const previousOffRequested = anywhereOffRequested;
    anywhereSettings = next;
    if (next.enabled) anywhereOffRequested = false;
    const shortcutRegistered = registerAnywhereShortcut();
    const gnomeWayland =
      process.platform === 'linux' &&
      process.env.XDG_CURRENT_DESKTOP?.includes('GNOME') === true &&
      process.env.XDG_SESSION_TYPE === 'wayland';
    if (
      next.enabled &&
      !usableAnywhereTrigger(tray !== null, next.shortcut, gnomeWayland, shortcutRegistered)
    ) {
      anywhereSettings = previous;
      anywhereOffRequested = previousOffRequested;
      registerAnywhereShortcut();
      return {
        ...anywhereSnapshot(),
        shortcutTaken: Boolean(next.shortcut && !shortcutRegistered),
      };
    }
    try {
      await writeAnywhereSettings(next);
    } catch {
      anywhereSettingsSaveFailed = true;
      const safe = afterAnywhereSettingsWriteFailure(
        previous,
        previousOffRequested,
        anywhereSettings,
        anywhereOffRequested,
        requestRevision,
        anywhereSettingsRevision,
        next.enabled
      );
      anywhereSettings = safe.settings;
      anywhereOffRequested = safe.offRequested;
      registerAnywhereShortcut();
      if (
        !next.enabled &&
        currentAnywhereSettingsRequest(requestRevision, anywhereSettingsRevision)
      ) {
        anywhereState = nextAnywhereState(anywhereState, { type: 'disable' });
        updateTrayMenu(getUpdateAvailable());
      }
      return anywhereSnapshot();
    }
    if (!currentAnywhereSettingsRequest(requestRevision, anywhereSettingsRevision)) {
      anywhereSettings = { ...anywhereSettings, enabled: false };
      anywhereOffRequested = true;
      registerAnywhereShortcut();
      return anywhereSnapshot();
    }
    if (next.enabled && process.platform === 'darwin')
      void systemPreferences.askForMediaAccess('microphone');
    anywhereState = nextAnywhereState(anywhereState, { type: next.enabled ? 'enable' : 'disable' });
    updateTrayMenu(getUpdateAvailable());
    return { ...anywhereSnapshot(), shortcutTaken: !shortcutRegistered };
  };
  const restoration = next.enabled ? null : anywhereNativeCancellation;
  const pending = anywhereSettingsQueue.then(async () => {
    if (restoration) await restoration;
    return apply();
  });
  anywhereSettingsQueue = pending.then(
    () => undefined,
    () => undefined
  );
  const answer = await pending;
  syncDictationHelpers();
  return answer;
}

// ── The fn key shortcut and the dictation indicator (macOS) ───────────────────
// Hold fn to talk, double-tap fn for hands-free (`utils/fnGesture.ts`), read by the
// `biorouter-fnkey` helper (`utils/fnKeyHelper.ts`), which runs only while the shortcut is on.
// A gesture goes where it was in front at its first press, and stays there for the whole
// gesture (`planFnIntent` in `utils/dictationFnKey.ts`, DD-98): the Biorouter window in front, a
// managed app preview or in-app browser tab focused in it, or, with another app in front and
// **Use fn in other apps** on, Dictate to clipboard as the global shortcut would, typing into that
// app. The setting is in `<config>/dictation/fn-key.json`, written only here, like `anywhere.json`.
let fnKeySettings: FnKeySettings = defaultFnKeySettings(process.platform);
let fnKeyService: FnKeyService | null = null;
let fnSettingsQueue: Promise<unknown> = Promise.resolve();
/**
 * The gesture in progress: its id, the route its first press resolved, and whether its press
 * asked that route to capture (so a release, a tap or another key reaches that one and no other).
 */
let fnLatch: FnLatch | null = null;
/**
 * The Dictate to clipboard start fn began (its generation), so a release or another key ends that
 * one and never a dictation the tray or the global shortcut started.
 */
let fnAnywhereGeneration: number | null = null;
/**
 * The Dictate to clipboard start that fn down began and no hold has confirmed yet: while it is
 * this one, a refusal says nothing (the press may be a tap), and once the hold is confirmed or the
 * double-tap keeps it, a refusal is shown as a shortcut's would be.
 */
let fnQuietGeneration: number | null = null;
/**
 * The fn gesture whose Dictate to clipboard start waits for the last transcript (F13): its id, and
 * whether its press is still unconfirmed (a refusal then says nothing, as for a primed start). Its
 * release, or another key, drops the wait; a double-tap of another gesture stops it.
 */
let fnQueue: { gesture: number; quiet: boolean } | null = null;
/** The gesture whose intent main is carrying out now (`handleFnIntent`). */
let fnGestureNow = 0;
/** Each reporting page's dictation activity (`dictation:indicator`), by its webContents id. */
const dictationReports = new Map<number, { windowId: number; report: DictationActivityReport }>();
const watchedDictationReporters = new Set<number>();
let dictationIndicator: DictationIndicator | null = null;

const FN_KEY_STATUS_OFF: FnKeyStatus = {
  supported: false,
  active: false,
  permission: 'unknown',
  listening: false,
  fnUsage: null,
  failed: false,
};

function fnKeyStorePath(): string {
  return path.join(biorouterConfigDir(), 'dictation', 'fn-key.json');
}

async function readFnKeySettings(): Promise<void> {
  try {
    fnKeySettings = parseFnKeySettings(
      JSON.parse(await fs.readFile(fnKeyStorePath(), 'utf8')),
      process.platform
    );
  } catch {
    fnKeySettings = defaultFnKeySettings(process.platform);
  }
}

async function writeFnKeySettings(settings: FnKeySettings): Promise<void> {
  const filename = fnKeyStorePath();
  await fs.mkdir(path.dirname(filename), { recursive: true, mode: 0o700 });
  const temporary = `${filename}.${process.pid}.tmp`;
  await fs.writeFile(temporary, JSON.stringify(settings), { mode: 0o600 });
  await fs.rename(temporary, filename);
}

/** The keys the helper service listens for, from the setting (DD-101). */
function fnKeysOf(settings: FnKeySettings): FnKeys {
  return { combination: settings.combination, modifier: settings.modifier };
}

function fnKeyView(): FnKeyView {
  const status = fnKeyService?.status() ?? FN_KEY_STATUS_OFF;
  return {
    settings: fnKeySettings,
    status,
    anywhereOn: anywhereSettings.enabled && !anywhereOffRequested,
    // Which key dictates now, and the listed app that also uses fn: Biorouter's own table entry,
    // never text another app wrote (`fnCollision.ts`).
    active: fnActive(fnKeySettings, status.collidingApp),
  };
}

function broadcastFnKey(): void {
  const view = fnKeyView();
  for (const win of windowMap.values()) {
    if (!win.isDestroyed()) win.webContents.send('dictation:fn:state', view);
  }
}

function startFnKeyShortcut(): void {
  if (process.platform !== 'darwin') return;
  fnKeyService ??= new FnKeyService({
    platform: process.platform,
    helperPath: fnKeyHelperPath(app),
    // No environment: the helper needs none, so none of the app's reaches it.
    // windowsHide is stated although this helper runs only on macOS: the
    // console-window census reads every spawn site, platform-blind.
    spawn: (file) =>
      spawn(file, [], { stdio: ['pipe', 'pipe', 'ignore'], env: {}, windowsHide: true }),
    onIntent: handleFnIntent,
    onNote: handleFnNote,
    onStatus: () => broadcastFnKey(),
    // The unpackaged trace: line types and times only (`formatFnTrace`); there is no key code.
    onTrace: dictationSeams.fnTrace
      ? (line) => log.info(formatFnTrace({ kind: 'line', ...line }))
      : undefined,
  });
  // The keys first, so the helper never starts listening for old ones.
  fnKeyService.setKeys(fnKeysOf(fnKeySettings));
  fnKeyService.setActive(fnKeySettings.enabled);
  broadcastFnKey();
}

/**
 * A bare fn hold was left to another app that also uses fn (`ignored-bare-hold`, DD-101): the
 * Biorouter window in front, and only it, hears one word, so its composer can say once which key
 * dictates in Biorouter. No other window, and nothing else, is told; the press started nothing.
 */
function handleFnNote(note: FnNote): void {
  if (note !== 'ignored-bare-hold') return;
  const focused = BrowserWindow.getFocusedWindow();
  if (!focused || focused.isDestroyed() || windowMap.get(focused.id) !== focused) return;
  focused.webContents.send('dictation:fn:notice', 'use-alternative');
}

function fnWorld(): FnWorld {
  const focused = BrowserWindow.getFocusedWindow();
  const focusedApp =
    focused && !focused.isDestroyed() && windowMap.get(focused.id) === focused ? focused : null;
  // A managed app preview or in-app browser tab with keyboard focus inside that window.
  const embeddedView = focusedApp
    ? focusedEmbeddedViewId(focusedApp, electronWebContents.getFocusedWebContents())
    : null;
  let recordingWindowId: number | null = null;
  for (const { windowId, report } of dictationReports.values()) {
    if (
      (report.activity === 'arming' || report.activity === 'recording') &&
      windowMap.has(windowId)
    ) {
      recordingWindowId = windowId;
      break;
    }
  }
  return {
    focusedAppWindowId: focusedApp?.id ?? null,
    recordingWindowId,
    anywherePhase: anywhereState.phase,
    anywhereFnOn:
      fnKeySettings.enabled &&
      fnKeySettings.otherApps &&
      anywhereSettings.enabled &&
      !anywhereOffRequested,
    focusedEmbedded:
      focusedApp && embeddedView ? { windowId: focusedApp.id, viewId: embeddedView } : null,
  };
}

function sendFnIntent(windowId: number, intent: FnIntent): void {
  const win = windowMap.get(windowId);
  if (win && !win.isDestroyed()) win.webContents.send('dictation:fn:intent', intent);
}

/** The Dictate to clipboard start fn began is still the one arming or recording. */
function fnAnywhereLive(): boolean {
  return (
    fnAnywhereGeneration !== null &&
    fnAnywhereGeneration === anywhereGeneration &&
    (anywhereState.phase === 'arming' || anywhereState.phase === 'recording')
  );
}

/**
 * Whether fn down may start Dictate to clipboard before the press is known to be a hold: only
 * when nothing would be asked first, so a tap opens nothing. A remote daemon may ask for consent
 * and a microphone not yet allowed asks macOS; those wait for the hold, as before.
 */
function fnMayPrimeAnywhere(): boolean {
  return (
    anywhereBackendIdentity()?.managed === true &&
    systemPreferences.getMediaAccessStatus('microphone') === 'granted'
  );
}

/**
 * One fn intent, with its gesture id. `planFnIntent` decides where it goes from the gesture's
 * latched route and what runs now; this carries the plan out and keeps the latch for the next.
 */
function handleFnIntent(intent: FnIntent, gesture: number): void {
  const world = fnWorld();
  const plan = planFnIntent({ intent, gesture }, fnLatch, world);
  fnLatch = plan.latch;
  fnGestureNow = gesture;
  if (dictationSeams.fnTrace)
    log.info(
      formatFnTrace({
        kind: 'intent',
        intent,
        gesture,
        route: plan.latch?.route ?? null,
        world,
        actions: plan.actions,
        at: performance.now(),
      })
    );
  for (const action of plan.actions) runFnAction(action, intent, world);
}

/**
 * Start Dictate to clipboard from fn, at the global shortcut's terms (public dictionary terms
 * only, governed by the switch), or a preview dictation on fn's route. `quiet`: fn down began it,
 * so a refusal says nothing until the hold is confirmed (the press may still be a tap).
 */
function startFnAnywhere(
  source: AnywhereSource,
  preview: AnywherePreviewTarget | undefined,
  quiet: boolean
) {
  const waitedBefore = anywhereState.queued !== null;
  void startAnywhere(source, false, preview, (generation) => fnQuietGeneration === generation);
  if (anywhereState.phase === 'arming' && anywhereState.source === source) {
    fnAnywhereGeneration = anywhereGeneration;
    if (quiet) fnQuietGeneration = anywhereGeneration;
  } else if (!waitedBefore && anywhereState.queued !== null) {
    // The last dictation still transcribes, so this gesture's start waits for it (F13).
    fnQueue = { gesture: fnGestureNow, quiet };
  }
}

/** A start waits for the last transcript, and it is this fn gesture's. */
function fnOwnsQueue(): boolean {
  if (fnQueue && anywhereState.queued === null) fnQueue = null;
  return fnQueue !== null && fnQueue.gesture === fnGestureNow;
}

/** A start waits for the last transcript, and some other fn gesture made it. */
function fnQueueOfAnotherGesture(): boolean {
  if (fnQueue && anywhereState.queued === null) fnQueue = null;
  return fnQueue !== null && fnQueue.gesture !== fnGestureNow;
}

/** Drop the start that waits; the dictation that transcribes goes on. */
function unqueueAnywhere() {
  anywhereState = nextAnywhereState(anywhereState, { type: 'unqueue' });
  fnQueue = null;
  updateTrayMenu(getUpdateAvailable());
}

/**
 * The start that waited for the last transcript begins (F13): fn's at fn's terms, keeping its
 * quiet while its press is unconfirmed, so its release or a double-tap reaches it as it would a
 * start that never waited; the global shortcut's as a new press of it.
 */
function beginQueuedAnywhere() {
  const fn = fnQueue;
  fnQueue = null;
  if (!fn) {
    void startAnywhere('shortcut', false);
    return;
  }
  const gesture = fnGestureNow;
  fnGestureNow = fn.gesture;
  try {
    startFnAnywhere('shortcut', undefined, fn.quiet);
  } finally {
    fnGestureNow = gesture;
  }
}

function runFnAction(action: FnAction, intent: FnIntent, world: FnWorld): void {
  if (action.kind === 'send') {
    sendFnIntent(action.windowId, action.intent);
    return;
  }
  let preview: AnywherePreviewTarget | undefined;
  if (action.kind === 'preview') {
    const owner = windowMap.get(action.windowId);
    if (!owner || owner.isDestroyed()) return;
    preview = { owner, viewId: action.viewId, anyView: true };
  }
  const source: AnywhereSource = preview ? 'preview' : 'shortcut';
  const forget = () => {
    fnAnywhereGeneration = null;
    fnQuietGeneration = null;
  };
  switch (action.op) {
    case 'prime':
      // Another gesture's start already waits for the last transcript: this press may be a tap,
      // and one start waits at most (F13).
      if (fnQueueOfAnotherGesture() || fnOwnsQueue()) return;
      forget();
      if (fnMayPrimeAnywhere()) startFnAnywhere(source, preview, true);
      return;
    case 'start':
      // The hold is confirmed, or the double-tap keeps its second press: what that press
      // captured goes on, and a refusal is shown from now on, as a shortcut's would be.
      if (fnAnywhereLive()) {
        fnQuietGeneration = null;
        return;
      }
      if (fnOwnsQueue()) {
        // Its start waits for the last transcript and begins confirmed.
        fnQueue!.quiet = false;
        return;
      }
      if (fnQueueOfAnotherGesture()) {
        // A double-tap stops what waits, as it stops what runs; a second hold is ignored.
        if (intent === 'toggle') unqueueAnywhere();
        return;
      }
      forget();
      if (!fnDictationRunning(world)) startFnAnywhere(source, preview, false);
      return;
    case 'stop':
      // A release before the queued start began: nothing was recorded, so it goes (F13).
      if (fnOwnsQueue()) {
        if (intent !== 'toggle') unqueueAnywhere();
        forget();
        return;
      }
      // A release stops what its own press started; a double-tap stops whatever runs there.
      if (intent !== 'toggle' && !fnAnywhereLive()) {
        forget();
        return;
      }
      if (anywherePendingStart?.awaitingRemoteConsent) {
        forget();
        cancelAnywhere();
        return;
      }
      forget();
      stopAnywhere();
      return;
    case 'cancel':
      // fn with another key, or a tap: only what this press captured is discarded, and a start
      // this press left waiting goes with it.
      if (fnOwnsQueue()) unqueueAnywhere();
      if (fnAnywhereLive()) cancelAnywhere();
      forget();
      return;
  }
}

/**
 * Stop the running Dictate to clipboard dictation and deliver what it heard; a stop never starts
 * one. A dictation still arming stops the moment its microphone opens (stop when started), so a
 * short hold is transcribed rather than dropped.
 */
function stopAnywhere(): void {
  if (anywhereState.phase === 'recording') {
    anywhereState = nextAnywhereState(anywhereState, { type: 'stop' });
    anywhereCaptureWindow?.webContents.send('dictation:anywhere:capture-command', { type: 'stop' });
  } else if (anywhereState.phase === 'arming') {
    if (anywhereStartSentGeneration === anywhereGeneration) {
      // The page has its start: it stops as soon as its microphone is open.
      anywhereState = nextAnywhereState(anywhereState, { type: 'stop' });
      anywhereCaptureWindow?.webContents.send('dictation:anywhere:capture-command', {
        type: 'stop',
      });
    } else {
      // The start is still on its way: it goes out with a stop right behind it.
      anywhereStopWhenStarted = anywhereGeneration;
    }
  } else {
    return;
  }
  updateTrayMenu(getUpdateAvailable());
}

function indicatorWorkArea() {
  return screen.getDisplayNearestPoint(screen.getCursorScreenPoint()).workArea;
}

/**
 * The indicator's window: transparent, never focused, ignoring the mouse, out of the Dock and
 * Mission Control, and over every Space and full-screen app (`utils/dictationIndicator.ts`).
 */
function createIndicatorWindow(): BrowserWindow {
  const win = new BrowserWindow({
    width: INDICATOR_SIZE.width,
    height: INDICATOR_SIZE.height,
    show: false,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    hasShadow: false,
    resizable: false,
    movable: false,
    minimizable: false,
    maximizable: false,
    fullscreenable: false,
    focusable: false,
    skipTaskbar: true,
    alwaysOnTop: true,
    hiddenInMissionControl: true,
    type: 'panel',
    webPreferences: {
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      spellcheck: false,
      backgroundThrottling: false,
    },
  });
  win.setIgnoreMouseEvents(true);
  win.setAlwaysOnTop(true, 'screen-saver');
  win.setVisibleOnAllWorkspaces(true, {
    visibleOnFullScreen: true,
    skipTransformProcessType: true,
  });
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', (event) => event.preventDefault());
  return win;
}

function updateDictationIndicator(): void {
  if (process.platform !== 'darwin') return;
  const { mode, level } = indicatorModeFor(
    [...dictationReports.values()].map(({ report }) => report)
  );
  if (mode === 'hidden' && !dictationIndicator) return;
  dictationIndicator ??= new DictationIndicator({
    createWindow: createIndicatorWindow,
    workArea: indicatorWorkArea,
    // The armed Send button's colours for main's appearance (DD-99): words main checked, mapped
    // onto the theme generator's values. Nothing a renderer sent reaches the page.
    palette: () => {
      const view = themeAppearanceNow();
      return indicatorPalette(view.family, view.mode);
    },
  });
  dictationIndicator.update(mode, level);
}

ipcMain.on('dictation:indicator', (event, raw: unknown) => {
  if (!isDictationSender(event) && !isDictationCaptureSender(event)) return;
  const report = parseIndicatorReport(raw);
  const contents = event.sender;
  const win = BrowserWindow.fromWebContents(contents);
  if (!report || !win) return;
  if (!watchedDictationReporters.has(contents.id)) {
    watchedDictationReporters.add(contents.id);
    const id = contents.id;
    // A page that crashed or is replaced (a reload, a navigation) can no longer say it stopped,
    // so its report goes: a stale `recording` would keep the indicator up and make every fn press
    // read a dictation as running. The preload's `idle` at document start says the same.
    const forget = () => {
      if (dictationReports.delete(id)) updateDictationIndicator();
    };
    contents.on('render-process-gone', forget);
    contents.on('did-start-navigation', (details) => {
      if (details.isMainFrame && !details.isSameDocument) forget();
    });
    contents.once('destroyed', () => {
      watchedDictationReporters.delete(id);
      dictationReports.delete(id);
      updateDictationIndicator();
    });
  }
  dictationReports.set(contents.id, { windowId: win.id, report });
  updateDictationIndicator();
});

ipcMain.handle('dictation:fn:get', (event) => {
  if (!isDictationSender(event)) return null;
  return fnKeyView();
});

ipcMain.handle('dictation:fn:set', async (event, raw: unknown, changeId?: unknown) => {
  if (!isDictationSender(event)) return null;
  const wanted = JSON.stringify(parseFnKeySettings(raw, process.platform));
  return await settingChanges.once(
    'dictation:fn:set',
    changeId,
    raw,
    () => setFnKeySettingsNow(raw),
    (view) => JSON.stringify(view.settings) === wanted,
    () => fnKeyView()
  );
});

async function setFnKeySettingsNow(raw: unknown): Promise<FnKeyView> {
  const next = parseFnKeySettings(raw, process.platform);
  const apply = async () => {
    const previous = fnKeySettings;
    fnKeySettings = next;
    // The keys apply to the next press, before the listener is turned on or off.
    fnKeyService?.setKeys(fnKeysOf(next));
    fnKeyService?.setActive(next.enabled);
    try {
      await writeFnKeySettings(next);
    } catch {
      // Unsaved, the next launch reads the old file; keep that one in effect now too.
      fnKeySettings = previous;
      fnKeyService?.setKeys(fnKeysOf(previous));
      fnKeyService?.setActive(previous.enabled);
    }
    broadcastFnKey();
    syncDictationHelpers();
    return fnKeyView();
  };
  const pending = fnSettingsQueue.then(apply);
  fnSettingsQueue = pending.catch(() => undefined);
  return await pending;
}

ipcMain.handle('dictation:fn:open-settings', async (event, pane: unknown) => {
  if (!isDictationSender(event)) return false;
  if (process.platform !== 'darwin') return false;
  if (pane === 'input-monitoring') {
    // Asking once lists Biorouter on that page (and shows the system prompt the first time).
    fnKeyService?.requestPermission();
    await shell.openExternal(
      'x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent'
    );
    return true;
  }
  if (pane === 'keyboard') {
    await shell.openExternal('x-apple.systempreferences:com.apple.preference.keyboard');
    return true;
  }
  return false;
});

// ── Typing a dictation into the app in front (DD-97, macOS) ───────────────────
// The global shortcut and fn in another app type their text into the app that was in front when
// the dictation started, through the post-only `biorouter-textinsert` helper
// (`utils/textInsertHelper.ts`), and copy it only when that app cannot take it
// (`deliverAnywhereTranscript` in `utils/dictationAnywhere.ts`). **Type into the app you are
// using** is in `<config>/dictation/insert.json`, written only here, like `fn-key.json`. The
// helper runs only while something can start such a dictation (`textInsertWanted`).
//
// ⚠ Accessibility: only `dictation:insert:open-settings`, a person's click in Settings, may make
// macOS ask for it (`TextInsertService.requestAccess`, its one caller). Every other path reads it.
let insertSettings: InsertSettings = defaultInsertSettings(process.platform);
let insertSettingsQueue: Promise<unknown> = Promise.resolve();
let textInsertService: TextInsertService | null = null;
/** The app the current Dictate to clipboard generation types into, kept when it started. */
let anywhereInsertTarget: InsertTarget | null = null;

function insertStorePath(): string {
  return path.join(biorouterConfigDir(), 'dictation', 'insert.json');
}

async function readInsertSettings(): Promise<void> {
  try {
    insertSettings = parseInsertSettings(
      JSON.parse(await fs.readFile(insertStorePath(), 'utf8')),
      process.platform
    );
  } catch {
    insertSettings = defaultInsertSettings(process.platform);
  }
}

async function writeInsertSettings(settings: InsertSettings): Promise<void> {
  const filename = insertStorePath();
  await fs.mkdir(path.dirname(filename), { recursive: true, mode: 0o700 });
  const temporary = `${filename}.${process.pid}.tmp`;
  await fs.writeFile(temporary, JSON.stringify(settings), { mode: 0o600 });
  await fs.rename(temporary, filename);
}

/** The service, made once on macOS (it starts no helper until asked); none elsewhere. */
function textInsertServiceOnce(): TextInsertService | null {
  if (process.platform !== 'darwin') return null;
  if (!textInsertService) {
    const args = textInsertHelperArgs(app);
    textInsertService = new TextInsertService({
      platform: process.platform,
      // A test pasteboard name the helper would refuse starts no helper at all, rather than one
      // that would snapshot and write the general pasteboard. A helper on a test pasteboard posts
      // no paste (a Command-V would paste the general one), so a live test never reaches the
      // person's clipboard through it.
      helperPath:
        args === null || (dictationSeams.clipboardFile !== null && !insertTestPasteboard)
          ? null
          : textInsertHelperPath(app),
      args: args ?? [],
      // No environment, as for the fn helper. windowsHide is stated for the console-window
      // census, which reads every spawn site, platform-blind.
      spawn: (file, helperArgs) =>
        spawn(file, [...helperArgs], {
          stdio: ['pipe', 'pipe', 'ignore'],
          env: {},
          windowsHide: true,
        }),
    });
  }
  return textInsertService;
}

/**
 * The insertion helper runs only while something can start a dictation that types into another
 * app, and the capture window stays warm only while fn can; both follow every settings change.
 */
function syncDictationHelpers(): void {
  const service = textInsertServiceOnce();
  if (service) {
    const wanted = textInsertWanted({
      platform: process.platform,
      insertEnabled: insertSettings.enabled,
      anywhereOn: anywhereSettings.enabled && !anywhereOffRequested,
      fnOtherApps: fnKeySettings.enabled && fnKeySettings.otherApps,
      shortcutRegistered: anywhereShortcut !== null,
    });
    if (wanted) service.start();
    else service.stop();
  }
  // No longer warm: an idle capture window closes after its usual wait.
  if (
    !captureStaysWarm() &&
    anywhereCaptureWindow &&
    !anywhereCaptureWindow.isDestroyed() &&
    anywhereAtRest(anywhereState.phase)
  )
    closeCaptureAfterIdle();
}

/** The Settings row's view: supported here, the person's setting, and what macOS allows. */
async function insertView(): Promise<{ supported: boolean; enabled: boolean; allowed: boolean }> {
  const service = textInsertServiceOnce();
  const supported = Boolean(service?.supported);
  // Read without asking: `access` never prompts.
  const allowed = supported && service ? await service.access() : false;
  return { supported, enabled: insertSettings.enabled, allowed };
}

ipcMain.handle('dictation:insert:get', async (event) => {
  if (!isDictationSender(event)) return null;
  return await insertView();
});

ipcMain.handle('dictation:insert:set', async (event, enabled: unknown, changeId?: unknown) => {
  if (!isDictationSender(event)) return null;
  if (typeof enabled !== 'boolean') return await insertView();
  const wanted = parseInsertSettings({ enabled }, process.platform).enabled;
  return await settingChanges.once(
    'dictation:insert:set',
    changeId,
    enabled,
    () => setInsertSettingsNow(enabled),
    (view) => view.enabled === wanted,
    () => insertView()
  );
});

async function setInsertSettingsNow(
  enabled: boolean
): Promise<{ supported: boolean; enabled: boolean; allowed: boolean }> {
  const next = parseInsertSettings({ enabled }, process.platform);
  const apply = async () => {
    const previous = insertSettings;
    insertSettings = next;
    try {
      await writeInsertSettings(next);
    } catch {
      // Unsaved, the next launch reads the old file; keep that one in effect now too.
      insertSettings = previous;
    }
    // A dictation already running keeps the target it took; the next one follows the switch.
    syncDictationHelpers();
    return await insertView();
  };
  const pending = insertSettingsQueue.then(apply);
  insertSettingsQueue = pending.catch(() => undefined);
  return await pending;
}

ipcMain.handle('dictation:insert:open-settings', async (event) => {
  if (!isDictationSender(event)) return;
  if (process.platform !== 'darwin') return;
  // The one path that may make macOS ask for Accessibility: this click in Settings. The prompt
  // names Biorouter (the helper is its child); the pane lists it either way.
  await textInsertServiceOnce()?.requestAccess();
  await shell.openExternal(
    'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility'
  );
});

// ── The theme as words, for the surfaces that have none (DD-99) ───────────────
// A chat window reports its family and mode (`ThemeProvider`, `theme:appearance`); main checks
// the words, keeps them in settings, and resolves the appearance the dictation indicator and the
// review card wear (`utils/themeAppearance.ts`), following the system while the person chose
// System. A renderer tells main a word, never a colour: the indicator's colours are the theme
// generator's values for that family and mode (`indicatorPalette`), so no page can paint a window
// that floats over other apps.
let themeAppearanceReport: ThemeAppearance | null = null;
let themeAppearanceAnnounced: ThemeAppearanceView | null = null;

function themeAppearanceNow(): ThemeAppearanceView {
  return resolveAppearance(themeAppearanceReport, loadSettings(), nativeTheme.shouldUseDarkColors);
}

/** A change reaches the indicator (shown or hidden for reuse) and the review card at once. */
function announceThemeAppearance(): void {
  const view = themeAppearanceNow();
  const last = themeAppearanceAnnounced;
  if (last && last.family === view.family && last.mode === view.mode) return;
  themeAppearanceAnnounced = view;
  dictationIndicator?.setPalette(indicatorPalette(view.family, view.mode));
  const card = anywhereReviewWindow;
  if (card && !card.isDestroyed()) {
    card.setBackgroundColor(windowCanvas(view));
    card.webContents.send('theme:appearance:changed', view);
  }
}

// ONLY CHAT WINDOWS, as for `set-window-canvas`: `isDictationSender` is exactly that check (a
// window in `windowMap`, its own webContents, its main frame), so the launcher, the review card
// and any embedded page are ignored. A report that is not a known family, a mode and a boolean is
// dropped whole (`parseThemeAppearance`).
ipcMain.on('theme:appearance', (event, raw: unknown) => {
  if (!isDictationSender(event)) return;
  const report = parseThemeAppearance(raw);
  if (!report) return;
  // Even an unchanged shared appearance can be a newly mounted window's first report.
  BrowserWindow.fromWebContents(event.sender)?.setBackgroundColor(windowCanvas(report));
  themeAppearanceReport = report;
  const settings = loadSettings();
  if (
    settings.themeFamily !== report.family ||
    settings.themeFollowsSystem !== report.followsSystem ||
    settings.windowCanvasMode !== report.mode
  ) {
    settings.themeFamily = report.family;
    settings.themeFollowsSystem = report.followsSystem;
    settings.windowCanvasMode = report.mode;
    saveSettings(settings);
  }
  announceThemeAppearance();
});

// A chat window or the review card (which shows main's appearance, having no theme of its own).
ipcMain.handle('theme:appearance:get', (event) => {
  if (!isDictationSender(event) && !isDictationReviewSender(event)) return null;
  return themeAppearanceNow();
});

ipcMain.handle('dictation:anywhere:preview-focused', async (event, raw: unknown) => {
  if (!isDictationSender(event)) return false;
  if (!raw || typeof raw !== 'object') return false;
  const owner = BrowserWindow.fromWebContents(event.sender);
  const viewId = (raw as { viewId?: unknown }).viewId;
  return Boolean(
    owner && typeof viewId === 'string' && (await managedAppHasFocusedField(owner, viewId))
  );
});

ipcMain.handle('dictation:anywhere:preview-start', async (event, raw: unknown) => {
  if (!isDictationSender(event)) return false;
  if (!raw || typeof raw !== 'object') return false;
  const owner = BrowserWindow.fromWebContents(event.sender);
  const { viewId, privateConfirmed } = raw as { viewId?: unknown; privateConfirmed?: unknown };
  if (!owner || typeof viewId !== 'string' || typeof privateConfirmed !== 'boolean') return false;
  return await startAnywhere('preview', privateConfirmed, { owner, viewId });
});

ipcMain.handle('dictation:anywhere:review-get', (event) => {
  if (!isDictationReviewSender(event)) return null;
  return anywhereReviewPayload();
});

ipcMain.handle('dictation:anywhere:private-choice', (event, include: unknown) => {
  if (!isDictationReviewSender(event)) return false;
  if (!anywhereReviewPrivateChoice || typeof include !== 'boolean') return false;
  const resolve = anywhereReviewPrivateChoice;
  anywhereReviewPrivateChoice = null;
  anywhereReviewWindow?.hide();
  resolve(include);
  return true;
});

// **Retry** on the review card: the held recording is transcribed again, and a success writes
// the clipboard exactly as a first one does (the `finished` reply above). Only while the hold for
// the current dictation lasts, nothing else runs, and the policy and backend it began under hold.
function retryAnywhere(): boolean {
  const held = anywhereHeld;
  const captureWindow = anywhereCaptureWindow;
  if (!held || !anywhereReviewRetry) return false;
  const backend = anywhereBackendIdentity();
  if (
    Date.now() >= held.expiresAt ||
    held.generation !== anywhereGeneration ||
    !captureWindow ||
    captureWindow.isDestroyed() ||
    !anywhereCaptureReady ||
    !canStartAnywhere(
      anywhereState.phase,
      held.source,
      anywhereSettings.enabled && !anywhereOffRequested
    ) ||
    !laptopDictationCaptureAllowed() ||
    !backend ||
    !windowOnAnywhereBackend(captureWindow, backend)
  ) {
    endAnywhereHold();
    return false;
  }
  clearTimeout(held.timer);
  anywhereHeld = null;
  anywhereReviewRetry = false;
  anywhereReviewRevision += 1;
  // The card goes while the text comes; a success is the copy notification, and a failure
  // shows the card again.
  anywhereReviewWindow?.webContents.send('dictation:anywhere:review', anywhereReviewPayload());
  anywhereReviewWindow?.hide();
  anywhereState = nextAnywhereState(anywhereState, { type: 'retry', source: held.source });
  anywhereCaptureBlocker = powerSaveBlocker.start('prevent-app-suspension');
  captureWindow.webContents.send('dictation:anywhere:capture-command', { type: 'retry' });
  updateTrayMenu(getUpdateAvailable());
  return true;
}

ipcMain.handle('dictation:anywhere:review-retry', (event) => {
  if (!isDictationReviewSender(event)) return false;
  return retryAnywhere();
});

function copyDictationToClipboard(text: string): boolean {
  const board = anywhereClipboard();
  return copyAndVerify(text, board.write, board.read);
}

ipcMain.handle('dictation:copy-text', (event, text: unknown) => {
  if (!isDictationSender(event)) return false;
  return typeof text === 'string' && text.length > 0 && copyDictationToClipboard(text);
});

ipcMain.handle('dictation:anywhere:review-copy', (event, revision: unknown) => {
  if (!isDictationReviewSender(event)) return false;
  return copyShownReview(
    revision,
    anywhereReviewRevision,
    anywhereReviewText,
    anywhereReviewExpiresAt,
    Date.now(),
    copyDictationToClipboard,
    clearAnywhereReview
  );
});

ipcMain.handle('dictation:mic-status', (event) => {
  if (!isDictationSender(event) && !isDictationCaptureSender(event)) return 'unknown';
  if (process.platform !== 'darwin' && process.platform !== 'win32') return 'unknown';
  try {
    return normalizeMicAccessStatus(
      process.platform,
      systemPreferences.getMediaAccessStatus('microphone')
    );
  } catch {
    return 'unknown';
  }
});

// macOS asks only while the status is `not-determined`, so the prompt comes from
// the person's first click on a microphone and names Biorouter.
ipcMain.handle('dictation:mic-request', async (event) => {
  if (!isDictationSender(event) && !isDictationCaptureSender(event)) return false;
  if (process.platform !== 'darwin') return true;
  const status = systemPreferences.getMediaAccessStatus('microphone');
  if (status === 'granted') return true;
  if (status !== 'not-determined') return false;
  try {
    return await systemPreferences.askForMediaAccess('microphone');
  } catch {
    return false;
  }
});

ipcMain.handle('dictation:open-mic-settings', async (event) => {
  if (!isDictationSender(event)) return false;
  const url = micSettingsUrl(process.platform);
  if (!url) return false;
  await shell.openExternal(url);
  return true;
});

// Models > Speech models: Show in Finder, or Show in Explorer (DD-66). Only for a
// window whose daemon this app started, because an external backend's folder is on another
// computer. The renderer's `status.models_dir` is a hint and nothing more: main derives this
// account's folder itself, by the daemon's rule, and creates and opens that folder only when the
// hint names it (`utils/dictationModelsFolder.ts`, whose suite runs the rule on every OS). It is
// created when missing, since the air gapped path puts files there before any install (DD-24),
// and opens only when its real path is a plain folder, never a bundle `open` would launch, the
// test `open-directory-in-explorer` makes.
ipcMain.handle('dictation:show-models-folder', async (event, folder: unknown) => {
  if (!isDictationSender(event)) return false;
  const win = BrowserWindow.fromWebContents(event.sender);
  if (!win || !localBackendWindows.has(win.id)) return false;
  try {
    return await showDictationModelsFolder(
      folder,
      { platform: process.platform, env: process.env, homedir: os.homedir() },
      {
        mkdir: (target) => fs.mkdir(target, { recursive: true }),
        realpath: (target) => fs.realpath(target),
        isPlainDirectory,
        openPath: async (target) => {
          const error = await shell.openPath(target);
          if (error) console.error('Error opening the speech model folder:', error);
          return error;
        },
      }
    );
  } catch (error) {
    console.error('Error opening the speech model folder:', error);
    return false;
  }
});

// Windows that are arming, recording or transcribing; a restart for an update
// asks first while any is (MSG-RESTART-BUSY, `utils/dictationBusy.ts`
// `isDictationBusy`, which the updater imports from there, not from here).
ipcMain.on('dictation:busy', (event, busy: unknown) => {
  if (!isDictationSender(event)) return;
  setDictationBusy(event.sender, busy === true);
});

// Whether this window's context menu offers **Add to Biorouter dictionary…**:
// a window says `false` once its dictation status store reads managed
// `dictionary: false` (`components/dictionary/contextMenu.ts`).
ipcMain.on(DICTIONARY_OFFERED_CHANNEL, (event, offered: unknown) => {
  if (!isDictationSender(event)) return;
  setDictionaryOffered(event.sender, offered === true);
});

// Handle opening system notifications preferences
ipcMain.handle('open-notifications-settings', async () => {
  try {
    if (process.platform === 'darwin') {
      spawn('open', ['x-apple.systempreferences:com.apple.preference.notifications'], {
        windowsHide: true,
      });
      return true;
    } else if (process.platform === 'win32') {
      // Windows: Open notification settings in Settings app
      await shell.openExternal('ms-settings:notifications');
      return true;
    } else if (process.platform === 'linux') {
      // Linux: Try different desktop environments
      // GNOME
      try {
        spawn('gnome-control-center', ['notifications'], { windowsHide: true });
        return true;
      } catch {
        console.log('GNOME control center not found, trying other options');
      }

      // KDE Plasma
      try {
        spawn('systemsettings5', ['kcm_notifications'], { windowsHide: true });
        return true;
      } catch {
        console.log('KDE systemsettings5 not found, trying other options');
      }

      // XFCE
      try {
        spawn('xfce4-settings-manager', ['--socket-id=notifications'], { windowsHide: true });
        return true;
      } catch {
        console.log('XFCE settings manager not found, trying other options');
      }

      // Fallback: Try to open general settings
      try {
        spawn('gnome-control-center', [], { windowsHide: true });
        return true;
      } catch {
        console.warn('Could not find a suitable settings application for Linux');
        return false;
      }
    } else {
      console.warn(
        `Opening notification settings is not supported on platform: ${process.platform}`
      );
      return false;
    }
  } catch (error) {
    console.error('Error opening notification settings:', error);
    return false;
  }
});

// Handle wakelock setting
ipcMain.handle('set-wakelock', async (_event, enable: boolean, changeId?: unknown) =>
  settingChanges.once(
    'set-wakelock',
    changeId,
    enable,
    () => setWakelockNow(enable),
    (ok) => ok === true,
    () => true
  )
);

function setWakelockNow(enable: boolean): boolean {
  try {
    const settings = loadSettings();
    settings.enableWakelock = enable;
    saveSettings(settings);

    // Stop all existing power save blockers when disabling the setting
    if (!enable) {
      for (const [windowId, blockerId] of windowPowerSaveBlockers.entries()) {
        try {
          powerSaveBlocker.stop(blockerId);
          console.log(
            `[Main] Stopped power save blocker ${blockerId} for window ${windowId} due to wakelock setting disabled`
          );
        } catch (error) {
          console.error(
            `[Main] Failed to stop power save blocker ${blockerId} for window ${windowId}:`,
            error
          );
        }
      }
      windowPowerSaveBlockers.clear();
    }

    return true;
  } catch (error) {
    console.error('Error setting wakelock:', error);
    return false;
  }
}

ipcMain.handle('get-wakelock-state', () => {
  try {
    const settings = loadSettings();
    return settings.enableWakelock ?? false;
  } catch (error) {
    console.error('Error getting wakelock state:', error);
    return false;
  }
});

ipcMain.handle('set-spellcheck', async (_event, enable: boolean, changeId?: unknown) =>
  settingChanges.once(
    'set-spellcheck',
    changeId,
    enable,
    () => setSpellcheckNow(enable),
    (ok) => ok === true,
    () => true
  )
);

function setSpellcheckNow(enable: boolean): boolean {
  try {
    const settings = loadSettings();
    settings.spellcheckEnabled = enable;
    saveSettings(settings);
    return true;
  } catch (error) {
    console.error('Error setting spellcheck:', error);
    return false;
  }
}

ipcMain.handle('get-spellcheck-state', () => {
  try {
    const settings = loadSettings();
    return settings.spellcheckEnabled ?? true;
  } catch (error) {
    console.error('Error getting spellcheck state:', error);
    return true;
  }
});

// Add file/directory selection handler
ipcMain.handle('select-file-or-directory', async (_event, defaultPath?: string) => {
  if (process.env.PLAYWRIGHT_SELECT_PATH) {
    return process.env.PLAYWRIGHT_SELECT_PATH;
  }

  const dialogOptions: OpenDialogOptions = {
    properties: process.platform === 'darwin' ? ['openFile', 'openDirectory'] : ['openFile'],
  };

  // Set default path if provided
  if (defaultPath) {
    // Expand tilde to home directory
    const expandedPath = expandTilde(defaultPath);

    // Check if the path exists
    try {
      const stats = await fs.stat(expandedPath);
      if (stats.isDirectory()) {
        dialogOptions.defaultPath = expandedPath;
      } else {
        dialogOptions.defaultPath = path.dirname(expandedPath);
      }
      // eslint-disable-next-line @typescript-eslint/no-unused-vars
    } catch (error) {
      // If path doesn't exist, fall back to home directory and log error
      console.error(`Default path does not exist: ${expandedPath}, falling back to home directory`);
      dialogOptions.defaultPath = os.homedir();
    }
  }

  const result = (await dialog.showOpenDialog(dialogOptions)) as unknown as OpenDialogReturnValue;

  if (!result.canceled && result.filePaths.length > 0) {
    return result.filePaths[0];
  }
  return null;
});

// Import session: open native file dialog, read JSON, return content
ipcMain.handle('import-session-file', async () => {
  const result = (await dialog.showOpenDialog({
    properties: ['openFile'],
    filters: [{ name: 'JSON', extensions: ['json'] }],
  })) as unknown as OpenDialogReturnValue;

  if (result.canceled || result.filePaths.length === 0) return null;
  return fs.readFile(result.filePaths[0], 'utf-8');
});

// IPC handler to save data URL to a temporary file
ipcMain.handle('save-data-url-to-temp', async (_event, dataUrl: string, uniqueId: string) => {
  console.log(`[Main] Received save-data-url-to-temp for ID: ${uniqueId}`);
  try {
    // Input validation for uniqueId - only allow alphanumeric characters and hyphens
    if (!uniqueId || !/^[a-zA-Z0-9-]+$/.test(uniqueId) || uniqueId.length > 50) {
      console.error('[Main] Invalid uniqueId format received.');
      return { id: uniqueId, error: 'Invalid uniqueId format' };
    }

    // Input validation for dataUrl. The 10 MB cap (matching the renderer-side
    // image limit ~5 MB after base64 overhead) caused main-process heap spikes
    // when users rapidly pasted screenshots — every IPC call materializes the
    // entire string in main via structured clone before validation. Drop to
    // 4 MB (≈3 MB image payload), which still covers typical screenshots.
    if (!dataUrl || typeof dataUrl !== 'string' || dataUrl.length > 4 * 1024 * 1024) {
      console.error('[Main] Invalid or too large data URL received.');
      return { id: uniqueId, error: 'Invalid or too large data URL' };
    }

    const tempDir = await ensureTempDirExists();
    const matches = dataUrl.match(/^data:(image\/(png|jpeg|jpg|gif|webp));base64,(.*)$/);

    if (!matches || matches.length < 4) {
      console.error('[Main] Invalid data URL format received.');
      return { id: uniqueId, error: 'Invalid data URL format or unsupported image type' };
    }

    const imageExtension = matches[2]; // e.g., "png", "jpeg"
    const base64Data = matches[3];

    // Validate base64 data
    if (!base64Data || !/^[A-Za-z0-9+/]*={0,2}$/.test(base64Data)) {
      console.error('[Main] Invalid base64 data received.');
      return { id: uniqueId, error: 'Invalid base64 data' };
    }

    const buffer = Buffer.from(base64Data, 'base64');

    // Validate image size (max 5MB)
    if (buffer.length > 3 * 1024 * 1024) {
      console.error('[Main] Image too large.');
      return { id: uniqueId, error: 'Image too large (max 3MB)' };
    }

    const randomString = crypto.randomBytes(8).toString('hex');
    const fileName = `pasted-${uniqueId}-${randomString}.${imageExtension}`;
    const filePath = path.join(tempDir, fileName);

    // Ensure the resolved path is still within the temp directory
    const resolvedPath = path.resolve(filePath);
    const resolvedTempDir = path.resolve(tempDir);
    if (!resolvedPath.startsWith(resolvedTempDir + path.sep)) {
      console.error('[Main] Attempted path traversal detected.');
      return { id: uniqueId, error: 'Invalid file path' };
    }

    await fs.writeFile(filePath, buffer, { mode: 0o600 });
    console.log(`[Main] Saved image for ID ${uniqueId} to: ${filePath}`);
    return { id: uniqueId, filePath: filePath };
  } catch (error) {
    console.error(`[Main] Failed to save image to temp for ID ${uniqueId}:`, error);
    return { id: uniqueId, error: error instanceof Error ? error.message : 'Failed to save image' };
  }
});

// IPC handler to serve temporary image files
ipcMain.handle('get-temp-image', async (_event, filePath: string) => {
  try {
    const { buffer, mimeType } = await readTrustedTempImage(filePath, 16 * 1024 * 1024);
    return `data:${mimeType};base64,${buffer.toString('base64')}`;
  } catch {
    return null;
  }
});
ipcMain.on('delete-temp-file', async (_event, filePath: string) => {
  console.log(`[Main] Received delete-temp-file for path: ${filePath}`);

  // Input validation
  if (!filePath || typeof filePath !== 'string') {
    console.warn('[Main] Invalid file path provided for deletion');
    return;
  }

  // Ensure the path is within the designated temp directory, or the agent capture folder (a
  // panel capture the renderer drops because the panel changed while it was taken).
  const resolvedPath = path.resolve(filePath);
  const tempRoot = [biorouterTempDir, agentCaptureDir()].find((root) =>
    resolvedPath.startsWith(path.resolve(root) + path.sep)
  );

  if (!tempRoot) {
    console.warn(`[Main] Attempted to delete file outside designated temp directory: ${filePath}`);
    return;
  }

  try {
    // Check if it's a regular file first, before trying realpath
    const stats = await fs.lstat(filePath);
    if (!stats.isFile()) {
      console.warn(`[Main] Not a regular file, refusing to delete: ${filePath}`);
      return;
    }

    // Get the real paths for both the temp directory and the file to handle symlinks properly
    let actualPath = filePath;

    try {
      const realTempDir = await fs.realpath(tempRoot);
      const realPath = await fs.realpath(filePath);

      // Double-check that the real path is still within our real temp directory
      if (!realPath.startsWith(realTempDir + path.sep)) {
        console.warn(
          `[Main] Real path is outside designated temp directory: ${realPath} not in ${realTempDir}`
        );
        return;
      }
      actualPath = realPath;
    } catch (realpathError) {
      // If realpath fails, use the original path validation
      console.log(
        `[Main] realpath failed for ${filePath}, using original path validation:`,
        realpathError instanceof Error ? realpathError.message : String(realpathError)
      );
    }

    await fs.unlink(actualPath);
    console.log(`[Main] Deleted temp file: ${filePath}`);
  } catch (error) {
    if (error && typeof error === 'object' && 'code' in error && error.code !== 'ENOENT') {
      // ENOENT means file doesn't exist, which is fine
      console.error(`[Main] Failed to delete temp file: ${filePath}`, error);
    } else {
      console.log(`[Main] Temp file already deleted or not found: ${filePath}`);
    }
  }
});

function tempImageMimeType(filePath: string): string | null {
  const extension = path.extname(filePath).slice(1).toLowerCase();
  if (!['png', 'jpg', 'jpeg', 'gif', 'webp'].includes(extension)) return null;
  return IMAGE_MIME_TYPES[extension] ?? null;
}

function hasImageSignature(buffer: Buffer, mimeType: string): boolean {
  if (mimeType === 'image/png')
    return buffer.subarray(0, 8).equals(Buffer.from('89504e470d0a1a0a', 'hex'));
  if (mimeType === 'image/jpeg') return buffer[0] === 0xff && buffer[1] === 0xd8;
  if (mimeType === 'image/gif') return buffer.subarray(0, 4).toString('ascii') === 'GIF8';
  return (
    mimeType === 'image/webp' &&
    buffer.subarray(0, 4).toString('ascii') === 'RIFF' &&
    buffer.subarray(8, 12).toString('ascii') === 'WEBP'
  );
}

async function readTrustedTempImage(filePath: string, maxBytes: number) {
  if (!filePath || typeof filePath !== 'string') {
    throw new Error('Invalid file path provided');
  }
  const resolvedPath = path.resolve(filePath);
  const resolvedTempDir = path.resolve(biorouterTempDir);
  if (!resolvedPath.startsWith(resolvedTempDir + path.sep)) {
    throw new Error('File path is outside the designated temp directory');
  }
  const linkStats = await fs.lstat(resolvedPath);
  if (!linkStats.isFile() || linkStats.isSymbolicLink()) {
    throw new Error('Path is not a regular file');
  }
  const realTempDir = await fs.realpath(biorouterTempDir);
  const realPath = await fs.realpath(resolvedPath);
  if (!realPath.startsWith(realTempDir + path.sep)) {
    throw new Error('File path resolves outside the designated temp directory');
  }
  const mimeType = tempImageMimeType(realPath);
  if (!mimeType) {
    throw new Error('Unsupported image type');
  }
  const handle = await fs.open(
    realPath,
    fsSync.constants.O_RDONLY | (fsSync.constants.O_NOFOLLOW ?? 0)
  );
  try {
    const stats = await handle.stat().catch(async (error) => {
      await handle.close();
      throw error;
    });
    if (!stats.isFile() || stats.size <= 0 || stats.size > maxBytes) {
      throw new Error('Temporary image exceeds the allowed size');
    }
    const buffer = await handle.readFile();
    if (!hasImageSignature(buffer, mimeType)) throw new Error('Invalid image content');
    return { buffer, mimeType };
  } finally {
    await handle.close();
  }
}

// IPC handler to read a temporary image file and return raw base64 + mimeType
ipcMain.handle('read-temp-image-as-base64', async (_event, filePath: string) => {
  const { buffer, mimeType } = await readTrustedTempImage(filePath, 8 * 1024 * 1024);
  return { data: buffer.toString('base64'), mimeType };
});

ipcMain.handle('check-ollama', async () => {
  try {
    return new Promise((resolve) => {
      // Run `ps` and filter for "ollama"
      // `ps` and `grep` are POSIX tools, but Git for Windows puts `ps.exe`
      // and `grep.exe` on PATH on plenty of developer machines, where they
      // resolve and each pop a console window. Hidden rather than guarded by
      // platform, so the flag survives the handler being reached from anywhere.
      const ps = spawn('ps', ['aux'], { windowsHide: true });
      const grep = spawn('grep', ['-iw', '[o]llama'], { windowsHide: true });

      let output = '';
      let errorOutput = '';

      // Pipe ps output to grep
      ps.stdout.pipe(grep.stdin);

      grep.stdout.on('data', (data) => {
        output += data.toString();
      });

      grep.stderr.on('data', (data) => {
        errorOutput += data.toString();
      });

      grep.on('close', (code) => {
        if (code !== null && code !== 0 && code !== 1) {
          // grep returns 1 when no matches found
          console.error('Error executing grep command:', errorOutput);
          return resolve(false);
        }

        console.log('Raw stdout from ps|grep command:', output);
        const trimmedOutput = output.trim();
        console.log('Trimmed stdout:', trimmedOutput);

        const isRunning = trimmedOutput.length > 0;
        resolve(isRunning);
      });

      ps.on('error', (error) => {
        console.error('Error executing ps command:', error);
        resolve(false);
      });

      grep.on('error', (error) => {
        console.error('Error executing grep command:', error);
        resolve(false);
      });

      // Close ps stdin when done
      ps.stdout.on('end', () => {
        grep.stdin.end();
      });
    });
  } catch (err) {
    console.error('Error checking for Ollama:', err);
    return false;
  }
});

ipcMain.handle('read-file', async (event, filePath) => {
  const expandedPath = expandBiorouterPath(filePath);
  try {
    const resolvedPath = path.resolve(expandedPath);
    if (!isAllowedFilePath(resolvedPath, workingDirForSender(event))) {
      throw new Error(`Access denied: path '${resolvedPath}' is outside allowed directories`);
    }
    // Single fs.readFile path for all platforms. The previous `spawn('cat')`
    // fallback added an extra process per call (FD + PID pressure) for no
    // benefit — fs.readFile is faster and doesn't depend on `cat` being on
    // PATH inside the Electron environment.
    const buffer = await fs.readFile(expandedPath);
    return { file: buffer.toString('utf8'), filePath: expandedPath, error: null, found: true };
  } catch (error) {
    const fileError = error as { code?: string };
    if (fileError.code !== 'ENOENT') {
      console.error('Error reading file:', error);
    }
    return { file: '', filePath: expandedPath, error, found: false };
  }
});

/**
 * A PNG of a rectangle of this window, written to the temp dir.
 *
 * `capturePage` is a **compositor** grab, not a DOM walk, and that is the whole
 * reason this exists: the artifact preview is a `srcdoc` iframe sandboxed
 * without `allow-same-origin`, and the embedded browser is a separate native
 * view — neither is reachable by html2canvas or any of its relatives, which
 * re-render the DOM from the host's side. Verified against this exact Electron:
 * a lime rect painted inside a sandboxed frame comes back lime.
 *
 * The bytes go to a file rather than across IPC because the same image has to
 * reach the agent, and the workspace channel caps an inbound frame at 128 KiB.
 */
ipcMain.handle(
  'capture-region',
  async (
    event,
    payload: {
      x: number;
      y: number;
      width: number;
      height: number;
      label?: string;
      containment?: { x: number; y: number; width: number; height: number };
    }
  ) => {
    const window = BrowserWindow.fromWebContents(event.sender);
    if (!window) return null;
    // The checks (finite, at most 8192 a side and 32 million pixels, inside the window and the
    // containment rectangle) and the grab are `copy-region`'s too: `utils/regionCapture.ts`.
    const image = await captureValidatedRegion(window, payload);
    if (!image) return null;

    // A capture of the panel for the agent goes where the daemon reads it; anything else (an
    // annotation the person sends with a message) is a pasted image like any other.
    const dir =
      payload.label === 'panel' ? await ensureAgentCaptureDir() : await ensureTempDirExists();
    const safeLabel = (payload.label ?? 'region').replace(/[^a-zA-Z0-9-]/g, '').slice(0, 24);
    const filePath = path.join(
      dir,
      `capture-${safeLabel || 'region'}-${crypto.randomBytes(6).toString('hex')}.png`
    );
    await fs.writeFile(filePath, image.toPNG(), { mode: 0o600 });
    const size = image.getSize();
    return { path: filePath, width: size.width, height: size.height };
  }
);

/**
 * Copy image (context.md 7): a rectangle of this window, or an image file the panel may read, to
 * the clipboard as a picture. No file is written. Only the window's own page may ask.
 */
ipcMain.handle('copy-region', async (event, payload: unknown) => {
  const window = appFrameOwner(event);
  if (!window) return false;
  return copyRegionToClipboard(window, payload, (image) => clipboard.writeImage(image));
});

/** An image file's bytes for the clipboard: a plain file, not a link, at most `maxBytes`. */
async function readImageFileBounded(filePath: string, maxBytes: number): Promise<Buffer | null> {
  const handle = await fs.open(
    filePath,
    fsSync.constants.O_RDONLY | (fsSync.constants.O_NOFOLLOW ?? 0)
  );
  try {
    const stats = await handle.stat();
    if (!stats.isFile() || stats.size > maxBytes) return null;
    return await readFileHandleBounded(handle, maxBytes);
  } finally {
    await handle.close();
  }
}

ipcMain.handle('copy-image-file', async (event, payload: unknown) => {
  const window = appFrameOwner(event);
  if (!window) return false;
  const requested = (payload as { path?: unknown } | null)?.path;
  if (typeof requested !== 'string' || requested.trim() === '') return false;
  const resolvedPath = path.resolve(expandBiorouterPath(requested));
  if (
    !(await isPanelReadable(
      event,
      resolvedPath,
      isAllowedFilePath(resolvedPath, workingDirForSender(event))
    ))
  ) {
    return false;
  }
  return copyImageFileToClipboard(resolvedPath, ARTIFACT_PREVIEW_MAX_BYTES, {
    readBounded: readImageFileBounded,
    createImage: (bytes) => nativeImage.createFromBuffer(bytes),
    writeImage: (image) => clipboard.writeImage(image),
  });
});

// ── Files for the side panel (context.md 5 to 7, panel.md 20) ─────────────────
//
// `window.electron.panelFiles`. Every handler answers only the window's own page
// (`appFrameOwner`): not a page in the browser, not a popup, not another window. Refused and
// missing answer alike, so a listing never tells whether a path exists outside what the panel
// may read.

/** Paths one `panel-files:watch` may name; past the limits of `panelWatcher` they are polled. */
const MAX_PANEL_WATCH_REQUESTS = 128;
const PANEL_WATCH_ADMIT_CONCURRENCY = 16;

ipcMain.handle('panel-files:list', async (event, requested: unknown) => {
  if (!appFrameOwner(event)) return { found: false };
  if (typeof requested !== 'string' || requested.trim() === '') return { found: false };
  const resolvedPath = path.resolve(expandBiorouterPath(requested));
  if (
    !(await isPanelReadable(
      event,
      resolvedPath,
      isAllowedFilePath(resolvedPath, workingDirForSender(event))
    ))
  ) {
    return { found: false };
  }
  return listPanelFolder(resolvedPath);
});

// Text only: it never reads the disk, so it never says whether the path exists. `~` is read as
// the home folder (`expandBiorouterPath` would also ask the disk whether `~/x` exists, to try
// `/x`; a person typing `~` means home). The readers still apply `expandBiorouterPath`.
ipcMain.handle('panel-files:resolve', (event, payload: unknown) => {
  if (!appFrameOwner(event)) return '';
  const { typed, base } = (payload ?? {}) as { typed?: unknown; base?: unknown };
  if (typeof typed !== 'string') return '';
  return resolveTypedPanelPath(typed.slice(0, 4096), typeof base === 'string' ? base : null, {
    home: os.homedir(),
    platform: process.platform,
  });
});

// The native dialog, on this window; main records the choice as a grant itself, so the page can
// never name a path to grant.
ipcMain.handle('panel-files:choose', async (event, payload: unknown) => {
  const window = appFrameOwner(event);
  if (!window) return null;
  const { kind, near } = (payload ?? {}) as { kind?: unknown; near?: unknown };
  if (kind !== 'file' && kind !== 'folder') return null;
  let defaultPath: string | undefined;
  if (typeof near === 'string' && near.trim() !== '') {
    const candidate = path.resolve(expandBiorouterPath(near));
    if (path.isAbsolute(candidate)) defaultPath = candidate;
  }
  const result = await dialog.showOpenDialog(window, {
    properties: kind === 'folder' ? ['openDirectory'] : ['openFile'],
    defaultPath,
  });
  if (result.canceled || result.filePaths.length === 0 || window.isDestroyed()) return null;
  return panelReadGrants.grant(window.id, result.filePaths[0]);
});

// The path preload read from a dropped `File` (`webUtils.getPathForFile`, empty for a `File` a
// page made). This channel is not on `window.electron`: only `grantDropped(file)` is.
ipcMain.handle('panel-files:grant-dropped', async (event, dropped: unknown) => {
  const window = appFrameOwner(event);
  if (!window || typeof dropped !== 'string' || dropped.length > 4096) return null;
  return panelReadGrants.grant(window.id, dropped);
});

ipcMain.handle('panel-files:open-default', async (event, requested: unknown) => {
  if (!appFrameOwner(event)) return;
  if (typeof requested !== 'string' || requested.trim() === '') return;
  const resolvedPath = path.resolve(expandBiorouterPath(requested));
  if (
    !(await isPanelReadable(
      event,
      resolvedPath,
      isAllowedFilePath(resolvedPath, workingDirForSender(event))
    ))
  ) {
    return;
  }
  // As `open-directory-in-explorer`: a plain folder opens the file manager; anything else is
  // handed to whatever the system runs for it, so the person is asked first.
  if (!(await isPlainDirectory(resolvedPath))) {
    if (!(await confirmSystemHandlerOpen(event, resolvedPath))) return;
  }
  const error = await shell.openPath(resolvedPath);
  if (error) console.error('Error opening a panel file in its default app:', error);
});

ipcMain.handle('panel-files:watch', async (event, payload: unknown) => {
  const window = appFrameOwner(event);
  if (!window) return;
  const windowId = window.id;
  const requested = (payload as { paths?: unknown } | null)?.paths;
  const requests = Array.isArray(requested) ? requested.slice(0, MAX_PANEL_WATCH_REQUESTS) : [];
  const generation = (panelWatchGenerations.get(windowId) ?? 0) + 1;
  panelWatchGenerations.set(windowId, generation);
  const readable = panelReadableForBatch(event);
  const admitted = await mapWithConcurrency(requests, PANEL_WATCH_ADMIT_CONCURRENCY, (request) =>
    admitPanelWatch(request, {
      resolve: (requested) => path.resolve(expandBiorouterPath(requested)),
      readable,
      lstat: (candidate) => fs.lstat(candidate),
      canonicalize: (candidate) => canonicalizeForContainmentAsync(candidate),
    })
  );
  if (panelWatchGenerations.get(windowId) !== generation || window.isDestroyed()) return;
  if (!window.isVisible() || window.isMinimized()) panelWatcher.pause(windowId);
  else panelWatcher.resume(windowId);
  panelWatcher.setWanted(
    windowId,
    admitted.filter((target): target is PanelWatchTarget => target !== null)
  );
});

/**
 * A window's side panel files follow its life: a hidden or minimised window watches nothing and
 * looks once when it shows or gains focus; a navigation or crash of its page drops the watched
 * set (the page sends a new one); closing the window drops the set and the grants. A reload
 * keeps the grants, as the panel keeps its tabs.
 */
function registerPanelFilesOwner(window: BrowserWindow, windowId: number): void {
  window.on('hide', () => panelWatcher.pause(windowId));
  window.on('minimize', () => panelWatcher.pause(windowId));
  window.on('show', () => panelWatcher.resume(windowId));
  window.on('restore', () => panelWatcher.resume(windowId));
  window.on('focus', () => panelWatcher.refresh(windowId));
  const contents = window.webContents;
  contents.on('did-start-navigation', (details) => {
    if (!details.isMainFrame || details.isSameDocument) return;
    panelWatchGenerations.delete(windowId);
    panelWatcher.forget(windowId);
  });
  contents.on('render-process-gone', () => {
    panelWatchGenerations.delete(windowId);
    panelWatcher.forget(windowId);
  });
  window.on('closed', () => {
    panelWatchGenerations.delete(windowId);
    panelWatcher.forget(windowId);
    panelReadGrants.forget(windowId);
  });
}

// ── Embedded browser (the artifact panel's live web view) ────────────────────
//
// Every handler resolves the owning window from the *event sender*, and answers only that
// window's own renderer (`browserOwnerWindow`): a page in the browser has no preload and so no
// IPC at all, and a popup window it opened has none either, so this is the window's chrome
// talking. The main registry keys renderer view ids by that owner, so an identical React id in
// a second window cannot drive, read, capture, or destroy the first window's view.
//
// An app link is answered once this window's preview backend is bound, which for a shared
// daemon waits on the daemon naming its own listener (`bindWindowAppPreview`): a chat reopened
// as the window starts would otherwise show its app as an external page. ⚠ `create` below stays
// synchronous and reads the bound backend as it is: the renderer asks this first, and sends
// `set-visible` and `set-bounds` right behind `create`, which must find the view already made.

// BB-06 and the Electron tests (`tests/e2e/biorouter-browser.spec.ts`): fixture host names and
// dialog-free downloads exist only in an unpackaged app run with BIOROUTER_E2E=1.
{
  const testHooks = browserTestHooksEnabled(process.env, app.isPackaged);
  configureBrowserTestHosts(process.env.BIOROUTER_BROWSER_TEST_HOSTS, testHooks);
  configureBrowserTestDownloads(
    testHooks ? (process.env.BIOROUTER_BROWSER_TEST_DOWNLOAD_DIR ?? null) : null
  );
  // The dev renderer's own server is never a page the browser may open.
  if (MAIN_WINDOW_VITE_DEV_SERVER_URL) {
    reserveLocalPort(new URL(MAIN_WINDOW_VITE_DEV_SERVER_URL).port);
  }
}

function browserOwnerWindow(event: Electron.IpcMainInvokeEvent): BrowserWindow | null {
  const window = BrowserWindow.fromWebContents(event.sender);
  return window && window.webContents === event.sender ? window : null;
}

function isViewId(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0 && value.length <= 200;
}

// BB-10 and BB-11: one Biorouter Browser operation the daemon sent through this window's
// workspace socket. The renderer checks the chat is on screen in this window and forwards the
// frame here; main drives the chat's own agent tabs of THIS window through
// `webContents.debugger`, and no other caller (a page, a popup, another window) can reach it.
function agentBrowserRequest(payload: unknown): BrowserAgentRequest | null {
  if (!payload || typeof payload !== 'object') return null;
  const p = payload as Record<string, unknown>;
  const text = (value: unknown) =>
    typeof value === 'string' && value.length > 0 && value.length <= 200;
  if (!text(p.requestId) || !text(p.sessionId)) return null;
  if (typeof p.op !== 'string' || !BROWSER_AGENT_OPS.has(p.op)) return null;
  if (!p.args || typeof p.args !== 'object' || Array.isArray(p.args)) return null;
  if (p.grant !== 'observe' && p.grant !== 'act') return null;
  if (p.tier !== 'public' && p.tier !== 'private') return null;
  const deadline = Number(p.deadlineMs);
  if (!Number.isFinite(deadline) || deadline <= 0) return null;
  let downloadDir: string | undefined;
  if (p.downloadDir !== undefined && p.downloadDir !== null) {
    if (typeof p.downloadDir !== 'string' || !path.isAbsolute(p.downloadDir)) return null;
    downloadDir = path.normalize(p.downloadDir);
  }
  // The chat's panel as the renderer saw it (context.md 4.1): copied here or lost on the way to
  // the driver. A request without them is refused, never read as "no panel".
  const panel = agentPanelRequestFields(p);
  if (!panel) return null;
  return {
    requestId: p.requestId as string,
    sessionId: p.sessionId as string,
    op: p.op as BrowserAgentOp,
    args: p.args as Record<string, unknown>,
    grant: p.grant,
    tier: p.tier,
    deadlineMs: deadline,
    downloadDir,
    ...panel,
  };
}

/** A screenshot goes where the daemon's capture reader accepts it (PP-07, pixels out of band). */
async function writeAgentScreenshot(png: Buffer): Promise<string> {
  const dir = await ensureAgentCaptureDir();
  const filePath = path.join(dir, `browser-shot-${crypto.randomBytes(6).toString('hex')}.png`);
  await fs.writeFile(filePath, png, { mode: 0o600 });
  return filePath;
}

function resizeAgentScreenshot(png: Buffer, maxWidth: number, maxHeight: number): Buffer {
  const image = nativeImage.createFromBuffer(png);
  const { width, height } = image.getSize();
  const scale = Math.min(1, maxWidth / Math.max(1, width), maxHeight / Math.max(1, height));
  if (scale >= 1) return png;
  return image
    .resize({
      width: Math.max(1, Math.round(width * scale)),
      height: Math.max(1, Math.round(height * scale)),
      quality: 'good',
    })
    .toPNG();
}

ipcMain.handle('biorouter-browser:agent', async (event, payload: unknown) => {
  const window = browserOwnerWindow(event);
  if (!window) return { ok: false, detail: 'This window cannot drive the browser.' };
  const request = agentBrowserRequest(payload);
  if (!request) return { ok: false, detail: 'The browser operation was malformed.' };
  return runAgentBrowserOperation(window, request, {
    writeScreenshot: writeAgentScreenshot,
    resizePng: resizeAgentScreenshot,
  });
});

ipcMain.handle('biorouter-browser:agent-cancel', (event, payload: { requestId?: unknown }) => {
  const window = browserOwnerWindow(event);
  if (!window || typeof payload?.requestId !== 'string' || payload.requestId.length > 200) {
    return false;
  }
  return cancelAgentBrowserOperation(payload.requestId);
});

ipcMain.handle('embedded-browser:is-managed-app-url', async (event, payload: { url: string }) => {
  const window = browserOwnerWindow(event);
  if (!window || typeof payload?.url !== 'string' || !localAppPageId(payload.url)) return false;
  const backend = await windowAppPreviewBackend(window);
  return Boolean(managedAppPreviewScope(payload.url, backend));
});

ipcMain.handle(
  'embedded-browser:create',
  (event, payload: { viewId: string; url: string; managedOnly?: boolean }) => {
    const window = browserOwnerWindow(event);
    if (
      !window ||
      !isViewId(payload?.viewId) ||
      typeof payload.url !== 'string' ||
      (payload.managedOnly !== undefined && typeof payload.managedOnly !== 'boolean')
    )
      return null;
    return createEmbeddedBrowser(
      window,
      payload.viewId,
      payload.url,
      (state) => {
        if (!event.sender.isDestroyed()) {
          event.sender.send('embedded-browser:state', { viewId: payload.viewId, state });
        }
      },
      managedAppPreviewBackends.get(window.id),
      payload.managedOnly === true
    );
  }
);

ipcMain.handle(
  'embedded-browser:set-bounds',
  (event, payload: { viewId: string; bounds: EmbeddedBrowserBounds }) => {
    const window = browserOwnerWindow(event);
    if (window && isViewId(payload?.viewId) && payload.bounds) {
      setEmbeddedBrowserBounds(window, payload.viewId, payload.bounds);
    }
  }
);

ipcMain.handle(
  'embedded-browser:set-visible',
  (event, payload: { viewId: string; visible: boolean }) => {
    const window = browserOwnerWindow(event);
    if (window && isViewId(payload?.viewId)) {
      setEmbeddedBrowserVisible(window, payload.viewId, payload.visible === true);
    }
  }
);

ipcMain.handle('embedded-browser:navigate', (event, payload: { viewId: string; url: string }) => {
  const window = browserOwnerWindow(event);
  return window && isViewId(payload?.viewId) && typeof payload.url === 'string'
    ? navigateEmbeddedBrowser(window, payload.viewId, payload.url)
    : false;
});

ipcMain.handle(
  'embedded-browser:control',
  (
    event,
    payload: { viewId: string; action: 'back' | 'forward' | 'reload' | 'stop' | 'reload-if-idle' }
  ) => {
    const window = browserOwnerWindow(event);
    if (
      !window ||
      !isViewId(payload?.viewId) ||
      !['back', 'forward', 'reload', 'stop', 'reload-if-idle'].includes(payload.action)
    )
      return false;
    return controlEmbeddedBrowser(window, payload.viewId, payload.action);
  }
);

/**
 * Text and pixels from the embedded browser.
 *
 * ⚠ These exist *separately* from `capture-region` because a `WebContentsView`
 * is its own `WebContents`, a sibling native layer rather than part of the host
 * page. `capturePage` on the window composites the window's own document —
 * including sandboxed iframes, which is verified — but **not** a child view. A
 * live page therefore has to be captured through its own contents.
 */
ipcMain.handle(
  'embedded-browser:read-text',
  async (event, payload: { viewId: string; maxChars?: number }) => {
    const window = browserOwnerWindow(event);
    if (!window || !isViewId(payload?.viewId)) return null;
    const requested = payload.maxChars ?? 20_000;
    const limit = Number.isFinite(requested)
      ? Math.min(40_000, Math.max(0, Math.floor(requested)))
      : 20_000;
    return readEmbeddedBrowserText(window, payload.viewId, limit);
  }
);

ipcMain.handle('embedded-browser:capture', async (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  if (!window || !isViewId(payload?.viewId)) return null;
  const shot = await captureEmbeddedBrowser(window, payload.viewId);
  if (!shot) return null;
  // Only `workspace_read_panel` asks for this, so it goes where the daemon reads it.
  const dir = await ensureAgentCaptureDir();
  const filePath = path.join(dir, `capture-page-${crypto.randomBytes(6).toString('hex')}.png`);
  await fs.writeFile(filePath, shot.png, { mode: 0o600 });
  return {
    path: filePath,
    width: shot.width,
    height: shot.height,
    sourceRevision: shot.sourceRevision,
  };
});

ipcMain.handle('embedded-browser:clear-data', async (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  return window && isViewId(payload?.viewId)
    ? clearEmbeddedBrowserData(window, payload.viewId)
    : false;
});

// BB-01: hiding a tab when the panel shows something else keeps it; destroy ends it.
ipcMain.handle('embedded-browser:release', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  if (window && isViewId(payload?.viewId)) releaseEmbeddedBrowser(window, payload.viewId);
});

ipcMain.handle('embedded-browser:claim', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  return window && isViewId(payload?.viewId) ? claimEmbeddedBrowser(window, payload.viewId) : false;
});

ipcMain.handle('embedded-browser:destroy', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  if (window && isViewId(payload?.viewId)) destroyEmbeddedBrowser(window, payload.viewId);
});

ipcMain.handle(
  'embedded-browser:zoom',
  (event, payload: { viewId: string; direction: 'in' | 'out' | 'reset' }) => {
    const window = browserOwnerWindow(event);
    if (
      !window ||
      !isViewId(payload?.viewId) ||
      !['in', 'out', 'reset'].includes(payload.direction)
    )
      return null;
    return zoomEmbeddedBrowser(window, payload.viewId, payload.direction);
  }
);

ipcMain.handle(
  'embedded-browser:find',
  (event, payload: { viewId: string; text: string; forward?: boolean; findNext?: boolean }) => {
    const window = browserOwnerWindow(event);
    if (!window || !isViewId(payload?.viewId) || typeof payload.text !== 'string') return false;
    return findInEmbeddedBrowser(window, payload.viewId, payload.text, {
      forward: payload.forward !== false,
      findNext: payload.findNext === true,
    });
  }
);

ipcMain.handle('embedded-browser:stop-find', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  if (window && isViewId(payload?.viewId)) stopFindInEmbeddedBrowser(window, payload.viewId);
});

ipcMain.handle('embedded-browser:dismiss-notice', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  if (window && isViewId(payload?.viewId)) dismissEmbeddedBrowserNotice(window, payload.viewId);
});

ipcMain.handle('embedded-browser:show-download', (event, payload: { viewId: string }) => {
  const window = browserOwnerWindow(event);
  return window && isViewId(payload?.viewId)
    ? showEmbeddedBrowserDownload(window, payload.viewId)
    : false;
});

ipcMain.handle(
  'embedded-browser:bookmark',
  (event, payload: { viewId: string; bookmarked: boolean }) => {
    const window = browserOwnerWindow(event);
    if (!window || !isViewId(payload?.viewId) || typeof payload.bookmarked !== 'boolean')
      return false;
    return setEmbeddedBrowserBookmark(window, payload.viewId, payload.bookmarked);
  }
);

ipcMain.handle('embedded-browser:bookmarks', (event) =>
  browserOwnerWindow(event) ? embeddedBrowserBookmarks() : []
);

ipcMain.handle('embedded-browser:suggest', (event, payload: { query: string }) =>
  browserOwnerWindow(event) && typeof payload?.query === 'string'
    ? embeddedBrowserSuggestions(payload.query)
    : []
);

ipcMain.handle('embedded-browser:search-engine', (event) =>
  browserOwnerWindow(event) ? embeddedBrowserSearchEngine() : null
);

// What a chat's agent may see and do in the side panel's pages, and the person's answers about
// them (context.md 4): `utils/panelPages.ts`, answering only the window's own renderer.
registerPanelPages({ browserOwnerWindow });

// A chat was deleted. Only the renderer hears of it, so it says so here, and the person's site
// answers for that chat go: session ids are reissued, and a new chat must not inherit a "yes"
// (context.md 4.1). With no answer a site is asked about again, so forgetting never opens a page to
// the agent, and the repeat each other window sends is harmless.
ipcMain.handle('embedded-browser:forget-chat', (event, payload: { sessionId?: unknown }) => {
  if (!browserOwnerWindow(event)) return;
  const sessionId = payload?.sessionId;
  if (typeof sessionId !== 'string' || sessionId.length === 0 || sessionId.length > 200) return;
  forgetChatSiteAnswers(sessionId);
});

// ── Importing from Chrome (BB-21 to BB-25) ──────────────────────────────────
//
// Only the person can start an import: these handlers answer the main frame of one of the app's
// own windows on the app's own origin (`browserImportOwner`), never a page in the browser, a
// popup, an artifact frame or another process. There is no daemon route, workspace frame or tool
// for any of it, so an agent can neither start an import nor answer the operating system's prompt
// (a census test, `chromeImport/census.test.ts`, holds that line).
//
// What crosses back to the renderer is counts, site names and profile names. Cookie values and
// the key stay in this process and the browser's own partition.

let chromeImport: ChromeImportService | null = null;

function chromeImportService(): ChromeImportService {
  if (chromeImport) return chromeImport;
  const source = chromeImportSource({
    env: process.env,
    isPackaged: app.isPackaged,
    platform: process.platform,
    home: os.homedir(),
    helperBinary: () => getBiorouterdBinaryPath(app),
  });
  const targets = embeddedBrowserImportTargets();
  chromeImport = createChromeImportService({
    platform: source.platform,
    dataRoot: source.dataRoot,
    stateDir: targets.stateDir,
    cookies: targets.cookies,
    store: targets.store,
    preferences: targets.preferences,
    onPreferencesChanged: targets.onPreferencesChanged,
    keyProvider: source.keyProvider,
    // Counts, outcomes and site names only (the importer never passes a value here).
    log: (message, details) => log.info(`[ChromeImport] ${message}`, details ?? {}),
  });
  return chromeImport;
}

function browserImportOwner(event: Electron.IpcMainInvokeEvent): BrowserWindow | null {
  const owner = BrowserWindow.fromWebContents(event.sender);
  const frame = event.senderFrame;
  if (
    !owner ||
    owner.isDestroyed() ||
    windowMap.get(owner.id) !== owner ||
    owner.webContents !== event.sender ||
    !frame ||
    frame !== event.sender.mainFrame ||
    !isAppOrigin(frame.url, rendererEntryUrl())
  ) {
    return null;
  }
  return owner;
}

ipcMain.handle('biorouter-browser-import:status', (event) =>
  browserImportOwner(event) ? chromeImportService().status() : null
);

ipcMain.handle('biorouter-browser-import:profiles', (event) =>
  browserImportOwner(event) ? chromeImportService().profiles() : []
);

ipcMain.handle('biorouter-browser-import:sites', (event, payload: { profileId?: unknown }) =>
  browserImportOwner(event) &&
  typeof payload?.profileId === 'string' &&
  payload.profileId.length <= 64
    ? chromeImportService().sites(payload.profileId)
    : { readable: false, sites: [], total: 0 }
);

/**
 * S3: the import's own confirmation, a native dialog this process shows over the window that
 * asked. A page cannot answer it, so a compromised or buggy renderer cannot start an import
 * alone; the service reads nothing from the profile but its name before the answer.
 *
 * Cancel is the default button as well as the cancel one, so a stray Return (or Escape) never
 * starts an import: only a click on **Import** does.
 */
async function confirmChromeImport(
  owner: BrowserWindow,
  text: ImportConfirmationText
): Promise<boolean> {
  if (owner.isDestroyed()) return false;
  const { response } = await dialog.showMessageBox(owner, {
    type: 'question',
    buttons: ['Cancel', text.confirmLabel],
    defaultId: 0,
    cancelId: 0,
    noLink: true,
    message: text.message,
    detail: text.detail,
  });
  return response === 1;
}

ipcMain.handle('biorouter-browser-import:run', async (event, payload: unknown) => {
  const owner = browserImportOwner(event);
  if (!owner) return { ok: false, error: 'This window cannot import.' };
  const request = validImportRequest(payload);
  if (!request) return { ok: false, error: 'The import request was malformed.' };
  return chromeImportService().run(request, (text) => confirmChromeImport(owner, text));
});

ipcMain.handle('biorouter-browser-import:remove', async (event, payload: { id?: unknown }) => {
  if (!browserImportOwner(event) || typeof payload?.id !== 'string' || payload.id.length > 64) {
    return false;
  }
  return chromeImportService().remove(payload.id);
});

ipcMain.handle('biorouter-browser-import:dismiss', (event) => {
  if (!browserImportOwner(event)) return false;
  chromeImportService().dismissOffer();
  return true;
});

/**
 * Fetch the one remote image a person clicked in a chat (OP-P0-09). Only an
 * app window's own page may ask, and the answer is the image's bytes or a reason
 * word, never an error the page could read a network's state from.
 */
ipcMain.handle(REMOTE_IMAGE_CHANNEL, async (event, url: unknown) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  const isAppWindow =
    !!win && !win.isDestroyed() && windowMap.has(win.id) && win.webContents === event.sender;
  if (!isAppWindow || event.senderFrame !== event.sender.mainFrame) {
    return { ok: false, reason: 'invalid' };
  }
  return fetchRemoteImage(url);
});

ipcMain.handle('read-artifact-file', async (event, filePath: string) => {
  const expandedPath = expandBiorouterPath(filePath);
  const resolvedPath = path.resolve(expandedPath);
  const title = path.basename(resolvedPath) || resolvedPath;
  try {
    if (
      !(await isPanelReadable(
        event,
        resolvedPath,
        isAllowedFilePath(resolvedPath, workingDirForSender(event))
      ))
    ) {
      throw new Error(`Access denied: path '${resolvedPath}' is outside allowed directories`);
    }

    const pathStats = await fs.lstat(resolvedPath);
    if (pathStats.isSymbolicLink()) {
      throw new Error('Symbolic links cannot be previewed');
    }
    if (pathStats.isDirectory()) {
      const gitTree = await readGitArtifactTree(resolvedPath);
      if (gitTree) {
        return {
          kind: 'gitDirectory',
          title,
          path: resolvedPath,
          branch: gitTree.branch,
          entries: gitTree.entries,
          found: true,
        };
      }
      return {
        kind: 'directory',
        title,
        path: resolvedPath,
        found: true,
        entries: await readArtifactDirectoryTree(resolvedPath),
      };
    }

    if (!pathStats.isFile()) {
      throw new Error('Path is not a regular file or directory');
    }

    const handle = await fs.open(
      resolvedPath,
      fsSync.constants.O_RDONLY | (fsSync.constants.O_NOFOLLOW ?? 0)
    );
    const stats = await handle.stat();

    const mimeType = mimeTypeForArtifactPath(resolvedPath);

    // Artifacts are auto-detected from assistant text and opened without a
    // click, so a model that names a huge file must not be able to make the
    // main process buffer it (images additionally grow ~4/3 as base64).
    // Report oversized files as binary: the UI shows metadata, not content.
    if (stats.size > ARTIFACT_PREVIEW_MAX_BYTES) {
      await handle.close();
      return {
        kind: 'binary',
        title,
        path: resolvedPath,
        mimeType,
        size: stats.size,
        found: true,
      };
    }

    let buffer: Buffer;
    try {
      buffer = await readFileHandleBounded(handle, ARTIFACT_PREVIEW_MAX_BYTES);
    } finally {
      await handle.close();
    }
    const revision = artifactSourceRevision(stats.size, stats.mtimeMs, buffer);
    const documentFormat = documentFormatForArtifactPath(resolvedPath);
    if (documentFormat) {
      let officeText: { text: string; truncated: boolean } | null = null;
      if (documentFormat !== 'pdf') {
        const zip = validatedOfficeZip(buffer);
        validateOfficeDocumentShape(zip, documentFormat);
        officeText = extractOfficeText(zip, documentFormat);
      }
      return {
        kind: 'document',
        format: documentFormat,
        title,
        path: resolvedPath,
        mimeType,
        data: Uint8Array.from(buffer).buffer,
        size: stats.size,
        revision,
        ...(officeText
          ? { extractedText: officeText.text, textTruncated: officeText.truncated }
          : {}),
        found: true,
      };
    }

    if (mimeType.startsWith('image/')) {
      // HEIC has no decoder in any browser, so it is converted here through the
      // OS's own — the one route that carries neither a copyleft obligation nor
      // HEVC patent exposure. Where that is unavailable the preview falls
      // through to a card that names the format, which is more useful than a
      // broken image.
      if (mimeType === 'image/heic' || mimeType === 'image/heif') {
        const png = await heicToPng(resolvedPath);
        if (png) {
          assertSafeRasterImageDimensions(png, 'image/png');
          return {
            kind: 'image',
            title,
            path: resolvedPath,
            mimeType: 'image/png',
            bytes: Uint8Array.from(png).buffer,
            size: stats.size,
            revision,
            found: true,
          };
        }
        return {
          kind: 'binary',
          title,
          path: resolvedPath,
          mimeType,
          size: stats.size,
          found: true,
        };
      }

      // Small images travel as a data URL because a `blob:` needs revoking and
      // that bookkeeping is not worth it for an icon. Large ones travel as raw
      // bytes: base64 would cost ~4/3 of the file as a JS string, twice.
      // TIFF always takes the bytes path — the renderer has to decode it before
      // anything can be shown, so a data URL would be pure waste.
      assertSafeRasterImageDimensions(buffer, mimeType);
      const asBytes = stats.size > IMAGE_BLOB_URL_THRESHOLD_BYTES || mimeType === 'image/tiff';
      return {
        kind: 'image',
        title,
        path: resolvedPath,
        mimeType,
        ...(asBytes
          ? { bytes: Uint8Array.from(buffer).buffer }
          : { dataUrl: `data:${mimeType};base64,${buffer.toString('base64')}` }),
        size: stats.size,
        revision,
        found: true,
      };
    }

    if (isTextArtifact(mimeType, buffer)) {
      return {
        kind: mimeType === 'text/html' ? 'html' : 'text',
        title,
        path: resolvedPath,
        mimeType,
        text: buffer.toString('utf8'),
        size: stats.size,
        revision,
        found: true,
      };
    }

    return {
      kind: 'binary',
      title,
      path: resolvedPath,
      mimeType,
      size: stats.size,
      found: true,
    };
  } catch (error) {
    const fallback = error instanceof Error ? error.message : 'Could not read artifact file.';
    // A moved/deleted file is an expected state here (the sibling read-file
    // handler already treats ENOENT as non-exceptional): return a friendly
    // message plus the structured code, never the raw Node errno string (#36).
    const fileError = error as { code?: string } | null;
    const friendly = friendlyArtifactFileError(fileError?.code, fallback);
    return {
      kind: 'error',
      title,
      path: resolvedPath,
      error: friendly.message,
      code: friendly.code,
      found: false,
    };
  }
});

// --- Does a linked file actually exist? --------------------------------------
//
// The assistant names paths it never created, and the renderer used to paint
// every one of them as a clickable accent-coloured link. These few helpers
// answer the one question that separates a real file from a described one, and
// they are written so the answer holds on any host OS: no `/` is assumed
// anywhere, every join goes through `node:path`, and the Windows drive-letter
// and UNC forms `parseFileLink` accepts in the renderer are recognised here too.

/** `C:\…`, `C:/…` and `\\server\share\…`. Recognised on EVERY platform, so a
 *  Windows path is never quietly grafted onto a POSIX working directory. */
const WINDOWS_ABSOLUTE_PATH = /^(?:[A-Za-z]:[\\/]|\\\\)/;

function isAbsoluteOnAnyPlatform(candidate: string): boolean {
  return (
    path.isAbsolute(candidate) || candidate.startsWith('/') || WINDOWS_ABSOLUTE_PATH.test(candidate)
  );
}

/**
 * The user's home directory, environment first: `$HOME` on posix,
 * `%USERPROFILE%` on win32, and the OS's own record when neither is set.
 */
function homeDirectory(): string {
  const fromEnvironment = process.platform === 'win32' ? process.env.USERPROFILE : process.env.HOME;
  if (fromEnvironment && fromEnvironment.trim()) return fromEnvironment;
  try {
    return os.homedir();
  } catch {
    return '';
  }
}

/** Expand a leading `~`, `~/` or `~\` against {@link homeDirectory}. */
function expandHomePrefix(candidate: string): string {
  if (candidate === '~') return homeDirectory() || candidate;
  if (!candidate.startsWith('~/') && !candidate.startsWith('~\\')) return candidate;
  const home = homeDirectory();
  return home ? path.join(home, candidate.slice(2)) : candidate;
}

/**
 * The absolute path the preview panel would read for this link, or null when it
 * cannot be located at all.
 *
 * The composition matters more than any single step: `expandHomePrefix` +
 * `reinterpretTildeAsAbsolute` + `expandBiorouterPath` is exactly what
 * `expandBiorouterPath` alone does to the same string in `read-artifact-file`,
 * with the home reading taken from the environment rather than straight from
 * `os.homedir()`. Agreement with that handler is the whole point — an "exists"
 * verdict reached down a *different* resolution than the click will take is
 * worse than no verdict, because it paints an orange link onto a file the panel
 * then fails to open.
 */
function resolveCheckedFilePath(rawPath: unknown, rawWorkingDir: unknown): string | null {
  if (typeof rawPath !== 'string') return null;
  const candidate = rawPath.trim();
  if (!candidate || candidate.includes('\0')) return null;

  const expanded = expandBiorouterPath(
    reinterpretTildeAsAbsolute(candidate, expandHomePrefix(candidate), (probe) =>
      fsSync.existsSync(probe)
    )
  );

  if (WINDOWS_ABSOLUTE_PATH.test(expanded)) {
    // Only a Windows host can say anything about a drive-letter or UNC path.
    // Elsewhere `path.resolve` would silently graft it onto the process cwd and
    // stat something unrelated, so answer "cannot locate" instead.
    return process.platform === 'win32' ? path.resolve(expanded) : null;
  }
  if (isAbsoluteOnAnyPlatform(expanded)) return path.resolve(expanded);

  const workingDir = typeof rawWorkingDir === 'string' ? rawWorkingDir.trim() : '';
  if (!workingDir) return null;
  const base = expandBiorouterPath(expandHomePrefix(workingDir));
  if (!isAbsoluteOnAnyPlatform(base)) return null;
  if (WINDOWS_ABSOLUTE_PATH.test(base) && process.platform !== 'win32') return null;
  return path.resolve(base, expanded);
}

/** A message can name a lot of paths; it cannot name an unbounded number. */
const MAX_FILE_PATH_CHECKS = 512;
/** Paths of one batch checked at a time, so the batch never floods the fs thread pool. */
const FILE_PATH_CHECK_CONCURRENCY = 16;
const FILE_PATH_CHECK_MISS = { exists: false, isDirectory: false };

/**
 * Existence of a batch of paths, one answer per request, in order.
 *
 * The reply is two booleans and nothing else — no contents, no directory
 * listing, no error text — so it cannot serve as a weaker read channel beside
 * `read-artifact-file`. "Exists" deliberately means *"the preview panel could
 * show this"*, which is the question a link is really asking: a path the
 * allowlist denies and a path that was deleted both answer no, and a symlink
 * answers no because `read-artifact-file` refuses to preview one. That also
 * stops this becoming an existence oracle for `~/.ssh` and friends.
 */
ipcMain.handle('check-file-paths', async (event, requests: unknown) => {
  if (!Array.isArray(requests)) return [];
  // The allowlist for this batch, without blocking the main thread: the same
  // decision `isAllowedFilePath` makes, with every realpath in the fs thread
  // pool and the roots canonicalized once for the batch, not once a path.
  // `isPanelReadable` adds this window's panel grants (context.md 6.1).
  const isAllowed = panelReadableForBatch(event);
  return mapWithConcurrency(
    requests.slice(0, MAX_FILE_PATH_CHECKS),
    FILE_PATH_CHECK_CONCURRENCY,
    async (request) => {
      const entry = (request ?? {}) as { path?: unknown; workingDir?: unknown };
      const resolvedPath = resolveCheckedFilePath(entry.path, entry.workingDir);
      if (!resolvedPath) return FILE_PATH_CHECK_MISS;
      if (!(await isAllowed(resolvedPath))) return FILE_PATH_CHECK_MISS;
      try {
        const stats = await fs.lstat(resolvedPath);
        if (stats.isSymbolicLink()) return FILE_PATH_CHECK_MISS;
        return { exists: stats.isFile() || stats.isDirectory(), isDirectory: stats.isDirectory() };
      } catch {
        return FILE_PATH_CHECK_MISS;
      }
    }
  );
});

const nativeSaveFileGrants = new NativeSaveFileGrants<Electron.WebContents>();
const nativeSaveOwners = new WeakSet<Electron.WebContents>();

function appFrameOwner(event: Electron.IpcMainInvokeEvent): BrowserWindow | undefined {
  const owner = BrowserWindow.fromWebContents(event.sender);
  const frame = event.senderFrame;
  if (
    !owner ||
    owner.isDestroyed() ||
    windowMap.get(owner.id) !== owner ||
    owner.webContents !== event.sender ||
    !frame ||
    frame !== event.sender.mainFrame ||
    !isAppOrigin(frame.url, rendererEntryUrl())
  ) {
    return undefined;
  }
  return owner;
}

function trackNativeSaveOwner(contents: Electron.WebContents): void {
  if (nativeSaveOwners.has(contents)) return;
  nativeSaveOwners.add(contents);
  contents.on('did-start-navigation', (details) => {
    if (details.isMainFrame && !details.isSameDocument) nativeSaveFileGrants.revoke(contents);
  });
  contents.on('render-process-gone', () => nativeSaveFileGrants.revoke(contents));
  contents.once('destroyed', () => nativeSaveFileGrants.revoke(contents));
}

ipcMain.handle('write-file', async (event, filePath: unknown, content: unknown) => {
  try {
    if (typeof filePath !== 'string') return false;
    const expandedPath = expandBiorouterPath(filePath);
    if (
      appFrameOwner(event) &&
      (await nativeSaveFileGrants.write(event.sender, expandedPath, content))
    ) {
      return true;
    }
    await writeFileWithinRoots(expandedPath, content, allowedFileRoots(workingDirForSender(event)));
    return true;
  } catch (error) {
    console.error('Error writing to file:', error);
    return false;
  }
});

// Enhanced file operations
ipcMain.handle('ensure-directory', async (_event, dirPath) => {
  try {
    const expandedPath = expandBiorouterPath(dirPath);

    await fs.mkdir(expandedPath, { recursive: true });
    return true;
  } catch (error) {
    console.error('Error creating directory:', error);
    return false;
  }
});

ipcMain.handle('list-files', async (_event, dirPath, extension) => {
  try {
    const expandedPath = expandBiorouterPath(dirPath);

    const files = await fs.readdir(expandedPath);
    if (extension) {
      return files.filter((file) => file.endsWith(extension));
    }
    return files;
  } catch (error) {
    if (
      typeof error === 'object' &&
      error !== null &&
      'code' in error &&
      (error.code === 'ENOTDIR' || error.code === 'ENOENT')
    ) {
      return [];
    }
    console.error('Error listing files:', error);
    return [];
  }
});

ipcMain.handle('delete-file', async (_event, filePath: string) => {
  try {
    const expandedPath = expandBiorouterPath(filePath);
    const resolvedPath = path.resolve(expandedPath);
    const allowedRoots = allowedFileRoots();
    const isAllowed = allowedRoots.some(
      (root) => resolvedPath.startsWith(root + path.sep) || resolvedPath === root
    );
    if (!isAllowed) {
      throw new Error(`Access denied: path '${resolvedPath}' is outside allowed directories`);
    }
    await fs.unlink(resolvedPath);
    return true;
  } catch (error) {
    console.error('Error deleting file:', error);
    return false;
  }
});

ipcMain.handle('list-skill-dirs', async (_event, dirPath: string) => {
  try {
    const expandedPath = expandBiorouterPath(dirPath);
    const entries = await fs.readdir(expandedPath, { withFileTypes: true });
    return entries.filter((e) => e.isDirectory()).map((e) => e.name);
  } catch {
    return [];
  }
});

ipcMain.handle('delete-directory', async (_event, dirPath: string) => {
  try {
    const expandedPath = expandBiorouterPath(dirPath);
    const resolvedPath = path.resolve(expandedPath);
    const allowedRoots = allowedFileRoots();
    const isAllowed = allowedRoots.some(
      (root) => resolvedPath.startsWith(root + path.sep) || resolvedPath === root
    );
    if (!isAllowed) {
      throw new Error(`Access denied: '${resolvedPath}' is outside allowed directories`);
    }
    await fs.rm(resolvedPath, { recursive: true, force: true });
    return true;
  } catch (error) {
    console.error('Error deleting directory:', error);
    return false;
  }
});

ipcMain.handle('show-message-box', async (_event, options) => {
  return dialog.showMessageBox(options);
});

ipcMain.handle('show-save-dialog', async (event, options) => {
  const owner = appFrameOwner(event);
  if (!owner) return { canceled: true };
  trackNativeSaveOwner(event.sender);
  const token = nativeSaveFileGrants.begin(event.sender);
  try {
    const parent = panelParent(owner);
    const result = parent
      ? await dialog.showSaveDialog(parent, options)
      : await dialog.showSaveDialog(options);
    if (appFrameOwner(event) !== owner) {
      nativeSaveFileGrants.revoke(event.sender);
      return { canceled: true };
    }
    const selected = await nativeSaveFileGrants.select(
      event.sender,
      token,
      result.canceled ? undefined : result.filePath
    );
    return selected ? result : { canceled: true };
  } catch (error) {
    nativeSaveFileGrants.revoke(event.sender);
    throw error;
  }
});

ipcMain.handle(
  'save-diagnostics-bundle',
  async (event, sessionId: string, archive: DiagnosticsArchivePayload) => {
    try {
      if (!sessionId || typeof sessionId !== 'string') {
        throw new Error('A chat is required to generate diagnostics.');
      }

      const bytes = diagnosticsArchiveBytes(archive);
      const parent = panelParent(BrowserWindow.fromWebContents(event.sender));
      const options = {
        title: 'Save Diagnostics Bundle',
        defaultPath: path.join(app.getPath('downloads'), diagnosticsArchiveFilename(sessionId)),
        buttonLabel: 'Save',
        filters: [{ name: 'ZIP Archives', extensions: ['zip'] }],
      };
      const result = parent
        ? await dialog.showSaveDialog(parent, options)
        : await dialog.showSaveDialog(options);

      if (result.canceled || !result.filePath) {
        return { canceled: true };
      }

      await fs.writeFile(result.filePath, bytes);
      return { canceled: false, filePath: result.filePath };
    } catch (error) {
      const message =
        error instanceof Error ? error.message : 'Failed to save the diagnostics bundle.';
      log.error('Failed to save diagnostics bundle:', error);
      return { canceled: false, error: message };
    }
  }
);

ipcMain.handle('get-allowed-extensions', async () => {
  return await getAllowList();
});

function parseFrontmatterFromSkillMd(
  content: string
): { name: string; description: string } | null {
  const match = content.match(/^---\r?\n([\s\S]*?)\r?\n---(\r?\n|$)/);
  if (!match) return null;
  const fm = match[1];
  const nameMatch = fm.match(/^name:\s*([^\n]+)$/m);
  const descMatch = fm.match(/^description:\s*([^\n]+)$/m);
  if (!nameMatch?.[1]?.trim() || !descMatch?.[1]?.trim()) return null;
  return { name: nameMatch[1].trim(), description: descMatch[1].trim() };
}

// --- BAAM registry (Browse Skills / Browse Extensions) --------------------
// The marketplace catalog is published at biorouter.ucsf.edu/registry.json
// (generated from baam.html). We fetch it live so the in-app browser stays in
// sync with the website; the renderer ships a bundled snapshot as a fallback.
const REGISTRY_URL = 'https://biorouter.ucsf.edu/registry.json';

// Only these hosts may be fetched/downloaded from for the Browse feature. The
// registry's skill/extension assets all live on github.com or the site itself.
const REGISTRY_DOWNLOAD_HOSTS = new Set([
  'biorouter.ucsf.edu',
  'github.com',
  'objects.githubusercontent.com',
  'raw.githubusercontent.com',
  'codeload.github.com',
]);

function isAllowedRegistryUrl(rawUrl: string): URL | null {
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== 'https:') return null;
    if (!REGISTRY_DOWNLOAD_HOSTS.has(parsed.hostname)) return null;
    return parsed;
  } catch {
    return null;
  }
}

/**
 * The last document that both fetched and parsed. Written on every success and
 * read on every failure, so an offline launch still shows the catalogue the
 * machine last saw rather than the snapshot frozen at build time — which is what
 * makes "an offline laptop can fail to learn a new private badge, but never
 * loses one" true across restarts rather than only within a session.
 */
function registryCachePath(): string {
  return path.join(app.getPath('userData'), 'registry-last-good.json');
}

// ⚠ The 10 s timeout, the validate-before-cache ordering and the stale replay
// all live in `utils/registryCache` — Electron-free on purpose. This file
// imports `electron` at the top level and therefore cannot be unit-tested, and
// the renderer's tests stop at the IPC boundary; with the composition inline
// here, an implementation that imported `registryCache` and never CALLED it
// passed every test this feature has, and the timeout was checked only by
// `grep -c AbortController`, which a comment satisfies. What is left below is
// exactly the part that needs Electron: the path (`app`) and the warning
// (`log`).

ipcMain.handle('registry:fetch', () =>
  fetchRegistryWithLastGood({
    url: REGISTRY_URL,
    cachePath: registryCachePath(),
    onWriteError: (err) => log.warn('Could not write the last-good registry cache:', err),
  })
);

// Download a registry asset (.zip skill bundle or .brxt extension) to a temp
// file and return its local path, for reuse by the existing install flows.
ipcMain.handle('registry:download', async (_event, { url }: { url: string }) => {
  const parsed = isAllowedRegistryUrl(url);
  if (!parsed) return { error: 'Refusing to download from an untrusted URL.' };

  const ext = parsed.pathname.toLowerCase().endsWith('.brxt') ? '.brxt' : '.zip';
  if (!parsed.pathname.toLowerCase().endsWith('.zip') && ext !== '.brxt') {
    return { error: 'Unsupported asset type.' };
  }

  try {
    const response = await fetch(url, {
      headers: { 'User-Agent': 'Biorouter' },
      redirect: 'follow',
    });
    if (!response.ok) return { error: `Download failed: HTTP ${response.status}` };

    const MAX_SIZE = 200 * 1024 * 1024; // 200MB ceiling
    const buf = await readBoundedResponse(response, MAX_SIZE);

    // ⚠ The nonce names the DIRECTORY, not the file: the daemon's importer
    // reads this filename's stem as the package id for an archive that declares
    // no name, so a `<nonce>-single-cell.zip` installed as
    // `<nonce>-single-cell`. See `utils/registryDownload`.
    const { dir, file } = stagedAssetPath({
      tmpDir: os.tmpdir(),
      pathname: parsed.pathname,
      nonce: crypto.randomBytes(6).toString('hex'),
      ext,
    });
    fsSync.mkdirSync(dir, { recursive: true });
    fsSync.writeFileSync(file, buf);
    return { path: file };
  } catch (err) {
    return { error: `Download failed: ${(err as Error).message}` };
  }
});

ipcMain.handle('brxt:open-file-dialog', async (event) => {
  // Allow automated tests to inject a file path without a native dialog
  if (process.env.PLAYWRIGHT_BRXT_FILE) {
    return process.env.PLAYWRIGHT_BRXT_FILE;
  }
  const win = panelParent(BrowserWindow.fromWebContents(event.sender));
  const options: OpenDialogOptions = {
    title: 'Select Biorouter Extension Bundle',
    filters: [{ name: 'Biorouter Extension Bundle', extensions: ['brxt'] }],
    properties: ['openFile'],
  };
  const result = win
    ? await dialog.showOpenDialog(win, options)
    : await dialog.showOpenDialog(options);
  if (result.canceled || result.filePaths.length === 0) return null;
  return result.filePaths[0];
});

/**
 * A bundle's shape and its `manifest.json`, read from the map the one archive
 * entry rule checked (`utils/safeZip.ts`). `brxt:validate-and-read` shows this
 * manifest and `brxt:install` asks it again of the map it extracts, so the
 * manifest that is checked is the one installed.
 */
function checkedBrxtManifest(checked: CheckedZip): Record<string, unknown> {
  const names = checked.entries.map((e) => e.name);
  if (!checked.file('manifest.json'))
    throw new Error('Missing manifest.json. This is not a valid .brxt bundle.');
  if (!names.some((e) => e.toLowerCase() === 'readme.md'))
    throw new Error('Missing README.md. This is not a valid .brxt bundle.');
  if (!names.some((e) => e === 'pyproject.toml'))
    throw new Error('Missing pyproject.toml. This is not a valid .brxt bundle.');
  if (!names.some((e) => e.startsWith('src/')))
    throw new Error('Missing src/ directory. This is not a valid .brxt bundle.');

  const manifest = JSON.parse(checked.file('manifest.json')!.data.toString('utf8'));
  for (const field of [
    'name',
    'display_name',
    'description',
    'version',
    'entry_point',
    'repository',
  ]) {
    if (!manifest[field]) throw new Error(`manifest.json missing required field: "${field}"`);
  }
  if (!Array.isArray(manifest.env_vars))
    throw new Error('manifest.json "env_vars" must be an array');
  return manifest;
}

const reviewedBrxt = new ReviewedBrxt<Electron.WebContents, Client>();

ipcMain.handle('brxt:validate-and-read', async (event, { filePath }: { filePath: string }) => {
  try {
    // One read, checked whole by the one archive entry rule: a bundle with an
    // entry that is not one plain path, a link, or a second spelling of a file
    // (`./manifest.json`, `MANIFEST.JSON`) is refused here, and so is a file
    // over the size limit, before it is opened.
    const bytes = readBoundedFile(filePath, MAX_BUNDLE_BYTES, 'bundle', true);
    const checked = readCheckedZip(bytes);
    let manifest: Record<string, unknown>;
    try {
      manifest = checkedBrxtManifest(checked);
    } catch (err) {
      return { error: (err as Error).message };
    }

    // Scan for bundled skills in skills/<slug>/SKILL.md
    const skillsPreview: Array<{ slug: string; name: string; description: string }> = [];
    for (const entry of checked.entries) {
      const m = entry.name.match(/^skills\/([^/]+)\/SKILL\.md$/);
      if (m && !entry.isDirectory) {
        const slug = m[1];
        const parsed = parseFrontmatterFromSkillMd(entry.data.toString('utf8'));
        if (parsed)
          skillsPreview.push({ slug, name: parsed.name, description: parsed.description });
      }
    }

    const window = BrowserWindow.fromWebContents(event.sender);
    const client = window && biorouterdClients.get(window.id);
    if (client) reviewedBrxt.remember(event.sender, client, filePath, bytes, manifest);
    return { manifest, skillsPreview };
  } catch (err) {
    return { error: `Failed to read bundle: ${(err as Error).message}` };
  }
});

// Generous cap: when a dependency has no prebuilt wheel, uv compiles it from
// source, which can take several minutes on its own.
async function postPackageBytes(
  client: Client,
  url: string,
  bytes: Buffer,
  metadata: unknown,
  headers: Record<string, string> = {}
) {
  const { data } = await client.post<
    {
      200: {
        success?: boolean;
        error?: string;
        enrolled?: boolean;
        dependenciesUnpinned?: boolean;
      };
    },
    unknown,
    true
  >({
    url,
    headers: { ...headers, 'Content-Type': null },
    ...formDataBodySerializer,
    body: { metadata: JSON.stringify(metadata), bundle: new Blob([new Uint8Array(bytes)]) },
    throwOnError: true,
  });
  if (!data.success) throw new Error(data.error ?? 'Package operation failed.');
  return data;
}

ipcMain.handle(
  'brxt:install',
  async (
    event,
    request: {
      filePath: string;
      extensionName: string;
      registrySource?: { registryId: string; sourceUrl?: string; expectedExtension?: string };
      enrollment: import('./types/brxt').BrxtEnrollment;
    }
  ) => {
    try {
      const owner = BrowserWindow.fromWebContents(event.sender);
      const client = owner && biorouterdClients.get(owner.id);
      if (!client) throw new Error('The extension service is unavailable.');
      const bytes = readBoundedFile(request.filePath, MAX_BUNDLE_BYTES, 'bundle', true);
      const { reviewedManifest, values } = request.enrollment;
      const reviewedSha256 = reviewedBrxt.verify(
        event.sender,
        client,
        request.filePath,
        bytes,
        reviewedManifest
      );
      if (
        installedExtensionName(reviewedManifest.name) !== request.extensionName ||
        (request.registrySource?.expectedExtension &&
          !sameExtension(request.registrySource.expectedExtension, reviewedManifest.name))
      ) {
        throw new Error('The package does not match the selected extension.');
      }
      const proof = attachedDaemonKey(windowDaemons, owner.id, 'userActionKey', () =>
        getUserActionKey(loadSettings())
      );
      if (!proof)
        throw new Error(
          'The selected service needs a desktop user action key before installing a package.'
        );
      return await postPackageBytes(
        client,
        '/headless/brxt/upload-install',
        bytes,
        {
          extensionName: request.extensionName,
          registrySource: request.registrySource,
          reviewedManifest,
          reviewedSha256,
          values,
        },
        { 'X-User-Action': proof }
      );
    } catch (err) {
      return { error: `Installation failed: ${(err as Error).message}` };
    }
  }
);

ipcMain.handle('brxt:uninstall', async (event, { extensionName }: { extensionName: string }) => {
  try {
    if (
      !extensionName ||
      /[/\\]/.test(extensionName) ||
      extensionName === '..' ||
      extensionName === '.'
    ) {
      return { error: 'Invalid extension name.' };
    }
    const owner = BrowserWindow.fromWebContents(event.sender);
    const client = owner && biorouterdClients.get(owner.id);
    if (!owner || !client) return { error: 'The extension service is unavailable.' };
    const proof = attachedDaemonKey(windowDaemons, owner.id, 'userActionKey', () =>
      getUserActionKey(loadSettings())
    );
    if (!proof) {
      return {
        error: 'The selected service needs a desktop user action key before removing a package.',
      };
    }
    const { data } = await client.post<
      { 200: { success?: boolean; error?: string } },
      unknown,
      true
    >({
      url: '/headless/brxt/uninstall',
      body: { extensionName },
      headers: { 'X-User-Action': proof },
      throwOnError: true,
    });
    if (data.success !== true) return { error: data.error ?? 'Uninstall failed.' };
    return { success: true as const };
  } catch (err) {
    return { error: `Uninstall failed: ${(err as Error).message}` };
  }
});

function handleBrxtFileOpen(filePath: string) {
  // Find a chat window (or store for when one is ready); a dictation window cannot install it
  const win = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow)[0];
  if (win) {
    win.webContents.send('open-brxt-file', filePath);
    win.focus();
  } else {
    // Store for when window is ready
    pendingBrxtFilePath = filePath;
  }
}

/**
 * IPC for the "Install Biorouter CLI" affordance. The actual install logic
 * lives in the bundled CLI (`biorouter setup-path`) so the terminal and the
 * desktop app share one implementation (Rust `biorouter::system::install_cli`).
 */
// Run `<binary> --version` and return the parsed dotted version, or null if it
// can't be determined (missing binary, broken symlink, non-zero exit). The CLI
// prints just the version (e.g. " 1.85.0") thanks to its empty display name.
async function cliVersionOf(binary: string): Promise<string | null> {
  // Async, not spawnSync: `cli:status` is invoked from the renderer on every
  // launch, and a synchronous child here froze the main thread for as long as
  // the binary took to answer (see #88).
  const res = await runProbe(binary, ['--version'], 10_000);
  if (!res.ok) return null;
  const m = (res.stdout || res.stderr || '').match(/(\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.]+)?)/);
  return m ? m[1] : null;
}

// True if dotted version `a` is strictly older than `b` (segment-wise numeric;
// mirrors the Rust `version_newer` used by `biorouter::system`).
function isVersionOlder(a: string, b: string): boolean {
  const parse = (s: string) =>
    s
      .replace(/^v/, '')
      .split(/[.\-+]/)
      .map((p) => parseInt(p, 10) || 0);
  const va = parse(a);
  const vb = parse(b);
  for (let i = 0; i < Math.max(va.length, vb.length); i++) {
    const x = va[i] ?? 0;
    const y = vb[i] ?? 0;
    if (x !== y) return x < y;
  }
  return false;
}

function usableWorkingDir(workingDir?: string): string | undefined {
  if (!workingDir || typeof workingDir !== 'string') return undefined;
  try {
    if (fsSync.statSync(workingDir).isDirectory()) {
      return workingDir;
    }
  } catch {
    return undefined;
  }
  return undefined;
}

function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

type TerminalBackend = 'pty' | 'process';

type TerminalCreateOptions = {
  workingDir?: string;
  cols?: number;
  rows?: number;
};

type TerminalSession = RegisteredTerminalSession & {
  backend: TerminalBackend;
  cwd: string;
  write: (data: string) => void;
  resize: (cols: number, rows: number) => void;
};

const terminalSessions = new TerminalSessionRegistry<TerminalSession>((error) =>
  log.warn('[terminal] failed to dispose session:', error)
);
let nodePtyModule: NodePtyModule | null | undefined;
let nodePtyLoading: Promise<NodePtyModule | null> | undefined;
const crewAuthenticationSessions = new Map<string, { sessionId: string }>();
/** Sign-ins still opening, by key: a second ask shares the first's answer (`sharedOpening`). */
const crewAuthenticationPending = new Map<string, Promise<CrewAuthenticationOpen>>();

/**
 * Free every shell a renderer owns once its document goes away.
 *
 * `destroyed` alone was not enough. A reload — Cmd+R (wired in
 * createChat), View > Reload, the `reload-app` IPC — swaps the document while
 * the webContents lives on, so React never runs its effect cleanups and the
 * renderer's `terminal:dispose` calls never arrive. Those shells then held slots
 * that no UI could reach, and the session cap fired with nothing visibly open.
 *
 * `isSameDocument` is the load-bearing filter: the app is a hash router, so
 * ordinary in-app navigation (`#/pair` -> `#/settings`) fires this event too and
 * must NOT kill the user's terminals.
 */
function registerTerminalOwnerTeardown(contents: Electron.WebContents) {
  if (terminalOwnerTeardownRegistered.has(contents.id)) return;
  terminalOwnerTeardownRegistered.add(contents.id);

  const release = (reason: string) => {
    const released = terminalSessions.releaseOwner(contents.id);
    if (released > 0) {
      log.info(
        `[terminal] released ${released} session(s) for webContents ${contents.id}:`,
        reason
      );
    }
  };

  contents.on('did-start-navigation', (details) => {
    if (!details.isMainFrame || details.isSameDocument) return;
    // `did-start-navigation` fires when the NavigationRequest is created, which
    // is BEFORE navigation throttles run — and Electron implements
    // `will-navigate` as a throttle. So a navigation that
    // `blockOffOriginNavigation` is about to cancel still reaches this listener,
    // and releasing here would kill every shell in the window for a document
    // that never actually changes (with no did-fail-load compensation to undo
    // it). Every navigation that CAN commit here is same-origin — Cmd+R, View >
    // Reload, the `reload-app` IPC, loadURL of the renderer entry — so gating on
    // the app origin keeps the reload teardown this exists for while making a
    // cancelled navigation a no-op.
    if (!isAppOrigin(details.url, rendererEntryUrl())) return;
    release('document replaced');
  });
  contents.on('render-process-gone', () => release('render process gone'));
  contents.once('destroyed', () => {
    release('webContents destroyed');
    terminalOwnerTeardownRegistered.delete(contents.id);
  });
}

const terminalOwnerTeardownRegistered = new Set<number>();

function terminalSize(value: unknown, fallback: number, min: number, max: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.floor(value)));
}

function terminalShell(): { shellPath: string; ptyArgs: string[]; processArgs: string[] } {
  if (process.platform === 'win32') {
    return {
      shellPath: process.env.ComSpec || 'cmd.exe',
      ptyArgs: [],
      processArgs: [],
    };
  }
  const shellPath = process.env.SHELL || '/bin/zsh';
  return {
    shellPath,
    ptyArgs: shellPath.endsWith('zsh') ? ['-l'] : [],
    processArgs: shellPath.endsWith('zsh') ? ['-i'] : [],
  };
}

function terminalEnv(): Record<string, string | undefined> {
  return {
    ...SPAWN_ENV,
    COLORTERM: 'truecolor',
    FORCE_COLOR: '1',
    TERM: 'xterm-256color',
  };
}

// node-pty's npm tarball ships `prebuilds/<platform>-<arch>/spawn-helper` with
// mode 0644, and nothing in its install ever chmods it (its `install` script
// short-circuits on the presence of prebuilds, so node-gyp — which would build
// and chmod the helper — never runs). On macOS `pty.fork()` `posix_spawn`s that
// helper, so a non-executable one makes every terminal die with the opaque
// native error "posix_spawnp failed."
//
// `scripts/fix-node-pty-permissions.mjs` repairs it on postinstall and again at
// package time, which covers dev trees and shipped builds. This is the last
// line of defence for a dev tree whose node_modules was installed with
// --ignore-scripts or restored from an archive: repairing costs one stat.
//
// Deliberately dev-only. Inside a packaged app the helper lives in a signed —
// and, on macOS, notarized — bundle; writing to it at runtime is exactly the
// kind of self-modification that bundle validation exists to catch, and the
// package-time repair has already run. There we only report.
function ensureSpawnHelperExecutable(): void {
  if (process.platform === 'win32') return; // ConPTY/winpty; no spawn-helper
  // In dev this is the project directory; in a packaged app it is `app.asar`,
  // and the helper is the copy under `app.asar.unpacked` — the same rewrite
  // node-pty's unixTerminal.js applies when it builds the path it spawns.
  const nodePtyRoot = path.join(
    app.getAppPath().replace('app.asar', 'app.asar.unpacked'),
    'node_modules',
    'node-pty'
  );
  const prebuild = path.join(
    nodePtyRoot,
    'prebuilds',
    `${process.platform}-${process.arch}`,
    'spawn-helper'
  );
  for (const helper of [prebuild, path.join(nodePtyRoot, 'build', 'Release', 'spawn-helper')]) {
    let mode: number;
    try {
      mode = fsSync.statSync(helper).mode;
    } catch {
      continue;
    }
    if ((mode & 0o111) === 0o111) continue;
    if (app.isPackaged) {
      log.error(
        `[terminal] ${helper} is not executable (mode ${(mode & 0o7777).toString(8)}). ` +
          'Every pty spawn will fail with "posix_spawnp failed." This build was packaged ' +
          'from a node_modules tree that scripts/fix-node-pty-permissions.mjs never ran against.'
      );
      continue;
    }
    try {
      fsSync.chmodSync(helper, (mode & 0o7777) | 0o755);
      log.warn(`[terminal] restored the executable bit on ${helper}`);
    } catch (error) {
      log.error(`[terminal] could not make ${helper} executable:`, error);
    }
  }
}

// V1-R3-1: the CommonJS loader goes first. `await import('node-pty')` alone can
// resolve to a module namespace that lists `spawn` and holds `undefined` for it,
// which surfaced as "pty.spawn is not a function" on every dock tab while the
// pipe fallback (which only runs on a thrown import) never got a turn. See
// `nodePtyLoader.ts`. The import stays as a second chance, and a candidate only
// counts once it has a `spawn` function.
async function loadNodePty(): Promise<NodePtyModule | null> {
  if (nodePtyModule !== undefined) return nodePtyModule;
  // One load for concurrent callers (several dock tabs restore at once), so the
  // verdict is logged once.
  nodePtyLoading ??= (async () => {
    const { module, via, problems } = await loadNodePtyFrom([
      { via: 'require', load: () => createRequire(__filename)('node-pty') },
      { via: 'import', load: () => import('node-pty') },
    ]);
    if (module) {
      for (const problem of problems) log.warn(`[terminal] node-pty ${problem}`);
      if (problems.length > 0) log.warn(`[terminal] node-pty loaded through ${via} instead`);
      try {
        ensureSpawnHelperExecutable();
      } catch (error) {
        log.warn('[terminal] could not check the node-pty spawn helper:', error);
      }
      return module;
    }
    // In a packaged app this is a packaging regression, not a missing optional
    // feature: node-pty is a declared dependency that forge.config.ts keeps out
    // of `packagerConfig.ignore` precisely so it ships. The pipe fallback below
    // has no TTY — no prompt, no line editing, no job control, `isatty()` false
    // — so it looks like a broken terminal rather than a broken build. Log it
    // loudly enough that the next person greps for it.
    const level = app.isPackaged ? 'error' : 'warn';
    log[level](
      `[terminal] node-pty unavailable; falling back to process pipes: ${problems.join('; ')}`
    );
    return null;
  })();
  nodePtyModule = await nodePtyLoading;
  return nodePtyModule;
}

function disposeTerminalSession(sessionId: string) {
  return terminalSessions.release(sessionId);
}

/** What a terminal pane runs: the program, its argv under node-pty and piped, where, how big. */
type TerminalPaneProgram = {
  file: string;
  ptyArgs: string[];
  processArgs: string[];
  cwd: string;
  env: Record<string, string | undefined>;
  cols: number;
  rows: number;
};

/**
 * Start a terminal pane's program and register it as `sessionId` for `owner`. This is the one
 * place a pane's process starts: `terminal:create` runs the person's shell through it, and
 * `terminal:sign-in` a Claude Code or Codex account's sign-in argv. node-pty when it loaded, else
 * a piped child. `scripts/console-window-census.test.mjs` pins node-pty to this one call. Throws
 * what the spawn throws, for the caller to answer.
 */
function startTerminalPane(
  owner: Electron.WebContents,
  sessionId: string,
  pty: NodePtyModule | null,
  program: TerminalPaneProgram
): TerminalBackend {
  const { cols, rows, cwd } = program;
  let didExit = false;

  const registerSession = (session: Omit<TerminalSession, 'removeOwnerDestroyedListener'>) => {
    const handleOwnerDestroyed = () => disposeTerminalSession(sessionId);
    owner.once('destroyed', handleOwnerDestroyed);
    terminalSessions.add(sessionId, {
      ...session,
      removeOwnerDestroyedListener: () => {
        owner.removeListener('destroyed', handleOwnerDestroyed);
      },
    });
  };
  const sendData = (data: string) => {
    if (!owner.isDestroyed()) {
      owner.send('terminal:data', { sessionId, data });
    }
  };
  const sendExit = (exitCode: number | null, signal?: string | number | null) => {
    if (didExit) return;
    didExit = true;
    const session = terminalSessions.forget(sessionId);
    session?.removeOwnerDestroyedListener();
    if (!owner.isDestroyed()) {
      owner.send('terminal:exit', {
        sessionId,
        exitCode,
        signal: signal === null || typeof signal === 'undefined' ? null : String(signal),
      });
    }
  };

  if (pty) {
    const ptyProcess = pty.spawn(program.file, program.ptyArgs, {
      cols,
      cwd,
      env: program.env,
      name: 'xterm-256color',
      rows,
    });
    const dataDisposer = ptyProcess.onData(sendData);
    const exitDisposer = ptyProcess.onExit(({ exitCode, signal }) => {
      dataDisposer.dispose();
      exitDisposer.dispose();
      sendExit(exitCode, signal);
    });
    registerSession({
      backend: 'pty',
      cwd,
      ownerId: owner.id,
      write: (data) => ptyProcess.write(data),
      resize: (nextCols, nextRows) => {
        ptyProcess.resize(
          terminalSize(nextCols, cols, 24, 500),
          terminalSize(nextRows, rows, 8, 200)
        );
      },
      dispose: () => {
        didExit = true;
        dataDisposer.dispose();
        exitDisposer.dispose();
        ptyProcess.kill();
      },
    });
    return 'pty';
  }

  const child = spawn(program.file, program.processArgs, {
    cwd,
    env: program.env,
    stdio: 'pipe',
    windowsHide: true,
  });
  child.stdout.setEncoding('utf8');
  child.stderr.setEncoding('utf8');
  const handleStdout = (data: string) => sendData(data);
  const handleStderr = (data: string) => sendData(data);
  const handleClose = (code: number | null, signal: string | null) => sendExit(code, signal);
  const handleError = (error: Error) => {
    sendData(`\r\n${error.message}\r\n`);
    sendExit(1, null);
  };
  child.stdout.on('data', handleStdout);
  child.stderr.on('data', handleStderr);
  child.on('close', handleClose);
  child.on('error', handleError);
  registerSession({
    backend: 'process',
    cwd,
    ownerId: owner.id,
    write: (data) => {
      child.stdin.write(data);
    },
    resize: () => {},
    dispose: () => {
      didExit = true;
      child.stdout.removeListener('data', handleStdout);
      child.stderr.removeListener('data', handleStderr);
      child.removeListener('close', handleClose);
      child.removeListener('error', handleError);
      child.kill();
    },
  });
  return 'process';
}

// D-DROP: a file dropped or pasted into Crew is shared after ONE confirmation in a
// native dialog. The rules (what is refused, what the dialog says, the re-checks)
// live in `utils/crewSharePath.ts`; this is only the Electron and daemon wiring.
// Set once in `appMain` from `resolveDevAutoConfirmShare`, and false everywhere else.
let crewShareAutoConfirm = false;
// One Crew native flow per window (the drop confirmation here, the picker in
// `crew:select-transfer-file`), and none while another sheet is attached (FILES-F2). Fed by
// each window's `sheet-begin`/`sheet-end` in `createChat`; `panelParent` asks it too.
const crewSheetGate = new CrewSheetGate();

function registerCrewShareHandler() {
  ipcMain.handle(CREW_SHARE_DROPPED_FILE_CHANNEL, async (event, raw: unknown) => {
    const request = parseCrewShareRequest(raw);
    const owner = BrowserWindow.fromWebContents(event.sender);
    const baseUrl = owner && biorouterdClients.get(owner.id)?.getConfig().baseUrl;
    if (!owner || !baseUrl) throw new Error('The local daemon is not available.');
    const ownerId = owner.id;
    const busy = crewSheetGate.enter(ownerId, 'share');
    if (busy) return { outcome: 'refused', message: busy };
    const windowClosed = () => event.sender.isDestroyed() || owner.isDestroyed();
    const crewFiles = async (endpoint: string, method: 'POST' | 'DELETE', body: unknown) => {
      const settings = loadSettings();
      const response = await fetch(`${baseUrl}/crew/files${endpoint}`, {
        method,
        headers: {
          'Content-Type': 'application/json',
          'X-Secret-Key': getServerSecret(settings),
          'X-User-Action': getUserActionKey(settings),
        },
        body: JSON.stringify(body),
        signal: AbortSignal.timeout(15000),
      });
      return { ok: response.ok, body: await response.json().catch(() => null) };
    };
    try {
      return await shareDroppedFile(request, {
        autoConfirm: crewShareAutoConfirm,
        confirm: async (options) => (await dialog.showMessageBox(owner, options)).response,
        register: async (body) => {
          if (windowClosed()) throw new Error('The Crew window closed.');
          return crewFiles('', 'POST', body);
        },
        // Deliberately no window check: a window that closed mid-share is exactly when a
        // capability must go back, or the daemon holds it and its open file for 300 s.
        discard: async (capabilityId) => {
          await crewFiles(`/${encodeURIComponent(capabilityId)}`, 'DELETE', {});
        },
        isClosed: windowClosed,
        log: (message) => log.warn(message),
      });
    } finally {
      crewSheetGate.leave(ownerId);
    }
  });
}

function registerCliInstallHandlers() {
  // Is the `biorouter` command callable from a terminal, and is it current?
  //
  // Reports both the bundled version (what this app ships) and the on-PATH
  // version (what `biorouter` resolves to in a terminal). They can differ:
  //   • macOS/Linux GUI installs symlink into the app bundle, so they usually
  //     auto-upgrade when the app is replaced in place;
  //   • Windows installs *copy* the binary, so they go stale on upgrade;
  //   • a standalone .deb/.rpm CLI is a real binary in /usr/bin that a GUI
  //     upgrade can never touch;
  //   • a symlink can dangle if the old app bundle was moved/removed.
  // `needsUpdate` is what the renderer uses to offer an upgrade in all of these
  // cases — re-running the installer (`cli:install`) overwrites the entry.
  ipcMain.handle('cli:status', async () => {
    let bundled: string | null = null;
    try {
      bundled = getBiorouterCliBinaryPath(app);
    } catch (e) {
      log.warn('[cli:status] bundled CLI not found:', (e as Error).message);
      bundled = null;
    }
    const probe = await runProbe(process.platform === 'win32' ? 'where' : 'which', ['biorouter']);
    const pathLocation =
      probe.ok && probe.stdout.trim().length > 0
        ? probe.stdout.trim().split(/\r?\n/)[0].trim()
        : null;

    // Both version probes are independent subprocesses — resolve them together
    // rather than paying for one and then the other.
    const [bundledVersion, pathVersion] = await Promise.all([
      bundled ? cliVersionOf(bundled) : Promise.resolve(null),
      // Resolve the on-PATH binary's version. A dangling symlink / broken binary
      // yields null here even though `which` found a name — treat that as "not
      // really installed" so the user is still offered the install.
      pathLocation ? cliVersionOf('biorouter') : Promise.resolve(null),
    ]);
    const onPath = pathVersion !== null;

    const needsUpdate =
      onPath &&
      bundledVersion !== null &&
      pathVersion !== null &&
      isVersionOlder(pathVersion, bundledVersion);

    return {
      bundled,
      onPath,
      pathLocation,
      bundledVersion,
      pathVersion,
      needsUpdate,
      // `which` found a name but it won't run — a broken/dangling install.
      brokenOnPath: pathLocation !== null && pathVersion === null,
    };
  });

  ipcMain.handle('crew:credentials', async (event, action: unknown) => {
    if (!['status', 'init', 'unlock', 'lock'].includes(String(action)))
      throw new Error('Invalid Crew credential action.');
    const owner = BrowserWindow.fromWebContents(event.sender);
    const baseUrl = owner && biorouterdClients.get(owner.id)?.getConfig().baseUrl;
    if (!owner || !baseUrl) throw new Error('The local daemon is not available.');
    const settings = loadSettings();
    const headers = {
      'Content-Type': 'application/json',
      'X-Secret-Key': getServerSecret(settings),
      'X-User-Action': getUserActionKey(settings),
    };
    let passphrase: string | undefined;
    try {
      if (action === 'init' || action === 'unlock') {
        passphrase = await promptNativeSecret(
          action === 'init' ? 'Initialize Crew encrypted vault' : 'Unlock Crew encrypted vault',
          action === 'init'
            ? 'Choose a new vault passphrase for this fresh Crew profile. Existing keyring identities are not migrated.'
            : "Enter this Crew vault's passphrase."
        );
        if (passphrase === undefined) return { cancelled: true };
        if (Buffer.byteLength(passphrase, 'utf8') > 1024)
          throw new Error('Vault passphrase must be at most 1024 UTF-8 bytes.');
        if (action === 'init') {
          const confirmation = await promptNativeSecret(
            'Confirm Crew vault passphrase',
            'Enter the new Crew vault passphrase again.'
          );
          if (confirmation === undefined) return { cancelled: true };
          if (confirmation !== passphrase)
            throw new Error('Passphrases do not match. The vault was not initialized.');
        }
      }
      if (event.sender.isDestroyed()) throw new Error('The Crew window closed.');
      if (action !== 'status') {
        const response = await fetch(`${baseUrl}/crew/credentials/${action}`, {
          method: 'POST',
          headers,
          body: JSON.stringify(passphrase === undefined ? {} : { passphrase }),
          signal: AbortSignal.timeout(30000),
        });
        passphrase = undefined;
        if (!response.ok)
          throw new Error(
            action === 'init'
              ? 'Vault initialization was refused. Use a fresh Crew profile with no existing identities or credential backend.'
              : action === 'unlock'
                ? 'Vault unlock was refused. Check the passphrase and selected profile.'
                : 'Vault lock was refused by the daemon.'
          );
      }
      const response = await fetch(`${baseUrl}/crew/credentials`, {
        headers,
        signal: AbortSignal.timeout(10000),
      });
      if (!response.ok) throw new Error('Crew credential status is unavailable.');
      const status = await response.json();
      // `file` is the plain-file store, and only a development profile reports it: the daemon
      // chooses it when `BIOROUTER_DISABLE_KEYRING=true` AND `BIOROUTER_DEV_PROFILE_ROOT` is an
      // absolute path (`file_credentials_enabled`, crew/mod.rs), never as a fallback for a machine
      // with no keyring (QA T-49). Refusing it left Keys and security unreadable (QA Q2-02).
      if (
        !['keyring', 'encrypted_vault', 'file'].includes(status.backend) ||
        typeof status.initialized !== 'boolean' ||
        typeof status.locked !== 'boolean'
      )
        throw new Error('Invalid Crew credential status.');
      return { backend: status.backend, initialized: status.initialized, locked: status.locked };
    } finally {
      passphrase = undefined;
    }
  });

  // The rules (what each window asks, what a refusal says) live in `utils/crewSharePath.ts`;
  // this is only the Electron and daemon wiring, and the per-window gate (FILES-F2).
  ipcMain.handle('crew:select-transfer-file', async (event, raw: unknown) => {
    const request = parseCrewPickerRequest(raw);
    const owner = BrowserWindow.fromWebContents(event.sender);
    const baseUrl = owner && biorouterdClients.get(owner.id)?.getConfig().baseUrl;
    if (!owner || !baseUrl) throw new Error('The local daemon is not available.');
    return holdCrewSheet(crewSheetGate, owner.id, 'picker', () =>
      selectCrewTransferFile(request, {
        showOpenDialog: (options) => dialog.showOpenDialog(owner, options),
        showSaveDialog: (options) => dialog.showSaveDialog(owner, options),
        showMessageBox: (options) => dialog.showMessageBox(owner, options),
        crewFiles: async (endpoint, method, body) => {
          const settings = loadSettings();
          const response = await fetch(`${baseUrl}/crew/files${endpoint}`, {
            method,
            headers: {
              'Content-Type': 'application/json',
              'X-Secret-Key': getServerSecret(settings),
              'X-User-Action': getUserActionKey(settings),
            },
            body: JSON.stringify(body),
            signal: AbortSignal.timeout(15000),
          });
          return { ok: response.ok, body: await response.json().catch(() => null) };
        },
        isClosed: () => event.sender.isDestroyed() || owner.isDestroyed(),
      })
    );
  });

  ipcMain.handle('crew:authenticate', async (event, connectionId: unknown) => {
    if (typeof connectionId !== 'string' || !/^[a-zA-Z0-9_-]{1,128}$/.test(connectionId))
      return { success: false, error: 'Invalid Crew connection ID.' };
    return openCrewAuthentication(event, { kind: 'connection', connectionId });
  });

  // The Sign in window for a setup job waiting on the person (OW-9): the same terminal, prepared on
  // the job's own route, so one password covers install, start and connect.
  ipcMain.handle('crew:authenticate-setup', async (event, jobId: unknown) => {
    if (typeof jobId !== 'string' || !/^[a-zA-Z0-9_-]{1,128}$/.test(jobId))
      return { success: false, error: 'Invalid Crew setup ID.' };
    return openCrewAuthentication(event, { kind: 'setup', jobId });
  });

  // "Save Crew's server program…" (OW-9): a copy of the broker this build carries, for the manual
  // install. The renderer names the version and digest it showed; the file written is checked
  // against both, and against its own manifest, before the save dialog opens.
  ipcMain.handle('crew:save-broker', async (event, expected: unknown) => {
    const owner = BrowserWindow.fromWebContents(event.sender);
    if (!owner) return { success: false, error: 'The window is not available.' };
    return saveCrewBroker(expected, {
      brokerDirectory: () => crewBrokerDirectory(app),
      readFile: (file) => fs.readFile(file),
      writeFile: (file, data) => fs.writeFile(file, data, { mode: 0o755 }),
      defaultFolder: () => app.getPath('downloads'),
      showSaveDialog: (options) => dialog.showSaveDialog(owner, options),
    });
  });

  async function openCrewAuthentication(
    event: Electron.IpcMainInvokeEvent,
    target: CrewDaemonTerminalTarget
  ): Promise<CrewAuthenticationOpen> {
    const owner = event.sender;
    const ownerWindow = BrowserWindow.fromWebContents(owner);
    const baseUrl = ownerWindow && biorouterdClients.get(ownerWindow.id)?.getConfig().baseUrl;
    if (!baseUrl) return { success: false, error: 'The local daemon is not available.' };
    const key =
      target.kind === 'connection'
        ? `${owner.id}:${target.connectionId}`
        : `${owner.id}:setup:${target.jobId}`;
    const existing = crewAuthenticationSessions.get(key);
    if (existing && terminalSessions.getOwned(existing.sessionId, owner.id))
      return { success: true, sessionId: existing.sessionId, backend: 'pty', cwd: '' };
    // A window that asks again while this one is opening (a remount) attaches to the same session.
    return sharedOpening(crewAuthenticationPending, key, () =>
      startCrewAuthentication(owner, baseUrl, key, target)
    );
  }

  async function startCrewAuthentication(
    owner: Electron.WebContents,
    baseUrl: string,
    key: string,
    target: CrewDaemonTerminalTarget
  ): Promise<CrewAuthenticationOpen> {
    try {
      if (terminalSessions.countForOwner(owner.id) >= maxTerminalSessionsPerOwner())
        throw new Error('Close an existing terminal before opening SSH authentication.');
      const settings = loadSettings();
      const sessionId = crypto.randomUUID();
      let ended = false;
      const terminal = await createCrewDaemonTerminal(
        { baseUrl, secret: getServerSecret(settings), userAction: getUserActionKey(settings) },
        target,
        (data) => {
          if (!owner.isDestroyed()) owner.send('terminal:data', { sessionId, data });
        },
        (exitCode, failureCode) => {
          ended = true;
          if (crewAuthenticationSessions.get(key)?.sessionId === sessionId)
            crewAuthenticationSessions.delete(key);
          terminalSessions.forget(sessionId)?.removeOwnerDestroyedListener();
          if (!owner.isDestroyed())
            owner.send('terminal:exit', {
              sessionId,
              exitCode,
              ...(failureCode ? { code: failureCode } : {}),
            });
        }
      );
      if (owner.isDestroyed() || ended) {
        terminal.dispose();
        throw new Error('The authentication window or connection closed.');
      }
      registerTerminalOwnerTeardown(owner);
      const destroyed = () => disposeTerminalSession(sessionId);
      owner.once('destroyed', destroyed);
      terminalSessions.add(sessionId, {
        ownerId: owner.id,
        backend: 'pty',
        cwd: '',
        write: terminal.write,
        resize: terminal.resize,
        dispose: () => {
          if (crewAuthenticationSessions.get(key)?.sessionId === sessionId)
            crewAuthenticationSessions.delete(key);
          terminal.dispose();
        },
        removeOwnerDestroyedListener: () => owner.removeListener('destroyed', destroyed),
      });
      crewAuthenticationSessions.set(key, { sessionId });
      return { success: true, sessionId, backend: 'pty', cwd: '' };
    } catch (error) {
      return {
        success: false,
        error: error instanceof Error ? error.message : 'SSH authentication failed.',
      };
    }
  }

  ipcMain.handle('terminal:create', async (event, options?: TerminalCreateOptions) => {
    const cwd = usableWorkingDir(options?.workingDir) || os.homedir();
    const cols = terminalSize(options?.cols, 80, 24, 500);
    const rows = terminalSize(options?.rows, 18, 8, 200);
    const { shellPath, ptyArgs, processArgs } = terminalShell();
    const sessionId = crypto.randomUUID();
    const owner = event.sender;

    // Loaded BEFORE the teardown registration, not inside the try below, so the
    // span from "this window's shells can be released" to "this session is in
    // the registry" contains no await. Awaiting in that span would let a reload
    // fire `releaseOwner` while this session is not yet registered, and the pty
    // would then spawn and register under a dead document that can never send
    // `terminal:dispose` for it. `loadNodePty` resolves to null rather than
    // rejecting, so hoisting it out of the try changes no error handling.
    const pty = await loadNodePty();

    // Reload / navigate / crash all free this window's shells. Registered per
    // webContents, idempotently, so it survives the renderer being replaced.
    registerTerminalOwnerTeardown(owner);

    try {
      const sessionLimit = maxTerminalSessionsPerOwner();
      if (terminalSessions.countForOwner(owner.id) >= sessionLimit) {
        return { success: false, error: terminalSessionLimitMessage(sessionLimit) };
      }
      const backend = startTerminalPane(owner, sessionId, pty, {
        file: shellPath,
        ptyArgs,
        processArgs,
        cwd,
        env: terminalEnv(),
        cols,
        rows,
      });
      return { success: true, sessionId, cwd, backend };
    } catch (error) {
      return { success: false, error: (error as Error).message };
    }
  });

  // A session may only be driven by the renderer that created it. Without this,
  // any window holding a session id could write into (or kill) another window's
  // shell.
  const ownedTerminalSession = (event: Electron.IpcMainInvokeEvent, sessionId: string) =>
    terminalSessions.getOwned(sessionId, event.sender.id) ?? null;

  ipcMain.handle('terminal:write', async (event, sessionId: string, data: string) => {
    const session = ownedTerminalSession(event, sessionId);
    if (!session) return { success: false, error: 'This terminal is no longer running.' };
    session.write(data);
    return { success: true };
  });

  ipcMain.handle(
    'terminal:resize',
    async (event, sessionId: string, cols: number, rows: number) => {
      const session = ownedTerminalSession(event, sessionId);
      if (!session) return { success: false, error: 'This terminal is no longer running.' };
      session.resize(cols, rows);
      return { success: true };
    }
  );

  ipcMain.handle('terminal:dispose', async (event, sessionId: string) => {
    if (!ownedTerminalSession(event, sessionId)) {
      return { success: false, error: 'This terminal is no longer running.' };
    }
    disposeTerminalSession(sessionId);
    return { success: true };
  });

  // Provider accounts: sign a Claude Code or Codex account in. The renderer sends the account id
  // and nothing else. Main checks it against the selector rule, builds the argv from its own
  // bundled `biorouter` (never one on PATH), and starts a pane whose program is that argv, with no
  // shell, in the home folder. `utils/accountSignIn.ts` holds the rules.
  const accountSignInLaunch = (account: unknown) => {
    if (!isSignInAccount(account)) return null;
    let cli: string;
    try {
      cli = getBiorouterCliBinaryPath(app);
    } catch {
      return null;
    }
    return signInLaunch(cli, account, {
      home: os.homedir(),
      terminalEnv: terminalEnv(),
      pathRoot: process.env.BIOROUTER_PATH_ROOT,
      platform: process.platform,
    });
  };

  // The line the card shows before the click, and whether Sign in can work in this copy.
  ipcMain.handle('terminal:sign-in-line', async (_event, account: unknown) => {
    const launch = accountSignInLaunch(account);
    return launch ? { available: true, line: launch.line } : { available: false };
  });

  ipcMain.handle(
    'terminal:sign-in',
    async (event, account: unknown, options?: { cols?: number; rows?: number }) => {
      if (!isSignInAccount(account))
        return { success: false, error: 'That is not a Claude Code or Codex account.' };
      const launch = accountSignInLaunch(account);
      if (!launch)
        return {
          success: false,
          error: 'This copy of Biorouter has no command-line app to sign in with.',
        };
      const owner = event.sender;
      const cols = terminalSize(options?.cols, 80, 24, 500);
      const rows = terminalSize(options?.rows, 18, 8, 200);
      const sessionId = crypto.randomUUID();
      // Loaded before the teardown registration, as `terminal:create` does, so nothing awaits
      // between "this window's panes can be released" and "this pane is registered".
      const pty = await loadNodePty();
      registerTerminalOwnerTeardown(owner);
      const sessionLimit = maxTerminalSessionsPerOwner();
      if (terminalSessions.countForOwner(owner.id) >= sessionLimit)
        return { success: false, error: terminalSessionLimitMessage(sessionLimit) };
      try {
        const backend = startTerminalPane(owner, sessionId, pty, {
          file: launch.file,
          ptyArgs: launch.args,
          processArgs: launch.args,
          cwd: launch.cwd,
          env: launch.env,
          cols,
          rows,
        });
        return { success: true, sessionId, cwd: launch.cwd, backend, line: launch.line };
      } catch (error) {
        return { success: false, error: (error as Error).message };
      }
    }
  );

  // Launch the installed CLI in the user's terminal app. Assumes `biorouter`
  // is already on PATH (the renderer checks `cli:status` first and offers the
  // install flow otherwise).
  ipcMain.handle('cli:launch', async (_event, workingDir?: string) => {
    // Launch the CLI in `workingDir` when supplied (the chat's working
    // directory) so the terminal opens in the exact folder the user is
    // working in, rather than the terminal's default/home directory. Only
    // honor an existing directory; fall back to no `cd` otherwise.
    const cwd = usableWorkingDir(workingDir);
    try {
      if (process.platform === 'darwin') {
        // Open Terminal.app with `do script`, which runs the literal `biorouter`
        // command in a new window (prefixed with a `cd` into the working
        // directory). This is transparent — the user sees `biorouter` run, not a
        // generated helper script — and relies on the CLI already being on PATH.
        const doScript = cwd ? `cd ${shellQuote(cwd)} && biorouter` : 'biorouter';
        // Escape for the AppleScript string literal: backslashes first, then
        // double quotes.
        const asLiteral = doScript.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
        const res = await runProbe(
          'osascript',
          [
            '-e',
            `tell application "Terminal" to do script "${asLiteral}"`,
            '-e',
            'tell application "Terminal" to activate',
          ],
          15_000
        );
        if (!res.ok) {
          return { success: false, error: (res.stderr || 'Failed to open Terminal').trim() };
        }
        return { success: true };
      }

      if (process.platform === 'win32') {
        // `start` opens a new console window that keeps running the CLI.
        // `/d <dir>` sets that window's starting directory.
        const startArgs = ['/c', 'start', 'Biorouter CLI'];
        if (cwd) {
          startArgs.push('/d', cwd);
        }
        startArgs.push('cmd', '/k', 'biorouter');
        const child = spawn('cmd.exe', startArgs, {
          env: SPAWN_ENV,
          detached: true,
          stdio: 'ignore',
          // A VISIBLE WINDOW IS WANTED HERE — the user clicked "open the CLI in
          // a terminal" — but this option is NOT what delivers it, and writing
          // it as though it were is how the feature gets broken later. The
          // window comes from `start`, which Microsoft documents as starting "a
          // separate Command Prompt window to run a specified program"; `/b` is
          // its opt-out. Inside Electron `windowsHide: false` cannot summon a
          // console at all, because Electron sets kHideConsoleWindows on every
          // Node environment it makes and libuv then takes the hiding branch
          // whatever the caller passed. So this records intent for the
          // console-window census, and nothing else. If anyone "simplifies"
          // this to spawn `cmd /k biorouter` directly, the terminal silently
          // stops appearing (#368).
          windowsHide: false,
        });
        child.unref();
        return { success: true };
      }

      // Linux: walk the common terminal emulators and use the first available.
      const candidates: [string, string[]][] = [
        ['x-terminal-emulator', ['-e', 'biorouter']],
        ['gnome-terminal', ['--', 'biorouter']],
        ['konsole', ['-e', 'biorouter']],
        ['xfce4-terminal', ['-e', 'biorouter']],
        ['kitty', ['biorouter']],
        ['alacritty', ['-e', 'biorouter']],
        ['xterm', ['-e', 'biorouter']],
      ];
      for (const [term, args] of candidates) {
        const found = await runProbe('which', [term]);
        if (found.ok && found.stdout.trim()) {
          const child = spawn(term, args, {
            env: SPAWN_ENV,
            detached: true,
            stdio: 'ignore',
            // A visible window is wanted, same as the Windows branch above:
            // this is the user's own terminal emulator, opened because they
            // asked for it. `windowsHide` has no meaning on Linux; it is
            // written so this site reads the same as its Windows twin and so
            // the census sees a decision rather than an omission.
            windowsHide: false,
            ...(cwd ? { cwd } : {}),
          });
          child.unref();
          return { success: true };
        }
      }
      return {
        success: false,
        error: 'No terminal emulator found. Run `biorouter` from your terminal instead.',
      };
    } catch (e) {
      return { success: false, error: (e as Error).message };
    }
  });

  // Install the bundled CLI onto PATH by delegating to `biorouter setup-path`.
  ipcMain.handle('cli:install', async () => {
    let cli: string;
    try {
      cli = getBiorouterCliBinaryPath(app);
    } catch (e) {
      return { success: false, error: `Bundled CLI not found: ${(e as Error).message}` };
    }
    const res = await runProbe(cli, ['setup-path'], 60_000);
    if (res.ok) {
      // The CLI just changed what's on PATH; a stale cached probe would report
      // the pre-install state back to the modal's verification step.
      invalidateDependencyCache();
      return { success: true, output: res.stdout.trim() };
    }
    return {
      success: false,
      error: (res.stderr || res.stdout || `setup-path exited with ${res.code}`).trim(),
      command: `${cli} setup-path`,
    };
  });
}

const createNewWindow = async (app: App, dir?: string | null) => {
  const recentDirs = loadRecentDirs();
  const openDir = dir || (recentDirs.length > 0 ? recentDirs[0] : undefined);
  return await createChat(app, undefined, openDir);
};

/**
 * **Focus Biorouter Window** (⌘⌥G) and hiding the Dock icon: the chat windows come forward, the
 * newest gets the input focus, and with none open a new one opens. Never a dictation window, which
 * is hidden on purpose and would otherwise be shown, or counted as the open window.
 */
const focusWindow = () => {
  const windows = menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow);
  if (windows.length > 0) {
    windows.forEach((win) => revealFromMenuBar(win, process.platform));
    windows[windows.length - 1].webContents.send('focus-input');
  } else {
    createNewWindow(app);
  }
};

/**
 * "New Chat" — Cmd+T, the browser's new-tab key.
 *
 * It must be a menu item, not a renderer keydown listener, and this is not a
 * style preference: an Electron menu accelerator is consumed by the menu before
 * the web contents ever sees the key, so a listener in the renderer could never
 * have won. Cmd+T was already claimed here (it sent `set-view ''`, which merely
 * navigated Home), which is exactly the trap `role: 'close'` set for Cmd+W —
 * a key silently owned by the menu, with the renderer helpless.
 *
 * The renderer decides what "new tab" means (chatGroups' newTabRegistry); if it
 * has no tab surface mounted it navigates to /pair and opens one there, so
 * Cmd+T works from Settings exactly as it does in a browser from any page.
 *
 * Prefer the window Electron hands the click over getFocusedWindow(), for the
 * reason the Close Tab item documents: the accelerator fires FOR a window, and
 * getFocusedWindow() returns null often enough (e.g. under an automation
 * driver) that relying on it alone makes the key silently do nothing.
 */
function newChatTabItem(label: string, accelerator?: string): MenuItemConstructorOptions {
  return {
    label,
    ...(accelerator ? { accelerator } : {}),
    click(_item, browserWindow) {
      const target =
        browserWindow instanceof BrowserWindow ? browserWindow : BrowserWindow.getFocusedWindow();
      target?.webContents.send('new-chat-tab');
    },
  };
}

function buildApplicationMenu() {
  const isMac = process.platform === 'darwin';

  // Find submenu — inserted into Edit after Select All (roles don't allow inline custom items)
  const findSubmenu: MenuItemConstructorOptions[] = [
    {
      label: 'Find…',
      accelerator: isMac ? 'Command+F' : 'Control+F',
      click() {
        BrowserWindow.getFocusedWindow()?.webContents.send('find-command');
      },
    },
    {
      label: 'Find Next',
      accelerator: isMac ? 'Command+G' : 'Control+G',
      click() {
        BrowserWindow.getFocusedWindow()?.webContents.send('find-next');
      },
    },
    {
      label: 'Find Previous',
      accelerator: isMac ? 'Shift+Command+G' : 'Shift+Control+G',
      click() {
        BrowserWindow.getFocusedWindow()?.webContents.send('find-previous');
      },
    },
    ...(isMac
      ? [
          {
            label: 'Use Selection for Find',
            accelerator: 'Command+E',
            click() {
              BrowserWindow.getFocusedWindow()?.webContents.send('use-selection-find');
            },
          } as MenuItemConstructorOptions,
        ]
      : []),
  ];

  const template: MenuItemConstructorOptions[] = [
    // ── Biorouter app menu (macOS only) ──────────────────────────────────
    ...(isMac
      ? [
          {
            label: 'Biorouter',
            submenu: [
              { role: 'about' as const },
              { type: 'separator' as const },
              {
                label: 'Settings',
                accelerator: 'CmdOrCtrl+,',
                click() {
                  BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'settings');
                },
              },
              { type: 'separator' as const },
              {
                label: 'Check for Updates…',
                click: openUpdateSettings,
              },
              {
                label: 'Check for Dependencies…',
                click(_item, browserWindow) {
                  const target =
                    browserWindow instanceof BrowserWindow
                      ? browserWindow
                      : BrowserWindow.getFocusedWindow();
                  if (target) void triggerDependencyCheck(target);
                },
              },
              {
                label: 'Check for Extension and Skill Updates',
                click() {
                  runExtensionAndSkillUpdateCheck();
                },
              },
              { type: 'separator' as const },
              { role: 'quit' as const, label: 'Quit Biorouter' },
            ],
          } as MenuItemConstructorOptions,
        ]
      : []),

    // ── Go ────────────────────────────────────────────────────────────────
    {
      label: 'Go',
      submenu: [
        {
          label: 'Home',
          accelerator: 'CmdOrCtrl+1',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', '');
          },
        },
        newChatTabItem('New Chat', 'CmdOrCtrl+T'),
        {
          label: 'History',
          accelerator: 'CmdOrCtrl+2',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'sessions');
          },
        },
        { type: 'separator' as const },
        {
          label: 'Workflows',
          accelerator: 'CmdOrCtrl+3',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'workflows');
          },
        },
        {
          label: 'Scheduler',
          accelerator: 'CmdOrCtrl+4',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'schedules');
          },
        },
        { type: 'separator' as const },
        {
          label: 'Extensions',
          accelerator: 'CmdOrCtrl+5',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'extensions');
          },
        },
        {
          label: 'Skills',
          accelerator: 'CmdOrCtrl+6',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'skills');
          },
        },
      ],
    },

    // ── File ─────────────────────────────────────────────────────────────
    {
      label: 'File',
      submenu: [
        // Same item, no accelerator — Go owns the key, File carries the
        // discoverable duplicate. Both must do the same thing or the menu lies.
        newChatTabItem('New Chat'),
        {
          label: 'New Window',
          accelerator: isMac ? 'Cmd+N' : 'Ctrl+N',
          click() {
            // ⚠ Call the function, do NOT `ipcMain.emit('create-chat-window')`.
            //
            // `ipcMain` is a plain EventEmitter, so a bare `emit` invokes the
            // listener with `event === undefined`. Since #78 that listener
            // anchors the new window on `event.sender`, so the bare emit threw
            // a TypeError inside an async listener: an unhandled rejection, no
            // window, and nothing on screen to say why. Cmd+N did nothing at
            // all, and the dock menu and titlebar control kept working, which
            // is presumably why it went unnoticed.
            //
            // A menu click has no renderer sender to anchor on by nature, so
            // the IPC handler is the wrong door for it. This is the same call
            // the dock menu makes.
            void createNewWindow(app);
          },
        },
        { type: 'separator' as const },
        {
          label: 'Open Directory…',
          accelerator: 'CmdOrCtrl+O',
          click: () => openDirectoryDialog(),
        },
        ...(() => {
          const recentFiles = buildRecentFilesMenu();
          return recentFiles.length > 0
            ? [{ label: 'Recent Directories', submenu: recentFiles } as MenuItemConstructorOptions]
            : [];
        })(),
        { type: 'separator' as const },
        // Cmd+W closes the TAB, Shift+Cmd+W closes the window — Safari/Chrome's
        // split, and now ours, because /pair is a tabbed surface.
        //
        // This item must exist. `role: 'close'` silently claims CmdOrCtrl+W as
        // its default accelerator, and a menu accelerator is consumed before the
        // renderer sees the keydown — so no amount of renderer-side key handling
        // could have closed a tab instead. It would have closed the window and
        // every tab in it. The renderer decides what to do (chatGroups'
        // closeActiveTabRegistry); if it has no tab to close it calls
        // 'close-window' itself, so a tabless route still closes on Cmd+W.
        {
          label: 'Close Tab',
          accelerator: 'CmdOrCtrl+W',
          // Prefer the window Electron hands the click over getFocusedWindow():
          // the accelerator fires FOR a window, and that window is the honest
          // target. getFocusedWindow() is only the fallback (and it returns null
          // often enough — e.g. under an automation driver — that relying on it
          // alone makes Cmd+W silently do nothing).
          click(_item, browserWindow) {
            const target =
              browserWindow instanceof BrowserWindow
                ? browserWindow
                : BrowserWindow.getFocusedWindow();
            target?.webContents.send('close-active-tab');
          },
        },
        { role: 'close' as const, label: 'Close Window', accelerator: 'Shift+CmdOrCtrl+W' },
        {
          label: 'Focus Biorouter Window',
          accelerator: 'CmdOrCtrl+Alt+G',
          click() {
            focusWindow();
          },
        },
      ],
    },

    // ── Edit (standard roles + Find inserted after build) ─────────────
    { role: 'editMenu' as const },

    // ── Extensions ───────────────────────────────────────────────────────
    {
      label: 'Extensions',
      submenu: [
        {
          label: 'Install Extension (.brxt)',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'extensions');
          },
        },
        {
          label: 'Browse Extensions',
          click() {
            shell.openExternal('http://biorouter.ucsf.edu/baam');
          },
        },
        {
          label: 'Add Custom Extension…',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'extensions');
          },
        },
        { type: 'separator' as const },
        {
          label: 'Check for Extension and Skill Updates',
          click() {
            runExtensionAndSkillUpdateCheck();
          },
        },
      ],
    },

    // ── Providers ────────────────────────────────────────────────────────
    {
      label: 'Providers',
      submenu: [
        {
          label: 'Configure Providers…',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'configure-providers');
          },
        },
        {
          label: 'Switch Model…',
          click() {
            // The Models page (models page design PR 2), where the default model is changed.
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'models');
          },
        },
        {
          label: 'Reset Provider',
          click() {
            BrowserWindow.getFocusedWindow()?.webContents.send('set-view', 'configure-providers');
          },
        },
      ],
    },

    // ── View (theme toggles + standard Electron view roles) ──────────────
    {
      label: 'View',
      submenu: [
        {
          label: 'Light Mode',
          click() {
            BrowserWindow.getAllWindows().forEach((w) =>
              w.webContents.send('theme-changed', { theme: 'light', useSystemTheme: false })
            );
          },
        },
        {
          label: 'Dark Mode',
          click() {
            BrowserWindow.getAllWindows().forEach((w) =>
              w.webContents.send('theme-changed', { theme: 'dark', useSystemTheme: false })
            );
          },
        },
        {
          label: 'System Mode',
          click() {
            // useSystemTheme: true — ThemeContext reads OS preference and ignores the theme field
            BrowserWindow.getAllWindows().forEach((w) =>
              w.webContents.send('theme-changed', { theme: 'light', useSystemTheme: true })
            );
          },
        },
        { type: 'separator' as const },
        // panel.md 11: ⌥⌘B, beside the renderer's ⌘B for the left column. A menu accelerator
        // still reaches the window while a page in the panel has focus. The renderer answers it
        // (`requestPanelToggle`), as Close Tab's `close-active-tab` is answered.
        {
          label: 'Show or Hide Side Panel',
          accelerator: 'CmdOrCtrl+Alt+B',
          click(_item, browserWindow) {
            const target =
              browserWindow instanceof BrowserWindow
                ? browserWindow
                : BrowserWindow.getFocusedWindow();
            target?.webContents.send('toggle-side-panel');
          },
        },
        { type: 'separator' as const },
        { role: 'reload' as const },
        { role: 'forceReload' as const },
        { role: 'toggleDevTools' as const },
        { type: 'separator' as const },
        { role: 'resetZoom' as const },
        { role: 'zoomIn' as const },
        { role: 'zoomOut' as const },
        { type: 'separator' as const },
        { role: 'togglefullscreen' as const },
      ],
    },

    // ── Help ─────────────────────────────────────────────────────────────
    {
      label: 'Help',
      submenu: [
        {
          label: 'Biorouter Documentation',
          click() {
            shell.openExternal('http://biorouter.ucsf.edu/docs');
          },
        },
        { type: 'separator' as const },
        {
          label: 'Report a Bug…',
          click() {
            shell.openExternal(
              'https://github.com/BaranziniLab/biorouter/issues/new?template=bug_report.md'
            );
          },
        },
        {
          label: 'Request a Feature…',
          click() {
            shell.openExternal(
              'https://github.com/BaranziniLab/biorouter/issues/new?template=feature_request.md'
            );
          },
        },
        { type: 'separator' as const },
        { label: `v${version || biorouterVersion(app)}`, enabled: false },
      ],
    },

    // ── Window (standard roles; Always on Top added after build) ─────────
    { role: 'windowMenu' as const },
  ];

  const menu = Menu.buildFromTemplate(template);

  // Insert Find submenu into Edit after Select All
  // (role: 'editMenu' expands to system defaults; custom items can't be inlined)
  const editMenu = menu.items.find((item) => item.label === 'Edit');
  if (editMenu?.submenu) {
    const selectAllIndex = editMenu.submenu.items.findIndex((item) => item.label === 'Select All');
    if (selectAllIndex >= 0) {
      editMenu.submenu.insert(
        selectAllIndex + 1,
        new MenuItem({ label: 'Find', submenu: Menu.buildFromTemplate(findSubmenu) })
      );
    }
  }

  // Add Always on Top to Window menu.
  const windowMenu = menu.items.find((item) => item.label === 'Window');
  if (windowMenu?.submenu) {
    const alwaysOnTopItem = new MenuItem({
      label: 'Always on Top',
      type: 'checkbox',
      // NO accelerator. This used to be Cmd+Shift+T — which is the universal
      // browser "reopen the last closed tab" chord, one keystroke away from this
      // app's own Cmd+T ("New Chat"). Users hit it by reflex and silently pinned
      // whatever window was focused (at launch, the first one) above every other
      // window — their own apps AND their other BioRouter windows — with no way
      // to tell why clicking elsewhere no longer brought a window forward. The
      // feature stays reachable from this menu; it no longer has a footgun chord.
      click(menuItem) {
        const win = BrowserWindow.getFocusedWindow();
        if (!win) {
          // Nothing focused: keep the checkmark honest rather than leaving it
          // reflecting a window that is no longer there.
          menuItem.checked = false;
          return;
        }
        // Decide from THIS window's real level, not from the shared menu item's
        // `checked`. The item is one global object across every window, so a
        // stale `checked` (set while a DIFFERENT window was focused) would
        // otherwise pin/un-pin the wrong window — the exact reason a pinned
        // window could not be released from any other window.
        const next = !win.isAlwaysOnTop();
        if (isMac) win.setAlwaysOnTop(next, 'floating');
        else win.setAlwaysOnTop(next);
        menuItem.checked = next;
      },
    });
    windowMenu.submenu.append(alwaysOnTopItem);

    // Keep the checkmark tracking whichever window is now focused, so the toggle
    // always acts on — and always reflects — the window the user is looking at.
    app.on('browser-window-focus', (_event, win) => {
      alwaysOnTopItem.checked = win.isAlwaysOnTop();
    });
  }

  Menu.setApplicationMenu(menu);
}

/**
 * Re-claim `biorouter://` if something else holds it.
 *
 * Older dev builds registered the bare Electron shell as the handler, which
 * silently broke every shared workflow link on that machine — the shell has no
 * app to run, so it launches and exits. Re-asserting on each packaged launch
 * heals those machines without the user having to know any of this.
 */
function ensureDeepLinkHandler() {
  if (!app.isPackaged) return;
  try {
    if (app.isDefaultProtocolClient('biorouter')) return;
    const reclaimed = app.setAsDefaultProtocolClient('biorouter');
    log.info(
      `[Main] biorouter:// was claimed by another app; reclaim ${reclaimed ? 'ok' : 'failed'}`
    );
  } catch (error) {
    log.warn('[Main] Could not verify biorouter:// handler registration:', error);
  }
}

/**
 * Install the app's own hooks on one session.
 *
 * Called for every session in `appSessions()` — `defaultSession` AND the
 * renderer's `persist:` partition — before the first window exists, because
 * these are what decide whether a permission is granted and which CSP the
 * document runs under.
 *
 * ⚠ **Both permission handlers, or neither.** An unhandled session GRANTS by
 * default: a partitioned view with no handler returns `granted` for
 * notifications and allows geolocation while the app's own handler is never
 * consulted. That was measured for `utils/embeddedBrowser.ts`'s partition and
 * is the same fact that left the app's own windows unguarded here.
 */
function laptopDictationPolicy(): { enabled: boolean; capture: boolean } {
  if (!loadSettings().externalBiorouterd?.enabled && !process.env.BIOROUTER_EXTERNAL_BACKEND)
    return { enabled: true, capture: true };
  return readLaptopDictationPolicy();
}

function laptopDictationCaptureAllowed(): boolean {
  const policy = laptopDictationPolicy();
  return policy.enabled && policy.capture;
}

function installSessionHooks(ses: Electron.Session, appEntryUrl: URL): void {
  ses.setPermissionCheckHandler((_webContents, permission, requestingOrigin, details) =>
    isAllowedRendererPermission(
      permission,
      details.requestingUrl || requestingOrigin,
      appEntryUrl,
      [details.mediaType ?? 'unknown'],
      // The microphone goes to the main frame only (DD-65): no artifact or
      // preview frame may ever hold it.
      details.isMainFrame,
      laptopDictationCaptureAllowed()
    )
  );
  ses.setPermissionRequestHandler((_webContents, permission, callback, details) => {
    const mediaTypes = 'mediaTypes' in details ? (details.mediaTypes ?? []) : [];
    callback(
      isAllowedRendererPermission(
        permission,
        details.requestingUrl,
        appEntryUrl,
        mediaTypes,
        details.isMainFrame,
        laptopDictationCaptureAllowed()
      )
    );
  });

  const buildConnectSrc = (): string => {
    const sources = [
      "'self'",
      'http://127.0.0.1:*',
      // BR-71 §4.3: the workspace channel (`hooks/useWorkspaceChannel.ts`) is
      // the renderer's only WebSocket to the daemon. CSP will not stretch an
      // `http:` source over a `ws:` URL — CSP3 §6.6.2.6 relaxes `http`→`https`
      // and `ws`→`wss`/`http`/`https`, never `http`→`ws` — so without this the
      // socket is blocked before it leaves the renderer and every
      // `workspace_list` reports `gui_attached: false` with the GUI on screen.
      'ws://127.0.0.1:*',
      'https://api.github.com',
      'https://github.com',
      'https://objects.githubusercontent.com',
    ];

    const settings = loadSettings();
    if (settings.externalBiorouterd?.enabled && settings.externalBiorouterd.url) {
      try {
        const externalUrl = new URL(settings.externalBiorouterd.url);
        sources.push(externalUrl.origin);
        // Same reason as the loopback ws entry above: an external backend needs
        // the ws form of its own origin, derived exactly the way the hook
        // derives the socket URL (`getApiUrl(...).replace(/^http/, 'ws')`).
        sources.push(externalUrl.origin.replace(/^http/, 'ws'));
      } catch {
        console.warn('Invalid external biorouterd URL in settings, skipping CSP entry');
      }
    }

    return sources.join(' ');
  };

  // Add CSP headers to all sessions
  ses.webRequest.onHeadersReceived((details, callback) => {
    // Standalone artifact files contain a sandboxed srcdoc preview. Its inline
    // chart runtime must execute, but the artifact must not fetch remote code,
    // beacon data, or connect to local services.
    const isArtifactWindow =
      details.url.startsWith('file://') && details.url.includes('biorouter-artifacts');
    const external = isArtifactWindow ? undefined : loadSettings().externalBiorouterd;
    const usesRemoteHttp = Boolean(
      external?.enabled && external.url && remoteHttpBackendUrl(external.url)
    );

    const csp = isArtifactWindow
      ? ARTIFACT_WRAPPER_CSP
      : "default-src 'self';" +
        "style-src 'self' 'unsafe-inline';" +
        // `wasm-unsafe-eval`, NOT `unsafe-eval`. pdf.js 6 ships its JPEG 2000,
        // JBIG2 and colour-management decoders as WebAssembly, and Chromium
        // blocks WASM outright unless this token is present. It does NOT permit
        // `eval` or `new Function`; pdf.js dropped its need for those in
        // 5.7.284, so the older advice to add `unsafe-eval` is stale and would
        // widen this policy for nothing.
        // `'unsafe-inline'` is here because `index.html` opens with an inline
        // script — the pre-hydration theme-family boot, which sets
        // `data-theme` before first paint so a non-default family does not
        // flash Parchment. The `<meta>` policy grants it; this one did not,
        // and the two policies INTERSECT. Measured on Electron 39.8.10 with
        // this header on the renderer's own session: without the token the
        // boot script is blocked in both the packaged `file://` renderer and
        // the dev `http://localhost:517x` one, and vite's react-refresh
        // preamble is inline too.
        //
        // ⚠ This does NOT widen the effective policy. The meta has always
        // permitted inline script and has always been enforced, so the
        // intersection is unchanged; what changes is that the header now
        // agrees with it. Tightening this for real means removing the token
        // from BOTH files and giving the boot script a hash — a separate
        // change with its own measurement.
        "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval';" +
        // No web image (OP-P0-09, owner answer D15). A remote image in markdown
        // waits for a click, and the click is fetched here in the main process
        // (`REMOTE_IMAGE_CHANNEL`, `utils/remoteImageFetch.ts`) and drawn from a
        // `blob:` URL, so nothing in this renderer can reach the web on its own:
        // a component that forgot the click would still request nothing. The
        // app's own images are `'self'`, and what it makes is `data:` or `blob:`.
        //
        // ⚠ The `<meta>` in index.html keeps `https:`, deliberately: it is also
        // the only image policy of the page `biorouter serve` sends to a
        // browser, where there is no main process and the click sets the
        // address itself. Both policies apply here and the stricter wins.
        // `src/imgSrcCsp.test.ts` pins both.
        "img-src 'self' data: blob:;" +
        `connect-src ${buildConnectSrc()};` +
        "object-src 'none';" +
        // Every frame this document creates is `srcdoc`: the artifact preview
        // (`components/artifacts/ArtifactViewer.tsx`), a workbook sheet
        // (`DocumentPreview.tsx`) and a notebook's HTML output
        // (`NotebookPreview.tsx`). `permissionPolicy.ts`'s
        // `isAllowedArtifactFrameNavigation` then admits nothing but
        // `about:srcdoc` and `about:blank` on `will-frame-navigate`.
        //
        // So `blob: https: http:` were all dead. Nothing frames a remote page;
        // the blob URLs in this renderer are `<img>` sources, downloads and
        // `window.open`, none of which `frame-src` governs; a PDF renders onto a
        // canvas through pdf.js rather than in a frame; and the live browser is a
        // `WebContentsView` (`utils/embeddedBrowser.ts`), a top-level context
        // outside this policy entirely. `http:` was recorded as load-bearing for
        // the MCP-apps proxy iframe, which ran at the daemon's origin and was
        // removed in September 2026 (`docs/history/mcp-apps-removal/`); the other
        // two were never traced to a frame at all.
        //
        // ⚠ Both policies apply to this window and the stricter wins, so this
        // and the `<meta>` in index.html move together or not at all —
        // `src/frameSrcCsp.test.ts` pins the pair.
        //
        // That sentence was ASPIRATIONAL until September 2026 and is now true
        // only because `installSessionHooks` runs on the renderer's partition
        // as well as on `defaultSession`. While it ran on `defaultSession`
        // alone this header reached no window the user could see, the `<meta>`
        // was the only policy enforcing, and a `securitypolicyviolation` in
        // the running app reported an `originalPolicy` byte-for-byte equal to
        // the meta — one event where two enforcing policies produce two.
        // `src/rendererSessionHooks.test.ts` pins the mechanism; a pin on the
        // policy strings alone cannot notice which of them is live.
        "frame-src 'self';" +
        "font-src 'self' data: https:;" +
        "media-src 'self' mediastream:;" +
        "form-action 'none';" +
        "base-uri 'self';" +
        "manifest-src 'self';" +
        "worker-src 'self';" +
        // A configured HTTP server may not serve TLS. Preserve its chosen
        // transport so the existing O-18 warning can ask before dictation;
        // the connect-src allowlist still restricts its origin.
        (usesRemoteHttp ? '' : 'upgrade-insecure-requests;');

    callback({
      responseHeaders: {
        ...details.responseHeaders,
        'Content-Security-Policy': csp,
      },
    });
  });
}

/**
 * The one hook that stays on `defaultSession` alone, deliberately.
 *
 * It rewrites the `Origin` of every request in the session to the vite dev
 * origin. It has been here since the initial commit, and it is **not**
 * extended to the renderer's partition:
 *
 * - The renderer does not need it. A packaged `file://` document sends NO
 *   `Origin` on `fetch` and Electron does not CORS-check a `file://` initiator
 *   (measured: a fetch to loopback returns 200 with no
 *   `Access-Control-Allow-Origin` in the response at all). Its WebSocket sends
 *   `Origin: file://` and the dev renderer sends `http://localhost:517x`; the
 *   daemon admits whichever of the two this process declared when it spawned it
 *   (`BIOROUTER_RENDERER_ORIGIN`, set beside the `startBiorouterd` calls) — the
 *   `file://` literal included, since QA-D F7's review, so that a daemon nobody
 *   declared it to (a `biorouter serve` one) admits no local file's socket.
 *   Every gate already passes on the renderer's real origin.
 * - Extending it would be strictly worse. The daemon's socket gates are
 *   same-origin tests (`origin_matches_host`) against the browser-set `Origin`;
 *   replacing that with a value this process invented means the check is
 *   validating our own constant instead of the renderer's identity.
 *
 * So it keeps the reach it has always had. `src/rendererSessionHooks.test.ts`
 * carries this as the one documented exception to hook twinning — a new
 * `defaultSession` hook fails that test rather than silently joining it.
 */
function installDefaultSessionOnlyHooks(): void {
  session.defaultSession.webRequest.onBeforeSendHeaders((details, callback) => {
    details.requestHeaders['Origin'] = 'http://localhost:5173';
    callback({ cancel: false, requestHeaders: details.requestHeaders });
  });
}

async function appMain() {
  // Watch for the class of bug #88 was (anything that blocks the main thread says so in the
  // log instead of being visible only as "the app feels stuck"), from before the first window,
  // so a stall while the app starts is seen too. Each line names the IPC channels that ran.
  startMainThreadWatchdog();
  // The development auto-confirm for a dropped Crew file: an unpackaged app, a validated
  // development profile, ENABLE_PLAYWRIGHT, shared daemon mode, and its own explicit switch. It
  // fails closed (the native dialog stays on) and never throws, and says why when a set switch
  // is ignored.
  const crewShareAutoConfirmGate = resolveDevAutoConfirmShare({
    value: process.env[DEV_AUTO_CONFIRM_SHARE_ENV],
    isPackaged: app.isPackaged,
    developmentProfileRoot,
    testDriverEnabled: Boolean(process.env.ENABLE_PLAYWRIGHT),
    sharedDaemonEnabled: isSharedDaemonEnabled() && !loadSettings().externalBiorouterd?.enabled,
  });
  crewShareAutoConfirm = crewShareAutoConfirmGate.enabled;
  if (crewShareAutoConfirmGate.notice) log.warn(`[crew-share] ${crewShareAutoConfirmGate.notice}`);
  // Install synchronously before this function's first `await`.
  //
  // A permission handler or a CSP header installed after a window exists has
  // already missed that window's first document load, and window creation does
  // NOT wait for us: `open-url` and the `.brxt` file handlers each do their own
  // `await app.whenReady()` and then call `createNewWindow`. Their continuations
  // are queued after this one (this module registers `whenReady` at load time),
  // so everything before the first `await` here is guaranteed to run before any
  // of them — and nothing after it is.
  const appEntryUrl = rendererEntryUrl();
  for (const ses of appSessions()) {
    installSessionHooks(ses, appEntryUrl);
  }
  installDefaultSessionOnlyHooks();

  await configureProxy();

  ensureDeepLinkHandler();

  // Ensure Windows shims are available before any MCP processes are spawned
  await ensureWinShims();

  registerUpdateIpcHandlers();
  registerDependencyIpcHandlers();
  registerCliInstallHandlers();
  registerCrewShareHandler();

  // A locked screen ends any dictation: every window stops and inserts what it heard.
  powerMonitor.on('lock-screen', () => {
    if (anywhereState.phase === 'arming' && anywhereStartSentGeneration !== anywhereGeneration)
      cancelAnywhere();
    for (const win of BrowserWindow.getAllWindows()) {
      if (!win.isDestroyed()) win.webContents.send('dictation:lock-screen');
    }
  });

  try {
    globalShortcut.register('CommandOrControl+Alt+Shift+G', () => {
      createLauncher();
    });
  } catch (e) {
    console.error('Error registering launcher hotkey:', e);
  }

  try {
    globalShortcut.register('CommandOrControl+Alt+G', () => {
      focusWindow();
    });
  } catch (e) {
    console.error('Error registering focus window hotkey:', e);
  }

  // `lastDictation` and `copyLast` are **Copy last dictation** (F10, DD-102): offered while main
  // holds a text, and only its click writes that text to the clipboard.
  const anywhereTrayActions = {
    state: () => ({
      enabled: anywhereSettings.enabled && laptopDictationCaptureAllowed(),
      phase: anywhereState.phase,
      privateAvailable: Boolean(getUserActionKey(loadSettings())),
      lastDictation: lastDictationBeforeExpiry(lastDictation, Date.now()) !== null,
    }),
    start: () => void startAnywhere('tray', false),
    openSettings: () => void openAnywhereSettings(),
    privateStart: () =>
      void promptAnywherePrivateTerms().then((include) => {
        if (include !== null) void startAnywhere('tray', include);
      }),
    stop: () => void startAnywhere('tray', false),
    cancel: cancelAnywhere,
    copyLast: copyLastDictation,
  };
  setDictationAnywhereTrayActions(anywhereTrayActions);
  await readAnywhereSettings();
  anywhereState = nextAnywhereState(anywhereState, {
    type: anywhereSettings.enabled ? 'enable' : 'disable',
  });
  registerAnywhereShortcut();
  await readFnKeySettings();
  startFnKeyShortcut();
  // A grant made in System Settings reaches a new helper: look again when Biorouter comes back.
  app.on('browser-window-focus', () => fnKeyService?.refresh());
  await readInsertSettings();
  syncDictationHelpers();
  // The system's light or dark setting, for an appearance that follows it while no chat window is
  // alive to report the flip; a change that moves nothing is dropped.
  nativeTheme.on('updated', announceThemeAppearance);
  // Create tray if enabled in settings
  const settings = loadSettings();
  if (settings.showMenuBarIcon) {
    createTray();
  }

  // Handle dock icon visibility (macOS only)
  if (process.platform === 'darwin' && !settings.showDockIcon && settings.showMenuBarIcon) {
    app.dock?.hide();
  }

  const { dirPath } = parseArgs();

  if (!openUrlHandledLaunch) {
    await createNewWindow(app, dirPath);
  } else {
    log.info('[Main] Skipping window creation in appMain - open-url already handled launch');
  }

  void noticeHiddenLegacyFolder();

  // Background startup work — deliberately staggered.
  //
  // These three subsystems all used to fire into the same few seconds while the
  // renderer was still doing its first meaningful paint (#88). Their probes are
  // no longer synchronous, so they cannot freeze the main thread any more, but
  // they still compete for CPU, disk and network with the window the user is
  // trying to use. The gaps below keep them out of each other's way, and out of
  // the renderer's way, in a fixed order:
  //
  //   T+2s   auto-updater setup      (its own first network check lands at T+7s)
  //   T+6s   dependency check        (spawns `biorouter doctor`, ~3.5 s of work)
  //   T+15s  extension update check  (GitHub API per extension, then `uv sync`)
  //
  // Raising a delay is safe. Lowering one puts work back into the paint window.
  setTimeout(() => {
    if (shouldSetupUpdater()) {
      log.info('Setting up auto-updater after window creation...');
      try {
        setupAutoUpdater();
      } catch (error) {
        log.error('Error setting up auto-updater:', error);
      }
    }
  }, STARTUP_UPDATER_SETUP_DELAY_MS);

  setupDependencyChecker(STARTUP_DEPENDENCY_CHECK_DELAY_MS);

  // The extension updater follows each BAAM-listed extension's registry row, read from the same
  // document and last-good cache `registry:fetch` serves (the updater falls back to the bundled
  // snapshot). Registered here rather than passed to the schedule call so the menu's own
  // `runExtensionUpdateCheck()` reads the same catalog.
  setExtensionUpdateRegistry((signal) =>
    fetchRegistryWithLastGood({
      url: REGISTRY_URL,
      cachePath: registryCachePath(),
      onWriteError: (err) => log.warn('Could not write the last-good registry cache:', err),
      signal,
    })
  );
  scheduleExtensionUpdateCheck(STARTUP_EXTENSION_CHECK_DELAY_MS);

  // Setup macOS dock menu
  if (process.platform === 'darwin') {
    const dockMenu = Menu.buildFromTemplate([
      {
        label: 'New Window',
        click: () => {
          createNewWindow(app);
        },
      },
    ]);
    app.dock?.setMenu(dockMenu);
  }

  buildApplicationMenu();

  app.on('activate', () => {
    // The Dock icon with no chat window open opens one, even while a hidden dictation window
    // (the capture window, a review card, the indicator) is still alive.
    if (menuBarWindows(BrowserWindow.getAllWindows(), isChatWindow).length === 0) {
      createNewWindow(app);
    }
  });

  ipcMain.on(
    'create-chat-window',
    async (event, query, dir, version, resumeSessionId, viewType, workflowId) => {
      if (!dir?.trim()) {
        const recentDirs = loadRecentDirs();
        dir = recentDirs.length > 0 ? recentDirs[0] : undefined;
      }

      // Offset the new window from the one that triggered it (e.g. the Branch
      // button) so it's clearly a distinct second window, then bring it to the
      // front. The originating window stays exactly where it is.
      //
      // ⚠ **Anchor on the SENDER, not on whatever happens to be focused**
      // (#78). The handler discarded its `event` and asked
      // `BrowserWindow.getFocusedWindow()`, which is a different question: with
      // several windows open, an agent-driven `placement: "window"` arrives
      // without the user having clicked anything, so the focused window is
      // whichever one they last touched rather than the one that asked. The new
      // window then appeared offset from a stranger. `event.sender` names the
      // renderer that actually sent this, which is the only honest anchor.
      // `event?.sender`, because a caller that reaches this listener without an
      // Electron IPC event is not hypothetical: the File menu did exactly that
      // and took Cmd+N down with it. The sender is still the only honest
      // anchor when there IS one (#78); this just makes its absence fall
      // through to the next candidate instead of throwing.
      const anchor =
        (event?.sender ? BrowserWindow.fromWebContents(event.sender) : null) ??
        BrowserWindow.getFocusedWindow() ??
        BrowserWindow.getAllWindows()[0];
      const win = await createChat(
        app,
        query,
        dir,
        version,
        resumeSessionId,
        viewType,
        undefined,
        undefined,
        workflowId
      );
      if (win) {
        if (anchor && anchor !== win && !anchor.isDestroyed()) {
          const b = anchor.getBounds();
          win.setBounds({ x: b.x + 40, y: b.y + 40, width: b.width, height: b.height });
        }
        win.show();
        win.focus();
        win.moveTop();
      }
    }
  );

  ipcMain.on(
    'create-diverged-chat-window',
    async (event, dir, resumeSessionId, resumeSessionTitle) => {
      if (!resumeSessionId) {
        log.error('[Main] create-diverged-chat-window missing session id');
        return;
      }
      if (!dir?.trim()) {
        const recentDirs = loadRecentDirs();
        dir = recentDirs.length > 0 ? recentDirs[0] : undefined;
      }
      const senderWindow = BrowserWindow.fromWebContents(event.sender);
      await openDivergedChatWindow(resumeSessionId, dir, senderWindow, resumeSessionTitle);
    }
  );

  // ── Tab tear-off and merge ────────────────────────────────────────────────
  // Four channels in, two out. See the block above `createLauncher` for the
  // registry and the ownership rules; these are only the doors.

  ipcMain.on('tab-drag:register-bands', (event, bands) => {
    const win = BrowserWindow.fromWebContents(event.sender);
    // ONLY CHAT WINDOWS REGISTER. A launcher, artifact or app window has no tab
    // strip and must never become a merge target — `windowMap` is exactly the
    // set `createChat` builds, so membership is the test. (The converse is a
    // known limitation stated in D3: one of OUR non-chat windows sitting above a
    // chat window's strip cannot occlude it, because it is not here to be seen.)
    if (!win || win.isDestroyed() || !windowMap.has(win.id)) return;
    stripBandRegistry.register(win.id, {
      contentBounds: win.getContentBounds(),
      bands: sanitizeStripBands(bands),
    });
  });

  // EVERY IPC PAYLOAD BELOW IS TYPED `unknown` ON PURPOSE. `ipcMain`'s own
  // signature says `any`, and that is exactly how a `{screenX, screenY}` wire
  // point was handed to a function expecting `{x, y}` with `tsc` staying clean
  // and every drop silently resolving to `detach`. `unknown` makes the
  // converters in `windowDrag.ts` the only way in.
  ipcMain.on('tab-drag:move', (event, point: unknown) => {
    const source = BrowserWindow.fromWebContents(event.sender);
    if (!source || source.isDestroyed()) return;
    const rawPoint = screenPointFromWire(point);
    if (!rawPoint) return;
    // The only message that says who is holding the pointer, so it is the only
    // place the broker can learn the drag SOURCE — which is what lets a source
    // that dies mid-drag take its caret with it (D4).
    tabDragBroker.noteDragSource(source.id);
    refreshRegisteredContentBounds();
    const phase = resolveDropTargetForRawPoint(
      rawPoint,
      tabDragGeometry(),
      stripBandRegistry,
      source.id
    );
    if (phase.kind === 'merge') {
      tabDragBroker.showPreview(phase.targetWindowId, screenPointToWire(rawPoint));
    } else {
      tabDragBroker.clearPreview();
    }

    // ── The ghost that leaves the window (issue #75) ───────────────────────
    // NORMALISED AGAIN RATHER THAN THREADED THROUGH THE HIT TEST. `resolveDrop-
    // TargetForRawPoint` does its own `normalizeToDip` internally, and unpicking
    // it to share one conversion would restructure the proven path for a pure
    // function that is the identity on macOS and one native call elsewhere. What
    // must NOT happen is positioning a window from `rawPoint`: `BrowserWindow`
    // bounds are DIP and raw screen coordinates are not under Windows
    // per-monitor DPI (windowDrag.ts D4).
    //
    // `detach` only. A `merge` already has a caret in the target window saying
    // where the tab will land, and a ghost flying over it would be a second,
    // competing answer to the same question; `local` is the in-window drag,
    // which the DOM ghost owns.
    if (phase.kind === 'detach') {
      dragGhostWindows.follow(source.id, normalizeToDip(rawPoint, tabDragGeometry()));
    } else {
      dragGhostWindows.release(`phase ${phase.kind}`);
    }
  });

  ipcMain.on('tab-drag:end', () => {
    tabDragBroker.endDrag();
    // Also the message the source sends when the cursor comes BACK INSIDE
    // (`ChatGroupsShell` reports a `local` phase through this same door), so
    // this is the ordinary "the ghost is no longer wanted" path, not only the
    // teardown one.
    dragGhostWindows.release('drag ended');
  });

  // ATTRIBUTED TO THE SENDER. `tabDragAckMerge` is on every renderer's preload,
  // so a bare request id from anyone would do: the broker believes an ack only
  // from the webContents the request was actually sent to.
  ipcMain.on('tab-drag:merge-ack', (event, requestId: unknown, inserted: unknown) => {
    if (typeof requestId !== 'number') return;
    const accepted = tabDragBroker.ackMerge(requestId, !!inserted, event.sender.id);
    if (!accepted) {
      log.warn(
        `[tab-drag] ignored merge ack ${requestId} from webContents ${event.sender.id}` +
          ' (unknown, already settled, or not the window it was sent to)'
      );
    }
  });

  ipcMain.handle('tab-drag:commit', async (event, request: unknown) => {
    // FIRST STATEMENT, ahead of every early return and of the merge round trip:
    // the button is up, so the ghost has nothing left to represent whatever this
    // handler decides. Waiting for the outcome would leave it hanging over the
    // desktop for the whole 2s ack window of a merge that may yet be refused,
    // and returning early would leave it there for good.
    dragGhostWindows.release('drag committed');

    const source = BrowserWindow.fromWebContents(event.sender);
    // Every early return is `noop`, which means "keep the tab". There is no
    // failure here that should cost the user a chat.
    if (!source || source.isDestroyed()) return { outcome: 'noop' };
    const req = (request ?? {}) as TabDragCommitRequestWire;
    const rawPoint = screenPointFromWire(req.point);
    if (!rawPoint) return { outcome: 'noop' };
    const wirePoint = screenPointToWire(rawPoint);

    // The caret goes the moment the button is released, whatever happens next.
    tabDragBroker.endDrag();
    refreshRegisteredContentBounds();
    const phase = resolveDropTargetForRawPoint(
      rawPoint,
      tabDragGeometry(),
      stripBandRegistry,
      source.id
    );
    if (phase.kind === 'local') return { outcome: 'noop' };

    if (phase.kind === 'merge') {
      const inserted = await tabDragBroker.requestMerge(phase.targetWindowId, req.tab, wirePoint);
      if (!inserted) return { outcome: 'noop' };
      // NOW it may be raised — the gesture is over, so there is no capture left
      // to steal (D3's "not raised, not focused" applies only during preview).
      // Re-read the window: the ack round trip is the one place in this handler
      // where the target can have gone away since it was resolved.
      const target = windowMap.get(phase.targetWindowId);
      if (target && !target.isDestroyed()) {
        target.show();
        target.focus();
        target.moveTop();
      }
      return { outcome: 'merge' };
    }

    // Which releases may NOT become a new window — D5's lone tab, and a tab
    // with no session behind it. The rule itself lives in `windowDrag.ts` with
    // the reasoning and the tests; both answers are `noop`, which the renderer
    // already reads as "keep the tab". Neither applies to the merge branch
    // above: moving either tab INTO another window is exactly the gesture.
    const refusal = detachRefusal(req);
    if (refusal) {
      log.info(`[tab-drag] tear-off refused (${refusal}); the tab stays where it is`);
      return { outcome: 'noop' };
    }

    const bounds = tornOffWindowBoundsForRawPoint(
      rawPoint,
      grabOffsetFromWire(req.grabOffset),
      source.getBounds(),
      tabDragGeometry()
    );
    // Seeded through the proven path — the same one Diverge and "Open in new
    // window" already use daily. `show: false` then show/focus/moveTop mirrors
    // openDivergedChatWindow so the window does not flash at its default
    // position before moving to the drop point.
    const win = await createChat(
      app,
      undefined,
      req.tab?.cwd,
      undefined,
      req.tab?.sessionId,
      'pair',
      undefined,
      undefined,
      req.tab?.workflowId,
      undefined,
      {
        initialBounds: bounds,
        show: false,
        manageWindowState: false,
        ...(req.tab?.title ? { resumeSessionTitle: req.tab.title } : {}),
      }
    );
    if (!win) return { outcome: 'noop' };
    win.show();
    win.focus();
    win.moveTop();
    return { outcome: 'detach' };
  });

  // THE ONE OWNER OF `close-window`, and it closes the SENDER — never
  // `getFocusedWindow()`. The two are the same window almost always, which is
  // why a second handler in utils/workflowHash.ts that closed the focused
  // window sat here undetected: the only caller where they DIFFER is the tab
  // merge above, which focuses the target immediately before the source asks
  // to close itself. Both handlers ran, each closed a different window, and a
  // merge drop took down the target as well as the source — down to zero
  // windows when those were the last two.
  ipcMain.on('close-window', (event) => {
    const window = BrowserWindow.fromWebContents(event.sender);
    if (window && !window.isDestroyed()) {
      window.close();
    }
  });

  // `ipcMain.on` is ADDITIVE: a second module registering this channel does not
  // replace this handler, it runs alongside it, and nothing anywhere reports
  // that. Assert single ownership at startup so the next duplicate is loud on
  // the first launch instead of surfacing years later as windows vanishing.
  // Window-lifecycle channels are the ones where a second opinion is
  // destructive, so they are the ones guarded.
  for (const soleOwnerChannel of ['close-window'] as const) {
    const owners = ipcMain.listenerCount(soleOwnerChannel);
    if (owners !== 1) {
      log.error(
        `[ipc] '${soleOwnerChannel}' has ${owners} listeners, expected exactly 1. ` +
          'A duplicate handler will act on a window this one did not mean. ' +
          'See utils/workflowHash.ts for the original offender.'
      );
    }
  }

  ipcMain.on('notify', (event, data) => {
    try {
      // Validate notification data
      if (!data || typeof data !== 'object') {
        console.error('Invalid notification data');
        return;
      }

      // Validate title and body
      if (typeof data.title !== 'string' || typeof data.body !== 'string') {
        console.error('Invalid notification title or body');
        return;
      }

      // Limit the length of title and body
      const MAX_LENGTH = 1000;
      if (data.title.length > MAX_LENGTH || data.body.length > MAX_LENGTH) {
        console.error('Notification title or body too long');
        return;
      }

      // Remove any HTML tags for security
      const sanitizeText = (text: string) => text.replace(/<[^>]*>/g, '');

      console.log('NOTIFY', data);
      const notification = new Notification({
        title: sanitizeText(data.title),
        body: sanitizeText(data.body),
      });

      // Add click handler to focus the window
      notification.on('click', () => {
        const window = BrowserWindow.fromWebContents(event.sender);
        if (window) {
          if (window.isMinimized()) {
            window.restore();
          }
          window.show();
          window.focus();
        }
      });

      notification.show();
    } catch (error) {
      console.error('Error showing notification:', error);
    }
  });

  ipcMain.on('logInfo', (_event, info) => {
    try {
      // Validate log info
      if (info === undefined || info === null) {
        console.error('Invalid log info: undefined or null');
        return;
      }

      // Convert to string if not already
      const logMessage = String(info);

      // Limit log message length
      const MAX_LENGTH = 10000; // 10KB limit
      if (logMessage.length > MAX_LENGTH) {
        console.error('Log message too long');
        return;
      }

      // Log the sanitized message
      log.info('from renderer:', logMessage);
    } catch (error) {
      console.error('Error logging info:', error);
    }
  });

  ipcMain.on('broadcast-theme-change', (event, themeData) => {
    const senderWindow = BrowserWindow.fromWebContents(event.sender);
    const allWindows = BrowserWindow.getAllWindows();

    allWindows.forEach((window) => {
      if (window.id !== senderWindow?.id) {
        window.webContents.send('theme-changed', themeData);
      }
    });
  });

  // Older bridges only report a mode. Keep the saved family and the same main-frame
  // restriction as theme:appearance so a transparent launcher stays transparent.
  ipcMain.on('set-window-canvas', (event, mode: unknown) => {
    if (!isDictationSender(event) || !isWindowCanvasMode(mode)) return;
    const settings = loadSettings();
    const { family } = resolveAppearance(null, settings, nativeTheme.shouldUseDarkColors);
    BrowserWindow.fromWebContents(event.sender)?.setBackgroundColor(windowCanvas({ family, mode }));
    if (settings.windowCanvasMode !== mode) {
      settings.windowCanvasMode = mode;
      saveSettings(settings);
    }
  });

  ipcMain.on('reload-app', (event) => {
    // Get the window that sent the event
    const window = BrowserWindow.fromWebContents(event.sender);
    if (window) {
      window.reload();
    }
  });

  // Handle metadata fetching from main process
  ipcMain.handle('fetch-metadata', async (_event, url) => {
    try {
      // Each hop is validated: a public URL that 302s to 127.0.0.1 or
      // 169.254.169.254 would otherwise turn this handler into an SSRF proxy.
      let target = await assertPublicHttpUrl(url);
      let response: Response | undefined;
      for (let hop = 0; hop < 5; hop++) {
        response = await fetch(target.href, {
          redirect: 'manual',
          headers: {
            'User-Agent': 'Mozilla/5.0 (compatible; Biorouter/1.0)',
          },
        });
        const location = response.headers.get('location');
        if (response.status >= 300 && response.status < 400 && location) {
          target = await assertPublicHttpUrl(new URL(location, target).href);
          continue;
        }
        break;
      }
      if (!response) throw new Error('Too many redirects');

      if (!response.ok) {
        throw new Error(`HTTP error! status: ${response.status}`);
      }

      // Set a reasonable size limit (e.g., 10MB)
      const MAX_SIZE = 10 * 1024 * 1024; // 10MB
      const contentLength = parseInt(response.headers.get('content-length') || '0');
      if (contentLength > MAX_SIZE) {
        throw new Error('Response too large');
      }

      const text = await response.text();
      if (text.length > MAX_SIZE) {
        throw new Error('Response too large');
      }

      return text;
    } catch (error) {
      console.error('Error fetching metadata:', error);
      throw error;
    }
  });

  ipcMain.on('open-in-chrome', async (event, url) => {
    try {
      // Despite the legacy channel name, use Electron's non-shell URL opener.
      // Passing a renderer URL through cmd.exe made &, | and ^ executable.
      const window = BrowserWindow.fromWebContents(event.sender);
      if (window) await openExternalBrowserNavigation(window, url);
    } catch (error) {
      console.error('Error opening URL in browser:', error);
    }
  });

  // Handle app restart
  ipcMain.on('restart-app', () => {
    app.relaunch();
    app.exit(0);
  });

  // R-1: where the app stands with the shared daemon, and the sidebar's Try Again. A reconnect
  // reads the saved user-action key in this process; the renderer never sees or sends one.
  ipcMain.handle('daemon-connection:get', () => daemonReattach.state());
  ipcMain.handle('daemon-connection:reconnect', () => daemonReattach.reconnect());

  // M2: Crew's attention signals outside Crew. Each window reports its unread count and the
  // dock shows the largest; a window asks for a notification, shown at most once per channel a
  // minute across every window, and never while another window of the app is in front.
  ipcMain.on('crew-attention:badge', (event, count: unknown) => {
    const window = BrowserWindow.fromWebContents(event.sender);
    if (!window) return;
    applyCrewAttentionBadge(crewAttentionBadges.set(window.id, count));
  });
  ipcMain.on('crew-attention:notify', (event, raw: unknown) => {
    const request = parseAttentionRequest(raw);
    const sender = BrowserWindow.fromWebContents(event.sender);
    if (!request || !sender || sender.isDestroyed()) return;
    const focused = BrowserWindow.getFocusedWindow();
    if (!attentionNotificationAllowed(sender.id, focused?.id ?? null)) return;
    if (!crewAttentionThrottle.allow(request.key, Date.now())) return;
    if (!Notification.isSupported()) return;
    const notification = new Notification({ title: request.title, body: request.body });
    notification.on('click', () => {
      if (sender.isDestroyed()) return;
      if (sender.isMinimized()) sender.restore();
      sender.show();
      sender.focus();
      sender.webContents.send('crew-attention:open', {
        connectionId: request.connectionId,
        channelId: request.channelId,
      });
    });
    notification.show();
  });

  // Biorouter's version for Settings > App > Version, never Electron's.
  registerAppVersionIpc(ipcMain, app);

  ipcMain.handle('open-directory-in-explorer', async (event, dirPath: string) => {
    try {
      if (typeof dirPath !== 'string' || dirPath.trim() === '') return false;
      const expanded = path.resolve(expandBiorouterPath(dirPath));

      // The same containment `read-artifact-file` takes, and for the same
      // reason. Without it this handler was strictly MORE permissive than the
      // preview reader beside it: the panel refused to *show* a file it would
      // happily hand to the OS — same panel, same file, two answers. The path
      // is named by the agent, so it is not trusted input.
      if (
        !(await isPanelReadable(
          event,
          expanded,
          isAllowedFilePath(expanded, workingDirForSender(event))
        ))
      ) {
        console.error(
          `open-directory-in-explorer blocked: '${expanded}' is outside allowed directories`
        );
        return false;
      }

      // A plain directory opens a file manager and that is the end of it. Any
      // other target is handed to whatever the OS has registered for it, and
      // that is a different act: a generated `.html` opens in the default
      // browser as `file://` with no CSP and no sandbox, and a `.command`,
      // `.exe`, `.desktop` or `.app` bundle is *executed*. Those get the same
      // treatment `open-external` gives a URL — a native dialog naming the
      // target, defaulting to Cancel — because containment alone does not
      // distinguish "show me this folder" from "run this".
      //
      // The extension test is what keeps macOS package bundles out of the
      // no-dialog path: `/Applications/Anything.app` is a directory.
      if (!(await isPlainDirectory(expanded))) {
        const confirmed = await confirmSystemHandlerOpen(event, expanded);
        if (!confirmed) return false;
      }

      const err = await shell.openPath(expanded);
      // shell.openPath returns an empty string on success, error message on failure
      if (err) console.error('Error opening directory in explorer:', err);
      return !err;
    } catch (error) {
      console.error('Error opening directory in explorer:', error);
      return false;
    }
  });

  type OpenArtifactPayload = {
    html: string;
    title?: string;
    width?: number;
    height?: number;
    theme?: 'light' | 'dark';
  };

  const normalizeArtifactPayload = (payload: unknown): OpenArtifactPayload | null => {
    if (!payload || typeof payload !== 'object') return null;
    const value = payload as Record<string, unknown>;
    if (
      typeof value.html !== 'string' ||
      Buffer.byteLength(value.html, 'utf8') > 16 * 1024 * 1024
    ) {
      return null;
    }
    const title = typeof value.title === 'string' ? sanitizeUntrustedLabel(value.title) : undefined;
    const finiteDimension = (dimension: unknown) =>
      typeof dimension === 'number' && Number.isFinite(dimension) ? dimension : undefined;
    return {
      html: value.html,
      title,
      width: finiteDimension(value.width),
      height: finiteDimension(value.height),
      theme: value.theme === 'dark' ? 'dark' : value.theme === 'light' ? 'light' : undefined,
    };
  };

  ipcMain.handle('prepare-artifact-html', async (_event, payload: unknown) => {
    const normalized = normalizeArtifactPayload(payload);
    if (!normalized) throw new Error('Invalid or oversized artifact preview');
    return { html: await prepareArtifactHtml(normalized.html) };
  });

  let artifactTempDirectoryPromise: Promise<string> | null = null;
  const artifactTempDirectory = (): Promise<string> => {
    artifactTempDirectoryPromise ??= fs
      .mkdtemp(path.join(os.tmpdir(), 'biorouter-artifacts-'))
      .then(async (directory) => {
        await fs.chmod(directory, 0o700);
        app.once('before-quit', () => {
          void fs.rm(directory, { recursive: true, force: true });
        });
        return directory;
      });
    return artifactTempDirectoryPromise;
  };

  const writeArtifactTempFile = async (html: string): Promise<string> => {
    const artifactDir = await artifactTempDirectory();
    const artifactFile = path.join(artifactDir, `artifact-${crypto.randomUUID()}.html`);
    await fs.writeFile(artifactFile, html, { encoding: 'utf-8', mode: 0o600, flag: 'wx' });
    return artifactFile;
  };

  const openArtifactInBrowser = async (payload: OpenArtifactPayload) => {
    try {
      const html = wrapArtifactForBrowser(
        injectArtifactHostTheme(
          await prepareArtifactHtml(payload.html),
          payload.theme === 'dark' ? 'dark' : 'light'
        )
      );
      const artifactFile = await writeArtifactTempFile(html);
      await shell.openExternal(pathToFileURL(artifactFile).href);
      return { ok: true };
    } catch (error) {
      console.error('Error opening artifact in browser:', error);
      return { ok: false };
    }
  };

  ipcMain.handle('open-artifact-in-browser', (_event, payload: unknown) => {
    const normalized = normalizeArtifactPayload(payload);
    return normalized ? openArtifactInBrowser(normalized) : { ok: false };
  });
}

app.whenReady().then(async () => {
  try {
    if (process.platform === 'darwin') {
      const dockIconPath = resolveImagePath('icon.png');
      if (dockIconPath) app.dock?.setIcon(dockIconPath);
    }
    await appMain();
  } catch (error) {
    // Logs synchronously before any dialog. On Linux the dialog is the Promise
    // one, so SIGTERM still ends the process while it is open; macOS keeps the
    // synchronous box (see utils/fatalStartupError.ts for both reasons).
    await reportFatalStartupError(error, {
      platform: process.platform,
      logStartupFailure,
      showErrorBox: (title, content) => dialog.showErrorBox(title, content),
      showMessageBox: (options) => dialog.showMessageBox(options),
      quit: () => app.quit(),
      isQuitting: () => appWillQuit,
    });
  }
});

async function getAllowList(): Promise<string[]> {
  if (!process.env.BIOROUTER_ALLOWLIST) {
    return [];
  }

  const response = await fetch(process.env.BIOROUTER_ALLOWLIST);

  if (!response.ok) {
    throw new Error(
      `Failed to fetch allowed extensions: ${response.status} ${response.statusText}`
    );
  }

  // Parse the YAML content
  const yamlContent = await response.text();
  const parsedYaml = yaml.parse(yamlContent);

  // Extract the commands from the extensions array
  if (parsedYaml && parsedYaml.extensions && Array.isArray(parsedYaml.extensions)) {
    const commands = parsedYaml.extensions.map(
      (ext: { id: string; command: string }) => ext.command
    );
    console.log(`Fetched ${commands.length} allowed extension commands`);
    return commands;
  } else {
    console.error('Invalid YAML structure:', parsedYaml);
    return [];
  }
}

let waitingForDictationQuit = false;
app.on('before-quit', (event) => {
  if (waitingForDictationQuit) {
    event.preventDefault();
    return;
  }
  const restoration = textInsertService?.stop();
  if (!restoration) return;
  event.preventDefault();
  waitingForDictationQuit = true;
  void restoration.then((restored) => {
    if (!restored) notifyAnywhere('Biorouter could not confirm that the clipboard was restored.');
    waitingForDictationQuit = false;
    app.quit();
  });
});

app.on('will-quit', async () => {
  if (historyChangedTimer) clearTimeout(historyChangedTimer);
  fnKeyService?.dispose();
  textInsertService?.stop();
  dictationIndicator?.dispose();
  clearLastDictation();
  clearAnywhereReview();
  stopAnywherePowerBlocker();
  if (anywhereShortcut) globalShortcut.unregister(anywhereShortcut);
  for (const [windowId, blockerId] of windowPowerSaveBlockers.entries()) {
    try {
      powerSaveBlocker.stop(blockerId);
      console.log(
        `[Main] Stopped power save blocker ${blockerId} for window ${windowId} during app quit`
      );
    } catch (error) {
      console.error(
        `[Main] Failed to stop power save blocker ${blockerId} for window ${windowId}:`,
        error
      );
    }
  }
  windowPowerSaveBlockers.clear();

  if (app.isReady()) globalShortcut.unregisterAll();

  try {
    await fs.access(biorouterTempDir); // Check if directory exists to avoid error on fs.rm if it doesn't

    // First, check for any symlinks in the directory and refuse to delete them
    let hasSymlinks = false;
    try {
      const files = await fs.readdir(biorouterTempDir);
      for (const file of files) {
        const filePath = path.join(biorouterTempDir, file);
        const stats = await fs.lstat(filePath);
        if (stats.isSymbolicLink()) {
          console.warn(`[Main] Found symlink in temp directory: ${filePath}. Skipping deletion.`);
          hasSymlinks = true;
          // Delete the individual file but leave the symlink
          continue;
        }

        // Delete regular files individually
        if (stats.isFile()) {
          await fs.unlink(filePath);
        }
      }

      // If no symlinks were found, it's safe to remove the directory
      if (!hasSymlinks) {
        await fs.rm(biorouterTempDir, { recursive: true, force: true });
        console.log('[Main] Pasted images temp directory cleaned up successfully.');
      } else {
        console.log(
          '[Main] Cleaned up files in temp directory but left directory intact due to symlinks.'
        );
      }
    } catch (err) {
      console.error('[Main] Error while cleaning up temp directory contents:', err);
    }
  } catch (error) {
    if (error && typeof error === 'object' && 'code' in error && error.code === 'ENOENT') {
      console.log('[Main] Temp directory did not exist during "will-quit", no cleanup needed.');
    } else {
      console.error(
        '[Main] Failed to clean up pasted images temp directory during "will-quit":',
        error
      );
    }
  }
});

app.on('window-all-closed', () => {
  // Only quit if we're not on macOS or don't have a tray icon
  if (process.platform !== 'darwin' || !tray) {
    app.quit();
  }
});
