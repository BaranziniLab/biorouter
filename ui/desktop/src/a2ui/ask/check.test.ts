import { describe, expect, it } from 'vitest';
import { cleanField, startAnswer } from './ask';
import { isPastRange, problems, rangeOf } from './check';
import { MAX_ANSWER_BYTES, type Ask, type AskField } from './types';

const field = (rest: Record<string, unknown>): AskField =>
  cleanField({ name: 'f', label: 'Field', ...rest })!;
const problemOf = (rest: Record<string, unknown>, value?: unknown, ask: Partial<Ask> = {}) => {
  const it: Ask = { key: 'a', kind: 'form', fields: [field(rest)], ...ask };
  const answer = startAnswer(it);
  if (value !== undefined) answer.values.f = value;
  return problems(it, answer).f;
};

describe('the step of a number', () => {
  it.each([
    [{ min: 3, max: 12 }, 1],
    [{ min: 0, max: 90 }, 1],
    [{ min: 0, max: 1 }, 0.01],
    [{ min: 0, max: 1000 }, 10],
    [{ min: 0, max: 3, value: 1.5 }, 0.05],
    [{ min: 0, max: 3, value: 1.25 }, 0.01],
    [{ value: 10 }, 1],
    [{ min: 0, max: 20, step: 2.5 }, 2.5],
  ])('%j moves by %d', (rest, step) => {
    expect(rangeOf(field({ type: 'number', ...rest })).step).toBe(step);
  });

  it('takes any number unless a whole step was asked for', () => {
    expect(problemOf({ type: 'number', min: 3, max: 12 }, 7.5)).toBeUndefined();
    expect(problemOf({ type: 'number', min: 3, max: 12, step: 1 }, 7.5)).toBe(
      'Enter a whole number.'
    );
    expect(problemOf({ type: 'number', min: 0, max: 1, step: 0.5 }, 0.75)).toBeUndefined();
  });
});

describe('what stands between an answer and Send', () => {
  it.each([
    ['a number out of range', { type: 'number', min: 1, max: 20 }, 42, 'Enter 1 to 20.'],
    ['a number too small', { type: 'number', min: 1 }, 0, 'Enter 1 or more.'],
    ['a number too large', { type: 'number', max: 20 }, 21, 'Enter 20 or less.'],
    ['not a number', { type: 'number' }, '1e', 'Enter a number.'],
    ['a missing number', { type: 'number', required: true }, undefined, 'Enter a number.'],
    ['half a range', { type: 'number', value: [1, 2] }, [1, undefined], 'Enter a number.'],
    [
      'a range backwards',
      { type: 'number', value: [1, 2] },
      [9, 2],
      'Put the smaller number first.',
    ],
    ['a day that is none', { type: 'date' }, '2026-02-30', 'Enter a date like 2026-11-02.'],
    ['a day written otherwise', { type: 'date' }, '11/2/2026', 'Enter a date like 2026-11-02.'],
    [
      'days backwards',
      { type: 'date', value: ['2026-01-01', '2026-01-02'] },
      ['2026-11-02', '2026-01-02'],
      'Put the earlier date first.',
    ],
    [
      'nothing chosen',
      { type: 'choice', options: ['a'], required: true },
      undefined,
      'Choose one.',
    ],
    [
      'none of several',
      { type: 'choice', options: ['a'], required: true, many: true },
      [],
      'Choose at least one.',
    ],
    [
      'own words not written',
      { type: 'choice', options: ['a'] },
      { other: '  ' },
      'Write your answer.',
    ],
    ['empty text', { type: 'text', required: true }, ' ', 'Fill this in.'],
    [
      'no rows',
      { type: 'table', columns: ['a'], rows: [['x']], required: true },
      [],
      'Pick at least one row.',
    ],
    [
      'a cell too long',
      { type: 'table', columns: ['a', 'b'], rows: [['x', 'y']], edit: ['b'] },
      { x: { b: 'z'.repeat(61) } },
      'Keep each cell to 60 characters.',
    ],
    ['no file', { type: 'file', required: true }, undefined, 'Choose a file.'],
    ['no folder', { type: 'file', folder: true, required: true }, undefined, 'Choose a folder.'],
  ])('%s', (_name, rest, value, words) => {
    expect(problemOf(rest, value)).toBe(words);
  });

  it('is nothing for an answer that is ready', () => {
    expect(problemOf({ type: 'number', min: 1, max: 20 }, 20)).toBeUndefined();
    expect(problemOf({ type: 'date' }, '2028-02-29')).toBeUndefined();
    expect(problemOf({ type: 'boolean' })).toBeUndefined();
    expect(
      problemOf({ type: 'table', columns: ['a', 'b'], rows: [['x', 'y']], edit: ['b'] })
    ).toBeUndefined();
  });

  it('asks for something in a form that is all optional, except from another server', () => {
    expect(problemOf({ type: 'text' })).toBe('Fill in at least one field.');
    expect(problemOf({ type: 'table', columns: ['a'], rows: [['x']] })).toBe(
      'Pick at least one row.'
    );
    expect(problemOf({ type: 'text' }, undefined, { server: 'GitHub' })).toBeUndefined();
  });

  it('says what to shorten when the words do not fit in one message', () => {
    expect(problemOf({ type: 'text', long: true }, 'é'.repeat(MAX_ANSWER_BYTES / 2))).toBe(
      'Shorten the text.'
    );
    const rows = Array.from({ length: 100 }, (_, i) => [`${i}`.padEnd(100, 'x')]);
    expect(
      problemOf(
        { type: 'table', columns: ['a'], rows },
        rows.map(([name]) => name)
      )
    ).toBe('Pick fewer rows.');
  });
});

describe('a number no more typing can fix', () => {
  const width = field({ type: 'number', min: 10, max: 20 });
  it('is past the end it grows toward', () => {
    expect(isPastRange(width, 42)).toBe(true);
    // The first digit of 15.
    expect(isPastRange(width, 1)).toBe(false);
    expect(isPastRange(field({ type: 'number', min: -5, max: 5 }), -9)).toBe(true);
    expect(isPastRange(width, '4x')).toBe(false);
  });
});
