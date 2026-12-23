import { stripHiddenCharacters } from '../../utils/untrustedText';
import type { ProtectedField, ProtectedKind, ProtectedReason } from './protectedField';

/**
 * What the model is told about a protected field (BB-13): one builder for every refusal, and the
 * mark a snapshot shows in place of the value.
 *
 * A refusal says which field, why, and what to do next, because a model that is told only "no"
 * stops the whole form or looks for a way around. The field's label is page text, so it is
 * shortened, put on one line and quoted; the value is never named.
 */

/** A field the rule could not be asked about: treated as protected, and said to be unread. */
export type FieldAnswer = ProtectedField | 'unknown' | null;

export type ProtectedAct = 'type' | 'press' | 'select' | 'drag' | 'drop';

const DID_NOT: Record<ProtectedAct, string> = {
  type: 'Did not type in',
  press: 'Did not press that key in',
  select: 'Did not choose a value in',
  drag: 'Did not drag from',
  drop: 'Did not drop on',
};

const SAYS: Record<ProtectedKind, string> = {
  password: 'its label asks for a password',
  code: 'its label asks for a PIN or code',
  card: 'its label asks for payment card details',
  key: 'its label asks for an API key or token',
  masked: 'the page hides what is typed in it',
};

function because(kind: ProtectedKind, reason: ProtectedReason): string {
  switch (reason) {
    case 'password-input':
      return 'it is a password field';
    case 'was-password':
      return 'it is a password field, shown as text now';
    case 'masked-text':
      return SAYS.masked;
    case 'autocomplete-code':
      return 'the page marks it for a one time code';
    case 'autocomplete-password':
      return 'the page marks it for the password';
    case 'autocomplete-card':
      return 'the page marks it for payment card details';
    case 'beside-card':
      return 'it goes with a payment card number';
    case 'split-code':
      return 'its boxes ask for a one time code';
    case 'show-control':
      return 'a button beside it shows or hides what is typed in it';
    // The next three stand in a form where only a box that plainly asks for something else is free.
    case 'sign-in':
      return 'it may be the password box of a sign-in form';
    case 'verify-step':
      return 'the page checks a one time code here';
    case 'payment-form':
      return 'it is in a payment form and may hold card details';
    case 'says':
      return SAYS[kind];
  }
}

/** Page text as one short quoted phrase: no line breaks, control or direction characters. */
export function quotedLabel(label: string): string {
  // A line break becomes a space first, so that the words on both sides of it stay apart.
  const line = stripHiddenCharacters(label.replace(/\s/g, ' '))
    .replace(/["“”]/g, "'")
    .replace(/\s+/g, ' ')
    .trim();
  const chars = [...line];
  return chars.length === 0
    ? ''
    : `"${chars.length > 40 ? `${chars.slice(0, 39).join('')}…` : line}"`;
}

export function protectedRefusal(
  act: ProtectedAct,
  label: string,
  field: ProtectedField | 'unknown'
): string {
  const name = quotedLabel(label) || 'that field';
  if (field === 'unknown') {
    return `${DID_NOT[act]} ${name}: the page did not answer what kind of field it is. Take a new browser_snapshot and try once more. If it is refused again, fill in the other fields and ask the person to enter this one in the panel.`;
  }
  return `${DID_NOT[act]} ${name}: ${because(field.kind, field.reason)}. Only this field is blocked. Fill in the other fields, then ask the person to enter this one in the panel. Do not use another tool for it.`;
}

const FIELD_NAMES: Record<ProtectedKind, string> = {
  password: 'password field',
  code: 'PIN or code field',
  card: 'payment card field',
  key: 'API key field',
  masked: 'masked field',
};

/** What a snapshot shows where the value of any other field stands. */
export function protectedMark(field: ProtectedField | 'unknown'): string {
  if (field === 'unknown') return '[value not read]';
  return `[person fills this: ${FIELD_NAMES[field.kind]}, ${field.empty ? 'empty' : 'filled'}]`;
}
