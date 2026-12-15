import { ArtifactFrame } from '../ArtifactFrame';
import { ZoomablePreview } from '../ZoomablePreview';
import type { FrameZoom } from './useFrameZoom';
import type { ScrollPlace } from './viewerEntry';

/**
 * A local .html file in the panel. The loader has already prepared it (offline
 * libraries) when it could. Its edits mark the tab unsaved, and with a path and
 * a revision it answers the agent's rendered review.
 */
export function LocalHtmlPreview({
  html,
  title,
  path,
  revision,
  zoom,
  isResizing,
  onDirty,
  initialScroll,
  onScroll,
}: {
  html: string;
  title: string;
  path?: string;
  revision?: string;
  zoom: FrameZoom;
  isResizing?: boolean;
  onDirty?: () => void;
  initialScroll?: ScrollPlace;
  onScroll?: (at: ScrollPlace) => void;
}) {
  return (
    <ZoomablePreview zoom={zoom}>
      <ArtifactFrame
        artifactKey={path ? `file:${path}` : `html:${title}`}
        title={title}
        html={html}
        prepared
        place="panel"
        hideTitle={false}
        review={{ path, revision }}
        isResizing={isResizing}
        onDirty={onDirty}
        initialScroll={initialScroll}
        onScroll={onScroll}
      />
    </ZoomablePreview>
  );
}
