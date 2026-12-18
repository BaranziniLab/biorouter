import { decimalPlaces } from '../../components/ui/slider';
import { record } from '../data';
import { chosen, isOther, shownFields, tableOf } from './ask';
import { answerWords, fieldWords } from './answerWords';
import { MAX_ANSWER_BYTES, type Answer, type Ask, type AskField } from './types';

const real = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value);

export interface NumberRange {
  min?: number;
  max?: number;
  /** What an arrow key moves by. */
  step: number;
  /** Only whole numbers fit. */
  whole: boolean;
}

/**
 * A number field's range and step. A step nobody gave is one, or about a hundredth of the range in a
 * round number (1, 2 or 5), and never coarser than the suggested value itself is written.
 */
export function rangeOf(field: AskField): NumberRange {
  const min = real(field.min) ? field.min : undefined;
  const max = real(field.max) ? field.max : undefined;
  const given = real(field.step) && field.step > 0 ? field.step : undefined;
  if (given !== undefined)
    return { min, max, step: given, whole: Number.isInteger(given) && Number.isInteger(min ?? 0) };
  const written = [min, max, ...(Array.isArray(field.value) ? field.value : [field.value])].filter(
    real
  );
  const finest = Math.max(0, ...written.map(decimalPlaces));
  let step = 10 ** -finest;
  if (min !== undefined && max !== undefined && max > min) {
    const share = (max - min) / 100;
    const power = 10 ** Math.floor(Math.log10(share));
    const round = [1, 2, 5, 10].find((n) => n * power >= share * 0.999) ?? 10;
    const nice = Number((round * power).toPrecision(1));
    step = finest ? Math.min(nice, step) : max - min >= 2 ? Math.max(1, nice) : nice;
  }
  return { min, max, step, whole: false };
}

/** What a number must be, as the line under the field says it. */
function bounds({ min, max }: NumberRange): string {
  if (min !== undefined && max !== undefined) return `Enter ${min} to ${max}.`;
  if (min !== undefined) return `Enter ${min} or more.`;
  return `Enter ${max} or less.`;
}

function isDate(text: string): boolean {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
  if (!match) return false;
  const [year, month, day] = match.slice(1).map(Number);
  // A day that does not exist rolls over into the next month.
  const date = new Date(Date.UTC(2000, month - 1, day));
  date.setUTCFullYear(year, month - 1, day);
  return date.getUTCMonth() === month - 1 && date.getUTCDate() === day;
}

function numberProblem(field: AskField, value: unknown): string | undefined {
  const pair = Array.isArray(value) ? value : [value];
  const empty = pair.filter((part) => part === undefined || part === '');
  if (empty.length === pair.length) return field.required ? 'Enter a number.' : undefined;
  if (!pair.every(real)) return 'Enter a number.';
  const range = rangeOf(field);
  const outside = pair.some(
    (part) =>
      (range.min !== undefined && part < range.min) || (range.max !== undefined && part > range.max)
  );
  if (outside) return bounds(range);
  if (range.whole && !pair.every(Number.isInteger)) return 'Enter a whole number.';
  if (pair.length === 2 && pair[0] > pair[1]) return 'Put the smaller number first.';
  return undefined;
}

function dateProblem(field: AskField, value: unknown): string | undefined {
  const pair = (Array.isArray(value) ? value : [value]).map((part) =>
    typeof part === 'string' ? part.trim() : ''
  );
  if (pair.every((part) => !part) && !field.required) return undefined;
  if (!pair.every(isDate)) return 'Enter a date like 2026-11-02.';
  return pair.length === 2 && pair[0] > pair[1] ? 'Put the earlier date first.' : undefined;
}

function textProblem(field: AskField, value: unknown): string | undefined {
  const text = typeof value === 'string' ? value.trim() : '';
  if (!text) return field.required ? 'Fill this in.' : undefined;
  const { minLength, maxLength, format } = field;
  if (real(minLength) && text.length < minLength) return `Write at least ${minLength} characters.`;
  if (real(maxLength) && text.length > maxLength) return `Keep it to ${maxLength} characters.`;
  if (format === 'email' && !/^[^\s@]+@[^\s@]+$/.test(text)) return 'Enter an email address.';
  if (format === 'uri' && !URL.canParse(text)) return 'Enter a full address, with https://.';
  if (format === 'date-time' && !(/^\d{4}-\d{2}-\d{2}T/.test(text) && !isNaN(Date.parse(text))))
    return 'Enter a date and time like 2026-11-02T09:30:00Z.';
  return undefined;
}

function choiceProblem(field: AskField, value: unknown): string | undefined {
  const picked = chosen(value);
  if (picked.some((item) => isOther(item) && !item.other.trim())) return 'Write your answer.';
  const least = real(field.minItems) ? field.minItems : field.required ? 1 : 0;
  if (picked.length < least) {
    if (!field.many) return 'Choose one.';
    return least === 1 ? 'Choose at least one.' : `Choose at least ${least}.`;
  }
  if (real(field.maxItems) && picked.length > field.maxItems)
    return `Choose at most ${field.maxItems}.`;
  return undefined;
}

function tableProblem(field: AskField, value: unknown): string | undefined {
  if (tableOf(field).edit.length) {
    const cells = record(value) ? Object.values(value).filter(record).flatMap(Object.values) : [];
    const long = cells.some((cell) => typeof cell === 'string' && cell.trim().length > 60);
    return long ? 'Keep each cell to 60 characters.' : undefined;
  }
  const picked = Array.isArray(value) ? value.length : 0;
  return picked || !field.required ? undefined : 'Pick at least one row.';
}

function problem(field: AskField, value: unknown): string | undefined {
  switch (field.type) {
    case 'choice':
      return choiceProblem(field, value);
    case 'number':
      return numberProblem(field, value);
    case 'date':
      return dateProblem(field, value);
    case 'table':
      return tableProblem(field, value);
    case 'file':
      if (typeof value === 'string' && value.trim()) return undefined;
      if (!field.required) return undefined;
      return field.folder ? 'Choose a folder.' : 'Choose a file.';
    case 'boolean':
      return undefined;
    default:
      return textProblem(field, value);
  }
}

const bytes = (text: string) => new TextEncoder().encode(text).length;

/** An answer that does not fit in a message, at the field that takes the most of it. */
export function tooLong(ask: Ask, answer: Answer): Record<string, string> {
  if (bytes(answerWords(ask, answer)) <= MAX_ANSWER_BYTES) return {};
  const fields = shownFields(ask, answer);
  const sizes = fields.map((field) => bytes(fieldWords(field, answer.values[field.name])));
  const largest = fields[sizes.indexOf(Math.max(...sizes))];
  const rows = largest.type === 'table' && !tableOf(largest).edit.length;
  return { [largest.name]: rows ? 'Pick fewer rows.' : 'Shorten the text.' };
}

/**
 * What stands between this answer and Send, by field name. `{}` is ready to send.
 *
 * Besides each field's own rule, an answer has to say something and has to fit. Another server's form
 * is the exception to the first: sending it empty is an answer there.
 */
export function problems(ask: Ask, answer: Answer): Record<string, string> {
  const fields = shownFields(ask, answer);
  const found: Record<string, string> = {};
  for (const field of fields) {
    const wrong = problem(field, answer.values[field.name]);
    if (wrong) found[field.name] = wrong;
  }
  if (Object.keys(found).length || !fields.length) return found;
  const words = answerWords(ask, answer);
  if (!words && !ask.server) {
    const [first] = fields;
    found[first.name] =
      first.type === 'table' ? 'Pick at least one row.' : 'Fill in at least one field.';
    return found;
  }
  return tooLong(ask, answer);
}

/** The problems a person should not have to press Send to see: a number no more typing can fix. */
export function isPastRange(field: AskField, value: unknown): boolean {
  if (field.type !== 'number') return false;
  const { min, max } = rangeOf(field);
  return (Array.isArray(value) ? value : [value]).some(
    (part) =>
      real(part) &&
      ((max !== undefined && part > max && part > 0) ||
        (min !== undefined && part < min && part < 0))
  );
}
