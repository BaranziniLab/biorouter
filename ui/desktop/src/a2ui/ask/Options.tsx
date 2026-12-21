import { useId, useRef, useState, type ReactNode } from 'react';
import { SegmentedControl } from '../../components/ui/segmented-control';
import { Select } from '../../components/ui/Select';
import { useFigure } from '../science/figureStyle';
import { choicesOf, chosen, isOther, type Choice } from './ask';
import { Looks } from './Looks';
import { TextBox } from './TextBox';
import type { AskField, FieldProps, OtherWords } from './types';

type Picked = string | OtherWords;

export const OTHER_LABEL = 'Something else';

/** The app's 16px ring or box, drawn by the input before it. */
export function Mark({ round, some }: { round?: boolean; some?: boolean }) {
  return (
    <span className="br-ask-mark" data-round={round ? '' : undefined} aria-hidden="true">
      {!round && (
        <svg
          viewBox="0 0 10 10"
          width="10"
          height="10"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d={some ? 'M2 5h6' : 'M2 5.25 4.25 7.5 8 2.75'} />
        </svg>
      )}
    </span>
  );
}

/** One row: the mark, the words and a quiet second line. The whole row is the target. */
function Row({
  many,
  name,
  checked,
  toggle,
  describedBy,
  label,
  children,
}: {
  many?: boolean;
  name?: string;
  checked: boolean;
  toggle(): void;
  describedBy?: string;
  /** The name of the mark when the row holds a text box. */
  label?: string;
  children: ReactNode;
}) {
  return (
    <label className="br-ask-option">
      <input
        type={many ? 'checkbox' : 'radio'}
        name={name}
        checked={checked}
        aria-label={label}
        aria-describedby={describedBy}
        onChange={toggle}
      />
      <Mark round={!many} />
      {children}
    </label>
  );
}

function Swatch({ place }: { place: number }) {
  const { look } = useFigure();
  return <i className="br-ask-swatch" style={{ background: look.series[place - 1] }} />;
}

const SEGMENTS = { most: 4, letters: 28 };
const MOST_ROWS = 7;

/** Words alone, few and short enough for one line of segments. */
const fitsSegments = (choices: Choice[]) =>
  choices.length <= SEGMENTS.most &&
  choices.reduce((sum, { label }) => sum + label.length, 0) <= SEGMENTS.letters &&
  !choices.some(({ note, color }) => note || color);

/** How a choice is drawn. Only a closed one in a form is made smaller than its rows. */
export function choiceLook(
  field: AskField,
  compact: boolean
): 'looks' | 'rows' | 'segments' | 'list' {
  const choices = choicesOf(field);
  if (choices.some(({ sketch }) => sketch)) return 'looks';
  if (!compact || field.many || !field.closed) return 'rows';
  if (fitsSegments(choices)) return 'segments';
  return choices.length > MOST_ROWS ? 'list' : 'rows';
}

interface ChoiceProps extends FieldProps<Picked | Picked[]> {
  /** In a form, short closed choices are segments and long ones a list. */
  compact?: boolean;
  keepGenericChoices?: boolean;
  labelledBy?: string;
}

/** Choose one, or several. The last row is always the person's own words, unless it is closed. */
export function ChoiceField({
  field,
  value,
  change,
  id,
  describedBy,
  compact = false,
  keepGenericChoices = false,
  labelledBy,
}: ChoiceProps) {
  const name = useId();
  const many = field.many === true;
  const picked = chosen(value);
  const labels = picked.filter((item) => typeof item === 'string');
  const other = picked.find(isOther);
  const defaults = chosen(field.value);
  const choices = choicesOf(field).filter(({ label, note, value: optionValue, color, sketch }) => {
    if (!compact || field.closed || keepGenericChoices) return true;
    const generic = /^(other|something else)$/i.test(label);
    return (
      !generic ||
      !!(note || color || sketch) ||
      optionValue !== undefined ||
      labels.includes(label) ||
      defaults.includes(label)
    );
  });
  // Kept while another row is chosen, so coming back finds the words again.
  const kept = useRef('');
  // Only a person's own act moves focus into the box; a box drawn with its words does not take it.
  const [asked, setAsked] = useState(false);

  const set = (next: Picked[]) => {
    if (many) change(next);
    else change(next[next.length - 1]);
  };
  const toggle = (label: string) => {
    if (!many) return change(label);
    const on = labels.includes(label);
    const next = choices
      .map((choice) => choice.label)
      .filter((item) => (item === label ? !on : labels.includes(item)));
    set([...next, ...(other ? [other] : [])]);
  };
  const toggleOther = () => {
    setAsked(!other);
    if (other) set(labels);
    else set([...labels, { other: kept.current }]);
  };
  const write = (text: string) => {
    kept.current = text;
    set([...labels, { other: text }]);
  };

  const look = choiceLook(field, compact);
  if (look === 'segments')
    return (
      <SegmentedControl
        id={id}
        className="br-ask-segments"
        options={choices.map(({ label }) => ({ value: label, label }))}
        value={labels[0] ?? ''}
        onValueChange={change}
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
      />
    );
  if (look === 'list') {
    const options = choices.map(({ label, note }) => ({ value: label, label, note }));
    return (
      <Select
        inputId={id}
        options={options}
        value={options.find((option) => option.value === labels[0]) ?? null}
        onChange={(option) => change((option as { value: string } | null)?.value)}
        isClearable={!field.required && field.value === undefined}
        placeholder="Choose…"
        aria-labelledby={labelledBy}
        menuPlacement="auto"
        menuPortalTarget={document.body}
      />
    );
  }

  // The label the question's author would choose. In a form it is already chosen, and that says it.
  const suggested = !compact && !many ? field.value : undefined;
  return (
    <div className="br-ask-options">
      {look === 'looks' ? (
        <Looks
          choices={choices}
          many={many}
          name={name}
          picked={labels}
          toggle={toggle}
          describedBy={describedBy}
        />
      ) : (
        choices.map(({ label, note, color }) => (
          <Row
            key={label}
            many={many}
            name={name}
            checked={labels.includes(label)}
            toggle={() => toggle(label)}
            describedBy={describedBy}
          >
            <span>
              {color && <Swatch place={color} />}
              {label}
              {suggested === label && <em>Suggested</em>}
              {note && <small>{note}</small>}
            </span>
          </Row>
        ))
      )}
      {!field.closed && (
        <Row
          many={many}
          name={name}
          checked={!!other}
          toggle={toggleOther}
          describedBy={describedBy}
          label={OTHER_LABEL}
        >
          {other ? (
            <TextBox
              value={other.other}
              change={write}
              label={OTHER_LABEL}
              describedBy={describedBy}
              placeholder="Your answer"
              takeFocus={asked}
            />
          ) : (
            <span className="br-ask-other">{OTHER_LABEL}</span>
          )}
        </Row>
      )}
    </div>
  );
}

/** Yes or no, as one box with its words beside it. */
export function BooleanField({ field, value, change, describedBy }: FieldProps<boolean>) {
  return (
    <Row
      many
      checked={value === true}
      toggle={() => change(value !== true)}
      describedBy={describedBy}
    >
      <span>{field.label}</span>
    </Row>
  );
}
