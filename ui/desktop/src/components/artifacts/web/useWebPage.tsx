import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import type { EmbeddedBrowserState } from '../../../browser/types';
import { copyToClipboard } from '../../../utils/clipboard';
import { openInBrowser, previewOpenTarget } from '../../../utils/openInBrowser';
import { isBrowserSurface } from '../../../utils/surface';
import { ChromeImportDialog } from '../../browser/chromeImport/ChromeImportDialog';
import { CHROME_IMPORT_COPY } from '../../browser/chromeImport/copy';
import { useChromeImportStatus } from '../../browser/chromeImport/useChromeImportStatus';
import { DICTATION_ACTIONS, dictationMessage } from '../../dictation/copy';
import { crewPrivateTermsAllowed } from '../../dictation/CrewDictationButton';
import { PREVIEW_COPY } from '../copy';
import type { BarAction, BarNavigation, BarSpec } from '../panel/barSpec';
import { panelStore } from '../panel/panelStore';
import type { PanelEntry, PanelKey, PanelTab } from '../panel/panelTypes';
import { PageNotices } from './PageNotices';
import { isPageCovered, whenPageShown } from './pageCover';
import { setPageComposer } from './pageEvents';
import { pageHost, pageIdFor } from './pageHost';

/** What the bar says for a website. Kept here: `copy.ts` is the panel shell's. */
export const WEB_PAGE_COPY = {
  copyAddress: 'Copy address',
  find: 'Find in page',
  zoomOut: 'Zoom out',
  zoomReset: (percent: number) => `Actual size (${percent}%)`,
  zoomIn: 'Zoom in',
  addBookmark: 'Add bookmark',
  removeBookmark: 'Remove bookmark',
  showDownloads: 'Show downloads',
  /** Main clears what this one site keeps, and the label says only that. */
  clearData: 'Clear this site’s data',
} as const;

export interface PageNow {
  state: EmbeddedBrowserState | null;
  /** Main holds a page for it: it was shown, or main made it, and it has not ended. */
  alive: boolean;
  /** An agent operation is running in it. */
  working: boolean;
  findRequest: number;
}

const NO_PAGE: PageNow = { state: null, alive: false, working: false, findRequest: 0 };

/** A page as it is now: its address, its title, whether it loads. Draws again when it changes. */
export function usePageNow(viewId: string | null): PageNow {
  const subscribe = useCallback(
    (listener: () => void) => (viewId ? pageHost.watch(viewId, listener) : () => {}),
    [viewId]
  );
  const version = useSyncExternalStore(subscribe, () => (viewId ? pageHost.version(viewId) : 0));
  return useMemo(
    () =>
      viewId
        ? {
            state: pageHost.state(viewId),
            alive: pageHost.isAlive(viewId),
            working: pageHost.isWorking(viewId),
            findRequest: pageHost.findRequest(viewId),
          }
        : NO_PAGE,
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `version` says the page changed
    [viewId, version]
  );
}

/** Draws again when one of these pages changes: its title, its address, the person's answer. */
export function usePageStates(viewIds: readonly string[]): void {
  const ids = viewIds.join('\n');
  const each = useMemo(() => (ids ? ids.split('\n') : []), [ids]);
  const subscribe = useCallback(
    (listener: () => void) => {
      const stops = each.map((viewId) => pageHost.watch(viewId, listener));
      return () => stops.forEach((stop) => stop());
    },
    [each]
  );
  useSyncExternalStore(subscribe, () =>
    each.reduce((sum, viewId) => sum + pageHost.version(viewId), 0)
  );
}

/**
 * Whether main serves `url` from this window's own daemon (a Biorouter application). `undefined`
 * while it is being asked: nothing is loaded, and nothing is said of the address, until then.
 */
export function useManagedApp(url: string | null): boolean | undefined {
  const [answer, setAnswer] = useState<{ url: string; managed: boolean } | null>(null);
  useEffect(() => {
    if (url === null) return;
    let current = true;
    const say = (managed: boolean) => {
      if (current) setAnswer({ url, managed });
    };
    const asked = window.electron?.embeddedBrowser?.isManagedAppUrl?.(url);
    if (asked) asked.then((managed) => say(managed === true)).catch(() => say(false));
    else say(false);
    return () => {
      current = false;
    };
  }, [url]);
  return answer && answer.url === url ? answer.managed : undefined;
}

/** A website, a Biorouter application, or a link the person has not opened yet. */
export type WebPlaceKind = 'page' | 'app' | 'link';

/**
 * What a web entry is. Only the person opens a website: a link from anywhere else waits behind
 * **Open here** (BB-02), except an application of this window's own daemon, which main checks.
 */
export function webPlaceKind(
  entry: PanelEntry,
  now: PageNow,
  managed: boolean | undefined
): WebPlaceKind | null {
  if (entry.place.kind !== 'web') return null;
  if (now.state?.managedApp || managed) return 'app';
  if (entry.place.origin !== 'link') return 'page';
  return managed === undefined ? null : 'link';
}

export interface WebPage {
  /** Back, Forward, Reload and Stop. Null for a link that is not opened yet. */
  navigation: BarNavigation | null;
  spec: BarSpec | null;
  /** The row above the page, at most one (panel.md 8.5), and the Chrome import's dialog. */
  rows: ReactNode;
  /** An application's bar has Reload and no Back or Forward. Null while main is asked. */
  kind: WebPlaceKind | null;
  /** An application was built again while the person was using it: `navigation.reload()` shows it. */
  updateReady: boolean;
}

const NOTHING: WebPage = {
  navigation: null,
  spec: null,
  rows: null,
  kind: null,
  updateReady: false,
};

/**
 * What the panel's bar and the rows under it hold for a website or an application (panel.md 8.2,
 * 8.5). The page itself is main's, and `WebPageView` draws its place; this hook draws nothing of
 * it, so it can be called by the panel whatever the tab shows.
 */
export function useWebPage({
  panelKey,
  tab,
  sessionId,
  quoteScope,
  agentSeesPanel = true,
  refreshRevision = 0,
}: {
  panelKey: PanelKey;
  tab: PanelTab | null;
  sessionId?: string;
  /** The `quoteScope` of the composer beside this panel: **Ask about it** in a page goes there. */
  quoteScope?: string;
  /** False where the agent sees no panel: a sub-agent's chat, a saved chat. */
  agentSeesPanel?: boolean;
  /** `useArtifactLiveRefresh`: one more each time the application shown was built again. */
  refreshRevision?: number;
}): WebPage {
  const current = tab ? (tab.entries[tab.index] ?? null) : null;
  const entry = current?.place.kind === 'web' ? current : null;
  const place = entry?.place.kind === 'web' ? entry.place : null;
  const viewId = entry ? pageIdFor(entry) : null;
  const url = place?.url ?? null;
  const now = usePageNow(viewId);
  const { state } = now;
  const managed = useManagedApp(url);
  const kind = entry ? webPlaceKind(entry, now, managed) : null;
  const browser = window.electron?.embeddedBrowser;

  useLayoutEffect(
    () => setPageComposer(panelKey, { sessionId, scope: quoteScope }),
    [panelKey, quoteScope, sessionId]
  );

  // ── Back, Forward, Reload ──
  const tabId = tab?.id ?? null;
  const placesBefore = (tab?.index ?? 0) > 0;
  const placesAfter = tab ? tab.index < tab.entries.length - 1 : false;
  const pageBack = state?.canGoBack ?? false;
  const pageForward = state?.canGoForward ?? false;
  const isLoading = state ? state.isLoading : now.alive;
  const update = useAppUpdate(viewId, state, refreshRevision);
  const { seen } = update;
  const navigation = useMemo<BarNavigation | null>(() => {
    if (!browser || !viewId || !tabId || kind === null || kind === 'link') return null;
    const control = (action: 'back' | 'forward' | 'reload' | 'stop') =>
      void browser.control(viewId, action);
    // The page's own history first, then the tab's (panel.md 3.2). Going somewhere in a tab the
    // agent opened makes it the person's.
    return {
      canGoBack: pageBack || placesBefore,
      canGoForward: pageForward || placesAfter,
      isLoading,
      back: () => {
        if (!pageBack) return panelStore.back(panelKey, tabId);
        pageHost.takenOver(viewId);
        control('back');
      },
      forward: () => {
        if (!pageForward) return panelStore.forward(panelKey, tabId);
        pageHost.takenOver(viewId);
        control('forward');
      },
      reload: () => {
        seen();
        control('reload');
      },
      stop: () => control('stop'),
    };
  }, [
    browser,
    isLoading,
    kind,
    pageBack,
    pageForward,
    panelKey,
    placesAfter,
    placesBefore,
    seen,
    tabId,
    viewId,
  ]);

  // ── Importing from Chrome ── offered on a website the person opened, never in an agent's tab.
  const importStatus = useChromeImportStatus();
  const [importOpen, setImportOpen] = useState(false);
  const [offerAnswered, setOfferAnswered] = useState(false);
  const mayImport = kind === 'page' && tab?.openedBy === 'person';
  const canImport = mayImport && importStatus?.available === true;

  // ── Dictating into an application ──
  const dictation = useAppDictation(kind === 'app' ? viewId : null);

  // ── The bar's Copy and ⋯ ──
  const address = state?.url || url;
  const percent = Math.round((state?.zoomFactor ?? 1) * 100);
  const bookmarked = state?.bookmarked === true;
  const openTarget = url === null ? null : previewOpenTarget(url, state);
  const spec = useMemo<BarSpec | null>(() => {
    if (!viewId || openTarget === null || kind === null) return null;
    const open: BarAction = {
      id: 'open',
      action: 'open',
      label: kind === 'app' ? PREVIEW_COPY.openInBrowserShort : PREVIEW_COPY.openInBrowser,
      run: () => void openInBrowser(openTarget),
    };
    if (kind === 'app') return { more: [open, ...dictation] };
    const copy = {
      label: WEB_PAGE_COPY.copyAddress,
      action: 'copy-link' as const,
      run: (host?: HTMLElement | null) => copyToClipboard(address ?? openTarget, host ?? null),
    };
    if (kind === 'link' || !browser) return { copy, more: [open] };
    const more: BarAction[] = [
      open,
      {
        id: 'find',
        action: 'find',
        label: WEB_PAGE_COPY.find,
        run: () => pageHost.openFind(viewId),
      },
      {
        id: 'zoom-out',
        action: null,
        label: WEB_PAGE_COPY.zoomOut,
        group: 1,
        run: () => void browser.zoom?.(viewId, 'out'),
      },
      {
        id: 'zoom-reset',
        action: null,
        label: WEB_PAGE_COPY.zoomReset(percent),
        group: 1,
        run: () => void browser.zoom?.(viewId, 'reset'),
      },
      {
        id: 'zoom-in',
        action: null,
        label: WEB_PAGE_COPY.zoomIn,
        group: 1,
        run: () => void browser.zoom?.(viewId, 'in'),
      },
      {
        id: 'bookmark',
        action: 'bookmark',
        label: bookmarked ? WEB_PAGE_COPY.removeBookmark : WEB_PAGE_COPY.addBookmark,
        group: 2,
        run: () => void browser.setBookmark?.(viewId, !bookmarked),
      },
      {
        id: 'downloads',
        action: 'downloads',
        label: WEB_PAGE_COPY.showDownloads,
        group: 2,
        run: () => void browser.showDownload?.(viewId),
      },
    ];
    if (canImport) {
      more.push({
        id: 'import',
        action: 'import',
        label: CHROME_IMPORT_COPY.open,
        group: 2,
        run: () => setImportOpen(true),
      });
    }
    more.push({
      id: 'clear-data',
      action: null,
      label: WEB_PAGE_COPY.clearData,
      group: 3,
      run: () =>
        void browser.clearData(viewId).then((cleared) => {
          if (cleared) void browser.control(viewId, 'reload');
        }),
    });
    return { copy, more };
  }, [address, bookmarked, browser, canImport, dictation, kind, openTarget, percent, viewId]);

  if (!entry || !tab || !viewId || url === null) return NOTHING;

  const rows = browser && kind !== null && kind !== 'link' && (
    <>
      <PageNotices
        key={viewId}
        panelKey={panelKey}
        tab={tab}
        viewId={viewId}
        url={url}
        state={state}
        working={now.working}
        findRequest={now.findRequest}
        sessionId={sessionId}
        agentSeesPanel={agentSeesPanel && !panelKey.startsWith('view:')}
        offerImport={mayImport && !offerAnswered && importStatus?.offerFirstUse === true}
        onImport={() => {
          setOfferAnswered(true);
          setImportOpen(true);
        }}
        onOfferAnswered={() => setOfferAnswered(true)}
      />
      {mayImport && (
        <ChromeImportDialog
          open={importOpen}
          onOpenChange={setImportOpen}
          // The page picks up logins it was just given, or loses ones just removed.
          onImported={() => void browser.control(viewId, 'reload')}
        />
      )}
    </>
  );

  return { navigation, spec, rows: rows || null, kind, updateReady: update.ready };
}

/**
 * An application that was built again loads its new version by itself when nothing is being done in
 * it; while the person is, the bar offers the update instead (panel.md 14.5).
 */
function useAppUpdate(
  viewId: string | null,
  state: EmbeddedBrowserState | null,
  revision: number
): { ready: boolean; seen: () => void } {
  const acted = useRef({ viewId, revision, run: 0 });
  const [ready, setReady] = useState<string | null>(null);
  const latest = useRef(revision);
  latest.current = revision;

  useEffect(() => {
    const now = acted.current;
    if (now.viewId !== viewId) {
      // Another page: what was built before it was shown is already in it.
      acted.current = { viewId, revision, run: now.run + 1 };
      setReady(null);
      return;
    }
    if (!viewId || !state || now.revision === revision) return;
    if (!state.managedApp) {
      now.revision = revision;
      return;
    }
    if (state.isLoading || isPageCovered(viewId)) return;
    now.revision = revision;
    const run = ++now.run;
    const say = (reloaded: boolean) => {
      if (acted.current.run === run) setReady(reloaded ? null : viewId);
    };
    void window.electron?.embeddedBrowser
      ?.control(viewId, 'reload-if-idle')
      .then(say)
      .catch(() => say(false));
  }, [revision, state, viewId]);

  const seen = useCallback(() => {
    acted.current.run += 1;
    acted.current.revision = latest.current;
    setReady(null);
  }, []);
  return { ready: ready !== null && ready === viewId, seen };
}

const NO_ACTIONS: BarAction[] = [];

/**
 * **Dictate into this application**, while a field in it has the keyboard (owner decision,
 * 2026-11-10), and the choice to include private terms where the person may make it.
 */
function useAppDictation(viewId: string | null): BarAction[] {
  const [focused, setFocused] = useState<string | null>(null);
  const [privateAllowed, setPrivateAllowed] = useState(false);

  useEffect(() => {
    const ask = window.electron?.dictationAnywherePreviewFocused;
    if (!viewId || isBrowserSurface() || !ask) {
      setFocused(null);
      return;
    }
    let current = true;
    const look = () => {
      // Behind the open menu the page is a picture, and main answers for a page on screen only:
      // the field that had the keyboard a moment ago still has it when the menu goes.
      if (isPageCovered(viewId)) return;
      void ask(viewId)
        .then((yes) => {
          if (current && !isPageCovered(viewId)) setFocused(yes ? viewId : null);
        })
        .catch(() => undefined);
    };
    look();
    const timer = window.setInterval(look, 500);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [viewId]);

  const ready = viewId !== null && focused === viewId;
  useEffect(() => {
    if (!ready) {
      setPrivateAllowed(false);
      return;
    }
    let current = true;
    void crewPrivateTermsAllowed().then((allowed) => {
      if (current) setPrivateAllowed(allowed);
    });
    return () => {
      current = false;
    };
  }, [ready]);

  return useMemo(() => {
    if (!ready || !viewId) return NO_ACTIONS;
    // Main listens to a page on screen only, so it starts once the menu has gone.
    const start = async (includePrivate: boolean) => {
      await whenPageShown(viewId);
      await window.electron?.dictationAnywhereStartPreview?.(viewId, includePrivate);
    };
    const actions: BarAction[] = [
      {
        id: 'dictate',
        action: 'dictate',
        label: DICTATION_ACTIONS.dictateIntoThisApp,
        run: () => void start(false),
      },
    ];
    if (privateAllowed) {
      actions.push({
        id: 'private-terms',
        action: 'private-terms',
        label: DICTATION_ACTIONS.includePrivateTerms,
        run: () =>
          void window.electron
            .showMessageBox({
              type: 'warning',
              title: DICTATION_ACTIONS.includePrivateTerms,
              message: dictationMessage('MSG-PRIVATE-TERMS'),
              buttons: [DICTATION_ACTIONS.include, DICTATION_ACTIONS.publicTermsOnly],
              defaultId: 1,
            })
            .then(({ response }) => start(response === 0)),
      });
    }
    return actions;
  }, [privateAllowed, ready, viewId]);
}
