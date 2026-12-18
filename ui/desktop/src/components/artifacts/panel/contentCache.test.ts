import { beforeEach, describe, expect, it } from 'vitest';
import {
  CONTENT_CACHE_BYTES,
  CONTENT_CACHE_ENTRIES,
  cachedContent,
  contentBytes,
  forgetContent,
  keepContent,
  loadedKindOf,
  resetContentCacheForTests,
  touchContent,
} from './contentCache';
import type { PreviewState } from './previewState';

const text = (body: string): PreviewState => ({
  kind: 'file',
  preview: {
    kind: 'text',
    title: 'a.txt',
    path: '/a.txt',
    mimeType: 'text/plain',
    text: body,
    size: body.length,
    found: true,
  },
});
const pdf = (bytes: number): PreviewState => ({
  kind: 'file',
  preview: {
    kind: 'document',
    format: 'pdf',
    title: 'a.pdf',
    path: '/a.pdf',
    mimeType: 'application/pdf',
    data: new ArrayBuffer(bytes),
    size: bytes,
    found: true,
  },
});

beforeEach(resetContentCacheForTests);

describe('what the panel has read', () => {
  it(`keeps ${CONTENT_CACHE_ENTRIES} entries, the least recently shown leaving first`, () => {
    for (let each = 0; each < CONTENT_CACHE_ENTRIES; each += 1) keepContent(`e-${each}`, text('x'));
    touchContent('e-0');
    keepContent('e-new', text('x'));
    expect(cachedContent('e-0')).toBeDefined();
    expect(cachedContent('e-1')).toBeUndefined();
    expect(cachedContent('e-2')).toBeDefined();
    expect(cachedContent('e-new')).toBeDefined();
  });

  it('keeps 64 MB in all', () => {
    const third = Math.floor(CONTENT_CACHE_BYTES / 3);
    for (const id of ['e-1', 'e-2', 'e-3']) keepContent(id, pdf(third));
    expect(cachedContent('e-1')).toBeDefined();
    keepContent('e-4', pdf(third));
    expect(cachedContent('e-1')).toBeUndefined();
    expect(cachedContent('e-4')).toBeDefined();
    // The same entry read again is counted once.
    keepContent('e-4', pdf(third));
    expect(cachedContent('e-2')).toBeDefined();
  });

  it('does not keep what is larger than the cache, and does not empty it for that', () => {
    keepContent('e-1', text('x'));
    keepContent('e-2', {
      kind: 'file',
      preview: {
        kind: 'document',
        format: 'pdf',
        title: 'big.pdf',
        path: '/big.pdf',
        mimeType: 'application/pdf',
        data: { byteLength: CONTENT_CACHE_BYTES + 1 } as ArrayBuffer,
        size: CONTENT_CACHE_BYTES + 1,
        found: true,
      },
    });
    expect(cachedContent('e-2')).toBeUndefined();
    expect(cachedContent('e-1')).toBeDefined();
    expect(loadedKindOf('e-2')).toBe('document');
  });

  it('counts the prepared page and the text beside a document', () => {
    expect(contentBytes(text('abcd'))).toBe(8);
    expect(contentBytes({ kind: 'html', html: 'ab' })).toBe(4);
    expect(contentBytes({ kind: 'decisions' })).toBe(0);
  });

  it('never keeps a wait, and forgets a closed tab with its glyph', () => {
    keepContent('e-1', { kind: 'loading' });
    expect(cachedContent('e-1')).toBeUndefined();
    keepContent('e-1', text('x'));
    expect(loadedKindOf('e-1')).toBe('text');
    forgetContent('e-1');
    expect(cachedContent('e-1')).toBeUndefined();
    expect(loadedKindOf('e-1')).toBeUndefined();
  });

  it('keeps a tab’s glyph after its content has left', () => {
    keepContent('e-0', pdf(10));
    for (let each = 1; each <= CONTENT_CACHE_ENTRIES; each += 1) {
      keepContent(`e-${each}`, text('x'));
    }
    expect(cachedContent('e-0')).toBeUndefined();
    expect(loadedKindOf('e-0')).toBe('document');
  });
});
