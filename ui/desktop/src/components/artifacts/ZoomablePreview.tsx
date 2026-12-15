import { useLayoutEffect, useRef, type ReactElement, type ReactNode } from 'react';
import { PREVIEW_COPY } from './copy';
import { ContentCorner } from './viewers/ContentCorner';
import type { FrameZoom } from './viewers/useFrameZoom';
import { ZoomPill, zoomKeys } from './viewers/ZoomPill';

/**
 * A framed document at a zoom: a figure, a report, an HTML file, a sheet of a workbook. The zoom is
 * in the bar's `⋯`, as a website's is; nothing stands over the document until it is zoomed, and
 * then one pill says by how much and goes on from there.
 */
export function ZoomablePreview({
  zoom,
  corner,
  children,
}: {
  /** `useFrameZoom()`, whose `actions` the viewer puts in its bar. */
  zoom: FrameZoom;
  /** What else the viewer says in its corner, after the zoom (a workbook's sheet). */
  corner?: ReactNode;
  children: ReactElement;
}) {
  const viewport = useRef<HTMLDivElement>(null);
  const { percent } = zoom;
  const previous = useRef(percent);
  useLayoutEffect(() => {
    const box = viewport.current;
    if (!box || previous.current === percent) return;
    const ratio = percent / previous.current;
    previous.current = percent;
    box.scrollLeft =
      percent <= 100 ? 0 : (box.scrollLeft + box.clientWidth / 2) * ratio - box.clientWidth / 2;
    box.scrollTop =
      percent <= 100 ? 0 : (box.scrollTop + box.clientHeight / 2) * ratio - box.clientHeight / 2;
  }, [percent]);
  // Below 100%, give the document more layout space before scaling it to the panel.
  // Clip only the pre-transform overflow, so there is no empty area to pan into.
  const scale = percent / 100;
  const extent = scale < 1 ? 100 / scale + '%' : undefined;
  return (
    // A frame fades in by itself once its document has painted, so the panel's entrance, which
    // moves a layer's content, leaves it alone (preview-panel.css).
    <div className="br-viewer" style={{ animation: 'none' }}>
      <div
        ref={viewport}
        data-preview-zoom={percent}
        role="region"
        aria-label={PREVIEW_COPY.zoomViewport}
        tabIndex={percent > 100 ? 0 : -1}
        className="br-preview-zoom h-full w-full overflow-auto"
        style={{ overflow: scale < 1 ? 'clip' : undefined }}
        onKeyDown={zoomKeys(zoom)}
      >
        <div
          className="h-full w-full"
          style={{
            width: extent,
            height: extent,
            transform: scale === 1 ? undefined : 'scale(' + scale + ')',
            transformOrigin: 'top left',
          }}
        >
          {children}
        </div>
      </div>
      {(percent !== 100 || corner) && (
        <ContentCorner>
          <ZoomPill zoom={zoom} viewportRef={viewport} />
          {corner}
        </ContentCorner>
      )}
    </div>
  );
}
