import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

import almaMater from '../../themes/alma-mater.theme.mjs';
import parchment from '../../themes/parchment.theme.mjs';
import rocheLimit from '../../themes/roche-limit.theme.mjs';

import { buildScopes, resolveHex, resolveRaw } from '../../scripts/lib/theme-tokens.mjs';

/** Tokens a family legitimately owns. Everything else is shared infrastructure. */
const PER_FAMILY = new Set([
  // The one accent, and the surfaces that carry it.
  'background-accent',
  'background-accent-hover',
  'border-accent',
  'text-accent',
  'text-on-accent',
  'accent-bar',
  'sidebar-icon',

  // Ink. The other axis a family is allowed to be itself on.
  'text-default',
  'text-muted',
  'text-subtle',
  'text-inverse',
  'sidebar-foreground',
  'sidebar-accent-foreground',

  // Status hues. Neither neutral scaffolding nor the family accent — a third
  // thing. Alma Mater's in particular are UCSF institutional brand values
  // rather than palette choices, which is why they were left per-family when
  // the neutrals were unified.
  'background-danger',
  'background-success',
  'background-warning',
  'background-info',
  // The family's red, kept for the one danger-zone button (design.md 9.14).
  'background-critical',
  'text-critical',
  'border-danger',
  'border-success',
  'border-warning',
  'border-info',
  'text-danger',
  'text-success',
  'text-warning',
  'text-info',
  'text-on-status',

  // The Home heatmap's ramp, which is built from the family's accent.
  'heat-1',
  'heat-2',
  'heat-3',
  'heat-4',
]);

const SHARED = { parchment, 'roche-limit': rocheLimit } as const;
const FAMILIES = { ...SHARED, 'alma-mater': almaMater } as const;
const REFERENCE = 'roche-limit' as const;

describe.each(['light', 'dark'] as const)(
  '%s: Parchment and Roche Limit share neutrals',
  (mode) => {
    const reference = FAMILIES[REFERENCE][mode].tokens as Record<string, string>;
    const sharedKeys = Object.keys(reference).filter((key) => !PER_FAMILY.has(key));

    it.each((Object.keys(SHARED) as (keyof typeof SHARED)[]).filter((id) => id !== REFERENCE))(
      `%s matches ${REFERENCE} on every shared token`,
      (id) => {
        const tokens = FAMILIES[id][mode].tokens as Record<string, string>;
        const drifted = sharedKeys
          .filter((key) => tokens[key] !== reference[key])
          .map((key) => `${key}: ${tokens[key]} !== ${reference[key]}`);

        // Reported as a list rather than one key at a time: a real divergence is
        // usually a whole ramp, and seeing it whole is what tells you whether
        // someone re-tuned a family or fat-fingered a single value.
        expect(drifted).toEqual([]);
      }
    );

    /**
     * Guards the guard. If a rename or a refactor emptied `sharedKeys`, every
     * assertion above would pass vacuously and the whole file would become
     * decorative.
     */
    it('is actually checking a substantial number of tokens', () => {
      expect(sharedKeys.length).toBeGreaterThan(20);
    });

    /**
     * The allowlist must not outlive its entries. A token removed from the theme
     * files but left here would silently widen what is permitted to vary.
     */
    it('has no stale entries in the per-family allowlist', () => {
      const known = new Set(Object.keys(reference));
      // `text-inverse` and `text-on-status` are dark-only; absent in light is
      // expected rather than stale.
      const darkOnly = new Set(['text-inverse', 'text-on-status']);
      const stale = [...PER_FAMILY].filter((key) => !known.has(key) && !darkOnly.has(key));
      expect(stale).toEqual([]);
    });
  }
);

describe('the neutral overrides are complete and confined to Alma Mater', () => {
  const raw = readFileSync(join(__dirname, 'main.css'), 'utf8');
  // Comments are blanked to spaces of the same length, so a prose mention of a
  // token cannot count as a declaration and every offset still matches `raw`.
  const css = raw.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '));
  const generatedStart = raw.indexOf('THEMES:GENERATED:FAMILIES:START');
  const generatedEnd = raw.indexOf('THEMES:GENERATED:FAMILIES:END');

  const scopes = buildScopes(raw);
  it.each(['light', 'dark'] as const)('%s: emits the exact family palette and surfaces', (mode) => {
    const scope = scopes[`alma-mater:${mode}`];
    const light = mode === 'light';
    const tokens = almaMater[mode].tokens;
    expect(tokens).toMatchObject({
      'text-default': light ? '#052049' : '#f2f3f4',
      'background-accent': light ? '#006be9' : '#5dafdb',
      'background-app': light ? '#f2f3f4' : '#0a1327',
      'background-default': light ? '#ffffff' : '#052049',
      'background-fill': light ? '#f2f3f4' : '#0d2954',
      'background-fill-strong': light ? '#e6e9ed' : '#16325e',
      'control-track-off': light ? '#e1e3e5' : '#16325e',
      'border-control': light ? '#6e7787' : '#8a93a6',
      'selection-alpha': '18%',
      'badge-accent-alpha': '16%',
      'critical-alpha': '14%',
    });
    expect(tokens['text-default']).toBe(tokens['accent-bar']);
    expect(tokens['text-subtle']).toBe(tokens['text-muted']);
    expect(resolveHex('--color-neutral-900', scope)).toBe('#052049');
    for (const [key, value] of Object.entries(tokens)) {
      expect(resolveRaw(`--${key}`, scope), key).toBe(value);
    }
    for (const family of Object.keys(SHARED)) {
      const shared = scopes[`${family}:${mode}`];
      expect(resolveHex('--color-neutral-900', shared)).toBe('#1b1b19');
      expect(resolveRaw('--selection-alpha', shared)).toBe('24%');
    }
  });

  const popoverFill = (() => {
    const from = raw.indexOf('@ws WS-TOKENS begin: popover fill');
    const to = raw.indexOf('@ws WS-TOKENS end: popover fill');
    return [from, to] as const;
  })();

  it.each(['border-control', 'control-track-off', 'background-fill', 'background-fill-strong'])(
    '--%s has exactly two base hexes and two matching Alma Mater declarations',
    (token) => {
      const declarations = [
        ...css.matchAll(new RegExp(`(^|[\\s;{])--${token}:\\s*([^;]+);`, 'g')),
      ].filter((d) => (d.index ?? 0) < popoverFill[0] || (d.index ?? 0) > popoverFill[1]);
      expect(declarations).toHaveLength(4);
      for (const [i, declaration] of declarations.entries()) {
        const value = declaration[2].trim();
        expect(value).toMatch(/^#[0-9a-f]{6}$/i);
        const at = declaration.index ?? 0;
        expect(at > generatedStart && at < generatedEnd).toBe(i >= 2);
        const mode = i % 2 === 0 ? 'light' : 'dark';
        if (i >= 2) expect(value).toBe(almaMater[mode].tokens[token]);
        else expect(resolveHex(`--${token}`, scopes[`roche-limit:${mode}`])).toBe(value);
      }
    }
  );

  /**
   * A dark popover floats on `--background-medium` (#2c2c29), which is also the dark strong fill, so
   * a hovered field there would vanish into the popover. The rule re-points the strong step one
   * step DEEPER (#1b1b19): the rest fill is not lifted, because the placeholder ink falls under
   * 4.5:1 on any fill a visible step above that ground. The off Switch's track sinks to the same
   * well, because the page's track measured 1.05:1 on a highlighted popover row (WS-PICKERS-2).
   * Nothing else moves (main.css "popover fill"; `check-contrast.mjs` measures the rows in all
   * three families).
   */
  it('re-points only the strong fill and the off track inside a dark popover, to the page ground, after the elevation rule', () => {
    const [from, to] = popoverFill;
    expect(from, 'main.css has the popover fill block').toBeGreaterThan(-1);
    expect(to).toBeGreaterThan(from);
    const block = css.slice(from, to);
    const rule = block.match(/\.dark \.biorouter-popover-surface \{([^}]*)\}/);
    expect(rule, 'the block holds the .dark .biorouter-popover-surface rule').toBeTruthy();
    const declared = [...rule![1].matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map((d) => [
      d[1],
      d[2].trim(),
    ]);
    expect(declared).toEqual([
      ['--background-fill-strong', 'var(--color-neutral-900)'],
      ['--control-track-off', 'var(--color-neutral-900)'],
    ]);
    // Only custom properties: the surface's own paint is WS-PRIMITIVES' rule, which comes first.
    expect(rule![1].replace(/--[\w-]+\s*:[^;]+;/g, '').trim()).toBe('');
    const elevation = raw.indexOf('@ws WS-PRIMITIVES end: popover elevation');
    expect(elevation).toBeGreaterThan(-1);
    expect(from).toBeGreaterThan(elevation);
  });

  it('keeps the markers it measures against', () => {
    expect(generatedStart).toBeGreaterThan(0);
    expect(generatedEnd).toBeGreaterThan(generatedStart);
  });
});

/**
 * Nav icons wear their row's resting ink in every family (2026-10 redesign,
 * principle 7; vision findings V1-M3 and V1-R2-5). `--sidebar-icon` is a
 * per-family token so a family COULD tint its icons, and Alma Mater and Roche
 * Limit did: teal and orange on Home, New chat, Crew and every Components row,
 * which put the accent outside the zest list. The accent belongs to the active
 * rail and the lock badge. The resting ink is the MUTED one: a nav row's label
 * and a chat row's glyph both wear `--text-muted` at rest, so an icon in
 * `--sidebar-foreground` (the default ink, which V1-M3 first chose) read heavier
 * than its own label and gave the 16px icon column two inks. Crew's sidebar (the
 * reference design) reads the same token beside its own muted rows.
 */
describe.each(['light', 'dark'] as const)('%s: nav icons wear the resting label ink', (mode) => {
  it.each(Object.keys(FAMILIES) as (keyof typeof FAMILIES)[])('%s', (id) => {
    const tokens = FAMILIES[id][mode].tokens as Record<string, string>;
    expect(tokens['sidebar-icon']).toBe(tokens['text-muted']);
    expect(tokens['sidebar-icon']).not.toBe(tokens['sidebar-foreground']);
    expect(tokens['sidebar-icon']).not.toBe(tokens['text-accent']);
  });
});
