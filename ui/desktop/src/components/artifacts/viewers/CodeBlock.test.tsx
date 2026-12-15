import { readFileSync } from 'node:fs';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { PAPER_GUTTER_EM } from '../artifactUtils';
import { installViewerElectron, resetViewersForTests, showFile, textFile } from './viewerTestKit';

beforeEach(() => {
  resetViewersForTests();
  installViewerElectron();
});
afterEach(() => {
  localStorage.removeItem('theme_family');
  localStorage.removeItem('theme');
});

describe('code on the paper', () => {
  it('numbers and highlights a script', () => {
    const { container } = showFile(
      textFile('/w/analysis.R', 'library(ggplot2)\nggsave("volcano.png")\n')
    );
    // The trailing newline is not a third line.
    expect(container.querySelectorAll('.linenumber')).toHaveLength(2);
    expect(container.querySelectorAll('span.token').length).toBeGreaterThan(0);
  });

  // react-syntax-highlighter sets `display: flex` on every line when `wrapLongLines` and
  // `showLineNumbers` are combined, which makes each token a flex item.
  it('does not lay lines out as flex rows, which shreds long ones', () => {
    const long =
      'genes$direction <- ifelse(genes$log2fc > 1 & genes$neglog10p > -log10(0.05), "Up", "Down")';
    const { container } = showFile(
      textFile('/w/plot.R', `library(ggplot2)\n${long}\nggsave("volcano.png")\n`)
    );
    expect(container.querySelectorAll('.linenumber')).toHaveLength(3);
    const flex = [...container.querySelectorAll<HTMLElement>('code span')].filter(
      (element) => element.style.display === 'flex'
    );
    expect(flex).toHaveLength(0);
  });

  // The gutter sticks while long lines scroll under it, on an opaque paper ground. An `opacity` on
  // the number faded that ground too, so the code beneath showed through: the ink is faded instead.
  it('fades the line-number ink, never the sticky gutter itself', () => {
    const { container } = showFile(
      textFile('/w/wide.py', `import os\nVALUES = [${'"GENE", '.repeat(80)}]\nprint(VALUES)\n`)
    );
    const gutter = container.querySelector<HTMLElement>('.linenumber')!;
    expect(gutter.getAttribute('style')).not.toContain('opacity');
    // Every numbered line is its own element, so the gutter has a row to stick in.
    expect(container.querySelectorAll('.br-paper-code [data-source-line]')).toHaveLength(3);
    // Only the lead and the number stick: the column's margin belongs to each line (main.css).
    expect(gutter.style.paddingLeft).toBe('var(--paper-lead)');
    expect(gutter.style.minWidth).toBe(`calc(var(--paper-lead) + ${PAPER_GUTTER_EM})`);
    expect(gutter.getAttribute('style')).not.toContain('--paper-code-start-numbered');
  });

  it.each([
    ['light', 'rgb(88, 103, 128)'],
    ['dark', 'rgb(138, 147, 166)'],
  ])('keeps full Alma Mater gutter ink in %s mode', (mode, ink) => {
    localStorage.setItem('theme_family', 'alma-mater');
    localStorage.setItem('theme', mode);
    const { container } = showFile(textFile('/w/steps.py', 'n = 1\nprint(n)\n'));
    const gutter = container.querySelector<HTMLElement>('.linenumber')!;
    expect(gutter.style.color).toBe(ink);
    expect(gutter.style.opacity).toBe('');
  });

  // Prism emits unprefixed token classes, and `token table` (a markdown table) collides with
  // Tailwind's `.table`, which stacked every cell of a row onto its own line. jsdom applies no
  // Tailwind, so this pins that the class reaches the DOM and that the neutralising rule is there.
  it('emits the class that collides with Tailwind’s table, and keeps the rule that undoes it', () => {
    const { container, choose } = showFile(
      textFile('/w/report.md', '# Title\n\n| Gene | log2FC |\n| --- | ---: |\n| MYC | 2.4 |\n')
    );
    choose('raw');
    expect(container.querySelectorAll('code .token.table').length).toBeGreaterThan(0);
    // vitest runs with `ui/desktop` as the root.
    const css = readFileSync('src/styles/main.css', 'utf-8').replace(/\s+/g, ' ');
    expect(css).toContain("code [class~='token'] { display: inline; }");
  });
});
