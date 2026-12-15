import { ChartColumn, PanelRight } from '../../icons/app-icons';
import { ENTITY_ICONS } from '../../icons/entity-icons';
import { hostTitle, iconForArtifact } from '../artifactIdentity';
import { PREVIEW_COPY } from '../copy';
import { pageHost, pageIdFor } from '../web/pageHost';
import { resolveArtifact } from './artifactBodies';
import { loadedKindOf } from './contentCache';
import type { StripTab } from './PanelTabStrip';
import type { PanelEntry, PanelPlace } from './panelTypes';
import { artifactFromPlace, baseName } from './placeFromArtifact';

/** What a place is called before anything of it is read. */
export function titleOf(place: PanelPlace): string {
  if (place.kind === 'file') return baseName(place.path);
  if (place.kind === 'web') return hostTitle(place.url);
  return '';
}

/** A tab's name, its whole place and its glyph, by what it shows now. */
export function tabIdentity(
  entry: PanelEntry,
  index: Parameters<typeof resolveArtifact>[0],
  pathOf: (path: string) => string
): Pick<StripTab, 'name' | 'icon'> & { full: string; path?: string } {
  const { place } = entry;
  if (place.kind === 'start') {
    return { name: PREVIEW_COPY.newTab, full: PREVIEW_COPY.newTab, icon: PanelRight };
  }
  if (place.kind === 'artifact') {
    const source = resolveArtifact(index, place.key);
    const name = source?.title || entry.title;
    const icon = place.key.startsWith('app:')
      ? ENTITY_ICONS.application
      : source
        ? iconForArtifact(source)
        : ChartColumn;
    return { name, full: name, icon };
  }
  const icon = iconForArtifact(artifactFromPlace(place, entry.title), loadedKindOf(entry.id));
  if (place.kind === 'web') {
    // A live page's tab is named by its page, as in a browser.
    const viewId = pageIdFor(entry);
    const now = viewId ? pageHost.state(viewId) : null;
    return {
      name: now?.title?.trim() || entry.title || hostTitle(place.url),
      full: now?.url || place.url,
      icon: now?.managedApp ? ENTITY_ICONS.application : icon,
    };
  }
  if (place.kind === 'file') {
    const path = pathOf(place.path);
    return { name: entry.title || baseName(path), full: path, path, icon };
  }
  return { name: entry.title, full: entry.title, icon };
}
