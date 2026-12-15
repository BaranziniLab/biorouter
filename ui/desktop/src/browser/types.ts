/**
 * The Biorouter Browser's state as the renderer sees it. Types only, so the preload bridge, the
 * main process and the renderer share one definition without the preload importing main code.
 */
import type { CommandId } from '../shortcuts/registry';

/**
 * A one line note under the browser bar, with at most one action. Notes say what the browser did
 * on the person's behalf (blocked a window, refused a local address, denied a permission) and
 * offer the one way forward.
 */
export type EmbeddedBrowserNotice = {
  kind:
    | 'popup-blocked'
    | 'local-blocked'
    | 'local-reserved'
    | 'permission'
    | 'auth'
    | 'client-certificate'
    | 'external-app';
  text: string;
  action?: {
    label: string;
    /**
     * `open-tab`: open `url` in a new browser tab. `open-here`: load `url` in this tab as the
     * person's own navigation. `open-external`: hand `url` to the default browser.
     */
    kind: 'open-tab' | 'open-here' | 'open-external';
    url: string;
  };
};

export type EmbeddedBrowserDownload = {
  id: string;
  filename: string;
  receivedBytes: number;
  totalBytes: number;
  state: 'progressing' | 'completed' | 'cancelled' | 'interrupted';
};

export type EmbeddedBrowserFind = {
  activeMatchOrdinal: number;
  matches: number;
};

export type EmbeddedBrowserState = {
  url: string;
  title: string;
  managedApp?: boolean;
  /** Changes whenever the top-level document or SPA route commits. */
  sourceRevision: string;
  canGoBack: boolean;
  canGoForward: boolean;
  isLoading: boolean;
  error: string | null;
  /** The error is one the default browser may handle (a certificate, a client certificate). */
  errorOffersExternal?: boolean;
  notice?: EmbeddedBrowserNotice | null;
  download?: EmbeddedBrowserDownload | null;
  /** The page is on this computer or the local network (BB-06). */
  isLocal?: boolean;
  zoomFactor?: number;
  bookmarked?: boolean;
  find?: EmbeddedBrowserFind | null;
  /**
   * What the agent's rule (context.md 4.1) knows of this page, as main decides it; the panel only
   * draws it. `site`: the host without `www.`, or `app:<id>` for a Biorouter application; null
   * when it has none.
   */
  site: string | null;
  /** The person's answer for `site` in this chat, under the chat's current provider (4.2). */
  answer: 'yes' | 'no' | null;
  /**
   * A public model can never read it: the page is on this computer or its network, or it is an
   * application whose own agent may run on a private model (4.6).
   */
  local: boolean;
};

/** A browser tab a page opened (`target=_blank`, a middle click); the panel shows it as a tab. */
export type EmbeddedBrowserOpened = {
  openerViewId: string;
  viewId: string;
  url: string;
  foreground: boolean;
  /** The page that opened it is hidden from the agent, so it starts hidden too (context.md 4.1). */
  hidden: boolean;
  /** The agent's when its own running operation opened it, else the person's. */
  openedBy: 'person' | 'agent';
};

/** A key pressed while a page had the keyboard, for the panel to act on. `command` is one of the app's own. */
export type EmbeddedBrowserShortcut = { viewId: string } & (
  | { action: 'focus-address' | 'find' | 'close-tab' }
  | { action: 'command'; command: CommandId }
);

export type EmbeddedBrowserSuggestion = { url: string; title: string; bookmarked: boolean };
/** `folder` names an imported bookmark's folder ("Imported from Chrome (Work) / Bookmarks bar"). */
export type EmbeddedBrowserBookmark = { url: string; title: string; folder?: string };

/**
 * Importing from Chrome (BB-21 to BB-25), as the renderer sees it: counts and names only. No
 * cookie value, key or cookie name ever crosses to the renderer.
 */
export type ChromeImportLogins =
  | 'imported'
  | 'not-chosen'
  | 'none-found'
  | 'unreadable'
  | 'unsupported'
  | 'not-allowed'
  | 'not-found'
  | 'key-store-off'
  | 'not-from-app'
  | 'failed';

export type ChromeImportSummary = {
  id: string;
  profileName: string;
  importedAt: number;
  logins: ChromeImportLogins;
  /** Logins were imported, but one key could not be read, so some were skipped (L5). */
  loginsMissingKey?: Exclude<
    ChromeImportLogins,
    'imported' | 'not-chosen' | 'none-found' | 'unreadable'
  > | null;
  cookies: number;
  cookieSites: number;
  skipped: number;
  failed: number;
  bookmarks: number | null;
  history: number | null;
  settings: Array<'search engine' | 'languages' | 'default zoom'> | null;
};

export type ChromeImportStatus = {
  /** A Chrome profile was found on this computer. */
  available: boolean;
  /** The first use card may show: Chrome found, nothing imported, never dismissed. */
  offerFirstUse: boolean;
  /** False on Windows, where Chrome locks its logins to itself (BB-24). */
  loginsSupported: boolean;
  /** The operating system will ask before the key is read (macOS, BB-23). */
  asksForKeyAccess: boolean;
  imports: ChromeImportSummary[];
};

export type ChromeImportProfile = {
  id: string;
  name: string;
  email: string | null;
  lastUsed: boolean;
};

export type ChromeImportSites =
  | { readable: true; sites: Array<{ site: string; count: number }>; total: number }
  | { readable: false; sites: []; total: 0 };

export type ChromeImportRequest = {
  profileId: string;
  logins: boolean;
  bookmarks: boolean;
  history: boolean;
  settings: boolean;
  /** The sites to import logins for; `null` for every site. */
  sites: string[] | null;
};

export type ChromeImportResult =
  | { ok: true; summary: ChromeImportSummary }
  /** `cancelled` when the person chose Cancel in main's own confirmation. */
  | { ok: false; error: string; cancelled?: true };
