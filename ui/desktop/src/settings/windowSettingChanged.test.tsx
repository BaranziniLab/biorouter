/**
 * A window reports its settings snapshot as soon as one of its own values changes (agent-settings
 * S4), not at the next twenty-second heartbeat: the daemon answers "already" and shows a card's
 * current value from that snapshot. Each owner a person changes a window-owned or main-owned value
 * through raises `WINDOW_SETTING_CHANGED_EVENT`; `clientState.test.ts` checks that the event sends
 * the report.
 */
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../hooks/use-mobile', () => ({ useIsMobile: () => false }));

import { ThemeProvider } from '../contexts/ThemeContext';
import ThemeSelector from '../components/BioRouterSidebar/ThemeSelector';
import { setSidebarChatView } from '../components/BioRouterSidebar/useSidebarChatView';
import {
  resetSummaryRailPreferenceForTests,
  setSummaryRailPreference,
} from '../components/Layout/summaryRailPreference';
import { writeLinkTarget } from '../components/artifacts/linkPreference';
import { writeDictationViewer } from '../components/dictation/dictationViewer';
import { resetFnKeyStoreForTests, setFnKeySettings } from '../components/dictation/fnKeyStore';
import { homeUsageRangeStore } from '../components/sessions/homeUsageRange';
import { SpellcheckRow } from '../components/settings/chat/SpellcheckToggle';
import { SidebarProvider, SidebarTrigger, useSidebar } from '../components/ui/sidebar';
import { setFontSize } from '../hooks/useFontSize';
import { setDockIcon, setMenuBarIcon } from './menuBarDock';
import { WINDOW_SETTING_CHANGED_EVENT } from './windowSettingChanged';

let raised = 0;
const count = () => {
  raised += 1;
};

const originalElectron = window.electron;

beforeEach(() => {
  localStorage.clear();
  resetSummaryRailPreferenceForTests();
  resetFnKeyStoreForTests();
  raised = 0;
  window.addEventListener(WINDOW_SETTING_CHANGED_EVENT, count);
});

afterEach(() => {
  window.removeEventListener(WINDOW_SETTING_CHANGED_EVENT, count);
  cleanup();
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: originalElectron,
  });
});

function installBridge(extra: Record<string, unknown> = {}) {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: {
      platform: 'darwin',
      on: vi.fn(() => () => {}),
      off: vi.fn(),
      broadcastThemeChange: vi.fn(),
      ...extra,
    },
  });
}

describe("a window's own change to one of its values", () => {
  it('is raised by every store a person writes through', async () => {
    const writes: [string, () => unknown][] = [
      ['text size', () => setFontSize('large')],
      ['chat list', () => setSidebarChatView({ groupBy: 'folder', sortBy: 'name' })],
      ['summary panel', () => setSummaryRailPreference('closed')],
      ['home usage range', () => homeUsageRangeStore.set('7d')],
      ['open links in', () => writeLinkTarget('default')],
      ['microphone settings', () => writeDictationViewer({ noiseReduction: false })],
    ];
    for (const [name, write] of writes) {
      const before = raised;
      await write();
      expect(raised, name).toBe(before + 1);
    }
  });

  it("is raised by main's values a Settings switch writes", async () => {
    const bridge = {
      setMenuBarIcon: vi.fn(async () => true),
      setDockIcon: vi.fn(async () => true),
    };
    await setMenuBarIcon(false, { menuBar: true, dock: true }, { isMacOS: true, bridge });
    expect(raised).toBe(1);
    await setDockIcon(false, { menuBar: false, dock: true }, { isMacOS: true, bridge });
    expect(raised).toBe(2);

    installBridge({
      dictationFnSet: vi.fn(async () => null),
      dictationFnGet: vi.fn(async () => null),
    });
    await setFnKeySettings({
      enabled: false,
      otherApps: false,
      combination: 'automatic',
      modifier: 'option',
    });
    expect(raised).toBe(3);
  });

  it('is raised by the Spellcheck switch', async () => {
    installBridge({
      getSpellcheckState: vi.fn(async () => true),
      setSpellcheck: vi.fn(async () => true),
    });
    render(<SpellcheckRow />);
    const control = await screen.findByRole('switch');
    await waitFor(() => expect(control).toHaveAttribute('aria-checked', 'true'));
    raised = 0;
    fireEvent.click(control);
    await waitFor(() => expect(raised).toBe(1));
  });

  it('is raised by a click on the theme, and not by the first render', async () => {
    installBridge();
    render(
      <ThemeProvider>
        <ThemeSelector />
      </ThemeProvider>
    );
    expect(raised).toBe(0);
    fireEvent.click(screen.getByTestId('dark-mode-button'));
    await waitFor(() => expect(raised).toBe(1));
  });

  it('is raised when the sidebar opens, closes or changes width, and not by the first render', async () => {
    installBridge();
    let nudge: ((delta: number) => void) | undefined;
    function Probe() {
      nudge = useSidebar().nudgeWidth;
      return null;
    }
    render(
      <SidebarProvider>
        <SidebarTrigger />
        <Probe />
      </SidebarProvider>
    );
    expect(raised).toBe(0);
    fireEvent.click(screen.getByRole('button', { name: 'Toggle sidebar' }));
    await waitFor(() => expect(raised).toBe(1));
    act(() => nudge?.(-16));
    await waitFor(() => expect(raised).toBe(2));
  });
});
