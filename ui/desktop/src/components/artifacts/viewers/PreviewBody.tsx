import { UIResourceRenderer } from '@mcp-ui/client';
import { artifactFileErrorMessage } from '../../../utils/artifactFileErrors';
import { describeUnsupportedFormat } from '../../../utils/formatSupport';
import { openInBrowser } from '../../../utils/openInBrowser';
import { ExternalLink, File, Globe } from '../../icons/app-icons';
import { artifactCardKind } from '../../MCPUIResourceRenderer';
import { ARTIFACT_CARD_COPY } from '../../toolCallCopy';
import { Button } from '../../ui/button';
import { InfoTip } from '../../ui/info-tip';
import { ArtifactFrame } from '../ArtifactFrame';
import { artifactKey, artifactResourceUri, formatBytes } from '../artifactIdentity';
import type { ArtifactSource } from '../artifactTypes';
import { basenameFromPath, extensionFromPath } from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import type { ArtifactPreviewBodyProps } from '../panel/previewState';
import { PreviewBarMeta, PreviewSkeleton } from '../PreviewBar';
import { ZoomablePreview } from '../ZoomablePreview';
import { ArtifactErrorState } from './StateMessage';
// Each viewer brings its own stylesheet, so the order here is their order in the page.
import { ImageFilePreview } from './ImageFile';
import { TextFilePreview } from './TextFile';
import { DirectoryTreePreview } from '../files/FileTree';
import DocumentPreview from '../DocumentPreview';
import WebPagePreview from '../WebPagePreview';
import NotebookPreview from '../NotebookPreview';
import DecisionHistory from '../../decisions/DecisionHistory';

/**
 * What a `ui://` artifact is, in the word its transcript card uses (Figure,
 * Report, App), as the bar's meta. Without it the bar only repeated the tab's
 * title under the tab (principle 2: no repeated labels), and a figure has no
 * line count, row count or page count to say instead. One classifier, the
 * card's own (`artifactCardKind`), so the two never name a thing differently.
 */
function ArtifactKindMeta({ artifact }: { artifact: ArtifactSource }) {
  return (
    <PreviewBarMeta>
      <span data-testid="artifact-kind-meta">
        {ARTIFACT_CARD_COPY.kind[artifactCardKind(artifact, artifactResourceUri(artifact))]}
      </span>
    </PreviewBarMeta>
  );
}

/** Draws the folder tree's selected file, which is this component again. */
const renderSelectedFile = (props: ArtifactPreviewBodyProps) => <ArtifactPreviewBody {...props} />;

export function ArtifactPreviewBody({
  preview,
  artifact,
  resolvedTheme,
  isResizing,
  trustedFrameRef,
  onOpenArtifactInTab,
  isBrowsingUrl,
  onStartBrowsing,
  browserViewId,
  onOpenInNewTab,
  onCloseBrowserTab,
  onLiveState,
  isMenuCovering = false,
  onLiveBrowserViewChange = () => {},
  onLiveBrowserShareChange,
  onStopAgent,
  isAnnotating = false,
  annotationSnapshotDataUrl = null,
  refreshRevision = 0,
  renderedReviewPath,
}: ArtifactPreviewBodyProps) {
  if (preview.kind === 'loading') {
    // A first visit only (a tab that has been seen shows its last preview). It
    // shows nothing for 200ms — most reads land sooner — then three quiet lines
    // on the paper (preview-panel.css). No word: the bar above already names
    // what is coming.
    return <PreviewSkeleton />;
  }

  if (preview.kind === 'error') {
    return <ArtifactErrorState message={preview.message} />;
  }

  if (preview.kind === 'html') {
    // The loader has already prepared the document (offline libraries), so the
    // frame does not do it again. Render errors are still heard by the panel's
    // own listener, through `trustedFrameRef`.
    return (
      <>
        <ArtifactKindMeta artifact={artifact} />
        <ZoomablePreview key={preview.html}>
          <ArtifactFrame
            artifactKey={artifactKey(artifact)}
            title={artifact.title}
            html={preview.html}
            prepared
            place="panel"
            hideTitle={false}
            isResizing={isResizing}
            frameRef={trustedFrameRef}
          />
        </ZoomablePreview>
      </>
    );
  }

  if (preview.kind === 'externalUrl') {
    // Ordinary live pages open **only** on a person's click (BB-02): a link
    // clicked in a message (`openedBy: 'click'`), Open here on this card, or a
    // tab a page in the browser opened under the person's gesture (BB-04). The
    // sole automatic case is a main-process-approved app served by this
    // window's active BioRouter daemon; WebPagePreview creation independently
    // rechecks that same scope before granting its managed-app request policy.
    //
    // This card is the whole boundary between "the user browsed somewhere" and
    // "something else navigated the user's app". An MCP resource link with an
    // http(s) URI already becomes an artifact with no transcript card and can
    // auto-open; if that path rendered a live view directly, any extension
    // could make an arbitrary site load and execute here. Such an artifact never
    // carries `openedBy` (only the transcript's click handler sets it), so it
    // still waits for the person.
    if (preview.managedApp || isBrowsingUrl) {
      return (
        <WebPagePreview
          key={browserViewId ?? preview.url}
          url={preview.url}
          viewId={browserViewId}
          navigateRevision={artifact.kind === 'externalUrl' ? artifact.openedAt : undefined}
          requireManagedApp={preview.managedApp}
          refreshRevision={refreshRevision}
          // The native view has no shared z-index with the DOM, so it has to be
          // hidden while the resize shield is up or it paints straight over it.
          isSuspended={isResizing || isAnnotating || isMenuCovering}
          onOpenInNewTab={onOpenInNewTab}
          onCloseTab={onCloseBrowserTab}
          onStateChange={
            browserViewId && onLiveState ? (state) => onLiveState(browserViewId, state) : undefined
          }
          snapshotDataUrl={annotationSnapshotDataUrl}
          onViewIdChange={onLiveBrowserViewChange}
          onStopAgent={onStopAgent}
          onAgentShareChange={onLiveBrowserShareChange}
          onOpenExternal={(url) => void openInBrowser(url)}
          // BB-21: only a page the person opened offers the Chrome import.
          allowChromeImport={
            !preview.managedApp &&
            !(artifact.kind === 'externalUrl' && artifact.openedBy === 'agent')
          }
        />
      );
    }

    // On the paper, no card and no shadow (spec 3.8): the URL and two choices.
    return (
      <div data-testid="artifact-external-page" className="br-preview-state">
        <Globe className="h-5 w-5 text-text-muted" aria-hidden="true" />
        <div className="br-preview-state__line break-all text-body text-text-default">
          {preview.url}
        </div>
        <div className="mt-2 flex flex-wrap items-center justify-center gap-2">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            data-testid="artifact-open-here"
            onClick={() => onStartBrowsing?.(preview.url)}
          >
            <Globe className="h-4 w-4" aria-hidden="true" />
            {PREVIEW_COPY.openHere}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => void openInBrowser(preview.url)}
          >
            <ExternalLink className="h-4 w-4" aria-hidden="true" />
            {PREVIEW_COPY.openInBrowser}
          </Button>
        </div>
      </div>
    );
  }

  if (preview.kind === 'mcpResource' && artifact.kind === 'mcpResource') {
    return (
      <>
        <ArtifactKindMeta artifact={artifact} />
        <UIResourceRenderer
          resource={artifact.resource}
          supportedContentTypes={['rawHtml']}
          htmlProps={{
            autoResizeIframe: { height: false, width: false },
            style: { width: '100%', height: '100%', minHeight: '100%', border: 'none' },
            iframeRenderData: { host: 'biorouter', theme: resolvedTheme },
          }}
        />
      </>
    );
  }

  if (preview.kind === 'decisions' && artifact.kind === 'decisions') {
    // The one place individual decision calls are listed. Keyed by the open, so
    // a row clicked in the summary applies its filter even to an open tab.
    return (
      <DecisionHistory
        key={artifact.sessionId}
        sessionId={artifact.sessionId}
        filter={artifact.filter}
        filterKey={artifact.openedAt}
      />
    );
  }

  if (preview.kind !== 'file') return null;
  const file = preview.preview;

  if (file.kind === 'error') {
    return (
      <ArtifactErrorState
        // A path the assistant only NAMED never existed, so the generic ENOENT
        // copy ("moved, renamed, or deleted") would assert a history it does not
        // have. `mentionedOnly` survives only when nothing confirmed the path.
        message={artifactFileErrorMessage(file, {
          mentionedOnly: artifact.kind === 'file' && artifact.mentionedOnly === true,
        })}
        path={file.path}
        code={file.code}
      />
    );
  }

  if (file.kind === 'image') {
    return <ImageFilePreview key={file.path} file={file} />;
  }

  if (file.kind === 'document') {
    return <DocumentPreview file={file} resolvedTheme={resolvedTheme} isResizing={isResizing} />;
  }

  if ((file.kind === 'text' || file.kind === 'html') && extensionFromPath(file.path) === 'ipynb') {
    return <NotebookPreview file={file} resolvedTheme={resolvedTheme} />;
  }

  if (file.kind === 'gitDirectory' || file.kind === 'directory') {
    return (
      <DirectoryTreePreview
        key={file.path}
        directory={file}
        resolvedTheme={resolvedTheme}
        isResizing={isResizing}
        onOpenArtifactInTab={onOpenArtifactInTab}
        renderBody={renderSelectedFile}
      />
    );
  }

  if (file.kind === 'binary') {
    // Text-decodable files already fall through to the plain-text preview below
    // (see isTextArtifact in the main process). Reaching here means the bytes are
    // genuinely binary (or the file is too large), so there is nothing to show.
    //
    // Where we know *which* format this is and why we decline it, say so. One
    // generic sentence for a .doc, a .heic and a .key leaves the user unable to
    // tell whether their file is broken, the app is broken, or the format was
    // never supported.
    const unsupported = describeUnsupportedFormat(extensionFromPath(file.path));
    const name = basenameFromPath(file.path);
    // The name, `DOC · 24 KB` and one button (spec 3.8). Why it is not shown,
    // and what to do instead, is the InfoTip beside the format: one hover, one
    // Tab, and read aloud with the format line.
    const reason = [
      unsupported ? unsupported.reason : PREVIEW_COPY.binaryFallbackReason,
      unsupported?.suggestion,
    ]
      .filter(Boolean)
      .join(' ');
    return (
      <div data-testid="artifact-binary-file" className="br-preview-state">
        <File className="h-5 w-5 text-text-muted" aria-hidden="true" />
        <div className="text-label text-text-default">{name}</div>
        <div className="flex items-center gap-1 text-supporting text-text-muted">
          <span className="tabular-nums">
            {unsupported ? `${unsupported.label} · ` : `${file.mimeType} · `}
            {formatBytes(file.size)}
          </span>
          <InfoTip label={name} help={reason} />
        </div>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          className="mt-2"
          onClick={() => window.electron.openDirectoryInExplorer(file.path)}
        >
          <ExternalLink className="h-4 w-4" aria-hidden="true" />
          {PREVIEW_COPY.openFile}
        </Button>
      </div>
    );
  }

  // Keyed by path so the Preview/Raw toggle resets when a different file opens —
  // the panel stays mounted across artifacts, so the state would otherwise stick
  // and show a CSV as raw text just because the last markdown was.
  if (file.kind === 'text' || file.kind === 'html') {
    return (
      <TextFilePreview
        key={file.path}
        file={file}
        resolvedTheme={resolvedTheme}
        onOpenArtifact={onOpenArtifactInTab}
        sourceLine={artifact.kind === 'file' ? artifact.line : undefined}
        reviewPath={renderedReviewPath}
      />
    );
  }
  return null;
}
