import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * xterm measures glyph widths and needs a literal copy of the terminal stack.
 *
 * A comment saying "keep this identical to X" is not a guard, and until this
 * file existed that comment was the only thing holding the terminal stack to
 * `--font-mono`. The consequence of drift is quiet and specific: a command
 * copied out of a chat code block would render in a different face from the
 * terminal it is pasted into, at the same nominal size, with different glyph
 * widths — which reads as a rendering bug in the terminal rather than as two
 * stacks disagreeing.
 */
const CSS = readFileSync(join(__dirname, 'main.css'), 'utf8');
const TERMINAL_DOCK = readFileSync(join(__dirname, '../components/InAppTerminalDock.tsx'), 'utf8');
const LANDING_CSS = readFileSync(join(__dirname, '../../../../landing/site.css'), 'utf8');
const DOCUMENT_PREVIEW = readFileSync(
  join(__dirname, '../components/artifacts/previewFonts.ts'),
  'utf8'
);

/** A font stack as a comparable list: quoting and whitespace are not identity. */
function families(stack: string): string[] {
  return stack
    .replace(/\s+/g, ' ')
    .split(',')
    .map((family) => family.trim().replace(/^['"]|['"]$/g, ''))
    .filter(Boolean);
}

function cssToken(name: string): string {
  const match = CSS.match(new RegExp(`--${name}:\\s*([^;]+);`));
  if (!match) throw new Error(`--${name} is not declared in main.css`);
  return match[1];
}

describe('font stacks written out more than once', () => {
  it('sets the terminal in exactly the app monospace face', () => {
    const declared = TERMINAL_DOCK.match(/const TERMINAL_FONT =\s*\n?\s*'([^']+)'/);
    if (!declared) throw new Error('TERMINAL_FONT is no longer a single-quoted literal');

    // The fallback order determines terminal metrics if a glyph is absent.
    expect(families(declared[1])).toEqual(families(cssToken('font-mono')));
  });

  it('uses outlines for the mark without loading a separate brand face', () => {
    const source = readFileSync(join(__dirname, '../components/icons/BioRouterMark.tsx'), 'utf8');
    expect(source).not.toMatch(/fontFamily|<text|getBBox|document\.fonts/);
    expect(CSS).not.toMatch(/font-family:\s*['"]?Inter\b/);
  });
});

describe('Field assets and roles', () => {
  it.each([
    ['font-body', 'font', 'Schibsted Grotesk'],
    ['font-heading', 'heading', 'Source Serif 4'],
    ['font-mono', 'mono', 'JetBrains Mono'],
  ])('matches desktop %s and website %s', (role, token, first) => {
    const site = LANDING_CSS.match(new RegExp(`--${token}:\\s*([^;]+);`));
    expect(site).not.toBeNull();
    const stack = families(cssToken(role));
    expect(stack).toEqual(families(site![1]));
    expect(stack[0]).toBe(first);
    expect(stack).not.toContain('Inter');
  });

  it('keeps interface and greeting roles overridable by a theme', () => {
    expect(cssToken('font-sans').trim()).toBe('var(--font-body)');
    expect(cssToken('font-greeting').trim()).toBe('var(--font-heading)');
  });

  it.each([
    ['FIELD_BODY', 'font-body'],
    ['MONO', 'font-mono'],
  ])('keeps sandboxed previews in the same %s stack', (name, role) => {
    const stack = DOCUMENT_PREVIEW.match(new RegExp(`const ${name} = '([^']+)';`));
    expect(stack).not.toBeNull();
    expect(families(stack![1])).toEqual(families(cssToken(role)));
  });

  it('ships identical offline fonts and licenses in both standalone packages', () => {
    const site = join(__dirname, '../../../../landing/assets/fonts');
    const desktop = join(__dirname, '../../public/fonts');
    const html = readFileSync(join(__dirname, '../../index.html'), 'utf8');
    expect(html).toContain('href="/fonts/Field.css"');
    expect(LANDING_CSS).toContain("@import 'assets/fonts/Field.css'");
    const css = readFileSync(join(site, 'Field.css'), 'utf8');
    expect(css).not.toMatch(/@import|https?:/);
    const files = readdirSync(join(site, 'files'));
    expect(files).toHaveLength(28);
    for (const file of files) {
      expect(css).toContain(`./files/${file}`);
      expect(
        readFileSync(join(site, 'files', file))
          .subarray(0, 4)
          .toString()
      ).toBe('wOF2');
    }
    expect(css).toContain('source-serif-4-latin-standard-normal.woff2');
    for (const family of ['schibsted-grotesk', 'source-serif-4', 'jetbrains-mono']) {
      expect(readFileSync(join(site, 'licenses', family, 'OFL.txt'), 'utf8')).toContain(
        'SIL OPEN FONT LICENSE Version 1.1'
      );
    }
    for (const file of readdirSync(site, { recursive: true, withFileTypes: true })) {
      if (!file.isFile()) continue;
      const relative = join(file.parentPath, file.name).slice(site.length + 1);
      expect(
        readFileSync(join(site, relative)).equals(readFileSync(join(desktop, relative))),
        relative
      ).toBe(true);
    }
  });
});
