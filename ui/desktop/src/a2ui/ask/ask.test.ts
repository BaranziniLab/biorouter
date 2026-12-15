import { describe, expect, it } from 'vitest';
import type { Component } from '../protocol';
import {
  askFromSurface,
  choicesOf,
  cleanField,
  isChips,
  shownFields,
  startAnswer,
  tableOf,
} from './ask';
import type { Ask, AskField } from './types';

const surface = (...components: Array<Record<string, unknown> & { id: string }>) => {
  const all = new Map(components.map((it) => [it.id, it as unknown as Component]));
  return askFromSurface(components[0] as unknown as Component, all);
};
const question = (label: string, options: unknown[], rest: Record<string, unknown> = {}): Ask => ({
  key: 'q',
  kind: 'question',
  fields: [cleanField({ name: 'q', type: 'choice', label, options, ...rest })!],
});

describe('a question or a form out of a surface', () => {
  it('takes the questions in the order they are drawn, and names the block by all of them', () => {
    const ask = surface(
      { id: 'root', component: 'Column', children: ['b', 'a'] },
      { id: 'a', component: 'Question', question: 'Which site?', options: ['Puno', 'Lima'] },
      { id: 'b', component: 'Question', question: 'Which tissue?', options: ['Cord', 'Placenta'] }
    );
    expect(ask?.kind).toBe('question');
    expect(ask?.key).toBe('b+a');
    expect(ask?.fields.map(({ name, label, required }) => [name, label, required])).toEqual([
      ['b', 'Which tissue?', true],
      ['a', 'Which site?', true],
    ]);
  });

  it('takes a form with its title, its note and its fields', () => {
    const ask = surface({
      id: 'root',
      component: 'Form',
      title: 'Volcano  plot',
      note: 'For the paper',
      fields: [
        { name: 'p', label: 'P below', type: 'choice', options: [0.05, 0.01], value: 0.05 },
        { name: 'x', label: 'Not a field', type: 'password' },
      ],
    });
    expect(ask).toMatchObject({ kind: 'form', title: 'Volcano plot', note: 'For the paper' });
    expect(ask?.fields).toHaveLength(1);
    // A number is chosen by the label a person reads.
    expect(ask?.fields[0].value).toBe('0.05');
  });

  it('is nothing when the surface asks nothing', () => {
    expect(surface({ id: 'root', component: 'Text', text: 'Hello' })).toBeUndefined();
    expect(surface({ id: 'root', component: 'Form', fields: [] })).toBeUndefined();
  });

  it('cleans every word once, so two labels that look the same are one', () => {
    const field = cleanField({
      name: 'q',
      type: 'choice',
      label: 'Which\u200b  site?',
      options: ['Lima', 'Li\u200bma', { label: 'Puno', note: 'At\n3,800 m' }, '\u2063'],
      value: 'Lima',
    })!;
    expect(field.label).toBe('Which site?');
    expect(choicesOf(field).map(({ label }) => label)).toEqual(['Lima', 'Puno']);
    expect(choicesOf(field)[1].note).toBe('At 3,800 m');
  });

  it('keeps only a sketch and a color the app can draw', () => {
    const field = cleanField({
      name: 'q',
      type: 'choice',
      label: 'Look',
      options: [
        { label: 'Bars', sketch: 'bar', color: 2 },
        { label: 'Other', sketch: 'https://example.org/x.png', color: 40 },
      ],
    })!;
    expect(choicesOf(field)).toEqual([
      expect.objectContaining({ label: 'Bars', sketch: 'bar', color: 2 }),
      expect.objectContaining({ label: 'Other', sketch: undefined, color: undefined }),
    ]);
  });

  it('reads the cells of a table as they are shown', () => {
    const field = cleanField({
      name: 't',
      type: 'table',
      label: 'Samples',
      columns: ['Sample', 'Reads', 'Paired'],
      rows: [
        ['S07', 12.5, true],
        ['S11', null, false],
      ],
    })!;
    expect(tableOf(field)).toEqual({
      columns: ['Sample', 'Reads', 'Paired'],
      rows: [
        ['S07', '12.5', 'Yes'],
        ['S11', '', 'No'],
      ],
      edit: [],
    });
  });
});

describe('the fields on the screen', () => {
  const fields: AskField[] = [
    {
      name: 'look',
      label: 'Look',
      type: 'choice',
      options: ['Boxes', 'Points'],
      value: 'Boxes',
      closed: true,
    },
    { name: 'size', label: 'Size', type: 'number', value: 3, when: { name: 'look', is: 'Points' } },
    { name: 'big', label: 'Why', type: 'text', when: { name: 'size', is: 3 } },
    { name: 'title', label: 'Title', type: 'text', value: 'Counts', more: true },
  ];
  const ask: Ask = { key: 'f', kind: 'form', fields };
  const names = (answer: ReturnType<typeof startAnswer>) =>
    shownFields(ask, answer).map(({ name }) => name);

  it('starts from what was suggested', () => {
    const answer = startAnswer(ask);
    expect({ ...answer.values }).toEqual({ look: 'Boxes', size: 3, title: 'Counts' });
    expect(answer.moreOpened).toBe(false);
  });

  it('shows a field only with the answer it waits for, and not through a hidden one', () => {
    const answer = startAnswer(ask);
    expect(names(answer)).toEqual(['look']);
    expect(names({ ...answer, values: { ...answer.values, look: 'Points' } })).toEqual([
      'look',
      'size',
      'big',
    ]);
  });

  it('shows the rest once More options was opened', () => {
    expect(names({ ...startAnswer(ask), moreOpened: true })).toEqual(['look', 'title']);
  });
});

describe('answers that are buttons', () => {
  it.each([
    ['Which patients next?', ['Stage II', 'Stage III', 'All stages, side by side']],
    ['Keep the paired samples?', ['Yes', 'No']],
    ['Which samples?', ['Post-treatment', 'Baseline']],
  ])('%s', (label, options) => {
    expect(isChips(question(label, options))).toBe(true);
  });

  it.each([
    ['Delete the old counts?', ['Yes', 'No']],
    ['What about the two samples?', ['Remove them', 'Keep them']],
    ['The folder has a figure already.', ['Overwrite', 'Save beside it']],
    ['The folder has a figure already.', ['Replace it', 'Stop']],
    ['What next?', ['Send it to the group', 'Wait']],
    ['What next?', ['Email the report', 'Wait']],
    ['What next?', ['Post it', 'Wait']],
    ['What next?', ['Publish', 'Wait']],
    ['Ready?', ['Submit the job', 'Wait']],
    ['Which plan?', ['Pay now', 'Later']],
    ['Start over?', ['Reset', 'Go on']],
  ])('is rows where a press would be hard to undo: %s %s', (label, options) => {
    expect(isChips(question(label, options))).toBe(false);
  });

  it('is rows for anything that does not read in one glance', () => {
    const two = ['Puno', 'Lima'];
    expect(isChips(question('Which site?', two))).toBe(true);
    expect(isChips(question('Which site?', ['Puno']))).toBe(false);
    expect(isChips(question('Which site?', ['a', 'b', 'c', 'd', 'e', 'f']))).toBe(false);
    expect(isChips(question('Which site?', [...two, 'A place at 4,300 m above the sea']))).toBe(
      false
    );
    expect(isChips(question('Which site?', [...two, { label: 'Cusco', note: 'New' }]))).toBe(false);
    expect(isChips(question('Which site?', two, { many: true }))).toBe(false);
    expect(isChips(question('Which site?', two, { help: 'One only' }))).toBe(false);
    expect(isChips({ ...question('Which site?', two), server: 'GitHub' })).toBe(false);
    const long = Array.from({ length: 5 }, (_, i) => `Samples taken in week ${i}`);
    expect(isChips(question('Which weeks?', long))).toBe(false);
  });
});
