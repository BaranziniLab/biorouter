import { useLayoutEffect, useState, type ComponentProps } from 'react';
import { act } from '@testing-library/react';
import { beforeEach, vi } from 'vitest';
import type {
  EmbeddedBrowserBookmark,
  EmbeddedBrowserShortcut,
  EmbeddedBrowserState,
  EmbeddedBrowserSuggestion,
} from '../../../browser/types';
import type { CommandId } from '../../../shortcuts/registry';
import PanelViewer from '../ArtifactViewer';
import type { ArtifactSource } from '../artifactTypes';
import { resetPageHostForTests } from '../web/pageHost';
import { resetShownEntriesForTests } from '../viewers/viewerEntry';
import { resetContentCacheForTests } from './contentCache';
import { resetPanelStoreForTests } from './panelStore';
import { openSourceInPanel } from './usePanel';

/** For tests that draw the whole side panel. Importing it gives each test a new, empty panel. */

/**
 * The chat whose side panel this test draws: a new chat for each test, so a viewer an earlier
 * test left mounted (one that timed out) draws its own chat and not this one.
 */
export let TEST_PANEL: `chat:${string}` = 'chat:viewer-test-0';
let serial = 0;

beforeEach(() => {
  resetPanelStoreForTests();
  resetContentCacheForTests();
  resetShownEntriesForTests();
  resetPageHostForTests();
  TEST_PANEL = `chat:viewer-test-${++serial}`;
});

type ViewerProps = ComponentProps<typeof PanelViewer>;

/**
 * The panel as a live chat shows it: `artifact` opened in the chat's panel the way BaseChat opens
 * a card from the transcript, and the viewer drawing that panel's tabs from the store.
 */
export function ArtifactViewer({
  artifact,
  surface = 'chat',
  ...props
}: Omit<ViewerProps, 'panelKey' | 'surface'> & {
  artifact: ArtifactSource | null;
  surface?: ViewerProps['surface'];
}) {
  // The chat this viewer mounted with stays its chat.
  const [panelKey] = useState(() => TEST_PANEL);
  useLayoutEffect(() => {
    if (artifact) openSourceInPanel(panelKey, artifact);
  }, [artifact, panelKey]);
  return <PanelViewer panelKey={panelKey} surface={surface} {...props} />;
}

/** What main reports of a page at `url`. */
export const pageState = (url: string): EmbeddedBrowserState => ({
  url,
  title: 'Page',
  managedApp: false,
  sourceRevision: '1:0',
  canGoBack: true,
  canGoForward: false,
  isLoading: false,
  error: null,
  site: null,
  answer: null,
  local: false,
});

/**
 * Main's side of the panel, all of it: pages, folders (`files` names each folder's) and files that
 * all read "hello". Without `desktop`, what `biorouter serve` has.
 */
export function installPanelDesktop({
  desktop = true,
  files = {},
  pages = [],
  bookmarks = [],
}: {
  desktop?: boolean;
  files?: Record<string, string[]>;
  /** The browser's own history. */
  pages?: EmbeddedBrowserSuggestion[];
  bookmarks?: EmbeddedBrowserBookmark[];
} = {}) {
  let shortcut: ((payload: EmbeddedBrowserShortcut) => void) | undefined;
  const pushes = new Set<(payload: { viewId: string; state: EmbeddedBrowserState }) => void>();
  const browser = {
    create: vi.fn(async (_viewId: string, url: string) => pageState(url)),
    isManagedAppUrl: vi.fn(async () => false),
    onState: vi.fn(
      (listener: (payload: { viewId: string; state: EmbeddedBrowserState }) => void) => {
        pushes.add(listener);
        return () => pushes.delete(listener);
      }
    ),
    onShortcut: vi.fn((listener: typeof shortcut) => {
      shortcut = listener;
      return () => {};
    }),
    bind: vi.fn(async () => {}),
    setBounds: vi.fn(async () => {}),
    setVisible: vi.fn(async () => {}),
    release: vi.fn(async () => {}),
    destroy: vi.fn(async () => {}),
    control: vi.fn(async () => true),
    navigate: vi.fn(async (_viewId: string, _url: string) => true),
    searchEngine: vi.fn(async () => null),
    suggest: vi.fn(async (_typed: string) => pages),
    bookmarks: vi.fn(async () => bookmarks),
  };
  const panelFiles = {
    list: vi.fn(async (path: string) =>
      files[path]
        ? {
            found: true,
            path,
            entries: files[path].map((name) => ({
              name,
              path: `${path}/${name}`,
              isDirectory: false,
              size: 10,
              modifiedAt: 0,
            })),
            truncated: false,
          }
        : { found: false, path }
    ),
    resolve: vi.fn(async (typed: string, base: string | null) =>
      typed.startsWith('/') ? typed : `${base}/${typed}`
    ),
    watch: vi.fn(async () => {}),
    unwatch: vi.fn(async () => {}),
    onChanged: vi.fn(() => () => {}),
    choose: vi.fn(async (_kind: 'file' | 'folder', _from?: string): Promise<string | null> => null),
    grantDropped: vi.fn(async (file: File): Promise<string | null> => `/dropped/${file.name}`),
  };
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      platform: 'darwin',
      on: vi.fn(() => () => {}),
      readArtifactFile: vi.fn(async (path: string) => ({
        kind: 'text',
        title: path.split('/').pop(),
        path,
        mimeType: 'text/plain',
        text: 'hello\n',
        size: 6,
        found: true,
      })),
      prepareArtifactHtml: vi.fn(async ({ html }: { html: string }) => ({ html })),
      ...(desktop ? { embeddedBrowser: browser, panelFiles } : {}),
    },
  });
  return {
    browser,
    panelFiles,
    key: (viewId: string, action: 'focus-address' | 'find' | 'close-tab' | CommandId) =>
      act(async () =>
        shortcut?.(
          action === 'focus-address' || action === 'find' || action === 'close-tab'
            ? { viewId, action }
            : { viewId, action: 'command', command: action }
        )
      ),
    report: (viewId: string, state: EmbeddedBrowserState) =>
      act(async () => {
        for (const push of pushes) push({ viewId, state });
      }),
  };
}
