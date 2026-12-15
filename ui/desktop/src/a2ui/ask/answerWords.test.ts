import { describe, expect, it } from 'vitest';
import { answerWords, controlsWords, controlWords, hasFreeWords } from './answerWords';
import { cleanField, startAnswer } from './ask';
import type { Ask, AskField } from './types';

/**
 * Plain data on purpose: `answer.rs` in `biorouter-mcp` has to write the same words, so these cases
 * move as they are into the corpus both read (`tests/fixtures/a2ui/answers.json`).
 */
interface Case {
  name: string;
  kind: Ask['kind'];
  fields: AskField[];
  /** What the person changed. A field left out keeps its suggested value. */
  values?: Record<string, unknown>;
  moreOpened?: boolean;
  words: string;
}

const choice = (label: string, options: unknown[], rest = {}): AskField => ({
  name: label,
  label,
  type: 'choice',
  options,
  ...rest,
});
const FORMATS = choice('Export as what?', ['CSV table', 'PDF figure', 'R script'], { many: true });
const SAMPLES: AskField = {
  name: 'dates',
  label: 'Dates',
  type: 'table',
  columns: ['Sample', 'Collected', 'Site'],
  rows: [
    ['S07', '2026-03-14', 'Puno'],
    ['S11', '2026-03-17', 'Puno'],
  ],
};

const CORPUS: Case[] = [
  {
    name: 'one question',
    kind: 'question',
    fields: [choice('Which stage?', ['Stage II', 'Stage III'])],
    values: { 'Which stage?': 'Stage III' },
    words: 'Stage III',
  },
  {
    name: 'several answers, in the order they are drawn',
    kind: 'question',
    fields: [FORMATS],
    values: { 'Export as what?': ['PDF figure', 'CSV table'] },
    words: 'CSV table, PDF figure',
  },
  {
    name: 'several answers, one per line when one holds a comma',
    kind: 'question',
    fields: [choice('Which?', ['Puno, Peru', 'Lima'], { many: true })],
    values: { 'Which?': ['Puno, Peru', 'Lima'] },
    words: 'Puno, Peru\nLima',
  },
  {
    name: 'own words, after what was chosen',
    kind: 'question',
    fields: [FORMATS],
    values: { 'Export as what?': ['R script', { other: '  a Stata file ' }] },
    words: 'R script, a Stata file',
  },
  {
    name: 'two questions, one line each',
    kind: 'question',
    fields: [
      choice('Which control group?', ['Sea level residents', 'GTEx']),
      choice('Which site?', ['Puno', 'Lima'], { many: true }),
    ],
    values: { 'Which control group?': 'Sea level residents', 'Which site?': ['Puno', 'Lima'] },
    words: 'Which control group? Sea level residents\nWhich site? Puno, Lima',
  },
  {
    name: 'a form, one line each in order, as suggested',
    kind: 'form',
    fields: [
      choice('Look', ['Boxes', 'Points'], { value: 'Boxes', closed: true }),
      { name: 'w', label: 'Width', type: 'number', min: 3, max: 12, value: 7, unit: 'in' },
      { name: 'a', label: 'Age', type: 'number', min: 0, max: 90, value: [18, 65], unit: 'years' },
      { name: 'k', label: 'Keep pairs', type: 'boolean', value: true },
      { name: 'd', label: 'From', type: 'date', value: '2026-11-02' },
    ],
    words: 'Look: Boxes\nWidth: 7 in\nAge: 18 to 65 years\nKeep pairs: Yes\nFrom: 2026-11-02',
  },
  {
    name: 'an unticked box says No, since it was on the screen',
    kind: 'form',
    fields: [{ name: 'k', label: 'Keep pairs', type: 'boolean', value: true }],
    values: { k: false },
    words: 'Keep pairs: No',
  },
  {
    name: 'an empty field is left out',
    kind: 'form',
    fields: [
      { name: 'r', label: 'Run name', type: 'text' },
      { name: 'w', label: 'Width', type: 'number', value: 7 },
    ],
    values: { r: '   ' },
    words: 'Width: 7',
  },
  {
    name: 'a field behind More options is left out until it was opened',
    kind: 'form',
    fields: [
      { name: 'w', label: 'Width', type: 'number', value: 7 },
      { name: 't', label: 'Title', type: 'text', value: 'Counts', more: true },
    ],
    words: 'Width: 7',
  },
  {
    name: 'and sent once it was, with the value it showed',
    kind: 'form',
    fields: [
      { name: 'w', label: 'Width', type: 'number', value: 7 },
      { name: 't', label: 'Title', type: 'text', value: 'Counts', more: true },
    ],
    moreOpened: true,
    words: 'Width: 7\nTitle: Counts',
  },
  {
    name: 'a field its answer hides is left out',
    kind: 'form',
    fields: [
      choice('Look', ['Boxes', 'Points'], { value: 'Boxes', closed: true }),
      {
        name: 's',
        label: 'Point size',
        type: 'number',
        value: 3,
        when: { name: 'Look', is: 'Points' },
      },
    ],
    words: 'Look: Boxes',
  },
  {
    name: 'rows picked, by their first column',
    kind: 'form',
    fields: [{ ...SAMPLES, label: 'Samples', value: ['S07', 'S11'] }],
    words: 'Samples: S07, S11',
  },
  {
    name: 'names with a comma in one line ask for a stronger mark',
    kind: 'form',
    fields: [choice('Sites', ['Puno, Peru', 'Lima'], { many: true })],
    values: { Sites: ['Puno, Peru', 'Lima'] },
    words: 'Sites: Puno, Peru; Lima',
  },
  {
    name: 'cells fixed, only what changed',
    kind: 'form',
    fields: [{ ...SAMPLES, edit: ['Collected'] }],
    values: { dates: { S11: { Collected: ' 2026-03-14 ' }, S07: { Collected: '2026-03-14' } } },
    words: 'S11, Collected: 2026-03-14',
  },
  {
    name: 'a cell that was emptied says so',
    kind: 'form',
    fields: [{ ...SAMPLES, edit: ['Collected'] }],
    values: { dates: { S11: { Collected: '' } } },
    words: 'S11, Collected: empty',
  },
  {
    name: 'no cell changed',
    kind: 'form',
    fields: [{ ...SAMPLES, edit: ['Collected'] }],
    words: 'Dates: no changes',
  },
  {
    name: 'a folder, as the field shows it',
    kind: 'form',
    fields: [
      {
        name: 'f',
        label: 'Save to',
        type: 'file',
        folder: true,
        value: '~/Downloads/placenta',
      },
    ],
    words: 'Save to: ~/Downloads/placenta',
  },
];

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

  it('knows when the person used words of their own', () => {
    const free = CORPUS.filter((entry) => {
      const { ask, answer } = build(entry);
      return hasFreeWords(ask, answer);
    });
    expect(free.map(({ name }) => name)).toEqual(['own words, after what was chosen']);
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
