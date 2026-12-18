import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  canSavePictures,
  drawnForPaper,
  pictureFileName,
  pngAt300Dpi,
  savePicture,
  writePicture,
} from './figureFile';
import { FIGURE_FILE_WAIT_MS } from './frameMessages';

const PNG =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

beforeEach(() => {
  URL.createObjectURL = vi.fn(() => 'blob:figure');
  URL.revokeObjectURL = vi.fn();
});
afterEach(() => {
  document.body.innerHTML = '';
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('the name of a saved figure', () => {
  it('is its title, without what a file system refuses', () => {
    expect(pictureFileName('Dose by arm', 'svg')).toBe('Dose by arm.svg');
    expect(pictureFileName('a/b\\c: d*e?"<f>|\u202eg', 'png')).toBe('a b c d e f g.png');
    expect(pictureFileName(' ..hidden.. ', 'png')).toBe('hidden.png');
    expect(pictureFileName('///', 'svg')).toBe('Figure.svg');
    expect(pictureFileName('x'.repeat(400), 'png')).toHaveLength(124);
  });
});

describe('a picture for print', () => {
  it('says 300 dots per inch right after the header, with its own check', async () => {
    const before = Uint8Array.from(atob(PNG), (c) => c.charCodeAt(0));
    const blob = pngAt300Dpi(`data:image/png;base64,${PNG}`);
    const after = await bytesOf(blob);
    expect(after).toHaveLength(before.length + 21);
    const read = new DataView(after.buffer);
    expect(String.fromCharCode(...after.slice(37, 41))).toBe('pHYs');
    expect([read.getUint32(33), read.getUint32(41), read.getUint32(45), read.getUint8(49)]).toEqual(
      [9, 11_811, 11_811, 1]
    );
    // The check of these 13 bytes by the PNG rule (ISO 3309), worked out apart from the code.
    expect(read.getUint32(50)).toBe(crc32(after.slice(37, 50)));
    expect([...after.slice(0, 33)]).toEqual([...before.slice(0, 33)]);
    expect([...after.slice(54)]).toEqual([...before.slice(33)]);
  });

  it('is asked of a frame nobody sees, and given up after eight seconds', async () => {
    const result = drawnForPaper({
      artifactKey: 'fig:a',
      html: '<!doctype html><p>plot</p>',
      family: 'parchment',
      quick: ['larger'],
      kind: 'svg',
    });
    await vi.waitFor(() => expect(document.querySelector('iframe')).not.toBeNull());
    const frame = document.querySelector('iframe')!;
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts allow-downloads');
    expect(frame.getAttribute('aria-hidden')).toBe('true');
    expect(frame.tabIndex).toBe(-1);
    expect(frame.style.opacity).toBe('0');
    expect(frame.srcdoc).toContain('__BR_VIZ_HOST_THEME__');
    // The picture has the looks the person picked under the figure.
    expect(frame.srcdoc).toContain('window.__BR_VIZ_HOST_LOOK__=["larger"];');
    vi.spyOn(window, 'clearTimeout');
    await expect(
      Promise.race([
        result,
        new Promise((resolve) => setTimeout(() => resolve('late'), FIGURE_FILE_WAIT_MS + 1500)),
      ])
    ).resolves.toBeNull();
    expect(document.querySelector('iframe')).toBeNull();
  }, 15_000);
});

describe('a picture of what is on screen', () => {
  const body = () => {
    const element = document.createElement('div');
    element.getBoundingClientRect = () =>
      ({ left: 10, top: 10, right: 310, bottom: 210, width: 300, height: 200 }) as DOMRect;
    document.body.append(element);
    return element;
  };

  it('is written under the figure’s name, and the temporary file is gone', async () => {
    const deleteTempFile = vi.fn();
    window.electron = {
      captureRegion: vi.fn(async () => ({ path: '/tmp/shot.png' })),
      readTempImageAsBase64: vi.fn(async () => ({ data: PNG, mimeType: 'image/png' })),
      deleteTempFile,
    } as unknown as typeof window.electron;
    const names: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (
      this: HTMLAnchorElement
    ) {
      names.push(this.download);
    });
    expect(canSavePictures()).toBe(true);
    await expect(savePicture(body(), 'Desks: north')).resolves.toBe(true);
    expect(window.electron.captureRegion).toHaveBeenCalledWith({
      x: 10,
      y: 10,
      width: 300,
      height: 200,
      label: 'figure',
    });
    expect(names).toEqual(['Desks north.png']);
    expect(deleteTempFile).toHaveBeenCalledWith('/tmp/shot.png');
    expect(document.querySelector('a')).toBeNull();
  });

  it('cannot be had in a browser, and says so', async () => {
    window.electron = {} as typeof window.electron;
    expect(canSavePictures()).toBe(false);
    await expect(savePicture(body(), 'Desks')).resolves.toBe(false);
  });

  it('lets go of the file after the download took it', () => {
    vi.useFakeTimers();
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    writePicture(new Blob(['x']), 'a.svg');
    expect(URL.revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(10_000);
    expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:figure');
  });
});

const bytesOf = (blob: Blob) =>
  new Promise<Uint8Array>((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer));
    reader.readAsArrayBuffer(blob);
  });

function crc32(bytes: Uint8Array) {
  const table = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? (c >>> 1) ^ 0xedb88320 : c >>> 1;
    return c >>> 0;
  });
  return (
    (bytes.reduce((crc, byte) => (crc >>> 8) ^ table[(crc ^ byte) & 255], 0xffffffff) ^ -1) >>> 0
  );
}
