/** Only these diagnostics are safe to show in the transcript. */
export class A2UIError extends Error {}

export const MAX_BYTES = 1024 * 1024;
export const MAX_DEPTH = 32;
const utf8 = new TextEncoder();

export function check(ok: unknown, message: string): asserts ok {
  if (!ok) throw new A2UIError(message);
}

export function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export function owns(obj: object, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(obj, key);
}

export function safeKey(key: string): boolean {
  return key !== '__proto__' && key !== 'constructor' && key !== 'prototype';
}

export function byteLength(value: string): number {
  check(value.length <= MAX_BYTES, 'This A2UI answer is too large.');
  return utf8.encode(value).length;
}

function checkText(text: string) {
  for (const char of text) {
    const code = char.charCodeAt(0);
    check(
      (code >= 32 || code === 9 || code === 10 || code === 13) && (code < 127 || code > 159),
      'A2UI text contains unsupported control characters.'
    );
  }
  check(
    !/[\ud800-\udfff\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(text),
    'A2UI text contains unsupported Unicode characters.'
  );
  // Avoid repeatedly scanning the tail of a long string of unclosed tags.
  const start = text.search(/<\/?[a-z]/i);
  check(
    !/<!--|<!doctype/i.test(text) && (start < 0 || text.lastIndexOf('>') < start),
    'A2UI content must be plain text without HTML.'
  );
}

/** Count the serialized size before materializing copies. A single bound array
 * may appear in many places and a small wire message can expand exponentially. */
export class JsonBudget {
  private remaining = MAX_BYTES;
  private spend(bytes: number) {
    this.remaining -= bytes;
    check(this.remaining >= 0, 'This A2UI answer is too large.');
  }

  private text(value: string) {
    check(value.length <= this.remaining, 'This A2UI answer is too large.');
    checkText(value);
    this.spend(byteLength(JSON.stringify(value)));
  }

  inspect(value: unknown, allowPaths = false, depth = 0): void {
    check(depth <= MAX_DEPTH, 'This A2UI answer is nested too deeply.');
    if (typeof value === 'string') return this.text(value);
    if (value === null || typeof value === 'boolean' || typeof value === 'number') {
      check(typeof value !== 'number' || Number.isFinite(value), 'An A2UI number is out of range.');
      return this.spend(JSON.stringify(value).length);
    }
    check(value && typeof value === 'object', 'A2UI requires JSON values.');
    const array = Array.isArray(value);
    const prototype = Object.getPrototypeOf(value);
    check(
      array ? prototype === Array.prototype : prototype === null || prototype === Object.prototype,
      'A2UI requires plain JSON objects.'
    );
    const keys = Object.keys(value);
    check(
      Object.getOwnPropertyNames(value).length === keys.length + (array ? 1 : 0),
      'A2UI requires ordinary JSON properties.'
    );
    if (array) check(keys.length === value.length, 'A2UI requires dense JSON arrays.');
    this.spend(2 + Math.max(0, keys.length - 1));
    for (const [i, key] of keys.entries()) {
      if (array) {
        check(String(i) === key, 'A2UI requires ordinary JSON arrays.');
      } else {
        this.text(key);
        this.spend(1);
        check(
          safeKey(key) && (!key.startsWith('@') || (allowPaths && key === '@path')),
          'An A2UI property is not supported.'
        );
      }
      const descriptor = Object.getOwnPropertyDescriptor(value, key);
      check(descriptor && 'value' in descriptor, 'A2UI requires plain JSON values.');
      if (key === '@path') {
        check(
          keys.length === 1 && typeof descriptor.value === 'string',
          'Invalid A2UI data binding.'
        );
        pointer(descriptor.value);
      }
      this.inspect(descriptor.value, allowPaths, depth + 1);
    }
  }
}

export function pointer(path: string): string[] {
  check(typeof path === 'string', 'An A2UI data path must be a string.');
  if (path === '' || path === '/') return [];
  check(path.startsWith('/') && !/~(?![01])/.test(path), 'An A2UI data path is invalid.');
  const segments = path.slice(1).split('/', MAX_DEPTH + 1);
  check(segments.length <= MAX_DEPTH, 'An A2UI data path is too deep.');
  return segments.map((segment) => {
    const key = segment.replace(/~1/g, '/').replace(/~0/g, '~');
    check(safeKey(key) && !key.startsWith('@'), 'An A2UI data path is not supported.');
    return key;
  });
}

function index(array: unknown[], key: string): number {
  check(
    /^(0|[1-9][0-9]*)$/.test(key) && Number(key) < array.length,
    'An A2UI list index is invalid.'
  );
  return Number(key);
}

function lookup(model: unknown, path: string) {
  let value = model;
  for (const key of pointer(path)) {
    if (Array.isArray(value)) value = value[index(value, key)];
    else {
      check(record(value) && owns(value, key), 'A value needed by this A2UI component is missing.');
      value = value[key];
    }
  }
  return value;
}

/** The caller supplies validated JSON. Only copy changed ancestors, so a
 * renderer can maintain a private, immutable draft for this surface. */
export function writeModel(model: unknown, path: string, value: unknown): unknown {
  const keys = pointer(path);
  new JsonBudget().inspect(value, false, keys.length);
  if (!keys.length) {
    check(value === null || record(value), 'The A2UI data model must be an object.');
    return value ?? {};
  }
  function update(node: unknown, depth: number): unknown {
    const key = keys[depth];
    const last = depth + 1 === keys.length;
    if (Array.isArray(node)) {
      const i = index(node, key);
      const array = node.slice();
      if (last && value === null) array.splice(i, 1);
      else array[i] = last ? value : update(node[i], depth + 1);
      return array;
    }
    check(record(node), 'An A2UI data path crosses a scalar value.');
    const result = { ...node };
    if (last && value === null) delete result[key];
    else result[key] = last ? value : update(owns(node, key) ? node[key] : {}, depth + 1);
    return result;
  }
  return update(model, 0);
}

/** Values written out in full come back as they are, so a chart knows its points have not changed. */
export function bind(value: unknown, model: unknown): unknown {
  if (Array.isArray(value)) {
    const items = value.map((item) => bind(item, model));
    return items.some((item, i) => item !== value[i]) ? items : value;
  }
  if (!record(value)) return value;
  if (owns(value, '@path')) {
    check(
      Object.keys(value).length === 1 && typeof value['@path'] === 'string',
      'This A2UI data binding is invalid.'
    );
    return lookup(model, value['@path']);
  }
  const parts = Object.entries(value).map(([key, item]) => [key, bind(item, model)] as const);
  return parts.some(([key, item]) => item !== value[key]) ? Object.fromEntries(parts) : value;
}
