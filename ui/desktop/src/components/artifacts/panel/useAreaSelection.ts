import { useCallback, useEffect, useRef, useState, type RefObject } from 'react';
import { sendArtifactAnnotation } from '../../../utils/annotationChannel';
import type { SelectedRegion } from '../AnnotationOverlay';
import type { ArtifactSource } from '../artifactTypes';
import type { LiveBrowserShare } from '../WebPagePreview';
import type { PreviewState } from './previewState';

/** The content on screen when the region was drawn, for the revision the attachment names. */
type LoadedPreview = { preview: PreviewState; previewSourceKey: string | null };

/** Picking a region of the preview and sending it to the chat. */
export function useAreaSelection({
  activeArtifact,
  activeSourceKey,
  previewBodyRef,
  sessionId,
  onLiveBrowserShareChange,
}: {
  activeArtifact: ArtifactSource | null;
  activeSourceKey: string | null;
  previewBodyRef: RefObject<HTMLDivElement | null>;
  sessionId?: string;
  onLiveBrowserShareChange?: (share: LiveBrowserShare | null) => void;
}) {
  const [isAnnotating, setIsAnnotating] = useState(false);
  const [liveBrowserViewId, setLiveBrowserViewId] = useState<string | null>(null);
  const liveBrowserViewIdRef = useRef(liveBrowserViewId);
  const handleLiveBrowserViewChange = useCallback((viewId: string | null) => {
    liveBrowserViewIdRef.current = viewId;
    setLiveBrowserViewId(viewId);
  }, []);
  const [annotationSnapshot, setAnnotationSnapshot] = useState<{
    path: string;
    dataUrl: string;
    sourceTitle: string;
    sourceUrl: string;
    sourceRevision: string;
  } | null>(null);
  const annotationSnapshotRef = useRef(annotationSnapshot);
  annotationSnapshotRef.current = annotationSnapshot;
  const activeSourceKeyRef = useRef<string | null>(null);
  const activeSourceGenerationRef = useRef(0);
  /**
   * Turn a selected region into an attachment on the composer.
   *
   * The rectangle is in the preview body's own coordinates; `capturePage`
   * wants page coordinates, so the body's position is added back. The capture
   * is a compositor grab in the main process, which is the only thing that can
   * see into the sandboxed `srcdoc` frames most artifacts render in — a
   * DOM-walking screenshot library would return an empty box for a figure.
   */
  const finishAnnotation = useCallback(() => {
    setIsAnnotating(false);
    setAnnotationSnapshot((current) => {
      if (current) window.electron?.deleteTempFile(current.path);
      return null;
    });
  }, []);

  const captureAnnotation = useCallback(
    async (region: SelectedRegion, { preview, previewSourceKey }: LoadedPreview) => {
      const body = previewBodyRef.current;
      if (!body || !sessionId) {
        finishAnnotation();
        return;
      }
      const sourceKey = activeSourceKeyRef.current;
      const sourceGeneration = activeSourceGenerationRef.current;
      const liveSnapshot = activeArtifact?.kind === 'externalUrl' ? annotationSnapshot : null;
      const bodyRect = body.getBoundingClientRect();
      const hasMeasuredBounds = bodyRect.width > 0 && bodyRect.height > 0;
      const x = hasMeasuredBounds ? Math.min(bodyRect.width, Math.max(0, region.x)) : region.x;
      const y = hasMeasuredBounds ? Math.min(bodyRect.height, Math.max(0, region.y)) : region.y;
      const width = hasMeasuredBounds ? Math.min(region.width, bodyRect.width - x) : region.width;
      const height = hasMeasuredBounds
        ? Math.min(region.height, bodyRect.height - y)
        : region.height;
      if (width <= 0 || height <= 0) {
        finishAnnotation();
        return;
      }
      const shot = await window.electron?.captureRegion?.({
        x: bodyRect.left + x,
        y: bodyRect.top + y,
        width,
        height,
        label: 'annotation',
        ...(hasMeasuredBounds
          ? {
              containment: {
                x: bodyRect.left,
                y: bodyRect.top,
                width: bodyRect.width,
                height: bodyRect.height,
              },
            }
          : {}),
      });
      if (!shot) {
        finishAnnotation();
        return;
      }
      if (
        !sourceKey ||
        sourceKey !== activeSourceKeyRef.current ||
        sourceGeneration !== activeSourceGenerationRef.current
      ) {
        window.electron?.deleteTempFile(shot.path);
        finishAnnotation();
        return;
      }
      sendArtifactAnnotation({
        sessionId,
        imagePath: shot.path,
        sourceTitle: liveSnapshot?.sourceTitle || activeArtifact?.title || 'Preview',
        sourceLocator:
          liveSnapshot?.sourceUrl ??
          (activeArtifact?.kind === 'file'
            ? activeArtifact.path
            : activeArtifact?.kind === 'externalUrl'
              ? activeArtifact.url
              : undefined),
        sourceRevision:
          liveSnapshot?.sourceRevision ??
          (preview.kind === 'file' &&
          previewSourceKey === activeSourceKeyRef.current &&
          'revision' in preview.preview
            ? preview.preview.revision
            : undefined),
        sourceTrust:
          liveSnapshot || activeArtifact?.kind === 'externalUrl' ? 'untrusted_external' : 'local',
        region: {
          x,
          y,
          width,
          height,
          surfaceWidth: bodyRect.width,
          surfaceHeight: bodyRect.height,
        },
        width,
        height,
      });
      finishAnnotation();
    },
    [activeArtifact, annotationSnapshot, finishAnnotation, previewBodyRef, sessionId]
  );

  activeSourceKeyRef.current = activeSourceKey;

  useEffect(() => {
    activeSourceGenerationRef.current += 1;
    finishAnnotation();
    handleLiveBrowserViewChange(null);
  }, [activeSourceKey, finishAnnotation, handleLiveBrowserViewChange]);

  useEffect(
    () => () => {
      activeSourceGenerationRef.current += 1;
      activeSourceKeyRef.current = null;
      liveBrowserViewIdRef.current = null;
      const snapshot = annotationSnapshotRef.current;
      if (snapshot) window.electron?.deleteTempFile(snapshot.path);
      onLiveBrowserShareChange?.(null);
    },
    [onLiveBrowserShareChange]
  );

  const toggleAnnotation = useCallback(async () => {
    if (isAnnotating) {
      finishAnnotation();
      return;
    }
    if (activeArtifact?.kind !== 'externalUrl') {
      setIsAnnotating(true);
      return;
    }

    const sourceKey = activeSourceKeyRef.current;
    const sourceGeneration = activeSourceGenerationRef.current;
    const viewId = liveBrowserViewId;
    if (!viewId) return;
    const shot = await window.electron?.embeddedBrowser?.capture(viewId);
    if (!shot) return;

    let viewHidden = false;
    const rejectCapture = () => {
      window.electron?.deleteTempFile(shot.path);
      if (viewHidden) void window.electron?.embeddedBrowser?.setVisible(viewId, true);
    };
    const sourceIsCurrent = () =>
      sourceKey !== null &&
      sourceKey === activeSourceKeyRef.current &&
      sourceGeneration === activeSourceGenerationRef.current &&
      liveBrowserViewIdRef.current === viewId;
    const pageIsCurrent = async (expected?: { url: string; sourceRevision: string }) => {
      if (!sourceIsCurrent()) return null;
      const page = await window.electron?.embeddedBrowser?.readText(viewId, 0);
      if (
        !page ||
        !sourceIsCurrent() ||
        shot.sourceRevision !== page.sourceRevision ||
        (expected && (page.url !== expected.url || page.sourceRevision !== expected.sourceRevision))
      ) {
        return null;
      }
      return page;
    };

    try {
      const capturedPage = await pageIsCurrent();
      if (!capturedPage) {
        rejectCapture();
        return;
      }
      const dataUrl = await window.electron?.getTempImage(shot.path);
      if (!dataUrl || !(await pageIsCurrent(capturedPage))) {
        rejectCapture();
        return;
      }
      await window.electron?.embeddedBrowser?.setVisible(viewId, false);
      viewHidden = true;
      if (!(await pageIsCurrent(capturedPage))) {
        rejectCapture();
        return;
      }
      setAnnotationSnapshot({
        path: shot.path,
        dataUrl,
        sourceTitle: capturedPage.title || activeArtifact.title,
        sourceUrl: capturedPage.url,
        sourceRevision: capturedPage.sourceRevision,
      });
      setIsAnnotating(true);
    } catch {
      rejectCapture();
    }
  }, [activeArtifact, finishAnnotation, isAnnotating, liveBrowserViewId]);

  return {
    isAnnotating,
    annotationSnapshot,
    finishAnnotation,
    captureAnnotation,
    toggleAnnotation,
    handleLiveBrowserViewChange,
  };
}
