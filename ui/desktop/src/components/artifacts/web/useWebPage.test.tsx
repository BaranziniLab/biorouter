import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EmbeddedBrowserState } from '../../../browser/types';
import { onQuotedText } from '../../../utils/quotedText';
import { BROWSER_SURFACE_MARKER } from '../../../utils/surface';
import { resetChromeImportStatusForTests } from '../../browser/chromeImport/useChromeImportStatus';
import { DICTATION_ACTIONS, dictationMessage } from '../../dictation/copy';
import { PREVIEW_COPY } from '../copy';
import { currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import type { PanelKey, PanelPlace } from '../panel/panelTypes';
import { usePanel } from '../panel/usePanel';
import { resetPageCoverForTests } from './pageCover';
import { handleAsk } from './pageEvents';
import { pageHost, pageIdFor, resetPageHostForTests } from './pageHost';
import { useWebPage, WEB_PAGE_COPY as COPY } from './useWebPage';
import { WebPageView } from './WebPageView';

/**
 * A website or an application in the panel: what its bar and its menu hold, when its page loads,
 * and where Back, Forward and **Open in default browser** go (panel.md 8.2, 13). The panel's own
 * bar is the shell's, so a plain one stands in for it: a button per control.
 */

const privateTerms = vi.hoisted(() => ({ allowed: false }));
vi.mock('../../dictation/CrewDictationButton', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../dictation/CrewDictationButton')>()),
  crewPrivateTermsAllowed: vi.fn(async () => privateTerms.allowed),
}));
vi.mock('../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({ currentProvider: 'baseten' }),
}));
vi.mock('../../ConfigContext', () => {
  const getProviders = async () => [
    { name: 'baseten', resolved_tier: 'public', metadata: { display_name: 'Baseten' } },
  ];
  return { useConfig: () => ({ getProviders }) };
});
const clipboard = vi.hoisted(() => ({ write: vi.fn(async () => true) }));
vi.mock('../../../utils/clipboard', () => ({ copyToClipboard: clipboard.write }));
const external = vi.hoisted(() => ({ open: vi.fn(async () => true) }));
vi.mock('../../../utils/openInBrowser', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../utils/openInBrowser')>()),
  openInBrowser: external.open,
}));

const KEY: PanelKey = 'chat:s1';
const SITE = 'https://example.com/';
const APP = 'http://127.0.0.1:51851/apps/app-a/';

function stateAt(url: string, extra: Partial<EmbeddedBrowserState> = {}): EmbeddedBrowserState {
  return {
    url,
    title: 'Page',
    managedApp: false,
    sourceRevision: '1:0',
    canGoBack: false,
    canGoForward: false,
    isLoading: false,
    error: null,
    site: null,
    answer: null,
    local: false,
    ...extra,
  };
}

function installBrowser(
  options: { state?: Partial<EmbeddedBrowserState>; managed?: string[]; fails?: boolean } = {}
) {
  const pushes = new Set<(payload: { viewId: string; state: EmbeddedBrowserState }) => void>();
  const browser = {
    create: vi.fn(async (_viewId: string, url: string, _managedOnly?: boolean) =>
      options.fails ? null : stateAt(url, options.state)
    ),
    isManagedAppUrl: vi.fn(async (url: string) => options.managed?.includes(url) === true),
    onState: vi.fn(
      (listener: (payload: { viewId: string; state: EmbeddedBrowserState }) => void) => {
        pushes.add(listener);
        return () => pushes.delete(listener);
      }
    ),
    bind: vi.fn(async () => {}),
    setBounds: vi.fn(async () => {}),
    setVisible: vi.fn(async (_viewId: string, _visible: boolean) => {}),
    release: vi.fn(async () => {}),
    destroy: vi.fn(async () => {}),
    control: vi.fn(async (_viewId: string, _action: string) => true),
    navigate: vi.fn(async (_viewId: string, _url: string) => true),
    clearData: vi.fn(async () => true),
    zoom: vi.fn(async () => 1.1),
    stopFind: vi.fn(async () => {}),
    setBookmark: vi.fn(async () => true),
    showDownload: vi.fn(async () => true),
  };
  const focused = { value: false };
  const electron = {
    platform: 'darwin',
    embeddedBrowser: browser,
    dictationAnywherePreviewFocused: vi.fn(async () => focused.value),
    dictationAnywhereStartPreview: vi.fn(async () => true),
    showMessageBox: vi.fn(async () => ({ response: 0 })),
  };
  Object.defineProperty(window, 'electron', { configurable: true, value: electron });
  return {
    browser,
    electron,
    focused,
    report: (viewId: string, state: EmbeddedBrowserState) =>
      act(async () => {
        for (const push of pushes) push({ viewId, state });
      }),
  };
}

type Extra = Partial<Parameters<typeof useWebPage>[0]>;

/** The panel with the tab in front, and a button for everything its bar would hold. */
function Panel({ panelKey = KEY, ...extra }: Extra) {
  const panel = usePanel(panelKey);
  const tab = panel.tabs.find((item) => item.id === panel.activeTabId) ?? null;
  const page = useWebPage({ panelKey, tab, sessionId: 's1', ...extra });
  const entry = currentEntry(tab ?? undefined);
  const { navigation, spec } = page;
  return (
    <>
      <div data-testid="kind">{page.kind ?? 'none'}</div>
      {page.updateReady && <button onClick={() => navigation?.reload()}>Update</button>}
      {navigation && (
        <>
          <button disabled={!navigation.canGoBack} onClick={navigation.back}>
            Back
          </button>
          <button disabled={!navigation.canGoForward} onClick={navigation.forward}>
            Forward
          </button>
          {navigation.isLoading ? (
            <button onClick={navigation.stop}>Stop</button>
          ) : (
            <button onClick={navigation.reload}>Reload</button>
          )}
        </>
      )}
      {spec?.copy && <button onClick={() => void spec.copy?.run()}>{spec.copy.label}</button>}
      <ul>
        {spec?.more?.map((action) => (
          <li key={action.id} data-id={action.id} data-group={action.group ?? 0}>
            <button onClick={action.run}>{action.label}</button>
          </li>
        ))}
      </ul>
      {page.rows}
      {entry?.place.kind === 'web' && tab && (
        <WebPageView panelKey={panelKey} tabId={tab.id} entry={entry} isResizing={false} />
      )}
    </>
  );
}

function open(place: Extract<PanelPlace, { kind: 'web' }>, by: 'person' | 'agent' = 'person') {
  let tabId = '';
  act(() => {
    ({ tabId } = panelStore.openPlace(KEY, place, place.url, { by }));
  });
  const tab = () => panelStore.get(KEY).tabs.find((item) => item.id === tabId)!;
  return { tabId, tab, viewId: pageIdFor(currentEntry(tab())!)! };
}

const site = (url = SITE) => ({ kind: 'web', url, origin: 'person' }) as const;
const button = (name: string | RegExp) => screen.getByRole('button', { name });
const menu = () =>
  [...document.querySelectorAll('li')].map((item) => [
    item.dataset.id,
    Number(item.dataset.group),
    item.textContent,
  ]);

async function mount(extra: Extra = {}) {
  let result!: ReturnType<typeof render>;
  await act(async () => {
    result = render(<Panel {...extra} />);
  });
  return result;
}

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  resetPageHostForTests();
  resetPageCoverForTests();
  resetChromeImportStatusForTests();
  privateTerms.allowed = false;
});

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  resetPanelStoreForTests();
  resetPageHostForTests();
  resetPageCoverForTests();
  vi.clearAllMocks();
});

describe('a website', () => {
  it('has Back, Forward and Reload, Copy address, and the menu of a website in its order', async () => {
    const { browser, report } = installBrowser();
    const { viewId } = open(site());
    await mount();
    expect(browser.create).toHaveBeenCalledExactlyOnceWith(viewId, SITE);
    expect(screen.getByTestId('kind')).toHaveTextContent('page');
    expect(button('Back')).toBeDisabled();
    expect(button('Forward')).toBeDisabled();
    expect(menu()).toEqual([
      ['open', 0, 'Open in default browser'],
      ['find', 0, 'Find in page'],
      ['zoom-out', 1, 'Zoom out'],
      ['zoom-reset', 1, 'Actual size (100%)'],
      ['zoom-in', 1, 'Zoom in'],
      ['bookmark', 2, 'Add bookmark'],
      ['downloads', 2, 'Show downloads'],
      ['clear-data', 3, COPY.clearData],
    ]);

    await report(viewId, stateAt(`${SITE}next`, { zoomFactor: 1.25, bookmarked: true }));
    await userEvent.click(button(COPY.copyAddress));
    expect(clipboard.write).toHaveBeenCalledWith(`${SITE}next`, null);
    await userEvent.click(button('Actual size (125%)'));
    expect(browser.zoom).toHaveBeenCalledWith(viewId, 'reset');
    await userEvent.click(button(COPY.removeBookmark));
    expect(browser.setBookmark).toHaveBeenCalledWith(viewId, false);
    await userEvent.click(button(COPY.showDownloads));
    expect(browser.showDownload).toHaveBeenCalledWith(viewId);
    await userEvent.click(button(COPY.find));
    expect(screen.getByRole('textbox', { name: COPY.find })).toHaveFocus();
    await userEvent.click(button(COPY.clearData));
    expect(browser.clearData).toHaveBeenCalledWith(viewId);
    await waitFor(() => expect(browser.control).toHaveBeenCalledWith(viewId, 'reload'));
  });

  it('keeps its page when the panel stops showing it, and attaches to it again', async () => {
    const { browser } = installBrowser();
    const { viewId } = open(site());
    const first = await mount();
    expect(browser.setVisible).toHaveBeenLastCalledWith(viewId, true);
    first.unmount();
    expect(browser.release).toHaveBeenCalledWith(viewId);
    expect(browser.destroy).not.toHaveBeenCalled();
    await mount();
    expect(browser.create).toHaveBeenLastCalledWith(viewId, SITE);
    expect(browser.navigate).not.toHaveBeenCalled();
  });

  it('loads its link again when the person clicks it again, after the page moved on', async () => {
    const { browser, report } = installBrowser();
    const { viewId } = open(site());
    await mount();
    await report(viewId, stateAt(`${SITE}next`));
    expect(browser.navigate).not.toHaveBeenCalled();
    await act(async () => {
      panelStore.openPlace(KEY, site(), SITE);
    });
    expect(browser.navigate.mock.calls).toEqual([[viewId, SITE]]);
  });

  it('shows Stop while it loads', async () => {
    const { browser, report } = installBrowser();
    const { viewId } = open(site());
    await mount();
    await report(viewId, stateAt(SITE, { isLoading: true }));
    await userEvent.click(button('Stop'));
    expect(browser.control).toHaveBeenLastCalledWith(viewId, 'stop');
    await report(viewId, stateAt(SITE));
    await userEvent.click(button('Reload'));
    expect(browser.control).toHaveBeenLastCalledWith(viewId, 'reload');
  });

  it('Back uses the page’s own history first, then the tab’s', async () => {
    const { browser, report } = installBrowser();
    const { tabId } = open(site('https://first.test/'));
    act(() => panelStore.navigate(KEY, tabId, site('https://second.test/'), 'Second'));
    const second = pageIdFor(currentEntry(panelStore.get(KEY).tabs[0])!)!;
    await mount();
    await report(second, stateAt('https://second.test/a', { canGoBack: true }));
    await userEvent.click(button('Back'));
    expect(browser.control).toHaveBeenLastCalledWith(second, 'back');
    expect(panelStore.get(KEY).tabs[0].index).toBe(1);

    await report(second, stateAt('https://second.test/', { canGoForward: true }));
    expect(button('Back')).toBeEnabled();
    await userEvent.click(button('Back'));
    expect(panelStore.get(KEY).tabs[0].index).toBe(0);
    // The first page has nowhere to go; its tab does.
    expect(button('Back')).toBeDisabled();
    await userEvent.click(button('Forward'));
    expect(panelStore.get(KEY).tabs[0].index).toBe(1);
  });

  it('Back in a tab the agent opened makes it the person’s', async () => {
    const { report } = installBrowser();
    const { tab, viewId } = open(
      { kind: 'web', url: SITE, origin: 'agent', viewId: 'agent-1' },
      'agent'
    );
    act(() =>
      pageHost.track({
        viewId,
        key: KEY,
        entryId: currentEntry(tab())!.id,
        url: SITE,
        agent: true,
        alive: true,
      })
    );
    await mount();
    await report(viewId, stateAt(`${SITE}b`, { canGoBack: true, site: 'example.com' }));
    expect(screen.queryByTestId('page-site-ask')).toBeNull();
    await userEvent.click(button('Back'));
    expect(tab().openedBy).toBe('person');
    expect(screen.getByTestId('page-site-ask')).toBeInTheDocument();
  });

  it('opens where it is now in the default browser, never an application it moved itself to', async () => {
    const { report } = installBrowser();
    const { viewId } = open(site('https://example.org/start'));
    await mount();
    await report(viewId, stateAt('https://example.org/next'));
    await userEvent.click(button(PREVIEW_COPY.openInBrowser));
    expect(external.open).toHaveBeenLastCalledWith('https://example.org/next');
    await report(viewId, stateAt('http://127.0.0.1:1/apps/app-b/'));
    await userEvent.click(button(PREVIEW_COPY.openInBrowser));
    expect(external.open).toHaveBeenLastCalledWith('https://example.org/start');
  });

  it('says so where the page could not be made, and offers the browser', async () => {
    installBrowser({ fails: true });
    open(site());
    await mount();
    expect(screen.getByText(PREVIEW_COPY.pageUnavailable)).toBeInTheDocument();
    await userEvent.click(button(PREVIEW_COPY.openInBrowserShort));
    expect(external.open).toHaveBeenCalledWith(SITE);
  });

  it('has an address to copy and the browser to open it in where there is no Biorouter Browser', async () => {
    Object.defineProperty(window, 'electron', { configurable: true, value: {} });
    open(site());
    await mount();
    expect(screen.queryByRole('button', { name: 'Reload' })).toBeNull();
    expect(button(COPY.copyAddress)).toBeInTheDocument();
    expect(menu().map(([id]) => id)).toEqual(['open']);
  });
});

describe('a link the person has not opened', () => {
  it('loads nothing until Open here, and has no Back, Forward or Reload', async () => {
    const { browser } = installBrowser();
    const { tab } = open({ kind: 'web', url: SITE, origin: 'link' });
    await mount();
    expect(screen.getByTestId('kind')).toHaveTextContent('link');
    // Its address is in the bar, said once.
    expect(screen.getByTestId('artifact-external-page')).not.toHaveTextContent(SITE);
    expect(browser.create).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: 'Back' })).toBeNull();
    expect(menu()).toEqual([['open', 0, 'Open in default browser']]);
    await userEvent.click(button(COPY.copyAddress));
    expect(clipboard.write).toHaveBeenCalledWith(SITE, null);

    await userEvent.click(screen.getByTestId('artifact-open-here'));
    expect(currentEntry(tab())!.place).toEqual({ kind: 'web', url: SITE, origin: 'person' });
    expect(tab().entries).toHaveLength(1);
    await waitFor(() => expect(browser.create).toHaveBeenCalledTimes(1));
    expect(button('Reload')).toBeInTheDocument();
  });

  it('is not drawn as either while main is asked whose address it is', async () => {
    const { browser } = installBrowser();
    browser.isManagedAppUrl.mockImplementation(() => new Promise(() => {}));
    open({ kind: 'web', url: APP, origin: 'link' });
    await mount();
    expect(screen.getByTestId('kind')).toHaveTextContent('none');
    expect(screen.queryByTestId('artifact-external-page')).toBeNull();
    expect(browser.create).not.toHaveBeenCalled();
  });
});

describe('an application of this window’s own daemon', () => {
  const asApp = { state: { managedApp: true }, managed: [APP] };

  it('opens without asking, as an application only, with Reload and a menu of its own', async () => {
    const { browser, report } = installBrowser(asApp);
    const { viewId } = open({ kind: 'web', url: APP, origin: 'link' });
    await mount();
    expect(browser.create).toHaveBeenCalledExactlyOnceWith(viewId, APP, true);
    expect(screen.getByTestId('kind')).toHaveTextContent('app');
    expect(button('Reload')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: COPY.copyAddress })).toBeNull();
    expect(menu()).toEqual([['open', 0, 'Open in browser']]);
    // A page can write its own address: the browser is given the application that was opened.
    await report(viewId, stateAt('http://127.0.0.1:51851/apps/app-b/', { managedApp: true }));
    await userEvent.click(button('Open in browser'));
    expect(external.open).toHaveBeenLastCalledWith(APP);
  });

  it('loads a new build by itself when it can, and offers it when the person is working', async () => {
    const { browser } = installBrowser(asApp);
    open(site(APP));
    const { rerender } = await mount({ refreshRevision: 1 });
    expect(browser.control).not.toHaveBeenCalled();
    await act(async () => rerender(<Panel refreshRevision={2} />));
    expect(browser.control).toHaveBeenCalledExactlyOnceWith(expect.any(String), 'reload-if-idle');
    expect(screen.queryByRole('button', { name: 'Update' })).toBeNull();

    browser.control.mockResolvedValueOnce(false);
    await act(async () => rerender(<Panel refreshRevision={3} />));
    await userEvent.click(button('Update'));
    expect(browser.control).toHaveBeenLastCalledWith(expect.any(String), 'reload');
    expect(screen.queryByRole('button', { name: 'Update' })).toBeNull();
  });

  it('never reloads a website for a build', async () => {
    const { browser } = installBrowser();
    open(site());
    const { rerender } = await mount({ refreshRevision: 1 });
    await act(async () => rerender(<Panel refreshRevision={2} />));
    expect(browser.control).not.toHaveBeenCalled();
  });
});

/**
 * **Dictate into this application** (S15, PR-28). Owner decisions, 2026-11-10: it is not there
 * while nothing in the application has the keyboard, and it works whether or not **Dictate into
 * other apps** is on, so the preview never asks for that switch.
 */
describe('Dictate into this application', () => {
  const asApp = { state: { managedApp: true }, managed: [APP] };
  const DICTATE = DICTATION_ACTIONS.dictateIntoThisApp;

  it('is there only while a field in the application has the keyboard', async () => {
    const { electron, focused } = installBrowser(asApp);
    const { viewId } = open(site(APP));
    await mount();
    await waitFor(() => expect(electron.dictationAnywherePreviewFocused).toHaveBeenCalled());
    expect(menu().map(([id]) => id)).toEqual(['open']);

    focused.value = true;
    const item = await screen.findByRole('button', { name: DICTATE }, { timeout: 2_000 });
    expect(menu().map(([id]) => id)).toEqual(['open', 'dictate']);
    await userEvent.click(item);
    await waitFor(() =>
      expect(electron.dictationAnywhereStartPreview).toHaveBeenCalledWith(viewId, false)
    );

    focused.value = false;
    await waitFor(
      () => expect(screen.queryByRole('button', { name: DICTATE })).not.toBeInTheDocument(),
      { timeout: 2_000 }
    );
  });

  it('asks before private terms are used, and only where the person may use them', async () => {
    privateTerms.allowed = true;
    const { electron, focused } = installBrowser(asApp);
    focused.value = true;
    const { viewId } = open(site(APP));
    await mount();
    const item = await screen.findByRole('button', { name: DICTATION_ACTIONS.includePrivateTerms });
    await userEvent.click(item);
    expect(electron.showMessageBox).toHaveBeenCalledWith(
      expect.objectContaining({
        title: DICTATION_ACTIONS.includePrivateTerms,
        message: dictationMessage('MSG-PRIVATE-TERMS'),
        buttons: [DICTATION_ACTIONS.include, DICTATION_ACTIONS.publicTermsOnly],
        defaultId: 1,
      })
    );
    await waitFor(() =>
      expect(electron.dictationAnywhereStartPreview).toHaveBeenLastCalledWith(viewId, true)
    );
    electron.showMessageBox.mockResolvedValueOnce({ response: 1 });
    await userEvent.click(item);
    await waitFor(() =>
      expect(electron.dictationAnywhereStartPreview).toHaveBeenLastCalledWith(viewId, false)
    );
  });

  it('is not offered on a website, or in a serve browser', async () => {
    const website = installBrowser();
    website.focused.value = true;
    open(site());
    const first = await mount();
    expect(website.electron.dictationAnywherePreviewFocused).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: DICTATE })).toBeNull();
    first.unmount();

    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const served = installBrowser(asApp);
    served.focused.value = true;
    open(site(APP));
    await mount();
    expect(served.electron.dictationAnywherePreviewFocused).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: DICTATE })).toBeNull();
  });
});

describe('what stands around the page', () => {
  it('asks for a site only where the agent sees the panel', async () => {
    const { report } = installBrowser();
    const { viewId } = open(site());
    const { rerender } = await mount();
    await report(viewId, stateAt(SITE, { site: 'example.com' }));
    expect(screen.getByTestId('page-site-ask')).toHaveTextContent(
      'Let the agent read example.com?'
    );
    await act(async () => rerender(<Panel agentSeesPanel={false} />));
    expect(screen.queryByTestId('page-site-ask')).toBeNull();
  });

  it('sends what a page asks about to the composer beside this panel', async () => {
    installBrowser();
    const { viewId } = open(site());
    const quoted = vi.fn();
    const stop = onQuotedText('s1', quoted, () => null, 'pane-1');
    await mount({ quoteScope: 'pane-1' });
    handleAsk({ viewId, title: 'Page', url: SITE, kind: 'text', text: 'Some words.' });
    expect(quoted).toHaveBeenCalledTimes(1);
    stop();
  });

  it('holds nothing for a tab that shows something else', async () => {
    installBrowser();
    act(() => {
      panelStore.openPlace(KEY, { kind: 'file', path: '/a/b.md' }, 'b.md');
    });
    await mount();
    expect(screen.getByTestId('kind')).toHaveTextContent('none');
    expect(screen.queryAllByRole('button')).toEqual([]);
  });
});
