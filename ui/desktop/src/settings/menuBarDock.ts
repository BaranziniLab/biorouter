import { noteWindowSettingChanged } from './windowSettingChanged';

/**
 * Settings > App > General: Show in menu bar and Show in Dock (macOS). At least one of the two
 * stays on, or the app has no visible handle, so hiding one while the other is hidden turns the
 * other back on first.
 *
 * Shared by the Settings page and the window applier (agent-settings S4, `appliers.ts`), so a
 * chat that hides both gets exactly what two clicks would: the second hide turns the first back
 * on. The page's one second hold on the Dock switch guards a stray click and stays on the page;
 * a chat's change does not replay it.
 */
export interface MenuBarDockBridge {
  setMenuBarIcon: (show: boolean, changeId?: string) => Promise<boolean>;
  setDockIcon: (show: boolean, changeId?: string) => Promise<boolean>;
}

/** What main last confirmed; `undefined` until it has answered. */
export interface MenuBarDockState {
  menuBar: boolean | undefined;
  dock: boolean | undefined;
}

export interface MenuBarDockOptions {
  isMacOS: boolean;
  /** The chat change this carries out; main ignores a change id it has already carried out. */
  changeId?: string;
  bridge?: MenuBarDockBridge;
}

function bridgeOf(options: MenuBarDockOptions): MenuBarDockBridge {
  const bridge = options.bridge ?? window.electron;
  const { changeId } = options;
  // The page's own clicks carry no change id, and call main exactly as they always did.
  if (changeId === undefined) return bridge;
  return {
    setMenuBarIcon: (show) => bridge.setMenuBarIcon(show, changeId),
    setDockIcon: (show) => bridge.setDockIcon(show, changeId),
  };
}

/** Show or hide the menu bar icon. Returns the pair as main confirmed it. */
export async function setMenuBarIcon(
  show: boolean,
  state: MenuBarDockState,
  options: MenuBarDockOptions
): Promise<MenuBarDockState> {
  const bridge = bridgeOf(options);
  let next = { ...state };
  if (!show && state.dock === false && options.isMacOS) {
    if (!(await bridge.setDockIcon(true))) return state;
    next = { ...next, dock: true };
  }
  if (await bridge.setMenuBarIcon(show)) next = { ...next, menuBar: show };
  noteWindowSettingChanged();
  return next;
}

/** Show or hide the Dock icon (macOS). Returns the pair as main confirmed it. */
export async function setDockIcon(
  show: boolean,
  state: MenuBarDockState,
  options: MenuBarDockOptions
): Promise<MenuBarDockState> {
  const bridge = bridgeOf(options);
  let next = { ...state };
  if (!show && state.menuBar === false) {
    if (!(await bridge.setMenuBarIcon(true))) return state;
    next = { ...next, menuBar: true };
  }
  if (await bridge.setDockIcon(show)) next = { ...next, dock: show };
  noteWindowSettingChanged();
  return next;
}

/**
 * Apply a change to one or both, in the page's order (menu bar, then Dock), as the clicks would.
 */
export async function applyMenuBarDock(
  change: { menuBar?: boolean; dock?: boolean },
  state: MenuBarDockState,
  options: MenuBarDockOptions
): Promise<MenuBarDockState> {
  let next = state;
  if (change.menuBar !== undefined) next = await setMenuBarIcon(change.menuBar, next, options);
  if (change.dock !== undefined) next = await setDockIcon(change.dock, next, options);
  return next;
}
