import fsSync from 'node:fs';
import path from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import {
  MAX_REGION_PIXELS,
  captureValidatedRegion,
  copyImageFileToClipboard,
  copyRegionToClipboard,
  validateRegion,
  type RegionImage,
  type RegionRect,
} from './regionCapture';

/** A stand-in for a NativeImage: no Electron, no clipboard. */
class FakeImage implements RegionImage {
  constructor(
    readonly width: number,
    readonly height: number
  ) {}
  isEmpty() {
    return this.width === 0 || this.height === 0;
  }
  getSize() {
    return { width: this.width, height: this.height };
  }
}

function fakeWindow(bounds = { width: 1200, height: 800 }, empty = false) {
  const capturePage = vi.fn(async (rect: RegionRect) =>
    empty ? new FakeImage(0, 0) : new FakeImage(rect.width, rect.height)
  );
  return { window: { getContentBounds: () => bounds, webContents: { capturePage } }, capturePage };
}

describe('validateRegion', () => {
  const bounds = { width: 1200, height: 800 };

  it('rounds a rectangle inside the window to whole pixels', () => {
    expect(validateRegion({ x: 10.4, y: 20.6, width: 99.5, height: 50.2 }, bounds)).toEqual({
      x: 10,
      y: 21,
      width: 100,
      height: 50,
    });
  });

  it.each([
    ['not an object', null],
    ['a missing side', { x: 0, y: 0, width: 10 }],
    ['text for a number', { x: '0', y: 0, width: 10, height: 10 }],
    ['an infinite side', { x: 0, y: 0, width: Infinity, height: 10 }],
    ['no width', { x: 0, y: 0, width: 0, height: 10 }],
    ['a negative origin', { x: -1, y: 0, width: 10, height: 10 }],
    ['past the right edge', { x: 1195, y: 0, width: 10, height: 10 }],
    ['past the bottom edge', { x: 0, y: 795, width: 10, height: 10 }],
    ['a side over 8192', { x: 0, y: 0, width: 8193, height: 1 }],
  ])('refuses %s', (_label, payload) => {
    expect(validateRegion(payload, bounds)).toBeNull();
  });

  it('refuses more pixels than one grab may take, even inside a huge window', () => {
    const huge = { width: 8192, height: 8192 };
    expect(MAX_REGION_PIXELS).toBeLessThan(8192 * 8192);
    expect(validateRegion({ x: 0, y: 0, width: 8192, height: 8192 }, huge)).toBeNull();
    expect(validateRegion({ x: 0, y: 0, width: 4000, height: 4000 }, huge)).not.toBeNull();
  });

  it('keeps the rectangle inside the containment the caller named', () => {
    const containment = { x: 100, y: 100, width: 200, height: 200 };
    expect(
      validateRegion({ x: 110, y: 110, width: 50, height: 50, containment }, bounds)
    ).not.toBeNull();
    expect(
      validateRegion({ x: 90, y: 110, width: 50, height: 50, containment }, bounds)
    ).toBeNull();
    expect(
      validateRegion({ x: 110, y: 110, width: 250, height: 50, containment }, bounds)
    ).toBeNull();
    expect(
      validateRegion(
        { x: 110, y: 110, width: 50, height: 50, containment: { ...containment, width: 0 } },
        bounds
      )
    ).toBeNull();
    expect(
      validateRegion({ x: 110, y: 110, width: 50, height: 50, containment: 'panel' }, bounds)
    ).toBeNull();
  });
});

describe('captureValidatedRegion', () => {
  it('grabs exactly the checked rectangle', async () => {
    const { window, capturePage } = fakeWindow();
    const image = await captureValidatedRegion(window, { x: 1, y: 2, width: 3, height: 4 });
    expect(capturePage).toHaveBeenCalledWith({ x: 1, y: 2, width: 3, height: 4 });
    expect(image?.getSize()).toEqual({ width: 3, height: 4 });
  });

  it('never grabs a refused rectangle', async () => {
    const { window, capturePage } = fakeWindow();
    expect(await captureValidatedRegion(window, { x: 0, y: 0, width: 5000, height: 5 })).toBeNull();
    expect(capturePage).not.toHaveBeenCalled();
  });

  it('answers null for the empty image a hidden view gives', async () => {
    const { window } = fakeWindow(undefined, true);
    expect(await captureValidatedRegion(window, { x: 0, y: 0, width: 5, height: 5 })).toBeNull();
  });
});

describe('copy to the clipboard (injected writer, never the real clipboard)', () => {
  it('writes the grabbed picture once', async () => {
    const { window } = fakeWindow();
    const writeImage = vi.fn();
    expect(
      await copyRegionToClipboard(window, { x: 0, y: 0, width: 40, height: 30 }, writeImage)
    ).toBe(true);
    expect(writeImage).toHaveBeenCalledTimes(1);
    expect(writeImage.mock.calls[0][0].getSize()).toEqual({ width: 40, height: 30 });
  });

  it('writes nothing for a refused rectangle, an empty grab or a failed grab', async () => {
    const writeImage = vi.fn();
    expect(
      await copyRegionToClipboard(
        fakeWindow().window,
        { x: -5, y: 0, width: 1, height: 1 },
        writeImage
      )
    ).toBe(false);
    expect(
      await copyRegionToClipboard(
        fakeWindow(undefined, true).window,
        { x: 0, y: 0, width: 1, height: 1 },
        writeImage
      )
    ).toBe(false);
    const failing = {
      getContentBounds: () => ({ width: 100, height: 100 }),
      webContents: {
        capturePage: async (): Promise<FakeImage> => {
          throw new Error('gone');
        },
      },
    };
    expect(
      await copyRegionToClipboard(failing, { x: 0, y: 0, width: 1, height: 1 }, writeImage)
    ).toBe(false);
    expect(writeImage).not.toHaveBeenCalled();
  });

  it('copies an image file the platform decodes', async () => {
    const writeImage = vi.fn();
    const readBounded = vi.fn(async () => Buffer.from([1, 2, 3]));
    const ok = await copyImageFileToClipboard('/x/figure.png', 1024, {
      readBounded,
      createImage: () => new FakeImage(10, 10),
      writeImage,
    });
    expect(ok).toBe(true);
    expect(readBounded).toHaveBeenCalledWith('/x/figure.png', 1024);
    expect(writeImage).toHaveBeenCalledTimes(1);
  });

  it('answers false for a file too large, unreadable, empty or not an image', async () => {
    const writeImage = vi.fn();
    const image = () => new FakeImage(10, 10);
    expect(
      await copyImageFileToClipboard('/x/a.png', 10, {
        readBounded: async () => null,
        createImage: image,
        writeImage,
      })
    ).toBe(false);
    expect(
      await copyImageFileToClipboard('/x/a.png', 10, {
        readBounded: async () => {
          throw new Error('EACCES');
        },
        createImage: image,
        writeImage,
      })
    ).toBe(false);
    expect(
      await copyImageFileToClipboard('/x/a.png', 10, {
        readBounded: async () => Buffer.alloc(0),
        createImage: image,
        writeImage,
      })
    ).toBe(false);
    expect(
      await copyImageFileToClipboard('/x/a.txt', 10, {
        readBounded: async () => Buffer.from('text'),
        createImage: () => new FakeImage(0, 0),
        writeImage,
      })
    ).toBe(false);
    expect(writeImage).not.toHaveBeenCalled();
  });
});

describe('main.ts uses one capture for the file and the clipboard (source)', () => {
  const main = fsSync.readFileSync(path.join(__dirname, '..', 'main.ts'), 'utf8');

  function handler(channel: string): string {
    const start =
      main.indexOf(`ipcMain.handle(\n  '${channel}'`) > -1
        ? main.indexOf(`ipcMain.handle(\n  '${channel}'`)
        : main.indexOf(`ipcMain.handle('${channel}'`);
    expect(start, channel).toBeGreaterThan(-1);
    const next = main.indexOf('ipcMain.', start + 1);
    return main.slice(start, next === -1 ? undefined : next);
  }

  it('capture-region and copy-region share the checks and the grab', () => {
    expect(handler('capture-region')).toContain('captureValidatedRegion(window, payload)');
    expect(handler('capture-region')).not.toContain('capturePage');
    expect(handler('copy-region')).toContain('copyRegionToClipboard(window, payload');
  });

  it('copy-image-file reads at most the preview limit, through the panel’s read rule', () => {
    const copy = handler('copy-image-file');
    expect(copy).toContain('isPanelReadable(');
    expect(copy).toContain('ARTIFACT_PREVIEW_MAX_BYTES');
    expect(copy.indexOf('isPanelReadable(')).toBeLessThan(copy.indexOf('copyImageFileToClipboard'));
  });

  it('writes no file for a copy', () => {
    for (const channel of ['copy-region', 'copy-image-file']) {
      expect(handler(channel)).not.toMatch(/writeFile|ensureTempDirExists|ensureAgentCaptureDir/);
    }
  });
});
