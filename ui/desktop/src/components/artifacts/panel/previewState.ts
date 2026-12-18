import { prefersReducedMotion } from '../../../styles/motion';
import type { ArtifactFilePreview } from '../artifactTypes';

export type HtmlPreview = { kind: 'html'; html: string };
export type ExternalPreview = { kind: 'externalUrl'; url: string; managedApp: boolean };
export type FilePreview = { kind: 'file'; preview: ArtifactFilePreview };
export type McpPreview = { kind: 'mcpResource' };
/** A chat's decision history: the view loads its own pages, so there is nothing to preload. */
export type DecisionsPreview = { kind: 'decisions' };
export type LoadingPreview = { kind: 'loading' };
export type ErrorPreview = { kind: 'error'; message: string };
export type PreviewState =
  | HtmlPreview
  | ExternalPreview
  | FilePreview
  | McpPreview
  | DecisionsPreview
  | LoadingPreview
  | ErrorPreview;

export const LOADING_PREVIEW: LoadingPreview = { kind: 'loading' };

/**
 * Whether this engine can run the panel's layer crossfade. jsdom has no Web
 * Animations API and runs no CSS, so it gets the plain swap: a test then sees
 * exactly one layer, never one that is fading out.
 */
export function canCrossfadeLayers() {
  return (
    typeof Element !== 'undefined' &&
    typeof Element.prototype.animate === 'function' &&
    !prefersReducedMotion()
  );
}
