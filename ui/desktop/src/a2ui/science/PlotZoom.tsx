import {
  useCallback,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from 'react';
import { Button } from '../../components/ui/button';
import { useViewDetails } from '../viewInteraction';
import './PlotZoom.css';

const STEP = 25;
const MAX = 300;

function positionText(box: HTMLElement) {
  const across = box.scrollWidth - box.clientWidth;
  const down = box.scrollHeight - box.clientHeight;
  const percent = (offset: number, range: number) =>
    Math.max(0, Math.min(100, Math.round((100 * offset) / range))) + '%';
  return [
    across > 0 && percent(box.scrollLeft, across) + ' across',
    down > 0 && percent(box.scrollTop, down) + ' down',
  ]
    .filter(Boolean)
    .join(', ');
}

// Keyboard selection should reveal the mark without moving the surrounding transcript.
export function revealPlotPoint(plot: HTMLElement | null, x: number, y: number) {
  const box = plot?.closest<HTMLElement>('.br-plot-viewport');
  if (!plot || !box || !plot.offsetWidth || !plot.offsetHeight) return;
  const bounds = box.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return;
  const rect = plot.getBoundingClientRect();
  const offset = (point: number, size: number) => {
    const margin = Math.min(32, size / 2);
    return point - Math.min(size - margin, Math.max(margin, point));
  };
  const left = rect.left - bounds.left + (x * rect.width) / plot.offsetWidth;
  const top = rect.top - bounds.top + (y * rect.height) / plot.offsetHeight;
  box.scrollLeft += offset((left * box.offsetWidth) / bounds.width, box.clientWidth);
  box.scrollTop += offset((top * box.offsetHeight) / bounds.height, box.clientHeight);
}

export function PlotZoom({ children }: { children: ReactNode }) {
  const viewport = useRef<HTMLDivElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const center = useRef<{ x: number; y: number } | null>(null);
  const drag = useRef<{ id: number; x: number; y: number; left: number; top: number } | null>(null);
  const moved = useRef(false);
  const [zoom, setZoom] = useState(100);
  const [position, setPosition] = useState('');
  const help = useId();
  const label = zoom + '%';
  useViewDetails(position ? { Zoom: label, Pan: position } : { Zoom: label });

  const measure = useCallback(() => {
    if (viewport.current) setPosition(positionText(viewport.current));
  }, []);

  useLayoutEffect(() => {
    if (!viewport.current || !stage.current || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(viewport.current);
    observer.observe(stage.current);
    return () => observer.disconnect();
  }, [measure]);

  useLayoutEffect(() => {
    const box = viewport.current;
    if (box && center.current) {
      box.scrollLeft = center.current.x * box.scrollWidth - box.clientWidth / 2;
      box.scrollTop = center.current.y * box.scrollHeight - box.clientHeight / 2;
      center.current = null;
    }
    measure();
  }, [zoom, measure]);

  function change(next: number) {
    const box = viewport.current;
    if (!box || next < 100 || next > MAX || next === zoom) return;
    center.current = {
      x: (box.scrollLeft + box.clientWidth / 2) / (box.scrollWidth || 1),
      y: (box.scrollTop + box.clientHeight / 2) / (box.scrollHeight || 1),
    };
    setZoom(next);
  }

  function reset() {
    const box = viewport.current;
    if (!box) return;
    center.current = null;
    box.scrollLeft = box.scrollTop = 0;
    setZoom(100);
    measure();
  }

  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    const box = event.currentTarget;
    if (event.target !== box || event.altKey || event.ctrlKey || event.metaKey) return;
    switch (event.key) {
      case '+':
      case '=':
        change(zoom + STEP);
        break;
      case '-':
        change(zoom - STEP);
        break;
      case '0':
        reset();
        break;
      case 'ArrowRight':
      case 'ArrowLeft':
        box.scrollLeft += event.key === 'ArrowRight' ? 48 : -48;
        break;
      case 'ArrowUp':
      case 'ArrowDown':
        box.scrollTop += event.key === 'ArrowDown' ? 48 : -48;
        break;
      default:
        return;
    }
    event.preventDefault();
    event.stopPropagation();
    measure();
  }

  function start(event: PointerEvent<HTMLDivElement>) {
    moved.current = false;
    if (!position || event.pointerType === 'touch' || event.button !== 0 || event.ctrlKey) return;
    const box = event.currentTarget;
    drag.current = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      left: box.scrollLeft,
      top: box.scrollTop,
    };
  }

  function pan(event: PointerEvent<HTMLDivElement>) {
    const origin = drag.current;
    if (!origin || event.pointerId !== origin.id) return;
    const dx = event.clientX - origin.x;
    const dy = event.clientY - origin.y;
    const box = event.currentTarget;
    // Wait for a real drag before capturing, so ordinary presses reach marks and cells.
    if (!moved.current) {
      if (Math.hypot(dx, dy) < 5) return;
      box.setPointerCapture(event.pointerId);
      moved.current = true;
    }
    event.preventDefault();
    event.stopPropagation();
    box.scrollLeft = origin.left - dx;
    box.scrollTop = origin.top - dy;
    measure();
  }

  function end(event: PointerEvent<HTMLDivElement>) {
    if (drag.current?.id === event.pointerId) drag.current = null;
  }

  return (
    <div className="br-plot-zoom">
      <div className="br-plot-toolbar">
        <div role="group" aria-label="Plot zoom" className="br-plot-controls">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label="Zoom out"
            title="Zoom out"
            disabled={zoom === 100}
            onClick={() => change(zoom - STEP)}
          >
            −
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            aria-label="Reset zoom"
            title="Reset zoom and position"
            onClick={reset}
          >
            <span aria-live="polite">{label}</span>
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label="Zoom in"
            title="Zoom in"
            disabled={zoom === MAX}
            onClick={() => change(zoom + STEP)}
          >
            +
          </Button>
        </div>
        {position && <span>Drag or scroll to pan · {position}</span>}
      </div>
      <span className="sr-only" id={help}>
        Zoom with plus and minus. Use the arrow keys to pan. Press zero to reset.
      </span>
      <div
        className="br-plot-viewport"
        ref={viewport}
        style={{ '--plot-scale': zoom / 100 } as React.CSSProperties}
        role="region"
        aria-label="Plot viewport"
        aria-describedby={help}
        tabIndex={0}
        onScroll={measure}
        onKeyDown={navigate}
        onPointerDownCapture={start}
        onPointerMoveCapture={pan}
        onPointerUpCapture={end}
        onPointerCancelCapture={end}
        onLostPointerCapture={end}
        onPointerLeave={end}
        onClickCapture={(event) => {
          if (moved.current && event.detail > 0) {
            moved.current = false;
            event.stopPropagation();
            event.preventDefault();
          }
        }}
      >
        {/* Percentage width keeps the child's layout width stable under CSS zoom.
            Native scrolling, sticky table headers and hit testing share the enlarged geometry. */}
        <div ref={stage} className="br-plot-stage" style={{ width: label, zoom: zoom / 100 }}>
          {children}
        </div>
      </div>
    </div>
  );
}
