import { cellText, choicesOf, chosen, isOther, shownFields, tableOf } from './ask';
import { record } from '../data';
import type { Answer, Ask, AskField } from './types';

/**
 * The words of an answer: what the person's message says, what a terminal shows and what the model
 * reads. `biorouter-mcp`'s `a2ui/answer.rs` writes the same words from the same cases.
 *
 * Nothing is sent that was not on the screen. An empty field, a field its `when` hides and a field
 * behind **More options** that was never opened are left out: the model knows what it suggested.
 */

const trimmed = (value: unknown) => (typeof value === 'string' ? value.trim() : '');

/** Names in one line. A name with a comma of its own asks for a stronger mark between them. */
const list = (names: string[]) =>
  names.join(names.some((name) => name.includes(',')) ? '; ' : ', ');

function choiceNames(field: AskField, value: unknown): string[] {
  const picked = chosen(value);
  const order = choicesOf(field).map(({ label }) => label);
  return [
    ...order.filter((label) => picked.includes(label)),
    ...picked.filter(isOther).map(({ other }) => other.trim()),
  ].filter(Boolean);
}

const numberWords = (value: unknown) =>
  typeof value === 'number' && Number.isFinite(value) ? String(value) : trimmed(value);

/** One value or two, with the unit after the last. Empty while a part of it is missing. */
function span(value: unknown, part: (value: unknown) => string, unit?: unknown): string {
  const parts = (Array.isArray(value) ? value : [value]).map(part);
  if (parts.some((text) => !text)) return '';
  return parts.join(' to ') + (typeof unit === 'string' && unit ? ' ' + unit : '');
}

/** The changed cells of a table to fix, in the order of the table. */
export function changedCells(field: AskField, value: unknown) {
  const { columns, rows, edit } = tableOf(field);
  const cells = record(value) ? value : {};
  return rows.flatMap((row) => {
    const now = cells[row[0]];
    if (!record(now)) return [];
    return edit.flatMap((column) => {
      const typed = now[column];
      const was = row[columns.indexOf(column)] ?? '';
      const text = trimmed(typed);
      return typeof typed !== 'string' || text === was ? [] : [{ row: row[0], column, text }];
    });
  });
}

/** What a field says after its label. Empty when there is nothing to say. */
export function fieldWords(field: AskField, value: unknown): string {
  switch (field.type) {
    case 'choice':
      return list(choiceNames(field, value));
    case 'number':
      return span(value, numberWords, field.unit);
    case 'date':
      return span(value, trimmed);
    case 'boolean':
      return typeof value === 'boolean' ? cellText(value) : '';
    case 'table':
      return Array.isArray(value) ? list(value.map(cellText)) : '';
    default:
      return trimmed(value);
  }
}

/** One question with nothing beside it: its answer is the whole message. */
const isAlone = (ask: Ask) => ask.kind === 'question' && ask.fields.length === 1;

/** The answer to a question alone. Names with a comma of their own stand one to a line. */
function aloneWords(field: AskField, value: unknown): string {
  const names = choiceNames(field, value);
  return names.join(names.some((name) => name.includes(',')) ? '\n' : ', ');
}

const isCorrected = (field: AskField) => field.type === 'table' && tableOf(field).edit.length > 0;

const changeLines = (field: AskField, value: unknown) =>
  changedCells(field, value).map(
    ({ row, column, text }) => `${row}, ${column}: ${text || 'empty'}`
  );

function lines(field: AskField, value: unknown): string[] {
  if (isCorrected(field)) {
    const changes = changeLines(field, value);
    return changes.length ? changes : [field.label + ': no changes'];
  }
  const words = fieldWords(field, value);
  return words ? [`${field.label}: ${words}`] : [];
}

/**
 * The same words field by field, for a call that waits: it puts them together itself, so a question
 * alone gives what the person's own message would say.
 */
export function wordsByField(ask: Ask, answer: Answer): Record<string, string> {
  const alone = isAlone(ask);
  return Object.fromEntries(
    shownFields(ask, answer).flatMap((field) => {
      const value = answer.values[field.name];
      const words = isCorrected(field)
        ? changeLines(field, value).join('\n') || 'no changes'
        : alone
          ? aloneWords(field, value)
          : fieldWords(field, value);
      return words ? [[field.name, words]] : [];
    })
  );
}

export function answerWords(ask: Ask, answer: Answer): string {
  const fields = shownFields(ask, answer);
  if (ask.kind === 'question') {
    if (isAlone(ask)) return aloneWords(fields[0], answer.values[fields[0].name]);
    return fields
      .flatMap((field) => {
        const words = fieldWords(field, answer.values[field.name]);
        return words ? [`${field.label} ${words}`] : [];
      })
      .join('\n');
  }
  return fields.flatMap((field) => lines(field, answer.values[field.name])).join('\n');
}

/** Whether **Something else** is used: the person's own words, which are sent as a message. */
export function hasFreeWords(ask: Ask, answer: Answer): boolean {
  return shownFields(ask, answer).some(
    (field) => field.type === 'choice' && chosen(answer.values[field.name]).some(isOther)
  );
}

/** What the person sees of one control's value: the number with its unit, or the chosen label. */
export function controlWords(field: AskField, value: unknown): string {
  if (field.type !== 'choice') return fieldWords(field, value);
  const choices = choicesOf(field);
  return (
    choices.find((choice) => choice.value === value || choice.label === String(value))?.label ?? ''
  );
}

/** The message of **Use these values**, one line for each control. */
export function controlsWords(
  title: string,
  fields: AskField[],
  values: Record<string, unknown>
): string {
  const name = title.length > 80 ? title.slice(0, 79).trimEnd() + '…' : title;
  return [
    name ? `Use these values in “${name}”` : 'Use these values',
    ...fields.map((field) => `${field.label}: ${controlWords(field, values[field.name])}`),
  ].join('\n');
}
