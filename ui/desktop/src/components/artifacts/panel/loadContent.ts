import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { extensionFromPath } from '../artifactUtils';
import { resolveArtifact, type ArtifactIndexLike } from './artifactBodies';
import type { PanelPlace } from './panelTypes';
import { baseName } from './placeFromArtifact';
import type { PreviewState } from './previewState';

/**
 * What a panel place shows, read with no React (panel.md 2.4), so a tab that is not in front can
 * be read as well as the one on screen.
 *
 * `html: 'prepared'` (the default) runs a local `.html` file and an HTML artifact through
 * `prepareArtifactHtml` once, here, for a frame; `'raw'` leaves them as written, for reading
 * text. A frame is given what this returns and never prepares it again. A file whose preparation
 * failed has no `preparedHtml`, and a viewer draws its text.
 */
export async function loadContent(
  place: PanelPlace,
  how: { index: ArtifactIndexLike | null; html?: 'prepared' | 'raw' }
): Promise<PreviewState> {
  const prepare = how.html !== 'raw';
  switch (place.kind) {
    case 'start':
      return { kind: 'error', message: EMPTY_TAB };
    case 'decisions':
      return { kind: 'decisions' };
    case 'web':
      return { kind: 'externalUrl', url: place.url, managedApp: await isManagedApp(place.url) };
    case 'file':
      return loadFile(place.path, prepare);
    case 'artifact': {
      const source = resolveArtifact(how.index, place.key);
      if (!source) return { kind: 'error', message: FIGURE_GONE };
      return loadSource(source, prepare);
    }
  }
}

const EMPTY_TAB = 'This tab is empty.';
export const FIGURE_GONE = 'This figure is no longer in the chat.';
/** `biorouter serve` has no folder read (panel.md 12.5). */
export const DESKTOP_ONLY = 'Folders and websites open in the Biorouter desktop app.';
const COULD_NOT_OPEN = 'Could not open artifact.';

async function loadSource(source: ArtifactSource, prepare: boolean): Promise<PreviewState> {
  switch (source.kind) {
    case 'html':
      return { kind: 'html', html: (prepare && (await prepareHtml(source.html))) || source.html };
    case 'externalUrl':
      return { kind: 'externalUrl', url: source.url, managedApp: await isManagedApp(source.url) };
    // Both are drawn from the source itself, so there is nothing to read: the state says so.
    case 'view':
    case 'mcpResource':
      return { kind: 'mcpResource' };
    case 'decisions':
      return { kind: 'decisions' };
    case 'file':
      return loadFile(source.path, prepare);
  }
}

async function loadFile(path: string, prepare: boolean): Promise<PreviewState> {
  try {
    if (/[\\/]$/.test(path) || extensionFromPath(path) === '') {
      const folder = await loadFolder(path);
      if (folder) return { kind: 'file', preview: folder };
    }
    const response: ArtifactFilePreview = await window.electron.readArtifactFile(path);
    if (!response.found && (await isServedFolder(path))) {
      return { kind: 'error', message: DESKTOP_ONLY };
    }
    if (response.kind !== 'html' || !prepare) return { kind: 'file', preview: response };
    // A local .html keeps its source as `text` and gets a prepared copy for the rendered view.
    const preparedHtml = await prepareHtml(response.text);
    return {
      kind: 'file',
      preview: preparedHtml === null ? response : { ...response, preparedHtml },
    };
  } catch (error) {
    return { kind: 'error', message: error instanceof Error ? error.message : COULD_NOT_OPEN };
  }
}

/**
 * A folder, by its first level. `readArtifactFile` walks the whole tree to say the same thing, and
 * what a folder's tab draws (`FolderListing`, the tree) lists its levels itself.
 */
async function loadFolder(path: string): Promise<ArtifactFilePreview | null> {
  const listing = await window.electron.panelFiles?.list(path);
  if (!listing?.found) return null;
  return {
    kind: 'directory',
    title: baseName(listing.path),
    path: listing.path,
    entries: listing.entries.map(({ name, path: entryPath, isDirectory, size }) => ({
      name,
      path: entryPath,
      relativePath: name,
      parentPath: '',
      isDirectory,
      ...(size === undefined ? {} : { size }),
    })),
    found: true,
  };
}

/** In a browser a folder only fails to read; that it lists something says what it is. */
async function isServedFolder(path: string): Promise<boolean> {
  if (window.electron.panelFiles) return false;
  const { listFiles, listSkillDirs } = window.electron;
  try {
    const found = await Promise.all([listFiles?.(path), listSkillDirs?.(path)]);
    return found.some((names) => Array.isArray(names) && names.length > 0);
  } catch {
    return false;
  }
}

/** Null when preparation fails. */
async function prepareHtml(html: string): Promise<string | null> {
  try {
    return (await window.electron.prepareArtifactHtml({ html })).html;
  } catch {
    return null;
  }
}

async function isManagedApp(url: string): Promise<boolean> {
  try {
    return (await window.electron.embeddedBrowser?.isManagedAppUrl?.(url)) === true;
  } catch {
    return false;
  }
}
