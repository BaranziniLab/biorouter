#!/usr/bin/env node --test
// No character a phone may draw as an emoji on the site.
//
// The arrow after a link to another site used to be typed as U+2197. The site's
// fonts do not have it, so iPhones and Android phones drew it from their emoji
// font: a white arrow in a blue box. Link arrows are drawn by .tl-arrow in
// site-tables.css instead. This reads the pages, stylesheets, scripts and catalogs
// the site publishes, the docs sources and the scripts that write pages, and fails
// on every character with Unicode's Emoji property, however it is spelled.
// Comments are left out, because no visitor sees them.
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import test from 'node:test';
import assert from 'node:assert/strict';
import { LANDING, excludedReason, trackedFiles } from './build-pages-artifact.mjs';

// The one exception: the docs name the key with this picture on Mac keyboards.
const GLOBE_KEY = 'Press 🌐 key to';

// The site's own fonts draw the digits and # * © ® ™, so no phone replaces them.
// U+FE0F asks for the emoji form of the character before it, U+20E3 makes a keycap.
const EMOJI = /[[\p{Emoji}--[0-9#*©®™]]\u{FE0F}\u{20E3}]/gv;

// The HTML names of emoji characters, in the groups that share one character.
const NAMES = {
  '2194': 'harr leftrightarrow LeftRightArrow', '2195': 'varr updownarrow UpDownArrow',
  '2196': 'nwarr nwarrow UpperLeftArrow', '2197': 'nearr nearrow UpperRightArrow',
  '2198': 'searr searrow LowerRightArrow', '2199': 'swarr swarrow LowerLeftArrow',
  '21A9': 'larrhk hookleftarrow', '21AA': 'rarrhk hookrightarrow',
  '25AA': 'squf squarf blacksquare FilledVerySmallSquare', '260E': 'phone',
  '2640': 'female', '2642': 'male', '2660': 'spades spadesuit', '2663': 'clubs clubsuit',
  '2665': 'hearts heartsuit', '2666': 'diams diamondsuit',
};
const BY_NAME = new Map(Object.entries(NAMES).flatMap(([code, names]) =>
  names.split(' ').filter(Boolean).map((name) => [name, String.fromCodePoint(parseInt(code, 16))])));

const character = (code) => (code <= 0x10FFFF ? String.fromCodePoint(code) : '');
const decode = (text) => text
  .replace(/&#(?:x([0-9a-f]+)|(\d+));?/gi, (_, hex, dec) => character(hex ? parseInt(hex, 16) : Number(dec)))
  .replace(/&([A-Za-z]+);/g, (whole, name) => BY_NAME.get(name) ?? whole)
  .replace(/\\u\{([0-9a-f]+)\}/gi, (_, hex) => character(parseInt(hex, 16)))
  .replace(/\\u([0-9a-f]{4})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
  .replace(/\\([0-9a-f]{4,6})\s?/gi, (_, hex) => character(parseInt(hex, 16)));

const blank = (text) => text.replace(/[^\n]+/g, '');
const withoutComments = (file, text) => {
  if (file.endsWith('.html')) return text.replace(/<!--[\s\S]*?-->/g, blank);
  if (file.endsWith('.css')) return text.replace(/\/\*[\s\S]*?\*\//g, blank);
  if (/\.m?js$/.test(file)) return text.replace(/^[ \t]*\/\*[\s\S]*?\*\//gm, blank).replace(/^[ \t]*\/\/.*/gm, '');
  return text;
};

/** Every emoji character a visitor could see in `text`, as `file:line U+XXXX in its context`. */
function emoji(file, text) {
  return withoutComments(file, text).split('\n').flatMap((raw, i) => {
    const line = decode(raw).replaceAll(GLOBE_KEY, '');
    return [...line.matchAll(EMOJI)].map((m) => {
      const code = m[0].codePointAt(0).toString(16).toUpperCase().padStart(4, '0');
      return `${file}:${i + 1} U+${code} in "${line.slice(Math.max(0, m.index - 30), m.index + 20).trim()}"`;
    });
  });
}

function siteFiles() {
  const published = trackedFiles().filter((f) => !excludedReason(f));
  const writers = trackedFiles().filter((f) => /^scripts\/(?!fixtures\/).*\.mjs$/.test(f) && !f.endsWith('.test.mjs'));
  const docs = execFileSync('git', ['ls-files', 'docs/website'], { cwd: join(LANDING, '..'), encoding: 'utf8' }).split('\n');
  return [...published, ...writers].map((f) => `landing/${f}`).concat(docs)
    .filter((f) => /\.(html|css|m?js|json|svg|txt)$/.test(f));
}
const read = (file) => readFileSync(join(LANDING, '..', file), 'utf8');

test('no page, stylesheet, script or catalog of the site has an emoji character', () => {
  const files = siteFiles();
  for (const file of ['landing/about.html', 'landing/docs.html', 'landing/baam.css', 'landing/site-tables.js',
    'landing/registry.json', 'landing/scripts/build-seo.mjs', 'docs/website/shell.html', 'docs/website/pages/app.html']) {
    assert.ok(files.includes(file), `${file} is not read`);
  }
  const found = files.flatMap((file) => emoji(file, read(file)));
  assert.deepEqual(found, [], 'phones draw these as emoji: use .tl-arrow (site-tables.css) for a link arrow, or words');
});

test('the globe key is still the one exception', () => {
  const source = read('docs/website/pages/app.html');
  assert.ok(source.includes(GLOBE_KEY), 'the docs no longer name the key: remove the exception');
  assert.deepEqual(emoji('a.html', `<p>${GLOBE_KEY}</p>`), []);
  assert.equal(emoji('a.html', '<p>Press 🌐 now</p>').length, 1);
});

test('the guard catches an emoji character however it is written', () => {
  const caught = {
    'a.html': ['<a href="#">GitHub ↗</a>', '<a href="#">GitHub &nearr;</a>', '<b>&#8599;</b>', '<b>&#x2197;</b>',
      '<p>⚠ Careful</p>', '<p>1️⃣ First</p>', '<p>→️</p>', '<p>🇺🇸</p>', '<!-- note --><p>✅</p>'],
    'a.css': [".a::after { content: 'GitHub ↗'; }", ".a::after { content: '\\2197'; }", ".a::after { content: '\\002197 '; }"],
    'a.js': ["link.append(' ↗');", "link.append('\\u2197');", "link.append('\\u{1F310}');", "link.append('\\ud83c\\udf10');"],
    'a.mjs': ["const row = `<td>✔</td>`;"],
    'a.json': ['{"description": "Fast ⚡"}'],
  };
  for (const [file, texts] of Object.entries(caught)) {
    for (const text of texts) assert.ok(emoji(file, text).length >= 1, `${file} let through: ${text}`);
  }
  assert.match(emoji('a.html', '<p>\n↗</p>')[0], /^a\.html:2 U\+2197 /);
});

test('the guard leaves comments and ordinary characters alone', () => {
  const fine = {
    'a.html': ['<!-- ⚠ a note\n ↗ -->', '<p>© 2026, Add → Browse, 3 × 4 #1 * ™ · ✓</p>', '<a href="?a=1&copy=2">x</a>'],
    'a.css': ["/* not '↗' */ .a::after { content: '\\2060'; }"],
    'a.js': ['  // ⚠ a note', '/**\n * ⚠ a note\n     ⚠ another\n */'],
  };
  for (const [file, texts] of Object.entries(fine)) for (const text of texts) assert.deepEqual(emoji(file, text), []);
});
