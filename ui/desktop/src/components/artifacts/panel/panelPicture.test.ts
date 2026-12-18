import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ArtifactFilePreview } from '../artifactTypes';
import { resetRememberedArtifacts, type ArtifactIndexLike } from './artifactBodies';
import {
  panelCopyDoc,
  panelPicture,
  resetPanelCopiesForTests,
  sheetName,
  type PictureHow,
} from './panelPicture';
import type { PanelPlace } from './panelTypes';

/**
 * What can be decided without drawing. The pictures themselves, the sheets and the Word pages are
 * made in a real Chromium in panelPicture.browser.test.ts: jsdom has no canvas.
 */

const prepareArtifactHtml = vi.fn(async ({ html }: { html: string }) => ({ html }));

beforeEach(() => {
  prepareArtifactHtml.mockClear();
  Object.assign(window, { electron: { prepareArtifactHtml } });
  resetPanelCopiesForTests();
  resetRememberedArtifacts();
  document.documentElement.className = '';
});

const at = (path: string): PanelPlace => ({ kind: 'file', path });
const shown = (preview: object): PictureHow => ({
  state: {
    kind: 'file',
    preview: { title: 'a', path: '/w/a', size: 1, found: true, ...preview } as ArtifactFilePreview,
  },
});
const html = (text: string, revision = 'rev-1') =>
  shown({ kind: 'html', mimeType: 'text/html', text, revision });

describe('a picture made from the file', () => {
  it('is the PNG itself when it is small enough', async () => {
    const png = new Uint8Array(33);
    png.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    new DataView(png.buffer).setUint32(16, 800);
    new DataView(png.buffer).setUint32(20, 600);
    const dataUrl = `data:image/png;base64,${btoa(String.fromCharCode(...png))}`;
    const picture = await panelPicture(
      at('/w/a.png'),
      {},
      shown({ kind: 'image', mimeType: 'image/png', dataUrl })
    );
    expect(picture && Array.from(picture)).toEqual(Array.from(png));
  });

  it('is none for what is drawn by the app, and for a place that is no file', async () => {
    expect(
      await panelPicture(at('/w/a.md'), {}, shown({ kind: 'text', mimeType: 'x', text: 'a' }))
    ).toBeNull();
    expect(await panelPicture(at('/w/a.html'), {}, html('<p>a</p>'))).toBeNull();
    expect(await panelPicture({ kind: 'start' }, {})).toBeNull();
    expect(
      await panelPicture({ kind: 'web', url: 'https://x.test', origin: 'person' }, {})
    ).toBeNull();
  });
});

describe('a private copy of a page', () => {
  it('is the document the panel draws, with the file’s version', async () => {
    const doc = await panelCopyDoc(at('/w/a.html'), {}, html('<p>A report</p>'));
    expect(doc).toMatchObject({ revision: 'rev-1', width: 900, height: 900 });
    expect(doc?.html).toContain('A report');
    expect(doc?.html).toContain('Content-Security-Policy');
    expect(doc?.html).toContain('__BR_VIZ_HOST_PLACE__');
  });

  it('is built once for a version, and again for a new one', async () => {
    const first = await panelCopyDoc(at('/w/a.html'), {}, html('<p>one</p>'));
    expect(await panelCopyDoc(at('/w/a.html'), {}, html('<p>one</p>'))).toBe(first);
    expect(prepareArtifactHtml).toHaveBeenCalledTimes(1);
    const next = await panelCopyDoc(at('/w/a.html'), {}, html('<p>two</p>', 'rev-2'));
    expect(next?.revision).toBe('rev-2');
    expect(next?.html).toContain('two');
  });

  it('follows the theme, which is not a new version of the content', async () => {
    const light = await panelCopyDoc(at('/w/a.html'), {}, html('<p>one</p>'));
    document.documentElement.className = 'dark';
    const dark = await panelCopyDoc(at('/w/a.html'), {}, html('<p>one</p>'));
    expect(dark?.revision).toBe(light?.revision);
    expect(dark?.html).not.toBe(light?.html);
  });

  it('never takes the copy of another file with the same version name', async () => {
    const one = await panelCopyDoc(at('/w/a.html'), {}, html('<p>one</p>'));
    const other = await panelCopyDoc(at('/w/b.html'), {}, html('<p>other</p>'));
    expect(one?.html).toContain('one');
    expect(other?.html).toContain('other');
  });

  it('is made of a figure the chat has, and of none that is gone', async () => {
    const source = { kind: 'html', title: 'Dose', html: '<p>Dose</p>' } as const;
    const index: ArtifactIndexLike = {
      current: (key) => (key === 'fig:a' ? { source: () => source } : undefined),
    };
    const place = { kind: 'artifact', key: 'fig:a' } as const;
    const doc = await panelCopyDoc(place, {}, { index });
    expect(doc?.html).toContain('Dose');
    expect(doc?.revision).toBeTruthy();
    expect(await panelCopyDoc({ kind: 'artifact', key: 'fig:gone' }, {}, { index })).toBeNull();
  });

  it('is not made of a page larger than main takes', async () => {
    const heavy = `<p>${'漢'.repeat(6 * 1024 * 1024)}</p>`;
    expect(await panelCopyDoc(at('/w/a.html'), {}, html(heavy))).toBeNull();
  });

  it('is none for what the app draws itself', async () => {
    const slides = { kind: 'document', format: 'pptx', mimeType: 'x', data: new ArrayBuffer(1) };
    expect(await panelCopyDoc(at('/w/a.pptx'), {}, shown(slides))).toBeNull();
    expect(
      await panelCopyDoc(at('/w/a.py'), {}, shown({ kind: 'text', mimeType: 'x', text: 'a' }))
    ).toBeNull();
    expect(await panelCopyDoc({ kind: 'start' }, {})).toBeNull();
  });
});

it('a sheet with no name of its own is named by its place', () => {
  expect(sheetName(['Counts', ' '], 0)).toBe('Counts');
  expect(sheetName(['Counts', ' '], 1)).toBe('Sheet 2');
  expect(sheetName(null, 2)).toBe('Sheet 3');
});
