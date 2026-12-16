// Tests for the website's icon pieces: lib/icon-check.mjs (the site's copy of the app's icon reader),
// write-icons.mjs (landing/icons.json and the static tiles), sync-icons.mjs (the mirror) and the page's
// own checks in baam.js.
//
//   node --test landing/scripts/icon-check.test.mjs
//
// The shared case table is crates/biorouter/src/icons/icon_cases.json, which the Rust reader runs too
// ("one case table, two readers"); ICON_CASES=<file> points at another copy. Until the app's reader
// lands (no crates/biorouter/src/icons/), that test is skipped and says so; once the folder exists, a
// missing table fails. Nothing here reaches the network or writes outside a temporary folder.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { LIMITS, OWN_ICONS, WIRE_COLOR, WIRE_PATH, ownReferences, partsOf, readIcon, readWireIcon, reference } from './lib/icon-check.mjs';
import {
  ICONS_SOURCE,
  ICONS_VERSION,
  MAX_ENTRIES,
  PLAIN_MARKS,
  build,
  fillTiles,
  pageCards,
  run,
  serializeIcons,
  tileMarkup,
} from './write-icons.mjs';
import { iconSources, skillIconUrl, syncIcons } from './sync-icons.mjs';

const SCRIPTS = dirname(fileURLToPath(import.meta.url));
const LANDING = join(SCRIPTS, '..');
const REPO = join(LANDING, '..');
const RUST_ICONS = join(REPO, 'crates', 'biorouter', 'src', 'icons');
const BAAM_JS = readFileSync(join(LANDING, 'baam.js'), 'utf8');

// ── Fixtures: icons that pass, written the way a maker writes them ───────────

const svg = (color, body) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="${color}" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">\n${body}\n</svg>\n`;
// A building with a cross.
const HOSPITAL = svg(
  '#3a62a3',
  [
    '  <path d="M1.75 14.25L14.25 14.25"/>',
    '  <path d="M3.25 14.25L3.25 4A1 1 0 0 1 4.25 3L11.75 3A1 1 0 0 1 12.75 4L12.75 14.25"/>',
    '  <path d="M8 5.25L8 8.75M6.25 7L9.75 7"/>',
    '  <path d="M6.75 14.25L6.75 11.75L9.25 11.75L9.25 14.25"/>',
  ].join('\n'),
);
// Three cells.
const CELLS = svg(
  '#2a7d75',
  [
    '  <path d="M2 5.5A3 3 0 1 1 8 5.5A3 3 0 1 1 2 5.5Z"/>',
    '  <path d="M8.75 6.25A2.5 2.5 0 1 1 13.75 6.25A2.5 2.5 0 1 1 8.75 6.25Z"/>',
    '  <path d="M5.75 11.5A2.5 2.5 0 1 1 10.75 11.5A2.5 2.5 0 1 1 5.75 11.5Z"/>',
  ].join('\n'),
);
// A window with a filled accent.
const ACCENTED = svg(
  '#82508e',
  [
    '  <path d="M4.75 3L13 3A1 1 0 0 1 14 4L14 12A1 1 0 0 1 13 13L3 13A1 1 0 0 1 2 12L2 5.75Z"/>',
    '  <path d="M5.5 6.5L5.51 6.5"/>',
    '  <path d="M6.85 8.1A1.4 1.4 0 1 1 9.65 8.1A1.4 1.4 0 1 1 6.85 8.1Z" fill="#ad7208" stroke="none"/>',
  ].join('\n'),
);
// A hexagon, a prompt and two accent bars.
const TWO_ACCENTS = svg(
  '#556070',
  [
    '  <path d="M8 1.5 13.63 4.75v6.5L8 14.5 2.37 11.25v-6.5Z"/>',
    '  <path d="M4.5 5.75 6.75 8 4.5 10.25"/>',
    '  <path fill="#c5645f" stroke="none" d="M7.75 8.5h1.5v2.25h-1.5Z"/>',
    '  <path fill="#5a7eb4" stroke="none" d="M10 5.25h2v5.5h-2Z"/>',
  ].join('\n'),
);
const FIXTURES = { HOSPITAL, CELLS, ACCENTED, TWO_ACCENTS };
const wireOf = (text) => {
  const got = readIcon(text, { own: [] });
  assert.equal(got.ok, true, got.problems?.join(' '));
  return got.icon;
};

/** Two icons are the same when their marks are and each color is within one step of 8 bits. */
function sameIcon(a, b) {
  const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const near = (x, y) => typeof x === 'string' && typeof y === 'string' && rgb(x).every((v, i) => Math.abs(v - rgb(y)[i]) <= 1);
  const accents = (i) => i.accents ?? [];
  return (
    near(a.color, b.color) &&
    accents(a).length === accents(b).length &&
    accents(a).every((c, i) => near(c, accents(b)[i])) &&
    JSON.stringify(a.marks) === JSON.stringify(b.marks)
  );
}

// ── 1. The shared case table ─────────────────────────────────────────────────

const casesPath = process.env.ICON_CASES ? resolve(process.env.ICON_CASES) : join(RUST_ICONS, 'icon_cases.json');
const casesSkip =
  !process.env.ICON_CASES && !existsSync(RUST_ICONS)
    ? 'the app\'s icon reader (crates/biorouter/src/icons/) has not landed in this tree; set ICON_CASES to run a copy of the table'
    : false;

test('the shared case table: the site\'s reader gives the app\'s answer on every case', { skip: casesSkip }, () => {
  assert.ok(existsSync(casesPath), `${casesPath} is missing: the case table both readers run (docs/extensions/package-icons.md)`);
  const cases = JSON.parse(readFileSync(casesPath, 'utf8'));
  assert.ok(Array.isArray(cases), 'the case table is an array of cases');
  assert.ok(cases.length >= 69, `the case table holds ${cases.length} cases; it held 69 when the two readers were tied together`);
  assert.ok(cases.some((c) => c.ok) && cases.some((c) => !c.ok), 'the table holds icons that pass and icons that are refused');
  const wrong = [];
  for (const row of cases) {
    const got = readIcon(row.bytes === undefined ? row.svg : Buffer.from(row.bytes, 'base64'));
    if (row.ok) {
      if (!got.ok) wrong.push(`${row.name}: wanted good, got ${got.problems.join(' | ')}`);
      else if (!sameIcon(got.icon, row.icon)) wrong.push(`${row.name}: drew ${JSON.stringify(got.icon)}, the table has ${JSON.stringify(row.icon)}`);
      // A clean file is stable, and the wire form reads back.
      else if (JSON.stringify(readIcon(got.clean).icon) !== JSON.stringify(got.icon)) wrong.push(`${row.name}: checking the clean file again gives another drawing`);
      else if (!readWireIcon(row.icon).ok) wrong.push(`${row.name}: the table's drawing does not read back as a wire icon`);
    } else if (got.ok) wrong.push(`${row.name}: wanted "${row.problem}", got good`);
    else if (!got.problems.some((p) => p.includes(row.problem))) wrong.push(`${row.name}: wanted "${row.problem}", got ${got.problems.join(' | ')}`);
  }
  assert.deepEqual(wrong, []);
});

// British forms the reader never writes: the product's copy is American
// (ui/desktop/src/test/uiCopySpelling.test.ts). Whole words, in any case. The Rust reader's tests
// hold the same list.
const BRITISH = new Set([
  'colour', 'colours', 'coloured', 'colouring', 'colourful', 'neighbour', 'neighbours', 'neighbouring',
  'grey', 'greyed', 'centre', 'centres', 'centred', 'behaviour', 'favour', 'favourite', 'honour',
  'labour', 'licence', 'defence', 'fibre', 'catalogue', 'dialogue', 'judgement', 'programme',
  'artefact', 'ageing', 'cancelled', 'labelled', 'modelled', 'travelled', 'analyse', 'analysed',
  'normalise', 'normalised', 'organise', 'recognise', 'recognised', 'summarise',
]);
const britishWords = (text) => (text.match(/[A-Za-z]+/g) ?? []).filter((w) => BRITISH.has(w.toLowerCase()));

test('the case table and the site\'s reader use American spelling', { skip: casesSkip }, () => {
  const strings = [];
  const walk = (value) => {
    if (typeof value === 'string') strings.push(value);
    else if (value && typeof value === 'object')
      for (const [key, v] of Object.entries(value)) {
        if (key === 'bytes') continue; // base64, not words
        strings.push(key);
        walk(v);
      }
  };
  walk(JSON.parse(readFileSync(casesPath, 'utf8')));
  const found = strings.flatMap((s) => britishWords(s).map((w) => `icon_cases.json: ${w} in ${JSON.stringify(s)}`));
  readFileSync(join(SCRIPTS, 'lib', 'icon-check.mjs'), 'utf8')
    .split('\n')
    .forEach((line, i) => britishWords(line).forEach((w) => found.push(`lib/icon-check.mjs:${i + 1}: ${w}`)));
  assert.deepEqual(found, []);
});

test('Biorouter\'s own icons are read from the app\'s built-in folder, and a missing folder gives none', (t) => {
  assert.equal(OWN_ICONS, join(RUST_ICONS, 'builtin'));
  assert.deepEqual(ownReferences(join(tmpdir(), 'no-such-folder-for-icon-check')), []);
  const dir = mkdtempSync(join(tmpdir(), 'icon-own-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, 'extensions'), { recursive: true });
  writeFileSync(join(dir, 'extensions', 'hospital.svg'), HOSPITAL);
  const own = ownReferences(dir);
  assert.equal(own.length, 1);
  const copy = readIcon(HOSPITAL, { own });
  assert.equal(copy.ok, false);
  assert.ok(copy.problems.some((p) => /looks like/.test(p)), copy.problems.join(' '));
  assert.equal(readIcon(CELLS, { own }).ok, true);
});

// ── 2. The wire, read back ───────────────────────────────────────────────────

test('every fixture reads, and its wire form reads back as itself', () => {
  for (const [name, text] of Object.entries(FIXTURES)) {
    const icon = wireOf(text);
    const back = readWireIcon(icon, { own: [] });
    assert.equal(back.ok, true, `${name}: ${back.problems?.join(' ')}`);
    assert.deepEqual(back.icon, icon, name);
    for (const m of icon.marks) assert.match(m.d, WIRE_PATH, name);
    assert.match(icon.color, WIRE_COLOR, name);
  }
  assert.deepEqual(wireOf(TWO_ACCENTS).accents.length, 2);
});

/** Wire icons the reader refuses, each with a reason the page's own check can see without the reader. */
function structuralRefusals(icon) {
  const marks = icon.marks;
  return {
    'a color in capitals': { ...icon, color: icon.color.toUpperCase() },
    'a short color': { ...icon, color: '#abc' },
    'a named color': { ...icon, color: 'red' },
    'three accents': { ...icon, accents: ['#ad7208', '#ad7208', '#ad7208'] },
    'an accent in capitals': { ...icon, accents: ['#AD7208'] },
    'no marks': { ...icon, marks: [] },
    'eleven marks': { ...icon, marks: Array.from({ length: LIMITS.shapes + 1 }, () => marks[0]) },
    'a relative path': { ...icon, marks: [{ ...marks[0], d: marks[0].d.replace('L', 'l') }] },
    'a number in exponent form': { ...icon, marks: [{ ...marks[0], d: 'M2 2L1e1 2' }] },
    'markup in a path': { ...icon, marks: [{ ...marks[0], d: 'M2 2"/><script>' }] },
    'a path past 2,000 characters': { ...icon, marks: [{ stroke: 0, d: 'M2 2' + 'L3 3'.repeat(600) }] },
    'a stroke in an accent': { ...icon, marks: [{ ...marks[0], stroke: 1 }] },
    'a fill with no such accent': { ...icon, marks: [{ ...marks[0], fill: 2 }], accents: ['#ad7208'] },
    'a mark with neither stroke nor fill': { ...icon, marks: [{ d: marks[0].d }] },
    'an unknown key in a mark': { ...icon, marks: [{ ...marks[0], href: 'x' }] },
    'an unknown key in the icon': { ...icon, title: 'x' },
    'an array': [icon],
    'a string': JSON.stringify(icon),
  };
}

test('the reader refuses a wire icon that is not exactly its own output', () => {
  const icon = wireOf(ACCENTED);
  for (const [name, value] of Object.entries(structuralRefusals(icon))) assert.equal(readWireIcon(value).ok, false, name);
  // Well formed, and still not the reader's own output: refused by reading it back.
  const moved = { ...icon, marks: icon.marks.map((m, i) => (i === 0 ? { ...m, d: m.d.replace('M4.75 3', 'M4.750 3') } : m)) };
  assert.equal(readWireIcon(moved).ok, false);
  const far = { ...icon, color: '#ff0000' };
  assert.equal(readWireIcon(far).ok, false, 'a color outside the band is not the reader\'s output');
  const offGrid = { ...icon, marks: [{ d: 'M0 0L16 16', stroke: 0 }] };
  assert.equal(readWireIcon(offGrid).ok, false, 'a drawing past the edge');
});

// ── 3. The page's own checks (baam.js) ───────────────────────────────────────

/** baam.js's readIconEntry, run here with the page's isRecord. */
function pageReader() {
  const start = BAAM_JS.indexOf('  function readIconEntry(value) {');
  assert.ok(start !== -1, 'baam.js has readIconEntry');
  const end = BAAM_JS.indexOf('\n  }\n', start);
  const body = BAAM_JS.slice(start, end + 4);
  const regex = (name) => new RegExp(`const ${name} = (/.*/);`).exec(BAAM_JS)?.[1];
  const number = (name) => Number(new RegExp(`const ${name} = (\\d+);`).exec(BAAM_JS)?.[1]);
  // eslint-disable-next-line no-new-func
  return new Function(
    `const ICON_PATH = ${regex('ICON_PATH')}; const ICON_COLOR = ${regex('ICON_COLOR')};` +
      `const ICON_MARKS = ${number('ICON_MARKS')}; const ICON_ACCENTS = ${number('ICON_ACCENTS')};` +
      `const isRecord = x => !!x && typeof x === 'object' && !Array.isArray(x);` +
      `${body}\nreturn readIconEntry;`,
  )();
}

test('the page checks an entry with the reader\'s own two patterns and limits', () => {
  assert.equal(/const ICON_PATH = (\/.*\/);/.exec(BAAM_JS)?.[1], String(WIRE_PATH));
  assert.equal(/const ICON_COLOR = (\/.*\/);/.exec(BAAM_JS)?.[1], String(WIRE_COLOR));
  assert.equal(Number(/const ICON_MARKS = (\d+);/.exec(BAAM_JS)?.[1]), LIMITS.shapes);
  assert.equal(Number(/const ICON_ACCENTS = (\d+);/.exec(BAAM_JS)?.[1]), LIMITS.accents);
  assert.equal(Number(/const ICONS_VERSION = (\d+);/.exec(BAAM_JS)?.[1]), ICONS_VERSION);
  // A literal fetch, so build-pages-artifact.mjs sees that the page needs icons.json.
  assert.match(BAAM_JS, /fetch\('icons\.json'/);
});

test('the page draws every icon the reader writes, and none of the entries it refuses for their form', () => {
  const readIconEntry = pageReader();
  for (const [name, text] of Object.entries(FIXTURES)) {
    const icon = wireOf(text);
    assert.deepEqual(readIconEntry(icon), { accents: [], ...icon }, name);
  }
  for (const [name, value] of Object.entries(structuralRefusals(wireOf(ACCENTED)))) assert.equal(readIconEntry(value), null, name);
});

test('the page builds an icon from nodes, never from text', () => {
  const draw = BAAM_JS.slice(BAAM_JS.indexOf('  function drawIcon('), BAAM_JS.indexOf('  function staticColours('));
  assert.match(draw, /createElementNS\(SVG_NS, 'path'\)/);
  assert.match(draw, /setAttribute\('d', m\.d\)/);
  assert.doesNotMatch(draw, /innerHTML|outerHTML|insertAdjacentHTML/);
  // A rendered card takes its static tile as nodes too.
  const restore = BAAM_JS.slice(BAAM_JS.indexOf('  function restoreTiles('), BAAM_JS.indexOf('  function toggleButton('));
  assert.match(restore, /tile\.replaceWith\(kept\.cloneNode\(true\)\)/);
  assert.doesNotMatch(restore, /innerHTML|outerHTML|insertAdjacentHTML/);
});

/** baam.js's PLAIN_MARKS, evaluated as the page holds them. */
function pagePlainMarks() {
  const m = /\n  const PLAIN_MARKS = (\{\n[\s\S]*?\n  \});\n/.exec(BAAM_JS);
  assert.ok(m, 'baam.js has PLAIN_MARKS');
  // eslint-disable-next-line no-new-func
  return new Function(`return ${m[1]};`)();
}

test('a card\'s picture is its listing\'s own icon or its kind\'s plain mark, never one chosen by its name', () => {
  // One plain mark per kind, the same on the page and in the static tiles write-icons draws.
  assert.deepEqual(pagePlainMarks(), { ...PLAIN_MARKS });
  assert.deepEqual(Object.keys(PLAIN_MARKS).sort(), ['extension', 'skill', 'workflow']);
  for (const [kind, mark] of Object.entries(PLAIN_MARKS)) {
    assert.match(mark, /^<svg class="glyph" viewBox="0 0 16 16">(<(path|rect) [^<>]*\/>)+<\/svg>$/, kind);
    assert.doesNotMatch(mark, /\s(fill|stroke|color|style|class)="[^"]*"[^>]*\/>/, `${kind}: a mark's shapes carry no colour or class`);
  }
  assert.equal(new Set(Object.values(PLAIN_MARKS)).size, 3, 'each kind has its own mark');
  // A rendered extension card starts from the extension mark, whatever its id, name or category.
  const card = BAAM_JS.slice(BAAM_JS.indexOf('  function extCardHtml('), BAAM_JS.indexOf('  function buildExtChips('));
  const tiles = [...card.matchAll(/<div class="icon-tile"[^>]*>(.*?)<\/div>/g)].map((t) => t[1]);
  assert.deepEqual(tiles, ['${PLAIN_MARKS.extension}']);
  // Nothing on the page picks a drawing by an item's id, name, download slug or category
  // (the old GLYPHS by domain, BIO_GLYPHS by slug and BRAND_GLYPHS by id): every tile is
  // drawn from icons.json (drawIcon), copied from its static card (restoreTiles) or left
  // with the mark write-icons wrote.
  for (const name of ['glyphFor', 'bioGlyph', 'GLYPHS', 'BIO_GLYPHS', 'BIO_KIND', 'BRAND_GLYPHS', 'GLYPH_DEFAULT']) {
    assert.doesNotMatch(BAAM_JS, new RegExp(`\\b${name}\\b`), `baam.js still has ${name}`);
  }
  assert.doesNotMatch(BAAM_JS, /PLAIN_MARKS\[(?!['"](extension|skill|workflow)['"]\])/, 'a plain mark is chosen by kind only');
  assert.doesNotMatch(BAAM_JS, /tile\.innerHTML|\.icon-tile[^\n]*innerHTML/, 'no tile is written as text');
  // The tile's look does not follow a listing's id or privacy either.
  const css = readFileSync(join(LANDING, 'baam.css'), 'utf8');
  assert.doesNotMatch(css, /\[data-(privacy|registry-id|tags|org)[^\]]*\][^{]*\.icon-tile/, 'baam.css styles a tile by a listing attribute');
  assert.doesNotMatch(css, /\.icon-tile\s+\.gptr-/);
  // Nor does the site keep colors for one listing's old drawing.
  const siteCss = readFileSync(join(LANDING, 'site.css'), 'utf8');
  assert.ok(!/--gptr-/.test(siteCss), 'site.css still defines colors for the old gptr drawing');
});

// ── 4. write-icons.mjs ───────────────────────────────────────────────────────

/** A copy of the site holding what write-icons reads: registry.json and baam.html. */
function site(t) {
  const dir = mkdtempSync(join(tmpdir(), 'write-icons-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  cpSync(join(LANDING, 'registry.json'), join(dir, 'registry.json'));
  cpSync(join(LANDING, 'baam.html'), join(dir, 'baam.html'));
  const put = (kind, id, text) => {
    mkdirSync(join(dir, 'catalog', 'icons', kind), { recursive: true });
    writeFileSync(join(dir, 'catalog', 'icons', kind, `${id}.svg`), text);
  };
  const read = (name) => readFileSync(join(dir, name), 'utf8');
  return { dir, put, read };
}
const REGISTRY = JSON.parse(readFileSync(join(LANDING, 'registry.json'), 'utf8'));
const HTML = readFileSync(join(LANDING, 'baam.html'), 'utf8');
const [EXT, SKILL] = [REGISTRY.extensions.find((e) => e.id === 'cdw') ?? REGISTRY.extensions[0], REGISTRY.skills.find((s) => s.id === 'single-cell') ?? REGISTRY.skills[0]];
const WORKFLOW = pageCards(HTML).find((c) => c.kind === 'workflow')?.id;

test('the page\'s cards are found with the ids the registry and the app use', () => {
  const cards = pageCards(HTML);
  const keys = new Set(cards.map((c) => c.key));
  for (const e of REGISTRY.extensions) assert.ok(keys.has(`extension:${e.id}`), `extension:${e.id} has no card`);
  for (const s of REGISTRY.skills) assert.ok(keys.has(`skill:${s.id}`), `skill:${s.id} has no card`);
  assert.equal(WORKFLOW, 'ehr-diabetes-dashboard');
  assert.ok(cards.every((c) => c.tile), 'every card has an icon tile');
});

test('with an empty mirror, write-icons writes an empty icons.json and draws no listing an icon of its own', (t) => {
  const s = site(t);
  const res = run({ landing: s.dir, own: [] });
  assert.equal(res.code, 0, res.lines.join('\n'));
  assert.equal(s.read('icons.json'), serializeIcons({}));
  assert.deepEqual(JSON.parse(s.read('icons.json')), { version: ICONS_VERSION, source: ICONS_SOURCE, icons: {} });
  // The committed page carries the drawings of the real mirror, so each of those tiles is plain again.
  const page = s.read('baam.html');
  assert.equal(page, fillTiles(HTML, {}).html);
  assert.ok(!page.includes('data-pi='), 'a tile kept a drawing its listing no longer has');
  assert.equal(run({ landing: s.dir, own: [], check: true }).code, 0);
});

test('write-icons writes icons.json and the static tiles, then --check passes and a second run changes nothing', (t) => {
  const s = site(t);
  s.put('extension', EXT.id, HOSPITAL);
  s.put('skill', SKILL.id, CELLS);
  s.put('workflow', WORKFLOW, TWO_ACCENTS);
  const check = run({ landing: s.dir, own: [], check: true });
  assert.equal(check.code, 1);
  assert.ok(check.lines.some((l) => /icons\.json is missing/.test(l)));
  assert.ok(check.lines.some((l) => /tiles in landing\/baam\.html are stale/.test(l)));

  const first = run({ landing: s.dir, own: [] });
  assert.equal(first.code, 0, first.lines.join('\n'));
  // A featured skill has two cards, and both are drawn.
  const keys = [`extension:${EXT.id}`, `skill:${SKILL.id}`, `workflow:${WORKFLOW}`];
  const tiles = pageCards(HTML).filter((c) => keys.includes(c.key)).length;
  assert.equal(first.lines.at(-1), `write-icons: wrote 3 of ${REGISTRY.skills.length + REGISTRY.extensions.length + 1} listings have an icon of their own; ${tiles} static tiles drawn`);
  const file = JSON.parse(s.read('icons.json'));
  assert.deepEqual(Object.keys(file), ['version', 'source', 'icons']);
  assert.deepEqual(Object.keys(file.icons), [`extension:${EXT.id}`, `skill:${SKILL.id}`, `workflow:${WORKFLOW}`]);
  for (const icon of Object.values(file.icons)) assert.equal(readWireIcon(icon).ok, true);
  assert.deepEqual(file.icons[`workflow:${WORKFLOW}`], wireOf(TWO_ACCENTS));
  // One entry a line.
  assert.equal(s.read('icons.json').split('\n').filter((l) => l.startsWith('    "')).length, 3);

  const html = s.read('baam.html');
  const drawn = pageCards(html).filter((c) => c.tile.open.includes('data-pi='));
  assert.deepEqual([...new Set(drawn.map((c) => c.key))].sort(), keys);
  assert.equal(drawn.length, tiles);
  const wf = drawn.find((c) => c.kind === 'workflow');
  assert.match(wf.tile.open, /data-pi="#[0-9a-f]{6}" data-pi-accents="#[0-9a-f]{6} #[0-9a-f]{6}"/);
  assert.match(html.slice(wf.tile.start, wf.tile.end), /<path class="pi-f1 pi-n" d="M7\.75 8\.5L9\.25 8\.5/);
  // Nothing but the three tiles changed.
  assert.equal(pageCards(html).length, pageCards(HTML).length);
  assert.equal(html.replace(/<div class="icon-tile[^>]*>[\s\S]*?<\/div>/g, ''), HTML.replace(/<div class="icon-tile[^>]*>[\s\S]*?<\/div>/g, ''));

  assert.equal(run({ landing: s.dir, own: [], check: true }).code, 0);
  const second = run({ landing: s.dir, own: [] });
  assert.match(second.lines.at(-1), /^write-icons: unchanged, /);
  assert.equal(s.read('baam.html'), html);

  // A changed icon makes both files stale.
  s.put('skill', SKILL.id, ACCENTED);
  const stale = run({ landing: s.dir, own: [], check: true });
  assert.equal(stale.code, 1);
  assert.ok(stale.lines.some((l) => /icons\.json is stale/.test(l)));
});

test('a static tile is plain markup from the checked numbers, with its colors as data attributes', () => {
  const icon = wireOf(TWO_ACCENTS);
  const markup = tileMarkup('<div class="icon-tile pi">', icon);
  assert.equal(
    markup,
    '<div class="icon-tile" aria-hidden="true" data-pi="' + icon.color + '" data-pi-accents="' + icon.accents.join(' ') + '"><svg viewBox="0 0 16 16">' +
      icon.marks.map((m) => `<path${m.fill === undefined ? '' : ` class="pi-f${m.fill}${m.stroke === undefined ? ' pi-n' : ''}"`} d="${m.d}"/>`).join('') +
      '</svg></div>',
  );
  // No color is written as an attribute the look rules forbid.
  assert.doesNotMatch(markup, /\s(fill|stroke|color|style)=/);
});

test('a tile whose listing loses its icon goes back to its kind\'s plain mark', (t) => {
  const s = site(t);
  s.put('skill', SKILL.id, CELLS);
  assert.equal(run({ landing: s.dir, own: [] }).code, 0);
  rmSync(join(s.dir, 'catalog', 'icons', 'skill', `${SKILL.id}.svg`));
  const res = run({ landing: s.dir, own: [] });
  assert.equal(res.code, 0);
  assert.ok(res.lines.some((l) => l.includes(`skill:${SKILL.id} has no icon in the mirror any more`)));
  const before = pageCards(HTML).filter((c) => c.key === `skill:${SKILL.id}`);
  const after = pageCards(s.read('baam.html')).filter((c) => c.key === `skill:${SKILL.id}`);
  assert.equal(after.length, before.length);
  after.forEach((card, i) => {
    const cls = /class="([^"]*)"/.exec(before[i].tile.open)[1];
    assert.equal(s.read('baam.html').slice(card.tile.start, card.tile.end), `<div class="${cls}" aria-hidden="true">${PLAIN_MARKS.skill}</div>`);
  });
  assert.deepEqual(JSON.parse(s.read('icons.json')).icons, {});
  // Every other card lost its icon on the first run (the copy's mirror held only one): each tile
  // holds the plain mark of its card's kind, the same for every card of that kind.
  const page = s.read('baam.html');
  const cards = pageCards(page);
  for (const kind of ['extension', 'skill', 'workflow']) assert.ok(cards.some((c) => c.kind === kind), `the page has a ${kind} card`);
  for (const card of cards) assert.equal(card.tile.inner, PLAIN_MARKS[card.kind], card.key);
});

test('write-icons fails, and writes nothing, on a refused, unlisted, misnamed or linked file', (t) => {
  const cases = {
    refused: (s) => s.put('skill', SKILL.id, CELLS.replace('viewBox="0 0 16 16"', 'viewBox="0 0 24 24"')),
    unlisted: (s) => s.put('skill', 'no-such-skill-listed', CELLS),
    misnamed: (s) => {
      mkdirSync(join(s.dir, 'catalog', 'icons', 'skill'), { recursive: true });
      writeFileSync(join(s.dir, 'catalog', 'icons', 'skill', `${SKILL.id}.SVG`), CELLS);
    },
    'another kind': (s) => s.put('bundle', 'x', CELLS),
    linked: (s) => {
      mkdirSync(join(s.dir, 'catalog', 'icons', 'skill'), { recursive: true });
      writeFileSync(join(s.dir, 'elsewhere.svg'), CELLS);
      symlinkSync(join(s.dir, 'elsewhere.svg'), join(s.dir, 'catalog', 'icons', 'skill', `${SKILL.id}.svg`));
    },
    'a copy of Biorouter\'s own icon': (s) => s.put('extension', EXT.id, HOSPITAL),
  };
  const own = [reference('the icon of Fixture', wireOf(HOSPITAL).marks.flatMap((m) => partsOf(m.d)), 0.035, 'extension:fixture')];
  for (const [name, make] of Object.entries(cases)) {
    const s = site(t);
    s.put('extension', EXT.id === 'gptr' ? 'cdw' : 'gptr', ACCENTED); // a good file beside it
    make(s);
    const res = run({ landing: s.dir, own });
    assert.equal(res.code, 1, `${name}: ${res.lines.join('\n')}`);
    assert.ok(res.lines.some((l) => l.startsWith('FAIL')), name);
    assert.match(res.lines.at(-1), /nothing written$/, name);
    assert.ok(!existsSync(join(s.dir, 'icons.json')), name);
    assert.equal(s.read('baam.html'), HTML, name);
  }
});

test('write-icons warns when two listings share a drawing or are near twins, and still writes', (t) => {
  const s = site(t);
  const [a, b] = REGISTRY.skills.map((r) => r.id).filter((id) => id !== SKILL.id);
  s.put('skill', a, CELLS);
  s.put('skill', b, CELLS.replace('#2a7d75', '#3a62a3'));
  s.put('skill', SKILL.id, CELLS.replace('A3 3 0 1 1 8 5.5A3 3 0 1 1 2 5.5Z', 'A3 3 0 1 1 8.05 5.5A3 3 0 1 1 2 5.5Z'));
  const res = run({ landing: s.dir, own: [] });
  assert.equal(res.code, 0, res.lines.join('\n'));
  const [first, second] = [a, b].sort();
  assert.ok(res.lines.some((l) => l === `warning: skill:${first} and skill:${second} share one drawing`), res.lines.join('\n'));
  assert.ok(res.lines.some((l) => /^warning: .* are near twins/.test(l)), res.lines.join('\n'));
});

test('icons.json holds at most the app\'s 600 entries', (t) => {
  const s = site(t);
  const registry = JSON.parse(s.read('registry.json'));
  const extra = Array.from({ length: MAX_ENTRIES + 1 }, (_, i) => ({ ...registry.skills[0], id: `many-${String(i).padStart(3, '0')}` }));
  writeFileSync(join(s.dir, 'registry.json'), JSON.stringify({ ...registry, skills: [...registry.skills, ...extra] }));
  for (const row of extra) s.put('skill', row.id, CELLS);
  const out = build({ landing: s.dir, own: [] });
  assert.ok(out.problems.some((p) => p === `the mirror holds ${MAX_ENTRIES + 1} icons; the app takes at most ${MAX_ENTRIES}`), out.problems.join('\n'));
});

test('fillTiles refuses a card without a tile or a tile holding a <div>', () => {
  const noTile = '<div class="skill-card"><a class="skill-dl-btn" href="https://x/skill-a/a.zip">x</a></div>';
  assert.ok(fillTiles(noTile, {}).problems.some((p) => /has no icon tile/.test(p)));
  const nested = '<div class="skill-card"><div class="icon-tile"><div></div></div><a class="skill-dl-btn" href="https://x/skill-a/a.zip">x</a></div>';
  assert.ok(fillTiles(nested, {}).problems.some((p) => /holds a <div>/.test(p)));
});

test('the write-icons command line: --check, --landing, --own, and a stray argument', (t) => {
  const s = site(t);
  s.put('skill', SKILL.id, CELLS);
  const cli = (...args) => spawnSync(process.execPath, [join(SCRIPTS, 'write-icons.mjs'), ...args], { encoding: 'utf8' });
  const own = join(s.dir, 'own');
  mkdirSync(own);
  assert.equal(cli('--check', '--landing', s.dir, '--own', own).status, 1);
  const wrote = cli('--landing', s.dir, '--own', own);
  assert.equal(wrote.status, 0, wrote.stderr);
  assert.match(wrote.stdout, /write-icons: wrote 1 of/);
  assert.equal(cli('--check', '--landing', s.dir, '--own', own).status, 0);
  assert.equal(cli('--frobnicate').status, 2);
});

// ── 5. sync-icons.mjs ────────────────────────────────────────────────────────

/** A copy of the site holding what sync-icons reads: the catalogs, baam.html and the workflow file. */
function syncSite(t) {
  const s = site(t);
  mkdirSync(join(s.dir, 'catalog'), { recursive: true });
  for (const name of ['skills.json', 'extensions.json']) cpSync(join(LANDING, 'catalog', name), join(s.dir, 'catalog', name));
  const wf = iconSources(LANDING).find((x) => x.kind === 'workflow');
  mkdirSync(dirname(join(s.dir, wf.file.slice(LANDING.length + 1))), { recursive: true });
  cpSync(wf.file, join(s.dir, wf.file.slice(LANDING.length + 1)));
  return { ...s, workflowFile: join(s.dir, wf.file.slice(LANDING.length + 1)) };
}
const SKILLS_DOC = JSON.parse(readFileSync(join(LANDING, 'catalog', 'skills.json'), 'utf8'));
/** The commit skills.json was synced from: where every skill's icon is read. */
const SKILLS_COMMIT = SKILLS_DOC.source_commit;
const SKILLS = SKILLS_DOC.items.filter((r) => r.status === 'active');
const EXTENSIONS = JSON.parse(readFileSync(join(LANDING, 'catalog', 'extensions.json'), 'utf8')).items.filter((r) => r.status === 'active');
const skillUrl = (row) => skillIconUrl(row, SKILLS_COMMIT);

test('sync-icons reads each listed item\'s icon at its released version', () => {
  const sources = iconSources(LANDING);
  assert.equal(sources.length, SKILLS.length + EXTENSIONS.length + 1);
  assert.match(SKILLS_COMMIT, /^[0-9a-f]{40}$/);
  // A skill's icon is read at the commit skills.json was synced from, never at its skill-<id> tag,
  // which a republish leaves on an older commit.
  const alignment = SKILLS.find((r) => r.id === 'alignment');
  const at = `https://raw.githubusercontent.com/BaranziniLab/biorouter-skills/${SKILLS_COMMIT}/${alignment.path}/icon.svg`;
  assert.equal(skillIconUrl(alignment, SKILLS_COMMIT), at);
  assert.equal(sources.find((x) => x.key === 'skill:alignment').url, at);
  const prefix = `https://raw.githubusercontent.com/BaranziniLab/biorouter-skills/${SKILLS_COMMIT}/`;
  for (const s of sources.filter((x) => x.kind === 'skill')) assert.ok(s.url?.startsWith(prefix), `${s.key}: ${s.url ?? s.why}`);
  assert.equal(skillIconUrl({ release: { tag: 'skill-x' }, path: '../x' }, SKILLS_COMMIT), null);
  assert.equal(skillIconUrl({ release: {}, path: 'x' }, SKILLS_COMMIT), null);
  // A missing or malformed commit gives no address.
  const malformed = [undefined, null, '', 'HEAD', 'main', 'skill-alignment', SKILLS_COMMIT.slice(0, 39), `${SKILLS_COMMIT}0`, ` ${SKILLS_COMMIT}`, `${SKILLS_COMMIT.slice(0, 39)}g`, 'A'.repeat(40), `${SKILLS_COMMIT.slice(0, 20)}/../${SKILLS_COMMIT.slice(0, 16)}`];
  for (const commit of malformed) assert.equal(skillIconUrl(alignment, commit), null, JSON.stringify(commit));
  for (const s of sources.filter((x) => x.url)) {
    assert.ok(s.url.startsWith('https://raw.githubusercontent.com/'), s.key);
    assert.doesNotMatch(s.url, /\/HEAD\//, s.key);
  }
  assert.ok(sources.find((x) => x.key === 'extension:gptr').url.endsWith('/mcp-bridge/icon.svg'));
  const wf = sources.find((x) => x.kind === 'workflow');
  assert.equal(wf.key, 'workflow:ehr-diabetes-dashboard');
  assert.ok(wf.file.startsWith(join(LANDING, 'assets')), wf.file);
});

test('sync-icons writes what passes, keeps what fails, removes what is gone, and never writes a refused file', async (t) => {
  const s = syncSite(t);
  const [good, bad, gone, broken] = SKILLS.map((r) => r.id);
  const ext = EXTENSIONS[0];
  // The mirror before: a file whose package has no icon any more, one that will fail, and one no longer listed.
  s.put('skill', gone, CELLS);
  s.put('skill', broken, CELLS);
  s.put('skill', 'retired-long-ago', CELLS);
  // The workflow's YAML carries this icon, in place of the site's own (its last key).
  const plain = readFileSync(s.workflowFile, 'utf8').split('\nicon: |\n')[0].trimEnd();
  writeFileSync(s.workflowFile, `${plain}\nicon: |\n${TWO_ACCENTS.trimEnd().split('\n').map((l) => `  ${l}`).join('\n')}\n`);
  const served = {
    [skillUrl(SKILLS[0])]: () => new Response(CELLS),
    [skillUrl(SKILLS[1])]: () => new Response(CELLS.replace('viewBox="0 0 16 16"', 'viewBox="0 0 24 24"')),
    [skillUrl(SKILLS[3])]: () => {
      throw new Error('connection reset');
    },
  };
  const { extensionIconUrl } = await import('./check-catalog.mjs');
  served[extensionIconUrl(ext)] = () => new Response(ACCENTED);
  const seen = [];
  const fetchImpl = async (url) => {
    seen.push(String(url));
    return served[String(url)] ? served[String(url)]() : new Response('', { status: 404 });
  };
  const dry = await syncIcons({ landing: s.dir, fetchImpl, own: [], dryRun: true });
  assert.equal(dry.code, 1);
  assert.ok(existsSync(join(s.dir, 'catalog', 'icons', 'skill', `${gone}.svg`)), 'a dry run changes nothing');
  assert.ok(!existsSync(join(s.dir, 'catalog', 'icons', 'skill', `${good}.svg`)));

  seen.length = 0;
  const res = await syncIcons({ landing: s.dir, fetchImpl, own: [] });
  assert.equal(res.code, 1, 'a refused or unreadable icon fails the run');
  const mirror = (kind, id) => join(s.dir, 'catalog', 'icons', kind, `${id}.svg`);
  assert.equal(readFileSync(mirror('skill', good), 'utf8'), CELLS);
  assert.equal(readFileSync(mirror('extension', ext.id), 'utf8'), ACCENTED);
  assert.equal(readFileSync(mirror('workflow', 'ehr-diabetes-dashboard'), 'utf8'), TWO_ACCENTS);
  assert.ok(!existsSync(mirror('skill', bad)), 'a refused icon is never written');
  assert.ok(!existsSync(mirror('skill', gone)), 'an item whose package has no icon loses its mirror file');
  assert.equal(readFileSync(mirror('skill', broken), 'utf8'), CELLS, 'an unreadable source leaves the mirror\'s copy');
  assert.ok(!existsSync(mirror('skill', 'retired-long-ago')), 'an item no longer listed loses its mirror file');
  assert.ok(res.lines.some((l) => l.startsWith(`FAIL skill:${bad}: `) && l.includes('does not pass the icon check')));
  assert.ok(res.lines.some((l) => l.startsWith(`FAIL skill:${broken}: `) && l.includes('the mirror keeps its copy')));
  assert.ok(res.lines.some((l) => l === 'remove skill:retired-long-ago: no longer listed'));
  assert.equal(seen.length, SKILLS.length + EXTENSIONS.length, 'one request an item, the workflow read from the site');
  assert.ok(seen.every((u) => u.startsWith('https://')));

  // --only reads only the items named, and refuses a name that is not listed.
  const only = [];
  const one = await syncIcons({ landing: s.dir, fetchImpl: async (url) => (only.push(String(url)), new Response(CELLS)), own: [], only: new Set([`skill:${good}`, 'skill:not-listed']) });
  assert.deepEqual(only, [skillUrl(SKILLS[0])]);
  assert.equal(one.code, 1);
  assert.ok(one.lines.some((l) => l.startsWith('FAIL skill:not-listed is not a listed item')));
});

test('sync-icons reads no skill and removes no skill\'s mirror file when skills.json has no usable source_commit', async (t) => {
  for (const commit of [undefined, '', 'skill-code-review', SKILLS_COMMIT.slice(0, 8), 'A'.repeat(40)]) {
    const label = JSON.stringify(commit ?? 'no source_commit');
    const s = syncSite(t);
    const file = join(s.dir, 'catalog', 'skills.json');
    const doc = JSON.parse(readFileSync(file, 'utf8'));
    if (commit === undefined) delete doc.source_commit;
    else doc.source_commit = commit;
    writeFileSync(file, `${JSON.stringify(doc, null, 2)}\n`);
    const kept = SKILLS.slice(0, 3).map((r) => r.id);
    for (const id of kept) s.put('skill', id, CELLS);
    const seen = [];
    // Every address answers 404, which would remove a mirror file whose source was read.
    const fetchImpl = async (url) => (seen.push(String(url)), new Response('', { status: 404 }));
    const res = await syncIcons({ landing: s.dir, fetchImpl, own: [] });
    assert.equal(res.code, 1, `${label}: ${res.lines.join('\n')}`);
    assert.deepEqual(seen.filter((u) => u.includes('/biorouter-skills/')), [], `${label}: no skill is read`);
    assert.deepEqual(res.changes.filter((c) => c.key.startsWith('skill:')), [], label);
    for (const id of kept) {
      assert.equal(readFileSync(join(s.dir, 'catalog', 'icons', 'skill', `${id}.svg`), 'utf8'), CELLS, `${label}: skill:${id} keeps its mirror file`);
      assert.ok(res.lines.includes(`FAIL skill:${id}: catalog/skills.json has no source_commit of 40 lowercase hex characters; the mirror keeps its copy`), label);
    }
  }
});

test('a pinned addition\'s icon is read at the commit its row was copied from', (t) => {
  const s = syncSite(t);
  const [row, other] = SKILLS;
  const commit = 'b'.repeat(40);
  assert.notEqual(commit, SKILLS_COMMIT);
  writeFileSync(
    join(s.dir, 'catalog', 'app-skill-addition.json'),
    JSON.stringify({ format: 2, additions: [{ id: row.id, commit, version: row.version, sha256: row.release.sha256 }] }),
  );
  const sources = iconSources(s.dir);
  const at = (sha, r) => `https://raw.githubusercontent.com/BaranziniLab/biorouter-skills/${sha}/${r.path}/icon.svg`;
  assert.equal(sources.find((x) => x.key === `skill:${row.id}`).url, at(commit, row));
  assert.equal(sources.find((x) => x.key === `skill:${other.id}`).url, at(SKILLS_COMMIT, other));
});

test('sync-icons and write-icons together: the mirror they leave writes and checks', async (t) => {
  const s = syncSite(t);
  const fetchImpl = async (url) => (String(url) === skillUrl(SKILLS[0]) ? new Response(CELLS) : new Response('', { status: 404 }));
  const res = await syncIcons({ landing: s.dir, fetchImpl, own: [] });
  assert.equal(res.code, 0, res.lines.join('\n'));
  assert.equal(res.lines.at(-1), 'then run: node landing/scripts/write-icons.mjs');
  assert.equal(run({ landing: s.dir, own: [] }).code, 0);
  assert.equal(run({ landing: s.dir, own: [], check: true }).code, 0);
  // The workflow's icon is the `icon: |` block of the site's own file, read with no fetch.
  assert.deepEqual(Object.keys(JSON.parse(s.read('icons.json')).icons), [`skill:${SKILLS[0].id}`, 'workflow:ehr-diabetes-dashboard']);
});
