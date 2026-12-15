import { useId, useState } from 'react';
import { FilePen } from '../components/icons/app-icons';
import { Checkbox } from '../components/ui/Checkbox';
import CustomRadio from '../components/ui/CustomRadio';
import { Select } from '../components/ui/Select';
import { Button } from '../components/ui/button';
import { Input } from '../components/ui/input';
import type { Component } from './protocol';
import { usePartStyle } from './science/useLook';

export type Draft = (
  message: string,
  name: string,
  context: Record<string, unknown>,
  mode?: 'review'
) => void;
type Option = { label: string; value: string };
export type FieldValue = string | boolean;

type DraftField = { label: string; value: FieldValue };

export function displayField(item: Component): DraftField {
  const label = item.label as string;
  if (item.component === 'CheckBox') return { label, value: item.value === true };
  if (item.component === 'ChoicePicker') {
    const choice = (item.options as Option[]).find((option) => option.value === item.value);
    return { label, value: choice?.label ?? '' };
  }
  return { label, value: typeof item.value === 'string' ? item.value : '' };
}

interface FieldProps {
  item: Component;
  readOnly: boolean;
  guideId: string;
  update: (value: FieldValue) => void;
}

export function SurfaceField({ item, readOnly, update, guideId }: FieldProps) {
  const id = useId();
  const label = item.label as string;
  if (item.component === 'CheckBox') {
    return (
      <label className="br-a2ui-check">
        <Checkbox
          aria-describedby={guideId}
          checked={item.value === true}
          disabled={readOnly}
          onChange={(e) => update(e.currentTarget.checked)}
        />
        <bdi>{label}</bdi>
      </label>
    );
  }
  const options = item.options as Option[] | undefined;
  return (
    <div className="br-a2ui-field">
      <label htmlFor={id}>
        <bdi>{label}</bdi>
      </label>
      {options ? (
        <Select
          inputId={id}
          options={options}
          value={options.find((option) => option.value === item.value) ?? null}
          isDisabled={readOnly}
          isSearchable={options.length > 8}
          menuPlacement="auto"
          menuPortalTarget={typeof document === 'undefined' ? null : document.body}
          placeholder="Choose an option"
          onChange={(choice) => {
            if (choice) update((choice as Option).value);
          }}
        />
      ) : (
        <Input
          id={id}
          type="text"
          readOnly={readOnly}
          autoComplete="off"
          aria-describedby={guideId}
          spellCheck={false}
          maxLength={4096}
          value={typeof item.value === 'string' ? item.value : ''}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.nativeEvent.isComposing) event.preventDefault();
          }}
          onChange={(event) => update(event.currentTarget.value)}
        />
      )}
    </div>
  );
}

interface ControlProps {
  item: Component;
  draft?: Draft;
}

export function DraftButton({
  item,
  child,
  draft,
  fields,
}: ControlProps & { child: Component; fields: DraftField[] }) {
  const fieldNoteId = useId();
  const style = usePartStyle(item);
  const label = child.text as string;
  const { event } = item.action as {
    event: { name: string; context?: Record<string, string | number | boolean> };
  };
  const context = event.context ?? {};
  const values = Object.entries(context);
  function prepareReply() {
    const lines = [label];
    for (const field of fields) {
      lines.push(field.label + ' = ' + (field.value === '' ? '(empty)' : String(field.value)));
    }
    draft?.(lines.join('\n'), event.name, context);
  }
  return (
    <div className="br-a2ui-proposal" style={style}>
      <p dir="auto">{label}</p>
      {values.length > 0 && (
        <dl className="br-a2ui-context">
          {values.map(([key, value]) => (
            <div key={key}>
              <dt>
                <bdi>{key}</bdi>
              </dt>
              <dd dir="auto">{value === '' ? 'Empty' : String(value)}</dd>
            </div>
          ))}
        </dl>
      )}
      {draft && fields.length > 0 && (
        <span className="br-a2ui-guide" id={fieldNoteId}>
          The draft includes all form fields in this response.
        </span>
      )}
      {draft && (
        <Button
          type="button"
          variant="secondary"
          size="sm"
          aria-label={'Draft reply for ' + label}
          aria-describedby={fields.length ? fieldNoteId : undefined}
          onClick={prepareReply}
        >
          <FilePen aria-hidden />
          Draft reply
        </Button>
      )}
    </div>
  );
}

export function ReplyChoices({ item, draft }: ControlProps) {
  const id = useId();
  const question = item.question as string;
  const choices = item.choices as Option[];
  const [value, setValue] = useState<string>();
  const selected = choices.find((choice) => choice.value === value);
  return (
    <fieldset className="br-a2ui-choices">
      <legend>
        <bdi>{question}</bdi>
      </legend>
      <div className="br-a2ui-options">
        {choices.map((choice, index) => (
          <CustomRadio
            key={choice.value}
            id={id + '-' + index}
            name={id}
            label={<bdi>{choice.label}</bdi>}
            checked={choice.value === value}
            value={choice.value}
            disabled={!draft}
            onChange={() => setValue(choice.value)}
          />
        ))}
      </div>
      {draft && (
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={!selected}
          onClick={() =>
            selected &&
            draft(selected.label, 'choose', {
              question,
              label: selected.label,
              value: selected.value,
            })
          }
        >
          <FilePen aria-hidden />
          Draft reply
        </Button>
      )}
    </fieldset>
  );
}
