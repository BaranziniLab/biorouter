import { act, fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  registerPanelCommands,
  resetPanelCommands,
} from '../components/artifacts/panel/panelToggleRegistry';
import {
  registerCloseActiveTab,
  resetCloseActiveTabRegistry,
} from '../components/chatGroups/closeActiveTabRegistry';
import {
  registerNewTab,
  registerTabRequests,
  resetNewTabRegistry,
  type TabRequest,
} from '../components/chatGroups/newTabRegistry';
import { SAME_ROUTE_RESET_EVENT } from '../hooks/useSameRouteReset';
import { AppKeys } from '../test/AppKeys';
import { atKeyboard, eventOf } from '../test/keyboard';
import {
  registerClearTerminal,
  registerCloseTerminalPane,
  registerNewTerminalPane,
  resetClearTerminalRegistry,
  resetCloseTerminalPaneRegistry,
  resetNewTerminalPaneRegistry,
} from '../utils/terminalFocus';
import { registerCommandSlot, resetCommandSlots } from './commandSlots';
import { runAppCommand } from './useAppCommands';

/** What each command does, however it was asked for: the menu, a key, a web page in the panel. */

/** What the main process would send this window. */
const menu = new Map<string, (...args: unknown[]) => void>();
const electron = {
  on: vi.fn((channel: string, listener: (...args: unknown[]) => void) => {
    menu.set(channel, listener);
    return () => void menu.delete(channel);
  }),
  closeWindow: vi.fn(),
  setTerminalFocused: vi.fn(),
};
const send = (channel: string, ...args: unknown[]) => act(() => menu.get(channel)!({}, ...args));
/** The item of the menu, or the menu's key when `byKey`. */
const choose = (id: string, byKey = false) => send('run-command', id, byKey);
const press = (chord: string, on: Element = document.activeElement ?? document.body) =>
  fireEvent.keyDown(on, eventOf(chord));

let restore = () => {};
const stops: (() => void)[] = [];

function Where() {
  return <output data-testid="where">{useLocation().pathname}</output>;
}

function open(path = '/', page = <button>On the page</button>) {
  return render(
    <MemoryRouter initialEntries={['/settings', path]} initialIndex={1}>
      <AppKeys />
      <Where />
      {page}
    </MemoryRouter>
  );
}
const where = () => screen.getByTestId('where').textContent;

const TERMINAL = (
  <section data-testid="in-app-terminal-dock">
    <textarea className="xterm-helper-textarea" aria-label="Terminal" />
  </section>
);
const dock = () => document.querySelector('[data-testid="in-app-terminal-dock"]');
const focusTerminal = () => act(() => screen.getByLabelText('Terminal').focus());

beforeEach(() => {
  Object.defineProperty(window, 'electron', { configurable: true, value: electron });
  restore = atKeyboard('mac');
  vi.clearAllMocks();
});

afterEach(() => {
  restore();
  stops.splice(0).forEach((stop) => stop());
  resetCommandSlots();
  resetNewTabRegistry();
  resetPanelCommands();
  resetCloseActiveTabRegistry();
  resetNewTerminalPaneRegistry();
  resetCloseTerminalPaneRegistry();
  resetClearTerminalRegistry();
  Reflect.deleteProperty(window, 'electron');
  localStorage.clear();
});

describe('a page', () => {
  it('opens by its key, and by its place where the key types something else', () => {
    open();
    press('Cmd+Alt+3');
    expect(where()).toBe('/sessions');
    fireEvent.keyDown(document.body, { ...eventOf('Cmd+Alt+5'), key: '(' });
    expect(where()).toBe('/schedules');
  });

  it('goes back to its first view when it is open already', () => {
    const reset = vi.fn();
    window.addEventListener(SAME_ROUTE_RESET_EVENT, reset);
    open('/skills');
    press('Cmd+Alt+7');
    window.removeEventListener(SAME_ROUTE_RESET_EVENT, reset);
    expect(reset).toHaveBeenCalledOnce();
    expect(where()).toBe('/skills');
  });

  it('Back and Forward go through the pages', () => {
    open('/crew');
    choose('go.back');
    expect(where()).toBe('/settings');
    choose('go.forward');
    expect(where()).toBe('/crew');
  });
});

describe('the chats', () => {
  const requests: TabRequest[] = [];
  beforeEach(() => void (requests.length = 0));
  const strip = () =>
    stops.push(
      registerTabRequests((request) => {
        requests.push(request);
      })
    );

  it('⌘1 to ⌘9 ask the strip in use', () => {
    strip();
    open('/pair');
    press('Cmd+2');
    press('Cmd+9');
    press('Ctrl+Tab');
    press('Cmd+Shift+[');
    expect(requests).toEqual([
      { kind: 'select', place: 2 },
      { kind: 'select', place: 'last' },
      { kind: 'step', offset: 1 },
      { kind: 'step', offset: -1 },
    ]);
  });

  it('a number with no tab behind it leaves the person on the page they are on', () => {
    open('/crew');
    // The key is still the app's: Chrome and every other app would do something else with it.
    expect(press('Cmd+4')).toBe(false);
    expect(where()).toBe('/crew');
  });

  it('a new chat opens the chats from any page, and ⌘T in the terminal a terminal', () => {
    const { unmount } = open('/crew');
    send('new-chat-tab');
    expect(where()).toBe('/pair');
    unmount();

    const chat = vi.fn();
    const terminal = vi.fn();
    stops.push(registerNewTab(chat));
    stops.push(registerNewTerminalPane(terminal, dock));
    open('/pair', TERMINAL);
    send('new-chat-tab');
    expect([chat.mock.calls.length, terminal.mock.calls.length]).toEqual([1, 0]);
    focusTerminal();
    send('new-chat-tab', true);
    expect([chat.mock.calls.length, terminal.mock.calls.length]).toEqual([1, 1]);
    // New Chat chosen in the menu makes what it says, wherever the cursor was.
    send('new-chat-tab', false);
    expect([chat.mock.calls.length, terminal.mock.calls.length]).toEqual([2, 1]);
  });

  it('Close Tab closes the tab, and the window when there is none', () => {
    const tabs = [true, false];
    stops.push(registerCloseActiveTab(() => tabs.shift()!));
    open('/pair');
    send('close-active-tab');
    expect(electron.closeWindow).not.toHaveBeenCalled();
    send('close-active-tab');
    expect(electron.closeWindow).toHaveBeenCalledOnce();
  });

  it('⌘W in the terminal closes the terminal, and Close Tab in the menu the tab', () => {
    const tab = vi.fn(() => true);
    const pane = vi.fn(() => true);
    stops.push(registerCloseActiveTab(tab), registerCloseTerminalPane(pane, dock));
    open('/pair', TERMINAL);
    focusTerminal();
    send('close-active-tab', true);
    expect([tab.mock.calls.length, pane.mock.calls.length]).toEqual([0, 1]);
    send('close-active-tab', false);
    expect([tab.mock.calls.length, pane.mock.calls.length]).toEqual([1, 1]);
  });

  it('the launcher is one field, and the only key that means anything there closes it', () => {
    open('/launcher');
    choose('chats.search');
    press('Cmd+Alt+3');
    expect(where()).toBe('/launcher');
    send('close-active-tab');
    expect(electron.closeWindow).toHaveBeenCalledOnce();
  });
});

describe('Search chats', () => {
  it('goes to the field of History, and opens History first from anywhere else', () => {
    const search = vi.fn();
    open('/crew');
    choose('chats.search', true);
    expect(where()).toBe('/sessions');
    act(() => void stops.push(registerCommandSlot('search-history', search)));
    expect(search).toHaveBeenCalledOnce();
    choose('chats.search', true);
    expect(search).toHaveBeenCalledTimes(2);
  });

  it('⌘K clears a terminal that has the keyboard, and the menu’s item still searches', () => {
    const clear = vi.fn();
    stops.push(registerClearTerminal(clear, dock));
    open('/pair', TERMINAL);
    focusTerminal();
    choose('chats.search', true);
    expect(clear).toHaveBeenCalledOnce();
    expect(where()).toBe('/pair');
    choose('chats.search', false);
    expect(clear).toHaveBeenCalledOnce();
    expect(where()).toBe('/sessions');
  });
});

describe('a part of the page', () => {
  it.each([
    ['conversations.toggle', 'conversations'],
    ['terminal.toggle', 'terminal'],
    ['model.open', 'model'],
    ['files.attach', 'attach-files'],
    ['shortcuts.show', 'shortcuts'],
  ] as const)('%s is asked of the part it changes', (id, slot) => {
    const part = vi.fn();
    stops.push(registerCommandSlot(slot, part));
    open('/pair');
    choose(id);
    expect(part).toHaveBeenCalledOnce();
  });

  it('Rename is the row’s when it is loaded, and the header’s when it is not', () => {
    const row = vi.fn(() => true);
    const header = vi.fn();
    stops.push(
      registerCommandSlot('rename-row', row),
      registerCommandSlot('rename-header', header)
    );
    open('/pair');
    press('Cmd+Alt+R');
    expect([row.mock.calls.length, header.mock.calls.length]).toEqual([1, 0]);
    row.mockReturnValue(false);
    press('Cmd+Alt+R');
    expect([row.mock.calls.length, header.mock.calls.length]).toEqual([2, 1]);
  });

  it('a key that nothing here answers is left alone', () => {
    open('/crew');
    expect(press('Cmd+Shift+E')).toBe(true);
    expect(press('Ctrl+`')).toBe(true);
  });

  it('the side panel is shown and hidden from the menu, and from its key in a browser', () => {
    const toggle = vi.fn();
    stops.push(registerPanelCommands({ key: 'chat:one', toggle, closeFocusedTab: () => false }));
    const { unmount } = open('/pair');
    send('toggle-side-panel');
    expect(toggle).toHaveBeenCalledOnce();
    unmount();
    restore();
    restore = atKeyboard('windows', 'served');
    open('/pair');
    press('Ctrl+Shift+B');
    expect(toggle).toHaveBeenCalledTimes(2);
  });

  it('the message box takes the cursor, and a page without one opens the chats', () => {
    open(
      '/pair',
      <textarea className="br-composer-input" aria-label="Message" defaultValue="half" />
    );
    choose('composer.focus');
    const box = screen.getByLabelText<HTMLTextAreaElement>('Message');
    expect(box).toHaveFocus();
    expect(box.selectionStart).toBe(4);
  });

  it('Message Box opens the chats from a page that has none, and a window brought forward stays', () => {
    open('/crew');
    send('focus-input');
    expect(where()).toBe('/crew');
    choose('composer.focus');
    expect(where()).toBe('/pair');
  });
});

describe('a menu or a dialog has the keyboard', () => {
  it('waits for it, except for New Chat and Close Tab, which the menu always runs', () => {
    open(
      '/crew',
      <div role="dialog" aria-modal="true">
        <button>Delete</button>
      </div>
    );
    choose('chats.search');
    press('Cmd+Alt+1');
    expect(runAppCommand('settings.open')).toBe(false);
    expect(where()).toBe('/crew');
    send('close-active-tab');
    expect(electron.closeWindow).toHaveBeenCalledOnce();
    send('new-chat-tab');
    expect(where()).toBe('/pair');
  });
});

describe('what the menu may ask', () => {
  it('is a command of the registry, and nothing else', () => {
    open('/crew');
    for (const id of ['page.nowhere', '', null, { id: 'page.home' }]) {
      act(() => menu.get('run-command')!({}, id, true));
    }
    expect(where()).toBe('/crew');
  });

  it('is heard while the app is on screen, and once', () => {
    const { unmount } = open('/crew');
    expect([...menu.keys()].sort()).toEqual([
      'close-active-tab',
      'focus-input',
      'new-chat-tab',
      'run-command',
      'toggle-side-panel',
    ]);
    unmount();
    expect(menu.size).toBe(0);
    expect(runAppCommand('page.home')).toBe(false);
  });
});

describe('a terminal with the keyboard', () => {
  it('is told to main, which turns the menu’s keys off while it lasts', () => {
    open(
      '/pair',
      <>
        {TERMINAL}
        <textarea aria-label="Message" />
      </>
    );
    expect(electron.setTerminalFocused.mock.calls).toEqual([[false]]);
    focusTerminal();
    act(() => screen.getByLabelText('Message').focus());
    act(() => screen.getByLabelText('Message').blur());
    expect(electron.setTerminalFocused.mock.calls).toEqual([[false], [true], [false]]);
  });

  it('takes Ctrl+Shift+W for itself, off the Mac', () => {
    restore();
    restore = atKeyboard('linux');
    const close = vi.fn(() => true);
    stops.push(registerCloseTerminalPane(close, dock));
    open('/pair', TERMINAL);
    press('Ctrl+Shift+W');
    expect(close).not.toHaveBeenCalled();
    focusTerminal();
    press('Ctrl+Shift+W');
    expect(close).toHaveBeenCalledOnce();
  });
});
