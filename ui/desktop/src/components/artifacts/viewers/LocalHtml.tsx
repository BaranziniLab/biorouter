import { ArtifactFrame } from '../ArtifactFrame';
import { ZoomablePreview } from '../ZoomablePreview';

/**
 * A local .html file in the panel. The loader has already prepared it (offline
 * libraries) when it could. Its edits mark the tab unsaved, and with a path and
 * a revision it answers the agent's rendered review.
 *
 * `theme` is kept for the callers that pass it; the frame reads the app's own
 * theme, family and Text size, so the two can never differ.
 */
export function LocalHtmlPreview({
  html,
  title,
  path,
  revision,
}: {
  html: string;
  title: string;
  path?: string;
  revision?: string;
  theme?: 'light' | 'dark';
}) {
  return (
    <ZoomablePreview key={path && revision ? `${path}\u0000${revision}` : html}>
      <ArtifactFrame
        artifactKey={path ? `file:${path}` : `html:${title}`}
        title={title}
        html={html}
        prepared
        place="panel"
        hideTitle={false}
        review={{ path, revision }}
      />
    </ZoomablePreview>
  );
}
