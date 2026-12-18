import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * The makers' guides say how wide Biorouter draws an icon's lines. The width is not in the
 * maker's file: PackageIcon.tsx draws every line with a non-scaling stroke, and this stylesheet
 * sets how wide, one width for the mark and the 36px tile and another for the 56px tile. So the
 * guides can only be held to it here, at the source.
 */
const REPO = join(__dirname, '..', '..', '..', '..', '..');
const CSS = readFileSync(join(__dirname, 'packageIcon.css'), 'utf8');

const GUIDES = [
  'crates/biorouter/src/agents/builtin_skills/develop-biorouter-skill/references/icon.md',
  'crates/biorouter/src/agents/builtin_skills/develop-biorouter-extension/references/icon.md',
  'docs/extensions/package-icons.md',
];

/** A number as its own token, so 1.5 does not match inside 14.5 or 1.25 inside 11.25. */
const number = (value: string) => new RegExp(`(?<![\\d.])${value.replace('.', '\\.')}(?![\\d])`);

function widths() {
  const base = CSS.match(/stroke-width:\s*var\(--shape-icon-stroke,\s*([\d.]+)px\)/);
  const overrides = [...CSS.matchAll(/--shape-icon-stroke:\s*([\d.]+)px/g)];
  const large = CSS.match(
    /\.br-package-icon\[data-size='56'\]\s*\{[^}]*--shape-icon-stroke:\s*([\d.]+)px/
  );
  return { base: base?.[1], overrides: overrides.length, large: large?.[1] };
}

describe('the line width the makers are told', () => {
  it('is the width this stylesheet draws: one for the mark and the 36px tile, another for the 56px tile', () => {
    const { base, overrides, large } = widths();
    expect(base).toBe('1.25');
    expect(large).toBe('1.5');
    // A second size with its own width would need its own words in every guide.
    expect(overrides).toBe(1);
  });

  it.each(GUIDES)('%s states both widths, on its line about the largest tile', (path) => {
    const { base, large } = widths();
    const text = readFileSync(join(REPO, path), 'utf8');
    const lines = text.split('\n').filter((line) => /largest tile/.test(line));
    expect(lines.length, `${path} has no line about the largest tile`).toBeGreaterThan(0);
    for (const line of lines) {
      expect(line).toMatch(number(base!));
      expect(line).toMatch(number(large!));
    }
    expect(text).not.toMatch(/at every size/);
  });
});
