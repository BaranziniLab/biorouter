import { useCallback, useEffect, useRef } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';

import { runPanelCommand } from '../components/artifacts/panel/panelShortcuts';
import { requestPanelToggle } from '../components/artifacts/panel/panelToggleRegistry';
import { requestNewTab, requestTab } from '../components/chatGroups/newTabRegistry';
import { reopenClosedTab } from '../components/chatGroups/reopenClosedTab';
import { chatPageHasTab } from '../contexts/ChatGroupsContext';
import { announceSameRouteReset } from '../hooks/useSameRouteReset';
import { runCloseActiveTabCommand } from '../utils/closeActiveTabCommand';
import { tabPlaceOf } from '../utils/tabCycle';
import {
  isTerminalFocused,
  requestClearTerminal,
  requestCloseTerminalPane,
  requestNewTerminalPane,
} from '../utils/terminalFocus';
import { focusMessageBox, moveToArea, trackAreas } from './areas';
import { askCommandSlot, askCommandSlotOnceThere } from './commandSlots';
import { overlayHasTheKeyboard } from './overlays';
import { pagePathOf } from './pages';
import { COMMANDS, type CommandId } from './registry';
import { usePageShortcuts, type RunShortcut } from './usePageShortcuts';

/**
 * What each command does, in one place, whichever way it was asked for: a key the page heard, an
 * item or a key of the application menu, or a key pressed in a web page of the side panel. `App`
 * mounts it once.
 *
 * A command that acts on the part of the window in use asks that part first: the side panel while
 * the focus is in it, then the terminal, then the chats.
 */

const isCommand = (id: unknown): id is CommandId => COMMANDS.some((command) => command.id === id);

/** The launcher is a window of one field. Closing it is all these keys do there. */
const LAUNCHER = '/launcher';

type AppCommand = (id: CommandId) => boolean | void;
let appCommand: AppCommand | null = null;

/** Runs a command asked for outside the page's own listener. False when it meant nothing. */
export function runAppCommand(id: CommandId): boolean {
  if (!appCommand || overlayHasTheKeyboard(id)) return false;
  return appCommand(id) !== false;
}

/** Tells the main process when a terminal takes the keyboard and when it gives it up. */
function reportTerminalFocus(): () => void {
  let last: boolean | null = null;
  const report = (element: EventTarget | null) => {
    const focused = element instanceof Element && isTerminalFocused(element);
    if (focused === last) return;
    last = focused;
    window.electron.setTerminalFocused?.(focused);
  };
  const onFocus = (event: FocusEvent) => report(event.target);
  const onLeave = (event: FocusEvent) => report(event.relatedTarget);
  document.addEventListener('focusin', onFocus);
  document.addEventListener('focusout', onLeave);
  report(document.activeElement);
  return () => {
    document.removeEventListener('focusin', onFocus);
    document.removeEventListener('focusout', onLeave);
  };
}

export interface AppCommands {
  /** Opens a page, or takes the one that is open back to its first view. */
  openPage: (path: string) => void;
}

export function useAppCommands(): AppCommands {
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const place = useRef(pathname);
  place.current = pathname;

  const openPage = useCallback(
    (path: string) => {
      if (place.current === path) announceSameRouteReset(path);
      else navigate(path);
    },
    [navigate]
  );

  /** `byKey` is false for an item of the menu chosen with the mouse: ⌘T in a terminal is a new
   * terminal, and **New Chat** is a chat, wherever the cursor was. */
  const run = useCallback(
    (id: CommandId, target: EventTarget | null, byKey = true): boolean | void => {
      const closeTab = () =>
        void runCloseActiveTabCommand(() => window.electron.closeWindow(), byKey);
      if (place.current === LAUNCHER) return id === 'tab.close' ? closeTab() : false;

      const inPanel = runPanelCommand(id, target);
      if (inPanel !== null) return inPanel;

      const page = pagePathOf(id);
      if (page !== null) return openPage(page);

      const tab = tabPlaceOf(id);
      if (tab !== null) {
        if (place.current !== '/pair' && !chatPageHasTab(tab)) return;
        if (!requestTab({ kind: 'select', place: tab })) navigate('/pair');
        return;
      }

      switch (id) {
        case 'chat.new':
          // In the terminal the key is a new terminal, as in any other one. In the side panel it is
          // still a chat.
          if (byKey && isTerminalFocused() && requestNewTerminalPane()) return;
          if (!requestNewTab()) navigate('/pair');
          return;
        case 'tab.close':
          return closeTab();
        case 'tab.reopen':
          return void reopenClosedTab(() => navigate('/pair'));
        case 'tab.next':
          return requestTab({ kind: 'step', offset: 1 });
        case 'tab.previous':
          return requestTab({ kind: 'step', offset: -1 });
        case 'terminal.new':
          return requestNewTerminalPane();
        case 'terminal.close':
          return requestCloseTerminalPane();
        case 'terminal.clear':
          return requestClearTerminal();
        case 'terminal.toggle':
          return askCommandSlot('terminal');
        case 'chats.search':
          if (askCommandSlot('search-history')) return;
          askCommandSlotOnceThere('search-history');
          return openPage('/sessions');
        case 'chat.rename':
          return askCommandSlot('rename-row') || askCommandSlot('rename-header');
        case 'go.back':
          return void navigate(-1);
        case 'go.forward':
          return void navigate(1);
        case 'settings.open':
          return openPage('/settings');
        case 'conversations.toggle':
          return askCommandSlot('conversations');
        case 'panel.toggle':
          return requestPanelToggle();
        case 'composer.focus':
          // A page with no message box opens the chats, where the message box takes the cursor.
          if (!focusMessageBox() && place.current !== '/pair') navigate('/pair');
          return;
        case 'area.next':
          return moveToArea(1);
        case 'area.previous':
          return moveToArea(-1);
        case 'model.open':
          return askCommandSlot('model');
        case 'files.attach':
          return askCommandSlot('attach-files');
        case 'shortcuts.show':
          return askCommandSlot('shortcuts');
        default:
          return false;
      }
    },
    [navigate, openPage]
  );

  useEffect(() => {
    const command: AppCommand = (id) => run(id, document.activeElement);
    appCommand = command;
    return () => {
      if (appCommand === command) appCommand = null;
    };
  }, [run]);

  useEffect(() => trackAreas(), []);
  useEffect(() => reportTerminalFocus(), []);

  const answer: RunShortcut = (id, event) => run(id, event.target);
  usePageShortcuts(answer);

  // The application menu. New Chat and Close Tab do their work whatever is open over the page, as
  // they always have; the rest wait for a menu or a dialog to close, like the page's own keys.
  useEffect(() => {
    const { electron } = window;
    const stops = [
      electron.on(
        'new-chat-tab',
        (_event, byKey: unknown) => void run('chat.new', document.activeElement, byKey === true)
      ),
      electron.on(
        'close-active-tab',
        (_event, byKey: unknown) => void run('tab.close', document.activeElement, byKey === true)
      ),
      electron.on('toggle-side-panel', () => void runAppCommand('panel.toggle')),
      // This window was brought to the front, to type in. It stays on the page it shows.
      electron.on('focus-input', () => void (overlayHasTheKeyboard() || focusMessageBox())),
      electron.on('run-command', (_event, id: unknown, byKey: unknown) => {
        if (!isCommand(id)) return;
        // ⌘K clears a terminal, as every Mac terminal does. The menu's own item still searches.
        const clears = id === 'chats.search' && byKey === true && isTerminalFocused();
        runAppCommand(clears ? 'terminal.clear' : id);
      }),
    ];
    return () => stops.forEach((stop) => stop());
  }, [run]);

  return { openPage };
}
