import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import {
  A2UIError,
  byteLength,
  check,
  JsonBudget,
  MAX_BYTES,
  MAX_DEPTH,
  owns,
  pointer,
  record,
  safeKey,
} from './data';
import { CATALOG_ID, VERSION, type Component } from './protocol';
import { identifier, validateComponent } from './validate';

const SYNTAX = 'This A2UI Express block is incomplete or has invalid syntax.';
const LIMIT = 'This A2UI Express block is too large or too deeply nested.';
const RESERVED = new Set(['_', 'true', 'false', 'null']);
const MAX_COMPONENTS = 256;
const MAX_MESSAGES = 256;
const signatures = new Map<string, string[]>(
  Object.entries(catalog.components).map(([name, schema]) => [
    name,
    Object.keys(schema.properties).filter((key) => key !== 'id' && key !== 'component'),
  ])
);

type Fields = Record<string, unknown>;
type Slot = 'data' | 'property' | 'child' | 'children' | 'action';
class Reference {
  constructor(readonly name: string) {}
}
class Constructor {
  constructor(
    readonly name: string,
    readonly fields: Fields
  ) {}
}

type Scope = {
  surfaceId: string;
  update: boolean;
  definitions: Map<string, Constructor>;
  assignments: Map<string, unknown>;
  count: number;
};

function scope(surfaceId = 'answer', update = false): Scope {
  return { surfaceId, update, definitions: new Map(), assignments: new Map(), count: 0 };
}

function flatten({ definitions }: Scope): Component[] {
  const components: Component[] = [];
  const ids = new Set<string>();
  function child(value: unknown, generated: string): string {
    if (value instanceof Constructor) {
      check(value.fields.id !== 'root', 'An inline A2UI component cannot replace the root.');
      return add(value, generated);
    }
    if (value instanceof Reference) {
      const alias = definitions.get(value.name)?.fields.id;
      return typeof alias === 'string' ? alias : value.name;
    }
    identifier(value);
    return value;
  }
  function add({ name, fields }: Constructor, fallback: string): string {
    const id = owns(fields, 'id') ? fields.id : fallback;
    identifier(id);
    check(!ids.has(id), 'Two A2UI Express components use the same ID.');
    ids.add(id);
    const component: Component = { ...fields, component: name, id };
    components.push(component);
    if (owns(fields, 'child')) component.child = child(fields.child, id + '_child');
    if (Array.isArray(fields.children)) {
      component.children = fields.children.map((item, i) => child(item, id + '_children_' + i));
    }
    validateComponent(component);
    return id;
  }
  for (const [variable, constructor] of definitions) {
    const id = add(constructor, variable);
    check((id === 'root') === (variable === 'root'), 'An A2UI root must keep its root ID.');
  }
  return components;
}

// Creation builds a new model. Unlike updateDataModel, initial assignments
// preserve nulls and may create missing array slots, including padding.
function initialModel(assignments: Map<string, unknown>, padding: { remaining: number }): Fields {
  let model: Fields = {};
  const numeric = (key: string) => /^(?:0|[1-9][0-9]*)$/.test(key);
  for (const [path, value] of assignments) {
    const keys = pointer(path);
    if (!keys.length) {
      check(record(value), 'The A2UI data model must be an object.');
      model = value;
      continue;
    }
    let node: unknown = model;
    for (const [i, key] of keys.entries()) {
      const last = i === keys.length - 1;
      const next = () => (last ? value : numeric(keys[i + 1]) ? [] : {});
      if (Array.isArray(node)) {
        check(numeric(key) && Number(key) <= 10000, 'Invalid A2UI Express array index.');
        const index = Number(key);
        if (node.length <= index) {
          padding.remaining -= index + 1 - node.length;
          check(padding.remaining >= 0, LIMIT);
          while (node.length <= index) node.push(null);
        }
        if (last || node[index] === null) node[index] = next();
        node = node[index];
      } else {
        check(record(node), 'An A2UI Express data path crosses a scalar value.');
        if (last || !owns(node, key) || node[key] === null) node[key] = next();
        node = node[key];
      }
    }
  }
  return model;
}

class Parser {
  private cursor = 0;
  private current = scope();
  private readonly messages: unknown[] = [];
  private readonly budget = new JsonBudget();
  private readonly padding = { remaining: 10001 };

  constructor(private readonly source: string) {}

  private read(pattern: RegExp): string | undefined {
    pattern.lastIndex = this.cursor;
    const match = pattern.exec(this.source);
    if (!match) return;
    this.cursor = pattern.lastIndex;
    return match[0];
  }

  private space() {
    this.read(/[ \t\r\n]+/y);
  }

  private take(token: string): boolean {
    if (!this.source.startsWith(token, this.cursor)) return false;
    this.cursor += token.length;
    return true;
  }

  private word(): string {
    const name = this.read(/[\p{XID_Start}_]\p{XID_Continue}*/uy);
    check(name && safeKey(name), SYNTAX);
    return name;
  }

  private path(): string {
    const path = this.read(/\$(?:\/[^\t\r\n ,=)\]}]*)?/y)?.slice(1) || '/';
    pointer(path);
    return path;
  }

  private string(): string {
    const raw = this.take('r');
    const delimiter = this.source.startsWith('"""', this.cursor) ? '"""' : '"';
    check(this.take(delimiter), SYNTAX);
    let text = '';
    let start = this.cursor;
    while (this.cursor < this.source.length) {
      if (this.source.startsWith(delimiter, this.cursor)) {
        text += this.source.slice(start, this.cursor);
        this.cursor += delimiter.length;
        return text;
      }
      if (!raw && this.source[this.cursor] === '\\') {
        text += this.source.slice(start, this.cursor);
        const escaped = this.source[++this.cursor];
        check(escaped === 'n' || escaped === 't' || escaped === '"' || escaped === '\\', SYNTAX);
        text += escaped === 'n' ? '\n' : escaped === 't' ? '\t' : escaped;
        start = this.cursor + 1;
      }
      this.cursor++;
    }
    throw new A2UIError(SYNTAX);
  }

  private sequence(end: string, item: () => void) {
    this.space();
    while (!this.take(end)) {
      item();
      this.space();
      if (this.take(end)) return;
      check(this.take(','), SYNTAX);
      this.space();
    }
  }

  private value(depth: number, slot: Slot): unknown {
    check(depth <= MAX_DEPTH, LIMIT);
    const char = this.source[this.cursor];
    if (slot === 'action') {
      check(this.word() === 'Event', 'Only A2UI Express events are supported.');
      const event = this.args('Event', ['name', 'context'], depth);
      identifier(event.name);
      if (!owns(event, 'context')) event.context = {};
      check(record(event.context), SYNTAX);
      return { event };
    }
    if (slot === 'children') check(char === '[', SYNTAX);
    if (char === '"' || this.source.startsWith('r"', this.cursor)) return this.string();
    if (slot === 'child') {
      const name = this.word();
      check(!RESERVED.has(name), SYNTAX);
      this.space();
      return this.source[this.cursor] === '(' ? this.component(name, depth) : new Reference(name);
    }
    if (this.take('[')) {
      const list: unknown[] = [];
      this.sequence(']', () => {
        check(list.length < (slot === 'children' ? MAX_COMPONENTS : 10001), LIMIT);
        list.push(this.value(depth + 1, slot === 'children' ? 'child' : slot));
      });
      return list;
    }
    if (this.take('{')) {
      const map: Fields = {};
      let entries = 0;
      this.sequence('}', () => {
        check(++entries <= 10001, LIMIT);
        const key = this.source[this.cursor] === '"' ? this.string() : this.word();
        check(
          safeKey(key) && !key.startsWith('@') && !owns(map, key),
          'An A2UI Express key is unsafe or repeated.'
        );
        this.space();
        check(this.take(':'), SYNTAX);
        this.space();
        map[key] = this.value(depth + 1, slot);
      });
      return map;
    }
    if (char === '$' && slot === 'property') {
      check(this.source[this.cursor + 1] === '/', SYNTAX);
      return { '@path': this.path() };
    }
    if (this.take('null')) return null;
    if (this.take('true')) return true;
    if (this.take('false')) return false;
    const number = this.read(/[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?/y);
    const result = Number(number);
    check(
      Number.isFinite(result) && (!Number.isInteger(result) || Number.isSafeInteger(result)),
      SYNTAX
    );
    return result === 0 ? 0 : result;
  }

  private args(name: string, signature: string[], depth: number): Fields {
    this.space();
    check(this.take('('), SYNTAX);
    const result: Fields = {};
    const occupied = new Set<string>();
    const component = signatures.has(name);
    this.sequence(')', () => {
      const keyword = this.read(/[\p{XID_Start}_]\p{XID_Continue}*(?=[ \t\r\n]*=)/uy);
      const key = keyword ?? signature.find((param) => !occupied.has(param));
      check(
        key &&
          !occupied.has(key) &&
          (signature.includes(key) ||
            (component && key === 'id') ||
            (name === 'surface' && (key === 'sendDataModel' || key === 'update'))),
        'An A2UI Express argument is unknown, repeated or out of place.'
      );
      occupied.add(key);
      if (keyword) {
        this.space();
        check(this.take('='), SYNTAX);
        this.space();
      } else if (this.read(/_(?![\p{XID_Continue}])/uy)) return;

      let slot: Slot = 'data';
      if (component && key !== 'id') {
        slot = key === 'child' || key === 'children' || key === 'action' ? key : 'property';
      } else if (name === 'Event' && key === 'context') slot = 'property';
      result[key] = this.value(depth + 1, slot);
    });
    return result;
  }

  private component(name: string, depth: number) {
    const signature = signatures.get(name);
    check(signature, 'This A2UI Express component is not in the local catalog.');
    check(++this.current.count <= MAX_COMPONENTS && depth <= MAX_DEPTH, LIMIT);
    return new Constructor(name, this.args(name, signature, depth));
  }

  private emit(operation: string, body: Fields) {
    check(this.messages.length < MAX_MESSAGES, LIMIT);
    const message = { version: VERSION, [operation]: body };
    this.budget.inspect(message, true);
    this.messages.push(message);
  }

  private finishScope() {
    const { definitions, assignments, surfaceId, update } = this.current;
    const components = flatten(this.current);
    if (!update && definitions.has('root')) {
      const body: Fields = { surfaceId, catalogId: CATALOG_ID, components };
      if (assignments.size) body.dataModel = initialModel(assignments, this.padding);
      this.emit('createSurface', body);
    } else {
      if (components.length) this.emit('updateComponents', { surfaceId, components });
      for (const [path, value] of assignments)
        this.emit('updateDataModel', { surfaceId, path, value });
    }
  }

  private assignment() {
    const path = this.path();
    const { assignments } = this.current;
    check(assignments.size < MAX_COMPONENTS, LIMIT);
    check(!assignments.has(path), 'An A2UI Express path was assigned twice.');
    this.read(/[ \t\r]+/y);
    check(this.take('='), SYNTAX);
    this.space();
    const value = this.value(1, 'data');
    check(path !== '/' || record(value), 'The A2UI data model must be an object.');
    // Later assignments can replace an ancestor before the final wire check.
    new JsonBudget().inspect(value, false, pointer(path).length);
    assignments.set(path, value);
  }

  compile(): unknown[] {
    let needsStatement = false;
    this.space();
    while (this.cursor < this.source.length) {
      if (this.source[this.cursor] === '$') {
        this.assignment();
        needsStatement = false;
      } else {
        const name = this.word();
        this.read(/[ \t\r]+/y);
        if (this.take('=')) {
          check(
            !RESERVED.has(name) && !this.current.definitions.has(name),
            'An A2UI Express variable is reserved or repeated.'
          );
          this.space();
          this.current.definitions.set(name, this.component(this.word(), 1));
          needsStatement = false;
        } else {
          check(!needsStatement && (name === 'surface' || name === 'deleteSurface'), SYNTAX);
          this.finishScope();
          const args = this.args(
            name,
            name === 'surface' ? ['surfaceId', 'catalogId'] : ['surfaceId'],
            1
          );
          const { surfaceId, catalogId, update, sendDataModel } = args;
          identifier(surfaceId);
          if (name === 'deleteSurface') {
            this.emit('deleteSurface', { surfaceId });
            this.current = scope();
          } else {
            check(
              (catalogId === undefined || catalogId === CATALOG_ID) &&
                (sendDataModel === undefined || sendDataModel === false),
              'A2UI Express only supports the local catalog without automatic data sharing.'
            );
            check(update === undefined || typeof update === 'boolean', SYNTAX);
            this.current = scope(surfaceId, update);
            needsStatement = true;
          }
        }
      }
      this.read(/[ \t\r]+/y);
      check(this.cursor === this.source.length || this.take('\n'), SYNTAX);
      this.space();
    }
    check(!needsStatement, SYNTAX);
    this.finishScope();
    check(this.messages.length > 0, SYNTAX);
    check(byteLength(JSON.stringify(this.messages)) <= MAX_BYTES, LIMIT);
    return this.messages;
  }
}

/** Compile one unwrapped block. As with parseMessages, the caller must pass
 * this complete group to foldMessages before showing any of its surfaces. */
export function compileExpress(source: string): unknown[] {
  check(typeof source === 'string' && byteLength(source) <= MAX_BYTES, LIMIT);
  return new Parser(source).compile();
}
