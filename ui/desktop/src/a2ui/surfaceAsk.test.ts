import { describe, expect, it } from 'vitest';
import { foldMessages, resolveComponents } from './engine';
import { CATALOG_ID, type Component } from './protocol';
import { surfaceAsk } from './surfaceAsk';

const asked = (components: Component[]) =>
  surfaceAsk(
    resolveComponents(
      foldMessages([
        {
          version: '1.0',
          createSurface: { surfaceId: 's', catalogId: CATALOG_ID, components, dataModel: {} },
        },
      ])[0]
    )
  );

describe('what a view asks', () => {
  it('is nothing without a part that asks', () => {
    expect(asked([{ id: 'root', component: 'Text', text: 'Nothing.' }])).toBeUndefined();
  });

  it('is one block at the last part that asks, and boxes that held only the others draw nothing', () => {
    const found = asked([
      { id: 'root', component: 'Column', children: ['words', 'card', 'two'] },
      { id: 'words', component: 'Text', text: 'Two things.' },
      { id: 'card', component: 'Card', child: 'one' },
      { id: 'one', component: 'Question', question: 'Which cohort?', options: ['A', 'B'] },
      { id: 'two', component: 'Question', question: 'Which arm?', options: ['C', 'D'] },
    ])!;
    expect(found.at).toBe('two');
    expect([...found.hidden]).toEqual(['one', 'card']);
    expect(found.ask.kind).toBe('question');
    expect(found.ask.fields.map(({ name, label }) => [name, label])).toEqual([
      ['one', 'Which cohort?'],
      ['two', 'Which arm?'],
    ]);
    expect(found.inputs.size).toBe(0);
  });

  it('reads a settings form of a stored chat, its lists, limits and starting values', () => {
    const { ask } = asked([
      {
        id: 'root',
        component: 'ParameterForm',
        title: 'Compare groupings',
        fields: [
          {
            name: 'limit',
            label: 'Limit',
            type: 'number',
            min: -1,
            max: 10,
            required: true,
            value: 2,
          },
          { name: 'group', label: 'Grouping', type: 'select', options: ['Day', 'Week'] },
          { name: 'labels', label: 'Show labels', type: 'boolean', value: false },
          { name: 'note', label: 'Notes', type: 'text' },
        ],
        submitLabel: 'Compare groupings',
      },
    ])!;
    expect(ask).toMatchObject({ kind: 'form', title: 'Compare groupings' });
    expect(ask.fields.map(({ type, label }) => [type, label])).toEqual([
      ['number', 'Limit'],
      ['choice', 'Grouping'],
      ['boolean', 'Show labels'],
      ['text', 'Notes'],
    ]);
    expect(ask.fields[0]).toMatchObject({ min: -1, max: 10, value: 2, required: true });
    // Its list had no room for other words, so none are offered.
    expect(ask.fields[1]).toMatchObject({ closed: true });
  });

  it('reads loose fields of a stored chat as one form, and a decision as a question', () => {
    const found = asked([
      { id: 'root', component: 'Row', children: ['name', 'group', 'flag'] },
      { id: 'name', component: 'TextField', label: 'Study', value: 'July' },
      {
        id: 'group',
        component: 'ChoicePicker',
        label: 'Group',
        options: [
          { label: 'Control', value: 'c' },
          { label: 'Treatment', value: 't' },
        ],
        value: 't',
      },
      { id: 'flag', component: 'CheckBox', label: 'Compare groups', value: true },
    ])!;
    expect(found.at).toBe('flag');
    expect(found.ask.kind).toBe('form');
    expect(found.ask.fields.map(({ value }) => value)).toEqual(['July', 'Treatment', true]);
    expect([...found.inputs.values()].map(({ id }) => id)).toEqual(['name', 'group', 'flag']);

    const decision = asked([
      {
        id: 'root',
        component: 'Decision',
        question: 'Which wording?',
        choices: [
          { label: 'Short', value: 's' },
          { label: 'Long', value: 'l' },
        ],
      },
    ])!;
    expect(decision.ask).toMatchObject({ kind: 'question', fields: [{ label: 'Which wording?' }] });
  });
});
