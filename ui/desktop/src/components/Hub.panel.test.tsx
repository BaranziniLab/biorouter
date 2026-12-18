import React from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * Home's side panel (panel.md 2.2, 6.3 and 11): the button and the key, and what happens to the
 * tabs when the first message starts a chat. The real Hub, composer, panel and store; only what
 * has tests of its own and needs a daemon is stood in for, as in Hub.startFailure.test.tsx.
 */

const { createSession, toastError, viewerProps } = vi.hoisted(() => ({
  createSession: vi.fn(),
  toastError: vi.fn(),
  viewerProps: { current: null as Record<string, unknown> | null },
}));

vi.mock('../sessions', () => ({ createSession }));
vi.mock('../toasts', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../toasts')>()),
  toastError,
}));
vi.mock('./sessions/SessionsInsights', () => ({ SessionInsights: () => null }));
vi.mock('./privacy/PrivacyTiersOffNote', () => ({ PrivacyTiersOffNote: () => null }));
vi.mock('./ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: [],
    getProviders: vi.fn(async () => []),
    read: vi.fn(async () => null),
  }),
}));
vi.mock('./ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    getCurrentModelAndProvider: vi.fn(async () => ({ model: null, provider: null })),
    currentModel: null,
    currentProvider: null,
    currentModelSupportsVision: false,
    currentModelSupportedInputMimeTypes: null,
  }),
}));
vi.mock('../hooks/useDiverge', () => ({ useDiverge: () => ({ diverge: vi.fn() }) }));
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MessageQueue', () => ({ default: () => null }));
vi.mock('./MentionPopover', () => {
  const MentionPopoverMock = React.forwardRef(() => null);
  MentionPopoverMock.displayName = 'MentionPopoverMock';
  return { default: MentionPopoverMock };
});
vi.mock('../api', () => ({
  getSession: vi.fn(async () => ({ data: null })),
  llamacppStatus: vi.fn(async () => ({ data: {} })),
  updateWorkingDir: vi.fn(async () => ({ data: {} })),
}));
// The real panel, and what it was given.
vi.mock('./artifacts/ArtifactViewer', async (importOriginal) => {
  const original = await importOriginal<typeof import('./artifacts/ArtifactViewer')>();
  const Viewer = original.default;
  return {
    ...original,
    default: (props: React.ComponentProps<typeof Viewer>) => {
      viewerProps.current = props as unknown as Record<string, unknown>;
      return <Viewer {...props} />;
    },
  };
});

import Hub from './Hub';
import ArtifactViewer from './artifacts/ArtifactViewer';
import { panelStore, resetPanelStoreForTests } from './artifacts/panel/panelStore';
import {
  activePanelKey,
  requestPanelToggle,
  resetPanelCommands,
} from './artifacts/panel/panelToggleRegistry';
import { pageHost, pageIdFor, resetPageHostForTests } from './artifacts/web/pageHost';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';
import { sendQuotedText } from '../utils/quotedText';
import { ThemeProvider } from '../contexts/ThemeContext';

const file = { kind: 'file' as const, path: '/work/counts.csv' };
const page = { kind: 'web' as const, url: 'https://example.com/docs', origin: 'person' as const };
const chatPlaces = (id: string) =>
  panelStore.get(`chat:${id}`).tabs.map((tab) => tab.entries[tab.index].place);

const renderHome = (setView: React.ComponentProps<typeof Hub>['setView']) =>
  render(<Hub setView={setView} />, { wrapper: ThemeProvider });
const composer = () => screen.getByPlaceholderText('Ask Biorouter anything…');
const send = (text: string) => {
  fireEvent.change(composer(), { target: { value: text } });
  fireEvent.keyDown(composer(), { key: 'Enter' });
};
const showButton = () => screen.getByRole('button', { name: 'Show side panel' });
const panel = () => screen.queryByTestId('artifact-viewer');

beforeEach(() => {
  vi.clearAllMocks();
  viewerProps.current = null;
  localStorage.clear();
  sessionStorage.clear();
  resetComposerDraftsForTests();
  resetPanelStoreForTests();
  // With the store: the page host tells it of moved panels through a listener the reset forgets.
  resetPageHostForTests();
  resetPanelCommands();
  Object.assign(window, {
    appConfig: {
      get: (key: string) => (key === 'BIOROUTER_WORKING_DIR' ? '/work' : undefined),
    },
    electron: {
      platform: 'darwin',
      directoryChooser: vi.fn(async () => ({ canceled: true, filePaths: [] })),
      addRecentDir: vi.fn(),
      logInfo: vi.fn(),
      getPathForFile: vi.fn(() => ''),
      ensureWindowContentWidth: vi.fn(async () => undefined),
      readFilePreview: vi.fn(() => new Promise(() => {})),
      on: vi.fn(),
      off: vi.fn(),
    },
  });
});

describe('the panel on Home', () => {
  it('has no panel until it is asked for, then one empty tab', async () => {
    renderHome(vi.fn());
    expect(panel()).toBeNull();
    expect(showButton()).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(showButton());
    const shown = await screen.findByTestId('artifact-viewer');
    expect(within(shown).getAllByRole('tab')).toHaveLength(1);
    expect(screen.getByTestId('panel-header-button')).toHaveAttribute('aria-controls', shown.id);
    expect(panelStore.get('tab:home').tabs[0].entries[0].place).toEqual({ kind: 'start' });

    fireEvent.click(screen.getByTestId('panel-header-button'));
    await waitFor(() => expect(panel()).toBeNull());
    expect(panelStore.get('tab:home').tabs).toHaveLength(1);
  });

  it('answers the shortcut while it is the page on screen', async () => {
    const home = renderHome(vi.fn());
    expect(activePanelKey()).toBe('tab:home');
    act(() => {
      expect(requestPanelToggle()).toBe(true);
    });
    expect(await screen.findByTestId('artifact-viewer')).toBeInTheDocument();
    home.unmount();
    expect(requestPanelToggle()).toBe(false);
  });

  it('keeps its tabs when Home is left and opened again', async () => {
    const home = renderHome(vi.fn());
    act(() => void panelStore.openPlace('tab:home', file, 'counts.csv'));
    home.unmount();
    renderHome(vi.fn());
    expect(panel()).toBeInTheDocument();
    expect(await screen.findByRole('tab', { name: /counts\.csv/ })).toBeInTheDocument();
  });

  it('sends text quoted from the panel to Home’s composer', async () => {
    renderHome(vi.fn());
    act(() => void panelStore.openPlace('tab:home', file, 'counts.csv'));
    await screen.findByTestId('artifact-viewer');
    const scope = viewerProps.current?.quoteScope as string;
    expect(scope).toBeTruthy();
    expect(viewerProps.current?.sessionId).toBeUndefined();
    expect(viewerProps.current?.onRenderError).toBeUndefined();
    act(
      () =>
        void sendQuotedText({
          source: { sessionId: '', scope, title: 'counts.csv', locator: file.path },
          text: 'gene_a,12',
        })
    );
    expect(screen.getByTestId('quoted-text-chip')).toHaveTextContent('gene_a,12');
  });

  it('gives the button a row of its own only above a stacked panel', async () => {
    const header = () => screen.getByTestId('panel-header-button').closest('[data-preview-area]');
    const width = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1200);
    const wide = renderHome(vi.fn());
    expect(header()).toHaveClass('absolute');
    fireEvent.click(showButton());
    await screen.findByTestId('artifact-viewer');
    expect(wide.container.firstChild).toHaveAttribute('data-preview-layout', 'side');
    expect(header()).toHaveClass('absolute');
    wide.unmount();

    width.mockReturnValue(500);
    const narrow = renderHome(vi.fn());
    await waitFor(() =>
      expect(narrow.container.firstChild).toHaveAttribute('data-preview-layout', 'stack')
    );
    expect(header()).toHaveClass('relative');
    width.mockRestore();
  });
});

describe('the first message from Home', () => {
  it('takes the tabs, the one in front and the width to the chat before it is shown', async () => {
    createSession.mockResolvedValueOnce({ id: 's1' });
    const setView = vi.fn(() => {
      expect(chatPlaces('s1')).toEqual([{ kind: 'start' }, file, expect.objectContaining(page)]);
    });
    renderHome(setView);
    fireEvent.click(showButton());
    act(() => {
      panelStore.openPlace('tab:home', file, 'counts.csv', { newTab: true });
      panelStore.openPlace('tab:home', page, 'Docs', { newTab: true });
      panelStore.resize('tab:home', { width: 512 });
    });
    const home = panelStore.get('tab:home');

    send('What is in these?');
    await waitFor(() => expect(setView).toHaveBeenCalledOnce());
    expect(panelStore.get('chat:s1')).toMatchObject({
      tabs: home.tabs,
      activeTabId: home.activeTabId,
      open: true,
      width: 512,
    });
    expect(panelStore.get('tab:home')).toMatchObject({ tabs: [], open: false });
  });

  it('starts the next chat from Home with an empty panel', async () => {
    createSession.mockResolvedValueOnce({ id: 's1' }).mockResolvedValueOnce({ id: 's2' });
    const setView = vi.fn();
    const first = renderHome(setView);
    act(() => void panelStore.openPlace('tab:home', file, 'counts.csv'));
    send('one');
    await waitFor(() => expect(setView).toHaveBeenCalledTimes(1));
    first.unmount();
    renderHome(setView);
    expect(panel()).toBeNull();
    send('two');
    await waitFor(() => expect(setView).toHaveBeenCalledTimes(2));
    expect(chatPlaces('s1')).toEqual([file]);
    expect(chatPlaces('s2')).toEqual([]);
  });

  it('keeps the panel on Home when the chat does not start', async () => {
    createSession.mockRejectedValueOnce(new Error('offline'));
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    const setView = vi.fn();
    renderHome(setView);
    act(() => {
      panelStore.openPlace('tab:home', file, 'counts.csv');
      panelStore.openPlace('tab:home', page, 'Docs', { newTab: true });
    });
    const before = panelStore.get('tab:home');
    send('What is in these?');
    await waitFor(() => expect(toastError).toHaveBeenCalledOnce());
    expect(panelStore.get('tab:home')).toBe(before);
    expect(panel()).toBeInTheDocument();
    expect(setView).not.toHaveBeenCalled();
    consoleError.mockRestore();
  });
});

describe('a website opened on Home', () => {
  /** Main's side of the Biorouter Browser: the pages it holds, by id. */
  function installBrowser() {
    const held = new Set<string>();
    const browser = {
      isManagedAppUrl: vi.fn(async () => false),
      create: vi.fn(async (viewId: string, url: string) => {
        held.add(viewId);
        return {
          url,
          title: 'Docs',
          managedApp: false,
          sourceRevision: '1:0',
          canGoBack: false,
          canGoForward: false,
          isLoading: false,
          error: null,
          site: null,
          answer: null,
          local: false,
        };
      }),
      bind: vi.fn(async (_viewId: string, _binding: unknown) => {}),
      release: vi.fn(async () => {}),
      destroy: vi.fn(async (viewId: string) => void held.delete(viewId)),
      navigate: vi.fn(async () => true),
      control: vi.fn(async () => true),
      setBounds: vi.fn(async () => {}),
      setVisible: vi.fn(async () => {}),
      onState: vi.fn(() => () => {}),
      onOpened: vi.fn(() => () => {}),
      onShortcut: vi.fn(() => () => {}),
      claim: vi.fn(async () => true),
      suggest: vi.fn(async () => []),
    };
    Object.assign(window.electron as object, { embeddedBrowser: browser });
    return { browser, held };
  }
  const homePage = () => pageIdFor(panelStore.get('tab:home').tabs[0].entries[0]) as string;

  // The chat strip has said which chats are open here only once one was shown.
  it.each([
    ['the first chat of this window', null],
    ['another chat open', ['old']],
  ])('goes to the chat as the page it is, with %s', async (_name, open) => {
    const { browser, held } = installBrowser();
    if (open) panelStore.retainOpenChats(open, ['t-old']);
    createSession.mockResolvedValueOnce({ id: 's1' });
    const setView = vi.fn();
    const home = renderHome(setView);
    act(() => void panelStore.openPlace('tab:home', page, 'Docs'));
    const viewId = homePage();
    await waitFor(() => expect(pageHost.isAlive(viewId)).toBe(true));
    expect(browser.bind).toHaveBeenLastCalledWith(
      viewId,
      expect.objectContaining({ sessionId: null })
    );

    send('What does this say?');
    await waitFor(() => expect(setView).toHaveBeenCalledOnce());
    const chat = viewerProps.current as unknown as React.ComponentProps<typeof ArtifactViewer>;
    home.unmount();
    // The strip changes once more before it has the new chat.
    if (open) act(() => panelStore.retainOpenChats(open, ['t-old']));
    render(<ArtifactViewer {...chat} panelKey="chat:s1" />, { wrapper: ThemeProvider });
    act(() => panelStore.retainOpenChats([...(open ?? []), 's1'], ['t-old', 't-new']));

    await waitFor(() => expect(browser.create).toHaveBeenCalledTimes(2));
    expect(browser.create.mock.calls.map(([id]) => id)).toEqual([viewId, viewId]);
    expect(browser.destroy).not.toHaveBeenCalled();
    expect(browser.navigate).not.toHaveBeenCalled();
    expect([...held]).toEqual([viewId]);
    expect(browser.bind).toHaveBeenLastCalledWith(
      viewId,
      expect.objectContaining({ sessionId: 's1' })
    );

    // It is the chat's from here: closing the chat ends it.
    act(() => panelStore.retainOpenChats(['old'], ['t-old']));
    expect(browser.destroy).toHaveBeenCalledWith(viewId);
  });

  it('stays on Home as it is when the chat does not start', async () => {
    const { browser, held } = installBrowser();
    createSession.mockRejectedValueOnce(new Error('offline'));
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    renderHome(vi.fn());
    act(() => void panelStore.openPlace('tab:home', page, 'Docs'));
    const viewId = homePage();
    await waitFor(() => expect(pageHost.isAlive(viewId)).toBe(true));
    send('What does this say?');
    await waitFor(() => expect(toastError).toHaveBeenCalledOnce());
    expect([...held]).toEqual([viewId]);
    expect(browser.create).toHaveBeenCalledOnce();
    consoleError.mockRestore();
  });
});
