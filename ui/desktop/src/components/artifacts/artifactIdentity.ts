import { isImageExtension } from '../../utils/imageFormats';
import {
  ChartColumn,
  Code,
  Compass,
  File,
  FileText,
  Folder,
  GitBranch,
  Globe,
  Image,
} from '../icons/app-icons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { artifactCardKind } from '../MCPUIResourceRenderer';
import { isCodePath } from './artifactCodePath';
import type { ArtifactFilePreview, ArtifactSource } from './artifactTypes';
import { extensionFromPath } from './artifactUtils';

export function hostTitle(url: string): string {
  try {
    return new URL(url).hostname || url;
  } catch {
    return url;
  }
}

/** Which artifact a source is: two sources with one key are one tab. */
export function artifactKey(artifact: ArtifactSource): string {
  // A source the chat's artifact index made carries its key, which wins (artifacts.md 4.1).
  if ('key' in artifact && typeof artifact.key === 'string' && artifact.key) return artifact.key;
  if (artifact.kind === 'file') return `file:${artifact.path}`;
  // A tab a page opened is its own tab even when another tab shows the same address.
  if (artifact.kind === 'externalUrl' && artifact.viewId) return `view:${artifact.viewId}`;
  if (artifact.kind === 'externalUrl') return `url:${artifact.url}`;
  if (artifact.kind === 'html') {
    return `html:${artifact.title}:${artifact.html.length}:${artifact.html.slice(0, 80)}`;
  }
  // One decision history tab per chat: another filter re-filters it.
  if (artifact.kind === 'decisions') return `decisions:${artifact.sessionId}`;
  if (artifact.kind === 'view') return artifact.key;
  const resource = artifact.resource as {
    uri?: string;
    mimeType?: string;
    text?: string;
    blob?: string;
  };
  return `resource:${resource.uri ?? ''}:${resource.mimeType ?? ''}:${resource.text?.length ?? 0}:${resource.blob?.length ?? 0}`;
}

export function artifactHoverTitle(artifact: ArtifactSource) {
  if (artifact.kind === 'file') return artifact.path;
  if (artifact.kind === 'externalUrl') return artifact.url;
  if (artifact.kind === 'mcpResource') return artifact.resource.uri;
  return artifact.title;
}

/**
 * The glyph a preview tab draws (spec 3.3 and 3.8: a glyph stands for the content,
 * the same way everywhere).
 *
 * A file source is only a path, and a path cannot say whether it names a folder, so
 * `loadedKind` (what the panel last loaded for the tab) outranks the name and the
 * name decides only until a preview has landed. Code is whatever the code view
 * highlights as code (`isCodePath`), not a second list of extensions.
 */
export function iconForArtifact(
  artifact: ArtifactSource | null,
  loadedKind?: ArtifactFilePreview['kind']
) {
  if (!artifact) return File;
  // BB-15: the agent mark. A tab the agent opened wears the Biorouter Browser's own glyph, so the
  // person can tell its tabs from their own at a glance.
  if (artifact.kind === 'externalUrl' && artifact.openedBy === 'agent') return Compass;
  if (artifact.kind === 'externalUrl') return Globe;
  // The decision-model mark the summary's Decisions section draws.
  if (artifact.kind === 'decisions') return ENTITY_ICONS.decision;
  if (artifact.kind === 'file') {
    switch (loadedKind) {
      case 'gitDirectory':
        // The branch is what a repository adds to a folder, and the glyph the
        // preview's own bar and empty state draw for one.
        return GitBranch;
      case 'directory':
        return Folder;
      case 'image':
        return Image;
      case 'html':
        return Globe;
      case 'document':
        return FileText;
      case 'binary':
        // The glyph the panel draws for a file it declines to show.
        return File;
      default:
        // `text`, `error`, or nothing loaded yet: the name is the evidence.
        break;
    }
    if (/[\\/]$/.test(artifact.path)) return Folder;
    const ext = extensionFromPath(artifact.path);
    if (isImageExtension(ext)) return Image;
    if (['html', 'htm'].includes(ext || '')) return Globe;
    if (isCodePath(artifact.path)) return Code;
    // A name with no extension is a folder more often than a file in what agents
    // hand over (`repo`, `results`), so it draws the folder until the preview says
    // otherwise. A conventional file name (`Makefile`) is code and returned above.
    if (!ext) return Folder;
    return FileText;
  }
  // A `ui://` resource. An application is the application entity, so it
  // draws the registry's glyph, the one its transcript card draws (one entity,
  // one glyph; the card's own classifier decides). A figure or report (Auto
  // Visualiser) draws the figure glyph the tool row that made it draws (icons.md,
  // "Figure").
  if (artifactCardKind(artifact, artifactResourceUri(artifact)) === 'app') {
    return ENTITY_ICONS.application;
  }
  return ChartColumn;
}

/** The `ui://` address a resource artifact was delivered under, when it has one. */
export function artifactResourceUri(artifact: ArtifactSource): string | undefined {
  if (artifact.kind === 'mcpResource') return artifact.resource.uri;
  if (artifact.kind === 'html') return artifact.sourceUri;
  return undefined;
}

export function formatBytes(value?: number) {
  if (value === undefined) return '';
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  return `${(value / (1024 * 1024)).toFixed(1)} MB`;
}
