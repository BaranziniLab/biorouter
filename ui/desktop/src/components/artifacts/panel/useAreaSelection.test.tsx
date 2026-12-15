import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  onArtifactAnnotation,
  resetAnnotationChannelForTests,
  type ArtifactAnnotation,
} from '../../../utils/annotationChannel';
import { ANNOTATE_NEEDS_DESKTOP_REASON } from '../captureOnBrowser';
import { activeTabOf } from './panelHistory';
import { panelStore, resetPanelStoreForTests } from './panelStore';
import type { PanelPlace } from './panelTypes';
import { AREA_COPY, useAreaSelection, type AreaSelection } from './useAreaSelection';
import { usePanel } from './usePanel';

const { coverPage, whenPageCovered, uncover, toastError } = vi.hoisted(() => ({
  coverPage: vi.fn(),
  whenPageCovered: vi.fn(),
  uncover: vi.fn(),
  toastError: vi.fn(),
}));
vi.mock('../web/pageCover', () => ({ coverPage, whenPageCovered }));
vi.mock('../web/pageHost', () => ({
  pageIdFor: (entry: { place: PanelPlace }) => (entry.place.kind === 'web' ? 'view-7' : null),
}));
vi.mock('../../../toasts', () => ({ toastError }));

const KEY = 'chat:area';
const captureRegion = vi.fn();
const copyRegion = vi.fn();
const deleteTempFile = vi.fn();
const attached = vi.fn<(annotation: ArtifactAnnotation) => void>();
let area: AreaSelection;

function Panel({ sessionId }: { sessionId?: string }) {
  const body = useRef<HTMLDivElement>(null);
  const tab = activeTabOf(usePanel(KEY));
  area = useAreaSelection({ tab, bodyRef: body, sessionId });
  return (
    <div ref={body} data-testid="body">
      {area.overlay}
    </div>
  );
}

function open(place: PanelPlace, title: string, sessionId: string | undefined = 'session-1') {
  act(() => void panelStore.openPlace(KEY, place, title));
  return render(<Panel sessionId={sessionId} />);
}

const overlay = () => screen.queryByTestId('annotation-overlay');
/** The panel's body is at (500, 60), 400 by 600, in a window of 1024 by 768. */
function select(from: [number, number] = [520, 100], to: [number, number] = [620, 180]) {
  const target = overlay()!;
  fireEvent.pointerDown(target, { button: 0, clientX: from[0], clientY: from[1], pointerId: 1 });
  fireEvent.pointerMove(target, { clientX: to[0], clientY: to[1], pointerId: 1 });
  fireEvent.pointerUp(target, { pointerId: 1 });
}
const item = (label: string) => screen.findByRole('menuitem', { name: new RegExp(`^${label}`) });

beforeEach(() => {
  resetPanelStoreForTests();
  resetAnnotationChannelForTests();
  for (const mock of [captureRegion, copyRegion, deleteTempFile, attached, toastError, uncover])
    mock.mockReset();
  captureRegion.mockResolvedValue({ path: '/tmp/area.png', width: 100, height: 80 });
  copyRegion.mockResolvedValue(true);
  coverPage.mockReset().mockReturnValue(uncover);
  whenPageCovered.mockReset();
  onArtifactAnnotation('session-1', attached);
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: { captureRegion, copyRegion, deleteTempFile },
  });
  Element.prototype.setPointerCapture = vi.fn();
  Element.prototype.releasePointerCapture = vi.fn();
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
    left: 500,
    top: 60,
    right: 900,
    bottom: 660,
    x: 500,
    y: 60,
    width: 400,
    height: 600,
    toJSON: () => ({}),
  } as DOMRect);
});
afterEach(() => {
  vi.restoreAllMocks();
  delete document.documentElement.dataset.biorouterSurface;
});

const file: PanelPlace = { kind: 'file', path: '/w/counts.csv' };

describe('selecting an area', () => {
  it('asks about it: the area becomes an attachment in this chat', async () => {
    open(file, 'counts.csv');
    act(() => area.toggle());
    expect(area.active).toBe(true);
    select();
    await userEvent.click(await item(AREA_COPY.ask));
    await waitFor(() => expect(attached).toHaveBeenCalledOnce());
    expect(captureRegion).toHaveBeenCalledWith({
      x: 520,
      y: 100,
      width: 100,
      height: 80,
      containment: { x: 500, y: 60, width: 400, height: 600 },
      label: 'annotation',
    });
    expect(attached.mock.calls[0][0]).toMatchObject({
      sessionId: 'session-1',
      imagePath: '/tmp/area.png',
      sourceTitle: 'counts.csv',
      sourceLocator: '/w/counts.csv',
      sourceTrust: 'local',
      region: { x: 20, y: 40, width: 100, height: 80, surfaceWidth: 400, surfaceHeight: 600 },
    });
    expect(copyRegion).not.toHaveBeenCalled();
    expect(area.active).toBe(false);
  });

  it('copies it, and gives the chat nothing', async () => {
    open(file, 'counts.csv');
    act(() => area.toggle());
    select();
    await userEvent.click(await item(AREA_COPY.copy));
    await waitFor(() => expect(copyRegion).toHaveBeenCalledOnce());
    expect(copyRegion).toHaveBeenCalledWith({
      x: 520,
      y: 100,
      width: 100,
      height: 80,
      containment: { x: 500, y: 60, width: 400, height: 600 },
    });
    await waitFor(() => expect(area.active).toBe(false));
    expect(attached).not.toHaveBeenCalled();
    expect(captureRegion).not.toHaveBeenCalled();
    expect(toastError).not.toHaveBeenCalled();
  });

  it('takes the rectangle and the menu out of the picture first', async () => {
    let drawn: boolean | undefined;
    copyRegion.mockImplementation(async () => {
      drawn = !overlay()?.classList.contains('invisible') || !!screen.queryByTestId('area-menu');
      return true;
    });
    open(file, 'counts.csv');
    act(() => area.toggle());
    select();
    await userEvent.click(await item(AREA_COPY.copy));
    await waitFor(() => expect(drawn).toBe(false));
  });

  it('stays in the window: what hangs over its edge is cut', async () => {
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
      left: 800.4,
      top: 60.6,
      right: 1200.4,
      bottom: 1060.6,
      x: 800.4,
      y: 60.6,
      width: 400,
      height: 1000,
    } as DOMRect);
    open(file, 'counts.csv');
    act(() => area.toggle());
    select([900, 700], [1150, 900]);
    await userEvent.click(await item(AREA_COPY.copy));
    await waitFor(() => expect(copyRegion).toHaveBeenCalledOnce());
    const { containment, ...box } = copyRegion.mock.calls[0][0];
    expect(containment).toEqual({ x: 801, y: 61, width: 223, height: 707 });
    expect(box.x + box.width).toBeLessThanOrEqual(1024);
    expect(box.y + box.height).toBeLessThanOrEqual(768);
  });

  it('lets a new drag start while the menu is open', async () => {
    open(file, 'counts.csv');
    act(() => area.toggle());
    select();
    await item(AREA_COPY.copy);
    const target = overlay()!;
    fireEvent.pointerDown(target, { button: 0, clientX: 600, clientY: 300, pointerId: 1 });
    await waitFor(() => expect(screen.queryByTestId('area-menu')).toBeNull());
    expect(area.active).toBe(true);
  });

  it.each(['Escape', 'the button again', 'another place in the tab'])('ends with %s', (how) => {
    open(file, 'counts.csv');
    act(() => area.toggle());
    expect(overlay()).not.toBeNull();
    if (how === 'Escape') fireEvent.keyDown(window, { key: 'Escape' });
    else if (how === 'the button again') act(() => area.toggle());
    else
      act(() =>
        panelStore.navigate(
          KEY,
          activeTabOf(panelStore.get(KEY))!.id,
          { kind: 'file', path: '/w/b.csv' },
          'b.csv'
        )
      );
    expect(overlay()).toBeNull();
    expect(area.active).toBe(false);
  });

  it('only copies where there is no chat to ask', async () => {
    open(file, 'counts.csv', '');
    act(() => area.toggle());
    select();
    await item(AREA_COPY.copy);
    expect(screen.queryByRole('menuitem', { name: new RegExp(AREA_COPY.ask) })).toBeNull();
  });

  it('says when the picture could not be taken', async () => {
    captureRegion.mockRejectedValue(new Error('no compositor'));
    copyRegion.mockResolvedValue(false);
    open(file, 'counts.csv');
    act(() => area.toggle());
    select();
    await userEvent.click(await item(AREA_COPY.ask));
    await waitFor(() =>
      expect(toastError).toHaveBeenLastCalledWith({
        title: AREA_COPY.couldNotTake,
        msg: AREA_COPY.tryAgain,
      })
    );
    act(() => area.toggle());
    select();
    await userEvent.click(await item(AREA_COPY.copy));
    await waitFor(() =>
      expect(toastError).toHaveBeenLastCalledWith({
        title: AREA_COPY.couldNotCopy,
        msg: AREA_COPY.tryAgain,
      })
    );
    expect(attached).not.toHaveBeenCalled();
  });

  it('has nothing to select on the start page', () => {
    act(() => void panelStore.openPanel(KEY));
    render(<Panel sessionId="session-1" />);
    act(() => area.toggle());
    expect(area.active).toBe(false);
  });
});

describe('over a website', () => {
  const page: PanelPlace = { kind: 'web', url: 'https://example.test/start', origin: 'person' };
  const still = {
    url: 'https://example.test/table',
    title: 'Example table',
    sourceRevision: '101:4',
  };

  it('draws over a still of the page, and names the page in it', async () => {
    let covered!: (value: typeof still) => void;
    whenPageCovered.mockReturnValue(new Promise((resolve) => (covered = resolve)));
    open(page, 'Example');
    act(() => area.toggle());
    expect(coverPage).toHaveBeenCalledWith('area');
    // The page paints above the window, so nothing is drawn until its picture is.
    expect(area.active).toBe(true);
    expect(overlay()).toBeNull();
    await act(async () => covered(still));
    expect(overlay()).not.toBeNull();
    select();
    await userEvent.click(await item(AREA_COPY.ask));
    await waitFor(() => expect(attached).toHaveBeenCalledOnce());
    expect(attached.mock.calls[0][0]).toMatchObject({
      sourceTitle: 'Example table',
      sourceLocator: 'https://example.test/table',
      sourceRevision: '101:4',
      sourceTrust: 'untrusted_external',
    });
    await waitFor(() => expect(uncover).toHaveBeenCalled());
  });

  it('lets the page go when it is cancelled before the picture came', async () => {
    let covered!: (value: typeof still) => void;
    whenPageCovered.mockReturnValue(new Promise((resolve) => (covered = resolve)));
    open(page, 'Example');
    act(() => area.toggle());
    act(() => area.toggle());
    expect(uncover).toHaveBeenCalledOnce();
    await act(async () => covered(still));
    expect(overlay()).toBeNull();
    expect(area.active).toBe(false);
  });

  it('says when no picture of the page could be had', async () => {
    whenPageCovered.mockResolvedValue(null);
    open(page, 'Example');
    await act(async () => area.toggle());
    expect(toastError).toHaveBeenCalledWith({
      title: AREA_COPY.couldNotTake,
      msg: AREA_COPY.tryAgain,
    });
    expect(uncover).toHaveBeenCalled();
    expect(area.active).toBe(false);
  });
});

describe('in `biorouter serve`', () => {
  it('cannot work, says why before it is pressed, and starts nothing', () => {
    document.documentElement.dataset.biorouterSurface = 'headless';
    open(file, 'counts.csv');
    expect(area.unavailable).toBe(ANNOTATE_NEEDS_DESKTOP_REASON);
    act(() => area.toggle());
    expect(area.active).toBe(false);
    expect(overlay()).toBeNull();
  });
});
