#!/usr/bin/env node
// Writes the marketplace's icons from the mirror of each listing's own icon.svg.
//
//   node landing/scripts/write-icons.mjs            write landing/icons.json and the static tiles in baam.html
//   node landing/scripts/write-icons.mjs --check    change nothing; fail when either is stale
//        [--landing <folder>]                       another copy of the site (tests)
//        [--own <folder>]                           Biorouter's own icons, a copy of which is refused
//                                                   (default crates/biorouter/src/icons/builtin)
//
// The mirror is landing/catalog/icons/<kind>/<id>.svg, kind skill, extension or workflow: one file per
// listed item, equal to the icon.svg in its package at the released version. sync-icons.mjs fetches it
// and a person commits it. This script reads only the mirror, registry.json (which skills and extensions
// are listed) and baam.html (the listed workflow and the cards); it fetches nothing.
//
// Every mirrored file is read with lib/icon-check.mjs, the website's copy of the app's icon reader. A
// file it refuses, a file no listing names, a link or anything that is not a plain .svg file fails the
// run: nothing the reader would refuse is ever published.
//
// landing/icons.json, which build-pages-artifact.mjs publishes at https://biorouter.ucsf.edu/icons.json
// and the app reads as its market map (live, last good on disk, then the copy compiled into it):
//
//   {
//     "version": 1,
//     "source": "https://biorouter.ucsf.edu/baam",
//     "icons": {
//       "<kind>:<id>": { "color": "#rrggbb", "accents"?: ["#rrggbb"], "marks": [{ "d", "stroke"?: 0, "fill"?: 0 | 1 | 2 }] },
//       ...
//     }
//   }
//
// keyed "skill:<registry id>", "extension:<registry id>" and "workflow:<id>", sorted, one entry a line.
// Each entry is the reader's own output and passes readWireIcon; the file holds at most 600 entries and
// 1 MB, the limits the app's market map holds it to.
//
// The static tiles: each card in baam.html whose listing has an icon gets it as plain <path d> markup
// from the checked numbers, with its colours as data-pi and data-pi-accents, which baam.js turns into
// the tile's colour mixes (baam.css). A tile this script drew whose listing no longer has an icon goes
// back to its kind's plain mark (PLAIN_MARKS), never a picture chosen by its name. Every other tile is
// left as it is.
//
// It warns, and does not fail, when two listings' drawings are near twins (outlines under .03 apart).
// No dependencies.

import { existsSync, lstatSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { alike, partsOf, readIcon, readPlain, readWireIcon, reference, ownReferences } from './lib/icon-check.mjs';

export const LANDING = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const ICON_KINDS = Object.freeze(['extension', 'skill', 'workflow']);
export const MIRROR = 'catalog/icons';
export const ICONS_FILE = 'icons.json';
export const ICONS_VERSION = 1;
export const ICONS_SOURCE = 'https://biorouter.ucsf.edu/baam';
/** What the app's market map takes at most. */
export const MAX_ENTRIES = 600;
export const MAX_BYTES = 1024 * 1024;
/** Two drawings nearer than this (lib/icon-check.mjs's `unlike`) are near twins. */
export const TWIN = 0.03;
/** What a mirrored file may be named, before `.svg`: a registry id. */
const ID = /^[a-z0-9][a-z0-9._-]{0,127}$/;
/**
 * Each kind's plain mark, for a tile whose listing has no icon: the app's (PLAIN in
 * ui/desktop/src/components/icons/PackageIcon.tsx, the Puzzle, Skill and Pipeline of ENTITY_ICONS)
 * at two thirds of their 24 unit size. baam.js draws the same strings (its PLAIN_MARKS).
 */
export const PLAIN_MARKS = Object.freeze({
  extension: '<svg class="glyph" viewBox="0 0 16 16"><path d="M10.26 2.927a.667 .667 0 0 0 1.12-.316 1.667 1.667 0 1 1 2.009 2.01 .667 .667 0 0 0-.316 1.12l1.122 1.121a1.609 1.609 0 0 1 0 2.276L13.073 10.26a.667 .667 0 0 1-1.12-.316 1.667 1.667 0 1 0-2.009 2.01 .667 .667 0 0 1 .316 1.12l-1.122 1.121a1.609 1.609 0 0 1-2.276 0L5.74 13.073a.667 .667 0 0 0-1.12 .316 1.667 1.667 0 1 1-2.009-2.01 .667 .667 0 0 0 .316-1.12l-1.122-1.121a1.609 1.609 0 0 1 0-2.276L2.927 5.74a.667 .667 0 0 1 1.12 .316 1.667 1.667 0 1 0 2.009-2.01 .667 .667 0 0 1-.316-1.12l1.122-1.121a1.609 1.609 0 0 1 2.276 0z"/></svg>',
  skill: '<svg class="glyph" viewBox="0 0 16 16"><rect x="2.333" y="2.333" width="11.333" height="11.333" rx="2.667"/><path d="M8.5 4.667 6 8.333h4L7.5 11.333"/></svg>',
  workflow: '<svg class="glyph" viewBox="0 0 16 16"><rect x="1.5" y="1.5" width="5" height="5" rx="1.167"/><rect x="9.5" y="1.5" width="5" height="5" rx="1.167"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.167"/><path d="M6.5 4h3M12 6.5v3"/></svg>',
});

// ── The page ─────────────────────────────────────────────────────────────────

const CARD = /<div class="(ext-card|skill-card|wf-card)(?:\s[^"]*)?"[^>]*>/g;
const TILE = /<div class="icon-tile(?:\s[^"]*)?"[^>]*>/;
const KIND_OF_CARD = { 'ext-card': 'extension', 'skill-card': 'skill', 'wf-card': 'workflow' };

const attr = (tag, name) => {
  const m = new RegExp(`\\s${name}="([^"]*)"`).exec(tag);
  return m ? m[1] : null;
};
const fileOf = (href) => String(href ?? '').split('?')[0].split('/').pop();
const slugOf = (href) => fileOf(href).replace(/\.(brxt|zip)$/i, '');
/** The first <a ...> tag in `html` whose class list holds `cls`. */
const anchor = (html, cls) => {
  for (const m of html.matchAll(/<a\s[^>]*>/g)) if ((attr(m[0], 'class') ?? '').split(/\s+/).includes(cls)) return m[0];
  return null;
};

/**
 * Every card on the page and its tile, in page order: { kind, id, key, tile: { start, end, open, inner } }.
 * The id is the one baam.js reads (extIdOf, skillIdOf and the workflow's download name): an extension's
 * data-registry-id, else its .brxt file name; a skill's .zip file name; a workflow's download name.
 */
export function pageCards(html) {
  const starts = [...html.matchAll(CARD)];
  return starts.map((m, i) => {
    const kind = KIND_OF_CARD[m[1]];
    const end = i + 1 < starts.length ? starts[i + 1].index : html.length;
    const block = html.slice(m.index, end);
    let id = '';
    if (kind === 'extension') {
      id = (attr(m[0], 'data-registry-id') ?? '').trim();
      if (!id) id = slugOf(attr(anchor(block, 'brxt-chip') ?? '', 'href'));
    } else if (kind === 'skill') {
      id = slugOf(attr(anchor(block, 'skill-dl-btn') ?? '', 'href'));
    } else {
      const name = fileOf(attr(anchor(block, 'skill-dl-btn') ?? '', 'download'));
      id = /\.ya?ml$/i.test(name) ? name.replace(/\.ya?ml$/i, '') : '';
    }
    const open = TILE.exec(block);
    let tile = null;
    if (open) {
      const from = open.index + open[0].length;
      const close = block.indexOf('</div>', from);
      if (close !== -1) tile = { start: m.index + open.index, end: m.index + close + '</div>'.length, open: open[0], inner: block.slice(from, close) };
    }
    return { kind, id, key: id ? `${kind}:${id}` : '', tile, at: m.index };
  });
}

/** Which workflows the page lists, by id. */
export const pageWorkflows = (html) => pageCards(html).filter((c) => c.kind === 'workflow' && c.id).map((c) => c.id);

const classes = (open) => (attr(open, 'class') ?? '').split(/\s+/).filter((c) => c && c !== 'pi');

/** The tile write-icons draws for an icon: plain markup, colours as data attributes for baam.js. */
export function tileMarkup(open, icon) {
  const paths = icon.marks.map((m) => {
    const cls = [...(m.fill === undefined ? [] : [`pi-f${m.fill}`]), ...(m.stroke === undefined ? ['pi-n'] : [])];
    return `<path${cls.length ? ` class="${cls.join(' ')}"` : ''} d="${m.d}"/>`;
  });
  const accents = icon.accents?.length ? ` data-pi-accents="${icon.accents.join(' ')}"` : '';
  return `<div class="${classes(open).join(' ')}" aria-hidden="true" data-pi="${icon.color}"${accents}><svg viewBox="0 0 16 16">${paths.join('')}</svg></div>`;
}

/** A tile write-icons drew before carries data-pi. */
const drawnHere = (open) => attr(open, 'data-pi') !== null;

/**
 * The page with every listed icon drawn into its cards' tiles. `icons` is { "<kind>:<id>": icon }.
 * Returns { html, drawn, restored, problems }.
 */
export function fillTiles(html, icons) {
  const problems = [];
  let out = '';
  let at = 0;
  let drawn = 0;
  const restored = [];
  for (const card of pageCards(html)) {
    if (!card.tile) {
      problems.push(`baam.html: a ${card.kind} card${card.id ? ` (${card.key})` : ''} has no icon tile`);
      continue;
    }
    if (card.tile.inner.includes('<div')) {
      problems.push(`baam.html: the icon tile of ${card.key || `a ${card.kind} card`} holds a <div>; a tile holds one <svg>`);
      continue;
    }
    const icon = card.key && Object.hasOwn(icons, card.key) ? icons[card.key] : null;
    let next = null;
    if (icon) {
      next = tileMarkup(card.tile.open, icon);
      drawn++;
    } else if (drawnHere(card.tile.open)) {
      next = `<div class="${classes(card.tile.open).join(' ')}" aria-hidden="true">${PLAIN_MARKS[card.kind]}</div>`;
      restored.push(card.key || card.kind);
    }
    if (next === null) continue;
    out += html.slice(at, card.tile.start) + next;
    at = card.tile.end;
  }
  return { html: out + html.slice(at), drawn, restored: [...new Set(restored)], problems };
}

// ── The mirror ───────────────────────────────────────────────────────────────

/** Which items are listed, by kind: the registry's skills and extensions, the page's workflows. */
export function listedIds(landing) {
  const registry = JSON.parse(readFileSync(join(landing, 'registry.json'), 'utf8'));
  const ids = (rows) => new Set((Array.isArray(rows) ? rows : []).map((r) => r?.id).filter((id) => typeof id === 'string' && id));
  return {
    skill: ids(registry.skills),
    extension: ids(registry.extensions),
    workflow: new Set(pageWorkflows(readFileSync(join(landing, 'baam.html'), 'utf8'))),
  };
}

/** Plain-text name of a mirror path, relative to landing/. */
const rel = (...parts) => [MIRROR, ...parts].join('/');

/**
 * Reads and checks every mirrored file. Returns { icons: { key: icon }, problems, notes }, where a
 * problem fails the run and a note does not.
 */
export function readMirror(landing, { own = ownReferences(), listed = listedIds(landing) } = {}) {
  const root = join(landing, MIRROR);
  const icons = {};
  const problems = [];
  const notes = [];
  if (!existsSync(root)) return { icons, problems, notes };
  const entries = (path) => readdirSync(path, { withFileTypes: true }).filter((e) => !e.name.startsWith('.')).sort((a, b) => (a.name < b.name ? -1 : 1));
  for (const kindEntry of entries(root)) {
    const kind = kindEntry.name;
    if (!kindEntry.isDirectory() || lstatSync(join(root, kind)).isSymbolicLink() || !ICON_KINDS.includes(kind)) {
      problems.push(`${rel(kind)} is not one of the mirror's folders (${ICON_KINDS.join(', ')})`);
      continue;
    }
    for (const entry of entries(join(root, kind))) {
      const name = entry.name;
      const id = name.endsWith('.svg') ? name.slice(0, -4) : null;
      if (!id || !ID.test(id)) {
        problems.push(`${rel(kind, name)} is not named <id>.svg`);
        continue;
      }
      if (!listed[kind].has(id)) {
        problems.push(`${rel(kind, name)} names no listed ${kind}; remove it, or list the ${kind} first`);
        continue;
      }
      const got = readPlain(join(root, kind, name));
      if (!got.bytes) {
        problems.push(`${rel(kind, name)} ${got.why}`);
        continue;
      }
      const result = readIcon(got.bytes, { own });
      if (!result.ok) {
        problems.push(`${rel(kind, name)} is refused: ${result.problems.join(' ')}`);
        continue;
      }
      const wire = readWireIcon(result.icon, { own });
      if (!wire.ok) {
        problems.push(`${rel(kind, name)}: the reader's own output does not read back (${wire.problems.join(' ')}); this is a bug in lib/icon-check.mjs`);
        continue;
      }
      icons[`${kind}:${id}`] = result.icon;
      for (const note of result.notes) notes.push(`${kind}:${id}: ${note}`);
    }
  }
  return { icons, problems, notes };
}

/** Pairs of listings whose drawings are the same, or near twins. */
export function twins(icons, near = TWIN) {
  const keys = Object.keys(icons).sort();
  const shapes = keys.map((key) => {
    const ref = reference(key, icons[key].marks.flatMap((m) => partsOf(m.d)), near);
    const shape = ref.shape;
    shape.grid = ref.grid;
    return shape;
  });
  const drawing = (key) => icons[key].marks.map((m) => `${m.d}|${m.stroke ?? ''}|${m.fill ?? ''}`).sort().join('\n');
  const out = [];
  for (let i = 0; i < keys.length; i++) {
    for (let j = i + 1; j < keys.length; j++) {
      if (drawing(keys[i]) === drawing(keys[j])) out.push(`${keys[i]} and ${keys[j]} share one drawing`);
      else if (alike(shapes[i], shapes[j], near)) out.push(`${keys[i]} and ${keys[j]} are near twins: give one the detail that tells them apart`);
    }
  }
  return out;
}

// ── icons.json ───────────────────────────────────────────────────────────────

/** The file's text: sorted keys, one entry a line, so a changed icon is one changed line. */
export function serializeIcons(icons) {
  const keys = Object.keys(icons).sort();
  const lines = keys.map((key, i) => `    ${JSON.stringify(key)}: ${JSON.stringify(icons[key])}${i + 1 < keys.length ? ',' : ''}`);
  return [
    '{',
    `  "version": ${ICONS_VERSION},`,
    `  "source": ${JSON.stringify(ICONS_SOURCE)},`,
    ...(keys.length ? ['  "icons": {', ...lines, '  }'] : ['  "icons": {}']),
    '}',
    '',
  ].join('\n');
}

/**
 * What the files should hold. Returns { iconsText, html, problems, notes, warnings, drawn, restored, count }.
 */
export function build({ landing = LANDING, own } = {}) {
  const ownRefs = own ?? ownReferences();
  const listed = listedIds(landing);
  const mirror = readMirror(landing, { own: ownRefs, listed });
  const problems = [...mirror.problems];
  const count = Object.keys(mirror.icons).length;
  if (count > MAX_ENTRIES) problems.push(`the mirror holds ${count} icons; the app takes at most ${MAX_ENTRIES}`);
  const iconsText = serializeIcons(mirror.icons);
  if (Buffer.byteLength(iconsText) > MAX_BYTES) problems.push(`icons.json would be ${Buffer.byteLength(iconsText)} bytes; the app takes at most ${MAX_BYTES}`);
  // The file as the app and the page parse it: every entry must still be the reader's own output.
  for (const [key, icon] of Object.entries(JSON.parse(iconsText).icons)) {
    if (!readWireIcon(icon, { own: ownRefs }).ok) problems.push(`icons.json: ${key} does not read back as an icon`);
  }
  const page = fillTiles(readFileSync(join(landing, 'baam.html'), 'utf8'), mirror.icons);
  problems.push(...page.problems);
  const listedCount = Object.values(listed).reduce((n, s) => n + s.size, 0);
  return {
    iconsText,
    html: page.html,
    problems,
    notes: mirror.notes,
    warnings: twins(mirror.icons),
    drawn: page.drawn,
    restored: page.restored,
    count,
    listed: listedCount,
  };
}

/** Runs it: writes (or, with `check`, compares) the two files. Returns { code, lines }. */
export function run({ landing = LANDING, check = false, own } = {}) {
  const lines = [];
  const out = build({ landing, own });
  for (const w of out.warnings) lines.push(`warning: ${w}`);
  for (const n of out.notes) lines.push(`note: ${n}`);
  if (out.problems.length) {
    for (const p of out.problems) lines.push(`FAIL ${p}`);
    lines.push(`write-icons: ${out.problems.length} problem(s); nothing written`);
    return { code: 1, lines };
  }
  const iconsPath = join(landing, ICONS_FILE);
  const htmlPath = join(landing, 'baam.html');
  const iconsNow = existsSync(iconsPath) ? readFileSync(iconsPath, 'utf8') : null;
  const htmlNow = readFileSync(htmlPath, 'utf8');
  const stale = [];
  if (iconsNow !== out.iconsText) stale.push(iconsNow === null ? `landing/${ICONS_FILE} is missing` : `landing/${ICONS_FILE} is stale`);
  if (htmlNow !== out.html) stale.push('the icon tiles in landing/baam.html are stale');
  for (const key of out.restored) lines.push(`note: ${key} has no icon in the mirror any more; its tile shows the plain mark`);
  const summary = `${out.count} of ${out.listed} listings have an icon of their own; ${out.drawn} static tiles drawn`;
  if (check) {
    if (stale.length) {
      for (const s of stale) lines.push(`FAIL ${s}: run node landing/scripts/write-icons.mjs`);
      return { code: 1, lines };
    }
    lines.push(`write-icons: ok, ${summary}`);
    return { code: 0, lines };
  }
  if (iconsNow !== out.iconsText) writeFileSync(iconsPath, out.iconsText);
  if (htmlNow !== out.html) writeFileSync(htmlPath, out.html);
  lines.push(`write-icons: ${stale.length ? 'wrote' : 'unchanged,'} ${summary}`);
  return { code: 0, lines };
}

function main(argv) {
  const value = (flag) => (argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : undefined);
  const known = new Set(['--check', '--landing', '--own']);
  const stray = argv.filter((a, i) => !known.has(a) && !['--landing', '--own'].includes(argv[i - 1]));
  if (stray.length || argv.includes('--help')) {
    console.error('usage: node landing/scripts/write-icons.mjs [--check] [--landing <folder>] [--own <folder>]');
    return 2;
  }
  const landing = value('--landing') ? resolve(value('--landing')) : LANDING;
  const own = value('--own') ? ownReferences(resolve(value('--own'))) : undefined;
  const { code, lines } = run({ landing, check: argv.includes('--check'), own });
  for (const line of lines) (line.startsWith('FAIL') ? console.error : console.log)(line);
  return code;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exitCode = main(process.argv.slice(2));
