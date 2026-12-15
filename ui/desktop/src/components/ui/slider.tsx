'use client';

import * as React from 'react';

import { cn } from '../../utils';

/**
 * Slider, in two forms that share one track, one thumb and one set of keys. Built in house with
 * plain React and pointer events, because `@radix-ui/react-slider` is not a direct dependency and
 * nothing may be installed.
 *
 * `Slider` picks one of a short, ordered scale of named stops (owner message 13, ruling R-26): the
 * model menu's Effort (Quick, Normal, Deep). Each stop is a `{ value, label }`; the value is one of
 * the stops' values, never a number between them.
 *
 * `NumberSlider` picks a number between `min` and `max` by any `step`, or two of them with two
 * thumbs (a question in an answer, `a2ui/ask`). A value off the steps is drawn where it is, and the
 * first key or press brings it onto them. Two thumbs never pass each other: a press moves the nearer
 * one, and each one's ARIA range ends at the other.
 *
 * In both a choice applies at once (`onValueChange` fires on every change, during a drag too).
 *
 * Semantics (WAI-ARIA slider pattern): the THUMB is the control, `role="slider"`, one Tab stop. For
 * named stops `aria-valuemin` is 0, `aria-valuemax` the last stop's index, `aria-valuenow` the
 * current index and `aria-valuetext` its label ("Normal"), so a screen reader speaks the word, not a
 * number; a number slider gives the numbers themselves, and `format` adds the unit. It is named by
 * `aria-label` or `aria-labelledby` (one `labels` entry per thumb for two). `description` is rendered
 * in a visually hidden node the thumb points at with `aria-describedby` (merged with the caller's
 * own, so an InfoTip's id can be added), so the per-level explanations need no hover.
 *
 * Keys: Right and Up raise it, Left and Down lower it, Home and End jump to the ends, Page Up and
 * Page Down move by `pageStep` stops (a tenth of a named scale, at least one; ten steps of a number).
 * In a right-to-left layout Left raises and Right lowers, because the scale runs from the right.
 * Keys it handles are stopped there, so a menu or a roving list around it does not move as well; a
 * key with Alt, Ctrl or Meta held passes through untouched.
 *
 * Pointer: a press anywhere on the slider moves the thumb to the nearest stop and keeps the
 * pointer captured, so a drag snaps from stop to stop until release. The press focuses the thumb
 * without its keyboard focus edge (principle 10 of the vision checklist: no ring after a click);
 * the next key brings the edge back.
 *
 * Geometry and colour are authored CSS (`.br-slider*` in `main.css`, `@ws WS-PRIMITIVES`), so
 * they cannot fail to generate the way a newly written utility can:
 *   - a 24px tall hit target; the rail is inset 8px each side so the 16px thumb never overhangs
 *     the box at either end;
 *   - a 4px track on `--control-track-off`, a 6px mark at every stop in `--border-control`
 *     (3:1 on the menu and card grounds). Above `SLIDER_MAX_MARKS` stops there are none: the marks
 *     would run into each other and say nothing;
 *   - the filled part of the track, and the marks it covers, in `--background-accent`. Between two
 *     thumbs the fill is the part between them;
 *   - a 16px thumb in `--background-accent`, cut out of the track by a 2px ring of the ground it
 *     sits on. Keyboard focus draws D-15's `--border-focus` edge around that ring: a 16px accent
 *     disc has no surface to shift, so the edge goes where it contrasts with the ground;
 *   - disabled: 50% and `not-allowed`, and the thumb leaves the Tab order;
 *   - forced colours: the track, marks, fill and thumb are redrawn in system colours.
 *
 * Motion (principle 9): only the thumb's `transform` and the fill's `clip-path` move, over
 * `--dur-fast-max` with `--ease-out`, the same curve for both so the fill's end stays under the
 * thumb's centre. Nothing geometric transitions: the position is a percentage of the rail, so a
 * menu that changes width moves the thumb with it, at rest. A mount lands at rest (CSS starts no
 * transition on insertion), and so does a value that changes WITHOUT the person (another window,
 * a store that loads late): the render that shows it carries `data-motion-still`, set during
 * that render as the Switch does (see `switch.tsx`, V4-01) and released two frames later.
 * Reduced motion removes the transitions.
 */

/** A scale with more stops than this draws no marks. */
export const SLIDER_MAX_MARKS = 12;

export interface SliderStep<T extends string = string> {
  value: T;
  /** The stop's name, spoken as `aria-valuetext` ("Normal"). */
  label: string;
}

export interface SliderProps<T extends string = string> {
  /** The stops, in order from the low end. */
  steps: ReadonlyArray<SliderStep<T>>;
  /** One of the stops' values. An unknown value shows the first stop. */
  value: T;
  onValueChange: (value: T) => void;
  'aria-label'?: string;
  'aria-labelledby'?: string;
  /** More ids to describe the thumb, after `description`'s (an InfoTip's id, for instance). */
  'aria-describedby'?: string;
  /** What the scale means, read after the value. Never shown: it is the accessible description. */
  description?: string;
  disabled?: boolean;
  /** The layout's direction. Read from the page when not given. */
  dir?: 'ltr' | 'rtl';
  /** Stops moved by Page Up and Page Down. Default: a tenth of the scale, at least one. */
  pageStep?: number;
  /** The thumb's id (the element with `role="slider"`). */
  id?: string;
  className?: string;
  'data-testid'?: string;
}

/** How long after the person moved it a change of `value` still counts as theirs (a slow save). */
export const SLIDER_TOUCH_WINDOW_MS = 4000;

interface TrackProps {
  min: number;
  max: number;
  step: number;
  /** One value, or the two ends of a range in order. */
  values: readonly number[];
  onMove: (thumb: number, value: number) => void;
  /** Steps moved by Page Up and Page Down. */
  page: number;
  text: (value: number) => string | undefined;
  /** The stops' names, for their marks. */
  stops?: readonly string[];
  labels?: readonly [string, string];
  description?: string;
  disabled?: boolean;
  dir?: 'ltr' | 'rtl';
  id?: string;
  className?: string;
  'aria-label'?: string;
  'aria-labelledby'?: string;
  'aria-describedby'?: string;
  'data-testid'?: string;
  thumb?: React.ForwardedRef<HTMLSpanElement>;
}

const clamp = (value: number, low: number, high: number) =>
  Math.min(Math.max(value, low), Math.max(high, low));

/** Digits after the point, so three steps of 0.1 never show as 0.30000000000000004. */
export function decimalPlaces(value: number): number {
  const [, fraction = '', exponent = '0'] =
    /^-?\d*\.?(\d*)(?:e([+-]?\d+))?$/.exec(String(value)) ?? [];
  return clamp(fraction.length - Number(exponent), 0, 20);
}

/** The drawing and the behaviour both sliders share, in numbers. `max < min` is an empty scale. */
function SliderTrack({
  min,
  max,
  step,
  values,
  onMove,
  page,
  text,
  stops,
  labels,
  description,
  disabled = false,
  dir,
  id,
  className,
  'aria-label': ariaLabel,
  'aria-labelledby': ariaLabelledBy,
  'aria-describedby': ariaDescribedBy,
  'data-testid': testId,
  thumb: ref,
}: TrackProps) {
  const empty = max < min;
  const span = max - min;
  const shares = values.map((value) => (span > 0 ? clamp((value - min) / span, 0, 1) : 0));
  const pair = values.length > 1;

  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const railRef = React.useRef<HTMLDivElement | null>(null);
  const thumbRefs = React.useRef<Array<HTMLSpanElement | null>>([]);
  const setThumbRef = React.useCallback(
    (node: HTMLSpanElement | null) => {
      thumbRefs.current[0] = node;
      if (typeof ref === 'function') ref(node);
      else if (ref) ref.current = node;
    },
    [ref]
  );
  const setSecondRef = React.useCallback((node: HTMLSpanElement | null) => {
    thumbRefs.current[1] = node;
  }, []);

  const reactId = React.useId();
  const descriptionId = description
    ? `br-slider-${reactId.replace(/[^a-zA-Z0-9_-]/g, '')}-description`
    : undefined;
  const describedBy = [descriptionId, ariaDescribedBy].filter(Boolean).join(' ') || undefined;

  // When the person last moved it, and the value they asked for and the parent has not shown yet
  // (so a drag across one stop asks once, not on every pointer move).
  const touchedAt = React.useRef<number | null>(null);
  const requested = React.useRef<number | null>(null);
  const dragging = React.useRef<number | null>(null);
  const [isDragging, setIsDragging] = React.useState(false);
  // True from a press until the next key: the thumb is focused but draws no keyboard edge.
  const [pointerFocus, setPointerFocus] = React.useState(false);

  // The position the last render showed, and a token (> 0) while a change that was NOT the person's
  // is held at rest. Derived during render, so the new position and `data-motion-still` reach the
  // DOM in the same commit (the Switch's V4-01 lesson: a flag set one commit later lets any style
  // read in between start the transition).
  const position = values.join(' ');
  const [shown, setShown] = React.useState(position);
  const [still, setStill] = React.useState(0);
  if (position !== shown) {
    setShown(position);
    const touched =
      touchedAt.current !== null && Date.now() - touchedAt.current < SLIDER_TOUCH_WINDOW_MS;
    setStill(touched ? 0 : still + 1);
  }

  React.useLayoutEffect(() => {
    // The change this render showed has been judged; the next one is judged afresh.
    touchedAt.current = null;
    requested.current = null;
  }, [position]);

  React.useEffect(() => {
    if (!still) return;
    // Two frames: the first is styled with the flag (the snap), the second releases it.
    let second = 0;
    const first = window.requestAnimationFrame(() => {
      second = window.requestAnimationFrame(() => setStill(0));
    });
    return () => {
      window.cancelAnimationFrame(first);
      window.cancelAnimationFrame(second);
    };
  }, [still]);

  const isRtl = (): boolean => {
    if (dir) return dir === 'rtl';
    const root = rootRef.current;
    return root ? window.getComputedStyle(root).direction === 'rtl' : false;
  };
  const places = Math.max(decimalPlaces(step), decimalPlaces(min));
  /** The stop `count` steps from the low end. The high end is a stop whatever the step is. */
  const stopAt = (count: number): number => {
    const value = Number((min + count * step).toFixed(places));
    return value >= max || (max - value) * 1e9 < step ? max : Math.max(value, min);
  };
  const last = Math.ceil(Number((span / step).toFixed(9)));

  const commit = (thumb: number, next: number) => {
    if (empty) return;
    const low = thumb > 0 ? values[thumb - 1] : min;
    const high = thumb < values.length - 1 ? values[thumb + 1] : max;
    const target = clamp(next, low, high);
    // During a drag, compare with what this drag last asked for; otherwise with what is shown.
    const current =
      dragging.current !== null && requested.current !== null ? requested.current : values[thumb];
    if (target === current) return;
    requested.current = target;
    touchedAt.current = Date.now();
    onMove(thumb, target);
  };

  const shareAt = (clientX: number): number | null => {
    const rail = railRef.current;
    if (!rail || empty) return null;
    const box = rail.getBoundingClientRect();
    // jsdom (and a display:none ancestor) measures 0: nothing to aim at.
    if (box.width <= 0) return null;
    const along = isRtl() ? box.right - clientX : clientX - box.left;
    return clamp(along / box.width, 0, 1);
  };
  /** The stop nearest to a place on the rail. The last interval may be shorter than a step. */
  const nearest = (share: number): number => {
    const value = min + share * span;
    const below = Math.min(Math.floor(Number(((value - min) / step).toFixed(9))), last);
    const [low, high] = [stopAt(below), stopAt(Math.min(below + 1, last))];
    return value - low < high - value ? low : high;
  };

  const onKeyDown = (event: React.KeyboardEvent<HTMLSpanElement>, thumb: number) => {
    if (pointerFocus) setPointerFocus(false);
    if (disabled || empty) return;
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const forward = isRtl() ? -1 : 1;
    // Steps from the low end. Off the steps, the first step up or down lands on the next stop.
    const along = values[thumb] >= max ? last : Number(((values[thumb] - min) / step).toFixed(9));
    const by = (count: number) =>
      stopAt(clamp(count > 0 ? Math.floor(along) + count : Math.ceil(along) + count, 0, last));
    let next: number;
    switch (event.key) {
      case 'ArrowRight':
        next = by(forward);
        break;
      case 'ArrowLeft':
        next = by(-forward);
        break;
      case 'ArrowUp':
        next = by(1);
        break;
      case 'ArrowDown':
        next = by(-1);
        break;
      case 'PageUp':
        next = by(page);
        break;
      case 'PageDown':
        next = by(-page);
        break;
      case 'Home':
        next = min;
        break;
      case 'End':
        next = max;
        break;
      default:
        return;
    }
    // Handled even at an end: the key must not scroll the page or move a surrounding menu.
    event.preventDefault();
    event.stopPropagation();
    commit(thumb, next);
  };

  /** The thumb a press takes: the nearer one, and of two in one place the one that can go there. */
  const thumbFor = (share: number): number => {
    if (!pair) return 0;
    const [toLow, toHigh] = shares.map((at) => Math.abs(share - at));
    return toLow === toHigh ? (share > shares[1] ? 1 : 0) : toLow < toHigh ? 0 : 1;
  };

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (disabled || empty) return;
    // The primary button only; a Ctrl-click is a secondary click on macOS.
    if (event.pointerType === 'mouse' && (event.button !== 0 || event.ctrlKey)) return;
    // No native focus or text selection: the thumb is focused below, without its edge.
    event.preventDefault();
    const root = event.currentTarget;
    try {
      root.setPointerCapture?.(event.pointerId);
    } catch {
      // A synthetic pointer (a test, an automation) has no capture to take; the press still sets.
    }
    const share = shareAt(event.clientX);
    const thumb = share === null ? 0 : thumbFor(share);
    dragging.current = thumb;
    setIsDragging(true);
    thumbRefs.current[thumb]?.focus({ preventScroll: true });
    // After the focus: between two thumbs it moves from one to the other, whose blur clears this.
    setPointerFocus(true);
    if (share !== null) commit(thumb, nearest(share));
  };

  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (dragging.current === null) return;
    const share = shareAt(event.clientX);
    if (share !== null) commit(dragging.current, nearest(share));
  };

  const endDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (dragging.current === null) return;
    dragging.current = null;
    requested.current = null;
    setIsDragging(false);
    const root = event.currentTarget;
    try {
      if (root.hasPointerCapture?.(event.pointerId)) root.releasePointerCapture(event.pointerId);
    } catch {
      // Already released.
    }
  };

  const count = empty ? 0 : last + 1;
  const marks = (filled: boolean) =>
    count > SLIDER_MAX_MARKS
      ? null
      : Array.from({ length: count }, (_, index) => (
          <span
            key={index}
            className="br-slider-mark"
            data-slot={filled ? 'slider-fill-mark' : 'slider-mark'}
            data-value={stops ? stops[index] : String(stopAt(index))}
            style={{
              insetInlineStart: `${span > 0 ? ((stopAt(index) - min) / span) * 100 : 0}%`,
            }}
          />
        ));

  const stillFlag = still > 0 ? '' : undefined;
  // Between two thumbs the fill is clipped at both ends. The stylesheet knows the side the scale
  // starts from (`--br-slider-sign`), so nothing is measured and a mount lands at rest.
  const inset = (end: number, start: number) =>
    `calc((1 + var(--br-slider-sign, 1)) * ${end * 50}% + (1 - var(--br-slider-sign, 1)) * ${start * 50}%)`;
  const between = pair
    ? [inset(1 - shares[1], shares[0]), inset(shares[0], 1 - shares[1])]
    : undefined;

  return (
    <div
      ref={rootRef}
      dir={dir}
      className={cn('br-slider', className)}
      data-slot="slider"
      data-testid={testId}
      data-disabled={disabled ? '' : undefined}
      data-dragging={isDragging ? '' : undefined}
      style={{ '--br-slider-fraction': shares[shares.length - 1] } as React.CSSProperties}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onLostPointerCapture={endDrag}
    >
      <div ref={railRef} className="br-slider-rail" data-slot="slider-rail">
        <div aria-hidden="true" className="br-slider-track" data-slot="slider-track">
          {marks(false)}
        </div>
        <div
          aria-hidden="true"
          className="br-slider-fill"
          data-slot="slider-fill"
          data-motion-layout=""
          data-motion-still={stillFlag}
          style={between && { clipPath: `inset(-4px ${between[0]} -4px ${between[1]})` }}
        >
          {marks(true)}
        </div>
        {values.map((value, thumb) => (
          <div
            key={thumb}
            className="br-slider-thumb-slot"
            data-slot="slider-thumb-slot"
            data-motion-layout=""
            data-motion-still={stillFlag}
            style={
              pair ? ({ '--br-slider-fraction': shares[thumb] } as React.CSSProperties) : undefined
            }
          >
            <span
              ref={thumb ? setSecondRef : setThumbRef}
              id={thumb ? undefined : id}
              role="slider"
              tabIndex={disabled ? undefined : 0}
              aria-label={pair && labels ? labels[thumb] : ariaLabel}
              aria-labelledby={ariaLabelledBy}
              aria-describedby={describedBy}
              aria-valuemin={thumb ? values[0] : min}
              aria-valuemax={thumb < values.length - 1 ? values[1] : Math.max(max, min)}
              aria-valuenow={value}
              aria-valuetext={text(value)}
              aria-orientation="horizontal"
              aria-disabled={disabled ? 'true' : undefined}
              className="br-slider-thumb"
              data-slot="slider-thumb"
              data-pointer-focus={pointerFocus ? '' : undefined}
              onKeyDown={(event) => onKeyDown(event, thumb)}
              onBlur={() => setPointerFocus(false)}
            />
          </div>
        ))}
      </div>
      {description ? (
        <span id={descriptionId} className="sr-only" data-slot="slider-description">
          {description}
        </span>
      ) : null}
    </div>
  );
}

function SliderInner<T extends string>(
  { steps, value, onValueChange, pageStep, ...rest }: SliderProps<T>,
  ref: React.ForwardedRef<HTMLSpanElement>
) {
  const last = steps.length - 1;
  const found = steps.findIndex((step) => step.value === value);
  return (
    <SliderTrack
      {...rest}
      thumb={ref}
      min={0}
      max={last}
      step={1}
      values={[Math.max(found, 0)]}
      page={Math.max(1, Math.round(pageStep ?? Math.ceil(last / 10)))}
      stops={steps.map((step) => step.value)}
      text={(index) => steps[index]?.label}
      onMove={(_, index) => onValueChange(steps[index].value)}
    />
  );
}

export const Slider = React.forwardRef(SliderInner) as <T extends string>(
  props: SliderProps<T> & { ref?: React.ForwardedRef<HTMLSpanElement> }
) => ReturnType<typeof SliderInner>;

/** One number, or the two ends of a range with the smaller one first. */
export type SliderNumbers = number | readonly [number, number];

export interface NumberSliderProps<V extends SliderNumbers = number> extends Pick<
  SliderProps,
  | 'aria-label'
  | 'aria-labelledby'
  | 'aria-describedby'
  | 'description'
  | 'disabled'
  | 'dir'
  | 'id'
  | 'className'
  | 'data-testid'
> {
  min: number;
  max: number;
  /** Any size above zero. Default 1. */
  step?: number;
  value: V;
  onValueChange: (value: V extends number ? number : [number, number]) => void;
  /** The value as it is spoken, with its unit ("12 M"). */
  format?: (value: number) => string;
  /** The names of the two thumbs, in place of `aria-label`. */
  labels?: readonly [string, string];
  /** Steps moved by Page Up and Page Down. Default 10. */
  pageStep?: number;
  /** The first thumb. */
  ref?: React.ForwardedRef<HTMLSpanElement>;
}

export function NumberSlider<V extends SliderNumbers>({
  min,
  max,
  step = 1,
  value,
  onValueChange,
  format,
  pageStep = 10,
  ref,
  ...rest
}: NumberSliderProps<V>) {
  const values: readonly number[] = typeof value === 'number' ? [value] : value;
  const change = onValueChange as (value: number | [number, number]) => void;
  return (
    <SliderTrack
      {...rest}
      thumb={ref}
      min={min}
      max={max}
      step={step > 0 ? step : 1}
      values={values}
      page={Math.max(1, Math.round(pageStep))}
      text={(shown) => format?.(shown)}
      onMove={(thumb, next) => {
        if (values.length === 1) change(next);
        else change(thumb ? [values[0], next] : [next, values[1]]);
      }}
    />
  );
}
