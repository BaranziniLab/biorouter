import { useRef, useState } from 'react';
import { NumberSlider, decimalPlaces } from '../../components/ui/slider';
import { rangeOf, type NumberRange } from './check';
import type { AskField, FieldProps } from './types';

/** A number, the text typed so far while it is not one yet, or nothing. */
type Part = number | string | undefined;

const isNumber = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value);

/** A true minus sign, as charts write it, is a minus too. */
const read = (text: string): Part => {
  const typed = text.trim().replace(/^[\u2212\u2013]/, '-');
  if (!typed) return undefined;
  const number = Number(typed);
  return /^[-+.\d]/.test(typed) && Number.isFinite(number) && !/^[-+]?0x/i.test(typed)
    ? number
    : text;
};

const inside = (value: number, { min = -Infinity, max = Infinity }: NumberRange) =>
  Math.min(Math.max(value, min), max);

function stepped(value: Part, by: 1 | -1, range: NumberRange): number {
  if (!isNumber(value)) return inside(range.min ?? range.max ?? 0, range);
  const places = Math.max(decimalPlaces(range.step), decimalPlaces(value));
  return inside(Number((value + by * range.step).toFixed(places)), range);
}

interface ValueProps {
  value: Part;
  change(value: Part): void;
  range: NumberRange;
  unit?: string;
  id?: string;
  label?: string;
  describedBy?: string;
  invalid?: boolean;
}

/**
 * The exact number, with its unit beside it as one piece. Arrow Up and Down move it one step. It is
 * put inside its range when the person leaves it, never while they type.
 */
function Value({ value, change, range, unit, id, label, describedBy, invalid }: ValueProps) {
  const [typed, setTyped] = useState<string>();
  const input = useRef<HTMLInputElement>(null);
  const shown = typed ?? (value === undefined ? '' : String(value));
  return (
    <span
      className="br-field br-ask-value"
      aria-invalid={invalid || undefined}
      onPointerDown={(event) => {
        // The unit and the padding are part of the field.
        if (event.target === input.current) return;
        event.preventDefault();
        input.current?.focus();
      }}
    >
      <input
        ref={input}
        id={id}
        type="text"
        role="spinbutton"
        inputMode={range.whole && (range.min ?? -1) >= 0 ? 'numeric' : 'decimal'}
        autoComplete="off"
        size={Math.max(1, shown.length)}
        value={shown}
        aria-label={label}
        aria-describedby={describedBy}
        aria-invalid={invalid || undefined}
        aria-valuemin={range.min}
        aria-valuemax={range.max}
        aria-valuenow={isNumber(value) ? value : undefined}
        aria-valuetext={isNumber(value) && unit ? `${value} ${unit}` : undefined}
        onChange={(event) => {
          setTyped(event.target.value);
          change(read(event.target.value));
        }}
        onBlur={() => {
          setTyped(undefined);
          if (isNumber(value) && inside(value, range) !== value) change(inside(value, range));
        }}
        onKeyDown={(event) => {
          if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
          if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          event.preventDefault();
          setTyped(undefined);
          change(stepped(value, event.key === 'ArrowUp' ? 1 : -1, range));
        }}
      />
      {unit && <span aria-hidden="true">{unit}</span>}
    </span>
  );
}

const unitOf = (field: AskField) => (typeof field.unit === 'string' ? field.unit : undefined);

/** Whether the field has both ends, which is what a slider needs. */
export function hasTrack(field: AskField): boolean {
  const { min, max } = rangeOf(field);
  return min !== undefined && max !== undefined && max > min;
}

/** The track of a number with both ends, one thumb or two, filling the width it is given. */
export function Track({
  field,
  value,
  change,
  describedBy,
}: Pick<FieldProps<Part | Part[]>, 'field' | 'value' | 'change' | 'describedBy'>) {
  const { min = 0, max = 0, step } = rangeOf(field);
  const unit = unitOf(field);
  const common = {
    min,
    max,
    step,
    'aria-describedby': describedBy,
    format: (number: number) => (unit ? `${number} ${unit}` : String(number)),
  };
  const at = (part: Part, otherwise: number) =>
    isNumber(part) ? Math.min(Math.max(part, min), max) : otherwise;
  if (!Array.isArray(value) && !Array.isArray(field.value))
    return (
      <NumberSlider
        {...common}
        aria-label={field.label}
        value={at(value as Part, min)}
        onValueChange={change}
      />
    );
  const pair = Array.isArray(value) ? value : [];
  const low = at(pair[0], min);
  const high = Math.max(low, at(pair[1], max));
  return (
    <NumberSlider<readonly [number, number]>
      {...common}
      labels={[`${field.label}, from`, `${field.label}, to`]}
      value={[low, high]}
      onValueChange={change}
    />
  );
}

/**
 * A number, or a range of two. With both ends known, the label and the exact value share one line and
 * the track runs under them; without them it is the field alone.
 */
export function NumberField({
  field,
  value,
  change,
  id,
  describedBy,
  invalid,
  labelHidden,
}: FieldProps<Part | Part[]> & { labelHidden?: boolean }) {
  const range = rangeOf(field);
  const unit = unitOf(field);
  const common = { range, describedBy, invalid };
  let exact;
  if (Array.isArray(value) || Array.isArray(field.value)) {
    const pair = [0, 1].map((at) => (Array.isArray(value) ? value[at] : undefined));
    const set = (at: number) => (part: Part) => {
      const next = pair.map((was, i) => (i === at ? part : was));
      change(next.some((item) => item !== undefined) ? next : undefined);
    };
    exact = (
      <span className="br-ask-pair">
        <Value {...common} id={id} value={pair[0]} change={set(0)} label={`${field.label}, from`} />
        to
        <Value
          {...common}
          value={pair[1]}
          change={set(1)}
          unit={unit}
          label={`${field.label}, to`}
        />
      </span>
    );
  } else exact = <Value {...common} id={id} value={value} change={change} unit={unit} />;
  if (!hasTrack(field)) return exact;
  return (
    <div className="br-ask-number">
      <label htmlFor={id} className={labelHidden ? 'sr-only' : undefined}>
        {field.label}
      </label>
      {exact}
      <Track field={field} value={value} change={change} describedBy={describedBy} />
    </div>
  );
}
