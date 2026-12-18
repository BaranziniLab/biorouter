import { useId } from 'react';
import { FilePen } from '../components/icons/app-icons';
import { Button } from '../components/ui/button';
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
