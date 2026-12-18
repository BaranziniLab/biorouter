import { act, createEvent, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import PanelViewer from '../ArtifactViewer';
import { PREVIEW_COPY } from '../copy';
import { currentEntry } from './panelHistory';
import { panelStore } from './panelStore';
import { installPanelDesktop, TEST_PANEL } from './panelTestKit';
import type { PanelPlace } from './panelTypes';
import { droppedAddress } from './usePanelDrop';

/** A file, a folder or a link dropped on the panel opens in it (panel.md 10). */

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ getProviders: async () => [] }),
}));
const toasts = vi.hoisted(() => ({ error: vi.fn() }));
vi.mock('../../../toasts', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../toasts')>()),
  toastError: toasts.error,
}));

async function show(place: PanelPlace, surface: 'chat' | 'replay' = 'chat') {
  panelStore.openPlace(TEST_PANEL, place, 'One', { newTab: true });
  const panelKey = TEST_PANEL;
  await act(async () => {
    render(
      <ThemeProvider>
        <PanelViewer panelKey={panelKey} surface={surface} onClose={vi.fn()} />
      </ThemeProvider>
    );
  });
  return screen.getByTestId('artifact-viewer');
}

const carrying = (files: string[], uri = '') => ({
  types: [...(files.length ? ['Files'] : []), ...(uri ? ['text/uri-list'] : [])],
  files: files.map((name) => new File(['x'], name)),
  getData: (type: string) => (type === 'text/uri-list' ? uri : ''),
  dropEffect: 'none',
});

async function drop(panel: HTMLElement, data: ReturnType<typeof carrying>) {
  fireEvent.dragEnter(panel, { dataTransfer: data });
  const over = createEvent.dragOver(panel, { dataTransfer: data });
  fireEvent(panel, over);
  await act(async () => void fireEvent.drop(panel, { dataTransfer: data }));
  return over.defaultPrevented;
}

const places = () => panelStore.get(TEST_PANEL).tabs.map((tab) => currentEntry(tab)!.place);
const FILE: PanelPlace = { kind: 'file', path: '/work/a.R' };

afterEach(() => {
  vi.clearAllMocks();
  Reflect.deleteProperty(window, 'electron');
});

describe('dropped on the side panel', () => {
  it('opens the files in tabs of their own, as main names them', async () => {
    const { panelFiles } = installPanelDesktop();
    const panel = await show(FILE);
    expect(await drop(panel, carrying(['genes.csv', 'plates']))).toBe(true);
    await waitFor(() => expect(places()).toHaveLength(3));
    expect(panelFiles.grantDropped).toHaveBeenCalledTimes(2);
    expect(places().slice(1)).toEqual([
      { kind: 'file', path: '/dropped/genes.csv' },
      { kind: 'file', path: '/dropped/plates' },
    ]);
  });

  it('fills an empty tab first', async () => {
    installPanelDesktop();
    const panel = await show({ kind: 'start' });
    await drop(panel, carrying(['genes.csv']));
    await waitFor(() => expect(places()).toEqual([{ kind: 'file', path: '/dropped/genes.csv' }]));
  });

  it('opens a link as the person’s own, and no other kind of address', async () => {
    installPanelDesktop();
    const panel = await show(FILE);
    await drop(panel, carrying([], 'https://example.org/a'));
    expect(places()[1]).toMatchObject({ url: 'https://example.org/a', origin: 'person' });
    await drop(panel, carrying([], 'file:///etc/hosts'));
    expect(places()).toHaveLength(2);
  });

  it('says which file could not be opened', async () => {
    const { panelFiles } = installPanelDesktop();
    panelFiles.grantDropped.mockResolvedValueOnce(null);
    const panel = await show(FILE);
    await drop(panel, carrying(['gone.txt']));
    expect(toasts.error).toHaveBeenCalledWith(
      expect.objectContaining({ title: PREVIEW_COPY.couldNotOpenDropped('gone.txt') })
    );
    expect(places()).toEqual([FILE]);
  });

  it('lays its edge over the content while a file is over the window, and takes it away', async () => {
    installPanelDesktop();
    const panel = await show(FILE);
    const data = carrying(['genes.csv']);
    expect(screen.queryByTestId('panel-drop')).toBeNull();
    fireEvent.dragEnter(document.body, { dataTransfer: data });
    expect(screen.getByTestId('panel-drop')).toBeInTheDocument();
    expect(screen.queryByText(PREVIEW_COPY.dropToOpen)).toBeNull();
    fireEvent.dragEnter(panel, { dataTransfer: data });
    expect(screen.getByText(PREVIEW_COPY.dropToOpen)).toBeInTheDocument();
    // Out of the window.
    const leave = Object.assign(new Event('dragleave'), { relatedTarget: null });
    act(() => void window.dispatchEvent(leave));
    expect(screen.queryByTestId('panel-drop')).toBeNull();
  });

  it('leaves dragged words alone', async () => {
    installPanelDesktop();
    const panel = await show(FILE);
    const words = { ...carrying([]), types: ['text/plain'] };
    expect(await drop(panel, words)).toBe(false);
    expect(screen.queryByTestId('panel-drop')).toBeNull();
  });

  it('takes nothing in a saved chat', async () => {
    installPanelDesktop();
    const panel = await show(FILE, 'replay');
    expect(await drop(panel, carrying(['genes.csv']))).toBe(false);
    expect(places()).toEqual([FILE]);
  });
});

it('reads the first web address of a dropped link', () => {
  expect(droppedAddress('# a comment\r\nhttps://a.test/x\r\nhttps://b.test/')).toBe(
    'https://a.test/x'
  );
  expect(droppedAddress('javascript:alert(1)\nfile:///etc/hosts')).toBeNull();
});
