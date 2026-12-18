import { UIResourceRenderer } from '@mcp-ui/client';
import { useId, useMemo, useRef, type ReactElement, type ReactNode } from 'react';
import { resolveComponent } from '../../../a2ui/engine';
import { keptFigure, useFigureLooks } from '../../../a2ui/figureLooks';
import type { Component, Prompt, Surface } from '../../../a2ui/protocol';
import { SurfaceView } from '../../../a2ui/SurfaceView';
import { useResolvedTheme } from '../../../contexts/ThemeContext';
import { toastError } from '../../../toasts';
import { isBrowserSurface } from '../../../utils/surface';
import type { FigureRenderError } from '../ArtifactChatContext';
import { useArtifactChat, useArtifactStatus } from '../ArtifactChatContext';
import { ArtifactFrame } from '../ArtifactFrame';
import type { ArtifactSource } from '../artifactTypes';
import { artifactCopyKind, copyArtifact, viewText } from '../copyArtifact';
import { openInBrowser, useFrameLook } from '../frameDocument';
import type { ArtifactRenderError } from '../frameMessages';
import { resolveArtifact } from '../panel/artifactBodies';
import type { BarAction, BarSpec } from '../panel/barSpec';
import { FIGURE_GONE } from '../panel/loadContent';
import type { PreviewState } from '../panel/previewState';
import { ZoomablePreview } from '../ZoomablePreview';
import { ArtifactErrorState } from './StateMessage';
import { useFrameZoom } from './useFrameZoom';
import { useViewerBar } from './viewerBar';
import { VIEWER_COPY } from './viewerCopy';
import { useKeptScroll } from './viewerEntry';

/** The bar's Copy of a figure or a view: the picture on screen, or a table's rows. */
function useArtifactBar(
  source: ArtifactSource | null,
  body: () => HTMLElement | null | undefined,
  text: string,
  more?: BarAction[]
) {
  const reading = useRef({ body, text });
  reading.current = { body, text };
  const kind = source ? artifactCopyKind(source) : null;
  useViewerBar(
    useMemo<BarSpec | null>(
      () =>
        kind && {
          copy: {
            label: kind === 'picture' ? VIEWER_COPY.copyPicture : VIEWER_COPY.copyText,
            run: async () => {
              const element = reading.current.body();
              if (!element) return false;
              return copyArtifact({ kind, body: element, text: () => reading.current.text });
            },
          },
          more,
        },
      [kind, more]
    )
  );
}

/**
 * An artifact of the chat: a figure or a report in its frame, one view of an answer drawn by the
 * app, or a page another extension made. `state` says which version to draw; its body is found by
 * key when that version arrives, so a newer one waits with it (panel.md 14.3).
 */
export function ArtifactBody({
  artifactKey,
  title,
  state,
  sessionId,
  isResizing,
  onPrompt,
  onDirty,
  onRenderError,
}: {
  artifactKey: string;
  title: string;
  state: Extract<PreviewState, { kind: 'html' | 'mcpResource' }>;
  sessionId?: string;
  isResizing: boolean;
  onPrompt?: Prompt;
  onDirty?: () => void;
  onRenderError?: (error: ArtifactRenderError) => void;
}): ReactElement {
  const index = useArtifactChat()?.index;
  // Read once for each state the loader gives, never as the chat goes on: a new message makes
  // new objects of the same answers, and what was typed into a view would be lost with the old.
  const source = useMemo(
    () => (state ? resolveArtifact(index?.get() ?? null, artifactKey) : null),
    [artifactKey, index, state]
  );
  if (state.kind === 'html') {
    return (
      <FigureBody
        artifactKey={artifactKey}
        title={title}
        html={state.html}
        source={source}
        sessionId={sessionId}
        isResizing={isResizing}
        onDirty={onDirty}
        onRenderError={onRenderError}
      />
    );
  }
  if (source?.kind === 'view') {
    return <ViewBody source={source} title={title} onPrompt={onPrompt} />;
  }
  if (source?.kind === 'mcpResource') return <ResourceBody source={source} />;
  return <ArtifactErrorState message={FIGURE_GONE} />;
}

function FigureBody({
  artifactKey,
  title,
  html,
  source,
  sessionId,
  isResizing,
  onDirty,
  onRenderError,
}: {
  artifactKey: string;
  title: string;
  html: string;
  source: ArtifactSource | null;
  sessionId?: string;
  isResizing: boolean;
  onDirty?: () => void;
  onRenderError?: (error: ArtifactRenderError) => void;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  // The panel draws a figure as its chat does, with the looks the person picked there.
  const made = source?.kind === 'html' ? source : undefined;
  const earlier = useArtifactStatus(artifactKey, made?.callId ?? '') === 'earlier';
  const { quick } = useFigureLooks(useId(), keptFigure(sessionId, made), earlier);
  const { initial, note } = useKeptScroll();
  const look = useFrameLook();
  const zoom = useFrameZoom();
  const more = useMemo<BarAction[]>(() => {
    if (!window.electron?.openArtifactInBrowser || isBrowserSurface()) return zoom.actions;
    const failed = () =>
      toastError({ title: VIEWER_COPY.couldNotOpenInBrowser, msg: VIEWER_COPY.tryAgain });
    return [
      {
        id: 'open-in-browser',
        action: 'open',
        label: VIEWER_COPY.openInBrowser,
        run: () =>
          void openInBrowser({ html, title, look, quick }).then((opened) => {
            if (opened?.ok === false) failed();
          }, failed),
      },
      ...zoom.actions,
    ];
  }, [html, look, quick, title, zoom.actions]);
  useArtifactBar(source, () => frame.current?.closest<HTMLElement>('.br-viewer'), title, more);
  return (
    <ZoomablePreview zoom={zoom}>
      <ArtifactFrame
        artifactKey={artifactKey}
        title={title}
        html={html}
        prepared
        place="panel"
        hideTitle={false}
        isResizing={isResizing}
        quickLook={quick}
        onDirty={onDirty}
        onError={
          onRenderError &&
          ((error) => {
            // The chat repairs the figure the error names, so it is told which one this is.
            const about: FigureRenderError = { ...error, artifactKey };
            if (source?.kind === 'html') {
              about.artifactId = source.id;
              about.callId = source.callId;
            }
            onRenderError(about);
          })
        }
        initialScroll={initial}
        onScroll={note}
        frameRef={frame}
      />
    </ZoomablePreview>
  );
}

/** The component as it is drawn, its bound values filled in. */
function drawnComponent(surface: Surface, id: string): Component | undefined {
  try {
    return resolveComponent(surface, id);
  } catch {
    return surface.components.get(id);
  }
}

/** One view of an answer, on the paper every text sits on. */
function ViewBody({
  source,
  title,
  onPrompt,
}: {
  source: Extract<ArtifactSource, { kind: 'view' }>;
  title: string;
  onPrompt?: Prompt;
}) {
  const body = useRef<HTMLDivElement>(null);
  const text = useMemo(() => {
    const item = drawnComponent(source.surface, source.componentId);
    return item ? viewText(item, title) : title;
  }, [source, title]);
  useArtifactBar(source, () => body.current, text);
  return (
    <Paper>
      <div ref={body} className="br-viewer-surface" data-preview-intrinsic="">
        <SurfaceView
          surface={source.surface}
          only={source.componentId === 'root' ? undefined : source.componentId}
          place="panel"
          onPrompt={onPrompt}
          readOnly={!onPrompt}
        />
      </div>
    </Paper>
  );
}

function Paper({ children }: { children: ReactNode }) {
  return (
    <div className="br-paper br-viewer">
      <div className="br-paper-scroll h-full overflow-auto" data-preview-scroller="">
        {children}
      </div>
    </div>
  );
}

/** A page another extension made that is not plain HTML, drawn by the MCP UI client. */
function ResourceBody({ source }: { source: Extract<ArtifactSource, { kind: 'mcpResource' }> }) {
  const theme = useResolvedTheme();
  useViewerBar(null);
  return (
    <div className="br-viewer">
      <UIResourceRenderer
        resource={source.resource}
        supportedContentTypes={['rawHtml']}
        htmlProps={{
          autoResizeIframe: { height: false, width: false },
          style: { width: '100%', height: '100%', minHeight: '100%', border: 'none' },
          iframeRenderData: { host: 'biorouter', theme },
        }}
      />
    </div>
  );
}
