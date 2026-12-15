/**
 * The figures' one style file against the app's own stylesheet.
 *
 * `figure-style.json` is read by Rust, by the HTML figures and by the native charts, and it carries
 * copies of the app's grounds and inks, because an HTML figure cannot read the app's css. Here every
 * copy is held to what the stylesheet resolves to for each family and mode, so a theme edit that
 * forgets the figures fails. The default palette's own floors are in `a2ui/figureCore.test.ts`; the
 * ones here are for the colors a person can switch to ("Other colors"), through the same merge the
 * native charts use.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { figureCore } from '../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import {
  buildScopes,
  contrast,
  deltaE00,
  resolveHex,
  resolveRaw,
  simulateCvd,
} from '../../scripts/lib/theme-tokens.mjs';
import { quickNames, STYLE, styleWith } from '../a2ui/science/figureStyle';
import { toneColor, type Tone } from '../a2ui/science/useLook';

const css = (name: string) => readFileSync(join(__dirname, name), 'utf8');
const SCOPES = buildScopes(css('main.css'));
const FAMILIES = [...new Set(Object.keys(SCOPES).map((key) => key.split(':')[0]))];
const MODES = ['light', 'dark'] as const;
const LOOKS = FAMILIES.flatMap((family) => MODES.map((mode) => [family, mode] as const));
type Family = keyof typeof STYLE.families;
type Scope = (typeof SCOPES)[string];
// The chat area gives itself another canvas than the page has (shell.css), and that is the ground a figure is drawn on.
const OWN = css('../components/Layout/shell.css').match(
  /> \[data-slot='sidebar-inset'\] \{([^}]*)\}/
)![1];
const CANVAS = OWN.match(/--background-canvas:\s*([^;]+);/)![1];
const inConversation = (scope: Scope): Scope => ({
  ...scope,
  decls: { ...scope.decls, '--background-canvas': CANVAS },
});

describe('the figure style file', () => {
  it('knows every theme family the stylesheet has, and no other', () => {
    expect(Object.keys(STYLE.families).sort()).toEqual([...FAMILIES].sort());
  });

  it.each(LOOKS)('paints %s %s with the app tokens', (family, mode) => {
    const scope = SCOPES[`${family}:${mode}`];
    const mine = STYLE.families[family as Family][mode];
    const token = (name: string) => resolveHex(name, scope);
    // What the conversation, and the side panel, are painted with.
    expect(mine.ground).toBe(resolveHex('--background-canvas', inConversation(scope)));
    expect(mine.panel).toBe(token('--background-default'));
    expect(mine.ink).toBe(token('--text-default'));
    expect(mine.muted).toBe(token('--text-muted'));
    expect(mine.hairline).toBe(token('--border-subtle'));
    expect(mine.focus).toBe(token('--border-focus'));
    expect(mine.fill).toBe(token('--background-medium'));
    expect([token('--background-fill'), token('--background-fill-strong')]).toContain(
      mine.zero.toLowerCase()
    );
  });

  it('is set in the body face of each family', () => {
    const faces = (stack: string) =>
      stack.split(',').map((face) => face.trim().replace(/^['"]|['"]$/g, ''));
    const own: Record<string, string> = {
      'alma-mater': css('alma-mater.css').match(/--font-body:\s*([^;]+);/)![1],
    };
    for (const family of Object.keys(STYLE.families)) {
      const body = own[family] ?? resolveRaw('--font-sans', SCOPES[`${family}:light`]);
      expect(faces(STYLE.families[family as Family].font), family).toEqual(faces(body));
    }
  });
});

describe('the size of words in a figure', () => {
  const size = (place: string, width: number, host: string[] = []) =>
    figureCore(styleWith(host, place), () => 0).textSize(width);

  it('is the prose in the answer, at every width and so at every text size', () => {
    // Both are multiplied by the app's Text size: the prose as a token, a figure by its scale.
    const prose = css('main.css').match(/--text-prose:\s*(\d+)px/)![1];
    for (const width of [300, 480, 720, 900, 1200]) expect(size('chat', width)).toBe(Number(prose));
    expect(size('chat', 720, ['larger'])).toBeGreaterThan(Number(prose));
    // A title keeps its own steps, and a figure on its own keeps its larger words.
    expect(figureCore(styleWith([], 'chat'), () => 0).titleSize(720)).toBe(18);
    for (const place of ['panel', 'page', ''])
      expect([360, 720, 1000].map((width) => size(place, width))).toEqual([15, 18, 20]);
  });
});

describe('quick looks on native charts', () => {
  it('is the style itself with none, and one object for one choice', () => {
    expect(styleWith([])).toBe(STYLE);
    expect(styleWith([{ text: 'larger' }])).toBe(STYLE);
    expect(styleWith(['larger'])).toBe(styleWith(['larger', { grid: true }]));
    expect(quickNames(['other', 'loud', {}, 'fewer'])).toEqual(['other', 'fewer']);
  });

  it('replaces lists whole and keeps every key it does not name', () => {
    const both = styleWith(['larger', 'other']);
    expect(both.type.text).toEqual(STYLE.quick.larger.type!.text);
    expect(both.type.textWeight).toBe(STYLE.type.textWeight);
    expect(both.modes.light.series).toEqual(STYLE.quick.other.modes!.light!.series);
    expect(both.modes.light.negative).toBe(STYLE.modes.light.negative);
    expect(both.axis).toEqual(STYLE.axis);
    expect(STYLE.modes.light.series).not.toEqual(both.modes.light.series);
  });

  it.each(LOOKS)('keeps Other colors readable and apart in %s %s', (family, mode) => {
    const core = figureCore(styleWith(['other']), () => 0);
    const low: string[] = [];
    const floor = (value: number, least: number, what: string) => {
      if (!(value >= least)) low.push(`${what}: ${value.toFixed(2)} under ${least}`);
    };
    for (const place of ['chat', 'panel'] as const) {
      const look = core.look(family, mode, place);
      look.lines.forEach((c, i) => floor(contrast(c, look.ground), 3, `${place} line ${i + 1}`));
      look.series.forEach((c, i) =>
        floor(
          Math.max(contrast(c, look.ground), contrast(look.edgeOf(c), look.ground)),
          3,
          `${place} point ${i + 1}`
        )
      );
      for (const c of [...look.series, look.other])
        for (const region of [false, true]) {
          const { fill } = look.body(c, region);
          floor(contrast(look.inkOn(fill), fill), 4.5, `label on ${fill}`);
        }
    }
    const { series } = core.look(family, mode, 'chat');
    for (const vision of ['normal', 'protan', 'deutan', 'tritan'] as const) {
      const seen = (c: string) => (vision === 'normal' ? c : simulateCvd(c, vision));
      floor(deltaE00(seen(series[0]), seen(series[1])), 35, `${vision}: first two apart`);
    }
    expect(low).toEqual([]);
  });

  it.each(LOOKS)('reads the tones of text in %s %s', (family, mode) => {
    const scope = SCOPES[`${family}:${mode}`];
    const grounds = ['--background-canvas', '--background-default'];
    for (const tone of ['muted', 'accent', 'info', 'success', 'warning'] as Tone[]) {
      const name = toneColor(tone).slice(4, -1);
      for (const ground of grounds)
        expect(
          contrast(resolveHex(name, scope)!, resolveHex(ground, scope)!),
          `${name} on ${ground}`
        ).toBeGreaterThanOrEqual(4.5);
    }
  });
});
