// @vitest-environment node
/**
 * The three long lists of drawings are each checked by several files, so that CI can spread them
 * over its runners (vitest.shard.config.mts). Between them the files must draw every case once. A
 * part file deleted, copied with its old number or left over from another count would drop or
 * repeat cases with every remaining test green.
 *
 * Each part file is loaded here for real, with the functions it calls replaced, so what is counted
 * is what the file asks for. No browser starts.
 */
import { describe, expect, it, vi } from 'vitest';
import { partOf } from '../test/parts';
import { DRAWINGS, EXAMPLES, FIT_CASES, NO_LOOK_CASES } from './figures.browser.pages';
import { CASES as PLOT_CASES } from './plot.browser.pages';

const { calls, called } = vi.hoisted(() => {
  const calls: { check: string; part: number; parts: number }[] = [];
  const called = (check: string) => (part: number, parts: number) =>
    void calls.push({ check, part, parts });
  return { calls, called };
});
vi.mock('./figures.browser.kit', () => ({
  figuresFit: called('figuresFit'),
  figuresNoLook: called('figuresNoLook'),
}));
vi.mock('./plot.browser.kit', () => ({ plotCases: called('plotCases') }));

const FILES = import.meta.glob('./{figuresFit,figuresNoLook,plotCases}*.browser.test.ts');

describe('the files that share a list of drawings', () => {
  it.each<[string, readonly unknown[]]>([
    ['figuresFit', FIT_CASES],
    ['figuresNoLook', NO_LOOK_CASES],
    ['plotCases', PLOT_CASES],
  ])('%s draw every case once between them', async (check, cases) => {
    const files = Object.keys(FILES).filter((file) => file.startsWith(`./${check}`));
    expect(files.length).toBeGreaterThan(1);
    const drawn: number[] = [];
    for (const file of files) {
      calls.length = 0;
      await FILES[file]();
      expect(calls, file).toEqual([{ check, part: expect.any(Number), parts: files.length }]);
      const mine = partOf(cases, calls[0].part, calls[0].parts);
      expect(mine.length, `${file} draws nothing`).toBeGreaterThan(0);
      drawn.push(...mine.map((one) => cases.indexOf(one)));
    }
    expect(drawn.sort((a, b) => a - b)).toEqual(cases.map((_, i) => i));
  });

  it('list every example, and every drawing in light and dark', () => {
    const names = EXAMPLES.map(({ name }) => name);
    expect(new Set(names).size).toBe(names.length);
    expect(FIT_CASES.map(({ name }) => name).sort()).toEqual([...names].sort());
    expect(NO_LOOK_CASES.map(({ name, mode }) => `${name} in ${mode}`).sort()).toEqual(
      [...names, ...Object.keys(DRAWINGS)]
        .flatMap((name) => [`${name} in light`, `${name} in dark`])
        .sort()
    );
  });
});
