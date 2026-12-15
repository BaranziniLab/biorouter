import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { AppTooltipLayer } from '../ui/AppTooltipLayer';
import PanelViewer from './ArtifactViewer';
import type { ArtifactFilePreview, ArtifactSource } from './artifactTypes';
import { PREVIEW_COPY } from './copy';
import { onQuotedText } from '../../utils/quotedText';
import { menuKeys } from '../../test/menuKeys';
import {
  StrictMode,
  useLayoutEffect as useShimLayoutEffect,
  useState as useShimState,
  type ComponentProps as ShimProps,
} from 'react';
import { beforeEach as beforeEachShim } from 'vitest';
import type { ArtifactSource as ShimSource } from './artifactTypes';
import { flushPanelStore, panelStore, resetPanelStoreForTests } from './panel/panelStore';
import type { PanelKey } from './panel/panelTypes';
import { openSourceInPanel } from './panel/usePanel';
import { resetPageHostForTests } from './web/pageHost';

/**
 * The chat whose side panel this test draws: a new chat for each test, so a viewer an earlier
 * test left mounted (one that timed out) draws its own chat and not this one.
 */
let TEST_PANEL: `chat:${string}` = 'chat:viewer-test-0';
let testPanelSerial = 0;

/**
 * The panel as a chat shows it: `artifact` opened in the chat's panel the way BaseChat opens a
 * card from the transcript, and the viewer drawing that panel's tabs from the store.
 */
function ArtifactViewer({
  artifact,
  onOpenArtifact: _onOpenArtifact,
  ...props
}: Omit<ShimProps<typeof PanelViewer>, 'panelKey'> & {
  artifact: ShimSource | null;
  onOpenArtifact?: (artifact: ShimSource) => void;
}) {
  // The chat this viewer mounted with stays its chat.
  const [panelKey] = useShimState(() => TEST_PANEL);
  useShimLayoutEffect(() => {
    if (artifact) openSourceInPanel(panelKey, artifact);
  }, [artifact, panelKey]);
  return <PanelViewer panelKey={panelKey} {...props} />;
}

beforeEachShim(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  TEST_PANEL = `chat:viewer-test-${++testPanelSerial}`;
});

/**
 * What a tab switch looks like from the bar and from the strip (spec 3.8):
 * a tab that has been seen never shows a loading state again, a tab that is
 * closed is forgotten, the bar belongs to the tab being shown while the old one
 * fades out, and the strip's names are the files', not their paths.
 */

type Read = (path: string) => Promise<ArtifactFilePreview>;

function textPreview(path: string): ArtifactFilePreview {
  const title = path.split('/').pop() ?? path;
  return {
    kind: 'text',
    title,
    path,
    mimeType: 'text/plain',
    text: `Preview of ${title}\nsecond line`,
    size: 32,
    found: true,
  };
}

function installElectron(read: Read) {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      readArtifactFile: vi.fn(read),
      prepareArtifactHtml: vi.fn(async ({ html }: { html: string }) => ({ html })),
      openDirectoryInExplorer: vi.fn(),
      openExternal: vi.fn(),
      openArtifactInBrowser: vi.fn(),
    },
  });
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }),
  });
}

const file = (title: string): ArtifactSource => ({
  kind: 'file',
  title,
  path: `/work/${title}`,
});

const viewer = (artifact: ArtifactSource) => (
  <ThemeProvider>
    <AppTooltipLayer />
    <ArtifactViewer artifact={artifact} onClose={vi.fn()} onOpenArtifact={vi.fn()} />
  </ThemeProvider>
);

/** A read the test settles by hand. */
function deferred() {
  let resolve!: (value: ArtifactFilePreview) => void;
  const promise = new Promise<ArtifactFilePreview>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

const barCopyButtons = () =>
  document.querySelectorAll('.br-preview-bar [data-testid="artifact-copy"]');

describe('ArtifactViewer: switching tabs', () => {
  beforeEach(() => {
    installElectron(async (path) => textPreview(path));
  });

  afterEach(() => {
    // The crossfade test gives Element a Web Animations stub.
    Reflect.deleteProperty(Element.prototype, 'animate');
  });

  it('shows a tab that has been seen at once, without a loading state, while it re-reads', async () => {
    const user = userEvent.setup();
    const { rerender } = render(viewer(file('a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    rerender(viewer(file('b.txt')));
    await screen.findByText('Preview of b.txt', { exact: false });

    // Going back to a.txt re-reads it, and that read never answers in this test.
    const slow = deferred();
    (window.electron.readArtifactFile as ReturnType<typeof vi.fn>).mockImplementation(
      () => slow.promise
    );
    await user.click(screen.getByRole('tab', { name: 'a.txt' }));

    expect(screen.getByText('Preview of a.txt', { exact: false })).toBeInTheDocument();
    expect(document.querySelector('[data-preview-loading]')).toBeNull();
    // The bar still names what is shown.
    expect(document.querySelector('.br-preview-bar__name')).toHaveTextContent('a.txt');
    await act(async () => {
      slow.resolve(textPreview('/work/a.txt'));
    });
  });

  it('forgets a closed tab: opening it again starts from the quiet skeleton, not a stale preview', async () => {
    const user = userEvent.setup();
    const { rerender } = render(viewer(file('a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    rerender(viewer(file('b.txt')));
    await screen.findByText('Preview of b.txt', { exact: false });

    await user.click(screen.getByRole('button', { name: PREVIEW_COPY.closeTab('b.txt') }));
    await waitFor(() => expect(screen.queryByRole('tab', { name: 'b.txt' })).toBeNull());

    const slow = deferred();
    (window.electron.readArtifactFile as ReturnType<typeof vi.fn>).mockImplementation(
      () => slow.promise
    );
    rerender(viewer(file('b.txt')));
    await screen.findByRole('tab', { name: 'b.txt' });

    expect(document.querySelector('[data-preview-loading]')).not.toBeNull();
    expect(screen.queryByText('Preview of b.txt', { exact: false })).toBeNull();
    await act(async () => {
      slow.resolve(textPreview('/work/b.txt'));
    });
    await screen.findByText('Preview of b.txt', { exact: false });
  });

  it('puts only the shown tab’s Copy and counts in the bar while the old tab fades out', async () => {
    // A real engine animates the switch; jsdom has no Web Animations API, so give
    // it one. That is what turns the outgoing layer on.
    Object.defineProperty(Element.prototype, 'animate', {
      configurable: true,
      value: () => ({
        cancel: () => undefined,
        onfinish: null,
        playState: 'running',
        finished: Promise.resolve(),
      }),
    });
    const { rerender } = render(viewer(file('a.txt')));
    const oldText = await screen.findByText('Preview of a.txt', { exact: false });
    expect(barCopyButtons()).toHaveLength(1);

    const slow = deferred();
    (window.electron.readArtifactFile as ReturnType<typeof vi.fn>).mockImplementation(
      () => slow.promise
    );
    rerender(viewer(file('b.txt')));
    await screen.findByRole('tab', { name: 'b.txt' });

    // The old tab is still fading out beneath the new one…
    expect(document.querySelector('[data-preview-layer="outgoing"]')).not.toBeNull();
    // …as the very DOM it was showing, not a copy rebuilt for the exit: a frame
    // inside it would reload and a page would re-render while it faded.
    expect(oldText.isConnected).toBe(true);
    expect(oldText.closest('[data-preview-layer="outgoing"]')).not.toBeNull();
    // …but the bar is already the new tab's: it names it and holds nothing of a.txt's.
    expect(document.querySelector('.br-preview-bar__name')).toHaveTextContent('b.txt');
    expect(barCopyButtons()).toHaveLength(0);
    expect(
      document.querySelectorAll('.br-preview-bar [data-testid="artifact-strip-count"]')
    ).toHaveLength(0);

    await act(async () => {
      slow.resolve(textPreview('/work/b.txt'));
    });
    await waitFor(() => expect(barCopyButtons()).toHaveLength(1));
    expect(
      document.querySelectorAll('.br-preview-bar [data-testid="artifact-strip-count"]')
    ).toHaveLength(1);
  });
});

describe('ArtifactViewer: the tab strip and the header menu', () => {
  beforeEach(() => {
    installElectron(async (path) => textPreview(path));
  });

  it('names a tab by its file when the app tooltip layer turns the path title into a tooltip', async () => {
    const { rerender } = render(viewer(file('chart-a.html')));
    rerender(viewer(file('summary.md')));
    const tab = await screen.findByRole('tab', { name: 'summary.md' });
    // Let the layer's mutation observer run: it used to copy the `title` (the full
    // path) into the aria-label of any control that had none.
    await act(async () => {
      await Promise.resolve();
    });
    expect(tab).toHaveAccessibleName('summary.md');
    expect(screen.getByRole('tab', { name: 'chart-a.html' })).toHaveAccessibleName('chart-a.html');
  });

  it('offers Ask about it for an active preview before the first chat message', async () => {
    const receive = vi.fn();
    const off = onQuotedText(null, receive, () => null, 'draft-tab');
    try {
      render(
        <ThemeProvider>
          <ArtifactViewer
            artifact={file('notes.txt')}
            quoteScope="draft-tab"
            onClose={vi.fn()}
            onOpenArtifact={vi.fn()}
          />
        </ThemeProvider>
      );
      const text = await screen.findByText('Preview of notes.txt', { exact: false });
      const range = document.createRange();
      range.selectNodeContents(text);
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);
      fireEvent(document, new Event('selectionchange'));
      fireEvent.contextMenu(text);
      const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
      expect(menuKeys(screen.getByRole('menu'))).toEqual([
        ['Ask about it', 'A'],
        ['Copy', 'C'],
      ]);
      expect(receive).not.toHaveBeenCalled();
      fireEvent.click(ask);
      expect(receive).toHaveBeenCalledWith({
        source: expect.objectContaining({
          sessionId: '',
          scope: 'draft-tab',
          title: 'notes.txt',
          locator: '/work/notes.txt',
        }),
        text: expect.stringContaining('Preview of notes.txt'),
      });
    } finally {
      off();
      window.getSelection()?.removeAllRanges();
    }
  });

  it('offers Ask about it in the More actions menu only while text is selected', async () => {
    const user = userEvent.setup();
    render(
      <ThemeProvider>
        <ArtifactViewer
          artifact={file('notes.txt')}
          sessionId="session-1"
          onClose={vi.fn()}
          onOpenArtifact={vi.fn()}
        />
      </ThemeProvider>
    );
    const text = await screen.findByText('Preview of notes.txt', { exact: false });

    await user.click(screen.getByRole('button', { name: PREVIEW_COPY.moreActions }));
    expect(screen.queryByTestId('artifact-quote-menu-item')).toBeNull();
    await user.keyboard('{Escape}');

    // Select the text inside the preview, as a pointer drag or the keyboard would.
    const range = document.createRange();
    range.selectNodeContents(text);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);
    await act(async () => {
      document.dispatchEvent(new Event('selectionchange'));
    });

    // The header icon appears with the selection, and so does the menu's item.
    expect(await screen.findByTestId('artifact-quote')).toBeInTheDocument();
    fireEvent.pointerDown(screen.getByRole('button', { name: PREVIEW_COPY.moreActions }), {
      button: 0,
      ctrlKey: false,
    });
    expect(await screen.findByTestId('artifact-quote-menu-item')).toHaveTextContent(
      PREVIEW_COPY.quoteSelection
    );
    selection?.removeAllRanges();
  });
});

/**
 * A tab keeps where it was scrolled (panel.md 5): after another tab, another chat and a window
 * reload. jsdom lays nothing out, so the person's scroll is what a wheel leaves behind: the
 * scroller's position, then its `scroll` event.
 */
describe('ArtifactViewer: a tab keeps where it was scrolled', () => {
  beforeEach(() => {
    installElectron(async (path) => textPreview(path));
  });

  const scroller = () =>
    document.querySelector<HTMLElement>(
      '[data-preview-layer="current"] [data-preview-scroller]'
    ) as HTMLElement;

  /** The person scrolls the front file. */
  const scrollFrontTo = (top: number) => {
    const element = scroller();
    element.scrollTop = top;
    fireEvent.scroll(element);
  };

  const draw = (key: PanelKey) => (
    <ThemeProvider>
      <PanelViewer panelKey={key} onClose={vi.fn()} />
    </ThemeProvider>
  );

  it('returns to the place after another tab', async () => {
    const user = userEvent.setup();
    const { rerender } = render(viewer(file('a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    scrollFrontTo(420);

    rerender(viewer(file('b.txt')));
    await screen.findByText('Preview of b.txt', { exact: false });
    expect(scroller().scrollTop).toBe(0);

    await user.click(screen.getByRole('tab', { name: 'a.txt' }));
    await screen.findByText('Preview of a.txt', { exact: false });
    await waitFor(() => expect(scroller().scrollTop).toBe(420));
  });

  it('returns to the place after another chat, and after a reload', async () => {
    const other: PanelKey = `${TEST_PANEL}-other`;
    openSourceInPanel(TEST_PANEL, file('a.txt'));
    openSourceInPanel(other, file('c.txt'));
    const { rerender, unmount } = render(draw(TEST_PANEL));
    await screen.findByText('Preview of a.txt', { exact: false });
    scrollFrontTo(300);

    rerender(draw(other));
    await screen.findByText('Preview of c.txt', { exact: false });
    expect(scroller().scrollTop).toBe(0);

    rerender(draw(TEST_PANEL));
    await screen.findByText('Preview of a.txt', { exact: false });
    await waitFor(() => expect(scroller().scrollTop).toBe(300));

    // A reload: the window keeps session storage and nothing else.
    unmount();
    flushPanelStore();
    resetPanelStoreForTests({ keepStorage: true });
    render(draw(TEST_PANEL));
    await screen.findByText('Preview of a.txt', { exact: false });
    await waitFor(() => expect(scroller().scrollTop).toBe(300));
  });

  it('puts the place back when a viewer that mounts twice moves it to the top', async () => {
    // A development build mounts each new viewer twice, and TextFile puts its scroller at the
    // top each time: after the place was put back.
    const user = userEvent.setup();
    const strict = (artifact: ArtifactSource) => <StrictMode>{viewer(artifact)}</StrictMode>;
    const { rerender } = render(strict(file('a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    scrollFrontTo(420);
    rerender(strict(file('b.txt')));
    await screen.findByText('Preview of b.txt', { exact: false });

    await user.click(screen.getByRole('tab', { name: 'a.txt' }));
    await screen.findByText('Preview of a.txt', { exact: false });
    await waitFor(() => expect(scroller().scrollTop).toBe(420));
    // Held: the settle window passes and the place stays.
    await act(() => new Promise((resolve) => setTimeout(resolve, 400)));
    expect(scroller().scrollTop).toBe(420);
  });

  it('waits for the content, and gives up once the person scrolls', async () => {
    openSourceInPanel(TEST_PANEL, file('a.txt'));
    const first = render(draw(TEST_PANEL));
    await screen.findByText('Preview of a.txt', { exact: false });
    scrollFrontTo(250);
    first.unmount();
    flushPanelStore();
    resetPanelStoreForTests({ keepStorage: true });

    // After the reload the file answers late: the place is put back when its text arrives.
    let slow = deferred();
    installElectron(() => slow.promise);
    const second = render(draw(TEST_PANEL));
    await act(async () => slow.resolve(textPreview('/work/a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    await waitFor(() => expect(scroller().scrollTop).toBe(250));
    second.unmount();
    flushPanelStore();
    resetPanelStoreForTests({ keepStorage: true });

    // Here the person turns the wheel before it arrives: their place wins.
    slow = deferred();
    installElectron(() => slow.promise);
    render(draw(TEST_PANEL));
    fireEvent.wheel(screen.getByTestId('artifact-preview-content'));
    await act(async () => slow.resolve(textPreview('/work/a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    expect(scroller().scrollTop).toBe(0);
  });
});

/**
 * What a read says about an entry reaches the store (panel.md 2.4), so what the model is told
 * about the panel can say a folder, a format, or a file that cannot be read.
 */
describe('ArtifactViewer: what each read says about its tab', () => {
  it('records the format, a folder and a file that cannot be read', async () => {
    installElectron(async (path): Promise<ArtifactFilePreview> => {
      if (path === '/work/gone.txt') {
        return { kind: 'error', title: 'gone.txt', path, error: 'Not found', found: false };
      }
      if (path === '/work/data') {
        return { kind: 'directory', title: 'data', path, entries: [], found: true };
      }
      return textPreview(path);
    });
    const { rerender } = render(viewer(file('a.txt')));
    await screen.findByText('Preview of a.txt', { exact: false });
    rerender(viewer({ kind: 'file', title: 'data', path: '/work/data' }));
    rerender(viewer(file('gone.txt')));
    await waitFor(() => {
      const tabs = panelStore.snapshot(TEST_PANEL).tabs;
      expect(tabs.find((tab) => tab.path === '/work/gone.txt')?.missing).toBe(true);
    });
    await userEvent.click(screen.getByRole('tab', { name: 'data' }));
    await waitFor(() => {
      const tabs = panelStore.snapshot(TEST_PANEL).tabs;
      expect(
        tabs.map(({ path, kind, format, missing }) => ({ path, kind, format, missing }))
      ).toEqual([
        { path: '/work/a.txt', kind: 'file', format: 'text', missing: undefined },
        { path: '/work/data', kind: 'folder', format: 'directory', missing: undefined },
        { path: '/work/gone.txt', kind: 'file', format: undefined, missing: true },
      ]);
    });
  });
});
