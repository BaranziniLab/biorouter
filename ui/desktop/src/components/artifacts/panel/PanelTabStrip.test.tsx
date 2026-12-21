import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import PanelViewer from '../ArtifactViewer';
import { PREVIEW_COPY } from '../copy';
import { panelStore } from './panelStore';
import { installPanelDesktop, pageState, TEST_PANEL } from './panelTestKit';
import type { PanelPlace } from './panelTypes';

/**
 * The strip of the side panel's tabs (panel.md 7): names that tell two files apart, what the agent
 * does not see, and the menu and the buttons of a tab.
 */

const model = vi.hoisted(() => ({ tier: 'public' as 'public' | 'private' }));
vi.mock('../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({ currentProvider: 'baseten' }),
}));
vi.mock('../../ConfigContext', () => {
  const getProviders = async () => [
    { name: 'baseten', resolved_tier: model.tier, metadata: { display_name: 'Baseten' } },
  ];
  return { useConfig: () => ({ getProviders }) };
});

const file = (path: string): PanelPlace => ({ kind: 'file', path });
const open = (place: PanelPlace, title: string) =>
  panelStore.openPlace(TEST_PANEL, place, title, { newTab: true }).tabId;

async function show(surface: 'chat' | 'replay' = 'chat') {
  const panelKey = TEST_PANEL;
  await act(async () => {
    render(
      <ThemeProvider>
        <PanelViewer panelKey={panelKey} surface={surface} workingDir="/work" onClose={vi.fn()} />
      </ThemeProvider>
    );
  });
}

const state = () => panelStore.get(TEST_PANEL);
const tab = (name: string | RegExp) => screen.getByRole('tab', { name });
const names = () => screen.getAllByRole('tab').map((each) => each.textContent);

beforeEach(() => {
  model.tier = 'public';
});
afterEach(() => Reflect.deleteProperty(window, 'electron'));

describe('the tabs', () => {
  it('names two files of one name by the folder that tells them apart', async () => {
    installPanelDesktop();
    open(file('/work/a/notes.md'), 'notes.md');
    open(file('/work/b/notes.md'), 'notes.md');
    open(file('/work/genes.csv'), 'genes.csv');
    await show();
    expect(names()).toEqual(['notes.mda', 'notes.mdb', 'genes.csv']);
    expect(tab('notes.md, a')).toHaveAttribute('title', '/work/a/notes.md');
    expect(tab('notes.md, b')).toHaveAttribute('title', '/work/b/notes.md');
    expect(
      screen.getByRole('button', { name: PREVIEW_COPY.closeTab('notes.md, b') })
    ).toBeVisible();
    expect(tab('genes.csv')).toHaveAttribute('aria-selected', 'true');
  });

  it('the + after the last tab opens an empty one, ready to type in', async () => {
    installPanelDesktop();
    open(file('/work/genes.csv'), 'genes.csv');
    await show();
    await userEvent.click(screen.getByTestId('artifact-tab-new'));
    expect(names()).toEqual(['genes.csv', PREVIEW_COPY.newTab]);
    expect(screen.getByTestId('panel-location-input')).toHaveFocus();
  });

  it('closes one with its ×, a middle click or its menu', async () => {
    installPanelDesktop();
    for (const name of ['a.R', 'b.R', 'c.R', 'd.R']) open(file(`/work/${name}`), name);
    await show();
    await userEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.closeTab('a.R') }));
    fireEvent(tab('b.R'), new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    fireEvent.contextMenu(tab('c.R'));
    await userEvent.click(await screen.findByRole('menuitem', { name: PREVIEW_COPY.close }));
    expect(names()).toEqual(['d.R']);
  });

  it('opens its menu from the keyboard, where one letter takes an item', async () => {
    installPanelDesktop();
    const id = open(file('/work/genes.csv'), 'genes.csv');
    await show();
    tab('genes.csv').focus();
    fireEvent.keyDown(tab('genes.csv'), { key: 'F10', shiftKey: true });
    const hide = await screen.findByRole('menuitem', { name: PREVIEW_COPY.hideFromAgent });
    const letter = hide.getAttribute('aria-keyshortcuts');
    expect(letter).toMatch(/^[A-Z]$/i);
    act(() => hide.focus());
    fireEvent.keyDown(hide, { key: letter!.toLowerCase() });
    expect(state().tabs.find((each) => each.id === id)?.hidden).toBe(true);
  });

  it('a saved chat has no + and nothing to hide from an agent', async () => {
    installPanelDesktop();
    open(file('/work/genes.csv'), 'genes.csv');
    await show('replay');
    expect(screen.queryByTestId('artifact-tab-new')).toBeNull();
    fireEvent.contextMenu(tab('genes.csv'));
    const menu = await screen.findByRole('menu');
    expect(
      within(menu)
        .getAllByRole('menuitem')
        .map((item) => item.textContent)
    ).toEqual([expect.stringContaining(PREVIEW_COPY.close)]);
  });
});

describe('what the agent does not see', () => {
  it('marks a hidden tab with an eye, and says so in its name', async () => {
    installPanelDesktop();
    const id = open(file('/work/genes.csv'), 'genes.csv');
    await show();
    expect(screen.queryByTestId('artifact-tab-hidden')).toBeNull();
    act(() => panelStore.setHidden(TEST_PANEL, id, true));
    expect(screen.getByTestId('artifact-tab-hidden')).toHaveAttribute(
      'title',
      PREVIEW_COPY.hiddenFromAgent
    );
    expect(tab('genes.csv, hidden from the agent')).toBeInTheDocument();
  });

  it('marks a website the person said no to, and showing it again is a yes', async () => {
    const { browser, report } = installPanelDesktop();
    const answerSite = vi.fn(async () => true);
    Object.assign(browser, { answerSite });
    open({ kind: 'web', url: 'https://example.com/', origin: 'person' }, 'example.com');
    await show();
    const viewId = browser.create.mock.calls[0][0];
    await report(viewId, {
      ...pageState('https://example.com/'),
      site: 'example.com',
      answer: 'no',
    });
    await waitFor(() => expect(screen.getByTestId('artifact-tab-hidden')).toBeInTheDocument());
    fireEvent.contextMenu(screen.getByRole('tab'));
    await userEvent.click(await screen.findByRole('menuitem', { name: PREVIEW_COPY.showToAgent }));
    expect(answerSite).toHaveBeenCalledWith(viewId, 'example.com', 'yes', 'baseten');
  });

  it('a private model reads the same website, so nothing is marked', async () => {
    model.tier = 'private';
    const { browser, report } = installPanelDesktop();
    open({ kind: 'web', url: 'https://example.com/', origin: 'person' }, 'example.com');
    await show();
    await report(browser.create.mock.calls[0][0], {
      ...pageState('https://example.com/'),
      site: 'example.com',
      answer: 'no',
    });
    await act(async () => {});
    expect(screen.queryByTestId('artifact-tab-hidden')).toBeNull();
  });
});
