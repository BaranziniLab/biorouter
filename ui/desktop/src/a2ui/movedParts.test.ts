import { describe, expect, it } from 'vitest';
import { foldMessages, resolveComponents } from './engine';
import { controlsOf, isMovedBy, withValue } from './movedParts';
import { CATALOG_ID, type Component } from './protocol';

const view = (components: Component[], dataModel: Record<string, unknown>) =>
  foldMessages([
    {
      version: '1.0',
      createSurface: { surfaceId: 's', catalogId: CATALOG_ID, components, dataModel },
    },
  ])[0];
const path = (at: string) => ({ '@path': at });
const slider = (name: string, at: string) => ({
  name,
  label: name,
  type: 'number',
  min: 1,
  max: 60,
  step: 1,
  value: path(at),
});
const bars = (id: string, rest: Record<string, unknown>) => ({
  id,
  component: 'Histogram',
  title: id,
  values: [1, 2, 3, 4],
  ...rest,
});

const surface = view(
  [
    { id: 'root', component: 'Column', children: ['a', 'row', 'b', 'other', 'words'] },
    bars('a', { bins: path('/one/bins') }),
    { id: 'row', component: 'Controls', fields: [slider('bins', '/one/bins')] },
    bars('b', { bins: path('/two/bins') }),
    { id: 'other', component: 'Controls', fields: [slider('bins', '/two/bins')] },
    { id: 'words', component: 'Text', text: 'Two samples.' },
  ],
  { one: { bins: 4 }, two: { bins: 8 } }
);
const part = (id: string) => surface.components.get(id)!;

describe('what a row of controls moves', () => {
  it('is each part that reads a value it writes, and no row of controls', () => {
    const moved = (row: string) =>
      [...surface.components.values()]
        .filter((other) => isMovedBy(other, part(row)))
        .map(({ id }) => id);
    expect(moved('row')).toEqual(['a']);
    expect(moved('other')).toEqual(['b']);
    expect(controlsOf(surface, 'a')).toEqual(['row']);
    expect(controlsOf(surface, 'b')).toEqual(['other']);
    expect(controlsOf(surface, 'words')).toEqual([]);
    expect(controlsOf(surface, 'gone')).toEqual([]);
  });

  it('is also a part that reads what holds the value, or a part of it', () => {
    const nested = view(
      [
        { id: 'root', component: 'Column', children: ['chart', 'row'] },
        bars('chart', { look: path('/look') }),
        {
          id: 'row',
          component: 'Controls',
          fields: [{ ...slider('text', '/look/text'), min: 12, max: 24 }],
        },
      ],
      { look: { text: 18 } }
    );
    expect(controlsOf(nested, 'chart')).toEqual(['row']);
  });
});

describe('one value moved', () => {
  const nodes = resolveComponents(surface);
  const next = withValue(surface, nodes, '/one/bins', 12);

  it('works out again only what reads it, and leaves the source as it was', () => {
    expect(next.nodes.get('a')!.bins).toBe(12);
    expect(surface.dataModel).toEqual({ one: { bins: 4 }, two: { bins: 8 } });
    expect(next.nodes.get('b')).toBe(nodes.get('b'));
    expect(next.nodes.get('words')).toBe(nodes.get('words'));
    // The same values, not equal ones: a chart of 5,000 points does not read them again.
    expect(next.nodes.get('a')!.values).toBe(nodes.get('a')!.values);
    expect([...next.nodes.keys()]).toEqual([...nodes.keys()]);
  });

  it('refuses a value that the part cannot hold', () => {
    expect(() => withValue(surface, nodes, '/one/bins', 0)).toThrow();
    expect(() => withValue(surface, nodes, '/one/bins', 'many')).toThrow();
  });
});
