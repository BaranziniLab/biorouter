// @vitest-environment node
import { execFileSync, spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * The docs are written by a plain Node script that loads `registry.ts`, `menuKeys.ts` and
 * `format.ts` as they are. An `enum`, or an import that runs, would break it and nothing else.
 */

const DESKTOP = join(__dirname, '../..');
const SCRIPT = join(DESKTOP, 'scripts/generate-shortcuts.mjs');

const inNode = (code: string): string =>
  execFileSync(process.execPath, ['--no-warnings', '--input-type=module', '--eval', code], {
    cwd: DESKTOP,
    encoding: 'utf8',
  });

const load = `import * as made from ${JSON.stringify(SCRIPT)};`;

describe('generate-shortcuts.mjs', () => {
  it('runs under plain Node, and says which page is stale or has no marker', () => {
    const { status, stdout, stderr } = spawnSync(
      process.execPath,
      ['--no-warnings', SCRIPT, '--check'],
      { cwd: DESKTOP, encoding: 'utf8' }
    );
    expect(`${stdout}${stderr}`).toMatch(/^(OK: |MISSING: |STALE: )/);
    expect(stderr).not.toMatch(/^\s+at /m);
    expect(status).toBe(stdout.startsWith('OK: ') ? 0 : 1);
  });

  it('writes a row for a command, one row for the numbers, and the letters of a menu', () => {
    const [app, served, letters, website] = JSON.parse(
      inNode(
        `${load}console.log(JSON.stringify([made.appTables(), made.servedTable(), made.menuLettersTable(), made.websiteTable()]))`
      )
    ) as string[];
    expect(app).toContain('| Reopen closed tab | ⇧⌘T | Ctrl+Shift+T |  |');
    expect(app).toContain('| Tab 1 to 8 | ⌘1 to ⌘8 | Ctrl+1 to Ctrl+8 |  |');
    expect(app).toContain('| Dictate to clipboard | Chosen in Settings | Chosen in Settings |  |');
    expect(app).toContain('### While the terminal has focus');
    expect(app).toContain('| Attach files | ⌘U | Ctrl+U |  |');
    expect(app).not.toContain('Models');
    expect(served).toContain('| New chat | ⇧⌘O | Ctrl+Shift+O |');
    expect(served).not.toContain('New window');
    expect(letters).toContain('| R | Rename |');
    expect(letters).toContain('| ⌫ | Delete or remove |');
    expect(website).toContain(
      '<tr><td>Reopen closed tab</td><td><kbd>Shift+Cmd+T</kbd></td><td><kbd>Ctrl+Shift+T</kbd></td></tr>'
    );
    expect(website).toContain('<td>Use the selection to find</td><td><kbd>Cmd+E</kbd></td>');
  });

  it('writes between the markers and nowhere else, twice the same', () => {
    const page = 'Before\n\n<!-- SHORTCUTS:APP -->\n\nAfter <!-- SHORTCUTS:OTHER -->\n';
    const made = JSON.parse(
      inNode(
        `${load}const blocks = { 'SHORTCUTS:APP': () => 'TABLE', 'SHORTCUTS:GONE': () => 'X' };` +
          `const once = made.fillPage(${JSON.stringify(page)}, blocks, '\\n\\n');` +
          `const twice = made.fillPage(once.text, blocks, '\\n\\n');` +
          `console.log(JSON.stringify({ once, twice }))`
      )
    );
    expect(made.once.text).toBe(
      'Before\n\n<!-- SHORTCUTS:APP -->\n\nTABLE\n\n<!-- /SHORTCUTS:APP -->\n\nAfter <!-- SHORTCUTS:OTHER -->\n'
    );
    expect(made.once.missing).toEqual(['SHORTCUTS:GONE']);
    expect(made.twice.text).toBe(made.once.text);
  });
});
