import {
  A2UIError,
  bind,
  byteLength,
  check,
  JsonBudget,
  MAX_BYTES,
  MAX_DEPTH,
  owns,
  record,
  writeModel,
} from './data';
import { CATALOG_ID, VERSION, type Component, type Surface } from './protocol';
import {
  identifier,
  validateChild,
  validateComponent,
  validateContent,
  validateQuestions,
} from './validate';

export { A2UIError };

export const MAX_MESSAGES = 256;
const MAX_COMPONENTS = 256;
export const MAX_SURFACES = 32;

/** Decode one self-contained fence or resource. Validate the order and
 * resulting tree together when the entire group is available. */
export function parseMessages(source: string): unknown[] {
  check(
    typeof source === 'string' && byteLength(source) <= MAX_BYTES,
    'This A2UI answer is too large.'
  );
  let messages: unknown[];
  try {
    const value: unknown = JSON.parse(source);
    messages = Array.isArray(value) ? value : [value];
  } catch {
    messages = [];
    for (const match of source.matchAll(/[^\n]+/g)) {
      const line = match[0];
      if (!line.trim()) continue;
      check(messages.length < MAX_MESSAGES, 'This A2UI answer has too many messages.');
      try {
        messages.push(JSON.parse(line));
      } catch {
        // JSON.parse includes a fragment of the message in its error.
        throw new A2UIError('This A2UI answer is incomplete or contains invalid JSON.');
      }
    }
  }
  check(
    messages.length > 0 && messages.length <= MAX_MESSAGES && messages.every(record),
    'Expected a list of 1 to 256 A2UI messages.'
  );
  return messages;
}

const allowed: Record<string, string[]> = {
  createSurface: ['surfaceId', 'catalogId', 'sendDataModel', 'components', 'dataModel'],
  updateComponents: ['surfaceId', 'components'],
  updateDataModel: ['surfaceId', 'path', 'value'],
  deleteSurface: ['surfaceId'],
};

function updateComponents(surface: Surface, list: unknown) {
  check(
    Array.isArray(list) && list.length > 0 && list.length <= MAX_COMPONENTS,
    'An A2UI update must contain 1 to 256 components.'
  );
  const batch = new Set<string>();
  for (const item of list) {
    validateComponent(item);
    check(!batch.has(item.id), 'A component appears twice in the same A2UI update.');
    batch.add(item.id);
    surface.components.set(item.id, item);
  }
  check(surface.components.size <= MAX_COMPONENTS, 'This A2UI surface has too many components.');
}

function apply(surfaces: Map<string, Surface>, message: unknown) {
  check(
    record(message) && message.version === VERSION && Object.keys(message).length === 2,
    'Expected a single A2UI 1.0 operation.'
  );
  const key = Object.keys(message).find((k) => k !== 'version');
  check(key && owns(allowed, key), 'This A2UI operation is not supported.');
  const body = message[key];
  check(
    record(body) && Object.keys(body).every((field) => allowed[key].includes(field)),
    'Unexpected fields in an A2UI operation.'
  );
  const id = body.surfaceId;
  identifier(id);
  if (key === 'createSurface') {
    check(
      !surfaces.has(id) && surfaces.size < MAX_SURFACES,
      'Duplicate or too many A2UI surfaces.'
    );
    check(
      body.catalogId === CATALOG_ID &&
        (!owns(body, 'sendDataModel') || body.sendDataModel === false),
      'Only the local Biorouter catalog without data sharing is supported.'
    );
    const dataModel = owns(body, 'dataModel') ? body.dataModel : {};
    check(record(dataModel), 'The A2UI data model must be an object.');
    new JsonBudget().inspect(dataModel);
    const surface: Surface = {
      surfaceId: id,
      catalogId: CATALOG_ID,
      components: new Map(),
      dataModel,
    };
    if (owns(body, 'components')) updateComponents(surface, body.components);
    surfaces.set(id, surface);
    return;
  }
  const surface = surfaces.get(id);
  check(surface, 'Create an A2UI surface before updating or deleting it.');
  switch (key) {
    case 'updateComponents':
      updateComponents(surface, body.components);
      break;
    case 'updateDataModel': {
      const path = owns(body, 'path') ? body.path : '';
      check(
        typeof path === 'string' && owns(body, 'value'),
        'An A2UI data update needs a valid path and value.'
      );
      surface.dataModel = writeModel(surface.dataModel, path, body.value);
      break;
    }
    case 'deleteSurface':
      surfaces.delete(id);
  }
}

function resolveTree(surface: Surface, budget: JsonBudget) {
  const visited = new Map<string, Component>();
  function visit(id: string, depth: number, parent?: Component) {
    check(
      depth <= MAX_DEPTH && !visited.has(id),
      'A2UI components must form a tree up to 32 levels deep.'
    );
    const node = resolve(surface, id, budget);
    if (parent) validateChild(parent, node);
    visited.set(id, node);
    if (typeof node.child === 'string') visit(node.child, depth + 1, node);
    if (Array.isArray(node.children)) {
      for (const child of node.children) visit(child, depth + 1, node);
    }
  }
  visit('root', 1);
  check(
    surface.components.size === visited.size,
    'A component is disconnected from its A2UI surface.'
  );
  return visited;
}

function resolve(surface: Surface, id: string, budget: JsonBudget): Component {
  const raw = surface.components.get(id);
  check(raw && raw.id === id, 'An A2UI root or child component is missing.');
  const component = bind(raw, surface.dataModel);
  budget.inspect(component);
  validateComponent(component);
  validateContent(component);
  return component;
}

/** Fold one complete answer atomically. No model or component cache survives
 * across answers. Retain raw bindings for subsequent local form edits. */
export function foldMessages(messages: unknown[]): Surface[] {
  check(
    Array.isArray(messages) && messages.length > 0 && messages.length <= MAX_MESSAGES,
    'Expected 1 to 256 A2UI messages.'
  );
  const surfaces = new Map<string, Surface>();
  const input = new JsonBudget();
  for (const message of messages) {
    input.inspect(message, true);
    apply(surfaces, message);
  }
  validateQuestions(surfaces.values());
  const expanded = new JsonBudget();
  for (const surface of surfaces.values()) resolveTree(surface, expanded);
  return Array.from(surfaces.values());
}

export function resolveComponent(surface: Surface, id: string): Component {
  return resolve(surface, id, new JsonBudget());
}

export function resolveComponents(surface: Surface): Map<string, Component> {
  return resolveTree(surface, new JsonBudget());
}

/** Revalidate edits, including array indexes and the expanded model size,
 * without mutating the original surface or changing any other answer. */
export function setModelValue(dataModel: unknown, path: string, value: unknown): unknown {
  new JsonBudget().inspect(path);
  const result = writeModel(dataModel, path, value);
  new JsonBudget().inspect(result);
  return result;
}
