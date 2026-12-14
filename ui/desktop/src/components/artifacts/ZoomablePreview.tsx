import { useLayoutEffect, useRef, useState, type ReactElement } from 'react';
import { Button } from '../ui/button';
import { PreviewBarActions, PreviewIconButton } from './PreviewBar';
import { PREVIEW_COPY } from './copy';

export function ZoomablePreview({ children }: { children: ReactElement }) {
  const viewport = useRef<HTMLDivElement>(null);
  const [percent, setPercent] = useState(100);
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
  function adjust(delta: number) {
    setPercent((value) => Math.max(50, Math.min(400, value + delta)));
  }
  // Below 100%, give the document more layout space before scaling it to the panel.
  // Clip only the pre-transform overflow, so there is no empty area to pan into.
  const scale = percent / 100;
  const extent = scale < 1 ? 100 / scale + '%' : undefined;
  return (
    <>
      <PreviewBarActions>
        <span role="group" aria-label={PREVIEW_COPY.zoomControls} className="flex items-center">
          <PreviewIconButton
            compact
            label={PREVIEW_COPY.zoomOut}
            disabled={percent === 50}
            onClick={() => adjust(-25)}
          >
            −
          </PreviewIconButton>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            aria-label={PREVIEW_COPY.resetZoom}
            title={PREVIEW_COPY.resetZoom}
            onClick={() => setPercent(100)}
          >
            <span aria-live="polite" className="tabular-nums">
              {percent}%
            </span>
          </Button>
          <PreviewIconButton
            compact
            label={PREVIEW_COPY.zoomIn}
            disabled={percent === 400}
            onClick={() => adjust(25)}
          >
            +
          </PreviewIconButton>
        </span>
      </PreviewBarActions>
      <div
        ref={viewport}
        data-preview-zoom={percent}
        role="region"
        aria-label={PREVIEW_COPY.zoomViewport}
        tabIndex={percent > 100 ? 0 : -1}
        className="br-preview-zoom h-full w-full overflow-auto"
        style={{ overflow: scale < 1 ? 'clip' : undefined }}
        onKeyDown={(event) => {
          if (
            event.target !== event.currentTarget ||
            event.ctrlKey ||
            event.metaKey ||
            event.altKey
          )
            return;
          if (event.key === '+' || event.key === '=') adjust(25);
          else if (event.key === '-') adjust(-25);
          else if (event.key === '0') setPercent(100);
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}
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
    </>
  );
}
