/**
 * Show in menu bar and Show in Dock: at least one stays on. Hiding both turns the other back on,
 * exactly as two clicks would, whether the page or a chat's change asks (agent-settings S4).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SettingDelta } from '../api';
import { applyWindowDeltas, resetAppliersForTests } from './appliers';
import { applyMenuBarDock, setDockIcon, setMenuBarIcon } from './menuBarDock';

/** A main process stub: the pair it holds, and every call in order. */
function fakeMain(initial: { menuBar: boolean; dock: boolean }) {
  const state = { ...initial };
  const calls: string[] = [];
  return {
    state,
    calls,
    platform: 'darwin',
    getMenuBarIconState: async () => state.menuBar,
    getDockIconState: async () => state.dock,
    setMenuBarIcon: vi.fn(async (show: boolean, changeId?: string) => {
      calls.push(`menuBar=${show}${changeId ? ` ${changeId}` : ''}`);
      state.menuBar = show;
      return true;
    }),
    setDockIcon: vi.fn(async (show: boolean, changeId?: string) => {
      calls.push(`dock=${show}${changeId ? ` ${changeId}` : ''}`);
      state.dock = show;
      return true;
    }),
  };
}

beforeEach(() => resetAppliersForTests());
afterEach(() => vi.unstubAllGlobals());

describe('the page', () => {
  it('leaves the remaining icon visible when the other cannot be restored', async () => {
    const menuOnly = fakeMain({ menuBar: true, dock: false });
    menuOnly.setDockIcon.mockResolvedValueOnce(false);
    expect(
      await setMenuBarIcon(false, menuOnly.state, { isMacOS: true, bridge: menuOnly })
    ).toEqual({ menuBar: true, dock: false });
    expect(menuOnly.setMenuBarIcon).not.toHaveBeenCalled();
    const dockOnly = fakeMain({ menuBar: false, dock: true });
    dockOnly.setMenuBarIcon.mockResolvedValueOnce(false);
    expect(await setDockIcon(false, dockOnly.state, { isMacOS: true, bridge: dockOnly })).toEqual({
      menuBar: false,
      dock: true,
    });
    expect(dockOnly.setDockIcon).not.toHaveBeenCalled();
  });

  it('hiding the menu bar icon while the Dock icon is hidden shows the Dock icon first', async () => {
    const main = fakeMain({ menuBar: true, dock: false });
    const next = await setMenuBarIcon(
      false,
      { menuBar: true, dock: false },
      {
        isMacOS: true,
        bridge: main,
      }
    );
    expect(main.calls).toEqual(['dock=true', 'menuBar=false']);
    expect(next).toEqual({ menuBar: false, dock: true });
  });

  it('hiding the Dock icon while the menu bar icon is hidden shows the menu bar icon first', async () => {
    const main = fakeMain({ menuBar: false, dock: true });
    const next = await setDockIcon(
      false,
      { menuBar: false, dock: true },
      {
        isMacOS: true,
        bridge: main,
      }
    );
    expect(main.calls).toEqual(['menuBar=true', 'dock=false']);
    expect(next).toEqual({ menuBar: true, dock: false });
  });

  it('hiding both, as two clicks, leaves the menu bar icon on', async () => {
    const main = fakeMain({ menuBar: true, dock: true });
    const next = await applyMenuBarDock(
      { menuBar: false, dock: false },
      { menuBar: true, dock: true },
      { isMacOS: true, bridge: main }
    );
    expect(main.calls).toEqual(['menuBar=false', 'menuBar=true', 'dock=false']);
    expect(next).toEqual({ menuBar: true, dock: false });
    // The page's own clicks call main as they always did, with no change id.
    expect(main.setMenuBarIcon.mock.calls[0]).toEqual([false]);
  });
});

describe('a chat change', () => {
  it('hiding both turns the menu bar back on, with the change id, and answers what moved', async () => {
    const main = fakeMain({ menuBar: true, dock: true });
    vi.stubGlobal('electron', main);
    const deltas: SettingDelta[] = [
      {
        id: 'general.menu_bar_icon',
        owner: 'main',
        group: 'menu_bar_dock',
        value: false,
        changeId: 'c-menu',
      },
      {
        id: 'general.dock_icon',
        owner: 'main',
        group: 'menu_bar_dock',
        value: false,
        changeId: 'c-dock',
      },
    ];
    const report = vi.fn();
    const answers = await applyWindowDeltas(deltas, { report });
    expect(main.calls).toEqual([
      'menuBar=false c-menu,c-dock',
      'menuBar=true c-menu,c-dock',
      'dock=false c-menu,c-dock',
    ]);
    expect(main.state).toEqual({ menuBar: true, dock: false });
    expect(answers.applied).toEqual([{ changeId: 'c-dock', before: true, after: false }]);
    expect(answers.skipped).toEqual([{ changeId: 'c-menu', reason: 'unmoved' }]);
    expect(report).toHaveBeenCalledTimes(1);
  });
});
