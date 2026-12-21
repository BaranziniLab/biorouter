import { askFromSurface, cleanField, inOrder } from './ask/ask';
import type { Ask, AskField } from './ask/types';
import { record } from './data';
import { plainText } from './plainText';
import type { Component } from './protocol';

/** The parts of a view that ask. All but the first two are older ones that stored chats still hold. */
const ASKING = new Set([
  'Question',
  'Form',
  'Decision',
  'ParameterForm',
  'TextField',
  'ChoicePicker',
  'CheckBox',
]);
const FORMS = new Set(['Form', 'ParameterForm']);

/** What a view asks, as the one block it is drawn as. */
export interface SurfaceAsk {
  ask: Ask;
  confirmSuggestions: boolean;
  /** The part the block stands at: the last that asks, so the words before it are read first. */
  at: string;
  /** The parts that draw nothing of their own: the rest that ask, and the boxes that held only them. */
  hidden: ReadonlySet<string>;
  /** The older field each entry comes from. A value in it may be shown elsewhere in the view too. */
  inputs: ReadonlyMap<string, Component>;
}

const nameOf = (part: Component, field = '') => `${part.id}/${field}`;

/** An older part as fields of today. */
function fieldsOf(part: Component): AskField[] {
  const field = (raw: Record<string, unknown>, name?: string) => {
    const made = cleanField({ ...raw, name: nameOf(part, name) });
    return made ? [made] : [];
  };
  const { label, value, options } = part;
  switch (part.component) {
    case 'TextField':
      return field({ label, value, type: 'text' });
    case 'CheckBox':
      return field({ label, value, type: 'boolean' });
    case 'ChoicePicker':
      return field({ label, value, options, type: 'choice', closed: true });
    case 'Decision':
      return field({
        label: part.question,
        options: part.choices,
        type: 'choice',
        required: true,
      });
    case 'ParameterForm':
      return (Array.isArray(part.fields) ? part.fields : [])
        .filter(record)
        .flatMap((raw) =>
          field(
            raw.type === 'select' ? { ...raw, type: 'choice', closed: true } : raw,
            String(raw.name)
          )
        );
    default:
      return askFromSurface(part, new Map([[part.id, part]]))?.fields ?? [];
  }
}

function olderAsk(parts: Component[]): Ask | undefined {
  const fields = parts.flatMap(fieldsOf);
  if (!fields.length) return undefined;
  const form = parts.length === 1 && FORMS.has(parts[0].component) ? parts[0] : undefined;
  const words = (value: unknown) =>
    typeof value === 'string' ? plainText(value) || undefined : undefined;
  return {
    key: parts.map(({ id }) => id).join('+'),
    title: words(form?.title),
    note: words(form?.note ?? form?.caption),
    fields,
    kind: parts.every(({ component }) => component === 'Question' || component === 'Decision')
      ? 'question'
      : 'form',
  };
}

/** Gathers what a view asks into one block with one Send, or `undefined` when it asks nothing. */
export function surfaceAsk(nodes: Map<string, Component>): SurfaceAsk | undefined {
  const root = nodes.get('root');
  const parts = root ? inOrder(root, nodes).filter((part) => ASKING.has(part.component)) : [];
  if (!root || !parts.length) return undefined;
  const confirmSuggestions = parts.every(
    ({ component }) => component === 'Question' || component === 'Form'
  );
  const ask = confirmSuggestions
    ? askFromSurface(root, nodes)
    : olderAsk(parts);
  if (!ask) return undefined;

  const at = parts[parts.length - 1].id;
  const hidden = new Set<string>();
  const draws = (id: string): boolean => {
    const part = nodes.get(id);
    const inside = part?.component === 'Card' ? [part.child as string] : part?.children;
    const drawn = Array.isArray(inside)
      ? (inside as string[]).map(draws).some(Boolean)
      : id === at || !part || !ASKING.has(part.component);
    if (!drawn) hidden.add(id);
    return drawn;
  };
  draws('root');
  return {
    ask,
    confirmSuggestions,
    at,
    hidden,
    inputs: new Map(
      parts
        .filter(({ component }) => ['TextField', 'ChoicePicker', 'CheckBox'].includes(component))
        .map((part) => [nameOf(part), part])
    ),
  };
}
