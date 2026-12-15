import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PageAsk } from '../../../preload';
import { onArtifactAnnotation, type ArtifactAnnotation } from '../../../utils/annotationChannel';
import { onQuotedText, type QuotedText } from '../../../utils/quotedText';
import { currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import { registerPanelCommands, resetPanelCommands } from '../panel/panelToggleRegistry';
import { toastError } from '../../../toasts';
import { pageHost, pageIdFor, resetPageHostForTests } from './pageHost';
import {
  ASK_COPY,
  handleAsk,
  handleCloseTab,
  handleOpened,
  handleShortcut,
  handleShowTab,
  handleTakenOver,
  onFocusAddress,
  setPageComposer,
  startPageEvents,
  stopPageEvents,
} from './pageEvents';

vi.mock('../../../toasts', () => ({ toastError: vi.fn() }));

const runAppCommand = vi.hoisted(() => vi.fn<(id: string) => boolean>(() => true));
vi.mock('../../../shortcuts/useAppCommands', () => ({ runAppCommand }));

function installBrowser() {
  const browser = {
    create: vi.fn(async () => null),
    release: vi.fn(async () => {}),
    destroy: vi.fn(async () => {}),
    claim: vi.fn(async () => true),
    bind: vi.fn(async () => {}),
    onState: vi.fn(() => () => {}),
  };
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: { embeddedBrowser: browser },
  });
  return browser;
}

function openPersonPage(url: string) {
  const { tabId } = panelStore.openPlace('chat:s1', { kind: 'web', url, origin: 'person' }, url, {
    newTab: true,
  });
  const entry = currentEntry(panelStore.get('chat:s1').tabs.find((tab) => tab.id === tabId))!;
  return { tabId, viewId: pageIdFor(entry)! };
}

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  resetPageHostForTests();
  resetPanelCommands();
});

afterEach(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  resetPanelCommands();
});

describe('pageEvents', () => {
  it('claims a tab a page opened and adds it beside its opener, behind when off screen', () => {
    const browser = installBrowser();
    const first = openPersonPage('https://a.test/');
    openPersonPage('https://b.test/');
    handleOpened({
      openerViewId: first.viewId,
      viewId: 'opened-1',
      url: 'https://c.test/x',
      foreground: true,
      hidden: false,
      openedBy: 'person',
    });
    expect(browser.claim).toHaveBeenCalledWith('opened-1');
    const panel = panelStore.get('chat:s1');
    expect(panel.tabs).toHaveLength(3);
    const added = panel.tabs[1];
    expect(currentEntry(added)!.place).toEqual({
      kind: 'web',
      url: 'https://c.test/x',
      origin: 'person',
      viewId: 'opened-1',
    });
    expect(added.openedBy).toBe('person');
    // The chat is not on screen, so the new tab waits behind.
    expect(panel.activeTabId).not.toBe(added.id);
  });

  it('brings a page-opened tab to the front when its chat is on screen and main says so', () => {
    installBrowser();
    const first = openPersonPage('https://a.test/');
    registerPanelCommands({ key: 'chat:s1', toggle: () => {}, closeFocusedTab: () => false });
    handleOpened({
      openerViewId: first.viewId,
      viewId: 'opened-2',
      url: 'https://c.test/',
      foreground: true,
      hidden: false,
      openedBy: 'person',
    });
    const panel = panelStore.get('chat:s1');
    expect(
      currentEntry(panel.tabs.find((tab) => tab.id === panel.activeTabId))!.place
    ).toMatchObject({
      viewId: 'opened-2',
    });
  });

  it('a tab a hidden page opens starts hidden', () => {
    installBrowser();
    const first = openPersonPage('https://a.test/');
    panelStore.setHidden('chat:s1', first.tabId, true);
    handleOpened({
      openerViewId: first.viewId,
      viewId: 'opened-3',
      url: 'https://c.test/',
      foreground: false,
      hidden: false,
      openedBy: 'person',
    });
    const added = panelStore.get('chat:s1').tabs[1];
    expect(added.hidden).toBe(true);
  });

  it('a tab main says a hidden page opened starts hidden, before this window knows', () => {
    const browser = installBrowser();
    const first = openPersonPage('https://a.test/');
    handleOpened({
      openerViewId: first.viewId,
      viewId: 'opened-5',
      url: 'https://c.test/',
      foreground: true,
      hidden: true,
      openedBy: 'person',
    });
    const [opener, added] = panelStore.get('chat:s1').tabs;
    expect(opener.hidden).toBe(false);
    expect(added.hidden).toBe(true);
    // Main is told the same, so binding the page does not open it to the agent.
    expect(browser.bind).toHaveBeenLastCalledWith(
      'opened-5',
      expect.objectContaining({ hidden: true, openedBy: 'person' })
    );
  });

  it('a page the agent’s own operation opened is the agent’s tab', () => {
    const browser = installBrowser();
    const first = openPersonPage('https://a.test/');
    handleOpened({
      openerViewId: first.viewId,
      viewId: 'opened-6',
      url: 'https://c.test/',
      foreground: true,
      hidden: false,
      openedBy: 'agent',
    });
    const [opener, added] = panelStore.get('chat:s1').tabs;
    expect(opener.openedBy).toBe('person');
    expect(added.openedBy).toBe('agent');
    expect(currentEntry(added)!.place).toEqual({
      kind: 'web',
      url: 'https://c.test/',
      origin: 'agent',
      viewId: 'opened-6',
    });
    expect(browser.bind).toHaveBeenLastCalledWith(
      'opened-6',
      expect.objectContaining({ tab: added.id, hidden: false, openedBy: 'agent' })
    );
  });

  it('ignores a page this window’s panels do not hold', () => {
    const browser = installBrowser();
    handleOpened({
      openerViewId: 'nobody',
      viewId: 'opened-4',
      url: 'https://c.test/',
      foreground: true,
      hidden: false,
      openedBy: 'person',
    });
    expect(browser.claim).not.toHaveBeenCalled();
  });

  it('opens the agent’s tab in its chat’s panel, as the agent’s', () => {
    installBrowser();
    handleShowTab({
      sessionId: 's2',
      viewId: 'agent-1',
      url: 'https://agent.test/',
      title: 'Agent',
    });
    const panel = panelStore.get('chat:s2');
    expect(panel.open).toBe(true);
    expect(panel.tabs[0].openedBy).toBe('agent');
    expect(currentEntry(panel.tabs[0])!.place).toEqual({
      kind: 'web',
      url: 'https://agent.test/',
      origin: 'agent',
      viewId: 'agent-1',
    });
    // Shown again: the same tab comes forward.
    handleShowTab({
      sessionId: 's2',
      viewId: 'agent-1',
      url: 'https://agent.test/',
      title: 'Agent',
    });
    expect(panelStore.get('chat:s2').tabs).toHaveLength(1);
  });

  it('closes the panel tab of an agent tab main closed', () => {
    const browser = installBrowser();
    handleShowTab({
      sessionId: 's2',
      viewId: 'agent-1',
      url: 'https://agent.test/',
      title: 'Agent',
    });
    handleCloseTab({ sessionId: 's2', viewId: 'agent-1' });
    expect(panelStore.get('chat:s2').tabs).toEqual([]);
    expect(browser.destroy).toHaveBeenCalledWith('agent-1');
  });
});

describe('keys pressed in a page', () => {
  it('closes the tab, opens find, and puts the keyboard in the address field', () => {
    installBrowser();
    const { tabId, viewId } = openPersonPage('https://a.test/');
    const entry = currentEntry(panelStore.get('chat:s1').tabs[0])!;
    pageHost.track({ viewId, key: 'chat:s1', entryId: entry.id, url: 'https://a.test/' });
    const here = vi.fn();
    const elsewhere = vi.fn();
    const stop = onFocusAddress('chat:s1', here);
    onFocusAddress('chat:s2', elsewhere);

    handleShortcut({ viewId, action: 'focus-address' });
    expect(here).toHaveBeenCalledTimes(1);
    stop();
    handleShortcut({ viewId, action: 'focus-address' });
    expect(here).toHaveBeenCalledTimes(1);
    expect(elsewhere).not.toHaveBeenCalled();

    handleShortcut({ viewId, action: 'find' });
    expect(pageHost.findRequest(viewId)).toBeGreaterThan(0);

    handleShortcut({ viewId, action: 'close-tab' });
    expect(panelStore.get('chat:s1').tabs.some((tab) => tab.id === tabId)).toBe(false);
    // Nothing to do for a page no panel holds.
    expect(() => handleShortcut({ viewId, action: 'close-tab' })).not.toThrow();
  });

  it('runs the app’s own key from the panel the page is in', () => {
    installBrowser();
    const first = openPersonPage('https://a.test/');
    const second = openPersonPage('https://b.test/');
    const strip = document.createElement('div');
    strip.setAttribute('data-br-panel-artifact', 'chat:s1');
    strip.innerHTML = `<button role="tab" aria-selected="false">a</button>
      <button role="tab" aria-selected="true">b</button>`;
    document.body.append(strip);
    let from: Element | null = null;
    runAppCommand.mockImplementationOnce(() => {
      from = document.activeElement;
      panelStore.activate('chat:s1', first.tabId);
      return true;
    });
    handleShortcut({ viewId: second.viewId, action: 'command', command: 'tab.next' });
    expect(runAppCommand).toHaveBeenCalledExactlyOnceWith('tab.next');
    expect(from!.textContent).toBe('b');
    strip.remove();
    // A page that is not in front of any panel has no keyboard to speak of.
    handleShortcut({ viewId: 'gone', action: 'command', command: 'tab.next' });
    expect(runAppCommand).toHaveBeenCalledOnce();
  });

  it('typing in a page the agent opened makes the tab the person’s', () => {
    installBrowser();
    handleShowTab({
      sessionId: 's2',
      viewId: 'agent-1',
      url: 'https://agent.test/',
      title: 'Agent',
    });
    expect(panelStore.get('chat:s2').tabs[0].openedBy).toBe('agent');
    handleTakenOver({ viewId: 'agent-1' });
    expect(panelStore.get('chat:s2').tabs[0].openedBy).toBe('person');
  });
});

describe('Ask about it in a page’s own menu', () => {
  const stops: (() => void)[] = [];
  const deleteTempFile = vi.fn();
  /** Everything else a page could reach: none of it may be used by an ask. */
  const bridge = {
    answerSite: vi.fn(),
    navigate: vi.fn(),
    control: vi.fn(),
  };

  function composer(sessionId: string, scope?: string) {
    const quotes: QuotedText[] = [];
    const pictures: ArtifactAnnotation[] = [];
    const field = document.createElement('textarea');
    document.body.append(field);
    const sent = vi.fn();
    const form = document.createElement('form');
    form.addEventListener('submit', sent);
    form.append(field);
    document.body.append(form);
    stops.push(
      onQuotedText(
        sessionId,
        (quote) => quotes.push(quote),
        () => field,
        scope
      ),
      onArtifactAnnotation(sessionId, (picture) => pictures.push(picture)),
      () => form.remove()
    );
    return { quotes, pictures, sent };
  }

  const text = (viewId: string, extra: Partial<PageAsk> = {}): PageAsk =>
    ({
      viewId,
      title: 'Myelin repair',
      url: 'https://a.test/paper?session=secret#abstract',
      kind: 'text',
      text: 'Remyelination was faster.',
      ...extra,
    }) as PageAsk;

  beforeEach(() => {
    installBrowser();
    Object.assign(window.electron.embeddedBrowser, bridge);
    Object.assign(window.electron, { deleteTempFile });
  });

  afterEach(() => {
    for (const stop of stops.splice(0)) stop();
    vi.clearAllMocks();
  });

  it('puts the selected text in the composer of the page’s chat, and never sends it', () => {
    const fetched = vi.spyOn(globalThis, 'fetch');
    const { viewId } = openPersonPage('https://a.test/');
    const { quotes, sent } = composer('s1', 'pane-1');
    const other = composer('s2', 'pane-2');
    stops.push(setPageComposer('chat:s1', { sessionId: 's1', scope: 'pane-1' }));
    handleAsk(text(viewId));
    expect(quotes).toEqual([
      {
        source: {
          sessionId: 's1',
          scope: 'pane-1',
          title: 'Myelin repair',
          // Without what may name a person or a session.
          locator: 'https://a.test/paper',
        },
        text: 'Remyelination was faster.',
      },
    ]);
    expect(other.quotes).toEqual([]);
    expect(sent).not.toHaveBeenCalled();
    expect(fetched).not.toHaveBeenCalled();
    // It answers nothing about the site and moves nothing in the page.
    for (const call of Object.values(bridge)) expect(call).not.toHaveBeenCalled();
    fetched.mockRestore();
  });

  it('attaches a picture of the page as one from an untrusted website', () => {
    const { viewId } = openPersonPage('https://a.test/');
    const { pictures, sent } = composer('s1');
    handleAsk({
      viewId,
      title: '',
      url: 'https://a.test/fig?x=1',
      kind: 'image',
      path: '/tmp/fig.png',
      width: 320,
      height: 200,
    });
    expect(pictures).toHaveLength(1);
    expect(pictures[0]).toMatchObject({
      sessionId: 's1',
      imagePath: '/tmp/fig.png',
      sourceTitle: 'a.test',
      sourceLocator: 'https://a.test/fig',
      sourceTrust: 'untrusted_external',
      whole: true,
      width: 320,
      height: 200,
    });
    expect(sent).not.toHaveBeenCalled();
    expect(deleteTempFile).not.toHaveBeenCalled();
  });

  it('works on a hidden tab and on the agent’s: the person asked', () => {
    const { tabId, viewId } = openPersonPage('https://a.test/');
    panelStore.setHidden('chat:s1', tabId, true);
    const { quotes } = composer('s1');
    handleAsk(text(viewId));
    expect(quotes).toHaveLength(1);

    handleShowTab({ sessionId: 's2', viewId: 'agent-1', url: 'https://b.test/', title: 'B' });
    const agents = composer('s2');
    handleAsk(text('agent-1'));
    expect(agents.quotes).toHaveLength(1);
  });

  it('says why where there is no composer, and leaves no picture behind', () => {
    const { viewId } = openPersonPage('https://a.test/');
    handleAsk(text(viewId));
    expect(toastError).toHaveBeenLastCalledWith(
      expect.objectContaining({ title: ASK_COPY.textFailed })
    );
    handleAsk({
      viewId: 'nobody',
      title: 'x',
      url: 'https://a.test/',
      kind: 'image',
      path: '/tmp/fig.png',
      width: 1,
      height: 1,
    });
    expect(toastError).toHaveBeenLastCalledWith(
      expect.objectContaining({ title: ASK_COPY.pictureFailed })
    );
    expect(deleteTempFile).toHaveBeenCalledWith('/tmp/fig.png');
  });
});

describe('startPageEvents', () => {
  it('listens once for every event main sends, and stops all of them', () => {
    const stopped = vi.fn();
    const on = () => vi.fn((_listener: unknown) => stopped);
    const browser = {
      ...installBrowser(),
      onOpened: on(),
      onTakenOver: on(),
      onShortcut: on(),
      onAsk: on(),
    };
    const browserAgent = { onShowTab: on(), onCloseTab: on() };
    Object.defineProperty(window, 'electron', {
      configurable: true,
      value: { embeddedBrowser: browser, browserAgent },
    });
    startPageEvents();
    startPageEvents();
    expect(browser.onOpened).toHaveBeenCalledExactlyOnceWith(handleOpened);
    expect(browser.onTakenOver).toHaveBeenCalledExactlyOnceWith(handleTakenOver);
    expect(browser.onShortcut).toHaveBeenCalledExactlyOnceWith(handleShortcut);
    expect(browser.onAsk).toHaveBeenCalledExactlyOnceWith(handleAsk);
    expect(browserAgent.onShowTab).toHaveBeenCalledExactlyOnceWith(handleShowTab);
    expect(browserAgent.onCloseTab).toHaveBeenCalledExactlyOnceWith(handleCloseTab);
    stopPageEvents();
    expect(stopped).toHaveBeenCalledTimes(6);
  });
});
