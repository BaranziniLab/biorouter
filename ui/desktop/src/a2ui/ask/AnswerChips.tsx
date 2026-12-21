import {
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
  type KeyboardEvent,
  type Ref,
} from 'react';
import { Button } from '../../components/ui/button';
import { cn } from '../../utils';
import './ask.css';

/** A press this soon after the answers appeared was meant for something else. */
export const CHIPS_GUARD_MS = 300;

/**
 * The digit of a key: the one it types, or its place in the number row, where a French keyboard
 * types marks and letters until Shift is held.
 */
function digitOf({ key, code, shiftKey }: KeyboardEvent): number {
  if (/^[0-9]$/.test(key)) return Number(key);
  return shiftKey ? 0 : Number(/^Digit([0-9])$/.exec(code)?.[1] ?? 0);
}

export interface AnswerChipsHandle {
  /** Focuses the last used answer, or the first (Arrow Up from an empty field). */
  focus(): void;
}

/**
 * The answers to one short question as a row of buttons. Pressing one is the whole answer. The row is
 * one Tab stop: the arrows move in it, and the digits choose while it has focus.
 */
export function AnswerChips({
  options,
  choose,
  skip,
  leave,
  label,
  className,
  ref,
}: {
  options: string[];
  choose(label: string): void;
  /** The person may pass without selecting an answer. */
  skip?(): void;
  /** Escape, Down or a letter: back to the field the answers stand above. */
  leave?(): void;
  /** The question, as the name of the row. */
  label?: string;
  className?: string;
  ref?: Ref<AnswerChipsHandle>;
}) {
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);
  const [at, setAt] = useState(0);
  const shownAt = useRef(Infinity);
  useEffect(() => {
    shownAt.current = performance.now();
  }, []);
  const count = options.length + (skip ? 1 : 0);
  const stop = Math.min(at, count - 1);
  useImperativeHandle(ref, () => ({ focus: () => buttons.current[stop]?.focus() }), [stop]);

  const press = (index: number) => {
    if (performance.now() - shownAt.current < CHIPS_GUARD_MS) return;
    if (index < options.length) choose(options[index]);
    else skip?.();
  };
  const move = (index: number) => {
    setAt(index);
    buttons.current[index]?.focus();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey) return;
    const { key } = event;
    const answer = digitOf(event);
    const places: Record<string, number> = {
      ArrowRight: (stop + 1) % count,
      ArrowLeft: (stop + count - 1) % count,
      Home: 0,
      End: count - 1,
    };
    if (key in places) {
      event.preventDefault();
      move(places[key]);
    } else if (answer >= 1 && answer <= options.length) {
      event.preventDefault();
      press(answer - 1);
    } else if (leave && (key === 'Escape' || key === 'ArrowDown')) {
      event.preventDefault();
      event.stopPropagation();
      leave();
    } else if (leave && key.length === 1 && key !== ' ') {
      // The key itself goes on to the field, which has focus by the time it types.
      leave();
    }
  };
  const chip = (index: number) => ({
    ref: (node: HTMLButtonElement | null) => {
      buttons.current[index] = node;
    },
    tabIndex: index === stop ? 0 : -1,
    onFocus: () => setAt(index),
    onClick: () => press(index),
  });
  return (
    <div
      className={cn('br-answer-chips', className)}
      role="group"
      aria-label={label}
      onKeyDown={onKeyDown}
    >
      {options.map((option, index) => (
        <Button key={option} type="button" size="sm" variant="secondary" {...chip(index)}>
          {option}
        </Button>
      ))}
      {skip && (
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="br-ask-quiet"
          {...chip(options.length)}
        >
          Skip
        </Button>
      )}
    </div>
  );
}
