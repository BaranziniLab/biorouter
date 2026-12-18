import { useId, useState } from 'react';
import { Button } from '../../components/ui/button';
import { SegmentedControl } from '../../components/ui/segmented-control';
import { Select } from '../../components/ui/Select';
import { controlWords } from './answerWords';
import { choicesOf, cleanField } from './ask';
import { hasTrack, NumberField, Track } from './NumberField';
import { BooleanField, choiceLook } from './Options';
import type { AskField } from './types';
import './ask.css';

/** One control: its name and its value on a line, what moves it under them. */
function Control({
  field: given,
  value,
  change,
}: {
  field: AskField;
  value: unknown;
  change(value: unknown): void;
}) {
  const id = useId();
  // The raw value is a path. The number it led to first says how finely the control should move.
  const [first] = useState(value);
  const field = { ...given, value: first };
  if (field.type === 'boolean')
    return (
      <div className="br-ask-control">
        <BooleanField field={field} value={value === true} change={change} id={id} />
      </div>
    );
  if (field.type === 'choice') {
    const choices = choicesOf(field);
    const label = controlWords(field, value);
    const options = choices.map((choice) => ({ value: choice.label, label: choice.label }));
    // A chart reads the option's `value`; the person reads its label.
    const pick = (next: string) => {
      const choice = choices.find((item) => item.label === next);
      if (choice) change(choice.value ?? choice.label);
    };
    return (
      <div className="br-ask-control">
        <span id={id}>{field.label}</span>
        {choiceLook({ ...field, closed: true }, true) === 'segments' ? (
          <SegmentedControl
            options={options}
            value={label}
            onValueChange={pick}
            aria-labelledby={id}
          />
        ) : (
          <Select
            className="br-ask-control-list"
            options={options}
            value={options.find((option) => option.value === label) ?? null}
            onChange={(option) => pick((option as { value: string } | null)?.value ?? '')}
            aria-labelledby={id}
            menuPlacement="auto"
            menuPortalTarget={document.body}
          />
        )}
      </div>
    );
  }
  if (!hasTrack(field)) {
    return (
      <div className="br-ask-control">
        <label htmlFor={id}>{field.label}</label>
        <NumberField
          id={id}
          field={field}
          value={value as number}
          // A chart cannot be drawn with half a number: it keeps the last whole one.
          change={(next) => typeof next === 'number' && change(next)}
        />
      </div>
    );
  }
  return (
    <div className="br-ask-control" data-track="">
      <span aria-hidden="true">{field.label}</span>
      <output aria-hidden="true">{controlWords(field, value)}</output>
      <Track field={field} value={value as number} change={change} />
    </div>
  );
}

/**
 * The controls under a figure. They change what the figure shows at once, here: nothing is sent and
 * no model is asked. **Use these values** appears once something was moved, in a place kept for it, so
 * nothing jumps. Without `use` (history, a shared chat) the controls still move the figure.
 */
export function ControlsRow({
  fields: given,
  values,
  change,
  use,
}: {
  fields: AskField[];
  values: Record<string, unknown>;
  change(name: string, value: unknown): void;
  use?(): void;
}) {
  const [moved, setMoved] = useState(false);
  const fields = given.map(cleanField).filter((field) => field !== undefined);
  return (
    <div className="br-ask-controls" role="group" aria-label="Figure controls">
      {fields.map((field) => (
        <Control
          key={field.name}
          field={field}
          value={values[field.name]}
          change={(value) => {
            setMoved(true);
            change(field.name, value);
          }}
        />
      ))}
      {use && (
        <Button
          type="button"
          variant="secondary"
          className="br-ask-use"
          data-off={moved ? undefined : ''}
          onClick={() => {
            // Sent once for each move: the same values again say nothing new.
            setMoved(false);
            use();
          }}
        >
          Use these values
        </Button>
      )}
    </div>
  );
}
