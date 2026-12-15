import { record } from '../data';
import type { Component } from '../protocol';
import { plainText } from '../plainText';
import {
  SKETCHES,
  type Answer,
  type Ask,
  type AskField,
  type Option,
  type OtherWords,
  type Sketch,
} from './types';

/** An option with every part named, as the parts draw it. */
export interface Choice {
  label: string;
  note?: string;
  value?: string | number;
  color?: number;
  sketch?: Sketch;
}

export const choiceOf = (option: Option): Choice =>
  typeof option === 'object' ? option : { label: String(option), value: option };

export function choicesOf(field: AskField): Choice[] {
  return Array.isArray(field.options) ? (field.options as Option[]).map(choiceOf) : [];
}

export const isOther = (value: unknown): value is OtherWords =>
  record(value) && typeof value.other === 'string';

/** The chosen entries of a choice, in one list whether one or several may be chosen. */
export function chosen(value: unknown): Array<string | OtherWords> {
  const list = Array.isArray(value) ? value : [value];
  return list.filter((item) => typeof item === 'string' || isOther(item));
}

/** The label a suggested or bound value stands for: the label itself, or an option's `value`. */
export function labelFor(choices: Choice[], value: unknown): string | undefined {
  if (typeof value !== 'string' && typeof value !== 'number') return undefined;
  const text = String(value);
  return (
    choices.find((choice) => choice.label === text) ??
    choices.find((choice) => choice.value === value || choice.label === plainText(text))
  )?.label;
}

/** A table cell as it is shown, and sent. */
export const cellText = (cell: unknown): string =>
  cell == null ? '' : typeof cell === 'boolean' ? (cell ? 'Yes' : 'No') : String(cell);

export function tableOf(field: AskField): { columns: string[]; rows: string[][]; edit: string[] } {
  const list = (value: unknown) => (Array.isArray(value) ? value : []);
  return {
    columns: list(field.columns).map(cellText),
    rows: list(field.rows).map((row) => list(row).map(cellText)),
    edit: list(field.edit).map(cellText),
  };
}

const TYPES = ['choice', 'number', 'text', 'boolean', 'date', 'table', 'file'] as const;

const words = (value: unknown, long?: boolean) =>
  typeof value === 'string' ? plainText(value, long) || undefined : undefined;

function cleanOption(option: unknown): Choice | undefined {
  if (typeof option === 'number') return { label: String(option), value: option };
  const raw = typeof option === 'string' ? { label: option } : option;
  const label = record(raw) ? words(raw.label) : undefined;
  if (!label || !record(raw)) return undefined;
  const { value, color, sketch } = raw;
  return {
    label,
    note: words(raw.note),
    value: typeof value === 'string' || typeof value === 'number' ? value : undefined,
    color: typeof color === 'number' && color >= 1 && color <= 6 ? color : undefined,
    sketch: SKETCHES.find((name) => name === sketch),
  };
}

/** One catalog field with every word it shows cleaned. `undefined` for anything that is not one. */
export function cleanField(raw: unknown): AskField | undefined {
  if (!record(raw) || typeof raw.name !== 'string') return undefined;
  const label = words(raw.label);
  const type = TYPES.find((name) => name === raw.type);
  if (!label || !type) return undefined;
  const field: AskField = {
    ...raw,
    name: raw.name,
    label,
    type,
    help: words(raw.help),
  };
  if (field.type === 'choice') {
    const options = Array.isArray(raw.options) ? raw.options.map(cleanOption) : [];
    const seen = new Set<string>();
    const choices = options.filter((choice): choice is Choice => {
      if (!choice || seen.has(choice.label)) return false;
      return !!seen.add(choice.label);
    });
    field.options = choices;
    if (Array.isArray(raw.value)) {
      const suggested = raw.value.map((value) => labelFor(choices, value));
      field.value = choices.map((c) => c.label).filter((name) => suggested.includes(name));
    } else if (!record(raw.value)) field.value = labelFor(choices, raw.value);
  } else if (field.type === 'number') field.unit = words(raw.unit);
  else if (field.type === 'text') field.value = words(raw.value, raw.long === true);
  else if (field.type === 'file') field.value = words(raw.value);
  else if (field.type === 'table') {
    const clean = (cell: unknown) => (typeof cell === 'string' ? plainText(cell) : cell);
    const each = (list: unknown) => (Array.isArray(list) ? list.map(clean) : undefined);
    field.columns = each(raw.columns);
    field.rows = Array.isArray(raw.rows) ? raw.rows.map(each) : [];
    field.edit = each(raw.edit);
    field.value = each(raw.value);
  }
  return field;
}

/** The components of a surface in the order they are drawn. */
export function inOrder(root: Component, all: Map<string, Component>): Component[] {
  const found: Component[] = [];
  const seen = new Set<string>();
  const visit = (id: unknown) => {
    if (Array.isArray(id)) return id.forEach(visit);
    const component = typeof id === 'string' ? all.get(id) : undefined;
    if (!component || seen.has(component.id)) return;
    seen.add(component.id);
    found.push(component);
    visit(component.child);
    visit(component.children);
  };
  if (all.has(root.id)) visit(root.id);
  else found.push(root);
  return found;
}

/**
 * The surface's one ask, or `undefined` when it asks nothing. `key` is the component's id, unique in
 * its surface only: a caller that shows several surfaces puts its own message and block before it.
 */
export function askFromSurface(root: Component, all: Map<string, Component>): Ask | undefined {
  const parts = inOrder(root, all);
  const form = parts.find((part) => part.component === 'Form');
  if (form) {
    const fields = Array.isArray(form.fields) ? form.fields.map(cleanField) : [];
    const kept = fields.filter((field) => field !== undefined);
    if (!kept.length) return undefined;
    return {
      key: form.id,
      title: words(form.title),
      note: words(form.note),
      fields: kept,
      kind: 'form',
    };
  }
  const fields = parts
    .filter((part) => part.component === 'Question')
    .slice(0, 3)
    .map((part) =>
      cleanField({
        name: part.id,
        label: part.question,
        type: 'choice',
        options: part.options,
        value: part.value,
        many: part.many,
        closed: part.closed,
        help: part.note,
        required: true,
      })
    )
    .filter((field) => field !== undefined);
  if (!fields.length) return undefined;
  return { key: fields.map((field) => field.name).join('+'), fields, kind: 'question' };
}

/** What a field holds before anyone touches it: the value its author suggested. */
export function startValue(field: AskField): unknown {
  const { value } = field;
  switch (field.type) {
    case 'boolean':
      return value === true;
    case 'table':
      if (tableOf(field).edit.length) return {};
      return Array.isArray(value) ? value.map(cellText) : [];
    case 'choice':
      return value ?? (field.many ? [] : undefined);
    default:
      return value;
  }
}

export function startAnswer(ask: Ask): Answer {
  const values: Answer['values'] = Object.create(null);
  for (const field of ask.fields) {
    const value = startValue(field);
    if (value !== undefined) values[field.name] = value;
  }
  return { values, moreOpened: false };
}

/** Whether `when` lets a field show, given the fields that are showing before it. */
function shows(field: AskField, ask: Ask, answer: Answer, shown: Set<string>): boolean {
  const { when } = field;
  if (!record(when) || typeof when.name !== 'string') return true;
  const source = ask.fields.find((other) => other.name === when.name);
  if (!source || !shown.has(source.name)) return false;
  const value = answer.values[source.name];
  if (source.type !== 'choice') return value === when.is;
  return chosen(value).includes(labelFor(choicesOf(source), when.is) ?? '');
}

/**
 * The fields on the screen, in order. A field that waits for another answer is there only with that
 * answer, and a `more` field only once **More options** was opened.
 */
export function shownFields(ask: Ask, answer: Answer): AskField[] {
  const shown = new Set<string>();
  return ask.fields.filter((field) => {
    if (field.more === true && !answer.moreOpened) return false;
    if (!shows(field, ask, answer, shown)) return false;
    return !!shown.add(field.name);
  });
}

// Words for what is hard to undo, in the forms a question uses them. "Post-treatment" is a time.
const HARD_TO_UNDO =
  /\b(?:delet(?:e[sd]?|ing|ions?)|remov(?:e[sd]?|ing|al)|eras(?:e[sd]?|ing)|overwr(?:ites?|iting|itten|ote)|replac(?:e[sd]?|ing)|reset(?:s|ting)?|drop(?:s|ped|ping)?|sen(?:ds?|ding|t)|e-?mail(?:s|ed|ing)?|post(?:s|ed|ing)?(?![-\u2010\u2011])|publish(?:es|ed|ing)?|submit(?:s|ted|ting)?|pa(?:ys?|ying|id)|buy(?:s|ing)?|bought)\b/iu;

/**
 * Whether the answers are buttons that reply at once: one question, one answer, few short words, and
 * nothing that is hard to undo. This only picks the look; what a tool may do is asked for elsewhere.
 */
export function isChips(ask: Ask): boolean {
  if (ask.kind !== 'question' || ask.fields.length !== 1 || ask.server || ask.note) return false;
  const [field] = ask.fields;
  if (field.type !== 'choice' || field.many || field.help) return false;
  const choices = choicesOf(field);
  if (choices.length < 2 || choices.length > 5) return false;
  if (
    choices.some(({ label, note, color, sketch }) => label.length > 28 || note || color || sketch)
  )
    return false;
  if (choices.reduce((sum, { label }) => sum + label.length, 0) > 90) return false;
  return ![field.label, ...choices.map(({ label }) => label)].some((text) =>
    HARD_TO_UNDO.test(text)
  );
}
