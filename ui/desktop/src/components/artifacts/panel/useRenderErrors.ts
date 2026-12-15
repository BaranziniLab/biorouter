import { useEffect, useRef, type RefObject } from 'react';
import type { ArtifactSource } from '../artifactTypes';

export interface ArtifactRenderError {
  artifactTitle: string;
  message: string;
  detail?: string;
  href?: string;
}

/// A render-error field is forwarded into an agent prompt, so bound its length
/// rather than letting a figure paste an arbitrarily long payload into context.
const RENDER_ERROR_TEXT_LIMIT = 2000;

function clampRenderErrorText(value: string) {
  return value.length > RENDER_ERROR_TEXT_LIMIT
    ? `${value.slice(0, RENDER_ERROR_TEXT_LIMIT)}…`
    : value;
}

/**
 * A missing bundled library is a host failure. The figure already shows
 * a recovery message, so do not start a repair turn for this error.
 */
export const LIBRARY_UNAVAILABLE_REASON = 'library-unavailable';

/** Reports a figure's own render error, from the frame the person is looking at and no other. */
export function useRenderErrors(
  activeArtifact: ArtifactSource | null,
  trustedFrameRef: RefObject<HTMLIFrameElement | null>,
  onRenderError: ((error: ArtifactRenderError) => void) | undefined
) {
  const lastRenderErrorKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!activeArtifact || !onRenderError) return;

    const handleMessage = (event: MessageEvent) => {
      // A render-error report becomes a hidden, agent-visible prompt. Only the
      // srcDoc frame we generated may send one: an externalUrl artifact, an
      // mcp-ui frame, or any other window would otherwise be able to inject
      // instructions into a session that holds shell and file tools.
      const trustedSource = trustedFrameRef.current?.contentWindow;
      if (!trustedSource || event.source !== trustedSource) return;

      const data = event.data as
        | {
            type?: string;
            payload?: {
              message?: unknown;
              detail?: unknown;
              href?: unknown;
              reason?: unknown;
            };
          }
        | undefined;

      if (!data || data.type !== 'biorouter-viz-render-error') return;
      if (data.payload?.reason === LIBRARY_UNAVAILABLE_REASON) return;

      const message =
        typeof data.payload?.message === 'string'
          ? clampRenderErrorText(data.payload.message)
          : 'This visualization could not be rendered.';
      const detail =
        typeof data.payload?.detail === 'string'
          ? clampRenderErrorText(data.payload.detail)
          : undefined;
      const href =
        typeof data.payload?.href === 'string'
          ? clampRenderErrorText(data.payload.href)
          : undefined;
      const key = `${activeArtifact.title}\n${message}\n${detail ?? ''}`;
      if (lastRenderErrorKeyRef.current === key) return;
      lastRenderErrorKeyRef.current = key;

      onRenderError({
        artifactTitle: activeArtifact.title,
        message,
        detail,
        href,
      });
    };

    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [activeArtifact, onRenderError, trustedFrameRef]);
}
