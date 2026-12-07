import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * The models page copy guard (models page design PR 2, "Copy"). The models moved from a Settings
 * tab to their own page, so every sentence that sent a person to the tab now names the page
 * ("Models > In use", "Models > Chat models", "Models > Speech models"). A sentence written later
 * that names the old place would send a person to a tab that holds only a link, so this fails on
 * any new one, in Rust strings, the interface, the docs, the website and CLAUDE.md.
 *
 * What may still name the tab:
 * - its danger zone (Reset provider and model), which stayed there (decision 3), when the line or
 *   the line before it says so;
 * - the records of what shipped: `docs/history/`, `docs/releases/notes/`, the dated release
 *   reviews (`docs/releases/v<version>-*.md`) and test fixtures that hold an exported transcript;
 * - the design of this move, `docs/providers/model-setup.md`, which quotes the old place to say
 *   what changed.
 */

const REPO = join(__dirname, '..', '..', '..', '..', '..');

/**
 * The old place, in each spelling it was written: `>`, `›` and `→` (with their HTML entities and
 * `->`), plain or in bold Markdown.
 */
const OLD_PLACE =
  /Settings ?(>|›|→|->|&gt;|&rsaquo;|&rarr;) ?Models|\*\*Settings\*\* *(>|›|→) *\*\*Models\*\*/;

/** Records of what shipped: release notes, finished campaigns and the dated release reviews. */
const RECORDS = ['docs/history/', 'docs/releases/notes/', 'docs/releases/v*'];
const DESIGN_OF_THE_MOVE = 'docs/providers/model-setup.md';
const DANGER_ZONE = /danger zone/i;

/** Tracked files that name the old place at all; `git grep` exits 1 when none does. */
function filesNamingTheOldPlace(): string[] {
  try {
    return execFileSync(
      'git',
      ['grep', '-l', '-I', '-E', OLD_PLACE.source, '--', '.', ...RECORDS.map((p) => `:!${p}`)],
      { cwd: REPO, encoding: 'utf8' }
    )
      .split('\n')
      .filter(Boolean);
  } catch (error) {
    if ((error as { status?: number }).status === 1) return [];
    throw error;
  }
}

function allowed(path: string, lines: string[], index: number): boolean {
  if (path === DESIGN_OF_THE_MOVE) return true;
  if (path.includes('/fixtures/')) return true;
  if (path.endsWith('components/models/modelsCopyGuard.test.ts')) return true;
  return DANGER_ZONE.test(lines[index]) || (index > 0 && DANGER_ZONE.test(lines[index - 1]));
}

describe('the models page copy guard', () => {
  it('finds the repository it guards', () => {
    expect(readFileSync(join(REPO, 'CLAUDE.md'), 'utf8')).toMatch(/BioRouter/);
  });

  it('sends nobody to the Settings tab the models left, outside its danger zone', () => {
    const offenders: string[] = [];
    for (const path of filesNamingTheOldPlace()) {
      const lines = readFileSync(join(REPO, path), 'utf8').split('\n');
      lines.forEach((line, index) => {
        if (OLD_PLACE.test(line) && !allowed(path, lines, index)) {
          offenders.push(`${path}:${index + 1}: ${line.trim().slice(0, 160)}`);
        }
      });
    }
    expect(
      offenders,
      'Name the Models page instead: Models > In use, Models > Chat models, Models > Decision ' +
        'models or Models > Speech models.'
    ).toEqual([]);
  });

  it('knows every spelling of the old place', () => {
    for (const line of [
      'Settings > Models',
      'Settings › Models',
      'Settings → Models',
      'Settings -> Models',
      'Settings &gt; Models',
      'Settings &rsaquo; Models',
      'Settings &rarr; Models',
      '**Settings** > **Models**',
      '**Settings** → **Models**',
    ]) {
      expect(OLD_PLACE.test(line), line).toBe(true);
    }
    expect(OLD_PLACE.test('Models > In use')).toBe(false);
    expect(OLD_PLACE.test('Settings > App > Privacy')).toBe(false);
  });

  it('still allows the danger zone, which stayed in the tab', () => {
    const lines = ['Reset provider and model, in the danger zone of', 'Settings › Models.'];
    expect(allowed('docs/example.md', lines, 1)).toBe(true);
    expect(allowed('docs/example.md', ['Choose it in Settings › Models.'], 0)).toBe(false);
  });
});
