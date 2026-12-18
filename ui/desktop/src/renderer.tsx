import { userActionHeaders } from './utils/userAction';
// Browser compatibility: polyfill Node globals that Electron provides
if (typeof (globalThis as Record<string, unknown>).process === 'undefined') {
  (globalThis as Record<string, unknown>).process = { env: {}, platform: 'darwin', versions: {} };
}

import React, { Suspense, lazy } from 'react';
import ReactDOM from 'react-dom/client';
import { loadCodeFont } from './utils/codeFont';
import { ConfigProvider } from './components/ConfigContext';
import { startFirstRunNoticeCount } from './components/privacy/firstRunNoticeDecision';
import { holdFirstRunNoticeForFirstPage } from './components/privacy/firstRunNoticeHandoff';
import { ErrorBoundary } from './components/ErrorBoundary';
import { client } from './api/client.gen';
import { daemonClientConfig } from './utils/daemonClient';
import { wrapArtifactForBrowser } from './utils/artifactSecurity';
import { prepareArtifactHtml } from './utils/offlineArtifact';
// The marker written below and the helper every provider/model control reads
// are one definition, so the surface cannot be stamped in a spelling nothing
// detects. `utils/surface.ts` imports nothing and touches only `document`, so
// pulling it in here cannot disturb the polyfill above.
import { BROWSER_SURFACE_BODY_CLASS, BROWSER_SURFACE_MARKER } from './utils/surface';
// Development-only self-diagnosis for the "app doesn't scale with the window"
// impostor. Like `utils/surface`, this module has no top-level side effects and
// touches no global at import time, so it cannot disturb the polyfill above.
import { installViewportPinWarning } from './utils/viewportPin';
import { readRegistryDownload } from './utils/registryDownloadResult';
import { openAppInThisBrowser } from './utils/appLaunchLink';
import { exportAppInThisBrowser } from './utils/appExportRequest';
import { clearRetiredDictationSettings } from './utils/retiredDictationSettings';
import { migrateLegacyFontSize } from './hooks/useFontSize';
import { installFnGestureClient } from './components/dictation/fnGestureClient';
import { installIndicatorReporter } from './components/dictation/indicatorReport';

const App = lazy(() => import('./App'));
const DictationCapturePage = lazy(() => import('./components/dictation/DictationCapturePage'));
const DictationReviewCard = lazy(() => import('./components/dictation/DictationReviewCard'));

type HeadlessConfig = {
  apiBaseUrl: string;
  headlessBaseUrl: string;
  secretKey: string;
  appConfig: Record<string, unknown>;
};

declare global {
  interface Window {
    __BIOROUTER_HEADLESS_CONFIG__?: Partial<HeadlessConfig>;
    /** Boot splash controller, defined by the inline script in index.html. */
    __brBootSplash?: { dismiss: () => void; isShown: () => boolean; isGone: () => boolean };
  }
}

/**
 * Tears down the pre-React boot splash once the app has actually mounted.
 *
 * It sits inside the <Suspense> boundary with no props of its own, so React
 * commits it in the same pass as <App> — i.e. exactly when the lazy chunk has
 * resolved and there is a real UI to hand off to. Dismissing any earlier would
 * uncover a blank page.
 */
function DismissBootSplash() {
  React.useEffect(() => {
    window.__brBootSplash?.dismiss();
  }, []);
  return null;
}

function getHeadlessConfig(): HeadlessConfig {
  const params = new URLSearchParams(window.location.search);
  const globalConfig = window.__BIOROUTER_HEADLESS_CONFIG__ ?? {};
  const querySecret = params.get('secret') ?? '';
  const storedSecret = window.sessionStorage?.getItem('biorouter-headless-secret') ?? '';
  const secretKey = globalConfig.secretKey || querySecret || storedSecret;
  const isLocalhost = ['localhost', '127.0.0.1'].includes(window.location.hostname);
  // A page the daemon served itself carries this global (see
  // `crates/biorouter-server/src/routes/web_ui.rs`). That daemon serves the API
  // beside the page, so the address the page is mounted at IS the base: the
  // origin, plus the path a reverse proxy serves it under (issue #402, e.g.
  // JupyterHub's `/user/<name>/proxy/<port>/`). The daemon cannot know that
  // path, since a proxy strips it, but it does know how deep below the mount
  // each request was, and names the mount in a `<base href>`, so the base URI
  // is it. The two fallbacks below are for a page served by something else:
  // the loopback guess names a port the daemon need not be on, and would be
  // meaningless from another machine.
  const servedByDaemon = Boolean(window.__BIOROUTER_HEADLESS_CONFIG__);
  const mountUrl = servedByDaemon
    ? new URL('./', document.baseURI).href.replace(/\/+$/, '')
    : window.location.origin;
  // ⚠ Never from the address bar on a page the daemon served. That page holds
  // the daemon's secret and sends it with every request, so `?api=` or
  // `?headless=` naming another host would hand the secret, and everything the
  // person types, to whoever wrote the link. Any site can send a browser to such
  // a link, and with `--no-token` the shell is served to it.
  const queryBase = (name: string) => (servedByDaemon ? null : params.get(name));
  const apiBaseUrl =
    globalConfig.apiBaseUrl ||
    queryBase('api') ||
    (servedByDaemon
      ? mountUrl
      : isLocalhost
        ? 'http://127.0.0.1:3000'
        : `${window.location.origin}/api`);
  const headlessBaseUrl =
    globalConfig.headlessBaseUrl || queryBase('headless') || `${mountUrl}/headless`;

  if (querySecret) {
    window.sessionStorage?.setItem('biorouter-headless-secret', querySecret);
    params.delete('secret');
    const query = params.toString();
    window.history.replaceState(
      {},
      '',
      `${window.location.pathname}${query ? `?${query}` : ''}${window.location.hash}`
    );
  }

  return {
    apiBaseUrl,
    headlessBaseUrl,
    secretKey: secretKey || 'devkey',
    appConfig: {
      BIOROUTER_API_HOST: apiBaseUrl,
      BIOROUTER_BASE_URL_SHARE: window.location.origin,
      BIOROUTER_PREDEFINED_MODELS: '',
      BIOROUTER_WORKING_DIR: '',
      BIOROUTER_VERSION: 'Headless',
      ...(globalConfig.appConfig ?? {}),
    },
  };
}

const needsHeadlessElectron =
  typeof window.electron === 'undefined' ||
  typeof window.electron.getBiorouterdHostPort !== 'function' ||
  typeof window.electron.getSecretKey !== 'function';

function promptForRemotePath(message: string, defaultValue = '/home/ubuntu'): string | null {
  const selected = window.prompt(message, defaultValue)?.trim();
  return selected || null;
}

/// The secret every request to the interface's own endpoints must carry.
///
/// Those endpoints used to sit in front of the daemon behind no authentication
/// at all. They are daemon routes now, so they take the same `X-Secret-Key` as
/// every other route — and `headlessJson` returns `null` on failure, so without
/// this a `401` is indistinguishable from "no data" and the whole surface fails
/// silently into its local-storage fallback.
let headlessSecretKey = '';

async function headlessJson<T>(
  headlessBaseUrl: string,
  path: string,
  init?: RequestInit
): Promise<T | null> {
  try {
    const response = await fetch(`${headlessBaseUrl}${path}`, {
      ...init,
      headers: { ...(init?.headers ?? {}), 'X-Secret-Key': headlessSecretKey },
    });
    if (!response.ok) return null;
    return (await response.json()) as T;
  } catch {
    return null;
  }
}

async function headlessPost<T>(
  headlessBaseUrl: string,
  path: string,
  body: unknown,
  headers?: Record<string, string>
): Promise<T | null> {
  return headlessJson<T>(headlessBaseUrl, path, {
    method: 'POST',
    headers: { ...headers, 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
}

type HeadlessDirsResponse = { dirs?: string[] };
type HeadlessFilesResponse = { files?: string[] };
type HeadlessOkResponse = { ok?: boolean };
type HeadlessSettingsResponse = { settings?: Record<string, unknown> };
type HeadlessReadFileResponse = {
  filePath: string;
  file: string;
  found: boolean;
  error: string | null;
};
type HeadlessArtifactFileResponse =
  | HeadlessReadFileResponse
  | {
      kind: string;
      title: string;
      path: string;
      found: boolean;
      text?: string;
      mimeType?: string;
      dataUrl?: string;
      dataBase64?: string;
      format?: 'pdf' | 'docx' | 'xlsx' | 'pptx';
      revision?: string;
      extractedText?: string;
      textTruncated?: boolean;
      size?: number;
      entries?: Array<{ name: string; path: string; isDirectory: boolean; size?: number }>;
      error?: string;
    };

// Browser/headless mode: inject browser-safe preload bridges so the app renders without Electron.
if (needsHeadlessElectron || typeof window.appConfig === 'undefined') {
  const headlessConfig = getHeadlessConfig();
  // Published for `headlessJson`, which is module-level and has no other way to
  // reach it. Set before any shim method can run.
  headlessSecretKey = headlessConfig.secretKey;
  document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
  document.body.classList.add(BROWSER_SURFACE_BODY_CLASS);
  if (typeof window.appConfig === 'undefined') {
    (window as unknown as Record<string, unknown>).appConfig = {
      get: (key: string) => headlessConfig.appConfig[key],
      getAll: () => headlessConfig.appConfig,
    };
  }
  if (needsHeadlessElectron) {
    (window as unknown as Record<string, unknown>).electron = {
      getConfig: () => headlessConfig.appConfig,
      hideWindow: () => {},
      getBiorouterdHostPort: async () => headlessConfig.apiBaseUrl,
      getSecretKey: async () => headlessConfig.secretKey,
      // Issue #56 DR-16: a headless/browser surface was not started by the
      // Biorouter app, so it holds no proof of user and every request that
      // would raise a chat's privacy capability fails closed. Chats already on
      // a private model keep working, and switching to a public model still
      // does.
      getUserActionKey: async () => '',
      logInfo: console.info,
      logError: console.error,
      showNotification: () => {},
      showMessageBox: async () => ({ response: 0 }),
      reloadApp: () => window.location.reload(),
      reactReady: () => {},
      openExternal: async (url: string) => {
        window.open(url, '_blank', 'noopener,noreferrer');
      },
      // Applications' "Launch in browser". This tab already is the browser, so
      // the app's one-time launch link goes straight to a new tab (W2-HRD-1).
      openAppInBrowser: (appId: string) =>
        openAppInThisBrowser(headlessConfig.apiBaseUrl, appId, headlessConfig.secretKey),
      // Applications ▸ Export. There is no folder on THIS computer to write into from here, so
      // the daemon's zip is downloaded; nothing is written on the server, and no server path is
      // ever asked for (the generic directoryChooser below prompts for one).
      exportApp: (appId: string, request: unknown) =>
        exportAppInThisBrowser(headlessConfig.apiBaseUrl, headlessConfig.secretKey, appId, request),
      openInChrome: (url: string) => window.open(url, '_blank', 'noopener,noreferrer'),
      fetchMetadata: async (url: string) => {
        const response = await fetch(url);
        return response.text();
      },
      on: () => () => {},
      off: () => {},
      once: () => {},
      emit: () => {},
      removeListener: () => {},
      removeAllListeners: () => {},
      platform: 'linux',
      // Headless/browser mode has no second window to open, but a seeded chat is
      // still the whole point of the call — the caller wants the agent working on
      // this message. Route it into THIS tab rather than silently dropping it,
      // which is what a `() => {}` stub did.
      createChatWindow: (query?: string) => {
        if (!query) return;
        window.dispatchEvent(new CustomEvent('biorouter:open-seeded-chat', { detail: query }));
      },
      createDivergedChatWindow: (
        _workingDir: string | undefined,
        sessionId: string,
        title?: string
      ) => {
        if (!sessionId) return;
        window.dispatchEvent(
          new CustomEvent('biorouter:open-diverged-chat', { detail: { sessionId, title } })
        );
      },
      closeWindow: () => {},
      directoryChooser: async () => {
        const selected = promptForRemotePath('Enter a folder path on the Ubuntu server');
        return selected
          ? { canceled: false, filePaths: [selected] }
          : { canceled: true, filePaths: [] };
      },
      showSaveDialog: async (options?: { defaultPath?: string }) => {
        const selected = promptForRemotePath(
          'Enter a save path on the Ubuntu server',
          options?.defaultPath || '/home/ubuntu'
        );
        return selected ? { canceled: false, filePath: selected } : { canceled: true };
      },
      saveDiagnosticsBundle: async (sessionId: string, archive: ArrayBuffer) => {
        const filename = `diagnostics_${sessionId}.zip`;
        const url = window.URL.createObjectURL(new Blob([archive], { type: 'application/zip' }));
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = filename;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        window.URL.revokeObjectURL(url);
        return { canceled: false, filePath: filename };
      },
      showOpenDialog: async () => {
        const selected = promptForRemotePath('Enter a file or folder path on the Ubuntu server');
        return selected
          ? { canceled: false, filePaths: [selected] }
          : { canceled: true, filePaths: [] };
      },
      selectFileOrDirectory: async (defaultPath?: string) =>
        promptForRemotePath(
          'Enter a file or folder path on the Ubuntu server',
          defaultPath || '/home/ubuntu'
        ),
      getVersion: async () => '0.0.0-browser',
      startPowerSaveBlocker: () => {},
      stopPowerSaveBlocker: () => {},
      setWakelock: async () => false,
      getWakelockState: async () => false,
      setSpellcheck: async () => false,
      getSpellcheckState: async () => false,
      setMenuBarIcon: async () => false,
      getMenuBarIconState: async () => false,
      setDockIcon: async () => false,
      getDockIconState: async () => false,
      openNotificationsSettings: async () => false,
      // Dictation in a browser: the browser owns the microphone permission and
      // asks for it itself, so there is no operating system status to read, no
      // prompt to raise first and no settings page to open (MSG-MIC-BROWSER says
      // where the switch is); no screen lock signal and no update restart to hold.
      dictationMicStatus: async () => 'unknown',
      dictationMicRequest: async () => true,
      dictationOpenMicSettings: async () => false,
      setDictationBusy: () => {},
      onDictationLockScreen: () => () => {},
      getSettings: async () => {
        const result = await headlessJson<HeadlessSettingsResponse>(
          headlessConfig.headlessBaseUrl,
          '/settings'
        );
        if (result?.settings && typeof result.settings === 'object') return result.settings;
        return JSON.parse(window.localStorage.getItem('biorouter-browser-settings') ?? '{}');
      },
      saveSettings: async (settings: unknown) => {
        const result = await headlessPost<HeadlessOkResponse>(
          headlessConfig.headlessBaseUrl,
          '/settings',
          settings
        );
        if (result?.ok === true) return true;
        window.localStorage.setItem('biorouter-browser-settings', JSON.stringify(settings));
        return false;
      },
      // ⚠ There is deliberately no `getBiorouterDir` here (#146). It built
      // `${health.home_dir}/.config/biorouter`, which is a THIRD spelling of
      // the config directory — it honours neither `BIOROUTER_PATH_ROOT` nor
      // `XDG_CONFIG_HOME`, and on Windows names a directory the daemon has
      // never used. It also had no callers: nothing in the app invoked it, and
      // `preload.ts` never declared it, so this shim was answering a question
      // the desktop surface does not ask. Deleting it removes a resolver rather
      // than adding one that would have to be kept in step.
      //
      // ⚠ It cannot simply be pointed at the shared resolver either: this code
      // runs in a BROWSER, against a daemon in another process (often another
      // machine), so it has no access to that daemon's environment. If a caller
      // ever needs this, the answer must come from the daemon — `/health`
      // returns `home_dir` only, so `routes::shell::HealthResponse` would need
      // to report the resolved config dir, which `Paths::config_dir()` already
      // knows.
      getBinaryPath: async (binaryName: string) => binaryName,
      getAllowedExtensions: async () => [],
      ensureDirectory: async (dirPath: string) => {
        const result = await headlessPost<HeadlessOkResponse>(
          headlessConfig.headlessBaseUrl,
          '/fs/ensure-dir',
          { path: dirPath }
        );
        return result?.ok === true;
      },
      listFiles: async (dir: string, extension?: string) => {
        const query = new URLSearchParams({ path: dir });
        if (extension) query.set('extension', extension);
        const result = await headlessJson<HeadlessFilesResponse>(
          headlessConfig.headlessBaseUrl,
          `/fs/list-files?${query.toString()}`
        );
        return Array.isArray(result?.files) ? result.files : [];
      },
      listSkillDirs: async (dir: string) => {
        const result = await headlessJson<HeadlessDirsResponse>(
          headlessConfig.headlessBaseUrl,
          `/fs/list-dirs?path=${encodeURIComponent(dir)}`
        );
        return Array.isArray(result?.dirs) ? result.dirs : [];
      },
      readFile: async (filePath: string) => {
        const result = await headlessJson<HeadlessReadFileResponse>(
          headlessConfig.headlessBaseUrl,
          `/fs/read?path=${encodeURIComponent(filePath)}`
        );
        if (result) return result;
        return {
          file: window.localStorage.getItem(`biorouter-browser-file:${filePath}`) ?? '',
          filePath,
          error: null,
          found: window.localStorage.getItem(`biorouter-browser-file:${filePath}`) !== null,
        };
      },
      readArtifactFile: async (filePath: string) => {
        const result = await headlessJson<HeadlessArtifactFileResponse>(
          headlessConfig.headlessBaseUrl,
          `/fs/artifact?path=${encodeURIComponent(filePath)}`
        );
        if (result && 'kind' in result) {
          if (result.kind === 'document' && result.dataBase64 && result.format) {
            const binary = window.atob(result.dataBase64);
            const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
            const { dataBase64: _encoded, ...metadata } = result;
            return { ...metadata, data: bytes.buffer };
          }
          if (result.kind === 'image' && result.dataBase64) {
            const binary = window.atob(result.dataBase64);
            const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
            const { dataBase64: _encoded, ...metadata } = result;
            return { ...metadata, bytes: bytes.buffer };
          }
          return result;
        }
        const stored = window.localStorage.getItem(`biorouter-browser-file:${filePath}`);
        if (stored !== null) {
          return {
            kind: filePath.endsWith('.html') ? 'html' : 'text',
            title: filePath.split('/').filter(Boolean).pop() || filePath,
            path: filePath,
            mimeType: filePath.endsWith('.html') ? 'text/html' : 'text/plain',
            text: stored,
            size: stored.length,
            found: true,
          };
        }
        return {
          kind: 'error',
          title: filePath.split('/').filter(Boolean).pop() || filePath,
          path: filePath,
          error: 'Could not read artifact in browser mode',
          found: false,
        };
      },
      writeFile: async (filePath: string, content: string) => {
        const result = await headlessPost<HeadlessOkResponse>(
          headlessConfig.headlessBaseUrl,
          '/fs/write',
          { path: filePath, content }
        );
        if (result?.ok === true) return true;
        window.localStorage.setItem(`biorouter-browser-file:${filePath}`, content);
        return false;
      },
      deleteFile: async (filePath: string) => {
        window.localStorage.removeItem(`biorouter-browser-file:${filePath}`);
        const result = await headlessPost<HeadlessOkResponse>(
          headlessConfig.headlessBaseUrl,
          '/fs/delete-file',
          { path: filePath }
        );
        return result?.ok === true;
      },
      deleteDirectory: async (dirPath: string) => {
        const result = await headlessPost<HeadlessOkResponse>(
          headlessConfig.headlessBaseUrl,
          '/fs/delete-dir',
          { path: dirPath }
        );
        return result?.ok === true;
      },
      saveDataUrlToTemp: async (dataUrl: string, id: string) => ({ id, filePath: dataUrl }),
      deleteTempFile: () => {},
      getTempImage: async (filePath: string) => filePath,
      readTempImageAsBase64: async (filePath: string) => ({
        data: filePath.split(',')[1] ?? '',
        mimeType: filePath.match(/^data:([^;]+)/)?.[1] ?? 'application/octet-stream',
      }),
      checkForUpdates: async () => null,
      downloadUpdate: async () => ({ success: false, error: null }),
      installUpdate: async () => ({ ok: false, error: null }),
      restartApp: () => {},
      onUpdaterEvent: () => () => {},
      // A browser cannot know where a dropped file lives on disk -- and the
      // agent runs on the SERVER, so even if it could, that path would name a
      // different machine. Returning `file.name` was actively dangerous: the
      // bare name resolves against the server's working directory, so dropping
      // `results.csv` could hand the agent some *other* `results.csv` that
      // happens to exist there. A wrong answer with no error, which in a
      // biomedical tool is the worst failure mode available.
      //
      // The empty string is the established "no path" sentinel here (see
      // `useFileDrop`, whose tests already exercise it). Callers must treat it
      // as "this surface cannot supply a path" and say so, never fall back to
      // the name. Images are unaffected: they are staged as data URLs and never
      // need a filesystem path at all.
      getPathForFile: (_file: File) => '',
      ensureWindowContentWidth: async (width: number) => ({
        expanded: false,
        width,
        height: window.innerHeight,
      }),
      checkForOllama: async () => false,
      // Must match the CliStatus shape the dependency modal reads; the old
      // `{ installed: false }` had no field in common with it, so every check
      // against it was a read of `undefined`.
      cliStatus: async () => ({
        bundled: null,
        onPath: false,
        pathLocation: null,
        bundledVersion: null,
        pathVersion: null,
        needsUpdate: false,
        brokenOnPath: false,
      }),
      installCli: async () => ({ success: false }),
      launchCli: async () => ({ success: false }),
      createTerminalSession: async () => ({
        success: false,
        error: 'In-app terminal is only available in Electron.',
      }),
      writeTerminalSession: async () => ({ success: false, error: 'No terminal session.' }),
      resizeTerminalSession: async () => ({ success: false, error: 'No terminal session.' }),
      disposeTerminalSession: async () => ({ success: true }),
      onTerminalData: () => () => {},
      onTerminalExit: () => () => {},
      addRecentDir: async () => {},
      openDirectoryInExplorer: async () => {},
      // The page arrives with its host values already written (`openInBrowser` in
      // frameDocument.ts), so the theme needs no second pass here.
      openArtifactInBrowser: async (
        payload: { html: string; title?: string; theme?: 'light' | 'dark' } | string
      ) => {
        const html = typeof payload === 'string' ? payload : payload.html;
        const prepared = await prepareArtifactHtml(html);
        const blob = new Blob([wrapArtifactForBrowser(prepared)], { type: 'text/html' });
        window.open(URL.createObjectURL(blob), '_blank', 'noopener,noreferrer');
        return { ok: true };
      },
      prepareArtifactHtml: async ({ html }: { html: string }) => ({
        html: await prepareArtifactHtml(html),
      }),
      recordWorkflowHash: async () => {},
      hasAcceptedWorkflowBefore: async () => false,
      openBrxtFilePicker: async () =>
        promptForRemotePath('Enter a .brxt bundle path on the Ubuntu server', '/home/ubuntu'),
      validateBrxtBundle: async (filePath: string) =>
        (await headlessPost(headlessConfig.headlessBaseUrl, '/brxt/validate', {
          filePath,
        })) ?? { error: 'Could not validate bundle on the headless server' },
      installBrxtBundle: async (
        filePath: string,
        extensionName: string,
        registrySource:
          | { registryId: string; sourceUrl?: string; expectedExtension?: string }
          | undefined,
        enrollment: import('./types/brxt').BrxtEnrollment
      ) =>
        (await headlessPost(
          headlessConfig.headlessBaseUrl,
          '/brxt/install',
          {
            filePath,
            extensionName,
            registrySource,
            reviewedManifest: enrollment.reviewedManifest,
            reviewedSha256: enrollment.reviewedSha256,
            values: enrollment.values,
          },
          await userActionHeaders()
        )) ?? { success: false, error: 'Could not install bundle on the headless server' },
      uninstallBrxtExtension: async (extensionName: string) =>
        (await headlessPost(headlessConfig.headlessBaseUrl, '/brxt/uninstall', {
          extensionName,
        })) ?? {
          success: false,
          error: 'Could not uninstall extension on the headless server',
        },
      // ⚠ The daemon answers `{ path, error }` with one of the two null, and
      // this used to hand that body through as the declared `{ path } |
      // { error }` — so `'error' in result` read every download as failed and
      // no Browse install ever reached the importer in a browser.
      downloadRegistryAsset: async (url: string) =>
        readRegistryDownload(
          await headlessPost(headlessConfig.headlessBaseUrl, '/registry/download', { url }),
          'Could not download registry asset on the headless server'
        ),
      // No main process to ask, so the page fetches the live catalogue itself.
      // Imported on first use, which keeps the registry module and its bundled
      // snapshot out of the entry chunk. It used to take a URL nobody passes.
      fetchRegistry: async () =>
        (await import('./components/baam/registry')).fetchRegistryInBrowser(),
      installDependency: async () => ({ success: false, error: 'Not available in browser mode' }),
      // Absent from this stub entirely until now, so the dependency modal's calls
      // rejected rather than degrading. Empty list = "nothing to report", which is
      // the honest answer for a server the browser cannot probe.
      checkDependencies: async () => [],
      // No background extension updater in browser mode; the app shell listens
      // for this unconditionally, so the channel must at least exist. It hands
      // back a no-op disposer rather than nothing: the reporter calls what it
      // gets on unmount, so a stub returning `undefined` would work only for as
      // long as that call stays optional-chained.
      onExtensionUpdateEvent: () => () => {},
      dependencyEnvironment: async () => ({ platform: 'linux' }),
    };
  }
}

(async () => {
  // Say so in the console when a DevTools device-metrics override has pinned the
  // viewport, so the next report of "the app doesn't scale with the window" does
  // not cost anyone an hour in the CSS. Development only — `import.meta.env.DEV`
  // is a build-time constant, so the call and the module behind it are dropped
  // from a packaged bundle entirely. Installed BEFORE the daemon handshake below
  // on purpose: a pinned viewport is worth knowing about even on the path where
  // the backend never comes up and this function returns early.
  if (import.meta.env.DEV) {
    installViewportPinWarning();
  }

  // The deleted cloud dictation's provider choice (DD-89). Local only, so it needs no daemon.
  clearRetiredDictationSettings();
  // A Text size saved by 1.94.5 or earlier, under the old key and names, moves to the new ones.
  migrateLegacyFontSize();

  // Check if we're in the launcher view (doesn't need biorouterd connection)
  const isLauncher = window.location.hash === '#/launcher';
  const isCapture = window.location.hash === '#/dictation-capture';
  const isReview = window.location.hash === '#/dictation-review';

  if (!isLauncher) {
    console.log('window created, getting biorouterd connection info');
    const biorouterApiHost = await window.electron.getBiorouterdHostPort();
    if (biorouterApiHost === null) {
      // React never renders on this path, so nothing else would ever take the
      // splash down — the user would be left staring at it behind the alert.
      window.__brBootSplash?.dismiss();
      window.alert('Biorouter couldn’t start its background service.');
      return;
    }
    console.log('connecting at', biorouterApiHost);
    client.setConfig(daemonClientConfig(biorouterApiHost, await window.electron.getSecretKey()));
    // The day-one privacy notice's count starts here, in parallel with the app chunk loading and
    // the first-run page's provider fetch, and the first-run page waits for its answer so the
    // notice and the page arrive together (FR-R4-4). A leaf module: it pulls in no dialog.
    if (!isCapture && !isReview) startFirstRunNoticeCount();
    // And the notice then waits for the splash to leave and the first page to draw before it
    // opens, so a count that wins the race does not put the dialog over the fading mark and
    // an empty ground (FR-R5-1). Declared here, before React renders, because the page that
    // clears it mounts in the same commit as the gate and could not declare it in time.
    if (!isCapture && !isReview) holdFirstRunNoticeForFirstPage();
  }

  if (isCapture || isReview) {
    ReactDOM.createRoot(document.getElementById('root')!).render(
      <Suspense fallback={null}>
        {isCapture ? <DictationCapturePage /> : <DictationReviewCard />}
        <DismissBootSplash />
      </Suspense>
    );
    return;
  }

  // The fn gestures main routes to this window, and this window's dictation activity for the
  // on-screen indicator (macOS desktop; a browser surface's bridge has neither, so both are no-ops).
  if (!isLauncher) {
    installFnGestureClient();
    installIndicatorReporter();
  }

  // Warm the bundled code face before xterm first measures its cells.
  void loadCodeFont();

  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      {/* No fallback element: the boot splash in index.html is already on
          screen and covers this window, so rendering one here would only
          flash a second loader underneath it. */}
      <Suspense fallback={null}>
        <ConfigProvider>
          <ErrorBoundary>
            <App />
          </ErrorBoundary>
        </ConfigProvider>
        <DismissBootSplash />
      </Suspense>
    </React.StrictMode>
  );
})();
