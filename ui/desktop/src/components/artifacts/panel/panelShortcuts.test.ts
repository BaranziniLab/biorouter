import { fireEvent, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { CommandId } from '../../../shortcuts/registry';
import { ARTIFACT_PANEL_ATTR } from '../../../utils/tabCycle';
import { runPanelCommand, runPanelCommandIn, usePanelShortcuts } from './panelShortcuts';
import { panelStore, resetPanelStoreForTests } from './panelStore';
import type { PanelKey } from './panelTypes';

/** What the app's commands do while the focus is in the side panel (panel.md 11). Which key asks
 * for which is `shortcuts/pageCommand.ts` and the application menu's. */

const KEY: PanelKey = 'chat:one';
const back = vi.fn();
const forward = vi.fn();
const editLocation = vi.fn(() => true);
const foldTree = vi.fn(() => true);

let inside: HTMLButtonElement;

function open(isOpen = true, panelKey: PanelKey = KEY) {
  return renderHook(() =>
    usePanelShortcuts({ panelKey, isOpen, editLocation, back, forward, foldTree })
  );
}

const front = () => {
  const { tabs, activeTabId } = panelStore.get(KEY);
  return tabs.findIndex(({ id }) => id === activeTabId);
};

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  for (const name of ['one.txt', 'two.txt', 'three.txt']) {
    panelStore.openPlace(KEY, { kind: 'file', path: `/work/${name}` }, name, { newTab: true });
  }
  document.body.innerHTML = `<main><button>out</button></main>
    <aside ${ARTIFACT_PANEL_ATTR}="${KEY}"><button>in</button></aside>`;
  inside = document.querySelector('aside button')!;
  vi.clearAllMocks();
  editLocation.mockReturnValue(true);
});

afterEach(() => {
  document.body.replaceChildren();
  resetPanelStoreForTests();
});

describe('a command while the focus is in the panel', () => {
  it('picks the tab by its number, and the last one with 9', () => {
    open();
    const run = (id: CommandId) => [runPanelCommand(id, inside), front()];
    expect(run('tab.1')).toEqual([true, 0]);
    expect(run('tab.2')).toEqual([true, 1]);
    expect(run('tab.last')).toEqual([true, 2]);
    // No fourth tab, so nothing moves, and the chats' fourth is not picked instead.
    expect(run('tab.4')).toEqual([true, 2]);
  });

  it('goes round the tabs both ways', () => {
    open();
    runPanelCommand('tab.1', inside);
    runPanelCommand('tab.previous', inside);
    expect(front()).toBe(2);
    runPanelCommand('tab.next', inside);
    expect(front()).toBe(0);
  });

  it('goes back and forward in the tab in front, not in the app', () => {
    open();
    expect(runPanelCommand('go.back', inside)).toBe(true);
    expect(runPanelCommand('go.forward', inside)).toBe(true);
    expect(back).toHaveBeenCalledOnce();
    expect(forward).toHaveBeenCalledOnce();
  });

  it('edits the location, and leaves the key to the message box where there is none', () => {
    open();
    expect(runPanelCommand('composer.focus', inside)).toBe(true);
    editLocation.mockReturnValue(false);
    expect(runPanelCommand('composer.focus', inside)).toBeNull();
  });

  it('leaves every other command to the app', () => {
    open();
    for (const id of ['chat.new', 'tab.close', 'chats.search', 'page.home'] as const) {
      expect(runPanelCommand(id, inside)).toBeNull();
    }
  });
});

describe('it is not the panel’s', () => {
  it('while the focus is anywhere else', () => {
    open();
    const outside = document.querySelector('main button');
    for (const target of [outside, document.body, null, window]) {
      expect(runPanelCommand('tab.1', target)).toBeNull();
    }
    // A key pressed in a web page the panel shows comes with the panel's name instead.
    expect(runPanelCommandIn(KEY, 'tab.1')).toBe(true);
    expect(front()).toBe(0);
  });

  it('when that panel is closed, gone, or another chat’s', () => {
    const closed = open(false);
    expect(runPanelCommand('tab.1', inside)).toBeNull();
    closed.unmount();
    const other = open(true, 'chat:two');
    expect(runPanelCommand('tab.1', inside)).toBeNull();
    other.unmount();
    const { unmount } = open();
    expect(runPanelCommand('tab.1', inside)).toBe(true);
    unmount();
    expect(runPanelCommand('tab.1', inside)).toBeNull();
  });
});

describe('Escape', () => {
  it('folds the tree lying over the content, after everything nearer', () => {
    open();
    expect(fireEvent.keyDown(inside, { key: 'Escape' })).toBe(false);
    expect(foldTree).toHaveBeenCalledOnce();
    inside.addEventListener('keydown', (event) => event.preventDefault());
    fireEvent.keyDown(inside, { key: 'Escape' });
    expect(foldTree).toHaveBeenCalledOnce();
  });

  it('is let through with no tree, and outside the panel', () => {
    open();
    foldTree.mockReturnValueOnce(false);
    expect(fireEvent.keyDown(inside, { key: 'Escape' })).toBe(true);
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(foldTree).toHaveBeenCalledOnce();
  });
});
