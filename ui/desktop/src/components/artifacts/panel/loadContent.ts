import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { resolveArtifact, type ArtifactIndexLike } from './artifactBodies';
import type { PanelPlace } from './panelTypes';
import type { PreviewState } from './previewState';

/**
 * What a panel place shows, read with no React (panel.md 2.4), so a tab that is not in front can
 * be read as well as the one on screen.
 *
 * `html: 'prepared'` (the default) runs a local `.html` file and an HTML artifact through
 * `prepareArtifactHtml` once, here, for a frame; `'raw'` leaves them as written, for reading
 * text. A frame is given what this returns and never prepares it again.
 *
 * Step 2 adds it beside `usePreviewLoader`, which the viewer still uses; the file lane moves the
 * viewer onto it.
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
      if (!source) return { kind: 'error', message: NOT_AVAILABLE };
      return loadSource(source, prepare);
    }
  }
}

const EMPTY_TAB = 'This tab is empty.';
const NOT_AVAILABLE = 'This artifact is no longer available.';
const COULD_NOT_OPEN = 'Could not open artifact.';

async function loadSource(source: ArtifactSource, prepare: boolean): Promise<PreviewState> {
  switch (source.kind) {
    case 'html':
      return { kind: 'html', html: prepare ? await prepareHtml(source.html) : source.html };
    case 'externalUrl':
      return { kind: 'externalUrl', url: source.url, managedApp: await isManagedApp(source.url) };
    case 'mcpResource':
      return { kind: 'mcpResource' };
    case 'decisions':
      return { kind: 'decisions' };
    case 'file':
      return loadFile(source.path, prepare);
    default:
      // Nothing makes a `view` source yet, so there is nothing to load for one.
      return { kind: 'error', message: NOT_AVAILABLE };
  }
}

async function loadFile(path: string, prepare: boolean): Promise<PreviewState> {
  try {
    const response: ArtifactFilePreview = await window.electron.readArtifactFile(path);
    if (response.kind !== 'html' || !prepare) return { kind: 'file', preview: response };
    // A local .html keeps its source as `text` and gets a prepared copy for the rendered view.
    return {
      kind: 'file',
      preview: { ...response, preparedHtml: await prepareHtml(response.text) },
    };
  } catch (error) {
    return { kind: 'error', message: error instanceof Error ? error.message : COULD_NOT_OPEN };
  }
}

/** Prepared HTML, or the HTML as written when preparation fails (as the viewer does today). */
async function prepareHtml(html: string): Promise<string> {
  try {
    return (await window.electron.prepareArtifactHtml({ html })).html;
  } catch {
    return html;
  }
}

async function isManagedApp(url: string): Promise<boolean> {
  try {
    return (await window.electron.embeddedBrowser?.isManagedAppUrl?.(url)) === true;
  } catch {
    return false;
  }
}
