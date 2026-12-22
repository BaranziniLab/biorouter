import { foldProse } from '../../utils/proseFold';
import { record } from '../data';
import { labelAsksForSecret, nameAsksForSecret } from '../secretWords';
import { choicesOf, chosen, cleanField, isOther, shownFields } from './ask';
import { plainText } from '../plainText';
import type { Answer, Ask, AskField } from './types';

/**
 * Another MCP server's question (elicitation), drawn with the same parts. The server describes flat
 * fields in JSON Schema and gets typed values back, not words.
 */

type Property = Record<string, unknown>;

const text = (value: unknown) => (typeof value === 'string' ? plainText(value) : '');
const number = (value: unknown) =>
  typeof value === 'number' && Number.isFinite(value) ? value : undefined;

/** The values a property accepts, in order, each under the one label a person reads. */
function accepted(property: Property): Array<{ label: string; value: unknown }> | undefined {
  const { items } = property;
  if (property.type === 'array' && record(items)) return accepted(items);
  const titled = [property.oneOf, property.anyOf].find(
    (list): list is unknown[] =>
      Array.isArray(list) &&
      list.length > 0 &&
      list.every((item) => record(item) && 'const' in item)
  );
  const names = Array.isArray(property.enumNames) ? property.enumNames : [];
  const choices = titled
    ? (titled as Property[]).map((item) => ({ value: item.const, name: text(item.title) }))
    : Array.isArray(property.enum)
      ? property.enum.map((value, i) => ({ value, name: text(names[i]) }))
      : undefined;
  if (!choices) return undefined;
  const seen = new Set<string>();
  return choices.flatMap(({ value, name }) => {
    const own = plainText(String(value));
    const label = [name, own, `${name} (${own})`].find((word) => word && !seen.has(word));
    if (!label) return [];
    seen.add(label);
    return [{ label, value }];
  });
}

/** The label of an accepted value, for the server's own default. */
const labelOf = (choices: Array<{ label: string; value: unknown }>, value: unknown) =>
  choices.find((choice) => choice.value === value)?.label;

function fieldFrom(name: string, property: Property, required: boolean): AskField | undefined {
  const description = text(property.description);
  // An untitled yes or no is named by its description, which is the sentence to agree with.
  const label =
    text(property.title) || (property.type === 'boolean' && description) || text(name) || 'Value';
  const base = {
    name,
    label,
    help: description && description !== label ? description : undefined,
    required,
    schema: property,
  };
  const choices = accepted(property);
  if (choices) {
    const many = property.type === 'array';
    const given = property.default;
    return cleanField({
      ...base,
      type: 'choice',
      options: choices.map((choice) => ({ label: choice.label })),
      value: many
        ? (Array.isArray(given) ? given : []).map((value) => labelOf(choices, value))
        : labelOf(choices, given),
      many,
      closed: true,
      minItems: number(property.minItems),
      maxItems: number(property.maxItems),
    });
  }
  switch (property.type) {
    case 'boolean':
      return cleanField({ ...base, type: 'boolean', value: property.default === true });
    case 'number':
    case 'integer':
      return cleanField({
        ...base,
        type: 'number',
        min: number(property.minimum),
        max: number(property.maximum),
        step: property.type === 'integer' ? 1 : undefined,
        value: number(property.default),
      });
    default: {
      const value = typeof property.default === 'string' ? property.default : undefined;
      if (property.format === 'date') return cleanField({ ...base, type: 'date', value });
      const most = number(property.maxLength);
      return cleanField({
        ...base,
        type: 'text',
        value,
        long: most !== undefined && most > 200,
        minLength: number(property.minLength),
        maxLength: most,
        format: property.format,
      });
    }
  }
}

/**
 * A field for a password, a code, a card value or a key. Biorouter draws no box for one: the answer
 * would be kept in the chat, in clear.
 */
const isSecret = (name: string, property: Property) =>
  !accepted(property) &&
  property.type !== 'boolean' &&
  property.format !== 'date' &&
  (property.format === 'password' ||
    nameAsksForSecret(name) ||
    labelAsksForSecret(text(property.title) || text(name)));

const leftOut = (labels: string[]) =>
  `Not asked here: ${labels.join(', ')}. An answer is kept in this chat, so Biorouter takes no ` +
  "passwords, codes or keys in one. Enter it in the extension's own settings.";

const MAX_SERVER_NAME = 40;
const MAX_SECRET_LABEL = 60;

/** `server` is the extension's name as Biorouter knows it, never one the server gives itself. */
export function askFromJsonSchema(message: string, schema: unknown, server?: string): Ask {
  const properties = record(schema) && record(schema.properties) ? schema.properties : {};
  const required = record(schema) && Array.isArray(schema.required) ? schema.required : [];
  const { lead, rest } = foldProse(plainText(message), 160);
  const name = text(server).slice(0, MAX_SERVER_NAME).trim();
  const entries = Object.entries(properties).filter((entry): entry is [string, Property] =>
    record(entry[1])
  );
  const secrets = entries.filter(([key, property]) => isSecret(key, property));
  // Without a value it requires, the extension could use no answer, so the rest is not asked either.
  const skipOnly =
    secrets.length > 0 &&
    (secrets.length === entries.length || secrets.some(([key]) => required.includes(key)));
  const left = secrets.map(([key, property]) =>
    (text(property.title) || text(key)).slice(0, MAX_SECRET_LABEL).trim()
  );
  return {
    key: lead,
    title: lead || undefined,
    note: [rest, left.length > 0 && leftOut(left)].filter(Boolean).join(' ') || undefined,
    server: name || undefined,
    fields: (skipOnly ? [] : entries)
      .filter((entry) => !secrets.includes(entry))
      .map(([key, property]) => fieldFrom(key, property, required.includes(key)))
      .filter((field) => field !== undefined),
    kind: 'form',
    ...(skipOnly && { skipOnly }),
  };
}

/** The typed values the server asked for. A field left empty is left out. */
export function answerData(ask: Ask, answer: Answer): Record<string, unknown> {
  const entries = shownFields(ask, answer).flatMap((field): Array<[string, unknown]> => {
    const value = answer.values[field.name];
    if (field.type !== 'choice') {
      const given = typeof value === 'string' ? value.trim() : value;
      return given === undefined || given === '' ? [] : [[field.name, given]];
    }
    const allowed = record(field.schema) ? (accepted(field.schema) ?? []) : [];
    const picked = chosen(value);
    const values = choicesOf(field)
      .filter(({ label }) => picked.some((item) => !isOther(item) && item === label))
      .map(({ label }) => allowed.find((choice) => choice.label === label)?.value ?? label);
    if (field.many) return [[field.name, values]];
    return values.length ? [[field.name, values[0]]] : [];
  });
  return Object.fromEntries(entries);
}
