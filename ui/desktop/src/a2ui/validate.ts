import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import { cellText, labelFor } from './ask/ask';
import { check, owns, pointer, record, safeKey } from './data';
import { plainText } from './plainText';
import { asksForAccount, labelAsksForSecret, nameAsksForSecret } from './secretWords';
import { CATALOG_ID, VERSION, type Component, type Surface } from './protocol';

// The local catalog uses a small, closed subset of JSON Schema. Interpret
// only its static definitions. No code generation, model schemas or remote refs.
type Schema = {
  $ref?: string;
  type?: string | string[];
  const?: string;
  enum?: string[];
  pattern?: string;
  minLength?: number;
  maxLength?: number;
  minimum?: number;
  maximum?: number;
  minItems?: number;
  maxItems?: number;
  maxProperties?: number;
  items?: Schema;
  anyOf?: Schema[];
  properties?: Record<string, Schema>;
  required?: string[];
  additionalProperties?: boolean | Schema;
  propertyNames?: Schema;
  allowedChildren?: string[];
  description?: string;
};

const components: Record<string, Schema> = catalog.components;
const keywords = new Set([
  '$ref',
  'type',
  'const',
  'enum',
  'pattern',
  'minLength',
  'maxLength',
  'minimum',
  'maximum',
  'minItems',
  'maxItems',
  'maxProperties',
  'items',
  'anyOf',
  'properties',
  'required',
  'additionalProperties',
  'propertyNames',
  'allowedChildren',
  'description',
]);
const checked = new WeakSet<Schema>();
const patterns = new Map<string, RegExp>();

function matches(schema: Schema, value: unknown): boolean {
  if (!checked.has(schema)) {
    check(
      Object.keys(schema).every((key) => keywords.has(key)),
      'Unsupported A2UI catalog constraint.'
    );
    checked.add(schema);
  }
  if (schema.$ref) {
    const [, group, key] = schema.$ref.split('/');
    const definitions = group === '$defs' ? catalog.$defs : components;
    check(
      /^#\/(?:\$defs|components)\/\w+$/.test(schema.$ref) && owns(definitions, key),
      'Unsupported A2UI catalog reference.'
    );
    const target = (definitions as Record<string, unknown>)[key];
    if (!record(target) || !matches(target, value)) return false;
  }
  if (schema.const !== undefined && value !== schema.const) return false;
  if (schema.enum && !schema.enum.includes(value as string)) return false;
  if (schema.anyOf && !schema.anyOf.some((candidate) => matches(candidate, value))) return false;
  if (schema.type) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type];
    const type = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value;
    if (!types.includes(type) && !(types.includes('integer') && Number.isSafeInteger(value)))
      return false;
  }
  if (typeof value === 'string') {
    if (schema.pattern) {
      const pattern = patterns.get(schema.pattern) ?? new RegExp(schema.pattern, 'u');
      patterns.set(schema.pattern, pattern);
      if (!pattern.test(value)) return false;
    }
    if (schema.minLength && value.length === 0) return false;
    if ((schema.minLength ?? 0) > 1 || schema.maxLength !== undefined) {
      const length = Array.from(value).length;
      if (length < (schema.minLength ?? 0) || length > (schema.maxLength ?? Infinity)) return false;
    }
  } else if (typeof value === 'number') {
    if (value < (schema.minimum ?? -Infinity) || value > (schema.maximum ?? Infinity)) return false;
  } else if (Array.isArray(value)) {
    if (value.length < (schema.minItems ?? 0) || value.length > (schema.maxItems ?? Infinity))
      return false;
    const item = schema.items;
    if (item && !value.every((entry) => matches(item, entry))) return false;
  } else if (record(value)) {
    if (schema.required?.some((key) => !owns(value, key))) return false;
    const keys = Object.keys(value);
    if (keys.length > (schema.maxProperties ?? Infinity)) return false;
    for (const key of keys) {
      if (schema.propertyNames && !matches(schema.propertyNames, key)) return false;
      const property =
        schema.properties && owns(schema.properties, key)
          ? schema.properties[key]
          : schema.additionalProperties;
      if (property === false || (typeof property === 'object' && !matches(property, value[key])))
        return false;
    }
  }
  return true;
}

export function identifier(value: unknown): asserts value is string {
  check(
    typeof value === 'string' && safeKey(value) && matches(catalog.$defs.Id, value),
    'An A2UI identifier is invalid.'
  );
}

export function validateComponent(value: unknown): asserts value is Component {
  check(
    catalog.catalogId === CATALOG_ID &&
      catalog.protocolVersion === VERSION &&
      record(value) &&
      typeof value.component === 'string' &&
      owns(components, value.component),
    'This component is not in the Biorouter catalog.'
  );
  identifier(value.id);
  check(
    matches(components[value.component], value),
    'A component does not match the Biorouter catalog.'
  );
}

export function validateChild(parent: Component, child: Component) {
  const allowed = components[parent.component].allowedChildren;
  check(!allowed || allowed.includes(child.component), 'An A2UI control has an unsupported child.');
}

function unique(values: unknown[]) {
  check(
    new Set(values).size === values.length,
    'The A2UI data contains duplicate identifiers or choices.'
  );
}

// What no question asks for (`secretWords.ts`) or suggests, from the catalog the server reads too. An
// extra check for what is plainly a secret. A model that asks in other words is why a key shape in an
// answer is held back as well.
const { keys, paths } = catalog.neverAsked;
const KEY = new RegExp(keys);
const SECRET_PATH = new RegExp(paths, 'i');

/** Quotes the words, so a person can tell the model which question of a long form to leave out. */
function refuseSecret(words: unknown, isSecret: (words: string) => boolean) {
  if (typeof words !== 'string' || (!isSecret(words) && !asksForAccount(words))) return;
  const line = plainText(words).replace(/\s+/g, ' ').trim();
  // One that holds a key itself is not repeated.
  const quoted = KEY.test(line) ? '' : `: "${Array.from(line).slice(0, 80).join('')}"`;
  check(false, `A2UI forms cannot collect credentials${quoted}.`);
}

/** Words a person reads: a label, a question, a note. */
const checkInput = (...labels: unknown[]) =>
  labels.forEach((label) => refuseSecret(label, labelAsksForSecret));

/** The name a model gives a field, which can say more than its label. */
const checkName = (name: unknown) => refuseSecret(name, nameAsksForSecret);

/** No text of a question, its answers and suggested values included, holds a provider's key. */
function checkNoKey(value: unknown) {
  if (typeof value === 'string')
    check(!KEY.test(plainText(value)), 'A2UI forms cannot hold credentials.');
  else if (Array.isArray(value)) value.forEach(checkNoKey);
  else if (record(value)) Object.values(value).forEach(checkNoKey);
}

/** A label, a cell or a name as it is shown and compared. */
const shown = (value: unknown) => plainText(cellText(value));
const length = (text: string) => Array.from(text).length;
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);

/** The options of a question or a field, and the one the author would pick. */
function checkChoice(c: Record<string, unknown>) {
  const options = list(c.options).map((option) => ({
    label: shown(record(option) ? option.label : option),
    value: (record(option) ? option.value : option) as string | number | undefined,
  }));
  const labels = options.map(({ label }) => label);
  check(
    labels.every(Boolean) && new Set(labels).size === labels.length,
    'Each option of a question needs a label of its own.'
  );
  if (c.value === undefined) return;
  check(
    Array.isArray(c.value) === (c.many === true),
    'A choice of several takes a list as its suggested value, and a choice of one does not.'
  );
  check(
    (Array.isArray(c.value) ? c.value : [c.value]).every((value) => labelFor(options, value)),
    'A suggested answer is not one of the options.'
  );
}

function checkNumber(c: Record<string, unknown>) {
  const { min = -Infinity, max = Infinity, step = 1 } = c as Record<string, number | undefined>;
  check(min < max && step > 0, 'A number field has an invalid range or step.');
  const parts = (Array.isArray(c.value) ? c.value : [c.value]).filter(
    (part): part is number => typeof part === 'number'
  );
  check(
    parts.every((part) => part >= min && part <= max) && !(parts[0] > parts[1]),
    'A suggested number is outside its range.'
  );
}

function checkTable(c: Record<string, unknown>) {
  const columns = list(c.columns).map(shown);
  const rows = list(c.rows).map((row) => list(row).map(shown));
  check(
    rows.every((row) => row.length === columns.length),
    'A table needs one cell for each column in every row.'
  );
  const names = new Set(rows.map(([name]) => name));
  check(
    names.size === rows.length && rows.every(([name]) => name && length(name) <= 120),
    'The first column of a table has to name each row.'
  );
  const edit = list(c.edit);
  const picked = list(c.value);
  check(!edit.length || !picked.length, 'A table is to pick from or to edit, not both.');
  check(
    picked.every((name) => names.has(shown(name))),
    'A picked row is not in the table.'
  );
  checkInput(...edit);
  const edited = edit.map(shown);
  check(new Set(edited).size === edited.length, 'A table names a column to edit twice.');
  for (const name of edited) {
    const at = columns.indexOf(name);
    check(
      at > 0 && columns.lastIndexOf(name) === at,
      'Only a named column after the first can be edited.'
    );
    check(
      rows.every((row) => length(row[at]) <= 60),
      'A cell to edit is too long.'
    );
  }
}

function checkFields(c: Component) {
  const names = new Set<string>();
  for (const field of list(c.fields).filter(record)) {
    checkInput(field.label, field.help);
    checkName(field.name);
    check(shown(field.label), 'A field needs a label.');
    check(
      !record(field.when) || names.has(field.when.name as string),
      'A field can only wait for a field before it.'
    );
    identifier(field.name);
    check(!names.has(field.name), 'Two fields have the same name.');
    names.add(field.name);
    check(
      !(field.more === true && field.required === true),
      'A field behind More options cannot be required.'
    );
    const kind = field.type as string;
    check(
      c.component !== 'Controls' ||
        (['number', 'choice', 'boolean'].includes(kind) && field.many !== true),
      'Controls take a number, a choice of one, or a yes or no.'
    );
    if (kind === 'choice') checkChoice(field);
    else if (kind === 'number') checkNumber(field);
    else if (kind === 'table') checkTable(field);
    else if (kind === 'file' && typeof field.value === 'string') {
      // From the root, the home folder or a drive, on one line.
      check(
        /^(?:~?\/|[A-Za-z]:[\\/])[^\r\n]*$/.test(field.value),
        'A suggested path starts with / or ~/ and is on one line.'
      );
      check(
        !SECRET_PATH.test(plainText(field.value)),
        'A suggested file cannot be one that holds credentials.'
      );
    }
  }
}

/** Every binding in a component, as its path. */
export function bound(value: unknown): string[] {
  if (Array.isArray(value)) return value.flatMap(bound);
  if (!record(value)) return [];
  return typeof value['@path'] === 'string'
    ? [value['@path']]
    : Object.values(value).flatMap(bound);
}

/**
 * What one block may ask, read before any value is filled in. An answer has one Send, so a block
 * holds up to three questions or one form. A question is plain text, so it cannot change while a
 * person reads it; only `Controls` follow the data, and only data the view shows.
 */
export function validateQuestions(surfaces: Iterable<Surface>) {
  let questions = 0;
  let forms = 0;
  for (const { components } of surfaces) {
    const read: string[][] = [];
    const controls: Component[] = [];
    for (const c of components.values()) {
      if (c.component === 'Controls') {
        controls.push(c);
        continue;
      }
      const paths = bound(c);
      read.push(...paths.map(pointer));
      if (c.component === 'Question') questions += 1;
      else if (c.component === 'Form') forms += 1;
      else continue;
      check(!paths.length, 'A question is plain text. Only Controls use a $/ path.');
    }
    for (const field of controls.flatMap((c) => list(c.fields)).filter(record)) {
      const path = record(field.value) ? field.value['@path'] : undefined;
      check(typeof path === 'string', 'A control needs a $/ path as its value.');
      const keys = pointer(path);
      check(
        read.some((other) => other.every((key, i) => keys[i] === key)),
        'Nothing in this view reads the path of a control.'
      );
    }
  }
  check(
    questions <= 3 && forms <= 1 && !(questions && forms),
    'An A2UI block asks up to three questions, or one form.'
  );
}

/** Cross-field invariants apply to the final, resolved view. */
export function validateContent(c: Component) {
  if (c.component === 'Question' || c.component === 'Form' || c.component === 'Controls')
    checkNoKey(c);
  switch (c.component) {
    case 'Button': {
      const { event } = c.action as { event: { name: string } };
      identifier(event.name);
      break;
    }
    case 'TextField':
      checkInput(c.label);
      checkName(c.id);
      break;
    case 'Question':
      checkInput(c.question, c.note);
      check(shown(c.question), 'A question needs words.');
      checkChoice(c);
      break;
    case 'Form':
      checkInput(c.title, c.note);
      checkFields(c);
      break;
    case 'Controls':
      checkFields(c);
      break;
    case 'Decision':
    case 'ChoicePicker': {
      const options = (c.choices ?? c.options) as { label: string; value: string }[];
      unique(options.map((o) => o.label));
      unique(options.map((o) => o.value));
      check(
        c.value === undefined || options.some((o) => o.value === c.value),
        'The chosen A2UI option is missing.'
      );
      break;
    }
    case 'Heatmap':
    case 'DataFrameViewer': {
      const width = (c.columns as string[]).length;
      const matrix = (c.values ?? c.rows) as unknown[][];
      check(
        matrix.every((row) => row.length === width) &&
          (c.component !== 'Heatmap' || matrix.length === (c.rows as string[]).length),
        'The table dimensions do not match its labels.'
      );
      break;
    }
    case 'NetworkGraph':
    case 'PipelineGraph': {
      const nodes = (c.nodes as { id: string }[]).map((node) => node.id);
      nodes.forEach(identifier);
      unique(nodes);
      const ids = new Set(nodes);
      for (const edge of c.edges as { source: string; target: string }[]) {
        check(ids.has(edge.source) && ids.has(edge.target), 'The graph refers to a missing node.');
      }
      break;
    }
    case 'KaplanMeierPlot': {
      let count = 0;
      for (const series of c.series as { points: { time: number }[] }[]) {
        count += series.points.length;
        check(count <= 10_000, 'This survival chart has too many points.');
        check(
          series.points.every((point, i) => i === 0 || point.time >= series.points[i - 1].time),
          'The survival chart needs points in time order.'
        );
      }
      break;
    }
    case 'ParameterForm': {
      const fields = c.fields as {
        name: string;
        label: string;
        type: string;
        min?: number;
        max?: number;
        value?: unknown;
        options?: string[];
      }[];
      unique(fields.map((field) => field.name));
      for (const field of fields) {
        identifier(field.name);
        if (field.type === 'text') {
          checkInput(field.label);
          checkName(field.name);
        }
        if (field.options) {
          unique(field.options);
          check(
            field.value === undefined || field.options.includes(field.value as string),
            'The selected parameter option is missing.'
          );
        }
        const low = field.min ?? -Infinity;
        const high = field.max ?? Infinity;
        check(
          low <= high &&
            (typeof field.value !== 'number' || (field.value >= low && field.value <= high)),
          'An A2UI parameter has an invalid range or value.'
        );
      }
    }
  }
}
