import type { SearchEngine } from '../../../browser/addressBar';
import { addressFieldTarget } from '../../../browser/addressBar';
import type { PanelFilesApi } from '../../../preload';
import { hostTitle } from '../artifactIdentity';
import { parentFolder } from '../files/treeFit';
import type { PanelPlace } from './panelTypes';
import { baseName } from './placeFromArtifact';

/**
 * What the location field opens for what the person typed (panel.md 9): a path, a website or a
 * search. Typing is the person's own gesture, so a website opens as theirs.
 */

export type TypedTarget =
  | { place: PanelPlace; title: string }
  /** `biorouter serve` has no pages of its own: the address goes to a browser tab. */
  | { external: string }
  /** Why nothing opened, in one line. */
  | { refused: string };

export interface TypedFrom {
  /** The folder the tab is in, if it is in one. */
  base: string | null;
  workingDir?: string | null;
  searchEngine?: SearchEngine | null;
  /** Main's file calls. Absent in `biorouter serve`. */
  files?: Pick<PanelFilesApi, 'list' | 'resolve'>;
}

/** What can only be a path: `/`, `~`, a leading dot, `file:`, a drive letter or a network share. */
const PATH_START = /^(?:[/\\~.]|file:|[a-z]:[\\/])/i;
const HTTP = /^https?:\/\//i;
const SCHEME = /^[a-z][a-z0-9+.-]*:/i;
const HOST_AND_PORT = /^[^\s/:]+:\d+(?:[/?#]|$)/;

const file = (path: string): TypedTarget => ({
  place: { kind: 'file', path },
  title: baseName(path),
});

export function siteTarget(url: string): TypedTarget {
  return { place: { kind: 'web', url, origin: 'person' }, title: hostTitle(url) };
}

/** A path written against `folder`, where there is no main process to resolve it. */
function joined(typed: string, folder: string | null | undefined): string {
  if (!folder || /^(?:[/\\~]|[a-z]:[\\/])/i.test(typed)) return typed;
  return `${folder.replace(/[\\/]+$/, '')}/${typed.replace(/^(?:\.[\\/])+/, '')}`;
}

/** The item of that name in its folder, as it is written on disk; null when it is not there. */
async function existing(
  typed: string,
  folder: string,
  files: NonNullable<TypedFrom['files']>
): Promise<string | null> {
  try {
    const path = await files.resolve(typed, folder);
    const listing = await files.list(parentFolder(path));
    if (!listing.found) return null;
    const name = baseName(path);
    const entry =
      listing.entries.find((each) => each.name === name) ??
      listing.entries.find((each) => each.name.toLowerCase() === name.toLowerCase());
    return entry?.path ?? null;
  } catch {
    return null;
  }
}

/** Null for an empty field. */
export async function resolveTyped(typed: string, from: TypedFrom): Promise<TypedTarget | null> {
  const text = typed.trim();
  if (!text) return null;
  const { files } = from;
  const near = from.base ?? from.workingDir ?? null;

  if (PATH_START.test(text)) {
    return file(files ? await files.resolve(text, near) : joined(text, near));
  }

  const folders = [...new Set([from.base, from.workingDir])].filter((folder): folder is string =>
    Boolean(folder)
  );
  if (!files) {
    const address = addressFieldTarget(text);
    if (HTTP.test(text) && address?.kind === 'url') return { external: address.url };
    if (SCHEME.test(text) && address?.kind === 'refused') return { refused: address.reason };
    return file(joined(text, near));
  }

  // `report.md` is also a domain: a name that is there, in the tab's folder or the working folder,
  // is what was meant.
  if (!SCHEME.test(text) || HOST_AND_PORT.test(text)) {
    for (const folder of folders) {
      const path = await existing(text, folder, files);
      if (path) return file(path);
    }
  }

  const target = addressFieldTarget(text, from.searchEngine ?? undefined);
  if (!target) return null;
  return target.kind === 'refused' ? { refused: target.reason } : siteTarget(target.url);
}
