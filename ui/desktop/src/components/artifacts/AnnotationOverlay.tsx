import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from 'react';
import { useThemeFamily } from '../../contexts/ThemeContext';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';

export type SelectedRegion = { x: number; y: number; width: number; height: number };

type Drag = {
  originX: number;
  originY: number;
  x: number;
  y: number;
  width: number;
  height: number;
};

/** Below this a drag is a stray click, not a selection. */
const MIN_REGION_PX = 8;

/** How far one press of an arrow key moves or sizes the rectangle. */
const KEY_STEP_PX = 8;

/** The pill over the preview while an area is being picked: what to do, and the way out. */
export const ANNOTATION_PROMPT = 'Drag, or use the arrow keys · Esc to cancel';

/** The pill over a rectangle the arrow keys drew. */
export const ANNOTATION_KEYS_PROMPT = 'Arrows move it, with Shift they size it · Enter to choose';

/** Which way an arrow key points. */
const ARROWS: Readonly<Record<string, readonly [number, number]>> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

/**
 * A count that holds still as it changes. Schibsted's own tabular figures also widen its points
 * and commas ("5 . 5"), so only the digits take the digits-only face, as in styles/figures.css.
 * Alma Mater's Helvetica has no such flaw.
 */
export function useCountFigures(): CSSProperties {
  return useThemeFamily() === 'alma-mater'
    ? { fontVariantNumeric: 'tabular-nums' }
    : {
        fontFamily: "'Schibsted Grotesk Digits', var(--font-body)",
        fontVariantNumeric: 'lining-nums',
      };
}

/**
 * Drag a rectangle over the panel to select an area.
 *
 * The affordances are lifted from `Cmd+Shift+4`, deliberately: that is the
 * interaction every Mac user already has in their hands, and the details are
 * where the perceived precision lives. A live `W × H` badge tracking the
 * cursor is the single element that makes drag-to-crop feel exact rather than
 * approximate.
 *
 * - `Shift` constrains to a square
 * - `Option` sizes from the centre
 * - `Space` (held) repositions the marquee mid-drag
 * - `Esc` cancels, always
 *
 * Without a pointer, an arrow key draws a rectangle in the middle, the arrows move it, Shift and
 * an arrow size it, and Enter chooses it. They are the overlay's while the focus is on it or on
 * the bar it was started from; anywhere else they keep their own meaning.
 *
 * The overlay sits above the preview and swallows pointer events, which is also
 * what stops a drag from selecting text or clicking a link underneath.
 *
 * With `chosen` the caller holds the rectangle (`useAreaSelection`): the drag's end reports it at
 * once, it stays drawn while the caller asks what to do with it, and `hidden` takes the whole
 * overlay out of the picture. Without it the overlay hides itself and reports two frames later.
 */
export default function AnnotationOverlay({
  onSelect,
  onCancel,
  chosen,
  onStart,
  hidden = false,
}: {
  onSelect: (region: SelectedRegion) => void;
  onCancel: () => void;
  /** The rectangle the caller holds; null while none is chosen. */
  chosen?: SelectedRegion | null;
  /** A new drag starts, so a held rectangle lets go. */
  onStart?: () => void;
  hidden?: boolean;
}) {
  const keepsRegion = chosen !== undefined;
  const rootRef = useRef<HTMLDivElement | null>(null);
  const promptId = useId();
  const countFigures = useCountFigures();
  const [drag, setDrag] = useState<Drag | null>(null);
  /** The rectangle the arrow keys drew. */
  const [keyed, setKeyed] = useState<SelectedRegion | null>(null);
  const [cursor, setCursor] = useState<{ x: number; y: number } | null>(null);
  const [isCommitting, setIsCommitting] = useState(false);
  const commitFrames = useRef<number[]>([]);
  // Held in refs so the pointer handlers read the live value without
  // re-subscribing on every keystroke.
  const modifiers = useRef({ shift: false, alt: false, space: false });
  const spaceAnchor = useRef<{ x: number; y: number } | null>(null);
  // The live pointer position, so pressing Space can anchor from where the
  // cursor already is. Anchoring lazily on the first move instead swallows that
  // move entirely, and the marquee visibly refuses to budge until you wiggle.
  const lastPoint = useRef<{ x: number; y: number } | null>(null);

  const commit = useCallback(
    (region: SelectedRegion) => {
      if (keepsRegion) {
        onSelect(region);
        return;
      }
      // Hide the dimmer, marquee and size badge before the compositor capture.
      // Two animation frames ensure Chromium has painted the clean underlying
      // preview; otherwise the image sent to the model contains its own selection
      // chrome around the requested pixels.
      setIsCommitting(true);
      const first = requestAnimationFrame(() => {
        const second = requestAnimationFrame(() => onSelect(region));
        commitFrames.current = [second];
      });
      commitFrames.current = [first];
    },
    [keepsRegion, onSelect]
  );

  // A person who started this from the keyboard goes on here, and a screen reader says what it is.
  useLayoutEffect(() => {
    const root = rootRef.current;
    if (panelOf(root)?.contains(document.activeElement)) root?.focus({ preventScroll: true });
  }, []);

  useEffect(() => {
    /** What an arrow key or Enter does to the rectangle. False when the key is not the overlay's. */
    const draw = (event: KeyboardEvent): boolean => {
      const root = rootRef.current;
      if (!root || drag || chosen || hidden || isCommitting || !isAimedAt(root, event.target)) {
        return false;
      }
      if (event.metaKey || event.ctrlKey || event.altKey) return false;
      if (event.key === 'Enter' && keyed) {
        setKeyed(null);
        commit(keyed);
        return true;
      }
      const arrow = ARROWS[event.key];
      if (!arrow) return false;
      const { width, height } = root.getBoundingClientRect();
      setKeyed((box) => {
        if (!box) return { x: width / 4, y: height / 4, width: width / 2, height: height / 2 };
        const [dx, dy] = [arrow[0] * KEY_STEP_PX, arrow[1] * KEY_STEP_PX];
        if (event.shiftKey) {
          return {
            ...box,
            width: between(MIN_REGION_PX, box.width + dx, width - box.x),
            height: between(MIN_REGION_PX, box.height + dy, height - box.y),
          };
        }
        return {
          ...box,
          x: between(0, box.x + dx, width - box.width),
          y: between(0, box.y + dy, height - box.height),
        };
      });
      return true;
    };
    const down = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onCancel();
        return;
      }
      if (draw(event)) {
        // Not the bar's as well: Enter would press its button, and an arrow open its menu.
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      if (event.key === 'Shift') modifiers.current.shift = true;
      if (event.key === 'Alt') modifiers.current.alt = true;
      if (event.key === ' ') {
        // Repositioning only makes sense mid-drag; outside one it must not
        // swallow the key.
        if (drag) {
          event.preventDefault();
          modifiers.current.space = true;
          spaceAnchor.current = lastPoint.current;
        }
      }
    };
    const up = (event: KeyboardEvent) => {
      if (event.key === 'Shift') modifiers.current.shift = false;
      if (event.key === 'Alt') modifiers.current.alt = false;
      if (event.key === ' ') {
        modifiers.current.space = false;
        spaceAnchor.current = null;
      }
    };
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up, true);
    return () => {
      window.removeEventListener('keydown', down, true);
      window.removeEventListener('keyup', up, true);
    };
  }, [chosen, commit, drag, hidden, isCommitting, keyed, onCancel]);

  useEffect(
    () => () => {
      for (const frame of commitFrames.current) cancelAnimationFrame(frame);
    },
    []
  );

  const localPoint = useCallback((event: React.PointerEvent) => {
    const rect = rootRef.current?.getBoundingClientRect();
    if (!rect) return { x: 0, y: 0 };
    if (rect.width <= 0 || rect.height <= 0) {
      return { x: event.clientX - rect.left, y: event.clientY - rect.top };
    }
    return {
      x: Math.min(rect.width, Math.max(0, event.clientX - rect.left)),
      y: Math.min(rect.height, Math.max(0, event.clientY - rect.top)),
    };
  }, []);

  const contained = useCallback((next: Drag): Drag => {
    const root = rootRef.current;
    if (!root) return next;
    const bounds = root.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0) return next;
    const width = Math.min(next.width, bounds.width);
    const height = Math.min(next.height, bounds.height);
    return {
      ...next,
      x: Math.min(bounds.width - width, Math.max(0, next.x)),
      y: Math.min(bounds.height - height, Math.max(0, next.y)),
      width,
      height,
    };
  }, []);

  const handleDown = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      const { x, y } = localPoint(event);
      lastPoint.current = { x, y };
      onStart?.();
      setKeyed(null);
      setDrag({ originX: x, originY: y, x, y, width: 0, height: 0 });
      setCursor({ x, y });
    },
    [localPoint, onStart]
  );

  const handleMove = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const point = localPoint(event);
      lastPoint.current = point;
      setCursor(point);
      setDrag((current) => {
        if (!current) return current;

        // Space repositions the whole marquee, keeping its size — the
        // "I started in the wrong place" escape hatch, and the reason the
        // origin is tracked separately from the rect.
        if (modifiers.current.space) {
          if (!spaceAnchor.current) spaceAnchor.current = point;
          const dx = point.x - spaceAnchor.current.x;
          const dy = point.y - spaceAnchor.current.y;
          spaceAnchor.current = point;
          const next = contained({
            ...current,
            originX: current.originX + dx,
            originY: current.originY + dy,
            x: current.x + dx,
            y: current.y + dy,
          });
          return {
            ...next,
            originX: current.originX + (next.x - current.x),
            originY: current.originY + (next.y - current.y),
          };
        }

        let dx = point.x - current.originX;
        let dy = point.y - current.originY;
        if (modifiers.current.shift) {
          const side = Math.max(Math.abs(dx), Math.abs(dy));
          dx = Math.sign(dx) * side;
          dy = Math.sign(dy) * side;
        }

        if (modifiers.current.alt) {
          return contained({
            ...current,
            x: current.originX - Math.abs(dx),
            y: current.originY - Math.abs(dy),
            width: Math.abs(dx) * 2,
            height: Math.abs(dy) * 2,
          });
        }

        return contained({
          ...current,
          x: dx < 0 ? current.originX + dx : current.originX,
          y: dy < 0 ? current.originY + dy : current.originY,
          width: Math.abs(dx),
          height: Math.abs(dy),
        });
      });
    },
    [contained, localPoint]
  );

  const handleUp = useCallback(() => {
    const current = drag;
    setDrag(null);
    spaceAnchor.current = null;
    if (!current || current.width < MIN_REGION_PX || current.height < MIN_REGION_PX) {
      // A click, not a selection. Stay in the mode rather than cancelling —
      // reviewing a figure produces several notes, not one, and a mode that
      // exits on a stray click is the most-complained-about detail in every
      // shipped version of this feature.
      return;
    }

    commit({ x: current.x, y: current.y, width: current.width, height: current.height });
  }, [commit, drag]);

  const box = drag ?? keyed ?? chosen ?? null;
  const badge = drag && drag.width >= 1 && drag.height >= 1;

  return (
    <div
      ref={rootRef}
      data-testid="annotation-overlay"
      role="application"
      aria-label="Select an area"
      aria-describedby={promptId}
      tabIndex={-1}
      onPointerDown={handleDown}
      onPointerMove={handleMove}
      onPointerUp={handleUp}
      onPointerCancel={() => setDrag(null)}
      className={`absolute inset-0 z-30 cursor-crosshair select-none overflow-hidden outline-none ${
        box ? '' : 'bg-black/25'
      } ${isCommitting || hidden ? 'invisible pointer-events-none' : ''}`}
    >
      {box && (
        <div
          data-testid="annotation-marquee"
          className="pointer-events-none absolute border border-white/90"
          style={{
            left: box.x,
            top: box.y,
            width: box.width,
            height: box.height,
            // What is chosen is seen as it is; everything around it is dimmed.
            boxShadow: '0 0 0 1px rgb(0 0 0 / 0.45), 0 0 0 100vmax rgb(0 0 0 / 0.25)',
          }}
        />
      )}

      {badge && cursor && (
        // The dimension readout, tracking the cursor. Offset so it never sits
        // under the pointer, and flipped near the edges so it cannot be clipped.
        <div
          data-testid="annotation-dimensions"
          className="pointer-events-none absolute rounded-element bg-black/80 px-1.5 py-0.5 text-supporting text-white"
          style={{ left: cursor.x + 12, top: cursor.y + 12, ...countFigures }}
        >
          {Math.round(drag.width)} × {Math.round(drag.height)}
        </div>
      )}

      {(!box || keyed) && (
        <div className="pointer-events-none absolute inset-x-0 top-3 flex justify-center px-3">
          <p
            id={promptId}
            role="status"
            className="rounded-element bg-black/75 px-2.5 py-1 text-center text-supporting text-white"
          >
            {keyed ? ANNOTATION_KEYS_PROMPT : ANNOTATION_PROMPT}
          </p>
        </div>
      )}
    </div>
  );
}

const between = (low: number, value: number, high: number) => Math.max(low, Math.min(value, high));

const panelOf = (root: HTMLElement | null) => root?.closest(`[${ARTIFACT_PANEL_ATTR}]`) ?? null;

/** Whether a key goes to the overlay: pressed on it, or on the bar of the same panel. */
function isAimedAt(root: HTMLElement, target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (root.contains(target)) return true;
  return panelOf(root)?.querySelector('[role="toolbar"]')?.contains(target) ?? false;
}
