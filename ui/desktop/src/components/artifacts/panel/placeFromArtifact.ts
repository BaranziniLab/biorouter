import { artifactKey, fileKey, hostTitle } from '../artifactIdentity';
import type { ArtifactSource } from '../artifactTypes';
import { resolveArtifact } from './artifactBodies';
import type { PanelPlace } from './panelTypes';

/**
 * Between what the transcript hands the panel (`ArtifactSource`) and what a tab holds (`PanelPlace`),
 * panel.md 2.1. The transcript chain keeps its sources; the store keeps places.
 */

/**
 * The place a transcript source opens. A link the person clicked is a page they opened; every
 * other address from a transcript is a link that waits for "Open here". A `viewId` or
 * `openedBy: 'agent'` on a source is ignored: only `web/pageEvents.ts`, which builds its place
 * itself, can name a page that exists.
 */
export function placeFromArtifact(source: ArtifactSource): PanelPlace {
  switch (source.kind) {
    case 'file':
      return {
        kind: 'file',
        path: source.path,
        ...(source.line !== undefined ? { line: source.line } : {}),
        ...(source.mentionedOnly ? { mentionedOnly: true as const } : {}),
      };
    case 'externalUrl':
      return {
        kind: 'web',
        url: source.url,
        origin: source.openedBy === 'click' ? 'person' : 'link',
      };
    case 'decisions':
      return { kind: 'decisions', sessionId: source.sessionId, filter: source.filter };
    case 'html':
    case 'view':
    case 'mcpResource':
      return { kind: 'artifact', key: artifactKey(source) };
  }
}

/** The title a tab shows for a source. */
export function titleFromArtifact(source: ArtifactSource): string {
  if (source.title) return source.title;
  if (source.kind === 'externalUrl') return hostTitle(source.url);
  if (source.kind === 'file') return baseName(source.path);
  return '';
}

export function baseName(path: string): string {
  const trimmed = path.replace(/[/\\]+$/, '');
  const cut = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  return (cut >= 0 ? trimmed.slice(cut + 1) : trimmed) || path;
}

/**
 * The source a place draws as, for the parts of the panel that still read sources in step 2. A
 * `web` place with a page gives that page and its owner's glyph. An artifact is found by its key
 * (`artifactBodies.ts`): null while nothing holds it. A start page has no source.
 */
export function artifactFromPlace(
  place: PanelPlace,
  title = '',
  openedAt?: number
): ArtifactSource | null {
  switch (place.kind) {
    case 'start':
      return null;
    case 'file':
      return {
        kind: 'file',
        title: title || baseName(place.path),
        path: place.path,
        ...(place.line !== undefined ? { line: place.line } : {}),
        ...(place.mentionedOnly ? { mentionedOnly: true } : {}),
      };
    case 'web':
      return {
        kind: 'externalUrl',
        title: title || hostTitle(place.url),
        url: place.url,
        ...(place.viewId
          ? { viewId: place.viewId, openedBy: place.origin === 'agent' ? 'agent' : 'click' }
          : place.origin === 'person'
            ? { openedBy: 'click' as const }
            : {}),
        ...(openedAt !== undefined ? { openedAt } : {}),
      };
    case 'artifact':
      return resolveArtifact(null, place.key);
    case 'decisions':
      return {
        kind: 'decisions',
        title,
        sessionId: place.sessionId,
        filter: place.filter,
        openedAt: openedAt ?? 0,
      };
  }
}

/**
 * Whether two places are the same thing to show (3.5): a file by its path whatever the line, a
 * page by its page or address, an artifact by its key, the decisions by their chat.
 */
export function placeKey(place: PanelPlace): string {
  switch (place.kind) {
    case 'start':
      return 'start';
    case 'file':
      return fileKey(place.path);
    case 'web':
      return `web:${place.viewId ?? place.url}`;
    case 'artifact':
      return place.key;
    case 'decisions':
      return `decisions:${place.sessionId}`;
  }
}
