import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import PanelViewer from '../ArtifactViewer';
import { PREVIEW_COPY } from '../copy';
import { startPageEvents, stopPageEvents } from '../web/pageEvents';
import { activeTabOf, currentEntry } from './panelHistory';
import { panelStore } from './panelStore';
import { installPanelDesktop, pageState, TEST_PANEL } from './panelTestKit';
import type { PanelPlace } from './panelTypes';

/**
 * The one field that says where a tab is and takes a new place: a path, an address or words to
 * search for (panel.md 9). Typing is the person's own, so a website opens as theirs.
 */

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ getProviders: async () => [] }),
}));
const external = vi.hoisted(() => ({ open: vi.fn(async () => true) }));
vi.mock('../../../utils/openInBrowser', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../utils/openInBrowser')>()),
  openInBrowser: external.open,
}));

const WORK = '/work/study';
const FILES = { [WORK]: ['report.md', 'genes.csv'] };
const install = (options: { desktop?: boolean } = {}) =>
  installPanelDesktop({ files: FILES, ...options });

const front = () => currentEntry(activeTabOf(panelStore.get(TEST_PANEL)))!;
const field = () => screen.getByTestId('panel-location-input') as HTMLInputElement;

async function show(place: PanelPlace, title = 'A tab', surface: 'chat' | 'replay' = 'chat') {
  panelStore.openPlace(TEST_PANEL, place, title, { newTab: true });
  const panelKey = TEST_PANEL;
  await act(async () => {
    render(
      <ThemeProvider>
        <PanelViewer panelKey={panelKey} surface={surface} workingDir={WORK} onClose={vi.fn()} />
      </ThemeProvider>
    );
  });
}

const SITE: PanelPlace = { kind: 'web', url: 'https://example.com/long/path', origin: 'person' };
const FILE: PanelPlace = { kind: 'file', path: `${WORK}/report.md` };

async function edit() {
  await userEvent.click(screen.getByTestId('panel-location'));
  return field();
}

async function type(text: string) {
  const input = screen.queryByTestId('panel-location-input') ?? (await edit());
  await userEvent.clear(input);
  await userEvent.type(input, text);
}

beforeEach(() => vi.clearAllMocks());
afterEach(() => {
  stopPageEvents();
  Reflect.deleteProperty(window, 'electron');
});

describe('the location at rest', () => {
  it('reads as a name, and one click makes it a field with all of it selected', async () => {
    install();
    await show(SITE);
    const rest = screen.getByTestId('panel-location');
    expect(rest).toHaveTextContent('example.com/long/path');
    expect(rest).toHaveAccessibleName(PREVIEW_COPY.editLocation('https://example.com/long/path'));
    const input = await edit();
    expect(input).toHaveFocus();
    expect(input.value).toBe('https://example.com/long/path');
    expect([input.selectionStart, input.selectionEnd]).toEqual([0, input.value.length]);
  });

  it('gives the field the room of the buttons after it, and Escape brings them back', async () => {
    install();
    await show(FILE, 'report.md');
    expect(await screen.findByTestId('artifact-more-actions')).toBeInTheDocument();
    await edit();
    expect(field().value).toBe(`${WORK}/report.md`);
    expect(screen.queryByTestId('artifact-more-actions')).toBeNull();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByTestId('panel-location-input')).toBeNull();
    expect(screen.getByTestId('artifact-more-actions')).toBeInTheDocument();
    expect(screen.getByTestId('panel-location')).toHaveFocus();
    expect(front().place).toEqual(FILE);
  });

  it.each([
    ['a figure', { kind: 'artifact', key: 'html:x' }, 'chat', ''],
    ['a file of a saved chat', FILE, 'replay', 'report.md'],
  ] as const)('is not a field for %s', async (_what, place, surface, words) => {
    install();
    await show(place, words || 'Genes by effect', surface);
    expect(screen.getByTestId('panel-location').tagName).toBe('SPAN');
    expect(screen.getByTestId('panel-location').textContent).toContain(words);
  });
});

describe('what was typed', () => {
  it('opens a typed host over https, searches for words, and knows a local server', async () => {
    const { browser } = install();
    await show(SITE);
    const viewId = browser.create.mock.calls[0][0];
    await type('en.wikipedia.org/wiki/Myelin{Enter}');
    await waitFor(() =>
      expect(browser.navigate).toHaveBeenLastCalledWith(
        viewId,
        'https://en.wikipedia.org/wiki/Myelin'
      )
    );
    await type('myelin repair{Enter}');
    await waitFor(() =>
      expect(browser.navigate).toHaveBeenLastCalledWith(
        viewId,
        'https://www.google.com/search?q=myelin%20repair'
      )
    );
    await type('localhost:8888{Enter}');
    await waitFor(() =>
      expect(browser.navigate).toHaveBeenLastCalledWith(viewId, 'http://localhost:8888/')
    );
    // A website going to a website stays in its own page, which keeps the history.
    expect(panelStore.get(TEST_PANEL).tabs).toHaveLength(1);
  });

  it('opens a file by its name in the folder of the tab, and keeps the tab’s history', async () => {
    install();
    await show(FILE, 'report.md');
    await type('genes.csv{Enter}');
    await waitFor(() => expect(front().place).toEqual({ kind: 'file', path: `${WORK}/genes.csv` }));
    expect(panelStore.get(TEST_PANEL).tabs).toHaveLength(1);
    await userEvent.click(screen.getByRole('button', { name: PREVIEW_COPY.back }));
    expect(front().place).toEqual(FILE);
  });

  it('opens it in a new tab with the modifier', async () => {
    install();
    await show(FILE, 'report.md');
    await type('genes.csv');
    await userEvent.keyboard('{Meta>}{Enter}{/Meta}');
    await waitFor(() => expect(panelStore.get(TEST_PANEL).tabs).toHaveLength(2));
    expect(front().place).toEqual({ kind: 'file', path: `${WORK}/genes.csv` });
  });

  it('refuses a script or a source view in one line, and typing again clears it (L2)', async () => {
    const { browser } = install();
    await show(SITE);
    for (const typed of ['javascript:alert(1)', 'view-source:https://a.test', 'data:text/html,x']) {
      await type(`${typed}{Enter}`);
      const line = await screen.findByTestId('panel-location-refused');
      expect(line).toHaveTextContent(`Biorouter does not open ${typed.split(':')[0]}: addresses.`);
      expect(field()).toHaveAccessibleDescription(line.textContent!);
    }
    expect(browser.navigate).not.toHaveBeenCalled();
    expect(front().place).toEqual(SITE);
    await type('example.org');
    expect(screen.queryByTestId('panel-location-refused')).toBeNull();
    await userEvent.keyboard('{Enter}');
    await waitFor(() =>
      expect(browser.navigate).toHaveBeenLastCalledWith(expect.anything(), 'https://example.org/')
    );
  });

  it('names the page the tab shows after the page refused to go there (L3)', async () => {
    const { browser, report } = install();
    await show(SITE);
    const viewId = browser.create.mock.calls[0][0];
    await type('127.0.0.1:9{Enter}');
    // Main stayed on the page the person was on and said why.
    await report(viewId, {
      ...pageState('https://example.com/long/path'),
      notice: { kind: 'local-reserved', text: 'Biorouter does not open that address.' },
    });
    expect(screen.getByTestId('panel-location')).toHaveTextContent('example.com/long/path');
    expect(screen.getByText('Biorouter does not open that address.')).toBeInTheDocument();
  });

  it('sends a web address to a browser tab where Biorouter has no pages (serve)', async () => {
    install({ desktop: false });
    await show(FILE, 'report.md');
    await type('https://example.com/{Enter}');
    await waitFor(() => expect(external.open).toHaveBeenCalledWith('https://example.com/'));
    expect(front().place).toEqual(FILE);
  });
});

describe('the keyboard', () => {
  it('takes the field from inside the page with the composer’s own key', async () => {
    const { browser, key } = install();
    startPageEvents();
    await show(SITE);
    await key(browser.create.mock.calls[0][0], 'focus-address');
    expect(field()).toHaveFocus();
  });

  it('leaves the edit when the focus goes elsewhere', async () => {
    install();
    await show(FILE, 'report.md');
    await edit();
    await userEvent.click(screen.getByRole('tab', { name: 'report.md' }));
    expect(screen.queryByTestId('panel-location-input')).toBeNull();
  });
});
