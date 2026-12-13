import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import { check, owns, record, safeKey } from './data';
import { CATALOG_ID, VERSION, type Component } from './protocol';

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

// An extra check for plainly labeled secrets. Fields remain untrusted,
// reviewed drafts regardless of what a label says.
function checkInput(...labels: string[]) {
  for (const label of labels) {
    const normalized = label.toLowerCase().replace(/[^a-z0-9]/g, '');
    check(
      !/password|passphrase|apikey|privatekey|accesstoken|refreshtoken|clientsecret|secretkey/.test(
        normalized
      ),
      'A2UI forms cannot collect credentials.'
    );
  }
}

/** Cross-field invariants apply to the final, resolved view. */
export function validateContent(c: Component) {
  switch (c.component) {
    case 'Button': {
      const { event } = c.action as { event: { name: string } };
      identifier(event.name);
      break;
    }
    case 'TextField':
      checkInput(c.id, c.label as string);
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
        if (field.type === 'text') checkInput(field.name, field.label);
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
