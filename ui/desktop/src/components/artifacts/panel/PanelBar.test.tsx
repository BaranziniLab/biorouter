import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import { BROWSER_SURFACE_MARKER } from '../../../utils/surface';
import { ArtifactChatProvider, createArtifactIndexStore } from '../ArtifactChatContext';
import PanelViewer from '../ArtifactViewer';
import { EMPTY_ARTIFACT_INDEX, type ArtifactEntry } from '../artifactIndex';
import type { ArtifactSource } from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';
import type { BarSpec } from './barSpec';
import { PanelBar, type PanelBarProps } from './PanelBar';
import { panelStore } from './panelStore';
import { installPanelDesktop, pageState, TEST_PANEL } from './panelTestKit';
import type { PanelPlace } from './panelTypes';

/** The one bar of the side panel: what it holds for each kind of thing (panel.md 8). */

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ getProviders: async () => [] }),
}));

const { back, forward, reload, showFiles, selectArea, moreActions } = PREVIEW_COPY;
const bar = () => screen.getByRole('toolbar');
const buttons = () =>
  within(bar())
    .queryAllByRole('button')
    .filter((button) => button.dataset.testid !== 'panel-location')
    .map((button) => button.getAttribute('aria-label'));

const figure: ArtifactEntry = {
  key: 'fig:a',
  kind: 'figure',
  title: 'Genes by effect',
  turn: 1,
  messageIndex: 1,
  version: 1,
  text: () => 'Genes by effect',
  source: (): ArtifactSource => ({
    kind: 'html',
    key: 'fig:a',
    title: 'Genes by effect',
    html: '<p>figure</p>',
  }),
};

async function show(place: PanelPlace, surface: 'chat' | 'replay' = 'chat') {
  panelStore.openPlace(TEST_PANEL, place, 'One', { newTab: true });
  const panelKey = TEST_PANEL;
  const index = createArtifactIndexStore({
    ...EMPTY_ARTIFACT_INDEX,
    entries: [figure],
    current: (key) => (key === figure.key ? figure : undefined),
  });
  await act(async () => {
    render(
      <ThemeProvider>
        <ArtifactChatProvider value={{ index }}>
          <PanelViewer
            panelKey={panelKey}
            surface={surface}
            sessionId="s1"
            workingDir="/work"
            onClose={vi.fn()}
          />
        </ArtifactChatProvider>
      </ThemeProvider>
    );
  });
}

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  Reflect.deleteProperty(window, 'electron');
});

describe('what the bar holds', () => {
  it('a file: its folder, the way back, its place and what can be done with it', async () => {
    installPanelDesktop();
    await show({ kind: 'file', path: '/work/a.R' });
    await waitFor(() =>
      expect(buttons()).toEqual([
        showFiles,
        back,
        forward,
        reload,
        'Copy text',
        selectArea,
        moreActions,
      ])
    );
    for (const name of [back, forward]) {
      expect(screen.getByRole('button', { name })).toBeDisabled();
    }
  });

  it('a folder has the same bar, with nothing to copy', async () => {
    installPanelDesktop({ files: { '/work/study': ['a.R'] } });
    const list = window.electron.readArtifactFile as ReturnType<typeof vi.fn>;
    list.mockResolvedValue({ kind: 'directory', title: 'study', path: '/work/study', found: true });
    await show({ kind: 'file', path: '/work/study' });
    expect(await screen.findByTestId('folder-listing')).toBeInTheDocument();
    expect(buttons()).toEqual([showFiles, back, forward, reload, selectArea, moreActions]);
  });

  it('a website has no folder, and its page says where Back goes', async () => {
    const { browser, report } = installPanelDesktop();
    await show({ kind: 'web', url: 'https://example.com/', origin: 'person' });
    await report(browser.create.mock.calls[0][0], {
      ...pageState('https://example.com/b'),
      canGoBack: true,
      canGoForward: false,
    });
    expect(buttons().slice(0, 3)).toEqual([back, forward, reload]);
    expect(buttons().slice(-2)).toEqual([selectArea, moreActions]);
    expect(screen.getByRole('button', { name: back })).toBeEnabled();
    expect(screen.getByRole('button', { name: forward })).toBeDisabled();
    await userEvent.click(screen.getByRole('button', { name: back }));
    expect(browser.control).toHaveBeenLastCalledWith(expect.anything(), 'back');
  });

  it('a loading page is stopped with the button that reloads it', async () => {
    const { browser, report } = installPanelDesktop();
    await show({ kind: 'web', url: 'https://example.com/', origin: 'person' });
    const viewId = browser.create.mock.calls[0][0];
    await report(viewId, { ...pageState('https://example.com/'), isLoading: true });
    await userEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.stopLoading }));
    expect(browser.control).toHaveBeenLastCalledWith(viewId, 'stop');
    await report(viewId, pageState('https://example.com/'));
    expect(screen.getByRole('button', { name: reload })).toBeInTheDocument();
  });

  it('a figure has no folder and no way back: its tab holds only it', async () => {
    installPanelDesktop();
    await show({ kind: 'artifact', key: 'fig:a' });
    await waitFor(() => expect(buttons()).toContain(moreActions));
    for (const name of [showFiles, back, forward]) expect(buttons()).not.toContain(name);
    expect(buttons()).toContain(reload);
    // The tab above has the figure's name, and the bar does not say it again.
    expect(screen.getByTestId('panel-location')).toBeEmptyDOMElement();
    expect(screen.getByRole('tab', { name: /Genes by effect/ })).toBeInTheDocument();
  });

  it('a figure the chat no longer holds offers no Reload', async () => {
    installPanelDesktop();
    await show({ kind: 'artifact', key: 'fig:gone' });
    expect(await screen.findByTestId('artifact-error-state')).toBeInTheDocument();
    expect(buttons()).toEqual([moreActions]);
  });

  it('an empty tab has only its field', async () => {
    installPanelDesktop();
    await show({ kind: 'start' });
    expect(buttons()).toEqual([]);
    expect(within(bar()).getByRole('combobox')).toBeInTheDocument();
  });

  it('a saved chat can be read and copied, and asks no agent about an area', async () => {
    installPanelDesktop();
    await show({ kind: 'file', path: '/work/a.R' }, 'replay');
    await waitFor(() => expect(buttons()).toContain('Copy text'));
    expect(buttons()).not.toContain(selectArea);
    expect(screen.queryByText(PREVIEW_COPY.hideFromAgent)).toBeNull();
  });

  it('says in the menu why a browser cannot send an area, and draws no button for it', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    installPanelDesktop({ desktop: false });
    await show({ kind: 'file', path: '/work/a.R' });
    await waitFor(() => expect(buttons()).toContain('Copy text'));
    expect(buttons()).not.toContain(selectArea);
    await userEvent.click(screen.getByRole('button', { name: moreActions }));
    const item = await screen.findByRole('menuitem', { name: new RegExp(`^${selectArea}`) });
    expect(item).toHaveAttribute('aria-disabled', 'true');
    expect(item.textContent!.length).toBeGreaterThan(selectArea.length + 10);
  });
});

describe('what a viewer adds', () => {
  const props: PanelBarProps = {
    name: 'a.csv',
    tree: null,
    navigation: {
      canGoBack: false,
      canGoForward: false,
      isLoading: false,
      back: vi.fn(),
      forward: vi.fn(),
      reload: vi.fn(),
      stop: vi.fn(),
    },
    history: false,
    reload: false,
    location: <span>a.csv</span>,
    isEditing: false,
    spec: null,
    update: null,
    area: null,
    agent: null,
  };
  const draw = (patch: Partial<PanelBarProps>) => render(<PanelBar {...props} {...patch} />);

  it('a view switch says which view is shown', async () => {
    const onChange = vi.fn();
    const spec: BarSpec = {
      view: {
        value: 'table',
        onChange,
        options: [
          { value: 'table', label: PREVIEW_COPY.table },
          { value: 'raw', label: PREVIEW_COPY.raw },
        ],
      },
    };
    draw({ spec });
    expect(screen.getByRole('radio', { name: PREVIEW_COPY.table })).toBeChecked();
    await userEvent.click(screen.getByRole('radio', { name: PREVIEW_COPY.raw }));
    expect(onChange).toHaveBeenCalledWith('raw');
  });

  it('an update that waits stands before everything else, and says why', async () => {
    const run = vi.fn();
    draw({
      update: {
        label: PREVIEW_COPY.update,
        hint: PREVIEW_COPY.updateHint,
        disabled: false,
        run,
      },
      area: { active: true, unavailable: null, toggle: vi.fn() },
    });
    const [first, second] = within(bar()).getAllByRole('button');
    expect(first).toHaveAccessibleName(PREVIEW_COPY.update);
    expect(first).toHaveAccessibleDescription(PREVIEW_COPY.updateHint);
    expect(second).toHaveAccessibleName(PREVIEW_COPY.cancelArea);
    expect(second).toHaveAttribute('aria-pressed', 'true');
    await userEvent.click(first);
    expect(run).toHaveBeenCalledOnce();
  });

  it('the menu keeps its groups apart, with the agent’s item last', async () => {
    const toggle = vi.fn();
    draw({
      spec: {
        more: [
          { id: 'a', action: 'reveal', label: 'One', run: vi.fn(), group: 0 },
          { id: 'b', action: 'copy-link', label: 'Two', run: vi.fn(), group: 1 },
        ],
      },
      agent: { hidden: false, toggle },
    });
    await userEvent.click(screen.getByRole('button', { name: moreActions }));
    const menu = await screen.findByRole('menu');
    expect(within(menu).getAllByRole('separator')).toHaveLength(2);
    const items = within(menu).getAllByRole('menuitem');
    expect(items.map((item) => item.textContent?.slice(0, 3))).toEqual(['One', 'Two', 'Hid']);
    await userEvent.click(items[2]);
    expect(toggle).toHaveBeenCalledOnce();
  });
});
