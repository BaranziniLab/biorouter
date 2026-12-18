// @vitest-environment node
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import postcss, { type AtRule, type Rule } from 'postcss';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

/**
 * A BOX THAT CUTS OR SCROLLS ITS CONTENT HOLDS ALL OF IT, asserted at the source.
 *
 * `overflow` cuts what is laid out INSIDE a box. An absolutely positioned descendant is laid out
 * inside its nearest positioned ancestor instead, so when the cutting box is not positioned itself,
 * the descendant is neither cut nor scrolled by it: it stays where it would have been and adds that
 * distance to the scroll area of whatever box does hold it. The app is full of such descendants,
 * and none of them is visible: every InfoTip describes its trigger with a 1px `sr-only` span, every
 * radio hides its input the same way, and KaTeX its MathML. So the bug never shows as a misplaced
 * box. It shows as a page that scrolls far past its own end.
 *
 * Found twice:
 *   - 2026-10-12, a scroller: Settings opened at a section kept its first lines under the band.
 *     `.br-scroll-viewport` became `position: relative`, and only a comment said why.
 *   - 2026-12-14, a fold: with Advanced closed, Settings scrolled 3,238px for 1,446px of
 *     content, because `.br-settings-collapse > div` was `overflow: hidden` and nothing more.
 *
 * So this holds the rule for all of them. An authored rule that cuts or scrolls says
 * `position: relative` beside its `overflow` (any other containing block will do). A Tailwind
 * overflow utility gets it from one rule in `main.css`'s base layer. `clipContains.browser.test.tsx`
 * measures what that buys in a real layout engine, the real Settings page included.
 */
const SRC = join(__dirname, '..');

const walk = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? walk(join(dir, entry.name)) : [join(dir, entry.name)]
  );
const FILES = walk(SRC).map((file) => ({
  path: file,
  name: relative(SRC, file).split(sep).join('/'),
}));

/** Rules that cut or scroll and must not be positioned here. One line each, with the reason. */
const EXCEPTIONS: Record<string, string> = {
  // `ui/dialog.tsx` fixes the surface to the window; `relative` here would put it back in the page.
  '.biorouter-modal-surface.br-library-card': 'a dialog surface, already `fixed`',
  '.br-knowledge-drawer': 'a dialog surface, already `fixed`',
  '.br-composer-input': 'a textarea, which has no children',
  '.crew-compose-input': 'a textarea, which has no children',
  '.crew-tabs': 'sticky, by the utility `crew/pane/DetailsPane.tsx` gives it',
};

/** Folders whose SCROLLERS are not held to this yet (their clips and folds are). */
const SCROLLERS_LEFT_OUT: string[] = [];

const CUTS = /\b(hidden|clip)\b/;
const SCROLLS = /\b(auto|scroll)\b/;
const OVERFLOW = /^overflow(-[xy]|-block|-inline)?$/;

/** A rule's selector, its declarations, and the conditions (`@media`, `@container`) it sits in. */
type Box = { where: string; selector: string; when: string; decls: Map<string, string> };

/** Every selector of every stylesheet, with the declarations of each rule it heads. */
function boxes(name: string, css: string): Box[] {
  const found: Box[] = [];
  postcss.parse(css).walkRules((rule: Rule) => {
    const decls = new Map<string, string>();
    rule.each((node) => {
      if (node.type === 'decl') decls.set(node.prop, node.value);
    });
    const when: string[] = [];
    for (let up = rule.parent; up && up.type !== 'root'; up = up.parent)
      if (up.type === 'atrule' && (up as AtRule).name !== 'layer')
        when.unshift(`@${(up as AtRule).name} ${(up as AtRule).params}`);
    for (const selector of rule.selectors)
      found.push({
        where: `${name}:${rule.source!.start!.line}`,
        selector: selector.replace(/\s+/g, ' '),
        when: when.join(' '),
        decls,
      });
  });
  return found;
}

const overflow = (box: Box) =>
  [...box.decls].filter(([prop]) => OVERFLOW.test(prop)).map(([, value]) => value);

/** A line or a few lines of text cut with an ellipsis. Text, so there is nothing to hold. */
const isTruncation = ({ decls }: Box) =>
  decls.get('text-overflow') === 'ellipsis' || decls.has('-webkit-line-clamp');

const holds = ({ decls }: Box) =>
  /^(relative|absolute|fixed|sticky)$/.test(decls.get('position') ?? '') ||
  /\b(paint|layout|strict|content)\b/.test(decls.get('contain') ?? '');

/** What is wrong in a set of stylesheets, as `file:line selector` lines. */
function unheld(sheets: Array<{ name: string; css: string }>): string[] {
  const all = sheets.flatMap(({ name, css }) => boxes(name, css));
  // A position set always holds the box everywhere; one set under a condition holds it only there.
  const positioned = new Set(all.filter(holds).map((box) => `${box.when}|${box.selector}`));
  const isHeld = (box: Box) =>
    positioned.has(`|${box.selector}`) || positioned.has(`${box.when}|${box.selector}`);
  const out: string[] = [];
  for (const box of all) {
    const values = overflow(box).join(' ');
    const cuts = CUTS.test(values);
    const scrolls =
      SCROLLS.test(values) && !SCROLLERS_LEFT_OUT.some((folder) => box.where.startsWith(folder));
    if ((cuts || scrolls) && !isTruncation(box) && !isHeld(box))
      out.push(`${box.where} ${box.selector}`);
    // A grid fold puts the 0 on the parent and the cut on its child, so ask for the child.
    if (/\b0fr\b/.test(box.decls.get('grid-template-rows') ?? '')) {
      const child = all.some(
        (other) =>
          other.selector.startsWith(`${box.selector} > `) &&
          CUTS.test(overflow(other).join(' ')) &&
          isHeld(other)
      );
      if (!child) out.push(`${box.where} ${box.selector} (0fr with no child that cuts and holds)`);
    }
    // A fold to nothing that cuts nowhere shows its content; one that cuts is judged above.
    if (
      /^0(px)?$/.test(box.decls.get('max-height') ?? box.decls.get('max-block-size') ?? '') &&
      !all.some((other) => other.selector === box.selector && CUTS.test(overflow(other).join(' ')))
    )
      out.push(`${box.where} ${box.selector} (max-height 0 that cuts nothing)`);
  }
  return out;
}

const SHEETS = FILES.filter(({ name }) => name.endsWith('.css')).map(({ path, name }) => ({
  name,
  css: readFileSync(path, 'utf8'),
}));

const UTILITY = /^!?overflow-(?:[xy]-)?(?:hidden|clip|auto|scroll)!?$/;
const POSITION = /^!?(?:relative|absolute|fixed|sticky)!?$/;

/** What a component's own class lists and style objects get wrong. */
function unheldInSource(name: string, source: string): string[] {
  const out: string[] = [];
  const file = ts.createSourceFile(name, source, ts.ScriptTarget.Latest, true);
  const at = (node: ts.Node) =>
    `${name}:${file.getLineAndCharacterOfPosition(node.getStart()).line + 1}`;
  const visit = (node: ts.Node) => {
    if (
      ts.isStringLiteralLike(node) ||
      ts.isTemplateHead(node) ||
      ts.isTemplateMiddle(node) ||
      ts.isTemplateTail(node)
    ) {
      const classes = node.text.split(/\s+/);
      const plain = classes.some((c) => UTILITY.test(c));
      const positioned = classes.some((c) => POSITION.test(c));
      for (const c of classes) {
        // `md:overflow-hidden` is a class of its own, which the base rule does not name.
        const variant = c.match(/^(.+):(!?overflow-.+)$/);
        if (variant && UTILITY.test(variant[2]) && !plain && !positioned)
          out.push(`${at(node)} ${c}`);
        // The fold belongs in a stylesheet, where the rules above can see both of its halves.
        if (/(?:^|:)(?:grid-rows-\[0fr\]|max-h-0)$/.test(c)) out.push(`${at(node)} ${c}`);
      }
      if (plain && classes.includes('static')) out.push(`${at(node)} static beside an overflow`);
    }
    if (ts.isObjectLiteralExpression(node)) {
      const value = (prop: RegExp) =>
        node.properties
          .filter(ts.isPropertyAssignment)
          .filter((p) => prop.test(p.name.getText()) && ts.isStringLiteralLike(p.initializer))
          .map((p) => (p.initializer as ts.StringLiteral).text);
      const cut = value(/^overflow[XY]?$/).some((v) => CUTS.test(v) || SCROLLS.test(v));
      if (cut && !value(/^position$/).some((v) => POSITION.test(v)))
        out.push(`${at(node)} style with an overflow and no position`);
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  return out;
}

/** Style objects and class lists that are right as they are. */
const SOURCE_EXCEPTIONS: Record<string, string> = {
  'styles/codeTheme.ts': 'a highlighted `pre`, which holds only text',
};

describe('a box that cuts or scrolls its content holds all of it', () => {
  it('every authored rule that cuts, folds or scrolls is a containing block', () => {
    const wrong = unheld(SHEETS).filter(
      (line) => !(line.slice(line.indexOf(' ') + 1) in EXCEPTIONS)
    );
    expect(wrong, 'add `position: relative` beside the overflow').toEqual([]);
  });

  it('every exception still names a rule that needs it', () => {
    const wrong = new Set(unheld(SHEETS).map((line) => line.slice(line.indexOf(' ') + 1)));
    expect(Object.keys(EXCEPTIONS).filter((selector) => !wrong.has(selector))).toEqual([]);
  });

  it('one base rule holds for every Tailwind overflow utility', () => {
    const main = postcss.parse(readFileSync(join(__dirname, 'main.css'), 'utf8'));
    const named = new Set<string>();
    main.walkAtRules('layer', (layer) => {
      if (layer.params !== 'base') return;
      layer.walkRules((rule) => {
        if (!rule.some((n) => n.type === 'decl' && n.prop === 'position' && n.value === 'relative'))
          return;
        for (const [, utility] of rule.selector.matchAll(/\.(overflow-[\w-]+)/g))
          named.add(utility);
      });
    });
    const every = ['', 'x-', 'y-'].flatMap((axis) =>
      ['hidden', 'clip', 'auto', 'scroll'].map((value) => `overflow-${axis}${value}`)
    );
    expect([...named].sort()).toEqual(every.sort());
  });

  it('no component cuts in a way neither rule can see', () => {
    const wrong = FILES.filter(
      ({ name }) => /\.tsx?$/.test(name) && !/\.(test|spec)\.|\.gen\./.test(name)
    )
      .filter(({ name }) => !(name in SOURCE_EXCEPTIONS))
      .flatMap(({ path, name }) => {
        const source = readFileSync(path, 'utf8');
        return /overflow|max-h-0|\[0fr\]/.test(source) ? unheldInSource(name, source) : [];
      });
    expect(wrong, 'add a position beside the overflow, or fold in a stylesheet').toEqual([]);
  });

  // The instrument: each of these is the bug, so each must be named.
  it('names the fold that was found, and its neighbours', () => {
    const sheet = (css: string) => unheld([{ name: 'x.css', css }]);
    const fold = '.f { display: grid; grid-template-rows: 0fr; }';
    expect(sheet(`${fold} .f > div { min-height: 0; overflow: hidden; }`)).toEqual([
      'x.css:1 .f (0fr with no child that cuts and holds)',
      'x.css:1 .f > div',
    ]);
    expect(sheet(`${fold} .f > div { position: relative; overflow: hidden; }`)).toEqual([]);
    expect(sheet('.c { max-height: 4lh; overflow-y: clip; }')).toEqual(['x.css:1 .c']);
    expect(sheet('.s { overflow: auto; }')).toEqual(['x.css:1 .s']);
    expect(sheet('.z { max-height: 0; }')).toHaveLength(1);
    expect(sheet('.t { overflow: hidden; text-overflow: ellipsis; }')).toEqual([]);
    // Positioned only in a narrow window, cut everywhere: held only where it is positioned.
    expect(
      sheet('.p { overflow: hidden; } @container (width < 800px) { .p { position: absolute; } }')
    ).toEqual(['x.css:1 .p']);
    expect(
      sheet('.p { position: relative; } @media (width < 800px) { .p { overflow: hidden; } }')
    ).toEqual([]);

    const tsx = (source: string) => unheldInSource('x.tsx', source);
    expect(tsx(`<div className="md:overflow-hidden" />`)).toHaveLength(1);
    expect(tsx(`<div className="relative md:overflow-hidden" />`)).toEqual([]);
    expect(tsx(`<div className="grid grid-rows-[0fr]" />`)).toHaveLength(1);
    expect(tsx(`<div style={{ overflow: 'hidden' }} />`)).toHaveLength(1);
    expect(tsx(`<div className="overflow-hidden" />`)).toEqual([]);
  });
});
