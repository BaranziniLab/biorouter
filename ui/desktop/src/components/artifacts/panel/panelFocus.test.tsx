import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useId } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, describe, expect, it } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import { AppKeys } from '../../../test/AppKeys';
import { runCloseActiveTabCommand } from '../../../utils/closeActiveTabCommand';
import PanelViewer from '../ArtifactViewer';
import { PREVIEW_COPY } from '../copy';
import { useArtifactPanel } from '../useArtifactPanel';
import { PanelHeaderButton } from './PanelHeaderButton';
import { panelStore } from './panelStore';
import { installPanelDesktop, TEST_PANEL } from './panelTestKit';
import { requestPanelToggle, usePanelCommands } from './panelToggleRegistry';
import type { PanelKey } from './panelTypes';
import { usePanel } from './usePanel';
import { resetPanelWatchForTests } from './usePanelContent';

/** Where the keyboard is after each thing that shows, changes and hides the panel (panel.md 16). */

/** A chat with its header button and its panel, put together as Home and a chat do it. */
function Chat({ panelKey, active = true }: { panelKey: PanelKey; active?: boolean }) {
  const open = usePanel(panelKey).open;
  const id = useId();
  const panel = useArtifactPanel({ panelKey, isMobile: false });
  usePanelCommands({ key: panelKey, enabled: active, toggle: panel.togglePanel });
  return (
    <section ref={panel.splitPaneRef} {...panel.splitPaneProps} aria-label={panelKey}>
      <PanelHeaderButton
        expanded={open}
        controls={panel.presented ? id : undefined}
        onToggle={panel.togglePanel}
      />
      <textarea aria-label={`Message ${panelKey}`} />
      {panel.presented && (
        <PanelViewer {...panel.viewerProps} id={id} surface="chat" workingDir="/work" />
      )}
    </section>
  );
}

async function show(chats = [TEST_PANEL as PanelKey], active = chats[0]) {
  installPanelDesktop();
  await act(async () => {
    render(
      <MemoryRouter initialEntries={['/pair']}>
        <AppKeys />
        <ThemeProvider>
          {chats.map((key) => (
            <Chat key={key} panelKey={key} active={key === active} />
          ))}
        </ThemeProvider>
      </MemoryRouter>
    );
  });
}

const open = (name: string, key: PanelKey = TEST_PANEL) =>
  panelStore.openPlace(key, { kind: 'file', path: `/work/${name}` }, name, { newTab: true });
const tab = (name: string) => screen.getByRole('tab', { name });
const headerButton = (key: PanelKey = TEST_PANEL) =>
  screen.getByRole('region', { name: key }).querySelector('[data-testid="panel-header-button"]');
/** The panel's entrance, which draws it closed for its first frame. */
const entered = () =>
  waitFor(() =>
    expect(screen.getByTestId('artifact-viewer')).toHaveAttribute('data-panel-open', 'true')
  );

afterEach(() => {
  cleanup();
  // What the panel watches is sent a moment later, which may be after the window has gone.
  resetPanelWatchForTests();
  Reflect.deleteProperty(window, 'electron');
});

describe('showing the panel', () => {
  it.each([
    ['its button', () => userEvent.click(headerButton()!)],
    ['its key', async () => act(() => void requestPanelToggle())],
  ])('from %s, puts an empty one ready to type in', async (_, press) => {
    await show();
    screen.getByLabelText(`Message ${TEST_PANEL}`).focus();
    await press();
    await entered();
    expect(screen.getByTestId('panel-location-input')).toHaveFocus();
  });

  it('puts one that holds tabs on the tab in front', async () => {
    open('a.R');
    open('b.R');
    panelStore.closePanel(TEST_PANEL);
    await show();
    await userEvent.click(headerButton()!);
    await entered();
    expect(tab('b.R')).toHaveFocus();
  });

  it('leaves the focus in the chat when the chat opened something', async () => {
    await show();
    const message = screen.getByLabelText(`Message ${TEST_PANEL}`);
    message.focus();
    act(() => void open('a.R'));
    await entered();
    expect(message).toHaveFocus();
  });
});

describe('closing', () => {
  it('a tab behind the one in front leaves the keyboard on the one in front', async () => {
    open('a.R');
    open('b.R');
    await show();
    const close = screen.getByRole('button', { name: PREVIEW_COPY.closeTab('a.R') });
    close.focus();
    await userEvent.keyboard('{Enter}');
    expect(screen.queryByRole('tab', { name: 'a.R' })).toBeNull();
    expect(tab('b.R')).toHaveFocus();
  });

  it.each([
    [
      'the window’s close command',
      () =>
        act(() => {
          expect(runCloseActiveTabCommand(() => {})).toBe('panel-tab');
        }),
    ],
    [
      'its own ×',
      () => act(() => screen.getByRole('button', { name: PREVIEW_COPY.closeTab('a.R') }).click()),
    ],
  ])('the last tab with %s gives the keyboard to the button of its own chat', async (_, close) => {
    const other: PanelKey = 'chat:other';
    open('a.R');
    await show([other, TEST_PANEL], TEST_PANEL);
    tab('a.R').focus();
    close();
    expect(screen.queryByTestId('artifact-viewer')).toBeNull();
    expect(headerButton()).toHaveFocus();
  });

  it('the panel gives the keyboard back to its button', async () => {
    open('a.R');
    await show();
    await entered();
    tab('a.R').focus();
    act(() => void requestPanelToggle());
    expect(headerButton()).toHaveFocus();
  });

  it('takes no focus from the chat', async () => {
    open('a.R');
    await show();
    const message = screen.getByLabelText(`Message ${TEST_PANEL}`);
    message.focus();
    act(() => panelStore.closeTab(TEST_PANEL, panelStore.get(TEST_PANEL).tabs[0].id));
    expect(message).toHaveFocus();
  });
});

it('a key pressed in one chat’s panel is not the panel’s of the chat beside it', async () => {
  const other: PanelKey = 'chat:other';
  for (const key of [TEST_PANEL as PanelKey, other]) {
    open('a.R', key);
    open('b.R', key);
  }
  await show([TEST_PANEL, other]);
  // The second one drawn, and not the pane in use.
  const pressed = screen
    .getByRole('region', { name: other })
    .querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')!;
  fireEvent.keyDown(pressed, { key: 'Tab', code: 'Tab', ctrlKey: true });
  const front = (key: PanelKey) => {
    const { tabs, activeTabId } = panelStore.get(key);
    return tabs.findIndex((each) => each.id === activeTabId);
  };
  expect([front(TEST_PANEL), front(other)]).toEqual([1, 0]);
});
