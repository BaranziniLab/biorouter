import { useLayoutEffect, useRef } from 'react';
import { Input } from '../../components/ui/input';
import { Textarea } from '../../components/ui/textarea';
import type { FieldProps } from './types';

const growsByItself = () =>
  typeof CSS !== 'undefined' && !!CSS.supports?.('field-sizing', 'content');

interface TextBoxProps {
  value: string;
  change(value: string): void;
  id?: string;
  label?: string;
  labelledBy?: string;
  describedBy?: string;
  invalid?: boolean;
  placeholder?: string;
  /** Several lines: Enter is a new line. */
  long?: boolean;
  /** Takes focus when it appears, for a box the person just asked for. */
  takeFocus?: boolean;
  /** A path or an address, not words. */
  machine?: boolean;
}

/**
 * The one text box of every question. It is as tall as its words and never scrolls inside, so a
 * suggested text is always seen whole before it is sent.
 */
export function TextBox({
  value,
  change,
  id,
  label,
  labelledBy,
  describedBy,
  invalid,
  placeholder,
  long,
  takeFocus,
  machine,
}: TextBoxProps) {
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    if (takeFocus) box.current?.focus({ preventScroll: true });
  }, [takeFocus]);
  // A browser that cannot size a box by its words (`biorouter serve` in an older one).
  useLayoutEffect(() => {
    const node = box.current;
    if (!node || growsByItself()) return;
    node.style.height = 'auto';
    if (node.scrollHeight) node.style.height = node.scrollHeight + 2 + 'px';
  }, [value]);
  return (
    <Textarea
      ref={box}
      id={id}
      className="br-ask-text"
      data-long={long ? '' : undefined}
      value={value}
      placeholder={placeholder}
      aria-label={label}
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      aria-invalid={invalid || undefined}
      spellCheck={machine ? false : undefined}
      autoCorrect={machine ? 'off' : undefined}
      autoCapitalize={machine ? 'off' : undefined}
      onChange={(event) => {
        const typed = event.target.value;
        change(long ? typed : typed.replace(/\s*[\r\n]+\s*/g, ' '));
      }}
      onKeyDown={(event) => {
        // One line. What Enter does instead is up to the block around it.
        if (event.key === 'Enter' && !long) event.preventDefault();
      }}
    />
  );
}

export function TextField({ field, value, change, id, describedBy, invalid }: FieldProps<string>) {
  return (
    <TextBox
      id={id}
      value={value ?? ''}
      change={(text) => change(text || undefined)}
      describedBy={describedBy}
      invalid={invalid}
      long={field.long === true}
      placeholder={field.required ? undefined : 'Optional'}
    />
  );
}

/**
 * A day as it is written everywhere in an answer, or two of them. Not the browser's date box, which
 * follows the machine's country.
 */
export function DateField({
  field,
  value,
  change,
  id,
  describedBy,
  invalid,
}: FieldProps<string | string[]>) {
  const range = Array.isArray(value) || Array.isArray(field.value);
  const days = range ? [0, 1].map((at) => (Array.isArray(value) ? value[at] : '') ?? '') : [];
  const box = (day: string, set: (day: string) => void, name: { id?: string; label?: string }) => (
    <Input
      machine
      id={name.id}
      className="br-ask-date"
      value={day}
      inputMode="numeric"
      maxLength={10}
      placeholder="YYYY-MM-DD"
      aria-label={name.label}
      aria-describedby={describedBy}
      aria-invalid={invalid || undefined}
      onChange={(event) => set(event.target.value)}
    />
  );
  if (!range)
    return box(typeof value === 'string' ? value : '', (day) => change(day || undefined), { id });
  const set = (at: number) => (day: string) => {
    const next = days.map((was, i) => (i === at ? day : was));
    change(next.some(Boolean) ? next : undefined);
  };
  return (
    <span className="br-ask-pair">
      {box(days[0], set(0), { id, label: `${field.label}, from` })}
      to
      {box(days[1], set(1), { label: `${field.label}, to` })}
    </span>
  );
}
