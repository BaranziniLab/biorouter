import { useMemo } from 'react';
import { PREVIEW_COPY } from '../copy';
import type { BarAction } from '../panel/barSpec';
import { VIEWER_COPY } from './viewerCopy';
import { useKeptView } from './viewerEntry';

const STEP = 25;
const MIN = 50;
const MAX = 400;

/** The zoom in steps of 25%, which the frame's selection menu reads (`previewTextSelection.ts`). */
function percentOf(zoom: number | 'fit' | undefined): number {
  if (typeof zoom !== 'number') return 100;
  return Math.max(MIN, Math.min(MAX, Math.round((zoom * 100) / STEP) * STEP));
}

export interface FrameZoom {
  percent: number;
  zoomIn(): void;
  zoomOut(): void;
  reset(): void;
  isSmallest: boolean;
  isLargest: boolean;
  /** What the way back to 100% is called. */
  resetLabel: string;
  /** Its items in the `⋯` menu, the ones a website has there. */
  actions: BarAction[];
}

/**
 * The zoom of a framed document (a figure, a report, an HTML file, a sheet of a workbook), where
 * 100% is its own size. `nameOfReset` for a document whose 100% is something else.
 */
export function useFrameZoom(nameOfReset = VIEWER_COPY.actualSize): FrameZoom {
  const [kept, keep] = useKeptView('zoom');
  const percent = percentOf(kept);
  return useMemo(() => {
    const zoomTo = (next: number) => keep(percentOf(next / 100) / 100);
    const zoomIn = () => zoomTo(percent + STEP);
    const zoomOut = () => zoomTo(percent - STEP);
    const reset = () => zoomTo(100);
    const resetLabel = nameOfReset(percent);
    return {
      percent,
      zoomIn,
      zoomOut,
      reset,
      isSmallest: percent === MIN,
      isLargest: percent === MAX,
      resetLabel,
      actions: [
        { id: 'zoom-out', action: null, label: PREVIEW_COPY.zoomOut, group: 1, run: zoomOut },
        { id: 'zoom-reset', action: null, label: resetLabel, group: 1, run: reset },
        { id: 'zoom-in', action: null, label: PREVIEW_COPY.zoomIn, group: 1, run: zoomIn },
      ],
    };
  }, [keep, nameOfReset, percent]);
}
