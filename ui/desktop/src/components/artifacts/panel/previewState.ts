import type { RefObject } from 'react';
import { prefersReducedMotion } from '../../../styles/motion';
import { isImageExtension } from '../../../utils/imageFormats';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { extensionFromPath } from '../artifactUtils';
import type { EmbeddedBrowserState, LiveBrowserShare } from '../WebPagePreview';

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

export const DOCUMENT_EXTENSIONS = new Set(['pdf', 'docx', 'xlsx', 'pptx']);

/**
 * Whether the bar's name sits on the paper's reading column. Text (prose, code,
 * a table, a notebook) is set in that column; a figure, an image, a document, a
 * folder or a refusal uses the panel's width, so its bar keeps to the gutter.
 * Before the content has loaded, the file's extension decides, so the name does
 * not move when the content arrives.
 */
export function barOnReadingColumn(artifact: ArtifactSource, preview: PreviewState): boolean {
  if (artifact.kind !== 'file') return false;
  if (preview.kind === 'file') {
    return preview.preview.kind === 'text' || preview.preview.kind === 'html';
  }
  if (preview.kind !== 'loading') return false;
  const extension = extensionFromPath(artifact.path);
  return !isImageExtension(extension) && !DOCUMENT_EXTENSIONS.has(extension);
}

/** A live page paints a native view that cannot fade, so it never crossfades. */
export function isLivePagePreview(preview: PreviewState, browsing: boolean) {
  return preview.kind === 'externalUrl' && (preview.managedApp || browsing);
}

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

/** A layer that is fading out after a switch: what it showed, kept for one exit. */
export type OutgoingLayer = { key: string; preview: PreviewState; artifact: ArtifactSource };

/**
 * What `ArtifactPreviewBody` draws. It is here, and not beside the component, so the folder tree
 * can take the component as a prop (`renderBody`) without importing it: the component draws the tree.
 */
export interface ArtifactPreviewBodyProps {
  preview: PreviewState;
  artifact: ArtifactSource;
  resolvedTheme: 'light' | 'dark';
  isResizing: boolean;
  trustedFrameRef: RefObject<HTMLIFrameElement | null>;
  onOpenArtifactInTab: (artifact: ArtifactSource) => void;
  /** The person clicked this link, clicked "Open here", or a page opened this tab. */
  isBrowsingUrl: boolean;
  onStartBrowsing?: (url: string) => void;
  /** The Biorouter Browser tab this panel tab shows (BB-01). */
  browserViewId?: string;
  onOpenInNewTab?: (url: string) => void;
  onCloseBrowserTab?: () => void;
  onLiveState?: (viewId: string, state: EmbeddedBrowserState | null) => void;
  /** A panel menu is open over the page, so the native view must hide. */
  isMenuCovering?: boolean;
  onLiveBrowserViewChange?: (viewId: string | null) => void;
  onLiveBrowserShareChange?: (share: LiveBrowserShare | null) => void;
  /** BB-15: the bar's Stop while the agent acts on this tab. */
  onStopAgent?: () => void;
  isAnnotating?: boolean;
  annotationSnapshotDataUrl?: string | null;
  refreshRevision?: number;
  renderedReviewPath?: string;
}
