import { fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  onArtifactAnnotation,
  resetAnnotationChannelForTests,
} from '../../../utils/annotationChannel';
import type { ArtifactFilePreview } from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';
import { panelStore } from '../panel/panelStore';
import { AREA_COPY } from '../panel/useAreaSelection';
import { safeTiffDimensions } from './ImageFile';
import { askAboutPicture, copyPicture } from './shownPicture';
import { VIEWER_COPY } from './viewerCopy';
import { installViewerElectron, resetViewersForTests, showFile } from './viewerTestKit';

const { decodeTiff, decodeTiffImage, tiffToRgba } = vi.hoisted(() => ({
  decodeTiff: vi.fn(),
  decodeTiffImage: vi.fn(),
  tiffToRgba: vi.fn(),
}));
vi.mock('utif2', () => ({
  decode: decodeTiff,
  decodeImage: decodeTiffImage,
  toRGBA8: tiffToRgba,
}));

const picture = (extra: object = {}): ArtifactFilePreview => ({
  kind: 'image',
  title: 'figure.png',
  path: '/w/figure.png',
  mimeType: 'image/png',
  size: 2048,
  found: true,
  revision: 'rev-1',
  dataUrl: 'data:image/png;base64,iVBORw0KGgo=',
  ...extra,
});

const image = () => screen.findByRole('img', { name: 'figure.png' });
async function openMenu() {
  fireEvent.contextMenu(await image());
  return screen.findByRole('menu');
}

let electron: ReturnType<typeof installViewerElectron>;
/** jsdom paints nothing, so the canvas a picture is drawn on is a stand-in that says it did. */
const drawn = vi.fn();
let dataUrl = 'data:image/png;base64,AAAA';

beforeEach(() => {
  resetViewersForTests();
  resetAnnotationChannelForTests();
  electron = installViewerElectron();
  dataUrl = 'data:image/png;base64,AAAA';
  drawn.mockClear();
  vi.spyOn(HTMLImageElement.prototype, 'naturalWidth', 'get').mockReturnValue(800);
  vi.spyOn(HTMLImageElement.prototype, 'naturalHeight', 'get').mockReturnValue(600);
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
    drawImage: drawn,
    fillRect: vi.fn(),
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, 'toDataURL').mockImplementation((type = 'image/png') =>
    type === 'image/png' ? dataUrl : 'data:image/jpeg;base64,BBBB'
  );
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((done) =>
    done(new Blob(['png'], { type: 'image/png' }))
  );
});
afterEach(() => vi.restoreAllMocks());

describe('an image', () => {
  it('shows whole or at its real size, and the tab keeps which', async () => {
    const shown = showFile(picture());
    const scroller = (await image()).parentElement!;
    expect(shown.bar()?.view).toMatchObject({
      value: 'fit',
      options: [
        { value: 'fit', label: PREVIEW_COPY.fit },
        { value: 'actual', label: PREVIEW_COPY.actualSize },
      ],
    });
    expect(scroller).toHaveAttribute('data-fit', 'fit');
    shown.choose('actual');
    expect(scroller).toHaveAttribute('data-fit', 'actual');
    expect(panelStore.view(shown.entryId).zoom).toBe(1);
    shown.unmount();
    showFile(picture());
    expect((await image()).parentElement).toHaveAttribute('data-fit', 'actual');
  });

  it('takes the zoom an open tab is sent to, and says it in the corner', async () => {
    const shown = showFile(picture());
    const scroller = (await image()).parentElement!;
    fireEvent.load(await image());
    shown.goTo({ zoom: 2 });
    expect(scroller).toHaveAttribute('data-fit', 'zoom');
    expect(scroller.style.getPropertyValue('--image-zoom')).toBe('2');
    expect(scroller.style.getPropertyValue('--image-width')).toBe('800');
    expect(screen.getByText('200%')).toBeInTheDocument();
    // Neither of the switch's two is what shows.
    expect(shown.bar()?.view?.value).toBe('zoom');
  });

  it('has the picture and the file’s own actions in the bar', async () => {
    const shown = showFile(picture());
    await image();
    expect(shown.bar()?.copy?.label).toBe(VIEWER_COPY.copyPicture);
    await expect(shown.bar()!.copy!.run()).resolves.toBe(true);
    expect(electron.copyImageFile).toHaveBeenCalledWith('/w/figure.png');
    expect(shown.more()).toContain(VIEWER_COPY.copyPath);
  });

  it('attaches the whole picture to the chat from a right click', async () => {
    const attached = vi.fn();
    onArtifactAnnotation('session-1', attached);
    showFile(picture());
    await openMenu();
    await userEvent.click(screen.getByRole('menuitem', { name: /Ask about it/ }));
    await waitFor(() => expect(attached).toHaveBeenCalledOnce());
    expect(attached).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'session-1',
        imagePath: '/tmp/picture.png',
        sourceTitle: 'figure.png',
        sourceLocator: '/w/figure.png',
        sourceRevision: 'rev-1',
        sourceTrust: 'local',
        width: 800,
        height: 600,
        whole: true,
      })
    );
  });

  it('asks about it from the bar’s menu too, for a keyboard, and not in a saved chat', async () => {
    const attached = vi.fn();
    onArtifactAnnotation('session-1', attached);
    const shown = showFile(picture());
    await image();
    const item = shown.bar()?.more?.find(({ id }) => id === 'ask');
    expect(item).toMatchObject({ label: VIEWER_COPY.askAboutPicture, action: 'ask' });
    item!.run();
    await waitFor(() => expect(attached).toHaveBeenCalledOnce());
    expect(attached).toHaveBeenCalledWith(expect.objectContaining({ whole: true }));
    shown.unmount();
    resetViewersForTests();
    const saved = showFile(picture(), { surface: 'replay' });
    await image();
    expect(saved.more()).not.toContain(VIEWER_COPY.askAboutPicture);
  });

  it('copies it from a right click, and never sends anything', async () => {
    const attached = vi.fn();
    onArtifactAnnotation('session-1', attached);
    showFile(picture());
    await openMenu();
    await userEvent.click(screen.getByRole('menuitem', { name: /^Copy/ }));
    await waitFor(() => expect(electron.copyImageFile).toHaveBeenCalledWith('/w/figure.png'));
    expect(attached).not.toHaveBeenCalled();
  });

  it('asks nothing of a saved chat: only Copy is offered', async () => {
    showFile(picture(), { surface: 'replay' });
    const menu = await openMenu();
    expect(menu).not.toHaveTextContent(AREA_COPY.ask);
    expect(menu).toHaveTextContent(AREA_COPY.copy);
  });

  it('refuses a TIFF that is too large before it allocates anything', async () => {
    decodeTiff.mockReturnValue([{ width: 100_000, height: 100_000 }]);
    showFile(
      picture({
        dataUrl: undefined,
        mimeType: 'image/tiff',
        bytes: new Uint8Array([73, 73, 42, 0, 0, 0, 0, 0]).buffer,
      })
    );
    expect(await screen.findByText(PREVIEW_COPY.imageUndecodable)).toBeInTheDocument();
    expect(decodeTiffImage).not.toHaveBeenCalled();
    expect(tiffToRgba).not.toHaveBeenCalled();
    expect(document.querySelector('canvas')).toBeNull();
  });
});

describe('TIFF preview limits', () => {
  it('accepts dimensions within the decoded pixel and RGBA byte limits', () => {
    expect(safeTiffDimensions({ width: 4_000, height: 3_000 })).toEqual({
      width: 4_000,
      height: 3_000,
      rgbaBytes: 48_000_000,
    });
  });

  it.each([
    { width: 8_193, height: 1 },
    { width: 8_000, height: 5_000 },
    { width: Number.NaN, height: 100 },
  ])('rejects unsafe decoded dimensions $width x $height', (dimensions) => {
    expect(() => safeTiffDimensions(dimensions)).toThrow(
      'TIFF dimensions exceed the safe preview limit.'
    );
  });
});

describe('a shown picture', () => {
  const source = { sessionId: 's', title: 'scan.tiff', path: '/w/scan.tiff' };

  it('copies what is shown when the file cannot be read as a picture', async () => {
    electron.copyImageFile.mockResolvedValue(false);
    const write = vi.fn(async (png: Promise<Blob>) => void (await png));
    await expect(copyPicture('/w/scan.tiff', new Image(), write)).resolves.toBe(true);
    expect(write).toHaveBeenCalledOnce();
    expect(drawn).toHaveBeenCalledOnce();
  });

  it('copies a picture too large for a canvas smaller, and whole', async () => {
    electron.copyImageFile.mockResolvedValue(false);
    const scan = new Image();
    Object.defineProperties(scan, {
      naturalWidth: { value: 60_000 },
      naturalHeight: { value: 30_000 },
    });
    const write = vi.fn(async (png: Promise<Blob>) => void (await png));
    await expect(copyPicture('/w/scan.tiff', scan, write)).resolves.toBe(true);
    expect(drawn).toHaveBeenLastCalledWith(scan, 0, 0, 8192, 4096);
  });

  it('says no when there is nothing to copy', async () => {
    electron.copyImageFile.mockResolvedValue(false);
    const write = vi.fn(async () => undefined);
    await expect(copyPicture('/w/scan.tiff', null, write)).resolves.toBe(false);
    await expect(
      copyPicture('/w/scan.tiff', new Image(), () => Promise.reject(new Error('no')))
    ).resolves.toBe(false);
    expect(write).not.toHaveBeenCalled();
  });

  it('sends a photograph as a JPEG when its PNG is too large to attach', async () => {
    dataUrl = `data:image/png;base64,${'A'.repeat(4 * 1024 * 1024)}`;
    await expect(askAboutPicture(new Image(), source)).resolves.toBe(true);
    expect(electron.saveDataUrlToTemp).toHaveBeenCalledWith(
      'data:image/jpeg;base64,BBBB',
      expect.any(String)
    );
  });

  it('attaches nothing when the picture could not be saved', async () => {
    electron.saveDataUrlToTemp.mockResolvedValue({ id: 'p', error: 'full' } as never);
    const attached = vi.fn();
    onArtifactAnnotation('s', attached);
    await expect(askAboutPicture(new Image(), source)).resolves.toBe(false);
    expect(attached).not.toHaveBeenCalled();
  });
});
