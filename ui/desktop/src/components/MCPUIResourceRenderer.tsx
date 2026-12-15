import './tool-call.css';
import type { ComponentType } from 'react';
import { EmbeddedResource } from '../api';
import { ChartColumn, FileText, Globe } from './icons/app-icons';
import { ENTITY_ICONS } from './icons/entity-icons';
import type { ArtifactSource } from './artifacts/artifactTypes';
import { artifactSourceFromResource, titleFromResourceUri } from './artifacts/artifactUtils';
import { ARTIFACT_CARD_COPY } from './toolCallCopy';
import { openInBrowser } from '../utils/openInBrowser';

interface MCPUIResourceRendererProps {
  content: EmbeddedResource & { type: 'resource' };
  onOpenArtifact: (artifact: ArtifactSource) => void;
}

export type ArtifactCardKind = keyof typeof ARTIFACT_CARD_COPY.kind;

const KIND_GLYPHS: Record<ArtifactCardKind, ComponentType<{ className?: string }>> = {
  figure: ChartColumn,
  // A report is a document of figures (`render_dashboard`), so it reads as a page.
  report: FileText,
  app: ENTITY_ICONS.application,
  page: Globe,
  resource: FileText,
};

/**
 * What the card holds, in a person's words: never a MIME type. Read from the
 * artifact source (an external page opens in the browser) and the `ui://`
 * address the tool chose (`ui://agent-drafter/<id>` is an app,
 * `ui://dashboard/report` is a report, every other page is a figure).
 */
export function artifactCardKind(source: ArtifactSource, uri?: string): ArtifactCardKind {
  if (source.kind === 'externalUrl') return 'page';
  const address = (uri ?? '').toLowerCase();
  if (/^ui:\/\/agent[-_]drafter\//.test(address)) return 'app';
  if (/^ui:\/\/dashboard\//.test(address)) return 'report';
  if (source.kind === 'html') return 'figure';
  return 'resource';
}

/**
 * A resource that is opened and not drawn in the answer: an application, a page on the web, a file.
 * A figure or a report is drawn where it was made (`artifacts/InlineFigure.tsx`), by the same frame
 * the side panel uses. What has no source at all gets one line that says so.
 *
 * The card spans the 760px column, rests on the subtle fill with no outline and no shadow (it sits
 * on the page, it does not float; R-27), and holds a 32px kind tile, the title and the kind. It
 * only opens; there is no delete control (CLAUDE.md, Artifact side panel). Styled in authored CSS
 * (`.br-artifact-card`, tool-call.css).
 */
export default function MCPUIResourceRenderer({
  content,
  onOpenArtifact,
}: MCPUIResourceRendererProps) {
  const resource = content.resource as { uri?: string; mimeType?: string };

  const fallbackArtifactTitle =
    titleFromResourceUri(resource.uri) ||
    resource.uri?.split('/').pop() ||
    ARTIFACT_CARD_COPY.fallbackTitle;
  const artifactSource = artifactSourceFromResource(content, fallbackArtifactTitle);
  const artifactTitle = artifactSource?.title ?? fallbackArtifactTitle;

  const handleOpenArtifact = async () => {
    if (!artifactSource) return;
    // An external URL is a live web page we do not hold a copy of, so it belongs
    // in the user's own browser rather than in the panel.
    if (artifactSource.kind === 'externalUrl') {
      await openInBrowser(artifactSource.url);
      return;
    }
    onOpenArtifact(artifactSource);
  };

  if (artifactSource) {
    const kind = artifactCardKind(artifactSource, resource.uri);
    const Glyph = KIND_GLYPHS[kind];
    return (
      <button
        type="button"
        onClick={handleOpenArtifact}
        aria-label={ARTIFACT_CARD_COPY.openLabel(
          artifactTitle,
          artifactSource.kind === 'externalUrl'
        )}
        data-artifact-kind={kind}
        className="br-artifact-card"
      >
        <span className="br-artifact-card-tile" aria-hidden="true">
          <Glyph />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-label text-text-default">{artifactTitle}</span>
          <span className="block truncate text-supporting text-text-muted">
            {ARTIFACT_CARD_COPY.kind[kind]}
          </span>
        </span>
      </button>
    );
  }

  // No source at all: the uri was too long, an HTML payload would not decode, or
  // a uri-list held no usable URL. There is nothing the panel could show.
  return (
    <div className="text-supporting text-text-muted" role="status">
      {ARTIFACT_CARD_COPY.noPreview(artifactTitle)}
    </div>
  );
}
