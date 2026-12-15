import { readFileSync } from 'node:fs';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { foldMessages } from '../../../a2ui/engine';
import { compileExpress } from '../../../a2ui/express';
import type { Surface } from '../../../a2ui/protocol';
import { getSession } from '../../../api';
import { currentFontSize, FONT_SIZE_SCALE } from '../../../hooks/useFontSize';
import { describeUnsupportedFormat } from '../../../utils/formatSupport';
import { ArtifactChatProvider, createArtifactIndexStore } from '../ArtifactChatContext';
import { EMPTY_ARTIFACT_INDEX } from '../artifactIndex';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';
import { withFrameHost } from '../frameDocument';
import { resetFrameMessagesForTests } from '../frameMessages';
import { rememberArtifact, resetRememberedArtifacts } from '../panel/artifactBodies';
import { FIGURE_GONE } from '../panel/loadContent';
import { panelStore } from '../panel/panelStore';
import type { PanelPlace } from '../panel/panelTypes';
import { ERROR_DETAILS_LABEL } from './StateMessage';
import { VIEWER_COPY } from './viewerCopy';
import {
  installViewerElectron,
  resetViewersForTests,
  showFile,
  showPlace,
  TEST_PANEL,
  textFile,
} from './viewerTestKit';

vi.mock('../../../api', async (original) => ({
  ...(await original<typeof import('../../../api')>()),
  getSession: vi.fn(async () => ({ data: { extension_data: {} } })),
}));
const { copyArtifact } = vi.hoisted(() => ({ copyArtifact: vi.fn() }));
vi.mock('../copyArtifact', async (original) => {
  const module = await original<typeof import('../copyArtifact')>();
  copyArtifact.mockImplementation(module.copyArtifact);
  return { ...module, copyArtifact };
});
vi.mock('../../decisions/DecisionHistory', () => ({
  default: ({ sessionId, filterKey }: { sessionId: string; filterKey: number }) => (
    <div data-testid="decisions" data-opening={filterKey}>
      {sessionId}
    </div>
  ),
}));
vi.mock('../files/FolderListing', () => ({
  FolderListing: ({
    path,
    onOpenPlace,
  }: {
    path: string;
    onOpenPlace: (place: PanelPlace, how: { newTab: boolean }) => void;
  }) => (
    <button
      type="button"
      onClick={() => onOpenPlace({ kind: 'file', path: `${path}/a.csv` }, { newTab: true })}
    >
      {path}
    </button>
  ),
}));

const failed = (extra: Partial<Extract<ArtifactFilePreview, { kind: 'error' }>> = {}) =>
  ({
    kind: 'error',
    title: 'gone.md',
    path: '/w/gone.md',
    error: "This file was moved, renamed, or deleted, so it can't be previewed anymore.",
    code: 'ENOENT',
    found: false,
    ...extra,
  }) as ArtifactFilePreview;

let electron: ReturnType<typeof installViewerElectron>;
beforeEach(() => {
  resetViewersForTests();
  resetRememberedArtifacts();
  electron = installViewerElectron();
});
afterEach(() => resetFrameMessagesForTests());

describe('what a tab shows', () => {
  it('draws nothing for the start page and a website: they have their own views', () => {
    const start = showPlace(
      { kind: 'web', url: 'https://example.test/', origin: 'person' },
      { state: { kind: 'externalUrl', url: 'https://example.test/', managedApp: false } }
    );
    expect(start.container).toBeEmptyDOMElement();
  });

  it('shows three lines while a first read runs, with nothing in the bar’s menu', () => {
    const shown = showPlace({ kind: 'file', path: '/w/a.md' }, { state: { kind: 'loading' } });
    expect(shown.container.querySelector('[data-preview-loading]')).not.toBeNull();
    expect(shown.more()).toEqual([]);
  });

  it('opens a folder as a list, and what is pressed there where it says', async () => {
    const onOpenPlace = vi.fn();
    const shown = showFile(
      {
        kind: 'directory',
        title: 'run',
        path: '/w/run',
        found: true,
        entries: [],
      } as unknown as ArtifactFilePreview,
      { onOpenPlace }
    );
    await userEvent.click(screen.getByRole('button', { name: '/w/run' }));
    expect(onOpenPlace).toHaveBeenCalledWith(
      { kind: 'file', path: '/w/run/a.csv' },
      { newTab: true }
    );
    // A folder opens in no app: it is shown in Finder, and its path can be copied.
    expect(shown.more()).toEqual([PREVIEW_COPY.revealInFinder, VIEWER_COPY.copyPath]);
    shown.item(PREVIEW_COPY.revealInFinder).run();
    expect(electron.openDirectoryInExplorer).toHaveBeenCalledWith('/w/run');
  });

  it('shows a chat’s decisions, filtered again by each opening', () => {
    const place: PanelPlace = { kind: 'decisions', sessionId: 's-9', filter: {} };
    showPlace(place, { state: { kind: 'decisions' } });
    const list = screen.getByTestId('decisions');
    expect(list).toHaveTextContent('s-9');
    const opening = Number(list.dataset.opening);
    act(() => void panelStore.openPlace(TEST_PANEL, place, 'Decisions'));
    // The same list, so what was open in it stays open.
    expect(screen.getByTestId('decisions')).toBe(list);
    expect(Number(list.dataset.opening)).toBeGreaterThan(opening);
  });

  it('opens a link in a document in this tab, or a new one with the platform’s key', async () => {
    const onOpenPlace = vi.fn();
    showFile(textFile('/w/report.md', '[Counts](/w/counts.csv)'), { onOpenPlace });
    const link = await screen.findByText('Counts');
    fireEvent.click(link);
    await waitFor(() => expect(onOpenPlace).toHaveBeenCalledTimes(1));
    expect(onOpenPlace.mock.calls[0]).toEqual([
      expect.objectContaining({ kind: 'file', path: '/w/counts.csv' }),
      { newTab: false },
    ]);
  });

  it('has only the path to give in `biorouter serve`, which opens no app and no Finder', () => {
    document.documentElement.dataset.biorouterSurface = 'headless';
    try {
      expect(showFile(textFile('/w/a.md', 'a')).more()).toEqual([VIEWER_COPY.copyPath]);
    } finally {
      delete document.documentElement.dataset.biorouterSurface;
    }
  });
});

describe('a file that cannot be shown', () => {
  it('says that a path did not open in one sentence, and offers to choose it instead', async () => {
    const choose = vi.fn(async () => '/elsewhere/gone.md');
    installViewerElectron({ panelFiles: { choose } });
    const onOpenPlace = vi.fn();
    const shown = showFile(failed(), { onOpenPlace });
    const state = screen.getByTestId('artifact-error-state');
    expect(state).toHaveTextContent('File not available');
    // A path that is missing and one outside the folders this chat can read read the same.
    expect(state).toHaveTextContent(PREVIEW_COPY.couldNotOpenPath);
    expect(state).not.toHaveTextContent('ENOENT');
    // The path is a machine string: the title's tooltip.
    expect(screen.getByText('File not available')).toHaveAttribute('title', '/w/gone.md');
    // There is no file to open or reveal.
    expect(shown.more()).toEqual([VIEWER_COPY.copyPath]);

    // Choosing it in the system's own window is what lets this chat read it.
    await userEvent.click(within(state).getByRole('button', { name: PREVIEW_COPY.chooseIt }));
    expect(choose).toHaveBeenCalledWith('file', '/w');
    await waitFor(() =>
      expect(onOpenPlace).toHaveBeenCalledWith(
        { kind: 'file', path: '/elsewhere/gone.md' },
        { newTab: false }
      )
    );
  });

  // A message Biorouter did not write can run to several sentences of internals.
  it('keeps the first sentence of a long error in view and folds the whole message', async () => {
    const long =
      'The file could not be read. EMFILE: too many open files, open ' +
      "'/Users/person/Desktop/run/figure.png' while the reader held 4096 descriptors.";
    showFile(failed({ error: long, code: 'EMFILE' }));
    const state = screen.getByTestId('artifact-error-state');
    expect(within(state).getByText('The file could not be read.')).toBeInTheDocument();
    expect(state).not.toHaveTextContent('4096 descriptors');
    await userEvent.click(within(state).getByRole('button', { name: ERROR_DETAILS_LABEL }));
    expect(within(state).getByTestId('artifact-error-details')).toHaveTextContent(long);
  });

  // A path the assistant only NAMED never existed, so "moved or deleted" would send the reader to
  // look for it in the Trash.
  it('says a mentioned-only path was never created, rather than deleted', () => {
    showPlace(
      { kind: 'file', path: '/w/gone.md', mentionedOnly: true },
      { state: { kind: 'file', preview: failed() } }
    );
    const state = screen.getByTestId('artifact-error-state');
    expect(state).toHaveTextContent(/mentioned this path but never created it/);
    expect(state).not.toHaveTextContent(/moved, renamed, or deleted/);
  });

  // Provenance only ever overrides ENOENT: a denial is true of the path whoever named it.
  it('keeps the permission message for a mentioned-only path it may not read', () => {
    const error = "Biorouter doesn't have permission to read this file.";
    showPlace(
      { kind: 'file', path: '/w/gone.md', mentionedOnly: true },
      { state: { kind: 'file', preview: failed({ error, code: 'EACCES' }) } }
    );
    expect(screen.getByTestId('artifact-error-state')).toHaveTextContent(error);
  });

  it('shows a read that failed as the same state', () => {
    showPlace(
      { kind: 'file', path: '/w/a.sql' },
      { state: { kind: 'error', message: 'Could not open artifact.' } }
    );
    const state = screen.getByTestId('artifact-error-state');
    expect(state).toHaveTextContent('File not available');
    expect(state).toHaveTextContent('Could not open artifact.');
  });

  it('says in one line that a figure is gone, and does not call it a file', () => {
    showPlace(
      { kind: 'artifact', key: 'html:none' },
      { state: { kind: 'error', message: FIGURE_GONE } }
    );
    expect(screen.getByTestId('artifact-error-state')).toHaveTextContent(
      new RegExp(`^${FIGURE_GONE}$`)
    );
  });

  it('names a format it does not draw, and opens the file in its own app', async () => {
    const format = describeUnsupportedFormat('doc')!;
    const shown = showFile({
      kind: 'binary',
      title: 'old.doc',
      path: '/w/old.doc',
      mimeType: 'application/octet-stream',
      size: 24 * 1024,
      found: true,
    } as ArtifactFilePreview);
    const state = screen.getByTestId('artifact-binary-file');
    expect(state).toHaveTextContent(format.label);
    expect(within(state).getByRole('button', { name: 'About old.doc' })).toBeVisible();
    shown.item(VIEWER_COPY.openInDefaultApp).run();
    expect(electron.panelFiles.openInDefaultApp).toHaveBeenCalledWith('/w/old.doc');
  });

  it('says only the size of a file whose format has no name here', () => {
    showFile({
      kind: 'binary',
      title: 'reads.bam',
      path: '/w/reads.bam',
      mimeType: 'application/octet-stream',
      size: 24 * 1024,
      found: true,
    } as ArtifactFilePreview);
    const state = screen.getByTestId('artifact-binary-file');
    expect(state).toHaveTextContent('24.0 KB');
    expect(state).not.toHaveTextContent('octet-stream');
  });
});

const figure: Extract<ArtifactSource, { kind: 'html' }> = {
  kind: 'html',
  title: 'Volcano plot',
  html: '<!doctype html><html><body><h1>Plot</h1></body></html>',
  id: 'fig-1',
  callId: 'call-7',
} as Extract<ArtifactSource, { kind: 'html' }>;

/** A chat whose index answers with `source` for every key. */
function inChat(source: ArtifactSource | null) {
  const store = createArtifactIndexStore({
    ...EMPTY_ARTIFACT_INDEX,
    current: () => ({ source: () => source }) as never,
  });
  return {
    store,
    around: (body: ReactNode) => (
      <ArtifactChatProvider value={{ index: store }}>{body}</ArtifactChatProvider>
    ),
  };
}

describe('a figure', () => {
  const place: PanelPlace = { kind: 'artifact', key: 'html:fig-1' };
  const state = { kind: 'html' as const, html: figure.html };

  it('is drawn in the one frame, with Copy picture and Open in browser', async () => {
    const shown = showPlace(place, { state }, inChat(figure).around);
    const frame = shown.container.querySelector('iframe')!;
    expect(frame).toHaveAttribute('sandbox', 'allow-scripts allow-downloads');
    expect(frame).toHaveAttribute('data-place', 'panel');
    expect(shown.bar()?.view).toBeUndefined();
    expect(shown.bar()?.copy?.label).toBe(VIEWER_COPY.copyPicture);
    expect(shown.more()).toEqual([
      VIEWER_COPY.openInBrowser,
      PREVIEW_COPY.zoomOut,
      VIEWER_COPY.actualSize(100),
      PREVIEW_COPY.zoomIn,
    ]);
    shown.item(VIEWER_COPY.openInBrowser).run();
    const look = {
      mode: 'light',
      family: 'parchment',
      scale: FONT_SIZE_SCALE[currentFontSize()],
    } as const;
    expect(electron.openArtifactInBrowser).toHaveBeenCalledWith({
      html: withFrameHost(figure.html, { ...look, place: 'page' }),
      title: 'Untitled',
      theme: 'light',
    });
  });

  it('is drawn with the looks the chat keeps for it', async () => {
    vi.mocked(getSession).mockResolvedValueOnce({
      data: { extension_data: { 'figure_looks.v1': { 'fig-1': ['larger'] } } },
    } as never);
    const shown = showPlace(place, { state }, inChat(figure).around);
    const picked = 'window.__BR_VIZ_HOST_LOOK__=["larger"];';
    await waitFor(() =>
      expect(shown.container.querySelector('iframe')!.getAttribute('srcdoc')).toContain(picked)
    );
    // The browser gets the figure that is on screen.
    shown.item(VIEWER_COPY.openInBrowser).run();
    expect(electron.openArtifactInBrowser).toHaveBeenLastCalledWith(
      expect.objectContaining({ html: expect.stringContaining(picked) })
    );
  });

  it('says its zoom only while it is zoomed, keeps it, and goes to one it is sent to', () => {
    const { around } = inChat(figure);
    const shown = showPlace(place, { state }, around);
    const percent = () =>
      shown.container.querySelector('[data-preview-zoom]')?.getAttribute('data-preview-zoom');
    expect(percent()).toBe('100');
    expect(shown.container.querySelector('.br-content-corner')).toBeNull();
    act(() => void shown.item(PREVIEW_COPY.zoomIn).run());
    expect(percent()).toBe('125');
    expect(screen.getByRole('group', { name: PREVIEW_COPY.zoomControls })).toHaveTextContent(
      '125%'
    );
    shown.unmount();

    const again = showPlace(place, { state }, around);
    expect(again.container.querySelector('[data-preview-zoom="125"]')).not.toBeNull();
    again.goTo({ zoom: 2 });
    expect(again.container.querySelector('[data-preview-zoom="200"]')).not.toBeNull();
    act(() => void again.item(VIEWER_COPY.actualSize(200)).run());
    expect(again.container.querySelector('.br-content-corner')).toBeNull();
  });

  // Taking the picture is copyArtifact's (its own tests); the panel names the box, and its corner
  // leaves it while the picture is taken.
  it('copies the whole viewer, without the pills in its corner', async () => {
    const shown = showPlace(place, { state }, inChat(figure).around);
    copyArtifact.mockResolvedValueOnce(true);
    await expect(shown.bar()!.copy!.run()).resolves.toBe(true);
    expect(copyArtifact).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: 'picture',
        body: shown.container.querySelector('.br-viewer'),
      })
    );
    // vitest runs with `ui/desktop` as the root.
    const css = readFileSync('src/components/artifacts/viewers/viewers.css', 'utf-8');
    expect(css.replace(/\s+/g, ' ')).toContain(
      '[data-capturing] .br-content-corner { visibility: hidden; }'
    );
  });

  it('says which figure an error is about, and only in a live chat', async () => {
    const onRenderError = vi.fn();
    const fail = (frame: HTMLIFrameElement) =>
      act(() => {
        window.dispatchEvent(
          new MessageEvent('message', {
            source: frame.contentWindow,
            data: {
              type: 'biorouter-viz-render-error',
              payload: { message: 'It could not be drawn.', detail: 'Chart is not defined' },
            },
          })
        );
      });
    const live = showPlace(place, { state, onRenderError }, inChat(figure).around);
    fail(live.container.querySelector('iframe')!);
    fail(live.container.querySelector('iframe')!);
    expect(onRenderError).toHaveBeenCalledTimes(1);
    expect(onRenderError).toHaveBeenCalledWith(
      expect.objectContaining({
        message: 'It could not be drawn.',
        artifactKey: 'html:fig-1',
        artifactId: 'fig-1',
        callId: 'call-7',
      })
    );
    live.unmount();

    const saved = showPlace(
      place,
      { state, onRenderError, surface: 'replay' },
      inChat(figure).around
    );
    fail(saved.container.querySelector('iframe')!);
    expect(onRenderError).toHaveBeenCalledTimes(1);
  });

  it('is found by key when the chat has no index, and says when it is gone', () => {
    rememberArtifact(figure);
    const shown = showPlace(place, { state });
    expect(shown.container.querySelector('iframe')).not.toBeNull();
    shown.unmount();
    showPlace({ kind: 'artifact', key: 'view:lost' }, { state: { kind: 'mcpResource' } });
    expect(screen.getByTestId('artifact-error-state')).toHaveTextContent(FIGURE_GONE);
  });
});

describe('a view of an answer', () => {
  const surface = (title = 'Desks'): Surface =>
    foldMessages(
      compileExpress(
        'root = Column(children=[words, table])\n' +
          'words = Text(text="Only the table was opened")\n' +
          `table = DataFrameViewer(title="${title}", columns=["Floor","Count"], rows=[["North",4],["South",7]])`
      )
    )[0];
  const tableIn = (from: Surface) =>
    [...from.components.values()].find((item) => item.component === 'DataFrameViewer')!.id;
  const source = (from: Surface): ArtifactSource => ({
    kind: 'view',
    key: 'view:desks',
    title: 'Desks',
    surface: from,
    componentId: tableIn(from),
  });
  const place: PanelPlace = { kind: 'artifact', key: 'view:desks' };

  it('draws the one component, and copies its rows as text', async () => {
    const shown = showPlace(
      place,
      { state: { kind: 'mcpResource' } },
      inChat(source(surface())).around
    );
    expect(await screen.findByText('North')).toBeInTheDocument();
    expect(screen.queryByText('Only the table was opened')).toBeNull();
    expect(shown.bar()?.copy?.label).toBe(VIEWER_COPY.copyText);
    await expect(shown.bar()!.copy!.run()).resolves.toBe(true);
    expect(electron.copySelectedText).toHaveBeenCalledWith('Floor\tCount\nNorth\t4\nSouth\t7');
  });

  it('keeps what it shows until the loader gives a newer version', async () => {
    const chat = inChat(source(surface()));
    const shown = showPlace(place, { state: { kind: 'mcpResource' } }, chat.around);
    const cell = await screen.findByText('North');
    const next = source(surface('Desks today'));
    act(() =>
      chat.store.set({
        ...EMPTY_ARTIFACT_INDEX,
        current: () => ({ source: () => next }) as never,
      })
    );
    expect(screen.getByText('North')).toBe(cell);
    expect(screen.queryByText('Desks today')).toBeNull();
    shown.update({ state: { kind: 'mcpResource' } });
    expect(await screen.findByText('Desks today')).toBeInTheDocument();
  });
});
