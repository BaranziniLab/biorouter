import { act, render, waitFor } from '@testing-library/react';
import { useRef, type ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';
import { panelStore, resetPanelStoreForTests } from './panel/panelStore';
import type { PanelPlace } from './panel/panelTypes';
import { panelAccessFor, resetPanelAccessRegistry } from './panelAccessRegistry';
import { markRenderedHtmlLoaded, registerRenderedHtmlFrame } from './renderedHtmlReview';
import { useArtifactPanelAccess } from './useArtifactPanelAccess';

const KEY = 'chat:session-web' as const;
const PATH = '/workspace/report.html';

const open = (place: PanelPlace) => panelStore.openPlace(KEY, place, 'Tab', { newTab: true }).tabId;

function Harness({
  active = true,
  fileKind,
  outgoing = false,
  children,
}: {
  active?: boolean;
  fileKind?: string;
  outgoing?: boolean;
  children?: ReactNode;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  useArtifactPanelAccess({
    panelKey: KEY,
    sessionId: 'session-web',
    active,
    panelRootRef: rootRef,
  });
  return (
    <div ref={rootRef}>
      <div {...{ [ARTIFACT_PANEL_ATTR]: '' }}>
        <div data-preview-open="true">
          <div
            data-preview-layer="current"
            {...(fileKind ? { 'data-preview-file-kind': fileKind } : {})}
          >
            {fileKind === 'html' && <iframe name="biorouter-artifact-preview" title="Report" />}
          </div>
          {outgoing && <div data-preview-layer="outgoing" />}
        </div>
        {children}
      </div>
    </div>
  );
}

/** jsdom measures nothing, and a zero box never reaches the call. */
function measurePanel() {
  const panel = document.querySelector<HTMLElement>(`[${ARTIFACT_PANEL_ATTR}]`);
  expect(panel).not.toBeNull();
  vi.spyOn(panel as HTMLElement, 'getBoundingClientRect').mockReturnValue({
    x: 900,
    y: 44,
    left: 900,
    top: 44,
    right: 1260,
    bottom: 620,
    width: 360,
    height: 576,
    toJSON: () => ({}),
  });
}

const access = () => {
  const accessor = panelAccessFor('session-web');
  if (!accessor) throw new Error('no accessor');
  return accessor;
};
const htmlFile = (revision: string) =>
  ({
    kind: 'html',
    found: true,
    title: 'Report',
    path: PATH,
    text: '<p>Report</p>',
    mimeType: 'text/html',
    size: 13,
    revision,
  }) as const;
const shot = { path: '/tmp/panel.png', width: 360, height: 576 };

function bridge(over: Record<string, unknown> = {}) {
  const value = {
    readArtifactFile: vi.fn(async () => htmlFile('rev-1')),
    captureRegion: vi.fn(async (): Promise<typeof shot | null> => shot),
    deleteTempFile: vi.fn(),
    ...over,
  };
  Object.defineProperty(window, 'electron', { configurable: true, value });
  return value;
}

beforeEach(() => {
  resetPanelAccessRegistry();
  resetPanelStoreForTests();
  vi.restoreAllMocks();
  bridge();
});

describe('who can be asked', () => {
  it('is there while the panel of this chat is in front, and gone with it', () => {
    open({ kind: 'file', path: '/w/a.md' });
    const { rerender, unmount } = render(<Harness active={false} />);
    expect(panelAccessFor('session-web')).toBeNull();
    rerender(<Harness />);
    expect(panelAccessFor('session-web')).not.toBeNull();
    expect(panelAccessFor('another')).toBeNull();
    unmount();
    expect(panelAccessFor('session-web')).toBeNull();
  });
});

describe('a picture of the panel as it is on screen', () => {
  it('is taken of the box of the panel, and kept in it', async () => {
    const electron = bridge();
    open({ kind: 'file', path: '/w/a.md' });
    render(<Harness fileKind="text" />);
    measurePanel();
    await expect(access().capture()).resolves.toEqual(shot);
    const box = { x: 900, y: 44, width: 360, height: 576 };
    expect(electron.captureRegion).toHaveBeenCalledWith({
      ...box,
      label: 'panel',
      containment: box,
    });
  });

  it('is never tried of a website: main pictures it, with its own rule', async () => {
    const electron = bridge();
    open({ kind: 'web', url: 'https://example.com/', origin: 'person' });
    render(<Harness />);
    measurePanel();
    await expect(access().capture()).resolves.toBeNull();
    expect(electron.captureRegion).not.toHaveBeenCalled();
  });

  it('waits out a tab that is still fading, so no picture is of two tabs', async () => {
    const electron = bridge();
    open({ kind: 'file', path: '/w/a.md' });
    render(<Harness fileKind="text" outgoing />);
    measurePanel();
    await expect(access().capture()).resolves.toBeNull();
    expect(electron.captureRegion).not.toHaveBeenCalled();
  });

  it('is deleted when another tab came to the front, or the panel closed, meanwhile', async () => {
    for (const leave of [
      () => open({ kind: 'file', path: '/w/b.md' }),
      () => panelStore.closePanel(KEY),
    ]) {
      const electron = bridge();
      let resolveShot!: (value: typeof shot) => void;
      electron.captureRegion.mockReturnValue(
        new Promise((resolve) => {
          resolveShot = resolve;
        })
      );
      open({ kind: 'file', path: '/w/a.md' });
      const { unmount } = render(<Harness fileKind="text" />);
      measurePanel();
      const pending = access().capture();
      await waitFor(() => expect(electron.captureRegion).toHaveBeenCalledOnce());
      act(() => void leave());
      resolveShot(shot);
      await expect(pending).resolves.toBeNull();
      expect(electron.deleteTempFile).toHaveBeenCalledWith(shot.path);
      unmount();
    }
  });

  /**
   * A `biorouter serve` browser has no Electron main process, so its bridge has no
   * `captureRegion`. The case above is the positive control through the same box.
   */
  it.each([
    ['no captureRegion', { captureRegion: undefined }],
    ['a capture that did not happen', { captureRegion: async () => null }],
  ])('is null, never an exception, with %s', async (_name, over) => {
    bridge(over);
    open({ kind: 'file', path: '/w/a.md' });
    render(<Harness fileKind="text" />);
    measurePanel();
    await expect(access().capture()).resolves.toBeNull();
  });
});

describe('an HTML file in front', () => {
  function showHtml() {
    open({ kind: 'file', path: PATH });
    const { getByTitle } = render(<Harness fileKind="html" />);
    const frame = getByTitle('Report') as HTMLIFrameElement;
    registerRenderedHtmlFrame(frame, PATH, 'rev-1', 'test-document');
    markRenderedHtmlLoaded(frame);
    measurePanel();
    return frame;
  }
  /** The page in the frame answers with what it draws. */
  const pageSays = (frame: HTMLIFrameElement, words: string) =>
    vi.spyOn(frame.contentWindow as Window, 'postMessage').mockImplementation(((data: {
      requestId: string;
    }) => {
      window.dispatchEvent(
        new MessageEvent('message', {
          origin: 'null',
          source: frame.contentWindow,
          data: `biorouter-preview-rendered-text:${data.requestId}:test-document:0,200,100,200,100\n${words}`,
        })
      );
    }) as never);

  it('is pictured with the version it was drawn from, when the disk agrees before and after', async () => {
    const electron = bridge();
    showHtml();
    await expect(access().capture()).resolves.toEqual({ ...shot, verifiedHtmlRevision: 'rev-1' });
    expect(electron.readArtifactFile.mock.calls).toEqual([[PATH], [PATH]]);
    expect(electron.deleteTempFile).not.toHaveBeenCalled();
  });

  it('is not pictured when the file is newer than the page, or changes while it is taken', async () => {
    const electron = bridge({ readArtifactFile: vi.fn(async () => htmlFile('rev-2')) });
    showHtml();
    await expect(access().capture()).resolves.toBeNull();
    expect(electron.captureRegion).not.toHaveBeenCalled();

    electron.readArtifactFile
      .mockResolvedValueOnce(htmlFile('rev-1'))
      .mockResolvedValueOnce(htmlFile('rev-2'));
    await expect(access().capture()).resolves.toBeNull();
    expect(electron.deleteTempFile).toHaveBeenCalledWith(shot.path);
  });

  it('is not pictured while its page has not loaded: the caller pictures a copy', async () => {
    const electron = bridge();
    open({ kind: 'file', path: PATH });
    render(<Harness fileKind="html" />);
    measurePanel();
    await expect(access().capture()).resolves.toBeNull();
    await expect(access().readRendered(500)).resolves.toBeNull();
    expect(electron.captureRegion).not.toHaveBeenCalled();
  });

  it('is read as it is drawn', async () => {
    const post = pageSays(showHtml(), 'As drawn');
    await expect(access().readRendered(500)).resolves.toMatchObject({
      path: PATH,
      revision: 'rev-1',
      text: 'As drawn',
      truncated: false,
      layout: { viewportWidth: 200, viewportHeight: 100 },
    });
    expect(post).toHaveBeenCalledOnce();
  });

  it('gives no words of a page whose file changed while it was read', async () => {
    const electron = bridge();
    pageSays(showHtml(), 'Old report');
    electron.readArtifactFile
      .mockResolvedValueOnce(htmlFile('rev-1'))
      .mockResolvedValueOnce(htmlFile('rev-2'));
    await expect(access().readRendered(500)).resolves.toBeNull();
    expect(electron.readArtifactFile).toHaveBeenCalledTimes(2);
  });
});

describe('a person at work in the panel', () => {
  it('is busy while selecting an area, or writing in a field, and not with a field only in focus', () => {
    open({ kind: 'start' });
    const { rerender, getByLabelText } = render(
      <Harness>
        <input aria-label="Address" />
        <input aria-label="Zoomed" type="checkbox" />
        <div aria-label="Note" contentEditable suppressContentEditableWarning />
      </Harness>
    );
    expect(access().busy()).toBe(false);
    const field = getByLabelText('Address') as HTMLInputElement;
    field.focus();
    expect(access().busy()).toBe(false);
    field.value = 'example.org';
    expect(access().busy()).toBe(true);
    (getByLabelText('Zoomed') as HTMLInputElement).focus();
    expect(access().busy()).toBe(false);

    rerender(
      <Harness>
        <div data-testid="annotation-overlay" />
      </Harness>
    );
    expect(access().busy()).toBe(true);
  });

  it('is not busy with a field outside the panel: the composer is not in the way', () => {
    open({ kind: 'start' });
    const { getByLabelText } = render(
      <>
        <textarea aria-label="Message" defaultValue="a draft" />
        <Harness />
      </>
    );
    getByLabelText('Message').focus();
    expect(access().busy()).toBe(false);
  });
});
