import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import { registerPanelCommands, resetPanelCommands } from '../panel/panelToggleRegistry';
import { pageIdFor, resetPageHostForTests } from './pageHost';
import { handleCloseTab, handleOpened, handleShowTab } from './pageEvents';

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
