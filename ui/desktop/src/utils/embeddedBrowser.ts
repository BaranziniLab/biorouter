import {
  app,
  BrowserWindow,
  dialog,
  WebContentsView,
  session,
  shell,
  type Session,
  type WebContents,
  type WebContentsViewConstructorOptions,
} from 'electron';
import log from 'electron-log';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { DICTATION_INPUT_TYPES } from './dictationFieldTypes';
import {
  isAllowedEmbeddedRequestUrl,
  isAuthenticationNavigation,
  isPdfViewerResourceUrl,
} from './embeddedBrowserPolicy';
import { startEmbeddedBrowserProxy, stopEmbeddedBrowserProxy } from './embeddedBrowserProxy';
import { validateExternalBrowserTarget } from './externalBrowserNavigation';
import { isNavigableEmbeddedUrl } from './permissionPolicy';
import {
  isManagedAppNavigation,
  managedAppLaunchUrl,
  managedAppPreviewScope,
  type ManagedAppPreviewBackend,
} from './managedAppPreviewPolicy';
import { managedAppSession, type ManagedAppPreviewSession } from './managedAppPreviewSession';
import { launchPrivateModel } from './appLaunchLink';
import { panelBench } from './panelBench';
import { WATCH_PROTECTED_FRAMES } from '../browser/agent/protectedField';
import { attachPageContextMenu } from '../browser/pageContextMenu';
import { PREVIEW_ACTIVITY_IDLE, PREVIEW_ACTIVITY_INSTALL } from './previewActivity';
import {
  canonicalHost,
  decideLocalRequest,
  defaultPort,
  isReservedLocalPort,
  literalHostClass,
  resolveHostClass,
  wasRecentlyRefused,
} from '../browser/localNetwork';
import { acceptLanguages, chromeUserAgent } from '../browser/userAgent';
import {
  completedDownloadPath,
  handleAgentDownload,
  handlePersonDownload,
} from '../browser/downloads';
import { createBrowserStore, type BrowserStore } from '../browser/store';
import {
  createBrowserPreferences,
  type BrowserPreferences,
  type BrowserPreferencesStore,
} from '../browser/preferences';
import type { SearchEngine } from '../browser/addressBar';
import { matches, matchesChord, type KeyPress } from '../shortcuts/match';
import { ANSWERED_THERE, pageCommand } from '../shortcuts/pageCommand';
import { systemFromPlatform } from '../shortcuts/platform';
import { shortcut, type CommandId } from '../shortcuts/registry';
import type {
  EmbeddedBrowserBookmark,
  EmbeddedBrowserDownload,
  EmbeddedBrowserFind,
  EmbeddedBrowserNotice,
  EmbeddedBrowserShortcut,
  EmbeddedBrowserState,
  EmbeddedBrowserSuggestion,
} from '../browser/types';

export type { EmbeddedBrowserState } from '../browser/types';

/**
 * The Biorouter Browser: a real, interactive browser inside the artifact panel
 * (`docs/desktop-ui/built-in-browser.md`, decisions BB-01 to BB-08).
 *
 * **Why a `WebContentsView` and not an `<iframe>`.** Half of the sites this
 * audience actually opens refuse to be framed — `google.com`, PubMed, NCBI
 * Gene, ClinicalTrials.gov and Nature all send `X-Frame-Options` or
 * `frame-ancestors`, while `ucsf.edu` does not. An iframe implementation
 * therefore demos perfectly and fails on the destinations that matter. It is
 * also unfixable by stripping those headers: a cross-site frame is a
 * third-party context where `SameSite=Lax` cookies are not sent, so the page
 * would render logged-out and half-broken, and clickjacking protection would be
 * gone for nothing. A `WebContentsView` is a top-level browsing context, so
 * those headers do not apply and the page behaves exactly as it does in Chrome
 * — clicking, typing, scrolling, JS and ordinary site cookies all work.
 *
 * **One registry of tabs, owned here (BB-01).** A tab is a main process object keyed by its
 * window and a view id. The panel's live page is a viewport onto one: `create` attaches to the
 * tab when it exists, `release` hides it when the panel shows something else, and only `destroy`
 * (the panel tab closed, the panel unmounted, the window gone) ends it. Switching panel tabs used
 * to destroy the page and lose its history; now a tab keeps its page, its scroll position and its
 * back and forward list. A page can open a tab before any component exists (`target=_blank`), so
 * main creates it and asks the renderer to show it.
 *
 * **What it costs.** A native view paints above the DOM. It does not respect
 * stacking, scrolling, border radius or modals, so the renderer must tell us
 * where it goes and hide it whenever something needs to sit on top. That bill
 * is the price of the paragraph above, and it is paid in `setBounds`/`setVisible`.
 */

/**
 * A partition of its own — **never** the app's `persist:biorouter`.
 *
 * Sharing the app's partition would put arbitrary third-party cookies, storage
 * and service workers in the same jar as BioRouter's own origin, and would let
 * an embedded page reach the daemon's session. The name is kept from the first
 * version so that sites people signed in to stay signed in (BB-01).
 */
const EMBEDDED_PARTITION = 'persist:biorouter-embedded-browser';

export type EmbeddedBrowserBounds = { x: number; y: number; width: number; height: number };

/**
 * A page's state as the panel draws it (context.md 4.1): what the model may read is main's
 * answer, shown there and never decided there. `answer` is under the chat's current provider.
 * `local` is true for a page on this computer or its network, and for an application whose own
 * agent may run on a private model, which a public model can never be allowed to read.
 */
export type PanelPageState = EmbeddedBrowserState & {
  site: string | null;
  answer: 'yes' | 'no' | null;
  local: boolean;
};

/**
 * What the main process knows about one web contents of the browser partition: a tab or a
 * popup window. The local network rule (BB-06) and the popup rule (BB-04) read it.
 */
type ContentsRecord = {
  /** A main frame load the person started (address field, chat link, toolbar) is in flight. */
  personNavigation: boolean;
  /** The host of the committed page when it was admitted as a local page. */
  localPageHost: string | null;
  /** `host|port` keys admitted as local for main frame loads since the last commit. */
  admittedLocal: Set<string>;
  /** When the person last pressed a key, clicked or touched this page. */
  lastUserInputAt: number;
  /** The tab whose bar reports for this contents (a popup reports to its opener's tab). */
  entry: Entry | null;
};

type Entry = {
  view: WebContentsView;
  window: BrowserWindow;
  viewId: string;
  visible: boolean;
  bounds: EmbeddedBrowserBounds;
  revision: number;
  dictationToken: string | null;
  dictationCommit: Promise<boolean> | null;
  onState: (state: EmbeddedBrowserState) => void;
  managed?: ManagedAppPreviewSession;
  releaseManagedView?: () => void;
  record: ContentsRecord;
  error: string | null;
  errorOffersExternal: boolean;
  notice: EmbeddedBrowserNotice | null;
  download: EmbeddedBrowserDownload | null;
  find: EmbeddedBrowserFind | null;
  /** A tab a page opened waits this long for the panel to claim it, then closes. */
  claimTimer: ReturnType<typeof setTimeout> | null;
  noticedPermissions: Set<string>;
  /**
   * The chat whose agent opened this page, or whose agent's operation opened the page that
   * opened it. Driving no longer asks it (context.md 4.1): `chat` and `agentMayUse` decide.
   */
  agentSession: string | null;
  /**
   * Whose panel holds the page (context.md 4.1): set by `bind`, from the renderer's panel. `null`
   * before the chat has an id. An agent tab knows its chat from the start.
   */
  chat: string | null;
  /** The panel tab whose CURRENT place this page is (`p-4`), else null: only in a tab's history. */
  panelTab: string | null;
  /** The person hid the tab from the agent (context.md 4.3); copied from the opener until `bind`. */
  hidden: boolean;
  /** Who opened the page: the agent's own tab is open to a public model without an answer (4.2). */
  openedBy: PageOwner;
  /**
   * A Biorouter application's own agent works with a private model: `true`, `false`, or `null`
   * when the launch answer did not say (the stricter side each way, 4.6). Unused for a website.
   */
  appPrivateModel: boolean | null;
  /**
   * Answers the person gave before the chat had an id, with the provider the line named; they go to
   * the chat on `bind`.
   */
  pendingAnswers: Map<string, { answer: SiteAnswer; provider: string | null }>;
  /** Agent operations running on this page: a visit made meanwhile is not the person's history. */
  agentOps: number;
  /** While an agent operation dispatches input, input events are the agent's, not the person's. */
  agentInputDepth: number;
  /** When the person (not the agent) last pressed a key, clicked or touched this page. */
  personInputAt: number;
  /** BB-05: how a download this tab starts during an agent operation is handled. */
  agentDownload: AgentDownloadRoute | null;
  /**
   * L3: the tab is going back from the blank error page a refused navigation committed, so the
   * person keeps the page they were on; the refused entry is dropped once that page is back.
   */
  leavingRefusal: boolean;
  /** L3: the tab shows only the error page of a refused navigation, so the bar shows nothing. */
  blankRefusal: boolean;
};

/**
 * Set by the agent driver for the length of one operation on an agent tab (BB-05): a download
 * that starts then is the agent's. `dir` is set only under the act grant; with only the observe
 * grant the download is cancelled and `onDone` says why.
 */
export type AgentDownloadRoute = {
  dir: string | null;
  onDone: (download: AgentDownloadReport) => void;
};

export type AgentDownloadReport = {
  state: 'completed' | 'cancelled' | 'interrupted' | 'progressing';
  filename: string;
  bytes: number;
  mime: string;
  origin: string;
  path?: string;
  reason?: string;
};

const views = new Map<string, Entry>();
const records = new Map<number, ContentsRecord>();
const MAX_PAGE_TITLE_CHARS = 512;
const MAX_PAGE_URL_CHARS = 8 * 1024;
const MAX_PAGE_ERROR_CHARS = 1024;
/** Chromium's transient user activation lasts five seconds; a popup needs one (BB-04). */
const USER_GESTURE_WINDOW_MS = 5_000;
const CLAIM_TIMEOUT_MS = 30_000;
const ZOOM_FACTORS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];
let hardenedSession: Session | null = null;
let embeddedNetworkReady: Promise<void> | null = null;
let proxyTeardownRegistered = false;
let pageTabSequence = 0;
let store: BrowserStore | null = null;
let preferences: BrowserPreferencesStore | null = null;
const registeredOwnerTeardown = new WeakSet<BrowserWindow>();

function viewKey(window: BrowserWindow, viewId: string): string {
  return `${window.webContents.id}:${viewId}`;
}

function entryFor(window: BrowserWindow, viewId: string): Entry | undefined {
  return views.get(viewKey(window, viewId));
}

// ---------------------------------------------------------------------------------------------
// What a chat's agent may use (context.md 4.1). One rule, asked before every read, picture,
// snapshot and act and again before anything taken from a page is handed back. `tier` and
// `provider` are the daemon's, copied from its frame by the window's own renderer.
// ---------------------------------------------------------------------------------------------

export type PageOwner = 'person' | 'agent';
export type SiteAnswer = 'yes' | 'no';
export type AgentUse = 'yes' | 'hidden' | 'ask' | 'declined' | 'local' | 'gone';
export type AgentTier = 'private' | 'public';

/** What the rule reads about one page. Pure data, so the rule is one table to test. */
export type AgentUseFacts = {
  chat: string | null;
  panelTab: string | null;
  /** The page has a document (not dropped, not ended). */
  loaded: boolean;
  hidden: boolean;
  openedBy: PageOwner;
  /** On this computer or its network (`record.localPageHost`). */
  local: boolean;
  /** A Biorouter application, and what its launch said about its own model. */
  app: boolean;
  appPrivateModel: boolean | null;
};

/**
 * The one rule (context.md 4.1), in its order: gone, hidden, local, declined, ask, yes. With a
 * private model every bound, loaded page that is not hidden is open; with a public model a page
 * needs the site's `yes` in this chat, unless the agent opened it.
 */
export function decideAgentUse(
  facts: AgentUseFacts,
  sessionId: string,
  tier: AgentTier,
  answer: SiteAnswer | null
): AgentUse {
  if (facts.chat !== sessionId || facts.panelTab === null || !facts.loaded) return 'gone';
  if (facts.hidden) return 'hidden';
  if (tier === 'public') {
    // Unknown is the stricter side: an application that did not say runs on a private model.
    if (facts.local || (facts.app && facts.appPrivateModel !== false)) return 'local';
    if (answer === 'no') return 'declined';
    if (answer !== 'yes' && facts.openedBy !== 'agent') return 'ask';
  }
  return 'yes';
}

/** A site, as the person is asked about it: the host without `www.`; `app:<id>` for an application. */
export function siteOfUrl(url: string): string | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
  const host = canonicalHost(parsed.hostname);
  if (!host) return null;
  return host.startsWith('www.') ? host.slice(4) : host;
}

/**
 * The person's answers per chat, under the provider they were given for (context.md 4.1). In
 * memory only: nothing of this is written to disk. A private frame or a frame naming another
 * provider empties a chat's answers, so a move to another provider asks again by itself.
 */
export class SiteAnswerBook {
  private readonly chats = new Map<
    string,
    { provider: string | null; sites: Map<string, SiteAnswer> }
  >();

  /**
   * The daemon spoke for `sessionId` with this tier and provider. True when the chat's answers
   * or their stamp changed, so the chat's pages are sent again and the line comes back.
   */
  noteFrame(sessionId: string, tier: AgentTier, provider: string): boolean {
    const chat = this.chats.get(sessionId);
    if (!chat) {
      this.chats.set(sessionId, { provider, sites: new Map() });
      return false;
    }
    if (tier === 'private') {
      const changed = chat.sites.size > 0 || chat.provider !== provider;
      chat.sites.clear();
      chat.provider = provider;
      return changed;
    }
    if (chat.provider === null) {
      // Only a "no" is kept without a provider (`record`): it stays a no for the one that speaks.
      chat.provider = provider;
      return false;
    }
    if (chat.provider === provider) return false;
    // Another provider: its answers start empty, and the stamp moved, so the line comes back.
    chat.provider = provider;
    chat.sites.clear();
    return true;
  }

  answer(sessionId: string, site: string | null): SiteAnswer | null {
    if (!site) return null;
    return this.chats.get(sessionId)?.sites.get(site) ?? null;
  }

  /**
   * `provider` is the one the line named, and the answer is for that one and no other: the chat's
   * answers for another provider go first, and a frame of another provider will not adopt this
   * one. A yes that names nobody is not recorded.
   */
  record(sessionId: string, site: string, answer: SiteAnswer, provider: string | null): void {
    if (provider === null && answer === 'yes') return;
    let chat = this.chats.get(sessionId);
    if (!chat) {
      chat = { provider, sites: new Map() };
      this.chats.set(sessionId, chat);
    } else if (provider !== null && chat.provider !== provider) {
      chat.sites.clear();
      chat.provider = provider;
    }
    chat.sites.set(site, answer);
  }

  /**
   * The person moved the chat to `provider` in the window. Answers for another one go at once, so
   * moving away and back asks again although the daemon never spoke in between. This never adds an
   * answer. True when some went.
   */
  movedTo(sessionId: string, provider: string): boolean {
    const chat = this.chats.get(sessionId);
    if (!chat || chat.provider === provider) return false;
    const changed = chat.sites.size > 0;
    chat.provider = provider;
    chat.sites.clear();
    return changed;
  }

  forget(sessionId: string): void {
    this.chats.delete(sessionId);
  }

  clear(): void {
    this.chats.clear();
  }
}

const siteAnswers = new SiteAnswerBook();

/**
 * The size a page view takes before its first load: the rectangle the panel last reported in
 * that window, else 540 by 800. A hidden view never takes a new size, and one loaded at 0 by 0
 * can never be pictured (context.md 3.6).
 */
const lastPanelRects = new Map<number, EmbeddedBrowserBounds>();
const DEFAULT_PAGE_SIZE = { width: 540, height: 800 };

function initialBounds(window: BrowserWindow): EmbeddedBrowserBounds {
  const last = window.isDestroyed() ? undefined : lastPanelRects.get(window.webContents.id);
  return last ? { ...last } : { x: 0, y: 0, ...DEFAULT_PAGE_SIZE };
}

/** The browser's own state folder (history, bookmarks, settings, the import manifest). */
export function browserStateDir(): string | null {
  try {
    return path.join(app.getPath('userData'), 'biorouter-browser');
  } catch {
    return null;
  }
}

function browserStore(): BrowserStore {
  if (!store) {
    const dir = browserStateDir();
    // Without a user data folder (a unit test's stand in for Electron) the store lives in memory.
    store = createBrowserStore(dir ?? '', { persist: dir !== null });
    app.once('before-quit', () => store?.flush());
  }
  return store;
}

function browserPreferences(): BrowserPreferencesStore {
  if (!preferences) preferences = createBrowserPreferences(browserStateDir());
  return preferences;
}

function sessionLanguages(): string {
  return (
    browserPreferences().get().acceptLanguages ??
    acceptLanguages(app.getPreferredSystemLanguages?.() ?? [])
  );
}

/** The search engine the address field uses (BB-22: Chrome's, once imported). */
export function embeddedBrowserSearchEngine(): SearchEngine | null {
  return browserPreferences().get().searchEngine ?? null;
}

/**
 * What the Chrome import writes into (BB-22): the browser profile's cookie jar, the store and the
 * settings. The jar is the hardened partition's own; nothing here touches the app's sessions.
 */
export function embeddedBrowserImportTargets() {
  return {
    stateDir: browserStateDir(),
    store: browserStore(),
    preferences: browserPreferences(),
    // Resolved at use: reading the import's status (Settings, the first use card) must not
    // create the partition or start its proxy.
    cookies: {
      set: (details: Electron.CookiesSetDetails) => embeddedSession().cookies.set(details),
      remove: (url: string, name: string) => embeddedSession().cookies.remove(url, name),
    },
    /** New languages apply to the next request; a new default zoom to the next page opened. */
    onPreferencesChanged: (_next: BrowserPreferences) => {
      hardenedSession?.setUserAgent(
        chromeUserAgent(process.platform, process.versions.chrome ?? ''),
        sessionLanguages()
      );
    },
  };
}

function newRecord(entry: Entry | null, inherit?: ContentsRecord | null): ContentsRecord {
  return {
    personNavigation: false,
    localPageHost: inherit?.localPageHost ?? null,
    admittedLocal: new Set(),
    lastUserInputAt: 0,
    entry,
  };
}

function prepareEmbeddedNetwork(embedded: Session): Promise<void> {
  if (embeddedNetworkReady) return embeddedNetworkReady;
  const operation = startEmbeddedBrowserProxy().then(async (port) => {
    await embedded.setProxy({
      proxyRules: `socks5://127.0.0.1:${port}`,
      // Chromium bypasses proxies for loopback unless this subtracts the
      // implicit bypass list. The proxy itself is the component that rejects
      // loopback/private targets after resolving and pins the public IP socket.
      proxyBypassRules: '<-loopback>',
    });
  });
  embeddedNetworkReady = operation;
  void operation.catch(() => {
    if (embeddedNetworkReady === operation) embeddedNetworkReady = null;
    void stopEmbeddedBrowserProxy();
  });
  if (!proxyTeardownRegistered) {
    proxyTeardownRegistered = true;
    app.once('before-quit', () => {
      void stopEmbeddedBrowserProxy();
    });
  }
  return operation;
}

/** What a denied permission is called in the note under the bar. */
const PERMISSION_WORDS: Record<string, string> = {
  geolocation: 'your location',
  media: 'your camera or microphone',
  notifications: 'to show notifications',
  midi: 'MIDI devices',
  midiSysex: 'MIDI devices',
  'display-capture': 'to capture your screen',
  'window-management': 'to manage your windows',
  'idle-detection': 'to know when you are idle',
  'storage-access': 'access to its storage in other sites',
  'top-level-storage-access': 'access to its storage in other sites',
  'speaker-selection': 'your speakers',
  hid: 'a device',
  serial: 'a device',
  usb: 'a device',
};

function noticeDeniedPermission(contents: WebContents, permission: string, externalUrl?: string) {
  const entry = records.get(contents.id)?.entry;
  if (!entry || entry.managed) return;
  if (permission === 'openExternal') {
    // A link to another app (`mailto:`, `zoommtg:`). The browser never launches apps.
    let scheme = '';
    try {
      if (externalUrl) scheme = new URL(externalUrl).protocol.replace(/:$/, '');
    } catch {
      scheme = '';
    }
    setNotice(entry, {
      kind: 'external-app',
      text: scheme
        ? `This page tried to open a ${scheme} link in another app. The Biorouter Browser does not open other apps.`
        : 'This page tried to open another app. The Biorouter Browser does not open other apps.',
    });
    return;
  }
  const words = PERMISSION_WORDS[permission];
  if (!words || entry.noticedPermissions.has(permission)) return;
  entry.noticedPermissions.add(permission);
  setNotice(entry, {
    kind: 'permission',
    text: `This site asked for ${words}. The Biorouter Browser does not grant it.`,
    action: { label: 'Open in default browser', kind: 'open-external', url: currentUrl(entry) },
  });
}

/**
 * Locks down the embedded partition.
 *
 * ⚠ **This is the single most important function in this file, and the reason
 * it exists at all.** A permission handler installed on `session.defaultSession`
 * — which is where the app installs its own — **does not cover a partitioned
 * session, and an unhandled session grants by default.** Measured with two
 * views side by side: the one whose partition had no handler returned
 * `granted` for `Notification.requestPermission()` and allowed geolocation,
 * while the app's handler was never called once.
 *
 * So an embedded browser that simply inherited the app's setup would silently
 * auto-grant notifications, geolocation, clipboard-read, media and
 * display-capture to every site the user visited.
 *
 * Both handlers are needed: `setPermissionRequestHandler` covers asynchronous
 * prompts, `setPermissionCheckHandler` covers the synchronous checks behind
 * `navigator.permissions.query` and device enumeration. The one permission
 * granted is `clipboard-sanitized-write`, so a page's Copy button works (BB-08).
 */
function embeddedSession(): Session {
  if (hardenedSession) return hardenedSession;

  const embedded = session.fromPartition(EMBEDDED_PARTITION);

  // BB-07: the plain Chrome user agent for the bundled Chromium, never `Electron/…`.
  embedded.setUserAgent(
    chromeUserAgent(process.platform, process.versions.chrome ?? ''),
    sessionLanguages()
  );

  embedded.setPermissionRequestHandler((contents, permission, callback, details) => {
    if (permission === 'clipboard-sanitized-write') {
      callback(true);
      return;
    }
    log.info('[EmbeddedBrowser] denied permission request:', permission);
    callback(false);
    if (contents) {
      noticeDeniedPermission(
        contents,
        permission,
        (details as { externalURL?: string } | undefined)?.externalURL
      );
    }
  });
  embedded.setPermissionCheckHandler((_contents, permission) => {
    if (permission === 'clipboard-sanitized-write') return true;
    // ⚠ No note from a check: Chromium checks media, geolocation and window management on
    // every page load (measured on Electron 39.8.10), so a check is not a site asking. A denied
    // `getCurrentPosition` is answered from the check alone and so gets no note either.
    log.info('[EmbeddedBrowser] denied permission check:', permission);
    return false;
  });
  // WebUSB / Serial / HID.
  embedded.setDevicePermissionHandler(() => false);
  // `getDisplayMedia`. Returning an empty object denies without a prompt.
  embedded.setDisplayMediaRequestHandler((_request, callback) => callback({}));

  // The embedded page must never reach the daemon. It listens on loopback under
  // a per-launch secret, and a site that could talk to it would own the agent's
  // tools. `file:` is blocked for the same class of reason. Hostname requests
  // are routed through the pinned-IP proxy configured below; this hook covers
  // schemes that could otherwise avoid that network boundary, and decides which
  // local destinations a request may reach (BB-06, `browser/localNetwork.ts`).
  embedded.webRequest.onBeforeRequest({ urls: ['<all_urls>'] }, (details, callback) => {
    if (isPdfViewerResourceUrl(details.url)) {
      callback({});
      return;
    }
    if (!isAllowedEmbeddedRequestUrl(details.url)) {
      callback({ cancel: true });
      return;
    }
    let url: URL;
    try {
      url = new URL(details.url);
    } catch {
      callback({ cancel: true });
      return;
    }
    const contentsId = details.webContents?.id;
    const record = contentsId === undefined ? undefined : records.get(contentsId);
    const mainFrame = details.resourceType === 'mainFrame';
    let requesterHost: string | null = null;
    if (!mainFrame && details.resourceType !== 'subFrame') {
      try {
        const frameUrl = details.frame?.url;
        if (frameUrl && /^(https?|wss?):/.test(frameUrl)) {
          requesterHost = canonicalHost(new URL(frameUrl).hostname);
        }
      } catch {
        requesterHost = null;
      }
    }
    void decideLocalRequest(
      {
        url,
        person: Boolean(mainFrame && record?.personNavigation),
        localPageHost: record?.localPageHost ?? null,
        requesterHost,
      },
      resolveHostClass
    ).then(
      (verdict) => {
        if (verdict.allow) {
          if (mainFrame && record && verdict.cls && verdict.cls !== 'public') {
            record.admittedLocal.add(`${canonicalHost(url.hostname)}|${defaultPort(url)}`);
          }
          callback({});
          return;
        }
        log.info('[EmbeddedBrowser] refused a local destination:', verdict.reason);
        if (mainFrame && record?.entry) noticeLocalRefusal(record.entry, url, verdict.reason);
        callback({ cancel: true });
      },
      () => callback({ cancel: true })
    );
  });

  // BB-05: a download the person starts goes through the save dialog. One no tab owns (a
  // service worker, a page already gone) has nobody to ask, so it is cancelled.
  embedded.on('will-download', (event, item, contents) => {
    const entry = contents ? records.get(contents.id)?.entry : undefined;
    if (!entry || entry.window.isDestroyed()) {
      event.preventDefault();
      log.info('[EmbeddedBrowser] cancelled a download no tab owns');
      return;
    }
    if (entry.agentDownload) {
      handleAgentDownload(item, entry.agentDownload.dir, entry.agentDownload.onDone);
      return;
    }
    handlePersonDownload(item, (state) => {
      entry.download = state;
      pushState(entry);
    });
  });

  hardenedSession = embedded;
  void prepareEmbeddedNetwork(embedded);
  return embedded;
}

async function confirmPublicExternalNavigation(
  window: BrowserWindow,
  candidate: string,
  authentication: boolean,
  isCurrent: () => boolean
): Promise<boolean> {
  try {
    const validated = await validateExternalBrowserTarget(candidate);
    if (!isCurrent() || window.isDestroyed()) return false;
    const result = await dialog.showMessageBox(window, {
      type: 'question',
      buttons: ['Cancel', 'Open in browser'],
      defaultId: 0,
      cancelId: 0,
      noLink: true,
      message: authentication
        ? 'Open this sign-in page in your browser?'
        : 'Open this website in your browser?',
      detail: `Destination hostname: ${validated.hostname}\n\n${validated.href}`,
    });
    if (result.response !== 1 || !isCurrent()) return false;

    // The system browser performs its own DNS lookup, so an IP cannot be pinned
    // across this handoff. Revalidate, keep the confirmation tied to the exact
    // hostname, and require another prompt for every different destination.
    const revalidated = await validateExternalBrowserTarget(validated.href);
    if (
      revalidated.href !== validated.href ||
      revalidated.hostname !== validated.hostname ||
      !isCurrent()
    ) {
      return false;
    }
    await shell.openExternal(revalidated.href);
    return true;
  } catch {
    log.warn('[EmbeddedBrowser] refused external navigation');
    return false;
  }
}

export async function openExternalBrowserNavigation(
  window: BrowserWindow,
  candidate: string
): Promise<boolean> {
  return confirmPublicExternalNavigation(
    window,
    candidate,
    isAuthenticationNavigation(candidate),
    () => !window.isDestroyed()
  );
}

function sourceRevision(entry: Entry): string {
  return `${entry.view.webContents.id}:${entry.revision}`;
}

/**
 * The page's address as it is shown outside the view. A managed app's launch
 * token is left out: the preview briefly commits the daemon's answer to the
 * launch link (`/apps/<id>/?t=…`) before it moves on to the app, and although
 * the token is spent by then, it has no business in the toolbar or in what the
 * agent is shown.
 */
function shownUrl(entry: Entry, url: string): string {
  if (!entry.managed) return url;
  try {
    const parsed = new URL(url);
    if (!parsed.searchParams.has('t')) return url;
    parsed.searchParams.delete('t');
    return parsed.href;
  } catch {
    return url;
  }
}

function currentUrl(entry: Entry): string {
  return entry.view.webContents.isDestroyed() ? '' : entry.view.webContents.getURL();
}

/** The site the person is asked about for this page; an application's is `app:<id>`. */
function siteOfEntry(entry: Entry): string | null {
  if (entry.managed) return `app:${entry.managed.scope.appId}`;
  if (entry.view.webContents.isDestroyed() || entry.blankRefusal) return null;
  return siteOfUrl(entry.view.webContents.getURL());
}

function entryLoaded(entry: Entry): boolean {
  const contents = entry.view.webContents;
  if (contents.isDestroyed() || contents.isCrashed()) return false;
  const url = contents.getURL();
  return url !== '' && url !== 'about:blank';
}

function agentUseFactsOf(entry: Entry): AgentUseFacts {
  return {
    chat: entry.chat,
    panelTab: entry.panelTab,
    loaded: entryLoaded(entry),
    hidden: entry.hidden,
    openedBy: entry.openedBy,
    local: entry.record.localPageHost !== null,
    app: Boolean(entry.managed),
    appPrivateModel: entry.appPrivateModel,
  };
}

/** The one rule for one page of this main process (context.md 4.1). */
function agentMayUseEntry(
  entry: Entry,
  sessionId: string,
  tier: AgentTier,
  provider: string
): AgentUse {
  siteAnswersHeard(sessionId, tier, provider);
  return decideAgentUse(
    agentUseFactsOf(entry),
    sessionId,
    tier,
    siteAnswers.answer(sessionId, siteOfEntry(entry))
  );
}

/**
 * The daemon spoke for a chat (a panel or a browser frame). When that empties the chat's answers
 * or moves its stamp, the chat's pages are sent again, so the line above each comes back.
 */
export function siteAnswersHeard(sessionId: string, tier: AgentTier, provider: string): void {
  if (!siteAnswers.noteFrame(sessionId, tier, provider)) return;
  for (const entry of views.values()) {
    if (entry.chat === sessionId) pushState(entry);
  }
}

/** The person gave the chat another model in the window: answers for another provider go. */
export function chatMovedToProvider(sessionId: string, provider: string): void {
  if (!siteAnswers.movedTo(sessionId, provider)) return;
  for (const entry of views.values()) {
    if (entry.chat === sessionId) pushState(entry);
  }
}

/** A chat was deleted: its answers go. */
export function forgetChatSiteAnswers(sessionId: string): void {
  siteAnswers.forget(sessionId);
  for (const entry of views.values()) {
    if (entry.chat === sessionId) pushState(entry);
  }
}

/** The page's own answer for the bar: under the chat's current stamp, or one given before the chat had an id. */
function answerOfEntry(entry: Entry): SiteAnswer | null {
  const site = siteOfEntry(entry);
  if (!site) return null;
  if (entry.chat === null) return entry.pendingAnswers.get(site)?.answer ?? null;
  return siteAnswers.answer(entry.chat, site);
}

function readState(entry: Entry): PanelPageState {
  const contents = entry.view.webContents;
  const url = contents.getURL();
  return {
    site: siteOfEntry(entry),
    answer: answerOfEntry(entry),
    local:
      entry.record.localPageHost !== null ||
      Boolean(entry.managed && entry.appPrivateModel !== false),
    url: entry.blankRefusal ? '' : shownUrl(entry, url).slice(0, MAX_PAGE_URL_CHARS),
    title: contents.getTitle().slice(0, MAX_PAGE_TITLE_CHARS),
    managedApp: Boolean(entry.managed),
    sourceRevision: sourceRevision(entry),
    canGoBack: contents.navigationHistory.canGoBack(),
    canGoForward: contents.navigationHistory.canGoForward(),
    isLoading: contents.isLoading(),
    error: entry.error?.slice(0, MAX_PAGE_ERROR_CHARS) ?? null,
    errorOffersExternal: entry.errorOffersExternal,
    notice: entry.notice,
    download: entry.download,
    isLocal: entry.record.localPageHost !== null,
    zoomFactor: entry.managed ? 1 : contents.getZoomFactor(),
    bookmarked: entry.managed ? false : browserStore().isBookmarked(url),
    find: entry.find,
  };
}

function pushState(entry: Entry): void {
  if (!entry.view.webContents.isDestroyed()) entry.onState(readState(entry));
}

function setNotice(entry: Entry, notice: EmbeddedBrowserNotice | null): void {
  entry.notice = notice;
  pushState(entry);
}

/**
 * L3: a refused navigation commits Chromium's blank error page at the refused address. Go back
 * to the page the person was on, which keeps the refusal's note, and drop the refused entry once
 * it is behind; with no page to go back to, the bar shows nothing rather than an address that did
 * not load.
 */
function leaveRefusedPage(entry: Entry): void {
  const contents = entry.view.webContents;
  if (contents.isDestroyed()) return;
  if (contents.navigationHistory.canGoBack()) {
    entry.leavingRefusal = true;
    contents.navigationHistory.goBack();
    return;
  }
  entry.blankRefusal = true;
  pushState(entry);
}

/** {@link leaveRefusedPage}, not from inside the event that reports the failure. */
function leaveRefusedPageSoon(entry: Entry): void {
  setTimeout(() => {
    if (!entry.view.webContents.isDestroyed()) leaveRefusedPage(entry);
  }, 0);
}

function dropRefusedEntry(entry: Entry): void {
  entry.leavingRefusal = false;
  const history = entry.view.webContents.navigationHistory;
  const forward = history.getActiveIndex() + 1;
  if (forward < history.length()) history.removeEntryAtIndex(forward);
}

function noticeLocalRefusal(entry: Entry, url: URL, reason: 'reserved' | 'local'): void {
  const where = url.port ? `${url.hostname}:${url.port}` : url.hostname;
  if (reason === 'reserved') {
    setNotice(entry, {
      kind: 'local-reserved',
      text: `${where} belongs to Biorouter itself, so the browser does not open it.`,
    });
    return;
  }
  setNotice(entry, {
    kind: 'local-blocked',
    text: `This page tried to open a local address, ${where}. Pages can't open local addresses on their own.`,
    action: { label: 'Open it', kind: 'open-here', url: url.href },
  });
}

function sendToOwner(entry: Entry, channel: string, payload: unknown): void {
  const owner = entry.window.webContents;
  if (!entry.window.isDestroyed() && !owner.isDestroyed()) owner.send(channel, payload);
}

type PageShortcut = EmbeddedBrowserShortcut extends infer Sent
  ? Sent extends { viewId: string }
    ? Omit<Sent, 'viewId'>
    : never
  : never;

function sendShortcut(entry: Entry, shortcut: PageShortcut): void {
  if (shortcut.action !== 'close-tab' && !entry.window.isDestroyed()) {
    // What the key acts on lives in the renderer, which must hold focus first.
    entry.window.webContents.focus();
  }
  sendToOwner(entry, 'embedded-browser:shortcut', { viewId: entry.viewId, ...shortcut });
}

const SYSTEM = systemFromPlatform(process.platform);

/** Electron's report of a key, as the app's own listeners read one. A repeat reads as a press. */
const keyPressOf = (input: Electron.Input): KeyPress => ({
  key: input.key,
  code: input.code,
  metaKey: input.meta,
  ctrlKey: input.control,
  altKey: input.alt,
  shiftKey: input.shift,
  isComposing: input.isComposing,
});

const hasModifier = (press: KeyPress) => press.metaKey || press.ctrlKey || press.altKey;

/**
 * The app's command for a key pressed in a web page, when the app's page is the one to answer it
 * (⌃Tab, the numbers, F6). The menu's own keys reach it from here as they are. Two stay with the
 * web page: F2 edits a cell in a spreadsheet, and ⌘U underlines.
 */
export function appCommandOf(press: KeyPress, system = SYSTEM): CommandId | null {
  const id = pageCommand(press, { system, surface: 'desktop', inTerminal: false, inText: true });
  if (!id || ANSWERED_THERE.has(id) || id === 'files.attach') return null;
  return id === 'chat.rename' && !hasModifier(press) ? null : id;
}

/** A key that writes in a page or submits it; Space and the arrows only scroll one. */
export function typesIntoPage(
  input: Pick<Electron.Input, 'key' | 'meta' | 'control' | 'alt'>
): boolean {
  if (input.meta || input.control || input.alt) return false;
  return input.key === 'Enter' || (input.key !== ' ' && [...input.key].length === 1);
}

/**
 * The person typed in a tab the agent opened: it is theirs from now on (context.md 4.2), so a
 * public model is asked about for its sites like in any other tab of theirs. The panel's own record
 * of the tab follows, and binds the page again as the person's.
 */
function takenOver(entry: Entry): void {
  if (entry.openedBy !== 'agent') return;
  entry.openedBy = 'person';
  sendToOwner(entry, 'embedded-browser:taken-over', { viewId: entry.viewId });
  pushState(entry);
}

/**
 * The person's own press in a page the agent opened sends it to another site. The agent chose the
 * site its tab was on, not this one, so the tab is the person's from here on. Within the site the
 * tab stays the agent's, and what an operation of the agent does is never the person's.
 */
function personLeavesSite(entry: Entry, url: string): boolean {
  if (entry.openedBy !== 'agent' || entry.agentOps > 0 || entry.agentInputDepth > 0) return false;
  if (Date.now() - entry.personInputAt > USER_GESTURE_WINDOW_MS) return false;
  return siteOfUrl(url) !== siteOfEntry(entry);
}

const HARDENED_PREFERENCES = {
  // No preload at all. The bridge this app exposes is attached per
  // `webPreferences`; a view constructed without one has nothing to reach.
  // That is the structural guarantee, and it is why the toolbar is driven
  // from the main process rather than from inside the page.
  sandbox: true,
  contextIsolation: true,
  nodeIntegration: false,
  nodeIntegrationInWorker: false,
  nodeIntegrationInSubFrames: false,
  // An embedded page must not be able to spawn its own guest views.
  webviewTag: false,
  webSecurity: true,
  allowRunningInsecureContent: false,
  experimentalFeatures: false,
  // The built in PDF viewer is the only plugin there is. Without it a linked paper
  // downloads instead of opening (measured: with it, a PDF renders in the tab).
  plugins: true,
  safeDialogs: true,
  safeDialogsMessage: 'This page is showing too many dialogs.',
  navigateOnDragDrop: false,
  spellcheck: false,
} as const;

function stepZoom(contents: WebContents, direction: 'in' | 'out' | 'reset'): number {
  if (direction === 'reset') {
    contents.setZoomFactor(1);
    return 1;
  }
  const current = contents.getZoomFactor();
  const next =
    direction === 'in'
      ? (ZOOM_FACTORS.find((factor) => factor > current + 0.001) ??
        ZOOM_FACTORS[ZOOM_FACTORS.length - 1])
      : ([...ZOOM_FACTORS].reverse().find((factor) => factor < current - 0.001) ?? ZOOM_FACTORS[0]);
  contents.setZoomFactor(next);
  return next;
}

/** Load a page as the person's own navigation (BB-06 admits local addresses for these). */
function loadAsPerson(entry: Entry, url: string): void {
  entry.record.personNavigation = true;
  entry.error = null;
  entry.errorOffersExternal = false;
  entry.notice = null;
  void entry.view.webContents.loadURL(url).catch(() => {
    // Failures arrive through did-fail-load, which sets the error the bar shows.
  });
}

function isPageTabDisposition(disposition: string): boolean {
  return disposition !== 'new-window';
}

function popupSize(features: string): { width: number; height: number } {
  const read = (name: string, fallback: number) => {
    const match = new RegExp(`(?:^|,)\\s*${name}\\s*=\\s*(\\d+)`, 'i').exec(features);
    const value = match ? Number(match[1]) : fallback;
    return Math.min(1400, Math.max(320, value));
  };
  return { width: read('width', 600), height: read('height', 700) };
}

/**
 * New windows and tabs a page opens (BB-04).
 *
 * - `target=_blank`, a middle click, `window.open` without features: a new browser tab in the
 *   same panel. Main creates the view through `createWindow`, so `window.opener` and the
 *   request's referrer survive, and asks the renderer to show it.
 * - A sized `window.open` (an OAuth or payment popup): a small child window of the app window on
 *   the same partition, without preload, closed by the page's own `window.close()`.
 * - Anything without a user gesture in the last five seconds: blocked, with a note offering to
 *   open it in a new tab.
 *
 * Every target must be an http(s) URL or `about:blank` (a popup a page fills itself), so
 * `file:`, `data:`, `javascript:` and credentialed URLs are still refused.
 */
function installWindowOpenHandler(
  contents: WebContents,
  record: ContentsRecord,
  reportTo: () => Entry | null
): void {
  contents.setWindowOpenHandler((details) => {
    const entry = reportTo();
    const target = details.url;
    const navigable = target === 'about:blank' || isNavigableEmbeddedUrl(target);
    if (!entry || entry.window.isDestroyed() || !navigable) {
      log.info('[EmbeddedBrowser] blocked a page-created window');
      return { action: 'deny' };
    }
    if (entry.managed) {
      // A managed app preview never leaves its app. A link out of it can still be
      // opened, by the person, as an ordinary browser tab.
      if (isNavigableEmbeddedUrl(target) && !isManagedAppNavigation(entry.managed.scope, target)) {
        setNotice(entry, {
          kind: 'popup-blocked',
          text: 'This app tried to open a website in another window.',
          action: { label: 'Open in a new tab', kind: 'open-tab', url: target },
        });
      }
      return { action: 'deny' };
    }
    const gesture = Date.now() - record.lastUserInputAt <= USER_GESTURE_WINDOW_MS;
    // Opening a window spends the gesture, as `window.open` spends user activation.
    record.lastUserInputAt = 0;
    if (!gesture) {
      log.info('[EmbeddedBrowser] blocked a window opened without a user gesture');
      if (isNavigableEmbeddedUrl(target)) {
        setNotice(entry, {
          kind: 'popup-blocked',
          text: 'This page tried to open a new window.',
          action: { label: 'Open in a new tab', kind: 'open-tab', url: target },
        });
      }
      return { action: 'deny' };
    }

    if (isPageTabDisposition(details.disposition)) {
      return {
        action: 'allow',
        outlivesOpener: true,
        createWindow: (options) => {
          const view = new WebContentsView(options as WebContentsViewConstructorOptions);
          pageTabSequence += 1;
          const viewId = `page-tab-${pageTabSequence}`;
          const child = registerEntry(entry.window, viewId, view, {
            onState: (state) =>
              sendToOwnerByWindow(entry.window, 'embedded-browser:state', { viewId, state }),
            inherit: record,
          });
          // The agent's when its own running operation caused it, else the person's (context.md
          // 4.1). It starts hidden when the page that opened it is hidden, so a document opened
          // from a hidden page cannot be read through its new tab; `bind` takes over from here.
          child.chat = entry.chat;
          child.hidden = entry.hidden;
          if (entry.agentOps > 0 && entry.chat) {
            child.openedBy = 'agent';
            child.agentSession = entry.chat;
          }
          child.claimTimer = setTimeout(() => {
            child.claimTimer = null;
            log.info('[EmbeddedBrowser] closed a page-opened tab nobody showed');
            destroyEmbeddedBrowser(entry.window, viewId);
          }, CLAIM_TIMEOUT_MS);
          sendToOwner(entry, 'embedded-browser:opened', {
            openerViewId: entry.viewId,
            viewId,
            url: target,
            foreground: details.disposition !== 'background-tab',
            hidden: child.hidden,
            openedBy: child.openedBy,
          });
          return view.webContents;
        },
      };
    }

    const size = popupSize(details.features);
    return {
      action: 'allow',
      overrideBrowserWindowOptions: {
        parent: entry.window,
        width: size.width,
        height: size.height,
        autoHideMenuBar: true,
        title: 'Biorouter Browser',
        webPreferences: { ...HARDENED_PREFERENCES, session: embeddedSession() },
      },
    };
  });

  contents.on('did-create-window', (child) => {
    hardenPopupWindow(child, record, reportTo);
  });
}

function sendToOwnerByWindow(window: BrowserWindow, channel: string, payload: unknown): void {
  if (!window.isDestroyed() && !window.webContents.isDestroyed()) {
    window.webContents.send(channel, payload);
  }
}

/** Shared by tabs and popups: the guards that make a page a page and nothing more. */
function installContentsGuards(contents: WebContents, record: ContentsRecord): void {
  records.set(contents.id, record);
  contents.once('destroyed', () => {
    if (records.get(contents.id) === record) records.delete(contents.id);
  });
  contents.setWebRTCIPHandlingPolicy('disable_non_proxied_udp');
  // BB-04: a page may open a window only right after the person acted on it.
  contents.on('input-event', (_event, input) => {
    if (
      input.type === 'mouseDown' ||
      input.type === 'keyDown' ||
      input.type === 'rawKeyDown' ||
      input.type === 'touchStart' ||
      input.type === 'gestureTapDown'
    ) {
      record.lastUserInputAt = Date.now();
      // The person's own input, told apart from the agent's: the next agent result says the
      // person interacted with the page (BB-13).
      if (record.entry && record.entry.agentInputDepth === 0)
        record.entry.personInputAt = Date.now();
    }
  });
  // BB-08: never pick a client certificate for a site (Electron's default is the first one).
  contents.on('select-client-certificate', (event, _url, _list, callback) => {
    event.preventDefault();
    (callback as (certificate?: Electron.Certificate) => void)();
    if (record.entry) {
      setNotice(record.entry, {
        kind: 'client-certificate',
        text: 'This site asked for a client certificate, which the Biorouter Browser does not send.',
        action: {
          label: 'Open in default browser',
          kind: 'open-external',
          url: currentUrl(record.entry),
        },
      });
    }
  });
  // BB-08: HTTP authentication is cancelled in this version, and the bar says so.
  contents.on('login', (event, _details, _authInfo, callback) => {
    event.preventDefault();
    (callback as (username?: string, password?: string) => void)();
    if (record.entry) {
      setNotice(record.entry, {
        kind: 'auth',
        text: 'This site asked for a username and password, which the Biorouter Browser does not support yet.',
        action: {
          label: 'Open in default browser',
          kind: 'open-external',
          url: currentUrl(record.entry),
        },
      });
    }
  });
}

/** A popup window a page opened (BB-04): the same partition and guards, no preload. */
function hardenPopupWindow(
  popup: BrowserWindow,
  openerRecord: ContentsRecord,
  reportTo: () => Entry | null
): void {
  const contents = popup.webContents;
  const record = newRecord(openerRecord.entry, openerRecord);
  installContentsGuards(contents, record);
  installWindowOpenHandler(contents, record, reportTo);
  const guard = (event: Electron.Event, url: string) => {
    if (url !== 'about:blank' && !isNavigableEmbeddedUrl(url)) {
      event.preventDefault();
      return;
    }
    record.personNavigation = false;
  };
  contents.on('will-navigate', guard);
  contents.on('will-redirect', (event, url) => {
    if (!isNavigableEmbeddedUrl(url)) event.preventDefault();
  });
  contents.on('did-navigate', (_event, url) => commitRecord(record, url));
  contents.on('before-input-event', (event, input) => {
    if (input.type !== 'keyDown') return;
    const mod = process.platform === 'darwin' ? input.meta : input.control;
    // The app menu's Close Tab sends to the focused window's renderer, and a popup has none.
    if (mod && !input.alt && !input.shift && input.key.toLowerCase() === 'w') {
      event.preventDefault();
      popup.close();
    }
  });
  popup.setMenuBarVisibility(false);
}

function commitRecord(record: ContentsRecord, url: string): void {
  record.personNavigation = false;
  // A new document has no user activation, as in Chromium: a click on the page that was left
  // does not let the next one open a window.
  record.lastUserInputAt = 0;
  try {
    const parsed = new URL(url);
    const host = canonicalHost(parsed.hostname);
    const key = `${host}|${defaultPort(parsed)}`;
    record.localPageHost = record.admittedLocal.has(key) ? host : null;
  } catch {
    record.localPageHost = null;
  }
  record.admittedLocal.clear();
}

function registerEntry(
  window: BrowserWindow,
  viewId: string,
  view: WebContentsView,
  options: {
    onState: (state: EmbeddedBrowserState) => void;
    managed?: ManagedAppPreviewSession;
    inherit?: ContentsRecord | null;
  }
): Entry {
  const contents = view.webContents;
  const bounds = initialBounds(window);
  const entry: Entry = {
    view,
    window,
    viewId,
    visible: false,
    bounds,
    revision: 0,
    dictationToken: null,
    dictationCommit: null,
    onState: options.onState,
    managed: options.managed,
    record: newRecord(null, options.inherit),
    error: null,
    errorOffersExternal: false,
    notice: null,
    download: null,
    find: null,
    claimTimer: null,
    noticedPermissions: new Set(),
    agentSession: null,
    chat: null,
    panelTab: null,
    hidden: false,
    openedBy: 'person',
    appPrivateModel: null,
    pendingAnswers: new Map(),
    agentOps: 0,
    agentInputDepth: 0,
    personInputAt: 0,
    agentDownload: null,
    leavingRefusal: false,
    blankRefusal: false,
  };
  entry.record.entry = entry;
  const { managed } = options;

  if (!managed) {
    installContentsGuards(contents, entry.record);
    installWindowOpenHandler(contents, entry.record, () =>
      entryFor(window, viewId) === entry ? entry : null
    );
  } else {
    records.set(contents.id, entry.record);
    contents.once('destroyed', () => {
      if (records.get(contents.id) === entry.record) records.delete(contents.id);
    });
    contents.setWebRTCIPHandlingPolicy('disable_non_proxied_udp');
    installWindowOpenHandler(contents, entry.record, () =>
      entryFor(window, viewId) === entry ? entry : null
    );
  }

  const guardNavigation = (event: Electron.Event, url: string) => {
    if (managed && (!managed.isActive() || !isManagedAppNavigation(managed.scope, url))) {
      event.preventDefault();
      entry.error = 'This preview can only navigate within this application.';
      pushState(entry);
      return;
    }
    if (!isNavigableEmbeddedUrl(url)) {
      log.warn('[EmbeddedBrowser] blocked navigation to a non-http(s) url');
      event.preventDefault();
      return;
    }
  };
  contents.on('will-navigate', (event, url) => {
    // A navigation the page itself started (a link, a form, a script) is not the person's
    // address bar, so it never carries the person's local access.
    entry.record.personNavigation = false;
    guardNavigation(event, url);
    if (!event.defaultPrevented && personLeavesSite(entry, url)) takenOver(entry);
  });
  contents.on('will-redirect', guardNavigation);

  let loadingInput = { seen: false };
  contents.on('before-input-event', () => {
    loadingInput.seen = true;
  });
  contents.on('before-mouse-event', (_event, input) => {
    if (input.type === 'mouseDown') loadingInput.seen = true;
  });
  contents.on('did-start-navigation', (details) => {
    if (details.isMainFrame && !details.isSameDocument) {
      loadingInput = { seen: false };
      revokeGuestDictation(entry);
      entry.error = null;
      entry.errorOffersExternal = false;
      entry.blankRefusal = false;
      // A note about the page being left goes with it; one about this navigation is set
      // after this event, by the request filter or the failure handler. Going back from a
      // refused address keeps the note that says why (L3).
      if (!entry.leavingRefusal) entry.notice = null;
      entry.noticedPermissions.clear();
      entry.find = null;
    }
  });
  contents.on('did-start-loading', () => pushState(entry));
  contents.on('dom-ready', () => {
    // Which fields are password fields, from the start: a "show password" button can turn one into
    // an ordinary text box long before an agent looks at the page (BB-13). Elements only, never a
    // value, and in the isolated world, where the page cannot see or change the note. The frames
    // of the same site are watched from here too; one of another site only once an agent looks.
    void inDictationWorld(entry, WATCH_PROTECTED_FRAMES);
    const documentInput = loadingInput;
    void inDictationWorld(entry, INSTALL_DICTATION_FIELDS).then((installed) => {
      if (installed && documentInput === loadingInput && !documentInput.seen)
        void inDictationWorld(entry, `${GUEST_FIELDS}?.allowUntouchedAutofocus()`);
    });
  });
  if (managed) {
    contents.on('dom-ready', () => {
      if (!contents.isDestroyed())
        void contents.executeJavaScript(PREVIEW_ACTIVITY_INSTALL).catch(() => {});
    });
  }
  contents.on('did-stop-loading', () => {
    entry.record.personNavigation = false;
    pushState(entry);
  });
  // The person's own history only (context.md 4.1): a visit the agent's operation made is not
  // written, and neither is one in a tab the agent opened that the person has not taken over.
  const visitIsPersons = () =>
    !managed &&
    entry.agentOps === 0 &&
    (entry.openedBy === 'person' || entry.record.personNavigation);
  contents.on('did-navigate', (_event, url) => {
    if (entry.leavingRefusal) dropRefusedEntry(entry);
    entry.revision += 1;
    const persons = visitIsPersons();
    commitRecord(entry.record, url);
    if (persons) browserStore().recordVisit(url, contents.getTitle());
    pushState(entry);
  });
  // Without this the URL bar goes stale on every single-page-app route change.
  contents.on('did-navigate-in-page', (_event, url, isMainFrame) => {
    entry.revision += 1;
    const persons = visitIsPersons();
    if (isMainFrame) entry.record.personNavigation = false;
    if (isMainFrame && persons) browserStore().recordVisit(url, contents.getTitle());
    pushState(entry);
  });
  contents.on('page-title-updated', (_event, title) => {
    if (!managed) browserStore().updateTitle(contents.getURL(), title);
    pushState(entry);
  });
  contents.on('did-fail-load', (_event, errorCode, errorDescription, validatedUrl, isMainFrame) => {
    // Subframe failures are constant background noise, and -3 (ERR_ABORTED) is
    // what an ordinary user-cancelled navigation looks like.
    if (!isMainFrame || errorCode === -3) return;
    entry.record.personNavigation = false;
    if (entry.notice?.kind === 'local-blocked' || entry.notice?.kind === 'local-reserved') {
      pushState(entry);
      leaveRefusedPageSoon(entry);
      return;
    }
    let failed: URL | null = null;
    try {
      failed = new URL(validatedUrl);
    } catch {
      failed = null;
    }
    if (failed && wasRecentlyRefused(canonicalHost(failed.hostname), defaultPort(failed))) {
      const reserved =
        isReservedLocalPort(defaultPort(failed)) &&
        literalHostClass(canonicalHost(failed.hostname)) === 'loopback';
      noticeLocalRefusal(entry, failed, reserved ? 'reserved' : 'local');
      leaveRefusedPageSoon(entry);
      return;
    }
    // Chromium's certificate errors are -200 to -299 (net/base/net_error_list.h).
    if (errorCode <= -200 && errorCode > -300) {
      entry.error = `The connection to ${failed?.hostname ?? 'this site'} is not secure (${errorDescription || 'certificate error'}), so the page was not loaded.`;
      entry.errorOffersExternal = true;
    } else {
      entry.error = errorDescription || 'This page could not be loaded.';
      entry.errorOffersExternal = false;
    }
    pushState(entry);
  });
  contents.on('render-process-gone', () => {
    entry.error = 'This page stopped responding and was closed.';
    pushState(entry);
  });
  contents.on('found-in-page', (_event, result) => {
    entry.find = { activeMatchOrdinal: result.activeMatchOrdinal, matches: result.matches };
    pushState(entry);
  });
  contents.on('zoom-changed', (_event, direction) => {
    if (managed) return;
    stepZoom(contents, direction === 'in' ? 'in' : 'out');
    pushState(entry);
  });

  // Keys pressed while the page has focus reach the page, not the app, so the
  // browser's own keys are mapped here. `before-input-event` runs before the
  // application menu, so these also win over its accelerators.
  contents.on('before-input-event', (event, input) => {
    if (input.type !== 'keyDown') return;
    if (entry.agentInputDepth === 0 && typesIntoPage(input)) takenOver(entry);
    const press = keyPressOf(input);
    const take = () => event.preventDefault();
    // A held key runs once. Its repeats are taken as well, or the page or the menu would have them.
    // Zooming is the one that goes on.
    const takeOnce = () => {
      take();
      return !input.isAutoRepeat;
    };
    const pressed = (...ids: CommandId[]) =>
      ids.some((id) => matches(press, id, SYSTEM, 'desktop'));
    // The page's own history. `go.back` has other keys, which move the caret in a page's field.
    const goes = (id: 'go.back' | 'go.forward') => matchesChord(press, shortcut(id).keys[SYSTEM]!);
    if (pressed('composer.focus')) {
      if (takeOnce()) sendShortcut(entry, { action: 'focus-address' });
    } else if (matches({ ...press, shiftKey: false }, 'view.reload', SYSTEM, 'desktop')) {
      if (!takeOnce()) return;
      entry.record.personNavigation = true;
      if (input.shift) contents.reloadIgnoringCache();
      else contents.reload();
    } else if (goes('go.back')) {
      if (!takeOnce()) return;
      entry.record.personNavigation = true;
      if (contents.navigationHistory.canGoBack()) contents.navigationHistory.goBack();
    } else if (goes('go.forward')) {
      if (!takeOnce()) return;
      entry.record.personNavigation = true;
      if (contents.navigationHistory.canGoForward()) contents.navigationHistory.goForward();
    } else if (pressed('find.open') && !managed) {
      if (takeOnce()) sendShortcut(entry, { action: 'find' });
    } else if (pressed('tab.close')) {
      if (takeOnce()) sendShortcut(entry, { action: 'close-tab' });
    } else if (pressed('view.zoomIn') && !managed) {
      take();
      stepZoom(contents, 'in');
      pushState(entry);
    } else if (pressed('view.zoomOut') && !managed) {
      take();
      stepZoom(contents, 'out');
      pushState(entry);
    } else if (pressed('view.zoomReset') && !managed) {
      take();
      stepZoom(contents, 'reset');
      pushState(entry);
    } else if (press.key === 'Escape' && !hasModifier(press) && contents.isLoading()) {
      take();
      contents.stop();
    } else {
      const command = appCommandOf(press);
      if (command && takeOnce()) sendShortcut(entry, { action: 'command', command });
    }
  });

  // A page's own menu (context.md 8): Ask about it and Copy on a selection or an image, the edit
  // items in a field, never a password field. It works on every page, hidden or the agent's.
  attachPageContextMenu(contents, {
    owner: () => (entryFor(window, viewId) === entry && !window.isDestroyed() ? window : null),
    page: () => ({
      viewId,
      title: contents.isDestroyed() ? '' : contents.getTitle().slice(0, MAX_PAGE_TITLE_CHARS),
      url: entry.managed
        ? `application ${entry.managed.scope.appId}`
        : shownUrl(entry, contents.isDestroyed() ? '' : contents.getURL()).slice(
            0,
            MAX_PAGE_URL_CHARS
          ),
    }),
    send: (ask) => sendToOwnerByWindow(window, 'embedded-browser:ask', ask),
  });

  window.contentView.addChildView(view);
  // BrowserView was transparent; WebContentsView defaults to white, which flashes
  // against a dark panel before the first paint.
  view.setBackgroundColor('#00000000');
  if (!managed) {
    // ...but once a page has painted, a page that sets no background of its own must sit on
    // white, as in Chrome: transparent, it showed the panel through it, which in dark mode put
    // black text on a dark ground (measured with the fixture site, whose pages set no colour).
    contents.once('dom-ready', () => {
      if (!contents.isDestroyed()) view.setBackgroundColor('#ffffff');
    });
  }
  view.setBounds(bounds);
  view.setVisible(false);
  views.set(viewKey(window, viewId), entry);
  return entry;
}

/**
 * Show the browser tab `viewId` in `window`, creating it at `initialUrl` when it does not exist
 * yet. A tab that exists (the panel showed it before, or a page opened it) is attached as it is:
 * its page, history and scroll position stay, and `initialUrl` is ignored.
 */
export function createEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  initialUrl: string,
  onState: (state: EmbeddedBrowserState) => void,
  backend?: ManagedAppPreviewBackend,
  managedOnly = false
): EmbeddedBrowserState | null {
  if (window.isDestroyed()) return null;
  const existing = entryFor(window, viewId);
  if (existing && !existing.view.webContents.isDestroyed()) {
    const scope = managedAppPreviewScope(initialUrl, backend);
    const sameKind = existing.managed
      ? Boolean(
          scope && existing.managed.isActive() && existing.managed.scope.appId === scope.appId
        )
      : !managedOnly;
    if (sameKind) {
      existing.onState = onState;
      if (existing.claimTimer) {
        clearTimeout(existing.claimTimer);
        existing.claimTimer = null;
      }
      return readState(existing);
    }
  }
  if (!isNavigableEmbeddedUrl(initialUrl)) return null;
  const scope = managedAppPreviewScope(initialUrl, backend);
  if (managedOnly && !scope) return null;
  destroyEmbeddedBrowser(window, viewId);

  const managed = scope ? managedAppSession(window, scope) : undefined;
  const embedded = managed?.session ?? embeddedSession();
  // A default zoom imported from Chrome applies to the person's own pages, never to an app preview.
  const zoomFactor = managed ? undefined : browserPreferences().get().defaultZoomFactor;
  const view = new WebContentsView({
    webPreferences: {
      session: embedded,
      ...HARDENED_PREFERENCES,
      ...(zoomFactor ? { zoomFactor } : {}),
    },
  });
  const contents = view.webContents;
  const entry = registerEntry(window, viewId, view, { onState, managed });

  if (managed) {
    entry.releaseManagedView = managed.onRevoke(() => {
      entry.error =
        'The application backend stopped. Reopen the application after the backend restarts.';
      pushState(entry);
      destroyEmbeddedBrowser(window, viewId);
    });
  }
  // The person opened this page (a chat link, Open here, the address field), so its first
  // load is theirs (BB-06).
  if (!managed) entry.record.personNavigation = true;
  const networkReady = managed?.ready ?? prepareEmbeddedNetwork(embedded);
  void networkReady.then(
    () => {
      if (entryFor(window, viewId) === entry && !contents.isDestroyed()) {
        if (managed) {
          // An app's page is served only to a browser holding its access cookie
          // (W2-HRD-1), so the preview opens the launch link that sets it.
          void managedAppLaunchUrl(managed.scope).then(
            (url) => {
              if (entryFor(window, viewId) === entry && !contents.isDestroyed()) {
                // Asked again with every launch link (context.md 4.6).
                entry.appPrivateModel = launchPrivateModel(url);
                void contents.loadURL(url);
              }
            },
            (error: unknown) => {
              if (entryFor(window, viewId) === entry && !contents.isDestroyed()) {
                entry.error =
                  error instanceof Error ? error.message : 'This application could not be opened.';
                pushState(entry);
              }
            }
          );
        } else {
          loadAsPerson(entry, initialUrl);
        }
      }
    },
    () => {
      if (entryFor(window, viewId) === entry && !contents.isDestroyed()) {
        entry.error = 'The secure browser network could not be started.';
        pushState(entry);
      }
    }
  );
  return readState(entry);
}

/**
 * The panel showed something else: hide the tab and keep it. Only `destroy` ends a tab.
 */
export function releaseEmbeddedBrowser(window: BrowserWindow, viewId: string): void {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  entry.visible = false;
  revokeGuestDictation(entry);
  entry.view.setVisible(false);
}

/** The panel took a tab a page opened; it stays until the panel closes it. */
export function claimEmbeddedBrowser(window: BrowserWindow, viewId: string): boolean {
  const entry = entryFor(window, viewId);
  if (!entry) return false;
  if (entry.claimTimer) {
    clearTimeout(entry.claimTimer);
    entry.claimTimer = null;
  }
  return true;
}

export function setEmbeddedBrowserBounds(
  window: BrowserWindow,
  viewId: string,
  bounds: EmbeddedBrowserBounds
): void {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  entry.bounds = bounds;
  // The next page made in this window starts at this size (context.md 3.6).
  if (bounds.width >= 1 && bounds.height >= 1 && !window.isDestroyed()) {
    lastPanelRects.set(window.webContents.id, {
      x: Math.round(bounds.x),
      y: Math.round(bounds.y),
      width: Math.round(bounds.width),
      height: Math.round(bounds.height),
    });
  }
  entry.view.setBounds({
    x: Math.round(bounds.x),
    y: Math.round(bounds.y),
    width: Math.max(0, Math.round(bounds.width)),
    height: Math.max(0, Math.round(bounds.height)),
  });
}

/**
 * Show or hide the view.
 *
 * The renderer calls this whenever something has to sit on top — a modal, a
 * dropdown, a toast, the resize shield — because a native view has no shared
 * z-index with the DOM and would otherwise paint straight over them.
 */
export function setEmbeddedBrowserVisible(
  window: BrowserWindow,
  viewId: string,
  visible: boolean
): void {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  entry.visible = visible;
  if (!visible) revokeGuestDictation(entry);
  entry.view.setVisible(visible);
}

/** The person navigates: the address field, a chat link clicked again, a note's Open it. */
export function navigateEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  url: string
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry || !isNavigableEmbeddedUrl(url)) return false;
  if (
    entry.managed &&
    (!entry.managed.isActive() || !isManagedAppNavigation(entry.managed.scope, url))
  ) {
    return false;
  }
  if (entry.managed) {
    void entry.view.webContents.loadURL(url);
    return true;
  }
  loadAsPerson(entry, url);
  return true;
}

export function controlEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  action: 'back' | 'forward' | 'reload' | 'stop' | 'reload-if-idle'
): boolean | Promise<boolean> {
  const entry = entryFor(window, viewId);
  if (!entry || entry.view.webContents.isDestroyed()) return false;
  if (action === 'reload-if-idle') return reloadManagedAppIfIdle(window, viewId, entry);
  const contents = entry.view.webContents;
  if (action === 'back' && contents.navigationHistory.canGoBack()) {
    entry.record.personNavigation = true;
    contents.navigationHistory.goBack();
  } else if (action === 'forward' && contents.navigationHistory.canGoForward()) {
    entry.record.personNavigation = true;
    contents.navigationHistory.goForward();
  } else if (action === 'reload') {
    entry.record.personNavigation = true;
    contents.reload();
  } else if (action === 'stop') {
    contents.stop();
  }
  return true;
}

/** The browser bar's ⋯ menu and keys: zoom, find, the note, bookmarks. */
export function zoomEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  direction: 'in' | 'out' | 'reset'
): number | null {
  const entry = entryFor(window, viewId);
  if (!entry || entry.managed || entry.view.webContents.isDestroyed()) return null;
  const factor = stepZoom(entry.view.webContents, direction);
  pushState(entry);
  return factor;
}

export function findInEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  text: string,
  options: { forward: boolean; findNext: boolean }
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry || entry.managed || entry.view.webContents.isDestroyed()) return false;
  const query = text.slice(0, 1000);
  if (!query) {
    entry.view.webContents.stopFindInPage('clearSelection');
    entry.find = null;
    pushState(entry);
    return true;
  }
  entry.view.webContents.findInPage(query, {
    forward: options.forward,
    findNext: options.findNext,
  });
  return true;
}

export function stopFindInEmbeddedBrowser(window: BrowserWindow, viewId: string): void {
  const entry = entryFor(window, viewId);
  if (!entry || entry.view.webContents.isDestroyed()) return;
  entry.view.webContents.stopFindInPage('keepSelection');
  entry.find = null;
  pushState(entry);
}

export function dismissEmbeddedBrowserNotice(window: BrowserWindow, viewId: string): void {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  entry.notice = null;
  if (entry.download && entry.download.state !== 'progressing') entry.download = null;
  pushState(entry);
}

/**
 * Show downloads: the file this tab just saved, in its folder, else the person's Downloads folder.
 * The renderer names neither path.
 */
export function showEmbeddedBrowserDownload(window: BrowserWindow, viewId: string): boolean {
  const entry = entryFor(window, viewId);
  if (!entry) return false;
  const id = entry.download?.id;
  const saved = id ? completedDownloadPath(id) : null;
  if (saved) shell.showItemInFolder(saved);
  else void shell.openPath(app.getPath('downloads'));
  return true;
}

export function setEmbeddedBrowserBookmark(
  window: BrowserWindow,
  viewId: string,
  bookmarked: boolean
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry || entry.managed || entry.view.webContents.isDestroyed()) return false;
  const contents = entry.view.webContents;
  const changed = bookmarked
    ? browserStore().addBookmark(contents.getURL(), contents.getTitle())
    : browserStore().removeBookmark(contents.getURL());
  pushState(entry);
  return changed;
}

export function embeddedBrowserBookmarks(): EmbeddedBrowserBookmark[] {
  const own = browserStore()
    .bookmarks()
    .map((bookmark) => ({ url: bookmark.url, title: bookmark.title }));
  // An import's bookmarks sit in their own folder ("Imported from Chrome (Work)", BB-22).
  const imported = browserStore()
    .importedBookmarkFolders()
    .flatMap((folder) =>
      folder.bookmarks.map((bookmark) => ({
        url: bookmark.url,
        title: bookmark.title,
        folder: [folder.label, ...bookmark.folder].join(' / '),
      }))
    );
  return [...own, ...imported];
}

export function embeddedBrowserSuggestions(query: string): EmbeddedBrowserSuggestion[] {
  if (typeof query !== 'string' || query.length > 512) return [];
  return browserStore().suggest(query, 8);
}

async function reloadManagedAppIfIdle(
  window: BrowserWindow,
  viewId: string,
  entry: Entry
): Promise<boolean> {
  const contents = entry.view.webContents;
  if (!entry.managed || !entry.managed.isActive() || !entry.visible || contents.isLoading())
    return false;
  const revision = sourceRevision(entry);
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    // Only a boolean crosses back. Never inspect input values or accept script
    // from the renderer. A focused nested frame is conservatively considered busy.
    const idle = await Promise.race([
      contents.executeJavaScript(PREVIEW_ACTIVITY_IDLE),
      new Promise<boolean>((resolve) => {
        timer = setTimeout(() => resolve(false), 1000);
      }),
    ]);
    if (
      idle !== true ||
      window.isDestroyed() ||
      entryFor(window, viewId) !== entry ||
      contents.isDestroyed() ||
      contents.isLoading() ||
      !entry.visible ||
      sourceRevision(entry) !== revision ||
      !entry.managed.isActive() ||
      !isManagedAppNavigation(entry.managed.scope, contents.getURL())
    )
      return false;
    contents.reload();
    return true;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

/** Everything a page stores, except cookies: see `clearManagedAppSiteData`. */
const MANAGED_APP_SITE_STORAGES: NonNullable<Electron.ClearStorageDataOptions['storages']> = [
  'filesystem',
  'indexdb',
  'localstorage',
  'shadercache',
  'websql',
  'serviceworkers',
  'cachestorage',
];

/**
 * "Clear site data" in a managed app preview.
 *
 * Everything the page stored goes, but not the app's access cookie (W2-HRD-1):
 * the daemon set it when the preview opened the app's one-time launch link, and
 * it is the preview's credential rather than the page's data. Clearing it made
 * the reload that follows answer "Open this application from Biorouter" until the
 * preview was closed and opened again, and that link cannot be opened a second
 * time. The access cookie is told apart by `HttpOnly`, which only a response can
 * set, so every cookie the page's own script wrote is still removed. The
 * session is this app's alone, so everything in it is this app's.
 */
async function clearManagedAppSiteData(target: Session, origin: string): Promise<void> {
  await target.clearStorageData({ origin, storages: MANAGED_APP_SITE_STORAGES });
  const cookies = await target.cookies.get({});
  await Promise.all(
    cookies
      .filter((cookie) => !cookie.httpOnly)
      .map((cookie) => target.cookies.remove(`${origin}${cookie.path || '/'}`, cookie.name))
  );
}

export async function clearEmbeddedBrowserData(
  window: BrowserWindow,
  viewId: string,
  allOrigins = false
): Promise<boolean> {
  const entry = entryFor(window, viewId);
  if (!entry) return false;
  const targetSession = entry.view.webContents.session;
  if (entry.managed) {
    await clearManagedAppSiteData(targetSession, entry.managed.scope.origin);
  } else if (allOrigins) {
    await targetSession.clearStorageData();
  } else {
    const origin = new URL(entry.view.webContents.getURL()).origin;
    await targetSession.clearStorageData({ origin });
  }
  return true;
}

function closeEntry(entry: Entry): void {
  revokeGuestDictation(entry);
  if (entry.claimTimer) {
    clearTimeout(entry.claimTimer);
    entry.claimTimer = null;
  }
  entry.releaseManagedView?.();
  try {
    entry.window.contentView.removeChildView(entry.view);
  } catch {
    // The window may already be gone; the view goes with it.
  }
  entry.view.webContents.close();
}

export function destroyEmbeddedBrowser(window: BrowserWindow, viewId: string): void {
  const key = viewKey(window, viewId);
  const entry = views.get(key);
  if (!entry) return;
  views.delete(key);
  closeEntry(entry);
}

/** Tears down every view belonging to a window that is closing. */
export function destroyEmbeddedBrowsersForWindow(window: BrowserWindow): void {
  try {
    lastPanelRects.delete(window.webContents.id);
    // The agent's copies of this window's figures and files go with it (context.md 4.7).
    panelBench().drop(window);
  } catch {
    // The window is already gone, and its rectangle with it at the next window id.
  }
  for (const [key, entry] of [...views.entries()]) {
    if (entry.window !== window) continue;
    views.delete(key);
    closeEntry(entry);
  }
}

/** Reloads and renderer crashes do not run React cleanup; main owns this edge. */
export function registerEmbeddedBrowserOwnerTeardown(window: BrowserWindow): void {
  if (registeredOwnerTeardown.has(window)) return;
  registeredOwnerTeardown.add(window);
  window.webContents.on('did-start-navigation', (_event, _url, isInPlace, isMainFrame) => {
    if (isMainFrame && !isInPlace) destroyEmbeddedBrowsersForWindow(window);
  });
  window.webContents.on('render-process-gone', () => destroyEmbeddedBrowsersForWindow(window));
  window.webContents.on('destroyed', () => destroyEmbeddedBrowsersForWindow(window));
}

// ---------------------------------------------------------------------------------------------
// The agent's pages (BB-12 to BB-15, context.md 4). The driver in `browser/agent/driver.ts` and
// `panelPages.ts` use these; nothing else in main gives the agent a way to a page. Every page of
// a chat's panel counts, the person's and the agent's, applications included, and the one rule
// above decides each use. An agent tab is an ordinary page of the window, on the same partition
// and with the same guards, that the agent opened.
// ---------------------------------------------------------------------------------------------

let agentTabSequence = 0;

export type AgentTabInfo = {
  viewId: string;
  /** The side panel's id for this page (`p-4`), or null before the panel bound it. */
  tab: string | null;
  contents: WebContents;
  visible: boolean;
  /** The address; for an application never its address, `application <id>` (4.6). */
  url: string;
  title: string;
  isLoading: boolean;
  personInputAt: number;
  openedBy: PageOwner;
  hidden: boolean;
  /** A Biorouter application's id, and what its launch said about its own model. */
  appId: string | null;
  appPrivateModel: boolean | null;
  /** The site the person answers for, `app:<id>` for an application. */
  site: string | null;
};

function agentTabInfo(entry: Entry): AgentTabInfo {
  const contents = entry.view.webContents;
  const raw = contents.isDestroyed() ? '' : contents.getURL();
  return {
    viewId: entry.viewId,
    tab: entry.panelTab,
    contents,
    visible: isShown(entry),
    url: entry.managed
      ? `application ${entry.managed.scope.appId}`
      : shownUrl(entry, raw).slice(0, MAX_PAGE_URL_CHARS),
    title: contents.isDestroyed() ? '' : contents.getTitle().slice(0, MAX_PAGE_TITLE_CHARS),
    isLoading: !contents.isDestroyed() && contents.isLoading(),
    personInputAt: entry.personInputAt,
    openedBy: entry.openedBy,
    hidden: entry.hidden,
    appId: entry.managed ? entry.managed.scope.appId : null,
    appPrivateModel: entry.managed ? entry.appPrivateModel : null,
    site: siteOfEntry(entry),
  };
}

function isShown(entry: Entry): boolean {
  return (
    entry.visible &&
    entry.bounds.width > 0 &&
    entry.bounds.height > 0 &&
    !entry.window.isDestroyed() &&
    !entry.window.isMinimized()
  );
}

/**
 * Every page of one chat in one window, oldest first: the panel's pages bound to the chat and
 * the agent's own tabs (which know their chat before the panel binds them). The rule decides
 * what each may be used for; this only says they exist.
 */
export function agentBrowserTabs(window: BrowserWindow, sessionId: string): AgentTabInfo[] {
  return [...views.values()]
    .filter(
      (entry) =>
        entry.window === window && entry.chat === sessionId && !entry.view.webContents.isDestroyed()
    )
    .map(agentTabInfo);
}

export function agentBrowserTab(window: BrowserWindow, viewId: string): AgentTabInfo | null {
  const entry = entryFor(window, viewId);
  if (!entry || entry.view.webContents.isDestroyed()) return null;
  return agentTabInfo(entry);
}

/** The page whose current place is panel tab `tab` of the chat, in this window. */
export function agentBrowserTabByPanelId(
  window: BrowserWindow,
  sessionId: string,
  tab: string
): AgentTabInfo | null {
  for (const entry of views.values()) {
    if (
      entry.window === window &&
      entry.chat === sessionId &&
      entry.panelTab === tab &&
      !entry.view.webContents.isDestroyed()
    ) {
      return agentTabInfo(entry);
    }
  }
  return null;
}

/**
 * The one rule for a page of this window (context.md 4.1): `gone` when there is no such page.
 * `tier` and `provider` are the daemon's frame's.
 */
export function agentMayUse(
  window: BrowserWindow,
  viewId: string,
  sessionId: string,
  tier: AgentTier,
  provider: string
): AgentUse {
  const entry = entryFor(window, viewId);
  if (!entry) return 'gone';
  return agentMayUseEntry(entry, sessionId, tier, provider);
}

/**
 * With a public model, whether a frame of `site` inside this page is closed to the agent
 * (context.md 4.4): a frame of another site the chat has not allowed, declined or local. With a
 * private model none is.
 */
export function agentFrameClosed(
  window: BrowserWindow,
  viewId: string,
  sessionId: string,
  tier: AgentTier,
  frameUrl: string
): boolean {
  if (tier !== 'public') return false;
  const entry = entryFor(window, viewId);
  if (!entry) return true;
  let parsed: URL;
  try {
    parsed = new URL(frameUrl);
  } catch {
    return false;
  }
  // `about:blank`, `about:srcdoc`, data and blob frames are the page's own documents.
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
  const host = canonicalHost(parsed.hostname);
  if (literalHostClass(host) !== null && literalHostClass(host) !== 'public') return true;
  if (entry.managed) {
    // An application's frames are its own page's, on the exact origin; any other is closed.
    return parsed.origin !== entry.managed.scope.origin;
  }
  const site = siteOfUrl(frameUrl);
  if (!site || site === siteOfEntry(entry)) return false;
  return siteAnswers.answer(sessionId, site) !== 'yes';
}

/** A new, empty agent tab for this chat. The driver loads it once the panel shows it. */
export function createAgentBrowserTab(
  window: BrowserWindow,
  sessionId: string
): AgentTabInfo | null {
  if (window.isDestroyed()) return null;
  agentTabSequence += 1;
  const viewId = `agent-tab-${agentTabSequence}`;
  const view = new WebContentsView({
    webPreferences: { session: embeddedSession(), ...HARDENED_PREFERENCES },
  });
  const entry = registerEntry(window, viewId, view, {
    onState: (state) => sendToOwnerByWindow(window, 'embedded-browser:state', { viewId, state }),
  });
  entry.agentSession = sessionId;
  entry.chat = sessionId;
  entry.openedBy = 'agent';
  // A renderer for the debugger to attach to: a web contents that never loaded has none, and
  // CDP commands to it wait for one.
  void view.webContents.loadURL('about:blank').catch(() => undefined);
  return agentTabInfo(entry);
}

/**
 * Ask the chat's panel to bring a page forward, without moving the keyboard focus, before the
 * agent acts in it (BB-15 for acting, context.md 4.5). Looking never calls this.
 */
export function showAgentBrowserTab(window: BrowserWindow, viewId: string): void {
  const entry = entryFor(window, viewId);
  if (!entry?.chat) return;
  const contents = entry.view.webContents;
  sendToOwnerByWindow(window, 'biorouter-browser:show-tab', {
    sessionId: entry.chat,
    viewId,
    url: entry.managed
      ? ''
      : contents.isDestroyed()
        ? ''
        : shownUrl(entry, contents.getURL()).slice(0, MAX_PAGE_URL_CHARS),
    title: contents.isDestroyed() ? '' : contents.getTitle().slice(0, MAX_PAGE_TITLE_CHARS),
    tab: entry.panelTab,
  });
}

/**
 * The agent stopped using a tab it opened: the panel closes its tab, and the view ends. Only
 * the agent's own tabs; a person's tab is theirs to close (context.md 4.1).
 */
export function closeAgentBrowserTab(window: BrowserWindow, viewId: string): boolean {
  const entry = entryFor(window, viewId);
  if (!entry?.chat || entry.openedBy !== 'agent') return false;
  sendToOwnerByWindow(window, 'biorouter-browser:close-tab', {
    sessionId: entry.chat,
    viewId,
  });
  destroyEmbeddedBrowser(window, viewId);
  return true;
}

/** An agent operation started or ended on a page: the bar shows it, with Stop (BB-15). */
export function reportAgentActivity(window: BrowserWindow, viewId: string, active: boolean): void {
  const entry = entryFor(window, viewId);
  if (!entry?.chat) return;
  entry.agentOps = Math.max(0, entry.agentOps + (active ? 1 : -1));
  sendToOwnerByWindow(window, 'biorouter-browser:activity', {
    sessionId: entry.chat,
    viewId,
    active,
  });
}

// ---------------------------------------------------------------------------------------------
// The panel's side of it (panel.md 20, context.md 4.1 to 4.4): whose page this is, the person's
// answers, the selection at send, a still picture for covering, and what the agent's side reads.
// ---------------------------------------------------------------------------------------------

/** Told when a page closes to the agent (hidden, its site declined), so what runs in it stops. */
const closedToAgentListeners = new Set<(contents: WebContents) => void>();

export function onPageClosedToAgent(listener: (contents: WebContents) => void): () => void {
  closedToAgentListeners.add(listener);
  return () => closedToAgentListeners.delete(listener);
}

function closedToAgent(entry: Entry): void {
  if (entry.view.webContents.isDestroyed()) return;
  for (const listener of closedToAgentListeners) listener(entry.view.webContents);
}

export type EmbeddedBrowserBinding = {
  sessionId: string | null;
  tab: string | null;
  hidden: boolean;
  openedBy: PageOwner;
};

/**
 * Whose page this is (panel.md 13.1): the chat, the panel tab whose current place it is (null
 * while it is only in a tab's history), the hidden mark and who opened it. Answers given before
 * the chat had an id go to the chat here. Hiding stops what the agent runs in the page.
 */
export function bindEmbeddedBrowser(
  window: BrowserWindow,
  viewId: string,
  to: EmbeddedBrowserBinding
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry) return false;
  const wasOpen = !entry.hidden && entry.panelTab !== null;
  entry.chat = to.sessionId;
  entry.panelTab = to.tab;
  entry.hidden = to.hidden;
  entry.openedBy = to.openedBy;
  if (to.sessionId !== null && entry.pendingAnswers.size > 0) {
    for (const [site, { answer, provider }] of entry.pendingAnswers)
      siteAnswers.record(to.sessionId, site, answer, provider);
    entry.pendingAnswers.clear();
  }
  if (wasOpen && (entry.hidden || entry.panelTab === null)) closedToAgent(entry);
  pushState(entry);
  return true;
}

/**
 * Allow, Hide and Show to the agent (context.md 4.2, 4.3): `answer` for the site the line named.
 * Recorded only while the page is still on that site; otherwise nothing is recorded and the line
 * is drawn again for the site the page is on now. `provider` is the one the line was about.
 */
export function answerEmbeddedBrowserSite(
  window: BrowserWindow,
  viewId: string,
  site: string,
  answer: SiteAnswer,
  provider: string | null
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry) return false;
  if (siteOfEntry(entry) !== site) {
    pushState(entry);
    return false;
  }
  if (entry.chat === null) {
    entry.pendingAnswers.set(site, { answer, provider });
    pushState(entry);
    return true;
  }
  siteAnswers.record(entry.chat, site, answer, provider);
  // Every page of that site in this chat draws its line again, and a "no" stops what runs there.
  for (const other of views.values()) {
    if (other.chat !== entry.chat || siteOfEntry(other) !== site) continue;
    if (answer === 'no') closedToAgent(other);
    pushState(other);
  }
  return true;
}

const SELECTION_WORLD_ID = 1911;
const SELECTION_MAX_CHARS = 400;

/** The page's selected text when the person sends (panel.md 2.4): at most 400 characters, none from a hidden page. */
export async function embeddedBrowserSelection(
  window: BrowserWindow,
  viewId: string
): Promise<string | null> {
  const entry = entryFor(window, viewId);
  if (!entry || entry.hidden || entry.view.webContents.isDestroyed()) return null;
  try {
    const text = (await entry.view.webContents.executeJavaScriptInIsolatedWorld(
      SELECTION_WORLD_ID,
      [
        {
          code: `(() => { const s = String(globalThis.getSelection ? getSelection() : '').trim(); return s.slice(0, ${SELECTION_MAX_CHARS}); })()`,
        },
      ]
    )) as unknown;
    return typeof text === 'string' && text ? text.slice(0, SELECTION_MAX_CHARS) : null;
  } catch {
    return null;
  }
}

export type EmbeddedBrowserStill = {
  dataUrl: string;
  width: number;
  height: number;
  url: string;
  title: string;
  sourceRevision: string;
};

/**
 * A picture of a page the person sees, in memory, for the panel to draw while something covers
 * it (panel.md 13.5). Never a file, and never for the agent.
 */
export async function embeddedBrowserStill(
  window: BrowserWindow,
  viewId: string
): Promise<EmbeddedBrowserStill | null> {
  const entry = entryFor(window, viewId);
  if (!entry || !isShown(entry)) return null;
  const contents = entry.view.webContents;
  if (contents.isDestroyed()) return null;
  const revision = sourceRevision(entry);
  const image = await contents.capturePage().catch(() => null);
  if (!image || image.isEmpty() || revision !== sourceRevision(entry)) return null;
  const size = image.getSize();
  const state = readState(entry);
  return {
    dataUrl: image.toDataURL(),
    width: size.width,
    height: size.height,
    url: state.url,
    title: state.title,
    sourceRevision: revision,
  };
}

export type PanelPageFacts = {
  tab: string;
  viewId: string;
  title: string;
  /** `null` for an application, and for a page the model may not read: its address is never shown. */
  url: string | null;
  appId?: string;
  closed?: 'ask' | 'declined' | 'local';
  /** The person hid it: nothing else of it is given. */
  hidden?: true;
  /** Not loaded (dropped, or not shown since a reload): it answers nothing. */
  ended?: true;
};

/**
 * The chat's pages as its agent may know them (context.md 4.1): a page closed to the model is
 * named by its host only, a hidden one by its id only, an application by its id.
 */
export function panelAgentPages(
  window: BrowserWindow,
  sessionId: string,
  tier: AgentTier,
  provider: string
): PanelPageFacts[] {
  const out: PanelPageFacts[] = [];
  for (const entry of views.values()) {
    if (entry.window !== window || entry.chat !== sessionId || entry.panelTab === null) continue;
    if (entry.view.webContents.isDestroyed()) continue;
    const tab = entry.panelTab;
    const use = agentMayUseEntry(entry, sessionId, tier, provider);
    if (use === 'hidden') {
      out.push({ tab, viewId: entry.viewId, title: '', url: null, hidden: true });
      continue;
    }
    if (use === 'gone') {
      out.push({ tab, viewId: entry.viewId, title: '', url: null, ended: true });
      continue;
    }
    const info = agentTabInfo(entry);
    const appId = info.appId ?? undefined;
    if (use === 'yes') {
      out.push({
        tab,
        viewId: entry.viewId,
        title: info.title,
        url: appId ? null : info.url,
        appId,
      });
      continue;
    }
    // Closed to this model: the host only, never the title, the path or the query.
    out.push({
      tab,
      viewId: entry.viewId,
      title: '',
      url: appId || use === 'local' ? null : (info.site ?? null),
      appId,
      closed: use,
    });
  }
  return out;
}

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

/** The page in this window that is panel tab `tab` of the chat, or null. */
export function panelPageViewId(
  window: BrowserWindow,
  sessionId: string,
  tab: string
): string | null {
  return agentBrowserTabByPanelId(window, sessionId, tab)?.viewId ?? null;
}

/**
 * The text of panel tab `tab` for the chat's agent (context.md 4.4), after the rule, and again
 * after reading: a page that moved meanwhile gives nothing. The page's own world reads it; the
 * text is untrusted page content. Frames are never read as text.
 */
export async function panelAgentPageText(
  window: BrowserWindow,
  p: { sessionId: string; tier: AgentTier; provider: string; tab: string; maxChars?: number }
): Promise<PanelPageAnswer> {
  const viewId = panelPageViewId(window, p.sessionId, p.tab);
  const entry = viewId ? entryFor(window, viewId) : undefined;
  if (!entry) return { ok: false, why: 'gone' };
  const first = agentMayUseEntry(entry, p.sessionId, p.tier, p.provider);
  if (first !== 'yes') return { ok: false, why: first };
  const contents = entry.view.webContents;
  if (contents.isLoadingMainFrame()) return { ok: false, why: 'loading' };
  const limit = Math.min(48_000, Math.max(1, Math.floor(Number(p.maxChars) || 20_000)));
  const revision = sourceRevision(entry);
  let value: { text?: unknown; total?: unknown } | null = null;
  try {
    value = (await contents.executeJavaScriptInIsolatedWorld(SELECTION_WORLD_ID, [
      {
        code: `(() => { const t = (document.body && document.body.innerText) || ''; return { text: t.slice(0, ${limit}), total: t.length }; })()`,
      },
    ])) as { text?: unknown; total?: unknown } | null;
  } catch {
    value = null;
  }
  if (entryFor(window, entry.viewId) !== entry) return { ok: false, why: 'gone' };
  const again = agentMayUseEntry(entry, p.sessionId, p.tier, p.provider);
  if (again !== 'yes') return { ok: false, why: again };
  if (revision !== sourceRevision(entry) || !value) return { ok: false, why: 'loading' };
  const info = agentTabInfo(entry);
  return {
    ok: true,
    title: info.title,
    url: info.appId ? null : info.url,
    sourceRevision: revision,
    text: typeof value.text === 'string' ? value.text : '',
    totalChars: typeof value.total === 'number' ? value.total : 0,
  };
}

export function panelPageRevision(window: BrowserWindow, viewId: string): string | null {
  const entry = entryFor(window, viewId);
  return entry ? sourceRevision(entry) : null;
}

/** The size a page view has now, for a picture: a view at 0 by 0 is never pictured (3.6). */
export function panelPageSize(
  window: BrowserWindow,
  viewId: string
): { width: number; height: number } | null {
  const entry = entryFor(window, viewId);
  if (!entry || entry.view.webContents.isDestroyed()) return null;
  const bounds = entry.view.getBounds();
  return { width: bounds.width, height: bounds.height };
}

/** Quit: nothing of the person's answers outlives the app. */
app?.once?.('before-quit', () => siteAnswers.clear());

/**
 * Navigate an agent tab (BB-06 and BB-20). A public chat's agent never opens a private network
 * or loopback address; a private chat's agent may, with the person's own admission rule. The
 * daemon's port and the other reserved ports stay refused for everyone (the request filter).
 */
export async function navigateAgentBrowserTab(
  window: BrowserWindow,
  viewId: string,
  url: string,
  tier: 'public' | 'private'
): Promise<{ ok: true } | { ok: false; reason: string; blocked: boolean }> {
  const entry = entryFor(window, viewId);
  if (!entry?.chat || entry.view.webContents.isDestroyed()) {
    return { ok: false, reason: 'The tab is gone.', blocked: false };
  }
  if (entry.managed) {
    return { ok: false, reason: 'An application tab only reloads.', blocked: true };
  }
  if (!isNavigableEmbeddedUrl(url)) {
    return {
      ok: false,
      reason: 'Only http and https addresses without credentials can be opened.',
      blocked: true,
    };
  }
  const parsed = new URL(url);
  const host = canonicalHost(parsed.hostname);
  const cls =
    literalHostClass(host) ?? (await resolveHostClass(host).catch(() => null))?.cls ?? null;
  if (cls === null) {
    return { ok: false, reason: `${parsed.hostname} could not be found.`, blocked: false };
  }
  if (cls !== 'public' && tier !== 'private') {
    return {
      ok: false,
      reason: `${parsed.hostname} is a local or private network address, which a chat on a public model may not open (privacy tiers). The person can open it, or use a private model.`,
      blocked: true,
    };
  }
  if (isReservedLocalPort(defaultPort(parsed)) && cls === 'loopback') {
    return {
      ok: false,
      reason: `${parsed.host} belongs to Biorouter itself, so the browser does not open it.`,
      blocked: true,
    };
  }
  await prepareEmbeddedNetwork(entry.view.webContents.session);
  if (entryFor(window, viewId) !== entry || entry.view.webContents.isDestroyed()) {
    return { ok: false, reason: 'The tab closed.', blocked: false };
  }
  entry.record.personNavigation = cls !== 'public' && tier === 'private';
  entry.error = null;
  entry.errorOffersExternal = false;
  entry.notice = null;
  void entry.view.webContents.loadURL(url).catch(() => {
    // A failed load arrives through did-fail-load, which the driver reads from the state.
  });
  return { ok: true };
}

/**
 * Back, forward, reload, stop on a page the agent may act in: the agent's navigation, never
 * the person's (no local admission, no history). An application only reloads (context.md 4.6).
 */
export function controlAgentBrowserTab(
  window: BrowserWindow,
  viewId: string,
  action: 'back' | 'forward' | 'reload' | 'stop'
): boolean {
  const entry = entryFor(window, viewId);
  if (!entry?.chat || entry.view.webContents.isDestroyed()) return false;
  if (entry.managed && action !== 'reload' && action !== 'stop') return false;
  const history = entry.view.webContents.navigationHistory;
  entry.record.personNavigation = false;
  if (action === 'back') {
    if (!history.canGoBack()) return false;
    history.goBack();
  } else if (action === 'forward') {
    if (!history.canGoForward()) return false;
    history.goForward();
  } else if (action === 'reload') {
    entry.view.webContents.reload();
  } else {
    entry.view.webContents.stop();
  }
  return true;
}

/**
 * How an agent tab's last load ended (L1): `blocked` when the network policy refused the address
 * (the proxy's refusal of a local or reserved destination), `failed` when Chromium reported an
 * error (no answer, a certificate error, a refused connection), else `loaded`. A note that is not
 * about the load (a denied permission, a blocked popup) is not a failure.
 */
export type AgentTabLoad =
  | { state: 'loaded' }
  | { state: 'blocked'; reason: string }
  | { state: 'failed'; reason: string };

export function agentBrowserTabLoad(window: BrowserWindow, viewId: string): AgentTabLoad {
  const entry = entryFor(window, viewId);
  if (!entry || entry.view.webContents.isDestroyed()) {
    return { state: 'failed', reason: 'the tab closed' };
  }
  if (entry.notice?.kind === 'local-blocked' || entry.notice?.kind === 'local-reserved') {
    return { state: 'blocked', reason: entry.notice.text };
  }
  if (entry.error) return { state: 'failed', reason: entry.error };
  return { state: 'loaded' };
}

/** Let a dispatched edit settle before the agent changes which tab is shown. */
export async function settleWindowDictationBeforeAgentFocus(window: BrowserWindow): Promise<void> {
  const pending = [...views.values()]
    .filter((entry) => entry.window === window)
    .map((entry) => revokeGuestDictation(entry));
  await Promise.all(pending);
}

/**
 * Bracket the agent's own input on a tab: input events inside are the agent's (so they never
 * read as the person interacting), and a click inside counts as the gesture a page needs to
 * open a tab (BB-04), because a popup the agent's click opens is a tab the agent then sees.
 */
export async function beginAgentInput(window: BrowserWindow, viewId: string): Promise<void> {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  entry.agentInputDepth += 1;
  revokeGuestDictation(entry);
  // A dispatched edit can still be acknowledging after its tab was hidden.
  // Other tabs' prepared captures keep their own tokens when focus stays put.
  const pending = [...views.values()]
    .filter((candidate) => candidate.window === window && candidate.dictationCommit !== null)
    .map((candidate) => candidate.dictationCommit);
  if (pending.length > 0) await Promise.all(pending);
  entry.record.lastUserInputAt = Date.now();
}

export function endAgentInput(window: BrowserWindow, viewId: string): void {
  const entry = entryFor(window, viewId);
  if (!entry) return;
  // Input events arrive asynchronously; keep the agent's attribution a moment longer.
  setTimeout(() => {
    entry.agentInputDepth = Math.max(0, entry.agentInputDepth - 1);
  }, 150);
}

export function setAgentDownloadRoute(
  window: BrowserWindow,
  viewId: string,
  route: AgentDownloadRoute | null
): void {
  const entry = entryFor(window, viewId);
  if (entry) entry.agentDownload = route;
}

/** Electron isolates these globals from the page and its preload. No field value crosses into main. */
export const DICTATION_FOCUS_WORLD_ID = 1907;
export const GUEST_DICTATION_TIMEOUT_MS = 1_000;
const GUEST_FIELDS = "globalThis[Symbol.for('biorouter.dictation.fields')]";
const INSTALL_DICTATION_FIELDS = `(() => {
  if (${GUEST_FIELDS}) return true;
  const types = new Set(${JSON.stringify(DICTATION_INPUT_TYPES)});
  function host(el) {
    if (!(el instanceof HTMLElement) || el.closest('[inert]')) return null;
    if (!el.getClientRects().length || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true }))
      return null;
    if (!visibleInsideScrollContainers(el)) return null;
    if (el instanceof HTMLInputElement)
      return !el.matches(':disabled') && !el.readOnly && types.has(el.type) ? el : null;
    if (el instanceof HTMLTextAreaElement) return !el.matches(':disabled') && !el.readOnly ? el : null;
    if (!el.isContentEditable) return null;
    while (el.parentElement?.isContentEditable) el = el.parentElement;
    return el;
  }
  function visibleInsideScrollContainers(el) {
    const box = el.getBoundingClientRect();
    let left = Math.max(0, box.left), right = Math.min(innerWidth, box.right);
    let top = Math.max(0, box.top), bottom = Math.min(innerHeight, box.bottom);
    for (let parent = el.parentElement; parent; parent = parent.parentElement) {
      const style = getComputedStyle(parent);
      const clipX = /^(auto|scroll|hidden|clip|overlay)$/.test(style.overflowX || style.overflow);
      const clipY = /^(auto|scroll|hidden|clip|overlay)$/.test(style.overflowY || style.overflow);
      if (!clipX && !clipY) continue;
      const clip = parent.getBoundingClientRect();
      const clipLeft = clip.left + parent.clientLeft, clipTop = clip.top + parent.clientTop;
      if (clipX) {
        left = Math.max(left, clipLeft);
        right = Math.min(right, clipLeft + parent.clientWidth);
      }
      if (clipY) {
        top = Math.max(top, clipTop);
        bottom = Math.min(bottom, clipTop + parent.clientHeight);
      }
    }
    return right > left && bottom > top;
  }
  const composing = new WeakSet();
  // An autofocus field might already be composing when this document becomes ready.
  let unknown = host(document.activeElement);
  let field = null;
  let token = null;
  let inserting = null;
  let changed = false;
  document.addEventListener('compositionstart', e => {
    if (!e.isTrusted) return;
    const el = host(e.target);
    if (el) composing.add(el);
  }, true);
  document.addEventListener('compositionend', e => {
    if (!e.isTrusted) return;
    const el = host(e.target);
    if (el) composing.delete(el);
    if (unknown === el) unknown = null;
  }, true);
  document.addEventListener('focusin', e => {
    if (!e.isTrusted) return;
    const el = host(e.target);
    if (el !== unknown) unknown = null;
    if (el !== field) { field = null; token = null; }
  }, true);
  document.addEventListener('input', e => {
    if (!e.isTrusted || e.isComposing !== false) return;
    const el = host(e.target);
    if (el === unknown) unknown = null;
    if (el && el === inserting) changed = true;
  }, true);
  function eligible() {
    const el = host(document.activeElement);
    return el && el !== unknown && !composing.has(el) ? el : null;
  }
  ${GUEST_FIELDS} = {
    allowUntouchedAutofocus: () => { unknown = null; return true; },
    ready: () => eligible() !== null,
    bind: id => {
      field = eligible();
      token = field ? id : null;
      return field !== null;
    },
    revoke: id => {
      if (token === id) { token = null; field = null; }
      return true;
    },
    prepared: id => !!field && id === token && eligible() === field,
    insert: (id, text, deadline) => {
      const el = eligible();
      if (!el || el !== field || id !== token || !document.hasFocus() || Date.now() >= deadline) return false;
      token = null;
      field = null;
      let expected;
      if (el.isContentEditable) {
        const selection = document.getSelection();
        if (!selection?.rangeCount || !el.contains(selection.anchorNode) || !el.contains(selection.focusNode))
          return false;
        const range = selection.getRangeAt(0);
        const prefix = document.createRange();
        prefix.selectNodeContents(el);
        prefix.setEnd(range.startContainer, range.startOffset);
        const suffix = document.createRange();
        suffix.selectNodeContents(el);
        suffix.setStart(range.endContainer, range.endOffset);
        expected = prefix.toString() + text + suffix.toString();
      } else {
        const start = el.selectionStart, end = el.selectionEnd;
        if (start === null || end === null) return false;
        expected = el.value.slice(0, start) + text + el.value.slice(end);
        if (el.maxLength >= 0 && expected.length > el.maxLength) return false;
        if (el instanceof HTMLInputElement && /[\\r\\n]/.test(text)) return false;
      }
      // The identity check and mutation share a guest task. A second focus-based IPC could
      // otherwise deliver this text to a different control after the check.
      if (Date.now() >= deadline) return false;
      inserting = el;
      changed = false;
      try {
        return document.execCommand('insertText', false, text) === true && changed &&
          (el.isContentEditable ? el.textContent : el.value) === expected;
      } finally {
        inserting = null;
      }
    }
  };
  return true;
})()`;

async function inDictationWorld(
  entry: Entry,
  code: string,
  deadline = Date.now() + GUEST_DICTATION_TIMEOUT_MS
): Promise<boolean> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    if (Date.now() >= deadline) return false;
    const result = await Promise.race([
      entry.view.webContents.executeJavaScriptInIsolatedWorld(DICTATION_FOCUS_WORLD_ID, [{ code }]),
      new Promise<boolean>((resolve) => {
        timer = setTimeout(() => resolve(false), Math.max(0, deadline - Date.now()));
      }),
    ]);
    return result === true;
  } catch {
    return false;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

export async function managedAppHasFocusedField(
  window: BrowserWindow,
  viewId: string
): Promise<boolean> {
  const entry = dictationEntry(window, viewId, 'toolbar');
  return !!entry && inDictationWorld(entry, `${GUEST_FIELDS}?.ready()`);
}

/**
 * The view of `window` whose page has keyboard focus (`focused`, from
 * `webContents.getFocusedWebContents()`): a managed app preview or an in-app browser tab that is
 * shown. fn dictates into it on its own route (DESIGN 4.1), so the text lands in the field the
 * person is typing in, not in a composer behind it. Null when no shown view of that window has
 * focus.
 */
export function focusedEmbeddedViewId(
  window: BrowserWindow,
  focused: WebContents | null | undefined
): string | null {
  if (!focused || focused.isDestroyed()) return null;
  for (const entry of views.values()) {
    if (entry.window !== window || !entry.visible) continue;
    if (entry.view.webContents.isDestroyed() || entry.view.webContents !== focused) continue;
    return entry.viewId;
  }
  return null;
}

type DictationGuestRoute = 'fn' | 'toolbar';

function dictationEntry(
  window: BrowserWindow,
  viewId: string,
  route: DictationGuestRoute
): Entry | null {
  const entry = entryFor(window, viewId);
  if (!entry?.visible || window.isDestroyed() || !window.isFocused()) return null;
  const contents = entry.view.webContents;
  if (contents.isDestroyed() || contents.isLoadingMainFrame() || entry.agentInputDepth > 0)
    return null;
  if (entry.managed && !entry.managed.isActive()) return null;
  if (route === 'toolbar' && !entry.managed) return null;
  if (!contents.isFocused() && !(route === 'toolbar' && window.webContents.isFocused()))
    return null;
  return entry;
}

export interface EmbeddedDictationTarget {
  insert(text: string, current: () => boolean): Promise<boolean>;
  revoke(): Promise<boolean> | null;
}

/** A commit already handed to Chromium must settle before control can pass to another operation. */
function revokeGuestDictation(entry: Entry, token = entry.dictationToken): Promise<boolean> | null {
  if (token && entry.dictationToken === token) {
    entry.dictationToken = null;
    void inDictationWorld(entry, `${GUEST_FIELDS}?.revoke(${JSON.stringify(token)})`);
  }
  return entry.dictationCommit;
}

/** Bind the exact guest document and field before any consent or capture awaits. */
export async function captureEmbeddedDictationTarget(
  window: BrowserWindow,
  viewId: string,
  route: DictationGuestRoute
): Promise<EmbeddedDictationTarget | null> {
  const entry = dictationEntry(window, viewId, route);
  if (!entry || entry.dictationCommit) return null;
  const revision = sourceRevision(entry);
  const token = randomUUID();
  entry.dictationToken = token;
  const valid = () =>
    entry.dictationToken === token &&
    entry.dictationCommit === null &&
    sourceRevision(entry) === revision &&
    dictationEntry(window, viewId, route) === entry;
  const bound = await inDictationWorld(entry, `${GUEST_FIELDS}?.bind(${JSON.stringify(token)})`);
  if (!bound || !valid()) return null;
  return {
    revoke: () => revokeGuestDictation(entry, token),
    async insert(text, current) {
      if (!text || text.length > 32_000 || !current() || !valid()) return false;
      const prepared = await inDictationWorld(
        entry,
        `${GUEST_FIELDS}?.prepared(${JSON.stringify(token)})`
      );
      if (!prepared || !current() || !valid()) return false;
      if (route === 'toolbar' && !entry.view.webContents.isFocused())
        entry.view.webContents.focus();
      if (!current() || !valid()) return false;
      const deadline = Date.now() + GUEST_DICTATION_TIMEOUT_MS;
      const commit = inDictationWorld(
        entry,
        `${GUEST_FIELDS}?.insert(${JSON.stringify(token)}, ${JSON.stringify(text)}, ${deadline})`,
        deadline
      );
      entry.dictationCommit = commit;
      try {
        return await commit;
      } finally {
        entry.dictationCommit = null;
        revokeGuestDictation(entry, token);
      }
    },
  };
}
