import { normalizeFolder, tildePath } from '../../../utils/folderPath';
import { iconForArtifact } from '../artifactIdentity';
import type { ArtifactEntryKind, ArtifactIndex } from '../artifactIndex';
import { folderContains, parentFolder, sameFolderPath } from '../files/treeFit';
import { shortAddress } from './locationText';
import type { PanelPlace } from './panelTypes';
import { placeFromArtifact, placeKey } from './placeFromArtifact';

/** Something from the chat that the start page offers (panel.md 10). */
export interface ChatPlace {
  key: string;
  place: PanelPlace;
  title: string;
  /** Its folder, its address, or what it is. */
  detail: string;
  /** The glyph its tab will draw. */
  icon: ReturnType<typeof iconForArtifact>;
  /** The turn it is from. */
  at: number;
}

/** The most the start page offers. */
export const CHAT_PLACES_MAX = 500;

const KIND_WORDS: Partial<Record<ArtifactEntryKind, string>> = {
  figure: 'Figure',
  report: 'Report',
  custom: 'View',
  view: 'View',
  app: 'Application',
};

/** A file's folder as the list writes it: from the working folder down, else from `~`. */
function folderOf(path: string, workingDir?: string | null, home?: string | null): string {
  const folder = parentFolder(path);
  if (workingDir && folderContains(workingDir, folder)) {
    if (sameFolderPath(workingDir, folder)) return '';
    return folder.slice(normalizeFolder(workingDir).length).replace(/^[\\/]+/, '');
  }
  return tildePath(folder, home);
}

/**
 * What the chat made, wrote or linked to, newest first, each thing once. `isMissing` drops a file
 * the assistant only named that is not there.
 */
export function chatPlaces(
  index: ArtifactIndex,
  how: {
    workingDir?: string | null;
    home?: string | null;
    isMissing?: (path: string) => boolean;
  } = {}
): ChatPlace[] {
  const places: ChatPlace[] = [];
  const seen = new Set<string>();
  for (const entry of index.entries) {
    if (places.length >= CHAT_PLACES_MAX) break;
    const source = entry.source();
    if (!source) continue;
    const place = placeFromArtifact(source);
    if (place.kind === 'start' || place.kind === 'decisions') continue;
    if (place.kind === 'file' && entry.mentionedOnly && how.isMissing?.(place.path)) continue;
    const key = placeKey(place);
    if (seen.has(key)) continue;
    seen.add(key);

    let title = entry.title;
    let detail = KIND_WORDS[entry.kind] ?? '';
    if (place.kind === 'file') {
      detail = folderOf(place.path, how.workingDir, how.home);
    } else if (place.kind === 'web') {
      const address = shortAddress(place.url);
      const named = title && !address.startsWith(title) && title !== place.url;
      detail = named ? address : '';
      if (!named) title = address;
    }
    places.push({
      key,
      // The person's click on the row opens the page: nothing waits behind "Open here".
      place: place.kind === 'web' ? { ...place, origin: 'person' } : place,
      title,
      detail,
      icon: iconForArtifact(source),
      at: entry.turn,
    });
  }
  return places;
}

/** The places every word of `typed` is in, by title and detail. */
export function filterPlaces<T extends { title: string; detail: string }>(
  places: readonly T[],
  typed: string
): T[] {
  const words = typed.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...places];
  return places.filter((place) => {
    const text = `${place.title} ${place.detail}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}
