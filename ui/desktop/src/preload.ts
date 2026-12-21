import Electron, { contextBridge, ipcRenderer, webUtils } from 'electron';
import { Workflow } from './workflow';
import { createCrewShareDroppedFile } from './utils/crewSharePathBridge';
import type { AppExportRequest, AppExportResult } from './utils/appExportRequest';
import type { FnKeySettings, FnKeyView } from './utils/dictationFnKey';
import type { FnIntent } from './utils/fnGesture';
import type { DictationActivityReport } from './utils/dictationIndicator';
import {
  DICTIONARY_ADD_TERM_CHANNEL,
  DICTIONARY_OFFERED_CHANNEL,
  readDictionaryAddTermPayload,
  type DictionaryAddTermPayload,
} from './components/dictionary/contextMenu';
// The browser's types live in `browser/types.ts`, a types-only module, so preload can share
// them without pulling in any main-process code (the import is erased at build time).
import type {
  ChromeImportProfile,
  ChromeImportRequest,
  ChromeImportResult,
  ChromeImportSites,
  ChromeImportStatus,
  EmbeddedBrowserBookmark,
  EmbeddedBrowserOpened,
  EmbeddedBrowserShortcut,
  EmbeddedBrowserState,
  EmbeddedBrowserSuggestion,
} from './browser/types';
import type { SearchEngine } from './browser/addressBar';
import type { CommandId } from './shortcuts/registry';
import { REMOTE_IMAGE_CHANNEL, type RemoteImageResult } from './utils/remoteImage';
import type {
  BrowserAgentActivity,
  BrowserAgentRequest,
  BrowserAgentResult,
  BrowserAgentShowTab,
} from './browser/agent/types';

// One-time warning for callers still using the legacy `off()` API. Each
// channel only warns once to avoid log spam under React StrictMode.
const offDeprecationWarned = new Set<string>();
function warnOffDeprecated(channel: string): void {
  if (offDeprecationWarned.has(channel)) return;
  offDeprecationWarned.add(channel);
  console.warn(
    `[preload] window.electron.off('${channel}', ...) is a no-op. ` +
      'Use the disposer returned by on(): `const dispose = electron.on(...); return dispose;`.'
  );
}

interface NotificationData {
  title: string;
  body: string;
}

interface MessageBoxOptions {
  type?: 'none' | 'info' | 'error' | 'question' | 'warning';
  buttons?: string[];
  defaultId?: number;
  title?: string;
  message: string;
  detail?: string;
}

interface MessageBoxResponse {
  response: number;
  checkboxChecked?: boolean;
}

interface SaveDialogOptions {
  title?: string;
  defaultPath?: string;
  buttonLabel?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
  message?: string;
  nameFieldLabel?: string;
  showsTagField?: boolean;
}

interface SaveDialogResponse {
  canceled: boolean;
  filePath?: string;
}

interface SaveDiagnosticsResponse extends SaveDialogResponse {
  error?: string;
}

interface FileResponse {
  file: string;
  filePath: string;
  error: string | null;
  found: boolean;
}

interface SaveDataUrlResponse {
  id: string;
  filePath?: string;
  error?: string;
}

type ArtifactFileEntry = {
  name: string;
  path: string;
  relativePath: string;
  parentPath: string;
  isDirectory: boolean;
  size?: number;
};

type ArtifactDocumentFormat = 'pdf' | 'docx' | 'xlsx' | 'pptx';

type ArtifactGitStatus = 'untracked' | 'modified' | 'staged' | 'committed' | 'pushed';

type ArtifactGitEntry = {
  name: string;
  path: string;
  relativePath: string;
  parentPath: string;
  isDirectory: boolean;
  status: ArtifactGitStatus;
};

type ArtifactFilePreview =
  | {
      kind: 'text' | 'html';
      title: string;
      path: string;
      mimeType: string;
      text: string;
      size: number;
      revision?: string;
      found: true;
    }
  | {
      kind: 'image';
      title: string;
      path: string;
      mimeType: string;
      dataUrl?: string;
      bytes?: ArrayBuffer;
      size: number;
      revision?: string;
      found: true;
    }
  | {
      kind: 'document';
      format: ArtifactDocumentFormat;
      title: string;
      path: string;
      mimeType: string;
      data: ArrayBuffer;
      size: number;
      revision?: string;
      extractedText?: string;
      textTruncated?: boolean;
      found: true;
    }
  | {
      kind: 'directory';
      title: string;
      path: string;
      entries: ArtifactFileEntry[];
      found: true;
    }
  | {
      kind: 'gitDirectory';
      title: string;
      path: string;
      branch: string;
      entries: ArtifactGitEntry[];
      found: true;
    }
  | {
      kind: 'binary';
      title: string;
      path: string;
      mimeType: string;
      size: number;
      found: true;
    }
  | {
      kind: 'error';
      title: string;
      path: string;
      /** Friendly, human-readable message — never the raw Node errno string. */
      error: string;
      /**
       * Errno-style code ('ENOENT', 'EACCES', …) when one was recognised.
       * Mirrors `ArtifactFilePreview` in components/artifacts/artifactTypes.ts
       * — keep the two unions in lockstep so the renderer needs no casts.
       */
      code?: string;
      found: false;
    };

/**
 * One row of a folder the side panel lists (`panelFiles.list`): one level, no dot files, no
 * links, folders first. `status` comes from the folder's Git repository, when it is in one.
 */
export type FolderEntry = {
  name: string;
  path: string;
  isDirectory: boolean;
  size?: number;
  modifiedAt?: number;
  status?: ArtifactGitStatus;
};

/** What `panelFiles.list` answers. Refused and missing read the same: `{ found: false }`. */
export type PanelFolderListing =
  | { found: true; path: string; entries: FolderEntry[]; truncated: boolean; branch?: string }
  | { found: false };

/** A path the side panel watches for changes on disk (context.md 5). */
export type PanelWatchRequest = { path: string; kind: 'file' | 'folder' };

/**
 * Files for the side panel (panel.md 20, context.md 5 to 7). Absent in `biorouter serve`, which
 * has no main process. Every call is answered only to the window's own page.
 */
export type PanelFilesApi = {
  list: (path: string) => Promise<PanelFolderListing>;
  /** The native dialog; main grants the choice to this window, across a reload of its page. */
  choose: (kind: 'file' | 'folder', near?: string) => Promise<string | null>;
  /** A file or folder the person dropped. The path is read from the `File` here, never taken as text. */
  grantDropped: (file: File) => Promise<string | null>;
  /** `~`, relative to `base`, `file://`; says nothing about whether the path exists. */
  resolve: (typed: string, base: string | null) => Promise<string>;
  /** Replaces this window's whole set. A path main refuses is left out in silence. */
  watch: (paths: PanelWatchRequest[]) => Promise<void>;
  /** The watched paths that changed or went away; coalesced, at most every 250 ms. */
  onChanged: (listener: (paths: string[]) => void) => () => void;
  /** Through the same confirmation as opening a folder in the file manager. */
  openInDefaultApp: (path: string) => Promise<void>;
};

/** A picture of a page for the panel to draw while something covers it (panel.md 13.5). Never a file. */
export type EmbeddedBrowserStill = {
  dataUrl: string;
  width: number;
  height: number;
  url: string;
  title: string;
  sourceRevision: string;
};

/** Whose page it is: the chat, the panel tab whose current place it is, and its hidden mark. */
export type EmbeddedBrowserBinding = {
  sessionId: string | null;
  tab: string | null;
  hidden: boolean;
  openedBy: 'person' | 'agent';
};

/** **Ask about it** on a page's own menu (context.md 8): it fills the composer and never sends. */
export type PageAsk = { viewId: string; title: string; url: string } & (
  | { kind: 'text'; text: string }
  | { kind: 'image'; path: string; width: number; height: number }
);

/** One page of a chat's panel as the agent's side sees it (context.md 4.1). */
export type PanelPageFacts = {
  tab: string;
  viewId: string;
  title: string;
  /**
   * `null` for a Biorouter application (its address is never shown), a local page, and a hidden
   * or ended one; only the host for a page closed to this model.
   */
  url: string | null;
  appId?: string;
  closed?: 'ask' | 'declined' | 'local';
  /** The person hid it from the agent: nothing else of it is given. */
  hidden?: true;
  /** Not loaded (dropped, or not shown since a reload): it answers nothing. */
  ended?: true;
};

export type PanelPageAnswer =
  | {
      ok: true;
      title: string;
      url: string | null;
      sourceRevision: string;
      text?: string;
      totalChars?: number;
      path?: string;
    }
  | {
      ok: false;
      why: 'hidden' | 'ask' | 'declined' | 'local' | 'gone' | 'loading' | 'no_capture';
    };

/** The document a figure, report, sheet or HTML file draws, for the agent's copy (context.md 4.7). */
export type PanelCopyDoc = { revision: string; html: string; width: number; height: number };

/** What the agent may see and do in the panel's pages; used only by panelCommands.ts and browserCommands.ts. */
export type PanelAgentApi = {
  pages: (
    sessionId: string,
    tier: 'private' | 'public',
    provider: string
  ) => Promise<PanelPageFacts[]>;
  page: (p: {
    sessionId: string;
    tier: 'private' | 'public';
    provider: string;
    tab: string;
    what: 'text' | 'capture';
    maxChars?: number;
  }) => Promise<PanelPageAnswer>;
  copy: (p: { sessionId: string; tab: string; doc: PanelCopyDoc | null }) => Promise<boolean>;
  /** A PDF page or an image, written where the daemon reads pictures. */
  savePicture: (p: { sessionId: string; png: Uint8Array }) => Promise<string | null>;
};

/** A rectangle of this window in CSS pixels, as `captureRegion` takes it. */
type WindowRegion = {
  x: number;
  y: number;
  width: number;
  height: number;
  containment?: { x: number; y: number; width: number; height: number };
};

/**
 * One entry of a batched file-existence check.
 *
 * Mirrors `FilePathCheckRequest` in components/artifacts/fileLinkStatus.ts —
 * preload cannot import renderer modules, so the shape is restated here the way
 * `ArtifactFilePreview` above is.
 */
type FilePathCheckRequest = { path: string; workingDir?: string };
/** The whole answer to one such entry. */
type FilePathCheckResult = { exists: boolean; isDirectory: boolean };

type TerminalCreateResult =
  | {
      success: true;
      sessionId: string;
      cwd: string;
      backend: 'pty' | 'process';
    }
  | {
      success: false;
      error: string;
    };

type TerminalActionResult = { success: true } | { success: false; error: string };

type TerminalDataEvent = {
  sessionId: string;
  data: string;
};

type TerminalExitEvent = {
  sessionId: string;
  exitCode: number | null;
  signal: string | null;
  /**
   * A Crew sign-in only: the typed code of the daemon's last error frame, such as
   * `crew_bridge_missing` when the sign-in worked but Crew isn't installed for the account.
   */
  code?: string;
};

const config = JSON.parse(process.argv.find((arg) => arg.startsWith('{')) || '{}');

/** Mirrors `DaemonConnectionState` in `biorouterdSingleton.ts` (the preload imports no main code). */
type DaemonConnectionState = 'attached' | 'lost' | 'reconnecting';

/**
 * The theme a chat window shows, as words (DD-99): the family id and the mode, and whether the
 * mode follows the system. Main checks each word before it keeps one (`utils/themeAppearance.ts`).
 */
type ThemeAppearanceReport = { family: string; mode: 'light' | 'dark'; followsSystem: boolean };

/** The appearance main resolved from the last report, its saved settings and the system. */
type ThemeAppearanceView = { family: string; mode: 'light' | 'dark' };

/**
 * Typing a dictation into the app in front (DD-97, macOS), as main reports it: `supported` on a
 * system where Biorouter can type into another app, `enabled` the person's setting, and `allowed`
 * whether macOS lets Biorouter post the paste (Accessibility).
 */
type DictationInsertView = { supported: boolean; enabled: boolean; allowed: boolean };

/** Mirrors `AttentionNotification` in `components/crew/attention/crewAttention.ts`. */
interface CrewAttentionNotification {
  key: string;
  title: string;
  body: string;
  connectionId: string;
  channelId: string;
}

interface UpdaterEvent {
  event: string;
  data?: unknown;
  /** Assisted GitHub download rather than electron-updater. */
  usingFallback?: boolean;
}

// Define the API types in a single place
type ElectronAPI = {
  copyConversationId?: (id: string) => Promise<void>;
  copySelectedText?: (text: string) => Promise<void>;
  platform: string;
  openCopilotPermissionSettings: (
    permission: 'accessibility' | 'screen_recording'
  ) => Promise<void>;
  reactReady: () => void;
  getConfig: () => Record<string, unknown>;
  hideWindow: () => void;
  directoryChooser: () => Promise<Electron.OpenDialogReturnValue>;
  createChatWindow: (
    query?: string,
    dir?: string,
    version?: string,
    resumeSessionId?: string,
    viewType?: string,
    workflowId?: string
  ) => void;
  createDivergedChatWindow: (
    dir: string | undefined,
    resumeSessionId: string,
    resumeSessionTitle?: string
  ) => void;
  logInfo: (txt: string) => void;
  showNotification: (data: NotificationData) => void;
  showMessageBox: (options: MessageBoxOptions) => Promise<MessageBoxResponse>;
  showSaveDialog: (options: SaveDialogOptions) => Promise<SaveDialogResponse>;
  saveDiagnosticsBundle: (
    sessionId: string,
    archive: ArrayBuffer
  ) => Promise<SaveDiagnosticsResponse>;
  openInChrome: (url: string) => void;
  fetchMetadata: (url: string) => Promise<string>;
  reloadApp: () => void;
  checkForOllama: () => Promise<boolean>;
  selectFileOrDirectory: (defaultPath?: string) => Promise<string | null>;
  getBinaryPath: (binaryName: string) => Promise<string>;
  importSessionFile: () => Promise<string | null>;
  readFile: (directory: string) => Promise<FileResponse>;
  readArtifactFile: (filePath: string) => Promise<ArtifactFilePreview>;
  /**
   * Fetch the one remote image a person clicked in a chat, in the main process,
   * with no cookie, referrer or cache (OP-P0-09, `utils/remoteImageFetch.ts`).
   * Optional because the page `biorouter serve` sends to a browser has no main
   * process: there the click sets the address itself.
   */
  loadRemoteImage?: (url: string) => Promise<RemoteImageResult>;
  /**
   * Does each of these paths exist, and is it a directory? One answer per
   * request, in order.
   *
   * Batched deliberately: a chat message can name thirty paths, and the
   * renderer asks about all of them at once rather than thirty round trips.
   * The reply carries nothing but the two booleans — never file contents, never
   * a directory listing — so it cannot become a second, weaker read channel
   * beside `readArtifactFile`.
   */
  checkFilePaths: (requests: FilePathCheckRequest[]) => Promise<FilePathCheckResult[]>;
  writeFile: (directory: string, content: string) => Promise<boolean>;
  ensureDirectory: (dirPath: string) => Promise<boolean>;
  listFiles: (dirPath: string, extension?: string) => Promise<string[]>;
  listSkillDirs: (dirPath: string) => Promise<string[]>;
  deleteFile: (filePath: string) => Promise<boolean>;
  deleteDirectory: (dirPath: string) => Promise<boolean>;
  getAllowedExtensions: () => Promise<string[]>;
  getPathForFile: (file: File) => string;
  /**
   * The optional change id is a chat's change a window applies (agent-settings S4): main carries
   * out each change once, however many windows ask. Same for the setters below that take one.
   */
  setMenuBarIcon: (show: boolean, changeId?: string) => Promise<boolean>;
  getMenuBarIconState: () => Promise<boolean>;
  setDockIcon: (show: boolean, changeId?: string) => Promise<boolean>;
  getDockIconState: () => Promise<boolean>;
  getSettings: () => Promise<unknown | null>;
  saveSettings: (settings: unknown) => Promise<boolean>;
  getSecretKey: () => Promise<string>;
  /**
   * Issue #56 DR-16: the proof a tier-raising request came from the user.
   * Attached as `X-User-Action` on those requests only — not as a default
   * header, which would make it ambient on every call.
   */
  getUserActionKey: () => Promise<string>;
  getBiorouterdHostPort: () => Promise<string | null>;
  setWakelock: (enable: boolean, changeId?: string) => Promise<boolean>;
  getWakelockState: () => Promise<boolean>;
  setSpellcheck: (enable: boolean, changeId?: string) => Promise<boolean>;
  getSpellcheckState: () => Promise<boolean>;
  openNotificationsSettings: () => Promise<boolean>;
  /**
   * Dictation (DD-65). Optional, so a bridge that predates them, or a test's
   * partial one, reads as "no answer" rather than throwing.
   *
   * - `dictationMicStatus`: the operating system's microphone access for this
   *   app; `unknown` on Linux.
   * - `dictationMicRequest`: on macOS, the system prompt while the status is
   *   `not-determined`; elsewhere `true`.
   * - `dictationOpenMicSettings`: the microphone page of the system settings;
   *   `false` where there is none (Linux).
   * - `setDictationBusy`: this window arms, records or transcribes, so a restart
   *   for an update asks first.
   * - `onDictationLockScreen`: the screen locked; stop and insert.
   * - `dictationShowModelsFolder`: open the speech model folder the daemon reports
   *   (`status.models_dir`) in Finder, Explorer or the file manager, creating it when
   *   missing; `false` when main refused (an external backend, or a string that does
   *   not name the folder main derives for this account, `utils/dictationModelsFolder.ts`).
   */
  dictationMicStatus?: () => Promise<
    'not-determined' | 'granted' | 'denied' | 'restricted' | 'unknown'
  >;
  dictationMicRequest?: () => Promise<boolean>;
  dictationOpenMicSettings?: () => Promise<boolean>;
  dictationShowModelsFolder?: (folder: string) => Promise<boolean>;
  dictationAnywhereSettingsReady?: () => void;
  dictationAnywhereGet?: () => Promise<{
    enabled: boolean;
    shortcut: string | null;
    disclosureShown: boolean;
    tray: boolean;
    gnomeWayland: boolean;
    saveFailed?: boolean;
    captureAllowed: boolean;
    capturePolicyReason: 'MSG-POLICY' | 'MSG-POLICY-CAPTURE';
  }>;
  dictationAnywhereSet?: (
    value: {
      enabled: boolean;
      shortcut: string | null;
      disclosureShown: boolean;
    },
    changeId?: string
  ) => Promise<{
    enabled: boolean;
    shortcut: string | null;
    disclosureShown: boolean;
    tray: boolean;
    gnomeWayland: boolean;
    shortcutTaken: boolean;
    saveFailed?: boolean;
    captureAllowed: boolean;
    capturePolicyReason: 'MSG-POLICY' | 'MSG-POLICY-CAPTURE';
  }>;
  dictationAnywhereStartPreview?: (viewId: string, privateConfirmed: boolean) => Promise<boolean>;
  dictationAnywherePreviewFocused?: (viewId: string) => Promise<boolean>;
  dictationAnywhereCaptureReady?: () => void;
  dictationAnywhereCaptureReply?: (reply: unknown) => void;
  onDictationAnywhereCapture?: (
    callback: (
      command:
        | {
            type: 'start';
            source: 'tray' | 'shortcut' | 'preview';
            privateConfirmed: boolean;
            generation: number;
            pressedAtEpochMs: number;
          }
        | { type: 'stop' | 'cancel' | 'retry' | 'drop' }
    ) => void
  ) => () => void;
  onDictationAnywhereReview?: (
    callback: (review: {
      text?: string;
      message?: string;
      confirmPrivate?: boolean;
      /** **Retry** shows: a failed recording is held for it (`dictationAnywhereReviewRetry`). */
      retry?: boolean;
      expiresAt: number | null;
      revision: number;
    }) => void
  ) => () => void;
  dictationAnywhereReviewCopy?: (revision: number) => Promise<boolean>;
  dictationCopyText?: (text: string) => Promise<boolean>;
  dictationAnywhereReviewGet?: () => Promise<{
    text?: string;
    message: string;
    confirmPrivate: boolean;
    retry?: boolean;
    expiresAt: number | null;
    revision: number;
  } | null>;
  /** The review card's **Retry**: transcribe the held recording again; `false` when none is held. */
  dictationAnywhereReviewRetry?: () => Promise<boolean>;
  dictationAnywherePrivateChoice?: (include: boolean) => Promise<boolean>;
  setDictationBusy?: (busy: boolean) => void;
  onDictationLockScreen?: (callback: () => void) => () => void;
  /**
   * The fn key shortcut (macOS): its setting and the listener's state, written only by main.
   * - `dictationFnOpenSettings`: open Input Monitoring (also asking macOS once, so Biorouter is
   *   listed there) or the Keyboard pane, from a person's click in Settings.
   * - `onDictationFnIntent`: a gesture main routed to this window (`fnGestureClient.ts`).
   * - `dictationIndicator`: this window's dictation activity and level, for the on-screen
   *   indicator (`utils/dictationIndicator.ts`).
   */
  dictationFnGet?: () => Promise<FnKeyView | null>;
  dictationFnSet?: (value: FnKeySettings, changeId?: string) => Promise<FnKeyView | null>;
  dictationFnOpenSettings?: (pane: 'input-monitoring' | 'keyboard') => Promise<boolean>;
  onDictationFnState?: (callback: (view: FnKeyView) => void) => () => void;
  onDictationFnIntent?: (callback: (intent: FnIntent) => void) => () => void;
  /**
   * A one-word notice about the fn key for this window, the focused one (DD-101): `use-alternative`
   * when a bare fn hold was left to another app that also uses fn, so the composer can say once
   * which key dictates in Biorouter. It carries nothing else.
   */
  onDictationFnNotice?: (callback: (notice: 'use-alternative') => void) => () => void;
  dictationIndicator?: (report: DictationActivityReport) => void;
  /**
   * The dictation history, kept current in every window (F18): `dictationTranscribed` tells main
   * this window published a transcript; `onDictationHistoryChanged` hears main say a dictation
   * finished somewhere (any window, another app, the hidden capture page). Neither carries a
   * payload: each History tab reads the listing again itself.
   */
  dictationTranscribed?: () => void;
  onDictationHistoryChanged?: (callback: () => void) => () => void;
  /**
   * Typing a dictation into the app in front (DD-97, macOS), a setting written only by main.
   * - `dictationInsertGet` and `dictationInsertSet`: the setting, with whether this system
   *   supports it and whether macOS allows it; `dictationInsertSet` turns it on or off only.
   * - `dictationInsertOpenSettings`: from a person's click in Settings, ask macOS for
   *   Accessibility and open its pane. It takes nothing, and it is the only way the renderer can
   *   make macOS ask.
   */
  dictationInsertGet?: () => Promise<DictationInsertView>;
  dictationInsertSet?: (enabled: boolean, changeId?: string) => Promise<DictationInsertView>;
  dictationInsertOpenSettings?: () => Promise<void>;
  /**
   * The context menu's **Add to Biorouter dictionary…** (DD-68): the word or
   * selection and where the menu opened, `{text, x, y}`, so the renderer can
   * resolve the pane under that point and open the term dialog prefilled. A
   * payload that is not that shape is dropped here. Answers the disposer.
   */
  onDictionaryAddTerm?: (callback: (payload: DictionaryAddTermPayload) => void) => () => void;
  /**
   * Whether this window's context menu offers **Add to Biorouter dictionary…**:
   * `false` once its dictation status store reads managed `dictionary: false`,
   * as the sidebar hides its row.
   */
  setDictionaryOffered?: (offered: boolean) => void;
  /** Whether a terminal has the keyboard. On Windows and Linux the menu's keys are off while it
   * does. */
  setTerminalFocused?: (focused: boolean) => void;
  /** The keys that work from any app and that the system gave to Biorouter, by command. */
  globalKeys?: () => Promise<Partial<Record<CommandId, string>>>;
  onMouseBackButtonClicked: (callback: () => void) => () => void;
  offMouseBackButtonClicked: (callback: () => void) => void;
  /** Subscribe to a main-process IPC event. Returns a disposer; call it to
   * remove the listener. Do not use `off()` — contextBridge proxies the
   * callback differently on each crossing, so `off(channel, sameCallback)`
   * can't find the registered wrapper and silently leaks the listener. */
  on: (
    channel: string,
    callback: (event: Electron.IpcRendererEvent, ...args: unknown[]) => void
  ) => () => void;
  /** Deprecated. Use the disposer returned by `on()` instead. Calling this
   * is a no-op (kept for source compatibility); the listener will leak. */
  off: (
    channel: string,
    callback: (event: Electron.IpcRendererEvent, ...args: unknown[]) => void
  ) => void;
  emit: (channel: string, ...args: unknown[]) => void;
  /**
   * Tell the other windows the theme changed. Optional, so the compiler makes
   * every caller optional-call it: the bridge `renderer.tsx` installs for a
   * `biorouter serve` browser has no other windows and does not carry it, and a
   * bare call threw inside every Appearance click there.
   */
  broadcastThemeChange?: (themeData: {
    mode: string;
    useSystemTheme: boolean;
    theme: string;
    themeFamily?: string;
  }) => void;
  /**
   * Tell the main process which theme this window is showing, so its native
   * background — what shows wherever a late frame does not reach — is the app's
   * own canvas (utils/windowCanvas.ts). Optional: a browser surface has no window.
   */
  setWindowCanvas?: (mode: 'light' | 'dark') => void;
  /**
   * The theme as words, for surfaces outside the renderer such as the dictation indicator
   * (DD-99). Optional, like `setWindowCanvas`: a browser surface has none of them.
   * - `setThemeAppearance`: this window's family and mode, and whether the mode follows the
   *   system. Words only, never a colour.
   * - `getThemeAppearance` and `onThemeAppearance`: the appearance main resolved, for a window
   *   that has no theme of its own to show (the dictation review card); `null` before main has
   *   one. A change that is not a family string and a mode is dropped here.
   */
  setThemeAppearance?: (appearance: ThemeAppearanceReport) => void;
  getThemeAppearance?: () => Promise<ThemeAppearanceView | null>;
  onThemeAppearance?: (callback: (appearance: ThemeAppearanceView) => void) => () => void;
  // Functions for image pasting
  saveDataUrlToTemp: (dataUrl: string, uniqueId: string) => Promise<SaveDataUrlResponse>;
  deleteTempFile: (filePath: string) => void;
  // Opens only after public-target validation and exact-host native confirmation. A link to an
  // app on this machine is opened through a fresh launch link instead, and answers whether it
  // opened (`utils/openInBrowser.ts`).
  openExternal: (url: string) => Promise<{ ok: true } | { ok: false; message: string } | void>;
  /** Open an application in the system browser; main mints and hands over its launch link. */
  openAppInBrowser: (appId: string) => Promise<void>;
  /**
   * Applications ▸ Export: main asks for a folder first, has this window's daemon build the
   * export, and unpacks it there (`utils/appExport.ts`). Never rejects for an ordinary failure;
   * the answer says what happened.
   */
  exportApp: (appId: string, request: AppExportRequest) => Promise<AppExportResult>;
  // Function to serve temp images
  getTempImage: (filePath: string) => Promise<string | null>;
  // Function to read temp image as raw base64 + mimeType for API use
  readTempImageAsBase64: (filePath: string) => Promise<{ data: string; mimeType: string }>;
  // Update-related functions
  getVersion: () => string;
  checkForUpdates: () => Promise<{ updateInfo: unknown; error: string | null }>;
  downloadUpdate: () => Promise<{ success: boolean; error: string | null }>;
  /** Resolves `{ ok: false, error }` when there is nothing it could install. */
  installUpdate: () => Promise<{ ok: boolean; error?: string | null } | undefined>;
  restartApp: () => void;
  /**
   * Where the app stands with the shared background service (R-1): `lost` once the instance it
   * verified is gone or replaced, until the person reconnects. Optional: a browser surface and an
   * external backend have no shared daemon to lose.
   */
  getDaemonConnection?: () => Promise<DaemonConnectionState>;
  onDaemonConnection?: (callback: (state: DaemonConnectionState) => void) => () => void;
  /** Reattach to the profile's background service; the main process asks for its secret. */
  reconnectDaemon?: () => Promise<boolean>;
  /**
   * Crew's attention signals outside Crew (M2): this window's unread count, for the dock badge
   * (the main process shows the largest any window reports), and a notification for new
   * messages, which the main process shows at most once per channel a minute, and not while
   * another window of the app is in front. Clicking it sends `onCrewAttentionOpen`.
   */
  setCrewAttentionBadge?: (count: number) => void;
  notifyCrewAttention?: (notification: CrewAttentionNotification) => void;
  onCrewAttentionOpen?: (
    callback: (target: { connectionId: string; channelId: string }) => void
  ) => () => void;
  /** Subscribe to main-process updater events. Returns a disposer that removes
   * the listener; call it on unmount to avoid duplicate registrations. */
  onUpdaterEvent: (callback: (event: UpdaterEvent) => void) => () => void;
  getUpdateState: () => Promise<{
    updateAvailable: boolean;
    latestVersion?: string;
    status?:
      | 'idle'
      | 'checking'
      | 'available'
      | 'preparing'
      | 'downloaded'
      | 'installing'
      | 'up-to-date'
      | 'error';
    percent?: number;
    usingFallback?: boolean;
    error?: string;
  } | null>;
  isUsingGitHubFallback: () => Promise<boolean>;
  // Workflow warning functions
  closeWindow: () => void;
  /**
   * The tab band's titlebar gestures. `windowDragStart` hands the window to a
   * cursor-following timer in main, and `windowDragEnd` is what stops it —
   * main cannot see the mouse button come up, so the renderer OWES it that
   * message from every path that can end a press. See
   * `titlebarWindowGesture.ts` and `useTabBandWindowGesture.ts`.
   */
  windowDragStart: () => void;
  windowDragEnd: () => void;
  windowToggleZoom: () => void;
  ensureWindowContentWidth: (width: number) => Promise<{
    expanded: boolean;
    width: number;
    height: number;
  }>;
  hasAcceptedWorkflowBefore: (workflow: Workflow) => Promise<boolean>;
  recordWorkflowHash: (workflow: Workflow) => Promise<boolean>;
  openDirectoryInExplorer: (directoryPath: string) => Promise<boolean>;
  /**
   * A compositor grab of part of this window, saved to a temp file. Optional, so
   * the compiler makes every caller optional-call it: the bridge `renderer.tsx`
   * installs for a `biorouter serve` browser has no main process to grab with and
   * does not carry it, and a bare call threw there — leaving the region overlay
   * up, and handing the agent a TypeError (components/artifacts/captureOnBrowser.ts).
   */
  captureRegion?: (payload: {
    x: number;
    y: number;
    width: number;
    height: number;
    label?: string;
    containment?: { x: number; y: number; width: number; height: number };
  }) => Promise<{ path: string; width: number; height: number } | null>;
  /**
   * Copy a rectangle of this window, or an image file the panel may read, to the clipboard as a
   * picture (context.md 7). No file is written. Optional: a `biorouter serve` browser has neither.
   */
  copyRegion?: (rect: WindowRegion) => Promise<boolean>;
  copyImageFile?: (path: string) => Promise<boolean>;
  /** The side panel's files (panel.md 20). Absent in `biorouter serve`. */
  panelFiles?: PanelFilesApi;
  /** What the agent may see and do in the panel's pages (context.md 4.1). Absent in `biorouter serve`. */
  panelAgent?: PanelAgentApi;
  embeddedBrowser: {
    /** A picture of the page in memory, for the panel to draw while something covers it. */
    still: (viewId: string) => Promise<EmbeddedBrowserStill | null>;
    /** Tell main whose page this is (pageHost only). */
    bind: (viewId: string, to: EmbeddedBrowserBinding) => Promise<void>;
    /**
     * Allow, Hide and Show to the agent for the site the line names (context.md 4.2). Main records
     * it only while the page is still on `site`, and for `provider` alone: the one the line named.
     */
    answerSite: (
      viewId: string,
      site: string,
      answer: 'yes' | 'no',
      provider?: string | null
    ) => Promise<void>;
    /** The person moved a chat to another provider: main drops its answers for any other one. */
    chatMoved: (sessionId: string, provider: string) => Promise<void>;
    /** A chat was deleted: main drops the person's site answers for it (context.md 4.1). */
    forgetChat: (sessionId: string) => Promise<void>;
    /** The page's selected text, read when the person sends a message. */
    selection: (viewId: string) => Promise<string | null>;
    /** **Ask about it** from a page's own menu; main sends it to this window only. */
    onAsk: (listener: (ask: PageAsk) => void) => () => void;
    isManagedAppUrl: (url: string) => Promise<boolean>;
    create: (
      viewId: string,
      url: string,
      managedOnly?: boolean
    ) => Promise<EmbeddedBrowserState | null>;
    setBounds: (
      viewId: string,
      bounds: { x: number; y: number; width: number; height: number }
    ) => Promise<void>;
    setVisible: (viewId: string, visible: boolean) => Promise<void>;
    navigate: (viewId: string, url: string) => Promise<boolean>;
    control: (
      viewId: string,
      action: 'back' | 'forward' | 'reload' | 'stop' | 'reload-if-idle'
    ) => Promise<boolean>;
    destroy: (viewId: string) => Promise<void>;
    clearData: (viewId: string) => Promise<boolean>;
    onState: (
      callback: (payload: { viewId: string; state: EmbeddedBrowserState }) => void
    ) => () => void;
    /** Hide a tab the panel stopped showing; it keeps its page (BB-01). */
    release: (viewId: string) => Promise<void>;
    /** Keep a tab a page opened; unclaimed ones close after 30 seconds. */
    claim: (viewId: string) => Promise<boolean>;
    zoom: (viewId: string, direction: 'in' | 'out' | 'reset') => Promise<number | null>;
    find: (
      viewId: string,
      text: string,
      options?: { forward?: boolean; findNext?: boolean }
    ) => Promise<boolean>;
    stopFind: (viewId: string) => Promise<void>;
    dismissNotice: (viewId: string) => Promise<void>;
    /** The file this tab just saved, in its folder; the Downloads folder when there is none. */
    showDownload: (viewId: string) => Promise<boolean>;
    setBookmark: (viewId: string, bookmarked: boolean) => Promise<boolean>;
    bookmarks: () => Promise<EmbeddedBrowserBookmark[]>;
    suggest: (query: string) => Promise<EmbeddedBrowserSuggestion[]>;
    /** The address field's search engine once Chrome's was imported; `null` for Google. */
    searchEngine?: () => Promise<SearchEngine | null>;
    onOpened: (callback: (payload: EmbeddedBrowserOpened) => void) => () => void;
    /** The person typed in a page the agent opened: the tab is theirs now (context.md 4.2). */
    onTakenOver: (callback: (payload: { viewId: string }) => void) => () => void;
    onShortcut: (callback: (payload: EmbeddedBrowserShortcut) => void) => () => void;
  };
  /**
   * BB-21 to BB-25: importing logins, bookmarks, history and settings from Chrome into the
   * Biorouter Browser. Only the app's own windows can reach it, and only counts and names come
   * back; no agent route, frame or tool leads here.
   */
  browserImport?: {
    status: () => Promise<ChromeImportStatus | null>;
    profiles: () => Promise<ChromeImportProfile[]>;
    sites: (profileId: string) => Promise<ChromeImportSites>;
    run: (request: ChromeImportRequest) => Promise<ChromeImportResult>;
    remove: (id: string) => Promise<boolean>;
    dismissOffer: () => Promise<boolean>;
  };
  /**
   * BB-10: the agent's half of the Biorouter Browser. `run` forwards one operation the daemon
   * sent through this window's workspace socket; main drives only this window's agent tabs of
   * that chat. The events tell the chat's panel to show or close an agent tab, and when an
   * operation is running on one (for the bar's label and Stop).
   */
  browserAgent?: {
    run: (request: BrowserAgentRequest) => Promise<BrowserAgentResult>;
    cancel: (requestId: string) => Promise<boolean>;
    onShowTab: (callback: (payload: BrowserAgentShowTab) => void) => () => void;
    onCloseTab: (callback: (payload: { sessionId: string; viewId: string }) => void) => () => void;
    onActivity: (callback: (payload: BrowserAgentActivity) => void) => () => void;
  };
  openArtifactInBrowser: (payload: {
    html: string;
    title?: string;
    theme?: 'light' | 'dark';
  }) => Promise<{ ok: boolean }>;
  prepareArtifactHtml: (payload: { html: string }) => Promise<{ html: string }>;
  addRecentDir: (dir: string) => Promise<boolean>;
  openBrxtFilePicker: () => Promise<string | null>;
  validateBrxtBundle: (filePath: string) => Promise<
    | {
        manifest: import('./types/brxt').BrxtManifest;
        sha256?: string;
        skillsPreview: Array<{ slug: string; name: string; description: string }>;
      }
    | { error: string }
  >;
  uninstallBrxtExtension: (extensionName: string) => Promise<{ success: true } | { error: string }>;
  /**
   * Issue #56 Task 43 (DR-23). `registrySource` carries the BAAM registry `id`
   * the bundle came from, so the install can record provenance beside the
   * config entry and the daemon can re-derive the privacy tier from it instead
   * of from the (locally renameable) config name. Omitted for a hand-dropped
   * `.brxt`, which has no registry id to record.
   */
  installBrxtBundle: (
    filePath: string,
    extensionName: string,
    registrySource:
      | { registryId: string; sourceUrl?: string; expectedExtension?: string }
      | undefined,
    enrollment: import('./types/brxt').BrxtEnrollment
  ) => Promise<
    | {
        success: true;
        installDir: string;
        enrolled: true;
        enabled: boolean;
        /** The manifest enrolled by the daemon. */
        manifest: import('./types/brxt').BrxtManifest;
        /**
         * OP-P0-11: the bundle shipped no `uv.lock`, so its packages were
         * resolved during install instead of pinned by its author.
         */
        dependenciesUnpinned?: boolean;
        /** One fixed sentence when the extension shows the plain icon. */
        iconNote?: string;
      }
    | { error: string }
  >;
  // BAAM registry (Browse Skills / Browse Extensions)
  /**
   * Issue #56 §10.2. `stale: true` means the main process could not reach the
   * registry and answered from its last-good copy; `fetchedAt` dates whichever
   * document came back, so the renderer can say how old the catalogue is instead
   * of only that it is not live.
   */
  fetchRegistry: () => Promise<
    | {
        registry: import('./components/baam/registry').BaamRegistry;
        fetchedAt?: string;
        stale?: boolean;
      }
    | { error: string }
  >;
  downloadRegistryAsset: (url: string) => Promise<{ path: string } | { error: string }>;
  // Dependency checker
  /**
   * The startup list, plus the on-request tools named in `names` (`claude`, `codex`, `ollama`),
   * probed now: what a Models row or a chat's install card shows and runs.
   */
  checkDependencies: (opts?: {
    force?: boolean;
    names?: string[];
  }) => Promise<import('./utils/dependencyChecker').DependencyInfo[]>;
  installDependency: (dep: string) => Promise<{ started: boolean } | { error: string }>;
  /**
   * The environment as the MAIN process sees it — which is not the environment
   * the user's login shell sees. A debugging session that doesn't know that
   * spends its first turns rediscovering it.
   */
  dependencyEnvironment: () => Promise<
    import('./utils/dependencyDebugPrompt').DependencyEnvironment & {
      uvResolvesTo?: string | null;
    }
  >;
  // Biorouter CLI install (delegates to the bundled `biorouter setup-path`)
  cliStatus: () => Promise<{
    bundled: string | null;
    onPath: boolean;
    pathLocation: string | null;
    bundledVersion: string | null;
    pathVersion: string | null;
    needsUpdate: boolean;
    brokenOnPath: boolean;
  }>;
  installCli: () => Promise<
    { success: true; output: string } | { success: false; error: string; command?: string }
  >;
  launchCli: (
    workingDir?: string
  ) => Promise<{ success: true } | { success: false; error: string }>;
  crewCredentials: (
    action: 'status' | 'init' | 'unlock' | 'lock'
  ) => Promise<
    | { backend: 'keyring' | 'encrypted_vault' | 'file'; initialized: boolean; locked: boolean }
    | { cancelled: true }
  >;
  crewSelectTransferFile: (options: {
    expectedMode?: 'private' | 'public';
    direction: 'upload' | 'download';
    purpose?: 'transfer' | 'cleanup';
    suggestedName?: string;
    connectionId: string;
    channelId: string;
    blobId?: string;
    transferId?: string;
  }) => Promise<{ capability_id: string; name: string; size?: number } | null>;
  /**
   * D-DROP: share a file the person dropped or pasted into a Crew channel. Pass the `File` from
   * the drop or paste event, never a path: the preload resolves it with
   * `webUtils.getPathForFile`, and the main process shows a native Share / Cancel dialog naming
   * the file, its size, its full path and `#channelName in workspaceName`. Only Share yields
   * the daemon file capability, the same one `crewSelectTransferFile` returns; start the upload
   * with it as `beginTransfer` does. See `utils/crewSharePathBridge.ts`.
   */
  crewShareDroppedFile: import('./utils/crewSharePathBridge').CrewShareDroppedFile;
  createCrewAuthentication?: (connectionId: string) => Promise<TerminalCreateResult>;
  /** The Sign in terminal for a Crew setup job that waits on the person (OW-9). */
  createCrewSetupAuthentication?: (jobId: string) => Promise<TerminalCreateResult>;
  /**
   * "Save Crew's server program…" (OW-9): save the broker this build carries, after the main
   * process checked it against the version and SHA-256 the renderer showed.
   */
  crewSaveBroker?: (expected: {
    version: string;
    sha256: string;
  }) => Promise<
    | { success: true; filePath: string }
    | { success: false; canceled: true }
    | { success: false; error: string }
  >;
  /**
   * Sign a Claude Code or Codex account in (provider accounts). Only the account id crosses: main
   * checks it, builds the argv from its own bundled CLI and starts a pane whose program is that
   * argv, with no shell. `line` is the same argv as one line, for display only.
   */
  startAccountSignIn?: (
    account: string,
    options?: { cols?: number; rows?: number }
  ) => Promise<
    | (TerminalCreateResult & { success: false })
    | (TerminalCreateResult & { success: true; line: string })
  >;
  /** The line the sign-in would run, and whether this copy can run it. */
  accountSignInLine?: (account: string) => Promise<{ available: boolean; line?: string }>;
  createTerminalSession: (options?: {
    workingDir?: string;
    cols?: number;
    rows?: number;
  }) => Promise<TerminalCreateResult>;
  writeTerminalSession: (sessionId: string, data: string) => Promise<TerminalActionResult>;
  resizeTerminalSession: (
    sessionId: string,
    cols: number,
    rows: number
  ) => Promise<TerminalActionResult>;
  disposeTerminalSession: (sessionId: string) => Promise<TerminalActionResult>;
  onTerminalData: (callback: (event: TerminalDataEvent) => void) => () => void;
  onTerminalExit: (callback: (event: TerminalExitEvent) => void) => () => void;
  // Extension updater (events pushed via 'extension-update-event' channel).
  // Returns a disposer, like every other `on*` above — see the implementation.
  onExtensionUpdateEvent: (
    callback: (event: import('./utils/extensionUpdater').ExtensionUpdateEvent) => void
  ) => () => void;
  listMemoryReview?: (cursor?: string) => Promise<import('./memoryReviewTypes').MemoryReviewPage>;
  actOnMemoryReview?: (
    action: import('./memoryReviewTypes').MemoryReviewAction,
    id: string,
    scope: import('./memoryReviewTypes').MemoryReviewScope
  ) => Promise<number>;
  extensionUpdateInventory?: () => Promise<import('./utils/extensionUpdater').ExtensionUpdateRow[]>;
  checkExtensionUpdates?: () => Promise<import('./utils/extensionUpdater').ExtensionUpdateRow[]>;
  applyExtensionUpdates?: (keys: string[]) => Promise<void>;
  /**
   * OP-P0-11: the person accepted a held update (`update-held`) whose bundle
   * ships no `uv.lock`, so its packages are resolved during the update. Answers
   * once the update finished or failed. A reported error already reached the
   * window via update-error. A stopped update waits for another approval.
   */
  acceptUnpinnedExtensionUpdate: (
    heldId: string
  ) => Promise<import('./utils/extensionUpdater').AcceptUnpinnedResult>;

  // ── Tab tear-off and merge (docs/design/astryx-adoption/tab-tear-off-and-merge.md)
  //
  // Four sends and one invoke. The RECEIVE direction needs nothing new: the
  // generic `on(channel, cb)` above already returns a disposer, and the two
  // inbound channels — 'tab-drag:preview' and 'tab-drag:merge' — carry plain
  // JSON.
  //
  // Why the source window is never told which window it is over: it does not
  // render anything differently. D7 gives `detach` and `merge` the SAME ghost
  // (flat, outlined, clamped to this window's frame) because the merge caret is
  // painted by the TARGET, not here. Sending a phase back would be an IPC
  // message per pointermove whose only consumer is a value nobody reads — and it
  // would hand this renderer another window's id, which D3 deliberately keeps
  // out of its reach.
  tabDragRegisterBands: (bands: TabDragBand[]) => void;
  tabDragMove: (point: TabDragScreenPoint) => void;
  tabDragCommit: (request: TabDragCommitRequest) => Promise<TabDragCommitResult>;
  /** Cancelled or returned inside: clear every window's preview. */
  tabDragEnd: () => void;
  /** Target → main: the insert this window was asked for is done (or refused). */
  tabDragAckMerge: (requestId: number, inserted: boolean) => void;
};

/** A tab-strip rectangle in the reporting window's VIEWPORT coordinates. */
type TabDragBand = { x: number; y: number; width: number; height: number };

/** Raw `PointerEvent.screenX/screenY`. Main normalises to DIP (design D4). */
type TabDragScreenPoint = { screenX: number; screenY: number };

/**
 * The serialisable subset of a tab — mirrors `TabMovePayload` in
 * `components/chatGroups/tabTearOff.ts`, which is where the exclusions (`tabId`,
 * the pending-message cargo) are justified. Restated structurally here rather
 * than imported: preload must not pull renderer modules into the isolated
 * world, and this type is a wire format, not shared logic.
 */
type TabDragTab = {
  sessionId: string;
  title: string;
  userSetName: boolean;
  cwd?: string;
  workflowId?: string;
};

type TabDragCommitRequest = {
  point: TabDragScreenPoint;
  /** Where inside the tab the pointer grabbed it, so the new window lands under the cursor. */
  grabOffset: { x: number; y: number };
  tab: TabDragTab;
  /**
   * This is the source window's LAST tab, across every group in its layout.
   *
   * It rides the request rather than being decided in the renderer because the
   * two outcomes disagree about it, and only main knows which one this is:
   * a **tear-off** of the last tab is a no-op (D5 — destroying a window to
   * rebuild an identical one costs a renderer boot and a per-session extension
   * reload), while a **merge** of the last tab is allowed and closes the source
   * window afterwards (D6a). The renderer cannot tell a tear-off from a merge;
   * it only knows the pointer left.
   */
  isOnlyTab: boolean;
};

/**
 * `merge` and `detach` both mean the source must now drop its tab. `noop` means
 * it must NOT — the merge target refused the insert, or the drop resolved to
 * nothing — and is the only answer that leaves the tab where it was.
 */
type TabDragCommitResult = { outcome: 'merge' | 'detach' | 'noop' };

type AppConfigAPI = {
  get: (key: string) => unknown;
  getAll: () => Record<string, unknown>;
};

const electronAPI: ElectronAPI = {
  copyConversationId: (id: string) => ipcRenderer.invoke('copy-conversation-id', id),
  copySelectedText: (text: string) => ipcRenderer.invoke('copy-selected-text', text),
  platform: process.platform,
  openCopilotPermissionSettings: (permission) =>
    ipcRenderer.invoke('open-copilot-permission-settings', permission),
  reactReady: () => ipcRenderer.send('react-ready'),
  getConfig: () => {
    if (!config || Object.keys(config).length === 0) {
      console.warn(
        'No config provided by main process. This may indicate an initialization issue.'
      );
    }
    return config;
  },
  hideWindow: () => ipcRenderer.send('hide-window'),
  directoryChooser: () => ipcRenderer.invoke('directory-chooser'),
  createChatWindow: (
    query?: string,
    dir?: string,
    version?: string,
    resumeSessionId?: string,
    viewType?: string,
    workflowId?: string
  ) =>
    ipcRenderer.send(
      'create-chat-window',
      query,
      dir,
      version,
      resumeSessionId,
      viewType,
      workflowId
    ),
  createDivergedChatWindow: (
    dir: string | undefined,
    resumeSessionId: string,
    resumeSessionTitle?: string
  ) => ipcRenderer.send('create-diverged-chat-window', dir, resumeSessionId, resumeSessionTitle),
  logInfo: (txt: string) => ipcRenderer.send('logInfo', txt),
  showNotification: (data: NotificationData) => ipcRenderer.send('notify', data),
  showMessageBox: (options: MessageBoxOptions) => ipcRenderer.invoke('show-message-box', options),
  showSaveDialog: (options: SaveDialogOptions) => ipcRenderer.invoke('show-save-dialog', options),
  saveDiagnosticsBundle: (sessionId: string, archive: ArrayBuffer) =>
    ipcRenderer.invoke('save-diagnostics-bundle', sessionId, archive),
  openInChrome: (url: string) => ipcRenderer.send('open-in-chrome', url),
  fetchMetadata: (url: string) => ipcRenderer.invoke('fetch-metadata', url),
  reloadApp: () => ipcRenderer.send('reload-app'),
  checkForOllama: () => ipcRenderer.invoke('check-ollama'),
  selectFileOrDirectory: (defaultPath?: string) =>
    ipcRenderer.invoke('select-file-or-directory', defaultPath),
  getBinaryPath: (binaryName: string) => ipcRenderer.invoke('get-binary-path', binaryName),
  importSessionFile: () => ipcRenderer.invoke('import-session-file'),
  readFile: (filePath: string) => ipcRenderer.invoke('read-file', filePath),
  readArtifactFile: (filePath: string) => ipcRenderer.invoke('read-artifact-file', filePath),
  loadRemoteImage: (url: string) => ipcRenderer.invoke(REMOTE_IMAGE_CHANNEL, url),
  checkFilePaths: (requests: FilePathCheckRequest[]) =>
    ipcRenderer.invoke('check-file-paths', requests),
  writeFile: (filePath: string, content: string) =>
    ipcRenderer.invoke('write-file', filePath, content),
  ensureDirectory: (dirPath: string) => ipcRenderer.invoke('ensure-directory', dirPath),
  listFiles: (dirPath: string, extension?: string) =>
    ipcRenderer.invoke('list-files', dirPath, extension),
  listSkillDirs: (dirPath: string) => ipcRenderer.invoke('list-skill-dirs', dirPath),
  deleteFile: (filePath: string) => ipcRenderer.invoke('delete-file', filePath),
  deleteDirectory: (dirPath: string) => ipcRenderer.invoke('delete-directory', dirPath),
  getPathForFile: (file: File) => webUtils.getPathForFile(file),
  getAllowedExtensions: () => ipcRenderer.invoke('get-allowed-extensions'),
  setMenuBarIcon: (show: boolean, changeId?: string) =>
    ipcRenderer.invoke('set-menu-bar-icon', show, changeId),
  getMenuBarIconState: () => ipcRenderer.invoke('get-menu-bar-icon-state'),
  setDockIcon: (show: boolean, changeId?: string) =>
    ipcRenderer.invoke('set-dock-icon', show, changeId),
  getDockIconState: () => ipcRenderer.invoke('get-dock-icon-state'),
  getSettings: () => ipcRenderer.invoke('get-settings'),
  saveSettings: (settings: unknown) => ipcRenderer.invoke('save-settings', settings),
  getSecretKey: () => ipcRenderer.invoke('get-secret-key'),
  getUserActionKey: () => ipcRenderer.invoke('get-user-action-key'),
  getBiorouterdHostPort: () => ipcRenderer.invoke('get-biorouterd-host-port'),
  setWakelock: (enable: boolean, changeId?: string) =>
    ipcRenderer.invoke('set-wakelock', enable, changeId),
  getWakelockState: () => ipcRenderer.invoke('get-wakelock-state'),
  setSpellcheck: (enable: boolean, changeId?: string) =>
    ipcRenderer.invoke('set-spellcheck', enable, changeId),
  getSpellcheckState: () => ipcRenderer.invoke('get-spellcheck-state'),
  openNotificationsSettings: () => ipcRenderer.invoke('open-notifications-settings'),
  dictationMicStatus: () => ipcRenderer.invoke('dictation:mic-status'),
  dictationMicRequest: () => ipcRenderer.invoke('dictation:mic-request'),
  dictationOpenMicSettings: () => ipcRenderer.invoke('dictation:open-mic-settings'),
  dictationShowModelsFolder: (folder: string) =>
    ipcRenderer.invoke('dictation:show-models-folder', folder),
  dictationAnywhereSettingsReady: () => ipcRenderer.send('dictation:anywhere:settings-ready'),
  dictationAnywhereGet: () => ipcRenderer.invoke('dictation:anywhere:get'),
  dictationAnywhereSet: (value, changeId) =>
    ipcRenderer.invoke('dictation:anywhere:set', value, changeId),
  dictationAnywhereStartPreview: (viewId, privateConfirmed) =>
    ipcRenderer.invoke('dictation:anywhere:preview-start', { viewId, privateConfirmed }),
  dictationAnywherePreviewFocused: (viewId) =>
    ipcRenderer.invoke('dictation:anywhere:preview-focused', { viewId }),
  dictationAnywhereCaptureReady: () => ipcRenderer.send('dictation:anywhere:capture-ready'),
  dictationAnywhereCaptureReply: (reply) =>
    ipcRenderer.send('dictation:anywhere:capture-reply', reply),
  onDictationAnywhereCapture: (callback) => {
    const listener = (_event: Electron.IpcRendererEvent, command: Parameters<typeof callback>[0]) =>
      callback(command);
    ipcRenderer.on('dictation:anywhere:capture-command', listener);
    return () => ipcRenderer.removeListener('dictation:anywhere:capture-command', listener);
  },
  onDictationAnywhereReview: (callback) => {
    const listener = (_event: Electron.IpcRendererEvent, review: Parameters<typeof callback>[0]) =>
      callback(review);
    ipcRenderer.on('dictation:anywhere:review', listener);
    return () => ipcRenderer.removeListener('dictation:anywhere:review', listener);
  },
  dictationAnywhereReviewCopy: (revision) =>
    ipcRenderer.invoke('dictation:anywhere:review-copy', revision),
  dictationCopyText: (text) => ipcRenderer.invoke('dictation:copy-text', text),
  dictationAnywhereReviewGet: () => ipcRenderer.invoke('dictation:anywhere:review-get'),
  dictationAnywhereReviewRetry: () => ipcRenderer.invoke('dictation:anywhere:review-retry'),
  dictationAnywherePrivateChoice: (include) =>
    ipcRenderer.invoke('dictation:anywhere:private-choice', include),
  setDictationBusy: (busy: boolean) => ipcRenderer.send('dictation:busy', busy === true),
  dictationFnGet: () => ipcRenderer.invoke('dictation:fn:get'),
  dictationFnSet: (value: FnKeySettings, changeId?: string) =>
    ipcRenderer.invoke('dictation:fn:set', value, changeId),
  dictationFnOpenSettings: (pane: 'input-monitoring' | 'keyboard') =>
    ipcRenderer.invoke('dictation:fn:open-settings', pane),
  onDictationFnState: (callback: (view: FnKeyView) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, view: FnKeyView) => callback(view);
    ipcRenderer.on('dictation:fn:state', listener);
    return () => ipcRenderer.removeListener('dictation:fn:state', listener);
  },
  onDictationFnIntent: (callback: (intent: FnIntent) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, intent: unknown) => {
      if (
        intent === 'prime' ||
        intent === 'start-hold' ||
        intent === 'end-hold' ||
        intent === 'cancel-hold' ||
        intent === 'toggle'
      )
        callback(intent);
    };
    ipcRenderer.on('dictation:fn:intent', listener);
    return () => ipcRenderer.removeListener('dictation:fn:intent', listener);
  },
  onDictationFnNotice: (callback: (notice: 'use-alternative') => void) => {
    const listener = (_event: Electron.IpcRendererEvent, notice: unknown) => {
      if (notice === 'use-alternative') callback(notice);
    };
    ipcRenderer.on('dictation:fn:notice', listener);
    return () => ipcRenderer.removeListener('dictation:fn:notice', listener);
  },
  dictationIndicator: (report: DictationActivityReport) =>
    ipcRenderer.send('dictation:indicator', report),
  dictationTranscribed: () => ipcRenderer.send('dictation:transcribed'),
  onDictationHistoryChanged: (callback: () => void) => {
    // Main sends no payload; anything that comes with the event is not read.
    const listener = () => callback();
    ipcRenderer.on('dictation:history:changed', listener);
    return () => ipcRenderer.removeListener('dictation:history:changed', listener);
  },
  dictationInsertGet: () => ipcRenderer.invoke('dictation:insert:get'),
  dictationInsertSet: (enabled: boolean, changeId?: string) =>
    ipcRenderer.invoke('dictation:insert:set', enabled === true, changeId),
  dictationInsertOpenSettings: () => ipcRenderer.invoke('dictation:insert:open-settings'),
  onDictationLockScreen: (callback: () => void) => {
    const listener = () => callback();
    ipcRenderer.on('dictation:lock-screen', listener);
    return () => ipcRenderer.removeListener('dictation:lock-screen', listener);
  },
  onDictionaryAddTerm: (callback: (payload: DictionaryAddTermPayload) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      const checked = readDictionaryAddTermPayload(payload);
      if (checked) callback(checked);
    };
    ipcRenderer.on(DICTIONARY_ADD_TERM_CHANNEL, listener);
    return () => ipcRenderer.removeListener(DICTIONARY_ADD_TERM_CHANNEL, listener);
  },
  setDictionaryOffered: (offered: boolean) =>
    ipcRenderer.send(DICTIONARY_OFFERED_CHANNEL, offered === true),
  setTerminalFocused: (focused: boolean) => ipcRenderer.send('terminal-focused', focused === true),
  globalKeys: () => ipcRenderer.invoke('shortcuts:global-keys'),
  onMouseBackButtonClicked: (callback: () => void) => {
    const wrapper = (_event: Electron.IpcRendererEvent) => callback();
    ipcRenderer.on('mouse-back-button-clicked', wrapper);
    return () => ipcRenderer.removeListener('mouse-back-button-clicked', wrapper);
  },
  offMouseBackButtonClicked: () => {
    warnOffDeprecated('mouse-back-button-clicked');
  },
  on: (
    channel: string,
    callback: (event: Electron.IpcRendererEvent, ...args: unknown[]) => void
  ) => {
    // Wrap in a preload-scope function so removeListener can match by
    // identity. Without this, contextBridge would hand `off()` a different
    // proxy than `on()` registered, and removal would silently no-op —
    // listeners would accumulate on every component remount.
    const wrapper = (event: Electron.IpcRendererEvent, ...args: unknown[]) =>
      callback(event, ...args);
    ipcRenderer.on(channel, wrapper);
    return () => ipcRenderer.removeListener(channel, wrapper);
  },
  off: (channel: string) => {
    warnOffDeprecated(channel);
  },
  emit: (channel: string, ...args: unknown[]) => {
    ipcRenderer.emit(channel, ...args);
  },
  broadcastThemeChange: (themeData: {
    mode: string;
    useSystemTheme: boolean;
    theme: string;
    themeFamily?: string;
  }) => {
    ipcRenderer.send('broadcast-theme-change', themeData);
  },
  setWindowCanvas: (mode: 'light' | 'dark') => {
    ipcRenderer.send('set-window-canvas', mode);
  },
  setThemeAppearance: (appearance: ThemeAppearanceReport) => {
    ipcRenderer.send('theme:appearance', appearance);
  },
  getThemeAppearance: () => ipcRenderer.invoke('theme:appearance:get'),
  onThemeAppearance: (callback: (appearance: ThemeAppearanceView) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, raw: unknown) => {
      if (!raw || typeof raw !== 'object') return;
      const { family, mode } = raw as Record<string, unknown>;
      if (typeof family !== 'string' || (mode !== 'light' && mode !== 'dark')) return;
      callback({ family, mode });
    };
    ipcRenderer.on('theme:appearance:changed', listener);
    return () => ipcRenderer.removeListener('theme:appearance:changed', listener);
  },
  saveDataUrlToTemp: (dataUrl: string, uniqueId: string): Promise<SaveDataUrlResponse> => {
    return ipcRenderer.invoke('save-data-url-to-temp', dataUrl, uniqueId);
  },
  deleteTempFile: (filePath: string): void => {
    ipcRenderer.send('delete-temp-file', filePath);
  },
  openExternal: (url: string): Promise<{ ok: true } | { ok: false; message: string } | void> => {
    return ipcRenderer.invoke('open-external', url);
  },
  openAppInBrowser: (appId: string): Promise<void> =>
    ipcRenderer.invoke('apps:open-in-browser', appId),
  exportApp: (appId: string, request: AppExportRequest): Promise<AppExportResult> =>
    ipcRenderer.invoke('apps:export', appId, request),
  getTempImage: (filePath: string): Promise<string | null> => {
    return ipcRenderer.invoke('get-temp-image', filePath);
  },
  readTempImageAsBase64: (filePath: string): Promise<{ data: string; mimeType: string }> => {
    return ipcRenderer.invoke('read-temp-image-as-base64', filePath);
  },
  getVersion: (): string => {
    return config.BIOROUTER_VERSION || ipcRenderer.sendSync('get-app-version') || '';
  },
  checkForUpdates: (): Promise<{ updateInfo: unknown; error: string | null }> => {
    return ipcRenderer.invoke('check-for-updates');
  },
  downloadUpdate: (): Promise<{ success: boolean; error: string | null }> => {
    return ipcRenderer.invoke('download-update');
  },
  installUpdate: (): Promise<{ ok: boolean; error?: string | null } | undefined> => {
    return ipcRenderer.invoke('install-update');
  },
  restartApp: (): void => {
    ipcRenderer.send('restart-app');
  },
  getDaemonConnection: () => ipcRenderer.invoke('daemon-connection:get'),
  onDaemonConnection: (callback: (state: DaemonConnectionState) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, state: DaemonConnectionState) =>
      callback(state);
    ipcRenderer.on('daemon-connection', listener);
    return () => ipcRenderer.removeListener('daemon-connection', listener);
  },
  reconnectDaemon: () => ipcRenderer.invoke('daemon-connection:reconnect'),
  setCrewAttentionBadge: (count: number) => ipcRenderer.send('crew-attention:badge', count),
  notifyCrewAttention: (notification: CrewAttentionNotification) =>
    ipcRenderer.send('crew-attention:notify', notification),
  onCrewAttentionOpen: (
    callback: (target: { connectionId: string; channelId: string }) => void
  ) => {
    const listener = (
      _event: Electron.IpcRendererEvent,
      target: { connectionId: string; channelId: string }
    ) => callback(target);
    ipcRenderer.on('crew-attention:open', listener);
    return () => ipcRenderer.removeListener('crew-attention:open', listener);
  },
  onUpdaterEvent: (callback: (event: UpdaterEvent) => void): (() => void) => {
    const listener = (_event: Electron.IpcRendererEvent, data: UpdaterEvent) => callback(data);
    ipcRenderer.on('updater-event', listener);
    return () => ipcRenderer.removeListener('updater-event', listener);
  },
  getUpdateState: (): Promise<{ updateAvailable: boolean; latestVersion?: string } | null> => {
    return ipcRenderer.invoke('get-update-state');
  },
  isUsingGitHubFallback: (): Promise<boolean> => {
    return ipcRenderer.invoke('is-using-github-fallback');
  },
  closeWindow: () => ipcRenderer.send('close-window'),
  windowDragStart: () => ipcRenderer.send('window:drag-start'),
  windowDragEnd: () => ipcRenderer.send('window:drag-end'),
  windowToggleZoom: () => ipcRenderer.send('window:toggle-zoom'),
  ensureWindowContentWidth: (width: number) =>
    ipcRenderer.invoke('window:ensure-content-width', width),
  hasAcceptedWorkflowBefore: (workflow: Workflow) =>
    ipcRenderer.invoke('has-accepted-workflow-before', workflow),
  recordWorkflowHash: (workflow: Workflow) => ipcRenderer.invoke('record-workflow-hash', workflow),
  openDirectoryInExplorer: (directoryPath: string) =>
    ipcRenderer.invoke('open-directory-in-explorer', directoryPath),
  captureRegion: (payload: {
    x: number;
    y: number;
    width: number;
    height: number;
    label?: string;
    containment?: { x: number; y: number; width: number; height: number };
  }) => ipcRenderer.invoke('capture-region', payload),
  copyRegion: (rect: WindowRegion) => ipcRenderer.invoke('copy-region', rect),
  copyImageFile: (filePath: string) => ipcRenderer.invoke('copy-image-file', { path: filePath }),
  panelFiles: {
    list: (folderPath: string) => ipcRenderer.invoke('panel-files:list', folderPath),
    choose: (kind: 'file' | 'folder', near?: string) =>
      ipcRenderer.invoke('panel-files:choose', { kind, near }),
    grantDropped: (file: File) => {
      // The path comes from the File itself: `getPathForFile` is empty for a File a page made,
      // so only a real drop (or a file the person picked) can be granted. The channel takes no
      // other caller: the page has no way to name a path to grant.
      let dropped = '';
      try {
        dropped = webUtils.getPathForFile(file);
      } catch {
        dropped = '';
      }
      return dropped
        ? ipcRenderer.invoke('panel-files:grant-dropped', dropped)
        : Promise.resolve(null);
    },
    resolve: (typed: string, base: string | null) =>
      ipcRenderer.invoke('panel-files:resolve', { typed, base }),
    watch: (paths: PanelWatchRequest[]) => ipcRenderer.invoke('panel-files:watch', { paths }),
    onChanged: (listener: (paths: string[]) => void) => {
      // Wire shape (context.md 5): `{ paths: string[] }`, no content and no reason.
      const wrapped = (_event: unknown, payload: unknown) => {
        const paths = (payload as { paths?: unknown } | null)?.paths;
        if (Array.isArray(paths) && paths.every((entry) => typeof entry === 'string')) {
          listener(paths);
        }
      };
      ipcRenderer.on('panel-files:changed', wrapped);
      return () => {
        ipcRenderer.removeListener('panel-files:changed', wrapped);
      };
    },
    openInDefaultApp: (filePath: string) =>
      ipcRenderer.invoke('panel-files:open-default', filePath),
  },
  panelAgent: {
    pages: (sessionId: string, tier: 'private' | 'public', provider: string) =>
      ipcRenderer.invoke('panel-agent:pages', { sessionId, tier, provider }),
    page: (p) => ipcRenderer.invoke('panel-agent:page', p),
    copy: (p) => ipcRenderer.invoke('panel-agent:copy', p),
    savePicture: (p) => ipcRenderer.invoke('panel-agent:save-picture', p),
  },
  embeddedBrowser: {
    still: (viewId: string) => ipcRenderer.invoke('embedded-browser:still', { viewId }),
    bind: (viewId: string, to: EmbeddedBrowserBinding) =>
      ipcRenderer.invoke('embedded-browser:bind', {
        viewId,
        sessionId: to.sessionId,
        tab: to.tab,
        hidden: to.hidden,
        openedBy: to.openedBy,
      }),
    answerSite: (viewId: string, site: string, answer: 'yes' | 'no', provider?: string | null) =>
      ipcRenderer.invoke('embedded-browser:answer-site', { viewId, site, answer, provider }),
    chatMoved: (sessionId: string, provider: string) =>
      ipcRenderer.invoke('embedded-browser:chat-moved', { sessionId, provider }),
    forgetChat: (sessionId: string) =>
      ipcRenderer.invoke('embedded-browser:forget-chat', { sessionId }),
    selection: (viewId: string) => ipcRenderer.invoke('embedded-browser:selection', { viewId }),
    onAsk: (listener: (ask: PageAsk) => void) => {
      const wrapped = (_event: unknown, ask: PageAsk) => listener(ask);
      ipcRenderer.on('embedded-browser:ask', wrapped);
      return () => {
        ipcRenderer.removeListener('embedded-browser:ask', wrapped);
      };
    },
    isManagedAppUrl: (url: string) =>
      ipcRenderer.invoke('embedded-browser:is-managed-app-url', { url }),
    create: (viewId: string, url: string, managedOnly?: boolean) =>
      ipcRenderer.invoke('embedded-browser:create', { viewId, url, managedOnly }),
    setBounds: (viewId: string, bounds: { x: number; y: number; width: number; height: number }) =>
      ipcRenderer.invoke('embedded-browser:set-bounds', { viewId, bounds }),
    setVisible: (viewId: string, visible: boolean) =>
      ipcRenderer.invoke('embedded-browser:set-visible', { viewId, visible }),
    navigate: (viewId: string, url: string) =>
      ipcRenderer.invoke('embedded-browser:navigate', { viewId, url }),
    control: (viewId: string, action: 'back' | 'forward' | 'reload' | 'stop' | 'reload-if-idle') =>
      ipcRenderer.invoke('embedded-browser:control', { viewId, action }),
    destroy: (viewId: string) => ipcRenderer.invoke('embedded-browser:destroy', { viewId }),
    clearData: (viewId: string) => ipcRenderer.invoke('embedded-browser:clear-data', { viewId }),
    onState: (callback: (payload: { viewId: string; state: EmbeddedBrowserState }) => void) => {
      const wrapped = (_event: unknown, payload: { viewId: string; state: EmbeddedBrowserState }) =>
        callback(payload);
      ipcRenderer.on('embedded-browser:state', wrapped);
      return () => {
        ipcRenderer.removeListener('embedded-browser:state', wrapped);
      };
    },
    release: (viewId: string) => ipcRenderer.invoke('embedded-browser:release', { viewId }),
    claim: (viewId: string) => ipcRenderer.invoke('embedded-browser:claim', { viewId }),
    zoom: (viewId: string, direction: 'in' | 'out' | 'reset') =>
      ipcRenderer.invoke('embedded-browser:zoom', { viewId, direction }),
    find: (viewId: string, text: string, options?: { forward?: boolean; findNext?: boolean }) =>
      ipcRenderer.invoke('embedded-browser:find', { viewId, text, ...options }),
    stopFind: (viewId: string) => ipcRenderer.invoke('embedded-browser:stop-find', { viewId }),
    dismissNotice: (viewId: string) =>
      ipcRenderer.invoke('embedded-browser:dismiss-notice', { viewId }),
    showDownload: (viewId: string) =>
      ipcRenderer.invoke('embedded-browser:show-download', { viewId }),
    setBookmark: (viewId: string, bookmarked: boolean) =>
      ipcRenderer.invoke('embedded-browser:bookmark', { viewId, bookmarked }),
    bookmarks: () => ipcRenderer.invoke('embedded-browser:bookmarks'),
    suggest: (query: string) => ipcRenderer.invoke('embedded-browser:suggest', { query }),
    searchEngine: () => ipcRenderer.invoke('embedded-browser:search-engine'),
    onOpened: (callback: (payload: EmbeddedBrowserOpened) => void) => {
      const wrapped = (_event: unknown, payload: EmbeddedBrowserOpened) => callback(payload);
      ipcRenderer.on('embedded-browser:opened', wrapped);
      return () => {
        ipcRenderer.removeListener('embedded-browser:opened', wrapped);
      };
    },
    onTakenOver: (callback: (payload: { viewId: string }) => void) => {
      const wrapped = (_event: unknown, payload: { viewId: string }) => callback(payload);
      ipcRenderer.on('embedded-browser:taken-over', wrapped);
      return () => {
        ipcRenderer.removeListener('embedded-browser:taken-over', wrapped);
      };
    },
    onShortcut: (callback: (payload: EmbeddedBrowserShortcut) => void) => {
      const wrapped = (_event: unknown, payload: EmbeddedBrowserShortcut) => callback(payload);
      ipcRenderer.on('embedded-browser:shortcut', wrapped);
      return () => {
        ipcRenderer.removeListener('embedded-browser:shortcut', wrapped);
      };
    },
  },
  browserImport: {
    status: () => ipcRenderer.invoke('biorouter-browser-import:status'),
    profiles: () => ipcRenderer.invoke('biorouter-browser-import:profiles'),
    sites: (profileId: string) =>
      ipcRenderer.invoke('biorouter-browser-import:sites', { profileId }),
    run: (request: ChromeImportRequest) =>
      ipcRenderer.invoke('biorouter-browser-import:run', request),
    remove: (id: string) => ipcRenderer.invoke('biorouter-browser-import:remove', { id }),
    dismissOffer: () => ipcRenderer.invoke('biorouter-browser-import:dismiss'),
  },
  browserAgent: {
    run: (request: BrowserAgentRequest) => ipcRenderer.invoke('biorouter-browser:agent', request),
    cancel: (requestId: string) =>
      ipcRenderer.invoke('biorouter-browser:agent-cancel', { requestId }),
    onShowTab: (callback: (payload: BrowserAgentShowTab) => void) => {
      const wrapped = (_event: unknown, payload: BrowserAgentShowTab) => callback(payload);
      ipcRenderer.on('biorouter-browser:show-tab', wrapped);
      return () => {
        ipcRenderer.removeListener('biorouter-browser:show-tab', wrapped);
      };
    },
    onCloseTab: (callback: (payload: { sessionId: string; viewId: string }) => void) => {
      const wrapped = (_event: unknown, payload: { sessionId: string; viewId: string }) =>
        callback(payload);
      ipcRenderer.on('biorouter-browser:close-tab', wrapped);
      return () => {
        ipcRenderer.removeListener('biorouter-browser:close-tab', wrapped);
      };
    },
    onActivity: (callback: (payload: BrowserAgentActivity) => void) => {
      const wrapped = (_event: unknown, payload: BrowserAgentActivity) => callback(payload);
      ipcRenderer.on('biorouter-browser:activity', wrapped);
      return () => {
        ipcRenderer.removeListener('biorouter-browser:activity', wrapped);
      };
    },
  },
  openArtifactInBrowser: (payload: { html: string; title?: string; theme?: 'light' | 'dark' }) =>
    ipcRenderer.invoke('open-artifact-in-browser', payload),
  prepareArtifactHtml: (payload: { html: string }) =>
    ipcRenderer.invoke('prepare-artifact-html', payload),
  addRecentDir: (dir: string) => ipcRenderer.invoke('add-recent-dir', dir),
  openBrxtFilePicker: () => ipcRenderer.invoke('brxt:open-file-dialog'),
  validateBrxtBundle: (filePath: string) =>
    ipcRenderer.invoke('brxt:validate-and-read', { filePath }),
  installBrxtBundle: (
    filePath: string,
    extensionName: string,
    registrySource:
      | { registryId: string; sourceUrl?: string; expectedExtension?: string }
      | undefined,
    enrollment: import('./types/brxt').BrxtEnrollment
  ) => ipcRenderer.invoke('brxt:install', { filePath, extensionName, registrySource, enrollment }),
  uninstallBrxtExtension: (extensionName: string) =>
    ipcRenderer.invoke('brxt:uninstall', { extensionName }),
  fetchRegistry: () => ipcRenderer.invoke('registry:fetch'),
  downloadRegistryAsset: (url: string) => ipcRenderer.invoke('registry:download', { url }),
  checkDependencies: (opts?: { force?: boolean; names?: string[] }) =>
    ipcRenderer.invoke('dep:check', opts),
  installDependency: (dep: string) => ipcRenderer.invoke('dep:install', dep),
  dependencyEnvironment: () => ipcRenderer.invoke('dep:environment'),
  cliStatus: () => ipcRenderer.invoke('cli:status'),
  installCli: () => ipcRenderer.invoke('cli:install'),
  launchCli: (workingDir?: string) => ipcRenderer.invoke('cli:launch', workingDir),
  crewCredentials: (action) => ipcRenderer.invoke('crew:credentials', action),
  crewSelectTransferFile: (options) => ipcRenderer.invoke('crew:select-transfer-file', options),
  crewShareDroppedFile: createCrewShareDroppedFile(webUtils, ipcRenderer),
  createCrewAuthentication: (connectionId: string) =>
    ipcRenderer.invoke('crew:authenticate', connectionId),
  createCrewSetupAuthentication: (jobId: string) =>
    ipcRenderer.invoke('crew:authenticate-setup', jobId),
  crewSaveBroker: (expected: { version: string; sha256: string }) =>
    ipcRenderer.invoke('crew:save-broker', expected),
  startAccountSignIn: (account: string, options?: { cols?: number; rows?: number }) =>
    ipcRenderer.invoke('terminal:sign-in', account, options),
  accountSignInLine: (account: string) => ipcRenderer.invoke('terminal:sign-in-line', account),
  createTerminalSession: (options?: { workingDir?: string; cols?: number; rows?: number }) =>
    ipcRenderer.invoke('terminal:create', options),
  writeTerminalSession: (sessionId: string, data: string) =>
    ipcRenderer.invoke('terminal:write', sessionId, data),
  resizeTerminalSession: (sessionId: string, cols: number, rows: number) =>
    ipcRenderer.invoke('terminal:resize', sessionId, cols, rows),
  disposeTerminalSession: (sessionId: string) => ipcRenderer.invoke('terminal:dispose', sessionId),
  onTerminalData: (callback) => {
    const listener = (_event: Electron.IpcRendererEvent, data: TerminalDataEvent) => callback(data);
    ipcRenderer.on('terminal:data', listener);
    return () => ipcRenderer.removeListener('terminal:data', listener);
  },
  onTerminalExit: (callback) => {
    const listener = (_event: Electron.IpcRendererEvent, data: TerminalExitEvent) => callback(data);
    ipcRenderer.on('terminal:exit', listener);
    return () => ipcRenderer.removeListener('terminal:exit', listener);
  },
  onExtensionUpdateEvent: (callback) => {
    // Named, preload-scope wrapper for the same reason the generic `on` above
    // has one: `removeListener` matches by identity, and an inline arrow passed
    // straight to `ipcRenderer.on` can never be handed back to remove it.
    const listener = (
      _event: Electron.IpcRendererEvent,
      data: import('./utils/extensionUpdater').ExtensionUpdateEvent
    ) => callback(data);
    ipcRenderer.on('extension-update-event', listener);
    return () => ipcRenderer.removeListener('extension-update-event', listener);
  },
  listMemoryReview: (cursor) => ipcRenderer.invoke('memory-review:list', cursor),
  actOnMemoryReview: (action, id, scope) =>
    ipcRenderer.invoke('memory-review:act', action, id, scope),
  extensionUpdateInventory: () => ipcRenderer.invoke('extension-update:inventory'),
  checkExtensionUpdates: () => ipcRenderer.invoke('extension-update:check'),
  applyExtensionUpdates: (keys) => ipcRenderer.invoke('extension-update:apply', keys),
  acceptUnpinnedExtensionUpdate: (heldId) =>
    ipcRenderer.invoke('extension-update:accept-unpinned', heldId),

  // Tab tear-off and merge. Append-only, and deliberately thin: every one of
  // these is a pass-through, because the geometry lives in `windowDrag.ts`
  // (main) and `tabTearOff.ts` (renderer) and preload is the wire, not a party.
  tabDragRegisterBands: (bands) => ipcRenderer.send('tab-drag:register-bands', bands),
  tabDragMove: (point) => ipcRenderer.send('tab-drag:move', point),
  tabDragCommit: (request) => ipcRenderer.invoke('tab-drag:commit', request),
  tabDragEnd: () => ipcRenderer.send('tab-drag:end'),
  tabDragAckMerge: (requestId, inserted) =>
    ipcRenderer.send('tab-drag:merge-ack', requestId, inserted),
};

const appConfigAPI: AppConfigAPI = {
  get: (key: string) => config[key],
  getAll: () => config,
};

// Expose the APIs
contextBridge.exposeInMainWorld('electron', electronAPI);
contextBridge.exposeInMainWorld('appConfig', appConfigAPI);

// A new document dictates nothing yet. A reload or a crash recovery while the
// old one was dictating would otherwise leave this window counted as busy by
// the main process, and the update restart would ask about a dictation that is
// gone (`utils/dictationBusy.ts`).
ipcRenderer.send('dictation:busy', false);
// Nor is it recording. A `recording` report left by the old document would keep the indicator
// on screen and make main read a dictation as running, so every fn press would start nothing.
const idleDictation: DictationActivityReport = { activity: 'idle', level: 0 };
ipcRenderer.send('dictation:indicator', idleDictation);

// Type declaration for TypeScript
declare global {
  interface Window {
    electron: ElectronAPI;
    appConfig: AppConfigAPI;
  }
}
