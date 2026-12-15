import { Fragment, useLayoutEffect } from 'react';
import { PREVIEW_COPY } from '../copy';
import { PreviewTip } from './panelControls';
import type { LocationField as Field } from './useLocationField';

/** How the place reads at rest. */
export type LocationText =
  /** A file or a folder: the names down to it. */
  | { kind: 'path'; parts: string[] }
  | { kind: 'address'; host: string; path: string }
  /** A figure, an application, the decisions: the tab above says its name, so the bar does not. */
  | { kind: 'named' };

function AtRest({ text }: { text: LocationText }) {
  if (text.kind === 'named') return null;
  if (text.kind === 'address') {
    return (
      <>
        <span className="br-panel-location__name">{text.host}</span>
        {text.path && <span className="br-panel-location__rest">{text.path}</span>}
      </>
    );
  }
  const folders = text.parts.slice(0, -1);
  return (
    <>
      {folders.length > 0 && (
        <span className="br-panel-location__folders">
          <span className="br-panel-location__rest">
            {folders.map((folder, index) => (
              <Fragment key={index}>
                {index > 0 && ' / '}
                <bdi>{folder}</bdi>
              </Fragment>
            ))}
          </span>
          <span> / </span>
        </span>
      )}
      <span className="br-panel-location__name">
        <bdi>{text.parts[text.parts.length - 1]}</bdi>
      </span>
    </>
  );
}

/**
 * Where the tab is (panel.md 9): plain text at rest, and one click, Enter or ⌘L from being a field
 * with the whole path or address selected. An empty tab has the field from the start.
 */
export function LocationField({
  field,
  text,
  full,
  isStart,
  placeholder,
}: {
  field: Field;
  text: LocationText;
  /** The whole path or address. Null where the place can only be read. */
  full: string | null;
  isStart: boolean;
  placeholder: string;
}) {
  if (field.editing) {
    return <LocationInput field={field} isStart={isStart} placeholder={placeholder} />;
  }
  if (full === null) {
    return (
      <span
        className="br-panel-location text-body"
        data-testid="panel-location"
        data-location={text.kind}
      >
        <AtRest text={text} />
      </span>
    );
  }
  return (
    <PreviewTip content={full} side="top">
      <button
        type="button"
        className="br-panel-location br-panel-location--edit text-body no-drag"
        data-testid="panel-location"
        data-location={text.kind}
        aria-label={PREVIEW_COPY.editLocation(full)}
        onClick={() => field.edit()}
      >
        <AtRest text={text} />
      </button>
    </PreviewTip>
  );
}

function LocationInput({
  field,
  isStart,
  placeholder,
}: {
  field: Field;
  isStart: boolean;
  placeholder: string;
}) {
  const { inputRef } = field;
  // An edit starts with everything selected, so typing replaces it. An empty tab's field takes the
  // focus only when a person opened the tab (`panelFocus.ts`).
  useLayoutEffect(() => {
    if (isStart) return;
    inputRef.current?.focus({ preventScroll: true });
    inputRef.current?.select();
  }, [inputRef, isStart]);
  const listed = field.typed !== null;
  return (
    <input
      ref={inputRef}
      type="text"
      role="combobox"
      className="br-panel-location__input text-body no-drag"
      data-testid="panel-location-input"
      aria-label={PREVIEW_COPY.location}
      aria-expanded={listed}
      aria-controls={listed ? field.listId : undefined}
      aria-autocomplete="list"
      aria-activedescendant={field.activeRow ?? undefined}
      aria-describedby={field.refused ? `${field.listId}-refused` : undefined}
      placeholder={placeholder}
      value={field.text}
      onChange={(event) => field.change(event.target.value)}
      onKeyDown={field.onKeyDown}
      onBlur={(event) => field.onBlur(event.relatedTarget)}
      spellCheck={false}
      autoComplete="off"
      autoCapitalize="off"
      autoCorrect="off"
    />
  );
}

/** Why nothing opened, under the field. */
export function LocationRefusal({ field }: { field: Field }) {
  return (
    <p
      id={`${field.listId}-refused`}
      role="status"
      className="br-panel-refusal"
      data-testid="panel-location-refused"
    >
      {field.refused}
    </p>
  );
}
