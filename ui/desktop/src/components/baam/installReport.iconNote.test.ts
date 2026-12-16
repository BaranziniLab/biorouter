import { describe, expect, it } from 'vitest';
import { iconNoteOf, withIconNote } from './installReport';

const MISSING = 'This skill has no icon yet, so it shows a plain one.';
const NOT_USED = 'Its icon was not used. Run biorouter icon check to see why.';

describe('the icon sentence an install report carries', () => {
  it('is absent when every installed unit has a fine icon', () => {
    expect(iconNoteOf([{}, { iconNote: null }, { iconNote: '' }])).toBeUndefined();
    expect(iconNoteOf([])).toBeUndefined();
  });

  it('says each distinct sentence once, in the order the units installed', () => {
    expect(iconNoteOf([{ iconNote: MISSING }])).toBe(MISSING);
    expect(iconNoteOf([{ iconNote: MISSING }, { iconNote: MISSING }])).toBe(MISSING);
    expect(iconNoteOf([{ iconNote: NOT_USED }, {}, { iconNote: MISSING }])).toBe(
      `${NOT_USED} ${MISSING}`
    );
  });

  it('ignores a value that is not a sentence', () => {
    expect(iconNoteOf([{ iconNote: 7 }, { iconNote: { text: MISSING } }])).toBeUndefined();
  });

  it('follows the toast message, which is otherwise unchanged', () => {
    const toast = { title: '1 skill installed', msg: 'Added to Biorouter Skills: tubes' };
    expect(withIconNote(toast, undefined)).toBe(toast);
    expect(withIconNote(toast, MISSING)).toEqual({
      title: '1 skill installed',
      msg: `Added to Biorouter Skills: tubes. ${MISSING}`,
    });
    expect(withIconNote({ title: 't', msg: 'Installed.' }, NOT_USED).msg).toBe(
      `Installed. ${NOT_USED}`
    );
    expect(withIconNote({ title: 't', msg: '' }, NOT_USED).msg).toBe(NOT_USED);
  });
});
