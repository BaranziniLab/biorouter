import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Session } from '../../../api';
import type { EmbeddedBrowserState } from '../../../browser/types';
import { ChatState } from '../../../types/chatState';
import { openInBrowser } from '../../../utils/openInBrowser';
import { stopBrowser } from '../../browser/browserApi';
import { CHROME_IMPORT_COPY } from '../../browser/chromeImport/copy';
import {
  __resetHeldChatModelsForTests,
  holdChatModel,
} from '../../settings/models/pendingChatModel';
import { currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import type { PanelKey } from '../panel/panelTypes';
import {
  PAGE_NOTICE_COPY as COPY,
  PageNotices,
  resetPageNoticesForTests,
  type PageNoticesProps,
} from './PageNotices';
import { pageHost, pageIdFor, resetPageHostForTests } from './pageHost';

/** The row above a page (panel.md 8.5): one at a time, in order, and the line that asks for a site. */

/** The providers as the daemon lists them, and `provider`: what new chats start on. */
const model = vi.hoisted(() => ({
  provider: 'baseten' as string | null,
  getProviders: vi.fn(async () => [
    { name: 'baseten', resolved_tier: 'public', metadata: { display_name: 'Baseten' } },
    { name: 'anthropic', resolved_tier: 'public', metadata: { display_name: 'Anthropic' } },
    { name: 'versa_azure', resolved_tier: 'private', metadata: { display_name: 'Versa' } },
    { name: 'unreachable', metadata: { display_name: 'Unreachable' } },
  ]),
}));
vi.mock('../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({ currentProvider: model.provider }),
}));
vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ getProviders: model.getProviders }),
}));
/** The chats this window holds, by id: empty for one it has not opened. */
const chats = vi.hoisted(() => {
  type Held = { now: Record<string, unknown>; listeners: Set<() => void> };
  const held = new Map<string, Held>();
  const set = (id: string, now: Record<string, unknown>) => {
    const chat: Held = held.get(id) ?? { now: {}, listeners: new Set() };
    chat.now = { ...chat.now, ...now };
    held.set(id, chat);
    chat.listeners.forEach((listener) => listener());
  };
  const controllers = new Map<string, object>();
  const peekController = (id: string) => {
    const chat = held.get(id);
    if (!chat) return undefined;
    if (!controllers.has(id)) {
      controllers.set(id, {
        getSnapshot: () => chat.now,
        subscribe: (listener: () => void) => {
          chat.listeners.add(listener);
          return () => chat.listeners.delete(listener);
        },
      });
    }
    return controllers.get(id);
  };
  const clear = () => {
    held.clear();
    controllers.clear();
  };
  return { set, clear, registry: { peekController } };
});
vi.mock('../../../hooks/chatStreamStore', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../hooks/chatStreamStore')>()),
  useChatStreamRegistry: () => chats.registry,
}));
const daemon = vi.hoisted(() => ({ getSession: vi.fn() }));
vi.mock('../../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../api')>()),
  getSession: daemon.getSession,
}));
vi.mock('../../browser/browserApi', () => ({ stopBrowser: vi.fn(async () => undefined) }));
vi.mock('../../../utils/openInBrowser', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../utils/openInBrowser')>()),
  openInBrowser: vi.fn(async () => true),
}));
vi.mock('../../../toasts', () => ({ toastError: vi.fn() }));

const KEY: PanelKey = 'chat:s1';
const URL_A = 'https://www.ucsf.edu/';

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
    site: 'ucsf.edu',
    answer: null,
    local: false,
    ...extra,
  };
}

const everything: Partial<EmbeddedBrowserState> = {
  error: 'The page did not load.',
  notice: { kind: 'popup-blocked', text: 'This page tried to open a new window.' },
  download: {
    id: 'd',
    filename: 'data.csv',
    receivedBytes: 50,
    totalBytes: 200,
    state: 'progressing',
  },
};

function installBrowser() {
  const browser = {
    create: vi.fn(async (_viewId: string, url: string) => stateAt(url)),
    release: vi.fn(async () => {}),
    destroy: vi.fn(async () => {}),
    bind: vi.fn(async () => {}),
    onState: vi.fn(() => () => {}),
    navigate: vi.fn(async () => true),
    dismissNotice: vi.fn(async () => {}),
    showDownload: vi.fn(async () => true),
    find: vi.fn(async () => true),
    stopFind: vi.fn(async () => {}),
    answerSite: vi.fn(async () => {}),
  };
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: { embeddedBrowser: browser, platform: 'darwin' },
  });
  return browser;
}

/** A website the person opened in `key`, and the props its rows get. */
function page(key: PanelKey = KEY, url = URL_A, by: 'person' | 'agent' = 'person') {
  const { tabId } = panelStore.openPlace(
    key,
    { kind: 'web', url, origin: by, ...(by === 'agent' ? { viewId: 'agent-1' } : {}) },
    url,
    { newTab: true, by }
  );
  const tab = () => panelStore.get(key).tabs.find((item) => item.id === tabId)!;
  const entry = currentEntry(tab())!;
  const viewId = pageIdFor(entry)!;
  pageHost.track({ viewId, key, entryId: entry.id, url, agent: by === 'agent', alive: true });
  const props = (extra: Partial<PageNoticesProps> = {}): PageNoticesProps => ({
    panelKey: key,
    tab: tab(),
    viewId,
    url,
    state: stateAt(url),
    working: false,
    findRequest: 0,
    sessionId: 's1',
    agentSeesPanel: true,
    offerImport: false,
    onImport: vi.fn(),
    onOfferAnswered: vi.fn(),
    ...extra,
  });
  return { tabId, viewId, tab, props };
}

/** A chat bound to `provider`, as its row says. */
const boundTo = (provider: string, privacy_tier: 'public' | 'private' = 'public') => ({
  session: { provider_name: provider, model_config: { model_name: 'm' }, privacy_tier } as Session,
  chatState: ChatState.Idle,
});

/** What `GET /sessions/{id}` adds when a public decision model is what made the chat public. */
const BASIS = {
  kind: 'decisionModel',
  source: 'monitor',
  label: 'Done',
  model: 'joey-1',
  host: 'baseten',
  place: 'Baseten',
  summary: 'monitor "Done" uses joey-1, a Baseten model',
};

/** The providers are read and the rows drawn from them. */
const settled = () => act(async () => undefined);

/** The rows that are drawn, by their test ids. */
const rows = () =>
  [...document.querySelectorAll('.br-page-row')].map((row) => row.getAttribute('data-testid'));

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  resetPageHostForTests();
  resetPageNoticesForTests();
  __resetHeldChatModelsForTests();
  chats.clear();
  model.provider = 'baseten';
  daemon.getSession.mockResolvedValue({ data: {} });
});

afterEach(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  vi.clearAllMocks();
});

describe('one row at a time, in order', () => {
  it('draws the agent, find, what the page did, the line for the site, then the offer', async () => {
    installBrowser();
    const { props } = page();
    const all = { working: true, findRequest: 1, offerImport: true };
    const { rerender } = render(
      <PageNotices {...props({ ...all, state: stateAt(URL_A, everything) })} />
    );
    expect(rows()).toEqual(['page-agent-working']);

    rerender(
      <PageNotices {...props({ ...all, working: false, state: stateAt(URL_A, everything) })} />
    );
    expect(rows()).toEqual(['page-find']);

    const closed = { ...all, working: false, findRequest: 0 };
    rerender(<PageNotices {...props({ ...closed, state: stateAt(URL_A, everything) })} />);
    expect(rows()).toEqual(['embedded-browser-error']);

    const noError = { ...everything, error: null };
    rerender(<PageNotices {...props({ ...closed, state: stateAt(URL_A, noError) })} />);
    expect(rows()).toEqual(['embedded-browser-notice']);

    const onlyDownload = { ...noError, notice: null };
    rerender(<PageNotices {...props({ ...closed, state: stateAt(URL_A, onlyDownload) })} />);
    expect(rows()).toEqual(['embedded-browser-download']);

    rerender(<PageNotices {...props(closed)} />);
    await settled();
    expect(rows()).toEqual(['page-site-ask']);

    rerender(<PageNotices {...props({ ...closed, state: stateAt(URL_A, { answer: 'yes' }) })} />);
    expect(rows()).toEqual(['chrome-import-offer']);
    await act(async () => {});
  });

  it('keeps what was typed in find while the agent’s row stands in for it', async () => {
    const browser = installBrowser();
    const { props, viewId } = page();
    pageHost.openFind(viewId);
    const findRequest = pageHost.findRequest(viewId);
    const { rerender } = render(<PageNotices {...props({ findRequest })} />);
    const field = () => screen.getByRole('textbox', { name: COPY.find }) as HTMLInputElement;
    expect(document.activeElement).toBe(field());
    await userEvent.type(field(), 'myelin');
    expect(browser.find).toHaveBeenLastCalledWith(viewId, 'myelin', {
      forward: true,
      findNext: false,
    });
    rerender(<PageNotices {...props({ findRequest, working: true })} />);
    expect(rows()).toEqual(['page-agent-working']);
    (document.activeElement as HTMLElement | null)?.blur();
    rerender(<PageNotices {...props({ findRequest })} />);
    expect(field().value).toBe('myelin');
    // The row came back by itself, so it does not take the keyboard; asked for again, it does.
    expect(document.activeElement).not.toBe(field());
    pageHost.openFind(viewId);
    rerender(<PageNotices {...props({ findRequest: pageHost.findRequest(viewId) })} />);
    expect(document.activeElement).toBe(field());
  });
});

describe('the rows', () => {
  it('stops the agent for this chat', async () => {
    installBrowser();
    const { props } = page();
    render(<PageNotices {...props({ working: true })} />);
    expect(screen.getByRole('status')).toHaveTextContent(COPY.agentWorking);
    await userEvent.click(screen.getByRole('button', { name: COPY.stop }));
    expect(stopBrowser).toHaveBeenCalledWith('s1');
  });

  it('finds forward and back from the keyboard, counts, and closes on Escape', async () => {
    const browser = installBrowser();
    const { props, viewId } = page();
    pageHost.openFind(viewId);
    const findRequest = pageHost.findRequest(viewId);
    const { rerender } = render(<PageNotices {...props({ findRequest })} />);
    const next = () => screen.getByRole('button', { name: COPY.nextMatch });
    expect(next()).toBeDisabled();
    const field = screen.getByRole('textbox', { name: COPY.find });
    await userEvent.type(field, 'a');
    await userEvent.type(field, '{Enter}');
    expect(browser.find).toHaveBeenLastCalledWith(viewId, 'a', { forward: true, findNext: true });
    await userEvent.type(field, '{Shift>}{Enter}{/Shift}');
    expect(browser.find).toHaveBeenLastCalledWith(viewId, 'a', { forward: false, findNext: true });
    rerender(
      <PageNotices
        {...props({
          findRequest,
          state: stateAt(URL_A, { find: { activeMatchOrdinal: 2, matches: 7 } }),
        })}
      />
    );
    expect(screen.getByText('2 of 7')).toHaveAttribute('aria-live', 'polite');
    await userEvent.click(next());
    expect(browser.find).toHaveBeenLastCalledWith(viewId, 'a', { forward: true, findNext: true });
    fireEvent.keyDown(field, { key: 'Escape' });
    expect(browser.stopFind).toHaveBeenCalledWith(viewId);
    expect(pageHost.findRequest(viewId)).toBe(0);
  });

  it('offers the default browser for an error only where main says so', async () => {
    installBrowser();
    const { props } = page();
    const error = 'The connection to self-signed.example is not secure.';
    const { rerender } = render(<PageNotices {...props({ state: stateAt(URL_A, { error }) })} />);
    expect(screen.getByRole('status')).toHaveTextContent(error);
    expect(screen.queryByRole('button')).toBeNull();
    rerender(
      <PageNotices {...props({ state: stateAt(URL_A, { error, errorOffersExternal: true }) })} />
    );
    await userEvent.click(screen.getByRole('button', { name: COPY.openInDefaultBrowser }));
    expect(openInBrowser).toHaveBeenCalledWith(URL_A);
  });

  it('opens a blocked window in a new tab only when the person asks, and dismisses the note', async () => {
    const browser = installBrowser();
    const { props, viewId } = page();
    const notice = {
      kind: 'popup-blocked' as const,
      text: 'This page tried to open a new window.',
      action: {
        label: 'Open in a new tab',
        kind: 'open-tab' as const,
        url: 'https://example.com/p',
      },
    };
    render(<PageNotices {...props({ state: stateAt(URL_A, { notice }) })} />);
    expect(panelStore.get(KEY).tabs).toHaveLength(1);
    await userEvent.click(screen.getByRole('button', { name: 'Open in a new tab' }));
    const tabs = panelStore.get(KEY).tabs;
    expect(tabs).toHaveLength(2);
    expect(currentEntry(tabs[1])!.place).toEqual({
      kind: 'web',
      url: 'https://example.com/p',
      origin: 'person',
    });
    expect(browser.dismissNotice).toHaveBeenCalledWith(viewId);
    await userEvent.click(screen.getByRole('button', { name: COPY.dismiss }));
    expect(browser.dismissNotice).toHaveBeenCalledTimes(2);
  });

  it('a window a hidden tab’s page wanted opens hidden too', async () => {
    installBrowser();
    const { props, tabId } = page();
    panelStore.setHidden(KEY, tabId, true);
    const notice = {
      kind: 'popup-blocked' as const,
      text: 'This page tried to open a new window.',
      action: { label: 'Open', kind: 'open-tab' as const, url: 'https://example.com/p' },
    };
    render(<PageNotices {...props({ state: stateAt(URL_A, { notice }) })} />);
    await userEvent.click(screen.getByRole('button', { name: 'Open' }));
    expect(panelStore.get(KEY).tabs[1].hidden).toBe(true);
  });

  it('opens a refused local address here, as the person’s own navigation', async () => {
    const browser = installBrowser();
    const { props, viewId } = page();
    const notice = {
      kind: 'local-blocked' as const,
      text: 'This page tried to open a local address, localhost:8888.',
      action: { label: 'Open it', kind: 'open-here' as const, url: 'http://localhost:8888/' },
    };
    render(<PageNotices {...props({ state: stateAt(URL_A, { notice }) })} />);
    await userEvent.click(screen.getByRole('button', { name: 'Open it' }));
    expect(browser.navigate).toHaveBeenCalledWith(viewId, 'http://localhost:8888/');
    expect(browser.dismissNotice).not.toHaveBeenCalled();
  });

  it('shows a download’s progress and then where it went', async () => {
    const browser = installBrowser();
    const { props, viewId } = page();
    const download = everything.download!;
    const { rerender } = render(
      <PageNotices {...props({ state: stateAt(URL_A, { download }) })} />
    );
    expect(screen.getByRole('status')).toHaveTextContent('Downloading data.csv, 25%');
    // It cannot be dismissed while it runs.
    expect(screen.queryByRole('button')).toBeNull();
    rerender(
      <PageNotices
        {...props({ state: stateAt(URL_A, { download: { ...download, state: 'completed' } }) })}
      />
    );
    await userEvent.click(screen.getByRole('button', { name: 'Reveal in Finder' }));
    expect(browser.showDownload).toHaveBeenCalledWith(viewId);
    await userEvent.click(screen.getByRole('button', { name: COPY.dismiss }));
    expect(browser.dismissNotice).toHaveBeenCalledWith(viewId);
  });

  it('asks once about Chrome, and either answer ends the offer', async () => {
    installBrowser();
    const { props } = page();
    const onImport = vi.fn();
    const onOfferAnswered = vi.fn();
    render(
      <PageNotices
        {...props({
          offerImport: true,
          state: stateAt(URL_A, { answer: 'yes' }),
          onImport,
          onOfferAnswered,
        })}
      />
    );
    expect(screen.getByRole('status')).toHaveTextContent(CHROME_IMPORT_COPY.offerTitle);
    await userEvent.click(screen.getByTestId('chrome-import-offer-import'));
    expect(onImport).toHaveBeenCalled();
    await userEvent.click(screen.getByTestId('chrome-import-offer-not-now'));
    expect(onOfferAnswered).toHaveBeenCalled();
  });
});

describe('Let the agent read this site?', () => {
  it('keeps the site actions above the import offer and allows dismissing a notice after Allow', async () => {
    const browser = installBrowser();
    const { props, viewId, tab } = page();
    const { rerender } = render(<PageNotices {...props({ offerImport: true })} />);
    const allow = await screen.findByRole('button', { name: COPY.allow });
    expect(screen.getByRole('button', { name: COPY.hide })).toBeInTheDocument();
    expect(screen.queryByTestId('chrome-import-offer')).toBeNull();

    await userEvent.click(allow);
    expect(browser.answerSite.mock.calls).toEqual([[viewId, 'ucsf.edu', 'yes', model.provider]]);
    expect(tab().hidden).toBe(false);

    rerender(
      <PageNotices
        {...props({
          offerImport: true,
          state: stateAt(URL_A, { answer: 'yes', notice: everything.notice }),
        })}
      />
    );
    expect(screen.queryByRole('button', { name: COPY.allow })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: COPY.dismiss }));
    expect(browser.dismissNotice).toHaveBeenCalledWith(viewId);
    expect(browser.answerSite).toHaveBeenCalledTimes(1);

    rerender(
      <PageNotices {...props({ offerImport: true, state: stateAt(URL_A, { answer: 'yes' }) })} />
    );
    expect(rows()).toEqual(['chrome-import-offer']);
  });

  it('keeps the import offer visible when the model does not need a site answer', async () => {
    installBrowser();
    model.provider = 'versa_azure';
    const { props } = page();
    render(<PageNotices {...props({ offerImport: true })} />);
    await settled();
    expect(rows()).toEqual(['chrome-import-offer']);
  });

  it('names the site and the provider, and Allow answers for that site only', async () => {
    const browser = installBrowser();
    const { props, viewId, tab } = page();
    render(
      <PageNotices {...props({ state: stateAt(URL_A, { site: 'pubmed.ncbi.nlm.nih.gov' }) })} />
    );
    const line = await screen.findByRole('status');
    expect(line).toHaveTextContent('Let the agent read pubmed.ncbi.nlm.nih.gov?');
    expect(screen.getAllByRole('button').map((button) => button.textContent)).toEqual([
      '',
      COPY.allow,
      COPY.hide,
    ]);
    const help = screen.getByRole('button', { name: `About ${COPY.askHelpLabel}` });
    await waitFor(() =>
      expect(help).toHaveAccessibleDescription(COPY.askHelp('pubmed.ncbi.nlm.nih.gov', 'Baseten'))
    );
    expect(COPY.askHelp('ucsf.edu', 'Baseten')).toContain('also where you are signed in');

    await userEvent.click(screen.getByRole('button', { name: COPY.allow }));
    expect(browser.answerSite.mock.calls).toEqual([
      [viewId, 'pubmed.ncbi.nlm.nih.gov', 'yes', model.provider],
    ]);
    expect(tab().hidden).toBe(false);
  });

  it('Hide answers no for the site and hides the tab', async () => {
    const browser = installBrowser();
    const { props, viewId, tab } = page();
    const { rerender } = render(<PageNotices {...props()} />);
    await userEvent.click(await screen.findByRole('button', { name: COPY.hide }));
    expect(browser.answerSite.mock.calls).toEqual([[viewId, 'ucsf.edu', 'no', model.provider]]);
    expect(tab().hidden).toBe(true);
    rerender(<PageNotices {...props()} />);
    expect(rows()).toEqual([]);
  });

  it('asks about an application as an application', async () => {
    installBrowser();
    const { props } = page();
    render(<PageNotices {...props({ state: stateAt(URL_A, { site: 'app:myelin' }) })} />);
    expect(await screen.findByRole('status')).toHaveTextContent(
      'Let the agent read this application?'
    );
    expect(COPY.askHelp('app:myelin', 'Baseten')).not.toContain('signed in');
  });

  it('never takes the keyboard from the person', async () => {
    installBrowser();
    const composer = document.createElement('textarea');
    document.body.append(composer);
    composer.focus();
    const { props } = page();
    const { rerender } = render(<PageNotices {...props({ state: null })} />);
    rerender(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual(['page-site-ask']);
    expect(document.activeElement).toBe(composer);
    composer.remove();
  });

  it('is read out once per site, chat and provider, and drawn again without it', async () => {
    installBrowser();
    const { props } = page();
    const first = render(<PageNotices {...props()} />);
    expect(await screen.findByRole('status')).toHaveAttribute('aria-live', 'polite');
    first.unmount();
    const again = render(<PageNotices {...props()} />);
    expect(await screen.findByRole('status')).toHaveAttribute('aria-live', 'off');
    again.unmount();
    // The chat moved to another provider: it is asked again, and read out again.
    model.provider = 'anthropic';
    render(<PageNotices {...props()} />);
    expect(await screen.findByRole('status')).toHaveAttribute('aria-live', 'polite');
  });

  it.each([
    ['a private model', 'versa_azure'],
    ['a model whose tier is not known', 'unreachable'],
    ['a provider the daemon does not list', 'gone'],
    ['no provider', null],
  ])('is not drawn for %s', async (_name, provider) => {
    installBrowser();
    model.provider = provider;
    const { props } = page();
    render(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual([]);
  });

  it.each<[string, Partial<PageNoticesProps>]>([
    ['a site answered yes', { state: stateAt(URL_A, { answer: 'yes' }) }],
    ['a site answered no', { state: stateAt(URL_A, { answer: 'no' }) }],
    ['a local page', { state: stateAt('http://localhost:8888/', { local: true }) }],
    ['a page with no site', { state: stateAt('', { site: null }) }],
    ['a page that has not said anything yet', { state: null }],
    ['a chat whose agent sees no panel', { agentSeesPanel: false }],
  ])('is not drawn for %s', async (_name, extra) => {
    installBrowser();
    const { props } = page();
    render(<PageNotices {...props(extra)} />);
    await settled();
    expect(rows()).toEqual([]);
  });

  it('is not drawn on the agent’s own tab, until the person takes it over', async () => {
    installBrowser();
    const { props, viewId } = page(KEY, URL_A, 'agent');
    const { rerender } = render(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual([]);
    pageHost.takenOver(viewId);
    rerender(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual(['page-site-ask']);
  });
});

describe('the model that would read the page', () => {
  it('is the chat’s own, not the one new chats start on', async () => {
    installBrowser();
    model.provider = 'versa_azure';
    chats.set('s1', boundTo('anthropic'));
    const { props } = page();
    render(<PageNotices {...props()} />);
    const help = await screen.findByRole('button', { name: `About ${COPY.askHelpLabel}` });
    await waitFor(() =>
      expect(help).toHaveAccessibleDescription(COPY.askHelp('ucsf.edu', 'Anthropic'))
    );
  });

  it('asks nothing in a chat on a private model, whatever new chats start on', async () => {
    installBrowser();
    chats.set('s1', boundTo('versa_azure', 'private'));
    const { props } = page();
    render(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual([]);
    expect(daemon.getSession).not.toHaveBeenCalled();
  });

  it('follows the chat to another model while the page is open', async () => {
    installBrowser();
    chats.set('s1', boundTo('versa_azure'));
    const { props } = page();
    render(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual([]);
    act(() => chats.set('s1', boundTo('anthropic')));
    await settled();
    expect(rows()).toEqual(['page-site-ask']);
    // The model that served the last turn is the one the chat runs on.
    act(() => chats.set('s1', { pinnedModel: { provider: 'versa_azure', model: 'm' } }));
    await settled();
    expect(rows()).toEqual([]);
  });

  it('is public when the daemon says a decision model made the chat public', async () => {
    installBrowser();
    daemon.getSession.mockResolvedValue({ data: { privacyBasis: BASIS } });
    chats.set('s1', boundTo('versa_azure'));
    const { props } = page();
    render(<PageNotices {...props()} />);
    const help = await screen.findByRole('button', { name: `About ${COPY.askHelpLabel}` });
    expect(rows()).toEqual(['page-site-ask']);
    await waitFor(() =>
      expect(help).toHaveAccessibleDescription(COPY.askHelp('ucsf.edu', 'Versa'))
    );
  });

  it('asks the daemon again as a turn starts, so a monitor added since then counts', async () => {
    installBrowser();
    chats.set('s1', boundTo('versa_azure'));
    const { props } = page();
    render(<PageNotices {...props()} />);
    await settled();
    expect(rows()).toEqual([]);
    daemon.getSession.mockResolvedValue({ data: { privacyBasis: BASIS } });
    act(() => chats.set('s1', { chatState: ChatState.Thinking }));
    await waitFor(() => expect(rows()).toEqual(['page-site-ask']));
  });

  it('is the one picked for a chat that is not sent yet', async () => {
    installBrowser();
    model.provider = 'versa_azure';
    holdChatModel('t1', { name: 'm', provider: 'anthropic' });
    const { props } = page('tab:t1');
    render(<PageNotices {...props({ sessionId: undefined })} />);
    await waitFor(() => expect(rows()).toEqual(['page-site-ask']));
  });
});
