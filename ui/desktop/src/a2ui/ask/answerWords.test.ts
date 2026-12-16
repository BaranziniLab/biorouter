// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import {
  answerWords,
  controlsWords,
  controlWords,
  hasFreeWords,
  wordsByField,
} from './answerWords';
import { cleanField, startAnswer } from './ask';
import type { Ask, AskField } from './types';

// `answer.rs` in `biorouter-mcp` writes the same words from the same cases.
interface Case {
  name: string;
  kind: Ask['kind'];
  fields: AskField[];
  /** What the person changed. A field left out keeps its suggested value. */
  values?: Record<string, unknown>;
  moreOpened?: boolean;
  words: string;
  /** What a waiting question sends, field by field. `answer.rs` makes `words` of it. */
  byField: Record<string, string>;
}
const CORPUS: Case[] = JSON.parse(
  readFileSync(
    new URL(
      '../../../../../crates/biorouter-mcp/tests/fixtures/a2ui/answers.json',
      import.meta.url
    ),
    'utf8'
  )
);

const build = ({ kind, fields, values, moreOpened = false }: Case) => {
  const ask: Ask = { key: 'a', kind, fields: fields.map((field) => cleanField(field)!) };
  const answer = startAnswer(ask);
  return { ask, answer: { values: { ...answer.values, ...values }, moreOpened } };
};

describe('the words of an answer', () => {
  it.each(CORPUS)('$name', (entry) => {
    const { ask, answer } = build(entry);
    expect(answerWords(ask, answer)).toBe(entry.words);
  });

  it.each(CORPUS)('$name, field by field as a waiting question sends it', (entry) => {
    const { ask, answer } = build(entry);
    expect(wordsByField(ask, answer)).toEqual(entry.byField);
  });

  it('knows when the person used words of their own', () => {
    const free = CORPUS.filter((entry) => {
      const { ask, answer } = build(entry);
      return hasFreeWords(ask, answer);
    });
    expect(free.map(({ name }) => name)).toEqual(['own words, after what was chosen']);
  });
});

describe('the words of an answer, field by field', () => {
  const say = (kind: Ask['kind'], raw: AskField[], values: Record<string, unknown>) =>
    wordsByField(
      { key: 'a', kind, fields: raw.map((field) => cleanField(field)!) },
      {
        values,
        moreOpened: false,
      }
    );

  it('is what each field says, without the empty ones and those behind More options', () => {
    expect(
      say(
        'form',
        [
          { name: 'run', label: 'Run', type: 'text' },
          { name: 'width', label: 'Width', type: 'number', min: 1, max: 9, unit: 'in' },
          { name: 'keep', label: 'Keep it', type: 'boolean' },
          { name: 'note', label: 'Note', type: 'text' },
          { name: 'dpi', label: 'DPI', type: 'number', more: true },
        ],
        { run: ' July ', width: 7, keep: false, note: '  ', dpi: 300 }
      )
    ).toEqual({ run: 'July', width: '7 in', keep: 'No' });
  });

  it('gives a corrected table one line for each cell that changed, or says there is none', () => {
    const table: AskField = {
      name: 'samples',
      label: 'Samples',
      type: 'table',
      columns: ['Sample', 'Tissue'],
      rows: [
        ['S1', 'Liver'],
        ['S2', 'Kidny'],
      ],
      edit: ['Tissue'],
    };
    expect(say('form', [table], { samples: { S2: { Tissue: 'Kidney' } } })).toEqual({
      samples: 'S2, Tissue: Kidney',
    });
    expect(say('form', [table], { samples: {} })).toEqual({ samples: 'no changes' });
  });
});

describe('the words of the controls under a figure', () => {
  const fields: AskField[] = [
    { name: 'fc', label: 'Fold change', type: 'number', min: 0, max: 3, step: 0.1 },
    {
      name: 'p',
      label: 'P below',
      type: 'choice',
      options: [{ label: 'Strict', value: 0.001 }, { label: 'Usual', value: 0.05 }, '0.1'],
    },
    { name: 'names', label: 'Gene names', type: 'boolean' },
  ];

  it('says a choice by the label the person reads, whatever the chart reads', () => {
    expect(controlWords(fields[1], 0.001)).toBe('Strict');
    expect(controlWords(fields[1], '0.1')).toBe('0.1');
    expect(controlWords(fields[1], 'gone')).toBe('');
  });

  it('is one line for the figure and one for each control', () => {
    expect(controlsWords('Placenta at 4,300 m', fields, { fc: 1.5, p: 0.05, names: false })).toBe(
      'Use these values in “Placenta at 4,300 m”\nFold change: 1.5\nP below: Usual\nGene names: No'
    );
  });

  it('cuts a long title at 80 characters', () => {
    const [first] = controlsWords('word '.repeat(40), [], {}).split('\n');
    expect(first.length).toBeLessThanOrEqual('Use these values in “”'.length + 80);
    expect(first).toMatch(/…”$/);
  });
});
