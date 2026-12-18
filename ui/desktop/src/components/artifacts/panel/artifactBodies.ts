import { artifactKey } from '../artifactIdentity';
import type { ArtifactSource } from '../artifactTypes';

/**
 * Artifact bodies (panel.md 2.3). The store holds keys, never bodies: an artifact tab names its
 * artifact by `artifactKey`, and its body is found here when it is drawn. Memory only.
 */

/** How many bodies are kept: the newest opened. */
export const REMEMBERED_ARTIFACTS = 50;

/**
 * What `resolveArtifact` asks of the chat's artifact index (`artifactIndex.ts`, artifacts.md 4.3).
 * Written as the shape it reads, so this file does not wait on the index to exist.
 */
export interface ArtifactIndexLike {
  current(key: string): { source(): ArtifactSource | null } | undefined;
}

const remembered = new Map<string, ArtifactSource>();

/** `openArtifact()` calls it, and so does a host that collects its chat's artifacts. */
export function rememberArtifact(source: ArtifactSource): void {
  const key = artifactKey(source);
  remembered.delete(key);
  remembered.set(key, source);
  while (remembered.size > REMEMBERED_ARTIFACTS) {
    const oldest = remembered.keys().next().value;
    if (oldest === undefined) break;
    remembered.delete(oldest);
  }
}

/** The current version from the chat's index, else the one remembered, else nothing. */
export function resolveArtifact(
  index: ArtifactIndexLike | null,
  key: string
): ArtifactSource | null {
  const fromIndex = index?.current(key)?.source() ?? null;
  return fromIndex ?? remembered.get(key) ?? null;
}

/** Tests only. */
export function resetRememberedArtifacts(): void {
  remembered.clear();
}
