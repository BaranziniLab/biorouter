import { act, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ArtifactChatProvider, createArtifactIndexStore } from '../ArtifactChatContext';
import { EMPTY_ARTIFACT_INDEX, type ArtifactEntry, type ArtifactIndex } from '../artifactIndex';
import type { ArtifactFilePreview } from '../artifactTypes';
import { rememberArtifact, resetRememberedArtifacts } from './artifactBodies';
import { cachedContent, resetContentCacheForTests } from './contentCache';
import { FIGURE_GONE } from './loadContent';
import { activeTabOf, currentEntry } from './panelHistory';
import { panelStore, resetPanelStoreForTests } from './panelStore';
import type { PanelKey, PanelPlace } from './panelTypes';
import type { PreviewState } from './previewState';
import { usePanel } from './usePanel';
import { resetPanelWatchForTests, usePanelContent, watchPanelPaths } from './usePanelContent';

const KEY: PanelKey = 'chat:files-test';

const readArtifactFile = vi.fn();
const prepareArtifactHtml = vi.fn();
const watch = vi.fn();
const list = vi.fn();
const stopHearing = vi.fn();
let hear: ((paths: string[]) => void) | null = null;
const original = window.electron;

const file = (path: string, text: string, more: Partial<ArtifactFilePreview> = {}) =>
  ({
    kind: 'text',
    title: path,
    path,
    mimeType: 'text/plain',
    text,
    size: text.length,
    revision: text,
    found: true,
    ...more,
  }) as ArtifactFilePreview;
const page = (text: string) => file('/w/form.html', text, { kind: 'html' } as never);
const missing = (path: string) =>
  ({
    kind: 'error',
    title: path,
    path,
    error: 'It is gone.',
    code: 'ENOENT',
    found: false,
  }) as ArtifactFilePreview;

const textOf = (state: PreviewState) =>
  state.kind === 'file' && 'text' in state.preview ? state.preview.text : state.kind;

interface Options {
  visible?: boolean;
  held?: boolean;
  resizing?: boolean;
  refreshRevision?: number;
}

function show(options: Options = {}, wrapper?: (props: { children: ReactNode }) => ReactNode) {
  return renderHook(
    ({ visible = true, held = false, resizing, refreshRevision }: Options) =>
      usePanelContent({
        panelKey: KEY,
        tab: activeTabOf(usePanel(KEY)),
        visible,
        held,
        workingDir: '/w',
        resizing,
        refreshRevision,
      }),
    { initialProps: options, wrapper }
  );
}

const open = (place: PanelPlace, how = {}) =>
  act(() => void panelStore.openPlace(KEY, place, 'x', how));
const openFile = (path: string, how = {}) => open({ kind: 'file', path }, how);
const changed = (...paths: string[]) => act(async () => hear?.(paths));
const settle = () => act(async () => {});
const watched = () => watch.mock.lastCall?.[0] as { path: string; kind: string }[] | undefined;

/** Two reads that answer when told to. */
function heldReads() {
  const answers: ((value: ArtifactFilePreview) => void)[] = [];
  readArtifactFile.mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
  return (index: number, value: ArtifactFilePreview) =>
    act(async () => {
      answers[index](value);
    });
}

beforeEach(() => {
  resetPanelStoreForTests();
  resetContentCacheForTests();
  resetPanelWatchForTests();
  resetRememberedArtifacts();
  for (const each of [readArtifactFile, prepareArtifactHtml, watch, list, stopHearing]) {
    each.mockReset();
  }
  prepareArtifactHtml.mockImplementation(async ({ html }) => ({ html }));
  watch.mockResolvedValue(undefined);
  list.mockResolvedValue({ found: false });
  hear = null;
  window.electron = {
    readArtifactFile,
    prepareArtifactHtml,
    panelFiles: {
      list,
      watch,
      onChanged: (listener: (paths: string[]) => void) => {
        hear = listener;
        return stopHearing;
      },
    },
  } as unknown as typeof window.electron;
});
afterEach(() => {
  window.electron = original;
  document.body.className = '';
});

describe('what is watched', () => {
  it('is the front tab’s file, and nothing when the panel leaves the screen', async () => {
    readArtifactFile.mockImplementation(async (path) => file(path, 'one'));
    openFile('/w/a.txt');
    const { rerender } = show();
    await waitFor(() => expect(watched()).toEqual([{ path: '/w/a.txt', kind: 'file' }]));
    openFile('/w/b.txt');
    await waitFor(() => expect(watched()).toEqual([{ path: '/w/b.txt', kind: 'file' }]));
    rerender({ visible: false });
    await waitFor(() => expect(watched()).toEqual([]));
  });

  it('hears main only while something is watched', async () => {
    readArtifactFile.mockImplementation(async (path) => file(path, 'one'));
    openFile('/w/a.txt');
    const { rerender } = show();
    await waitFor(() => expect(watched()).toEqual([{ path: '/w/a.txt', kind: 'file' }]));
    expect(stopHearing).not.toHaveBeenCalled();
    rerender({ visible: false });
    expect(stopHearing).toHaveBeenCalledOnce();

    // Back on screen: it hears again, and a change is read.
    hear = null;
    rerender({ visible: true });
    await waitFor(() => expect(hear).not.toBeNull());
    const reads = readArtifactFile.mock.calls.length;
    await changed('/w/a.txt');
    expect(readArtifactFile.mock.calls.length).toBeGreaterThan(reads);
  });

  it('leaves a folder to its listing and its tree', async () => {
    list.mockResolvedValue({ found: true, path: '/w/data', entries: [], truncated: false });
    openFile('/w/data');
    const { result } = show();
    await waitFor(() => expect(result.current.state.kind).toBe('file'));
    // Past the next send. A listing that is back before the first one leaves nothing to send at all.
    await act(() => new Promise((done) => setTimeout(done, 150)));
    expect(watched() ?? []).toEqual([]);
  });

  it('resolves a relative path against the chat’s folder', async () => {
    readArtifactFile.mockImplementation(async (path) => file(path, 'one'));
    openFile('notes/a.txt');
    show();
    await waitFor(() => expect(readArtifactFile).toHaveBeenCalledWith('/w/notes/a.txt'));
  });
});

describe('a file that changes on disk', () => {
  it('is read again and drawn in place, and the same content draws nothing', async () => {
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    const first = result.current.state;

    await changed('/w/a.txt');
    expect(readArtifactFile).toHaveBeenCalledTimes(2);
    expect(result.current.state).toBe(first);

    // The same size, another content.
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    await changed('/w/other.txt');
    expect(readArtifactFile).toHaveBeenCalledTimes(2);
    await changed('/w/a.txt');
    expect(textOf(result.current.state)).toBe('two');
    expect(result.current.updateReady).toBe(false);
  });

  it('draws the newest read, whichever answers last', async () => {
    const answer = heldReads();
    openFile('/w/a.txt');
    const { result } = show();
    await answer(0, file('/w/a.txt', 'one'));
    await changed('/w/a.txt');
    await changed('/w/a.txt');
    await answer(2, file('/w/a.txt', 'three'));
    expect(textOf(result.current.state)).toBe('three');
    await answer(1, file('/w/a.txt', 'two'));
    expect(textOf(result.current.state)).toBe('three');
  });

  it('drops a read that answers after the tab went elsewhere', async () => {
    const answer = heldReads();
    openFile('/w/a.txt');
    const { result } = show();
    openFile('/w/b.txt');
    await answer(1, file('/w/b.txt', 'b'));
    await answer(0, file('/w/a.txt', 'a'));
    expect(textOf(result.current.state)).toBe('b');
  });

  it('keeps what was read when a read fails, and Retry reads it again', async () => {
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    const id = currentEntry(activeTabOf(panelStore.get(KEY)))!.id;

    readArtifactFile.mockResolvedValue(missing('/w/a.txt'));
    await changed('/w/a.txt');
    expect(textOf(result.current.state)).toBe('one');
    expect(result.current.refreshFailed).toBe(true);
    expect(panelStore.snapshot(KEY).tabs[0].missing).toBe(true);

    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    await act(async () => result.current.reload());
    expect(textOf(result.current.state)).toBe('two');
    expect(result.current.refreshFailed).toBe(false);
    expect(panelStore.snapshot(KEY).tabs[0].missing).toBeUndefined();
    expect(cachedContent(id)).toBe(result.current.state);
  });

  it('says so when a file could never be read, and draws it when it appears', async () => {
    readArtifactFile.mockResolvedValue(missing('/w/a.txt'));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(result.current.state.kind).toBe('file'));
    expect(result.current.refreshFailed).toBe(false);
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    await changed('/w/a.txt');
    expect(textOf(result.current.state)).toBe('one');
  });
});

describe('what holds a new version', () => {
  it('is not the focus: a frame or a field that has it changes nothing', async () => {
    const frame = document.createElement('iframe');
    frame.tabIndex = 0;
    document.body.append(frame);
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    frame.focus();
    expect(document.activeElement).toBe(frame);
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    await changed('/w/a.txt');
    expect(textOf(result.current.state)).toBe('two');
    frame.remove();
  });

  it('is a form that was typed in, until Update', async () => {
    readArtifactFile.mockResolvedValue(page('one'));
    openFile('/w/form.html');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    act(() => result.current.onDirty());
    expect(panelStore.snapshot(KEY).tabs[0].unsaved).toBe(true);

    // The same content does not ask for anything.
    await changed('/w/form.html');
    expect(result.current.updateReady).toBe(false);

    readArtifactFile.mockResolvedValue(page('two'));
    await changed('/w/form.html');
    expect(result.current.updateReady).toBe(true);
    expect(textOf(result.current.state)).toBe('one');

    readArtifactFile.mockResolvedValue(page('three'));
    await act(async () => result.current.applyUpdate());
    expect(textOf(result.current.state)).toBe('three');
    expect(result.current.updateReady).toBe(false);
    expect(panelStore.snapshot(KEY).tabs[0].unsaved).toBeUndefined();

    // The new page has no typing in it, so the next change is drawn.
    readArtifactFile.mockResolvedValue(page('four'));
    await changed('/w/form.html');
    expect(textOf(result.current.state)).toBe('four');
  });

  it('forgets the typing with the page that held it', async () => {
    readArtifactFile.mockImplementation(async (path) =>
      path.endsWith('html') ? page('one') : file(path, 'b')
    );
    openFile('/w/form.html');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    act(() => result.current.onDirty());
    openFile('/w/b.txt');
    await waitFor(() => expect(textOf(result.current.state)).toBe('b'));
    expect(panelStore.snapshot(KEY).tabs.every((tab) => !tab.unsaved)).toBe(true);
  });

  it('is an area being selected, and the new version is drawn when that ends', async () => {
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result, rerender } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    rerender({ held: true });
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    await changed('/w/a.txt');
    expect(result.current.updateReady).toBe(true);
    expect(textOf(result.current.state)).toBe('one');
    rerender({ held: false });
    await waitFor(() => expect(textOf(result.current.state)).toBe('two'));
    expect(result.current.updateReady).toBe(false);
  });

  it('waits out a drag of an edge, with no button', async () => {
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result, rerender } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    rerender({ resizing: true });
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    await changed('/w/a.txt');
    expect(textOf(result.current.state)).toBe('one');
    expect(result.current.updateReady).toBe(false);
    rerender({ resizing: false });
    await waitFor(() => expect(textOf(result.current.state)).toBe('two'));
  });

  it('keeps the page on screen when the new one could not be prepared', async () => {
    readArtifactFile.mockResolvedValue(page('one'));
    openFile('/w/form.html');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    readArtifactFile.mockResolvedValue(page('two'));
    prepareArtifactHtml.mockRejectedValue(new Error('no'));
    await changed('/w/form.html');
    expect(textOf(result.current.state)).toBe('one');
    expect(result.current.refreshFailed).toBe(true);
  });
});

describe('what was read before', () => {
  it('is drawn at once on the way back, and read again behind that', async () => {
    const contents: Record<string, string> = { '/w/a.txt': 'a', '/w/b.txt': 'b' };
    readArtifactFile.mockImplementation(async (path) => file(path, contents[path]));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('a'));
    const tabId = panelStore.get(KEY).activeTabId!;
    openFile('/w/b.txt', { newTab: true });
    expect(result.current.state.kind).toBe('loading');
    await waitFor(() => expect(textOf(result.current.state)).toBe('b'));

    contents['/w/a.txt'] = 'a2';
    act(() => panelStore.activate(KEY, tabId));
    expect(textOf(result.current.state)).toBe('a');
    await waitFor(() => expect(textOf(result.current.state)).toBe('a2'));
  });

  it('is drawn when the chat comes back', async () => {
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'a'));
    openFile('/w/a.txt');
    const first = show();
    await waitFor(() => expect(textOf(first.result.current.state)).toBe('a'));
    first.unmount();
    const second = show();
    expect(textOf(second.result.current.state)).toBe('a');
    await settle();
  });

  it('is forgotten with the tab', async () => {
    readArtifactFile.mockImplementation(async (path) => file(path, path));
    openFile('/w/a.txt');
    const { result } = show();
    await waitFor(() => expect(textOf(result.current.state)).toBe('/w/a.txt'));
    const tab = activeTabOf(panelStore.get(KEY))!;
    openFile('/w/b.txt', { newTab: true });
    await waitFor(() => expect(textOf(result.current.state)).toBe('/w/b.txt'));
    expect(cachedContent(currentEntry(tab)!.id)).toBeDefined();
    act(() => panelStore.closeTab(KEY, tab.id));
    expect(cachedContent(currentEntry(tab)!.id)).toBeUndefined();
  });
});

describe('where nothing can be watched', () => {
  it('reads again when the transcript says that the file was written', async () => {
    delete (window.electron as { panelFiles?: unknown }).panelFiles;
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'one'));
    openFile('/w/a.txt');
    const { result, rerender } = show({ refreshRevision: 0 });
    await waitFor(() => expect(textOf(result.current.state)).toBe('one'));
    readArtifactFile.mockResolvedValue(file('/w/a.txt', 'two'));
    rerender({ refreshRevision: 1 });
    await waitFor(() => expect(textOf(result.current.state)).toBe('two'));
    expect(watch).not.toHaveBeenCalled();
  });
});

describe('a send that comes due after the window is gone', () => {
  // The set is sent on a timer. When the window goes before the timer fires (a test file's
  // environment torn down under a panel it just closed), the send must do nothing rather than
  // throw from a timer nobody can catch.
  it('does nothing and throws nothing', () => {
    vi.useFakeTimers();
    try {
      const stop = watchPanelPaths([{ path: '/w/a.txt', kind: 'file' }], () => {});
      stop();
      vi.stubGlobal('window', undefined);
      expect(() => vi.runOnlyPendingTimers()).not.toThrow();
    } finally {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
    expect(watch).not.toHaveBeenCalled();
  });
});

describe('a figure', () => {
  const figure = (html: string) =>
    ({ kind: 'html', key: 'fig:umap', title: 'UMAP', html }) as const;
  const indexWith = (html: string): ArtifactIndex => {
    const source = figure(html);
    const entry = { key: 'fig:umap', source: () => source } as unknown as ArtifactEntry;
    return {
      ...EMPTY_ARTIFACT_INDEX,
      entries: [entry],
      current: (key) => (key === 'fig:umap' ? entry : undefined),
      lastTurn: 1,
    };
  };
  const htmlOf = (state: PreviewState) => (state.kind === 'html' ? state.html : state.kind);

  it('is drawn again when the chat makes a new version, and not for another message', async () => {
    const index = createArtifactIndexStore(indexWith('one'));
    open({ kind: 'artifact', key: 'fig:umap' });
    const { result } = show({}, ({ children }) => (
      <ArtifactChatProvider value={{ index }}>{children}</ArtifactChatProvider>
    ));
    await waitFor(() => expect(htmlOf(result.current.state)).toBe('one'));
    expect(prepareArtifactHtml).toHaveBeenCalledTimes(1);
    act(() => index.set(indexWith('one')));
    await settle();
    expect(prepareArtifactHtml).toHaveBeenCalledTimes(1);
    act(() => index.set(indexWith('two')));
    await waitFor(() => expect(htmlOf(result.current.state)).toBe('two'));
  });

  it('waits for the chat to load before it says that the chat does not have it', async () => {
    const index = createArtifactIndexStore();
    open({ kind: 'artifact', key: 'fig:umap' });
    const { result } = show({}, ({ children }) => (
      <ArtifactChatProvider value={{ index }}>{children}</ArtifactChatProvider>
    ));
    await settle();
    expect(result.current.state.kind).toBe('loading');
    act(() => index.set({ ...EMPTY_ARTIFACT_INDEX, lastTurn: 2 }));
    // Another message arrives: the same answer, said once.
    await act(async () => result.current.reload());
    expect(result.current.state).toEqual({ kind: 'error', message: FIGURE_GONE });
  });

  it('is drawn again by Reload, though it is the same', async () => {
    rememberArtifact(figure('one'));
    open({ kind: 'artifact', key: 'fig:umap' });
    const { result } = show();
    await waitFor(() => expect(htmlOf(result.current.state)).toBe('one'));
    expect(result.current.draw).toBe(0);
    await act(async () => result.current.reload());
    expect(htmlOf(result.current.state)).toBe('one');
    expect(result.current.draw).toBe(1);
  });
});
