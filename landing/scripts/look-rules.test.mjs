#!/usr/bin/env node --test
// A source guard for the site's look rules (landing/README.md, "Look rules").
//
// The site shares the desktop app's type scale, weights, control heights and
// motion curve. None of that is visible to a link or a registry check, so a new
// stylesheet rule could write 15px, weight 500 or a 48px button and every
// existing gate would stay green. This reads the stylesheets as text, with no
// browser, and fails on the drift the redesign removed (measured: 12 to 19
// rendered sizes per page before it, at most 8 after).
//
// It also reads the two colour schemes in site.css (owner ruling, 2026-12-03: the
// site follows the visitor's system setting, light or dark, with no toggle) and
// measures the WCAG contrast of every text token on its grounds in both.
//
// Each rule has a mutant below: an edit to a copy of the real CSS that the rule
// must catch, so the guard cannot quietly become `return []`.
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import assert from 'node:assert/strict';

const landing = join(dirname(fileURLToPath(import.meta.url)), '..');
const PAGE_CSS = ['site.css', 'site-tables.css', 'home.css', 'download.css', 'docs.css', 'baam.css', 'about.css', 'guides.css'];
const ART_CSS = readdirSync(join(landing, 'art')).filter((f) => f.endsWith('.css')).map((f) => `art/${f}`);
const read = (f) => readFileSync(join(landing, f), 'utf8');

/** Every rule as { selector, body }, with comments removed and @media flattened. */
function rules(css) {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '').replace(/@import\s+[^;]+;/g, '');
  const out = [];
  for (const m of bare.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    out.push({ selector: m[1].trim().replace(/\s+/g, ' '), body: m[2] });
  }
  return out;
}
const decls = (body) =>
  body.split(';').map((d) => d.trim()).filter(Boolean).map((d) => {
    const i = d.indexOf(':');
    return [d.slice(0, i).trim(), d.slice(i + 1).trim()];
  });

const ART_SIZES = new Set(['12px', '13px', '14px']);
// Selectors that may use --faint: the soft second line of a large headline, icons,
// decorative glyphs and disabled rows. Small readable text uses --subtle.
const FAINT_OK = /\.soft\b|row-toggle|baam-search-wrap svg|docs-search svg|hub-prow\.off|wall-barred|i-pending/;
// Heights the redesign retired from controls. 44px stays for touch targets and avatars.
const RETIRED_HEIGHTS = new Set(['34px', '36px', '42px', '48px']);
const DIAGRAM = /arrow/;
const TOUCH_44 = new Set([
  '.menu-btn', '.docs-menu-btn', '.avatar', '.tl-more, .tl-cmd .copy-btn',
  '.community .btn', '.header-slack::before', ':is(#get-primary, #get-second)',
]);

// Intermediate weights belong to specific text roles. Keep these selectors
// scoped to their stylesheet so adding the same weight elsewhere still fails.
const FIELD_WEIGHTS = {
  'site-tables.css': {
    'a.tl-dl': '500',
    '.tl-cmd .copy-btn': '500',
    '.tl-here': '600',
    '.tl-table > thead > tr > th:not(.sr-only)': '600',
    '.tl-table > tbody > tr > th[scope="row"], .tl-table > tbody > tr > .tl-rowhead': '600',
  },
  'download.css': {
    '.dl-table .group th': '600',
    '.dl-table td.c-os': '600',
    '.dl-table .c-how::before': '600',
  },
  'docs.css': {
    '.doc-page .tl-table > caption.tl-caption': '600',
    '.doc-page .tl-table > tbody > tr > th[scope="row"]': '600',
    '.doc-page .tl-table > tbody > tr > th[scope="row"] code': '500',
    '.doc-page .tl-install > li > strong': '600',
    '.doc-page .tl-stack > tbody > tr > :is(th[scope="row"], td)::before': '600',
  },
  'art/access-serve.css': {
    '[data-art="access-serve"] .acs-label': '600',
  },
  'art/access-tui.css': {
    '[data-art="access-tui"] :is(.acc-tui-tag, .acc-tui-bar, .acc-tui-prompt)': '600',
  },
};
// Fills before lines (owner message 13, R-27): a card, a field, a button or a chip rests on the
// subtle fill with a TRANSPARENT 1px edge, never a drawn outline. What may still draw one: the
// floating surfaces the animations show (a menu, a picker, a dialog keep a hairline and a
// shadow), the schedule's ring marker, and Crew's own recipes, which the app has not converted.
// acc-pick is the Jupyter tile's mention menu (download.html#ways), a popover.
const OUTLINE_OK = /hub-pick|wall-pop|sk-picker|apps-ask|sch-dot|crew-|acc-pick/;
// The composer cards the animations draw are the one box the fill rule does not reach (owner message
// 17, R-32): the page ground with the app's resting hairline, --border-subtle at 60%, which the site
// writes as --line-composer. A card that goes back to the subtle fill with a transparent edge is the
// drift this names. The hairline's colour is a token of its own, so DRAWN_EDGE does not read it as
// an outline.
const COMPOSER_CARDS = {
  'art/hub.css': '.art-hub .hub-card',
  'art/wall.css': '.art-wall .wall-card',
  'art/skills.css': '.art-skills .sk-composer',
  'art/dictation.css': '.art-dictation .dx-composer',
  // download.html#ways: the desktop app's composer, and the same composer in the browser tab.
  'art/access-gui.css': '[data-art="access-gui"] .acc-gui-comp',
  'art/access-serve.css': '[data-art="access-serve"] .acs-card',
};
const DRAWN_EDGE = /^[\d.]+px (solid|dashed|dotted) (var\(--(line|line-2|line-input|coral|coral-bar|ink|navy|danger)\)|#[0-9a-f]{3,8}|rgba?\([^)]*\))$/i;

// Light and dark (owner ruling, 2026-12-03). site.css declares every colour token in its light
// :root and restates each one inside @media (prefers-color-scheme: dark). Nothing else in the
// stylesheets writes a colour of its own for the page, so these pairs are what a reader sees in
// either scheme. AA is 4.5:1 for text and 3:1 for large text and for what is not text: the coral
// rails, the status dots and the icons. A pair light has never met (coral text on a card) is held
// at 3:1 in both schemes rather than at a bar neither meets.
const AA_TEXT = 4.5;
const AA_GRAPHIC = 3;
const TEXT_GROUNDS = ['paper', 'fill', 'fill-strong', 'medium', 'wash', 'sidebar', 'muted-ground'];
const PAIRS = [
  // [foreground, ground, what the ground sits on when it is a wash, minimum, what it is]
  ...['ink', 'ink-2', 'muted', 'subtle'].flatMap((t) => TEXT_GROUNDS.map((g) => [t, g, null, AA_TEXT, 'text'])),
  ['faint', 'paper', null, AA_GRAPHIC, 'the soft line of a large headline'],
  ['faint', 'fill', null, AA_GRAPHIC, 'a disabled row'],
  // The animations set small words in --faint (a barred model, a channel's #). On the dark ground the
  // light value read 4.49:1, so dark holds it to the text floor; a sixth field names the one scheme.
  ['faint', 'paper', null, AA_TEXT, 'small faint words in the animations', 'dark'],
  ['mark-b', 'paper', null, AA_GRAPHIC, 'the left initial'],
  ['mark-r', 'paper', null, AA_GRAPHIC, 'the right initial'],
  ['mark-plate-b', 'mark-plate', null, AA_GRAPHIC, 'the plated left initial'],
  ['mark-plate-r', 'mark-plate', null, AA_GRAPHIC, 'the plated right initial'],
  ['coral', 'paper', null, AA_TEXT, 'a coral link'],
  ['coral', 'fill', null, AA_GRAPHIC, 'a coral icon on a card'],
  ['coral-ink', 'paper', null, AA_TEXT, 'a coral label'],
  ['coral-ink', 'fill', null, AA_TEXT, 'a coral label on a card'],
  ['coral-ink', 'coral-wash', 'paper', AA_TEXT, 'a coral label on its wash'],
  ['navy', 'navy-wash', 'paper', AA_TEXT, 'the affiliation pill'],
  ['navy', 'navy-wash', 'fill', AA_TEXT, 'the affiliation pill on a card'],
  ['on-coral', 'coral', null, AA_TEXT, 'a coral button'],
  ['on-coral', 'coral-hover', null, AA_TEXT, 'a coral button under the pointer'],
  ['on-ink', 'ink', null, AA_TEXT, 'an ink button'],
  ['on-ink', 'ink-hover', null, AA_TEXT, 'an ink button under the pointer'],
  ...['coral-bar', 'local', 'institutional', 'public', 'ok', 'info', 'danger'].flatMap((t) =>
    ['paper', 'fill'].map((g) => [t, g, null, AA_GRAPHIC, 'a rail, dot or status icon'])),
];
const DARK_BLOCK = /@media\s*\(\s*prefers-color-scheme\s*:\s*dark\s*\)\s*\{\s*:root\s*\{([^{}]*)\}/;
const LITERAL_COLOUR = /#[0-9a-f]{3,8}\b|rgba?\(/i;

const tokenMap = (body) => Object.fromEntries(decls(body).filter(([p]) => p.startsWith('--')).map(([p, v]) => [p.slice(2), v]));

/** A token's colour as [r, g, b, a], following var() inside its scheme; null when it is not one. */
function colour(tokens, name, depth = 0) {
  const value = tokens[name];
  if (value === undefined || depth > 8) return null;
  const ref = value.match(/^var\(--([a-z0-9-]+)\)$/i);
  if (ref) return colour(tokens, ref[1], depth + 1);
  const hex = value.match(/^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i);
  if (hex) {
    const h = hex[1].length === 3 ? [...hex[1]].map((c) => c + c).join('') : hex[1];
    return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)).concat(h.length === 8 ? parseInt(h.slice(6), 16) / 255 : 1);
  }
  const fn = value.match(/^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:,\s*([\d.]+)\s*)?\)$/i);
  if (fn) return [+fn[1], +fn[2], +fn[3], fn[4] === undefined ? 1 : +fn[4]];
  return null;
}
const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
const luminance = ([r, g, b]) => {
  const lin = (c) => { const s = c / 255; return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
};
const ratio = (a, b) => { const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x); return (hi + 0.05) / (lo + 0.05); };

/** The colour scheme violations of site.css: a missing dark block, a token it forgets, a pair below AA. */
export function schemeViolations(css) {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '').replace(/@import\s+[^;]+;/g, '');
  const found = [];
  const lightBody = bare.match(/:root\s*\{([^{}]*)\}/);
  const darkBody = bare.match(DARK_BLOCK);
  if (!lightBody) return ['site.css: no :root block with the colour tokens'];
  if (!darkBody) return ['site.css: no @media (prefers-color-scheme: dark) block restating the colour tokens; the site follows the system setting (owner ruling, 2026-12-03)'];
  const light = tokenMap(lightBody[1]);
  const darkOwn = tokenMap(darkBody[1]);
  if (!/color-scheme\s*:\s*light dark\b/.test(lightBody[1])) {
    found.push('site.css: :root does not declare color-scheme: light dark, so form controls and scroll bars stay light');
  }
  for (const [name, value] of Object.entries(light)) {
    if (LITERAL_COLOUR.test(value) && darkOwn[name] === undefined) {
      found.push(`site.css: --${name} is a colour in light that the dark block does not restate`);
    }
  }
  const schemes = { light, dark: { ...light, ...darkOwn } };
  for (const [scheme, tokens] of Object.entries(schemes)) {
    const paper = colour(tokens, 'paper');
    const ink = colour(tokens, 'ink');
    if (!paper || !ink) { found.push(`site.css (${scheme}): --paper and --ink must be plain colours`); continue; }
    const darkGround = luminance(paper) < luminance(ink);
    if (darkGround !== (scheme === 'dark')) found.push(`site.css (${scheme}): the page ground is ${darkGround ? 'darker' : 'lighter'} than its ink`);
    for (const [fg, ground, base, min, what, only] of PAIRS) {
      if (only && only !== scheme) continue;
      const f = colour(tokens, fg);
      let g = colour(tokens, ground);
      const b = base ? colour(tokens, base) : paper;
      if (!f || !g || !b) { found.push(`site.css (${scheme}): cannot read --${fg} on --${ground} as colours`); continue; }
      if (g[3] < 1) g = over(g, b);
      const r = ratio(f[3] < 1 ? over(f, g) : f, g);
      if (r < min) {
        const on = base ? `--${ground} over --${base}` : `--${ground}`;
        found.push(`site.css (${scheme}): --${fg} on ${on} is ${r.toFixed(2)}:1, ${what} needs ${min}:1`);
      }
    }
  }
  return found;
}

// Every colour the site paints is a token (landing/README.md, "Light and dark"), so the dark block in
// site.css repaints the page. A colour written straight into a rule stays the same in both schemes:
// dark ink on the dark ground, or a light box on it, and no browser test reads every text node's
// contrast. So a stylesheet may write a colour only as a token's value: in site.css's :root blocks,
// or as a token its own file restates in an @media (prefers-color-scheme: dark) block (about.css's
// avatars, Crew's person chips, the knowledge graph's hues). A mask reads only alpha, so its black
// is no colour anyone sees. What a dark block cannot reach is also caught where it is written: an
// inline style or an SVG fill in a page, and a colour an animation writes into its markup.
const NAMED_COLOURS = (
  'aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown ' +
  'burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan ' +
  'darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid ' +
  'darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet ' +
  'deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ' +
  'ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki ' +
  'lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow ' +
  'lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray ' +
  'lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine ' +
  'mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen ' +
  'mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace ' +
  'olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred ' +
  'papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue ' +
  'saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey ' +
  'snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow ' +
  'yellowgreen'
).split(' ');
const NAMED_COLOUR = new RegExp(`(?<![\\w-])(?:${NAMED_COLOURS.join('|')})(?![\\w-])`, 'i');
const COLOUR_FN = /#[0-9a-f]{3,8}\b|(?<![\w-])(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(/i;
const MASK_PROP = /^(-webkit-)?mask(-image)?$/;
const DARK_MEDIA = /@media[^{;]*prefers-color-scheme\s*:\s*dark[^{;]*\{/g;

/** A value with its strings, url()s and plain var()s taken out, so only what it paints is left. */
const painted = (value) =>
  value.replace(/(["'])(?:\\.|(?!\1).)*\1/g, '').replace(/url\([^)]*\)/gi, '').replace(/var\(\s*--[\w-]+\s*\)/g, '');
/** Whether a value paints a literal colour (a hex, a colour function or a named colour). */
export const paintsLiteral = (value) => {
  const v = painted(value);
  return COLOUR_FN.test(v) || NAMED_COLOUR.test(v);
};

/** The literal colour violations of one stylesheet. */
export function literalColourViolations(file, css) {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '').replace(/@import\s+[^;]+;/g, '');
  // Where each dark block starts and ends, by counting braces from its opening one.
  const dark = [];
  for (const m of bare.matchAll(DARK_MEDIA)) {
    let depth = 1;
    let i = m.index + m[0].length;
    for (; i < bare.length && depth > 0; i++) depth += bare[i] === '{' ? 1 : bare[i] === '}' ? -1 : 0;
    dark.push([m.index, i]);
  }
  const inDark = (at) => dark.some(([a, b]) => at > a && at < b);
  const all = [...bare.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({
    selector: m[1].trim().replace(/\s+/g, ' '),
    body: m[2],
    dark: inDark(m.index + m[0].length - 1),
  }));
  const restated = new Set(all.filter((r) => r.dark).flatMap((r) => decls(r.body).map(([p]) => p)));
  const found = [];
  for (const { selector, body, dark: isDark } of all) {
    for (const [prop, value] of decls(body)) {
      if (MASK_PROP.test(prop) || !paintsLiteral(value)) continue;
      const at = `${file}: ${selector} { ${prop}: ${value.slice(0, 60)} }`;
      if (!prop.startsWith('--')) {
        found.push(`${at}: a colour written into a rule is the same in both schemes; use a token from site.css`);
      } else if (!(file === 'site.css' && selector === ':root') && !isDark && !restated.has(prop)) {
        found.push(`${at}: a colour token outside site.css needs its dark value in this file's @media (prefers-color-scheme: dark) block`);
      }
    }
  }
  return found;
}

const PRESENTATION = /(?<![\w-])(fill|stroke|stop-color|flood-color|lighting-color|color)\s*=\s*\\?(["'])([^"'\\]*)\\?\2/gi;
const INLINE_STYLE = /(?<![\w-])style\s*=\s*\\?(["'])([^"'\\]*)\\?\1/gi;
const HEX_STRING = /(["'])#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})\1/i;

/** The literal colours a page's markup or an animation's script paints, which no dark block reaches. */
export function markupColourViolations(files) {
  const found = [];
  for (const [file, text] of Object.entries(files)) {
    for (const m of text.matchAll(PRESENTATION)) {
      if (paintsLiteral(m[3])) found.push(`${file}: ${m[1]}="${m[3]}" paints a literal colour; use currentColor or a class with a token`);
    }
    for (const m of text.matchAll(INLINE_STYLE)) {
      for (const [prop, value] of decls(m[2])) {
        if (!MASK_PROP.test(prop) && paintsLiteral(value)) found.push(`${file}: style="${prop}: ${value}" paints a literal colour; use a token`);
      }
    }
    if (file.endsWith('.js')) {
      for (const line of text.split('\n')) {
        if (HEX_STRING.test(line) || /(?<![\w-])(?:rgba?|hsla?)\(/i.test(line)) {
          found.push(`${file}: ${line.trim().slice(0, 80)}: an animation writes a literal colour; use a token`);
        }
      }
    }
  }
  return found;
}

/** Each page's theme-color metas must name --paper in its own scheme, or the browser's bar stays light. */
export function themeColourViolations(pages, siteCss) {
  const bare = siteCss.replace(/\/\*[\s\S]*?\*\//g, '');
  const light = tokenMap((bare.match(/:root\s*\{([^{}]*)\}/) || [])[1] || '');
  const darkOwn = tokenMap((bare.match(DARK_BLOCK) || [])[1] || '');
  const want = { light: light.paper, dark: darkOwn.paper || light.paper };
  const found = [];
  for (const [file, html] of Object.entries(pages)) {
    for (const scheme of ['light', 'dark']) {
      const meta = html.match(new RegExp(`<meta name="theme-color" content="([^"]+)" media="\\(prefers-color-scheme: ${scheme}\\)">`));
      if (!meta) found.push(`${file}: no theme-color meta for the ${scheme} scheme`);
      else if (meta[1].toLowerCase() !== String(want[scheme]).toLowerCase()) {
        found.push(`${file}: the ${scheme} theme-color is ${meta[1]}, but --paper in ${scheme} is ${want[scheme]}`);
      }
    }
  }
  return found;
}

/** Every violation in a { file: css } map, as strings naming file, selector and why. */
export function violations(files) {
  const found = [];
  for (const [file, css] of Object.entries(files)) {
    const art = file.startsWith('art/');
    // A later rule may restate only the card's padding (a container query), so each declaration that
    // IS written is checked, and the file must write both somewhere.
    const card = COMPOSER_CARDS[file];
    const seen = new Set();
    for (const { selector, body } of rules(css)) {
      if (card && selector === card) {
        for (const [prop, value] of decls(body)) {
          if (prop === 'background') {
            seen.add(prop);
            if (value !== 'var(--paper)') found.push(`${file}: ${selector} { background: ${value} }: the composer card is the page ground (R-32)`);
          }
          if (prop === 'border') {
            seen.add(prop);
            if (value !== '1px solid var(--line-composer)') {
              found.push(`${file}: ${selector} { border: ${value} }: the composer card rests on the app's hairline, --line-composer (R-32)`);
            }
          }
        }
      }
      // A box that paints its own outline: a full border in a visible colour together with a radius.
      const all = decls(body);
      const edge = all.find(([p, v]) => p === 'border' && DRAWN_EDGE.test(v));
      if (edge && all.some(([p]) => p === 'border-radius') && !OUTLINE_OK.test(selector)) {
        found.push(`${file}: ${selector} { border: ${edge[1]} }: boxes rest on the fill with a transparent edge`);
      }
      for (const [prop, value] of all) {
        if (prop === 'box-shadow' && /inset 0(px)? 0(px)? 0(px)? 1px/.test(value) && !OUTLINE_OK.test(selector)) {
          found.push(`${file}: ${selector} { box-shadow: ${value} }: a ring is an outline`);
        }
      }
      for (const [prop, value] of decls(body)) {
        const at = `${file}: ${selector} { ${prop}: ${value} }`;
        if (prop === 'font-size') {
          if (art) {
            if (/^[\d.]+px$/.test(value) && !ART_SIZES.has(value)) found.push(`${at}: art text is 12, 13 or 14px`);
          } else if (!/^(var\(--fs-[a-z0-9]+\)|inherit)$/.test(value) && !(file === 'site.css' && selector === ':root')) {
            found.push(`${at}: page text takes a --fs-* token`);
          }
        }
        if (/^--(wall-t-\w+|kn-name|crew-fs-body|wf-ui|wf-code)$/.test(prop) && !ART_SIZES.has(value)) {
          found.push(`${at}: art text is 12, 13 or 14px`);
        }
        if (prop === 'font-weight' && !['400', '700'].includes(value)) {
          if (file === 'site.css' && value === '500' && selector.endsWith(') h3') &&
              all.some(([p, v]) => p === 'font-family' && v === 'var(--heading)') &&
              all.some(([p, v]) => p === 'font-size' && v === 'var(--fs-card)')) continue;
          if (FIELD_WEIGHTS[file]?.[selector] !== value) found.push(`${at}: unexpected weight for this role`);
        }
        if (prop === 'letter-spacing' && !(/^var\(--tr-[a-z]+\)$/.test(value) || value === '0')) {
          found.push(`${at}: tracking takes a --tr-* token`);
        }
        if (prop === 'text-transform' && /uppercase/.test(value)) found.push(`${at}: the site has no caps labels`);
        if (/^(transition|animation|transition-timing-function|animation-timing-function)$/.test(prop)) {
          if (/(^|[\s,])ease(-in|-out|-in-out)?(?=[\s,;]|$)/.test(value)) found.push(`${at}: use var(--ease)`);
        }
        if (prop === 'color' && /var\(--faint\)/.test(value) && !FAINT_OK.test(selector)) {
          found.push(`${at}: small text uses --subtle`);
        }
        if (!art && (prop === 'height' || prop === 'min-height') && /^[\d]+px$/.test(value)) {
          if (RETIRED_HEIGHTS.has(value) && !DIAGRAM.test(selector)) found.push(`${at}: controls are 32 or 40px`);
          if (value === '44px' && !TOUCH_44.has(selector)) found.push(`${at}: 44px is for touch targets`);
        }
      }
    }
    if (card) {
      for (const prop of ['background', 'border']) {
        if (!seen.has(prop)) found.push(`${file}: ${card} writes no ${prop}: the composer card is the page ground with the app's hairline (R-32)`);
      }
    }
    if (file === 'site.css') found.push(...schemeViolations(css));
    found.push(...literalColourViolations(file, css));
  }
  return found;
}

const real = () => Object.fromEntries([...PAGE_CSS, ...ART_CSS].map((f) => [f, read(f)]));

test('the site stylesheets keep the look rules', () => {
  assert.deepEqual(violations(real()), []);
});

test('Field declares only local, licensed, variable text faces', () => {
  const records = rules(read('assets/fonts/Field.css'));
  const names = new Set();
  for (const { selector, body } of records) {
    assert.equal(selector, '@font-face');
    const face = Object.fromEntries(decls(body));
    const family = face['font-family'];
    names.add(family);
    assert.equal(face['font-display'], 'swap');
    assert.equal(face['font-weight'], family === "'JetBrains Mono'" ? '400 600' : '400 700');
    assert.match(face.src, /^url\(\.\/files\/[a-z0-9-]+\.woff2\) format\('woff2'\)$/);
    assert.match(face['unicode-range'], /^U\+/);
  }
  assert.deepEqual(names, new Set(["'Schibsted Grotesk'", "'Source Serif 4'", "'JetBrains Mono'"]));
});

// Mutants: each edit must produce at least one violation.
const mutants = {
  'a page text size off the scale': ['home.css', (s) => s + '\n.x { font-size: 15px; }'],
  'a page text size in em': ['docs.css', (s) => s + '\n.x { font-size: 0.86em; }'],
  'a non-heading in medium weight': ['about.css', (s) => s + '\n.x { font-weight: 500; }'],
  'an unrelated table control at 500': ['site-tables.css', (s) => s + '\n.tl-other { font-weight: 500; }'],
  'a download control at the header weight': ['site-tables.css', (s) => s + '\na.tl-dl { font-weight: 600; }'],
  'a table label with the touch-target height': ['site-tables.css', (s) => s + '\n.tl-here { height: 44px; }'],
  'a download paragraph at the platform weight': ['download.css', (s) => s + '\n.dl-table p { font-weight: 600; }'],
  'a regular docs cell in medium weight': ['docs.css', (s) => s + '\n.doc-page .tl-table td { font-weight: 500; }'],
  'an unrelated browser label at 600': ['art/access-serve.css', (s) => s + '\n.acs-other { font-weight: 600; }'],
  'an arbitrary terminal label at 600': ['art/access-tui.css', (s) => s + '\n.acc-tui-other { font-weight: 600; }'],
  'an unrelated heading at 600': ['site.css', (s) => s + '\n.x { font-weight: 600; }'],
  'tracking written by hand': ['site.css', (s) => s + '\n.x { letter-spacing: -0.05em; }'],
  'a caps label': ['baam.css', (s) => s + '\n.x { text-transform: uppercase; }'],
  'a bare ease on a hover': ['download.css', (s) => s + '\n.x { transition: color 125ms ease; }'],
  'a bare ease-in-out on a pulse': ['art/hub.css', (s) => s + '\n.x { animation: p 2.4s ease-in-out infinite; }'],
  'faint on a paragraph': ['about.css', (s) => s + '\n.news-row p { color: var(--faint); }'],
  'a 48px button': ['baam.css', (s) => s + '\n.x { height: 48px; }'],
  'a 36px button': ['download.css', (s) => s + '\n.btn-get { height: 36px; }'],
  'a 44px button that is no touch target': ['home.css', (s) => s + '\n.btn { height: 44px; }'],
  'art text at 11.5px': ['art/wall.css', (s) => s + '\n.x { font-size: 11.5px; }'],
  'an art size variable off the scale': ['art/wall.css', (s) => s + '\n.art-wall { --wall-t-msg: 15px; }'],
  'an outlined card': ['site.css', (s) => s + '\n.card { border: 1px solid var(--line); border-radius: var(--r-container); background: var(--paper); }'],
  'an outlined button': ['baam.css', (s) => s + '\n.brxt-chip { border: 1px solid var(--line-2); border-radius: var(--r-element); }'],
  'a dashed empty box': ['art/apps.css', (s) => s + '\n[data-art="apps"] .apps-empty { border: 1px dashed var(--line-2); border-radius: var(--r-element); }'],
  'a ring drawn as a shadow': ['art/skills.css', (s) => s + '\n.art-skills .sk-sel { box-shadow: inset 0 0 0 1px var(--line); }'],
  'the hub composer card back on the fill': ['art/hub.css', (s) => s.replace('background: var(--paper);\n  border: 1px solid var(--line-composer)', 'background: var(--fill);\n  border: 1px solid transparent')],
  'the wall composer card back on the fill': ['art/wall.css', (s) => s.replace('background: var(--paper); border: 1px solid var(--line-composer)', 'background: var(--fill); border: 1px solid transparent')],
  'the skills composer card with a harder line': ['art/skills.css', (s) => s.replace('border: 1px solid var(--line-composer)', 'border: 1px solid var(--line)')],
  'the dictation composer card back on the fill': ['art/dictation.css', (s) => s.replace('background: var(--paper);\n  border: 1px solid var(--line-composer)', 'background: var(--fill);\n  border: 1px solid transparent')],
  'the dictation composer card with a harder line': ['art/dictation.css', (s) => s.replace('border: 1px solid var(--line-composer)', 'border: 1px solid var(--line)')],
  'a drawn edge on the art frame': ['site.css', (s) => s + '\n.art { border: 1px solid var(--line); border-radius: var(--r-surface); }'],
  'the desktop app composer card back on the fill': ['art/access-gui.css', (s) => s.replace('background: var(--paper);\n  border: 1px solid var(--line-composer);', 'background: var(--fill);\n  border: 1px solid transparent;')],
  'the browser tile composer card with a harder line': ['art/access-serve.css', (s) => s.replace('border: 1px solid var(--line-composer)', 'border: 1px solid var(--line)')],
  'the browser tile composer card with no hairline at all': ['art/access-serve.css', (s) => s.replace('border: 1px solid var(--line-composer);', '')],
  'an outlined terminal pane': ['art/access-tui.css', (s) => s.replace('border: 1px solid transparent;', 'border: 1px solid var(--line);')],
  'an outlined box beside the mention menu': ['art/access-jupyter.css', (s) => s + '\n[data-art="access-jupyter"] .acc-field { border: 1px solid var(--line); border-radius: var(--r-element); }'],
  'a terminal size off the scale': ['art/access-cli.css', (s) => s.replace('font-size: 12px;', 'font-size: 11px;')],
  'a bare ease in an access tile': ['art/access-serve.css', (s) => s + '\n.x { transition: opacity 300ms ease-out; }'],
  'a Jupyter label at the terminal weight': ['art/access-jupyter.css', (s) => s.replace('font-weight: 700; color: var(--ink); white-space: nowrap;', 'font-weight: 600; color: var(--ink); white-space: nowrap;')],
  // Light and dark (owner ruling, 2026-12-03).
  'a dark subtle too dim to read': ['site.css', (s) => s.replace('--subtle: #9c937b;', '--subtle: #5c5a55;')],
  'white text on the dark coral': ['site.css', (s) => s.replace('--on-coral: #16120c;', '--on-coral: #ffffff;')],
  'a dark block that leaves the page white': ['site.css', (s) => s.replace('--paper: #1b1b19;', '--paper: #ffffff;')],
  'a dark navy that vanishes in its pill': ['site.css', (s) => s.replace('--navy: #3db7bf;', '--navy: #052049;')],
  'a light subtle that fails on the fill': ['site.css', (s) => s.replace('--subtle: #6e6760;', '--subtle: #8a837b;')],
  'no dark block at all': ['site.css', (s) => s.replace('@media (prefers-color-scheme: dark)', '@media (min-width: 99999px)')],
  'a colour token the dark block forgets': ['site.css', (s) => s.replace('--info: #1053b0;', '--info: #1053b0;\n  --badge: #8a5a00;')],
  'no color-scheme on the root': ['site.css', (s) => s.replace('color-scheme: light dark;', '')],
  'dark faint back at the light value': ['site.css', (s) => s.replace('--faint: #8a8882;', '--faint: #84827c;')],
  // A colour written into a rule, which no dark block repaints (the review's case: dark ink on a docs
  // paragraph passed every browser test in both schemes).
  'dark ink written into a docs paragraph': ['docs.css', (s) => s + '\n.doc-page p { color: #2a2520; }'],
  'a text colour as rgb()': ['baam.css', (s) => s + '\n.x { color: rgb(42, 37, 32); }'],
  'a white box in an animation': ['art/hub.css', (s) => s + '\n.art-hub .x { background: white; }'],
  'a literal fallback behind a token': ['home.css', (s) => s + '\n.x { color: var(--nope, #2a2520); }'],
  'a literal colour inside a dark block': ['art/apps.css', (s) => s.replace('{ background: var(--strong); }', '{ background: #3a3a36; }')],
  'a colour token with no dark value': ['about.css', (s) => s + '\n.team { --av-9-bg: #ffcbc5; }'],
  'the knowledge hues lose their dark block': ['art/knowledge.css', (s) => s.replace('@media (prefers-color-scheme: dark) {\n  [data-art="knowledge"] .kn {', '@media (min-width: 99999px) {\n  [data-art="knowledge"] .kn {')],
  'a literal ink in a guide table': ['guides.css', (s) => s + '\n.guide th { color: #6e6760; }'],
};
for (const [name, [file, edit]] of Object.entries(mutants)) {
  test(`mutant caught: ${name}`, () => {
    const files = real();
    files[file] = edit(files[file]);
    assert.ok(violations(files).length > 0, `${name} went unnoticed`);
  });
}

// What a dark block cannot reach: a colour in a page's markup or written by an animation's script.
// The six guide pages (guides.css) and the 404 page, which GitHub Pages serves at any missing address.
const GUIDES = ['faq.html', 'local-models.html', 'mcp-client.html', 'browser-access.html', 'knowledge-bases.html', 'r-and-python.html'];
const PAGES = ['index.html', 'download.html', 'about.html', 'baam.html', 'docs.html', 'skills.html', 'intro.html', ...GUIDES, '404.html'];
const SCRIPTS = ['site.js', 'site-tables.js', 'docs.js', 'home.js', 'download.js', 'baam.js', 'baam-details.js', 'marketplace-search.js',
  ...readdirSync(join(landing, 'art')).filter((f) => f.endsWith('.js')).map((f) => `art/${f}`)];
const markup = () => Object.fromEntries([...PAGES, ...SCRIPTS].map((f) => [f, read(f)]));

test('no page or animation paints a literal colour', () => {
  assert.deepEqual(markupColourViolations(markup()), []);
});

test('both home links use only the named B1 mark on every full page', () => {
  for (const file of PAGES.filter((f) => !['intro.html', 'skills.html'].includes(f))) {
    const html = read(file);
    const root = file === '404.html' ? '/' : '';
    const home = root || './';
    const marks = html.match(/<a class="brand"[^>]*>[\s\S]*?<\/a>/g) || [];
    assert.deepEqual(marks, [
      '<a class="brand" href="' + home + '" aria-label="Biorouter home"><img src="' + root + 'brand-header.svg" alt="" width="24" height="30"></a>',
      '<a class="brand" href="' + home + '" aria-label="Biorouter home"><img src="' + root + 'brand-footer.svg" alt="" width="23" height="26"></a>',
    ], file);
    assert.doesNotMatch(html, /fonts\.(?:googleapis|gstatic)\.com/);
  }
  for (const name of ['brand-header.svg', 'brand-footer.svg']) {
    const svg = read(name);
    assert.doesNotMatch(svg, /<text\b|@font-face/);
    assert.equal(svg.match(/<path\b/g)?.length, 2);
    assert.equal(svg.match(/<rect\b/g)?.length, 2);
    for (const color of ['#052049', '#b85a32', '#7697c9', '#d47a54', 'CanvasText']) {
      assert.ok(svg.includes(color), name + ' needs ' + color);
    }
  }
});

test('every page names its own ground as the browser theme colour in both schemes', () => {
  const pages = Object.fromEntries(['index.html', 'download.html', 'about.html', 'baam.html', 'docs.html', ...GUIDES, '404.html'].map((f) => [f, read(f)]));
  assert.deepEqual(themeColourViolations(pages, read('site.css')), []);
});

const markupMutants = {
  'a dark SVG fill in a page': ['index.html', (s) => s.replace('</body>', '<svg><path fill="#2a2520" d="M0 0h1"/></svg>\n</body>')],
  'a named SVG stroke in a page': ['download.html', (s) => s.replace('</body>', '<svg><path stroke="black" d="M0 0h1"/></svg>\n</body>')],
  'an inline style with a white ground': ['about.html', (s) => s.replace('</body>', '<div style="background: white"></div>\n</body>')],
  'a white note on a guide page': ['faq.html', (s) => s.replace('</body>', '<div class="note" style="background: #ffffff"></div>\n</body>')],
  'an animation that writes a hex': ['art/hub.js', (s) => s + "\nvar x = '#ffffff';"],
  'an animation that writes an SVG fill into its markup': ['art/crew.js', (s) => s + "\nvar y = '<path fill=\"#41397d\"/>';"],
  'an animation that writes rgba()': ['art/wall.js', (s) => s + "\nel.style.background = 'rgba(0, 0, 0, 0.5)';"],
};
for (const [name, [file, edit]] of Object.entries(markupMutants)) {
  test(`mutant caught: ${name}`, () => {
    const files = markup();
    const before = files[file];
    files[file] = edit(files[file]);
    assert.notEqual(files[file], before, `${name}: the edit did not apply`);
    assert.ok(markupColourViolations(files).length > 0, `${name} went unnoticed`);
  });
}

test('mutant caught: a dark theme colour that is not the dark ground', () => {
  const pages = { 'index.html': read('index.html').replace('content="#1b1b19"', 'content="#ffffff"') };
  assert.ok(themeColourViolations(pages, read('site.css')).length > 0);
});

test('mutant caught: a page with no theme colour for dark', () => {
  const pages = { 'baam.html': read('baam.html').replace(/<meta name="theme-color"[^>]*dark\)">/, '') };
  assert.ok(themeColourViolations(pages, read('site.css')).length > 0);
});

test('a word that only looks like a colour is no colour', () => {
  assert.deepEqual(markupColourViolations({ 'x.html': '<p style="white-space: nowrap"><svg fill="currentColor" stroke="none"></svg></p>' }), []);
  assert.deepEqual(literalColourViolations('x.css', '.a { white-space: nowrap; animation: fade-white 1s; background: url("a-red.svg"); content: "#fff"; mask-image: linear-gradient(black, transparent); }'), []);
});
