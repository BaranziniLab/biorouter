import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import { BROWSER_SURFACE_MARKER } from '../../../utils/surface';
import { ArtifactChatProvider, createArtifactIndexStore } from '../ArtifactChatContext';
import PanelViewer from '../ArtifactViewer';
import { EMPTY_ARTIFACT_INDEX, type ArtifactEntry } from '../artifactIndex';
import type { ArtifactSource } from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';
import { activeTabOf, currentEntry } from './panelHistory';
import { panelStore } from './panelStore';
import { installPanelDesktop, TEST_PANEL } from './panelTestKit';
import type { PanelPlace } from './panelTypes';
import { CHAT_ROWS } from './StartPage';

/** An empty tab: what it can become, and what the chat made (panel.md 10). */

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ getProviders: async () => [] }),
}));

const WORK = '/work/study';
const START: PanelPlace = { kind: 'start' };

const made = (path: string): ArtifactEntry => {
  const title = path.split('/').pop()!;
  const source: ArtifactSource = { kind: 'file', title, path };
  return {
    key: `file:${path}`,
    kind: 'file',
    title,
    turn: 1,
    messageIndex: 1,
    version: 1,
    text: () => title,
    source: () => source,
  };
};

async function show(entries: ArtifactEntry[] = [], place: PanelPlace = START) {
  panelStore.openPlace(TEST_PANEL, place, PREVIEW_COPY.newTab, { newTab: true });
  const panelKey = TEST_PANEL;
  const index = createArtifactIndexStore({ ...EMPTY_ARTIFACT_INDEX, entries });
  await act(async () => {
    render(
      <ThemeProvider>
        <ArtifactChatProvider value={{ index }}>
          <PanelViewer
            panelKey={panelKey}
            surface="chat"
            sessionId="s1"
            workingDir={WORK}
            onClose={vi.fn()}
          />
        </ArtifactChatProvider>
      </ThemeProvider>
    );
  });
}

const state = () => panelStore.get(TEST_PANEL);
const front = () => currentEntry(activeTabOf(state()))!;
const field = () => screen.getByTestId('panel-location-input') as HTMLInputElement;
const rows = () => screen.queryAllByRole('option').map((row) => row.getAttribute('aria-label'));
const row = (name: string | RegExp) => screen.getByRole('option', { name });

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  Reflect.deleteProperty(window, 'electron');
});

describe('an empty tab', () => {
  it('has its field, the things it can open and the chat’s own, and no heading of its own', async () => {
    installPanelDesktop();
    await show([made(`${WORK}/R/volcano.R`), made(`${WORK}/genes.csv`)]);
    expect(field().placeholder).toBe(PREVIEW_COPY.typeAddressOrPath);
    expect(rows()).toEqual([
      PREVIEW_COPY.openAFile,
      PREVIEW_COPY.openAFolder,
      PREVIEW_COPY.openAWebsite,
      expect.stringMatching(/^study, /),
      PREVIEW_COPY.decisionsInChat,
      'volcano.R, R',
      'genes.csv',
    ]);
    expect(screen.getByRole('group', { name: PREVIEW_COPY.fromThisChat })).toBeInTheDocument();
    expect(screen.getByText(PREVIEW_COPY.orDrop)).toBeInTheDocument();
    expect(screen.queryByRole('heading')).toBeNull();
  });

  it('becomes what a row names, in the same tab', async () => {
    installPanelDesktop();
    await show([made(`${WORK}/genes.csv`)]);
    await userEvent.click(row('genes.csv'));
    expect(front().place).toEqual({ kind: 'file', path: `${WORK}/genes.csv` });
    expect(state().tabs).toHaveLength(1);
  });

  it('opens a row in a new tab with the modifier', async () => {
    installPanelDesktop();
    await show([made(`${WORK}/genes.csv`)]);
    fireEvent.click(row('genes.csv'), { metaKey: true });
    expect(state().tabs).toHaveLength(2);
    expect(front().place).toEqual({ kind: 'file', path: `${WORK}/genes.csv` });
  });

  it('asks the computer for a file or a folder, from the working folder', async () => {
    const { panelFiles } = installPanelDesktop();
    panelFiles.choose.mockResolvedValueOnce(null).mockResolvedValueOnce('/data/plates');
    await show();
    // Cancelled: the tab is as it was.
    await userEvent.click(row(PREVIEW_COPY.openAFile));
    expect(panelFiles.choose).toHaveBeenLastCalledWith('file', WORK);
    expect(front().place).toEqual(START);
    await userEvent.click(row(PREVIEW_COPY.openAFolder));
    expect(panelFiles.choose).toHaveBeenLastCalledWith('folder', WORK);
    await waitFor(() => expect(front().place).toEqual({ kind: 'file', path: '/data/plates' }));
  });

  it('asks for an address after "Open a website", and lists the bookmarks', async () => {
    const { browser } = installPanelDesktop({
      bookmarks: [{ url: 'https://www.ucsf.edu/', title: 'UCSF' }],
    });
    await show();
    expect(browser.bookmarks).not.toHaveBeenCalled();
    await userEvent.click(row(PREVIEW_COPY.openAWebsite));
    expect(field()).toHaveFocus();
    expect(field().placeholder).toBe(PREVIEW_COPY.typeAddress);
    const marks = await screen.findByRole('group', { name: PREVIEW_COPY.bookmarks });
    await userEvent.click(within(marks).getByRole('option', { name: /^UCSF/ }));
    expect(front().place).toMatchObject({
      kind: 'web',
      url: 'https://www.ucsf.edu/',
      origin: 'person',
    });
  });

  it('folds a long chat’s things, and shows them all when asked', async () => {
    installPanelDesktop();
    const total = CHAT_ROWS + 6;
    await show(Array.from({ length: total }, (_, at) => made(`${WORK}/plot-${at}.png`)));
    const group = screen.getByRole('group', { name: PREVIEW_COPY.fromThisChat });
    expect(within(group).getAllByRole('option')).toHaveLength(CHAT_ROWS);
    await userEvent.click(within(group).getByRole('button', { name: /^Show all/ }));
    expect(within(group).getAllByRole('option')).toHaveLength(total);
  });

  it('says what a browser cannot open, and offers nothing that would not work', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    installPanelDesktop({ desktop: false });
    await show([made(`${WORK}/genes.csv`)]);
    expect(screen.getByText(PREVIEW_COPY.onlyOnDesktop)).toBeInTheDocument();
    expect(rows()).toEqual([PREVIEW_COPY.decisionsInChat, 'genes.csv']);
    expect(field().placeholder).toBe(PREVIEW_COPY.typePath);
    expect(screen.queryByText(PREVIEW_COPY.orDrop)).toBeNull();
  });
});

describe('the list under the field', () => {
  const entries = [made(`${WORK}/genes.csv`), made(`${WORK}/volcano.R`)];
  const pages = [
    { url: 'https://pubmed.ncbi.nlm.nih.gov/1/', title: 'Myelin genes', bookmarked: false },
  ];

  it('keeps what the typed words are in, and adds the person’s own history', async () => {
    const { browser } = installPanelDesktop({ pages });
    await show(entries);
    await userEvent.type(field(), 'genes');
    await waitFor(() =>
      expect(rows()).toEqual(['genes.csv', 'Myelin genes, pubmed.ncbi.nlm.nih.gov/1'])
    );
    // One question for a word typed at once, not one for each letter.
    expect(browser.suggest.mock.calls).toEqual([['genes']]);
    expect(screen.getByRole('group', { name: PREVIEW_COPY.pagesVisited })).toBeInTheDocument();
  });

  it('is walked with the arrows, and Enter takes the highlighted row', async () => {
    installPanelDesktop();
    await show(entries);
    await userEvent.type(field(), 'r');
    expect(rows()).toEqual(['volcano.R']);
    expect(field().getAttribute('aria-activedescendant')).toBeNull();
    await userEvent.keyboard('{ArrowDown}');
    expect(field().getAttribute('aria-activedescendant')).toBe(row('volcano.R').id);
    expect(row('volcano.R')).toHaveAttribute('aria-selected', 'true');
    // Past the end the highlight goes, and Enter is the field's again.
    await userEvent.keyboard('{ArrowDown}');
    expect(field().getAttribute('aria-activedescendant')).toBeNull();
    await userEvent.keyboard('{ArrowUp}{Enter}');
    expect(front().place).toEqual({ kind: 'file', path: `${WORK}/volcano.R` });
  });

  it('stands over a page while its address is being changed, and the page waits hidden', async () => {
    const { browser } = installPanelDesktop({ pages });
    await show([], { kind: 'web', url: 'https://example.com/', origin: 'person' });
    const viewId = browser.create.mock.calls[0][0];
    await userEvent.click(screen.getByTestId('panel-location'));
    expect(screen.queryByTestId('panel-start-page')).toBeNull();
    await userEvent.keyboard('myelin');
    const found = await screen.findByRole('option', { name: /^Myelin genes/ });
    await waitFor(() => expect(browser.setVisible).toHaveBeenLastCalledWith(viewId, false));
    await userEvent.click(found);
    expect(browser.navigate).toHaveBeenLastCalledWith(viewId, 'https://pubmed.ncbi.nlm.nih.gov/1/');
    expect(screen.queryByTestId('panel-start-page')).toBeNull();
  });
});
