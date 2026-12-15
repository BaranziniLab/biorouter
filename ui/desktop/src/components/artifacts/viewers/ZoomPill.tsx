import type { KeyboardEvent, RefObject } from 'react';
import { Button } from '../../ui/button';
import { PREVIEW_COPY } from '../copy';
import { PreviewIconButton } from '../panel/panelControls';
import { CornerPill } from './ContentCorner';
import type { FrameZoom } from './useFrameZoom';

/** Says by how much the content is zoomed, and goes on from there. Nothing while it is not. */
export function ZoomPill({
  zoom,
  viewportRef,
}: {
  zoom: FrameZoom;
  viewportRef: RefObject<HTMLElement | null>;
}) {
  if (zoom.percent === 100) return null;
  return (
    <CornerPill>
      <span role="group" aria-label={PREVIEW_COPY.zoomControls} className="flex items-center">
        <PreviewIconButton
          compact
          label={PREVIEW_COPY.zoomOut}
          disabled={zoom.isSmallest}
          onClick={zoom.zoomOut}
        >
          −
        </PreviewIconButton>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          aria-label={zoom.resetLabel}
          title={zoom.resetLabel}
          onClick={() => {
            // The pill goes with the zoom, and the keyboard stays with the document.
            viewportRef.current?.focus({ preventScroll: true });
            zoom.reset();
          }}
        >
          <span aria-live="polite" className="br-viewer-count">
            {zoom.percent}%
          </span>
        </Button>
        <PreviewIconButton
          compact
          label={PREVIEW_COPY.zoomIn}
          disabled={zoom.isLargest}
          onClick={zoom.zoomIn}
        >
          +
        </PreviewIconButton>
      </span>
    </CornerPill>
  );
}

/** `+`, `-` and `0` while the focus is on the scroller itself, not on something in it. */
export const zoomKeys = (zoom: FrameZoom) => (event: KeyboardEvent<HTMLElement>) => {
  if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) {
    return;
  }
  if (event.key === '+' || event.key === '=') zoom.zoomIn();
  else if (event.key === '-') zoom.zoomOut();
  else if (event.key === '0') zoom.reset();
  else return;
  event.preventDefault();
  event.stopPropagation();
};
