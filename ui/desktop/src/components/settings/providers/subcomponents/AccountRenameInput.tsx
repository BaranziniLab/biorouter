import { useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { cleanAccountName } from '../accountName';

/**
 * The in-place editor for an account's name on its row, like a chat's rename in the sidebar:
 * it opens with the name selected, Enter (or a blur) saves and Escape cancels.
 *
 * A save can be refused (a name that breaks the rule, or one the provider already has): the
 * refusal shows under the field and the field stays open, so the person can fix it or press
 * Escape. An unchanged name closes without asking the daemon anything.
 */
export function AccountRenameInput({
  initial,
  placeholder,
  label,
  onSave,
  onDone,
}: {
  /** The name the account has now, or empty for an unnamed one. */
  initial: string;
  /** What an unnamed account reads by (its alias, or the provider's name). */
  placeholder?: string;
  /** The field's accessible name: "Name for Claude Code (Lab)". */
  label: string;
  /** Save the name; resolves to the refusal to show, or `null` once it is saved. */
  onSave: (name: string) => Promise<string | null>;
  /** Close the editor: after a save, an Escape or an unchanged name. */
  onDone: () => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // A save in flight: a blur while the field is disabled must not send a second one.
  const savingRef = useRef(false);
  // An Escape, or a save that went through, settles the editor; a blur after it is ignored.
  const settled = useRef(false);

  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    input.focus();
    input.select();
  }, []);

  const commit = async () => {
    if (settled.current || savingRef.current) return;
    if (cleanAccountName(value) === cleanAccountName(initial)) {
      settled.current = true;
      onDone();
      return;
    }
    savingRef.current = true;
    setSaving(true);
    const refusal = await onSave(value);
    savingRef.current = false;
    setSaving(false);
    if (refusal) {
      setError(refusal);
      inputRef.current?.focus();
      return;
    }
    settled.current = true;
    onDone();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    // The row and the list behind it never see a key typed here.
    event.stopPropagation();
    if (event.key === 'Enter') {
      if (event.nativeEvent.isComposing) return;
      event.preventDefault();
      void commit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      settled.current = true;
      onDone();
    }
  };

  return (
    <span
      className="flex min-w-0 flex-1 flex-col gap-0.5"
      data-row-no-toggle
      onClick={(event) => event.stopPropagation()}
    >
      <input
        ref={inputRef}
        type="text"
        className="br-provider-rename-input text-label"
        value={value}
        placeholder={placeholder}
        aria-label={label}
        aria-invalid={error ? true : undefined}
        spellCheck={false}
        autoComplete="off"
        disabled={saving}
        onChange={(event) => {
          setValue(event.target.value);
          setError(null);
        }}
        onKeyDown={onKeyDown}
        onBlur={() => {
          // A refusal keeps the field open; a blur does not ask again.
          if (!error) void commit();
        }}
      />
      {error ? (
        <span role="alert" className="text-supporting text-text-danger">
          {error}
        </span>
      ) : null}
    </span>
  );
}
