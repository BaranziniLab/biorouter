import type { ArtifactFilePreview } from '../artifactTypes';
import type { PreviewState } from './previewState';

/**
 * What the panel has read, outside React (panel.md 14.6): returning to a tab, a chat or a closed
 * panel draws at once, and the file is read again behind what is on screen. By entry id, the least
 * recently shown leaving first. Memory only, never saved; an entry no tab holds is forgotten.
 */

export const CONTENT_CACHE_ENTRIES = 12;
export const CONTENT_CACHE_BYTES = 64 * 1024 * 1024;

const kept = new Map<string, { state: PreviewState; bytes: number }>();
/** The kind each entry last loaded as. It outlives the content, so a tab keeps its glyph. */
const kinds = new Map<string, ArtifactFilePreview['kind']>();
let total = 0;

/** Roughly what a state holds in memory. A string is two bytes a character. */
export function contentBytes(state: PreviewState): number {
  if (state.kind === 'html') return state.html.length * 2;
  if (state.kind !== 'file') return 0;
  const file = state.preview;
  switch (file.kind) {
    case 'text':
    case 'html':
      return (file.text.length + (file.preparedHtml?.length ?? 0)) * 2;
    case 'image':
      return (file.bytes?.byteLength ?? 0) + (file.dataUrl?.length ?? 0) * 2;
    case 'document':
      return file.data.byteLength + (file.extractedText?.length ?? 0) * 2;
    case 'directory':
    case 'gitDirectory':
      return file.entries.length * 400;
    default:
      return 0;
  }
}

function drop(entryId: string): void {
  const held = kept.get(entryId);
  if (!held) return;
  kept.delete(entryId);
  total -= held.bytes;
}

/** Keeps what an entry shows now, and makes it the most recently shown. */
export function keepContent(entryId: string, state: PreviewState): void {
  if (state.kind === 'loading') return;
  drop(entryId);
  if (state.kind === 'file') kinds.set(entryId, state.preview.kind);
  const bytes = contentBytes(state);
  // Larger than the whole cache: it is drawn, and read again next time.
  if (bytes > CONTENT_CACHE_BYTES) return;
  kept.set(entryId, { state, bytes });
  total += bytes;
  for (const oldest of kept.keys()) {
    if (kept.size <= CONTENT_CACHE_ENTRIES && total <= CONTENT_CACHE_BYTES) break;
    if (oldest !== entryId) drop(oldest);
  }
}

/** What an entry last showed, without counting as showing it. */
export function cachedContent(entryId: string): PreviewState | undefined {
  return kept.get(entryId)?.state;
}

/** The entry is on screen again. */
export function touchContent(entryId: string): void {
  const held = kept.get(entryId);
  if (!held) return;
  kept.delete(entryId);
  kept.set(entryId, held);
}

export function forgetContent(entryId: string): void {
  drop(entryId);
  kinds.delete(entryId);
}

/**
 * The kind an entry last loaded as, for its tab's glyph: a path cannot say whether it names a
 * folder, a repository or a picture. Undefined until it has been read.
 */
export function loadedKindOf(entryId: string): ArtifactFilePreview['kind'] | undefined {
  return kinds.get(entryId);
}

/** Tests only. */
export function resetContentCacheForTests(): void {
  kept.clear();
  kinds.clear();
  total = 0;
}
