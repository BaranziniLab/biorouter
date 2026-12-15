import { describe, expect, it } from 'vitest';
import { panelBarFit } from './barFit';

const fit = (
  width: number,
  leftButtons: number,
  has: { switch?: number; copy?: boolean; area?: boolean; update?: number } = {}
) =>
  panelBarFit({
    width,
    leftButtons,
    switchWidth: has.switch ?? 0,
    hasCopy: has.copy ?? true,
    hasArea: has.area ?? true,
    updateWidth: has.update,
  });

/** Just under and just at the width where a part comes into the bar (panel.md 8.3). */
describe('what the bar holds at each width', () => {
  it('a text file: Copy from 358, the area from 388', () => {
    expect(fit(357, 4)).toEqual({ area: false, view: false, copy: false });
    expect(fit(358, 4)).toEqual({ area: false, view: false, copy: true });
    expect(fit(387, 4)).toEqual({ area: false, view: false, copy: true });
    expect(fit(388, 4)).toEqual({ area: true, view: false, copy: true });
  });

  it('a file with a view switch: the switch from 468, the area from 498', () => {
    expect(fit(357, 4, { switch: 108 })).toEqual({ area: false, view: false, copy: false });
    expect(fit(358, 4, { switch: 108 })).toEqual({ area: false, view: false, copy: true });
    expect(fit(467, 4, { switch: 108 })).toEqual({ area: false, view: false, copy: true });
    expect(fit(468, 4, { switch: 108 })).toEqual({ area: false, view: true, copy: true });
    expect(fit(497, 4, { switch: 108 })).toEqual({ area: false, view: true, copy: true });
    expect(fit(498, 4, { switch: 108 })).toEqual({ area: true, view: true, copy: true });
  });

  it('a website: Copy from 328, the area from 358', () => {
    expect(fit(327, 3)).toEqual({ area: false, view: false, copy: false });
    expect(fit(328, 3)).toEqual({ area: false, view: false, copy: true });
    expect(fit(357, 3)).toEqual({ area: false, view: false, copy: true });
    expect(fit(358, 3)).toEqual({ area: true, view: false, copy: true });
  });

  it('an artifact: Copy from 268, the area from 298', () => {
    expect(fit(267, 1)).toEqual({ area: false, view: false, copy: false });
    expect(fit(268, 1)).toEqual({ area: false, view: false, copy: true });
    expect(fit(297, 1)).toEqual({ area: false, view: false, copy: true });
    expect(fit(298, 1)).toEqual({ area: true, view: false, copy: true });
  });

  it('a link, with no buttons before it: Copy from 232', () => {
    expect(fit(231, 0, { area: false })).toEqual({ area: false, view: false, copy: false });
    expect(fit(232, 0, { area: false })).toEqual({ area: false, view: false, copy: true });
  });

  it('a folder and a document, which have no Copy: the area from 358', () => {
    expect(fit(357, 4, { copy: false }).area).toBe(false);
    expect(fit(358, 4, { copy: false }).area).toBe(true);
  });

  it('a waiting update keeps its place, and the rest folds around it', () => {
    expect(fit(498, 4, { switch: 108, update: 60 })).toEqual({
      area: false,
      view: false,
      copy: true,
    });
    expect(fit(530, 4, { switch: 108, update: 60 })).toEqual({
      area: false,
      view: true,
      copy: true,
    });
    expect(fit(560, 4, { switch: 108, update: 60 })).toEqual({
      area: true,
      view: true,
      copy: true,
    });
  });

  it.each([360, 520, 900])('never shows the area without the switch at %dpx', (width) => {
    const parts = fit(width, 4, { switch: 108 });
    if (parts.area) expect(parts.view).toBe(true);
    if (parts.view) expect(parts.copy).toBe(true);
  });
});
