import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { TooltipProvider } from '../../ui/Tooltip';
import { PanelHeaderButton } from './PanelHeaderButton';
import { panelStore, resetPanelStoreForTests } from './panelStore';
import {
  isPanelToggleChord,
  requestClosePanelTab,
  requestPanelToggle,
  resetPanelCommands,
  usePanelCommands,
} from './panelToggleRegistry';
import type { PanelKey } from './panelTypes';
import { usePanel } from './usePanel';

/** A host as a chat is one: the button, its panel's commands, and the store. */
function Host({
  panelKey = 'tab:new',
  enabled = true,
}: {
  panelKey?: PanelKey;
  enabled?: boolean;
}) {
  const panel = usePanel(panelKey);
  const toggle = () =>
    panel.open ? panelStore.closePanel(panelKey) : panelStore.openPanel(panelKey);
  usePanelCommands({ key: panelKey, enabled, toggle });
  return (
    <TooltipProvider>
      <PanelHeaderButton expanded={panel.open} controls="side-panel" onToggle={toggle} />
      {panel.open && (
        <aside id="side-panel" data-br-panel-artifact={panelKey}>
          <button type="button">inside</button>
        </aside>
      )}
    </TooltipProvider>
  );
}

const electron = window.electron;

beforeEach(() => {
  window.sessionStorage.clear();
  resetPanelStoreForTests();
  resetPanelCommands();
});

afterEach(() => {
  window.electron = electron;
  resetPanelStoreForTests();
  resetPanelCommands();
});

describe('PanelHeaderButton', () => {
  it('opens an empty panel on a chat with no tabs, and hides it keeping the tab', () => {
    render(<Host />);
    const button = screen.getByRole('button', { name: 'Show side panel' });
    expect(button).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(button);
    const panel = panelStore.get('tab:new');
    expect(panel.open).toBe(true);
    expect(panel.tabs).toHaveLength(1);
    expect(panel.tabs[0].entries[0].place).toEqual({ kind: 'start' });
    expect(screen.getByRole('button', { name: 'Hide side panel' })).toHaveAttribute(
      'aria-expanded',
      'true'
    );
    fireEvent.click(screen.getByRole('button', { name: 'Hide side panel' }));
    expect(panelStore.get('tab:new').open).toBe(false);
    expect(panelStore.get('tab:new').tabs).toHaveLength(1);
  });

  it('opens from the shortcut, and what a new chat opened is the chat’s once it starts', () => {
    render(<Host />);
    act(() => {
      expect(requestPanelToggle()).toBe(true);
    });
    expect(panelStore.get('tab:new').open).toBe(true);
    // The first message gives the chat its id: the panel goes with it.
    const key = panelStore.keyFor('s1', 'new');
    expect(key).toBe('chat:s1');
    expect(panelStore.get('chat:s1').open).toBe(true);
    expect(panelStore.get('chat:s1').tabs).toHaveLength(1);
  });

  /** A browser page's system, as `shortcuts/platform.ts` reads it. */
  const on = (platform: 'darwin' | 'win32' | 'linux') => {
    window.electron = { ...window.electron, platform } as typeof window.electron;
  };

  it('answers the registry’s key for this system, and no other', () => {
    const chord = (init: ConstructorParameters<typeof KeyboardEvent>[1]) =>
      isPanelToggleChord(new KeyboardEvent('keydown', { key: 'b', code: 'KeyB', ...init }));
    on('darwin');
    // Option types its own mark on a Mac keyboard, so the key's place decides there.
    expect(chord({ key: '∫', altKey: true, metaKey: true })).toBe(true);
    expect(chord({ metaKey: true })).toBe(false);
    expect(chord({ altKey: true, metaKey: true, shiftKey: true })).toBe(false);
    expect(chord({ key: 'B', ctrlKey: true, shiftKey: true })).toBe(false);
    on('win32');
    expect(chord({ key: 'B', ctrlKey: true, shiftKey: true })).toBe(true);
    expect(chord({ ctrlKey: true, altKey: true })).toBe(false);
  });

  it('says the registry’s key in its hint and to a screen reader', async () => {
    const pointer = userEvent.setup();
    on('darwin');
    const { unmount } = render(<Host />);
    const button = () => screen.getByRole('button', { name: 'Show side panel' });
    expect(button()).toHaveAttribute('aria-keyshortcuts', 'Meta+Alt+B');
    await pointer.hover(button());
    expect(await screen.findByRole('tooltip')).toHaveTextContent('Show side panel (⌥⌘B)');
    unmount();
    on('linux');
    render(<Host />);
    expect(button()).toHaveAttribute('aria-keyshortcuts', 'Control+Shift+B');
    await pointer.hover(button());
    expect(await screen.findByRole('tooltip')).toHaveTextContent('Show side panel (Ctrl+Shift+B)');
  });

  it('Cmd+W closes the panel tab in front only while focus is in the panel', () => {
    render(<Host />);
    fireEvent.click(screen.getByRole('button', { name: 'Show side panel' }));
    expect(requestClosePanelTab()).toBe(false);
    screen.getByRole('button', { name: 'inside' }).focus();
    act(() => {
      expect(requestClosePanelTab()).toBe(true);
    });
    expect(panelStore.get('tab:new').tabs).toHaveLength(0);
  });

  it('a host that is not on screen takes no command', () => {
    function Two() {
      const [shown] = useState(false);
      return <Host panelKey="tab:other" enabled={shown} />;
    }
    render(<Two />);
    expect(requestPanelToggle()).toBe(false);
  });
});
