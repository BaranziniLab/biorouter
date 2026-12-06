#!/usr/bin/env node
// The harness decoupling census (Brief G of the platform guardrail audit).
//
// Biorouter's harness (the four crates below) is meant to stay generic: no
// code, compiled table, prompt or test in it should name a particular skill,
// extension, connector or vendor. Specifics live as data in landing/catalog/.
// This check reads the names from that data, never from a list written here,
// and reports every place one of them appears as a whole word in harness
// source. The hits that exist today are recorded in a baseline file, which may
// only shrink: a hit the baseline does not hold fails, and a baseline entry
// with fewer hits than it records (a stale entry) fails too, so a fixed hit has
// to leave the baseline in the same change that fixes it.
//
// Usage:
//   node scripts/check-harness-decoupling.mjs [--root <path>] [--baseline <path>]
//                                             [--write-baseline] [--list-names]
//
//   --root <path>       repository to read (default: the repository holding
//                       this script). Catalog, source and the default baseline
//                       are all read under it.
//   --baseline <path>   baseline file (default: <root>/scripts/
//                       harness-decoupling-baseline.json). A missing baseline
//                       is an empty one.
//   --write-baseline    write every hit found to the baseline and exit 0. The
//                       diff of the baseline is what a reviewer reads: growth
//                       is printed on stderr and needs a reason in review.
//   --list-names        print the names read from the catalog, with where each
//                       came from, and exit.
//
// Exit status: 0 clean, 1 a hit outside the baseline or a stale entry, 2 a
// usage or read error.
//
// Where the names come from (a missing catalog file contributes nothing):
//   landing/catalog/extensions.json  each item's id, manifest_name,
//       display_name, aliases, renamed_locally_to and bundled skill names
//   landing/catalog/skills.json      each item's id, display_name, aliases
//       and component names (the members of a bundle)
//   landing/catalog/credentials.json each row's id and used_by; each token
//       command program; and the anchor of every store glob and of every
//       program given as a path: its first literal segment that is not a home
//       base folder and that no other row shares. The home base folders
//       (`.config`, `.local`, `Library`, `AppData` and the others in
//       BASE_FOLDERS) are never names, whatever the number of rows that use
//       one; the segments inside a tool's own folder (`credentials`,
//       `auth.json`) are not names either, nor are flag names. A name read
//       from a credentials row that is the id of a row marked
//       `id_is_ordinary_word` is not read (see "Ordinary words" below). See
//       anchorSegments below.
//
// How a name matches. Source is split into words at every character that is
// not a letter or a digit and at camelCase boundaries (`EXAMPLEAgent` is
// EXAMPLE and Agent). A name matches a run of whole words joined by nothing,
// `_`, `-`, `.` or one space, compared by letters and digits in lower case, so
// the name `example-mcp` matches `example_mcp`, `ExampleMcp`, `EXAMPLE_MCP`
// and "Example MCP", and `example` matches `ExampleClient` but not
// `examples`. At one place the longest name wins, so with the names `example`
// and `exampleagent` in the catalog, `EXAMPLEAgent` counts once, as
// `exampleagent`. All the names in this file are invented, and it spells no
// ordinary word a credentials row marks (that word is read from the catalog).
// Which spellings count depends on the name:
//
//   * Extension and credential names (proper names of connectors, tools and
//     services): any case and any of the joins above.
//   * Short names: an extension or credential name with fewer than five
//     letters and digits matches only in its exact catalog spelling, with no
//     letter or digit on either side: `exq` matches `exq` and `exq__run` but
//     not `EXQ` or `exqTools`, so an abbreviation does not match inside
//     ordinary identifiers.
//   * Skill names (every name only skills.json carries: ids, display names,
//     aliases and bundle members): skills are named by their subject, and the
//     harness uses the same words for its own features (a skill can share its
//     one-word name with a Biorouter module). So a skill name matches only in
//     an exact catalog spelling, case included, with no letter, digit, `_` or
//     `-` on either side (`"example-topic"`, "Example Topic"); and a skill
//     name the catalog writes as one word (`examplewidgets`, `Examplewidgets`)
//     only as a whole quoted string (`"examplewidgets"`, `'examplewidgets'`),
//     which is how code names a skill, never in prose or as a Rust
//     identifier. Measured on main on 2026-12-04, matching skill names in any
//     case put 3,473 hits in the baseline, about a quarter of them three common
//     English words that are also skill names; this rule leaves 2,382, nearly
//     all of them code and tests that name a real item.
//   * Names with fewer than three letters and digits are not read at all.
//
// A name that both a skill and an extension or credential row carry follows
// the extension rule. Every rule above is about spelling; none drops a name
// the catalog carries. Hits on ordinary words that remain (an extension id
// that is also an English word) stay in the baseline as recorded exceptions.
//
// Ordinary words. One narrow exception to that, for credentials.json only: a
// row may carry `"id_is_ordinary_word": true`, which says its id is an
// ordinary English word the harness also uses for its own features. That word
// is the catalog's to spell, never this file's: the census reads it from the
// mark, and a credentials row's id, used_by entry, program or store anchor
// that is the word (by comparison key) is not read as a name, because nearly
// every hit on it is the harness's own word. Measured on 2026-12-05, the one
// marked word made 199 hits in 21 files: 193 in 19 files were the harness's
// own use of the word (a dialog, a panel place, a compound with it), and 6
// were in the secret guard's test data. A store whose anchor is such a word has
// no anchor (the segments after it are the tool's own layout, so they are not
// read either). The cost is that the census cannot see that word in harness
// code; an extension or skill that carries the same word still makes it a
// name, under the rules above. A row gains the mark only with its measured hits
// in review, and only when its id is an ordinary English word the harness
// itself uses; a name that is only a product's name never carries it. The
// source check (landing/scripts/lib/declarations.mjs) accepts only `true`, and
// the build never copies the mark into landing/declarations.json.
//
// Allowed paths (never reported):
//   crates/biorouter/src/privacy/registry_private.rs   generated from the catalog
//   crates/biorouter/src/config/extension_renames.json the rename table is data
//   crates/biorouter/src/agents/skill_package/legacy_trees.json
//       a closed table of release digests by skill id, written by
//       scripts/write-skill-legacy-trees.py from the skills repository's history
//   any non-Rust file under a builtin_skills/ folder   built-in skill content
// landing/** is outside the scanned crates already. Binary files (a NUL byte
// in the first 8 KiB) are not read.
//
// Safety: the script only reads files, plus the baseline it writes on
// --write-baseline. It follows no symbolic link inside --root: a catalog file,
// a crate folder or the default baseline reached through a link is an error,
// and a link met while walking the crates is skipped and counted. It runs no
// code from the tree it reads.

import { lstatSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const CATALOG_FILES = {
  extensions: 'landing/catalog/extensions.json',
  skills: 'landing/catalog/skills.json',
  credentials: 'landing/catalog/credentials.json',
};

export const SCOPE = [
  'crates/biorouter/src',
  'crates/biorouter-mcp/src',
  'crates/biorouter-server/src',
  'crates/biorouter-cli/src',
];

export const DEFAULT_BASELINE = 'scripts/harness-decoupling-baseline.json';

const ALLOWED_FILES = new Map([
  ['crates/biorouter/src/privacy/registry_private.rs', 'generated from the catalog'],
  ['crates/biorouter/src/config/extension_renames.json', 'the rename table is data'],
  ['crates/biorouter/src/agents/skill_package/legacy_trees.json', 'the table of releases from before the marker is data'],
]);

/** Why a path is never reported, or null when it is scanned. */
export function allowedReason(rel) {
  if (ALLOWED_FILES.has(rel)) return ALLOWED_FILES.get(rel);
  const segments = rel.split('/');
  if (segments.slice(0, -1).includes('builtin_skills') && !rel.endsWith('.rs')) {
    return 'built-in skill content';
  }
  return null;
}

const SHORT_LEN = 5;
const MIN_LEN = 3;

/** The comparison key of a name or a run of source words. */
export function keyOf(text) {
  return text.toLowerCase().replace(/[^a-z0-9]/g, '');
}

class UsageError extends Error {}

function lstatOrNull(abs) {
  try {
    return lstatSync(abs);
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ENOTDIR') return null;
    throw error;
  }
}

/**
 * lstat `rel` under `root`, refusing a symbolic link at any step of the way so
 * that nothing is read from outside the root. Null when the path is absent.
 */
function lstatInside(root, rel) {
  let stat = null;
  let here = root;
  for (const part of rel.split('/')) {
    here = path.join(here, part);
    stat = lstatOrNull(here);
    if (!stat) return null;
    if (stat.isSymbolicLink()) throw new UsageError(`${rel} goes through the symbolic link ${path.relative(root, here)}; refusing to follow it`);
  }
  return stat;
}

/**
 * Read a JSON file that must be a regular file, or null when it is absent.
 * With `root`, `rel` is checked for links all the way down from the root.
 */
function readJsonFile(abs, label, root = null, rel = null) {
  const stat = root ? lstatInside(root, rel) : lstatOrNull(abs);
  if (!stat) return null;
  if (stat.isSymbolicLink()) throw new UsageError(`${label} is a symbolic link; refusing to follow it`);
  if (!stat.isFile()) throw new UsageError(`${label} is not a regular file`);
  try {
    return JSON.parse(readFileSync(abs, 'utf8'));
  } catch (error) {
    throw new UsageError(`${label} is not valid JSON: ${error.message}`);
  }
}

const arrayOf = (value) => (Array.isArray(value) ? value : []);
const GLOB_CHARS = /[*?[\]{}]/;

/**
 * The home base folders, by comparison key: folders the operating systems
 * define under a home folder, inside which each tool keeps its own folder
 * (`**\/.config/exampletool/...`, `**\/Library/Application Support/exampletool/...`,
 * `**\/AppData/Roaming/exampletool/...`). The XDG folders (`.config`, `.cache`,
 * `.local` and its `share`, `state` and `bin`), macOS's `Library` and its
 * `Application Support`, `Caches` and `Preferences`, and Windows's `AppData`
 * and its `Roaming` and `Local`. None is ever a store's anchor, whatever the
 * number of rows that use it. These are operating system folder names, not
 * catalog names.
 *
 * Every shared folder of the declarations floor (`shared_folders` in
 * landing/scripts/lib/declarations-cases.json) is here, which a test holds:
 * a folder the floor treats as shared by many tools is never one tool's name.
 * This set holds more, `bin` and `Caches`, because it answers another
 * question. The floor asks whether a store glob's anchor is specific enough to
 * declare; the census asks which segment names the tool, and it reads the
 * paths of programs too (`**\/.local/bin/exampletool`), where `bin` sits before
 * the tool's own name, and caches under macOS's `Library/Caches`.
 */
export const BASE_FOLDERS = new Set(
  [
    '.config',
    '.cache',
    '.local',
    'share',
    'state',
    'bin',
    'Library',
    'Application Support',
    'Caches',
    'Preferences',
    'AppData',
    'Roaming',
    'Local',
  ].map((folder) => keyOf(folder))
);

/** The source-only key that marks a credentials row's id as an ordinary word. */
export const ORDINARY_WORD_MARK = 'id_is_ordinary_word';

/**
 * The ordinary words of the credentials rows, by comparison key: the id of
 * every row marked `id_is_ordinary_word: true` (see "Ordinary words" in the
 * header). Any other value marks nothing here; the source check refuses it.
 */
export function ordinaryWordsOf(rows) {
  return new Set(
    arrayOf(rows)
      .filter((row) => row?.[ORDINARY_WORD_MARK] === true && typeof row.id === 'string')
      .map((row) => keyOf(row.id))
      .filter((key) => key.length > 0)
  );
}

/** A glob or path segment without leading dots or a final file extension. */
function plainSegment(segment) {
  let s = segment.replace(/^\.+/, '');
  const ext = s.match(/^(.+?)\.[A-Za-z0-9]{1,8}$/);
  if (ext) s = ext[1];
  return s;
}

function literalSegments(glob) {
  return glob
    .split('/')
    .filter((s) => s && s !== '~' && s !== '.' && s !== '..' && !GLOB_CHARS.test(s))
    .map(plainSegment)
    .filter((s) => keyOf(s).length > 0);
}

/**
 * The anchor of each store glob and path program: the first literal segment
 * that is not a home base folder and that no other row shares. A store glob
 * names a tool's own folder or file (`**\/.exampletool/...`,
 * `**\/.config/exampletool/...`); the segments after it are that tool's internal
 * layout (`credentials`, `state`, `auth.json`) and the segments before it are
 * base folders such as `.config`. A segment in BASE_FOLDERS is never the
 * anchor, even when one row alone uses it; a segment that two or more rows use
 * is a base folder or a common file name too, not a name, so the anchor is the
 * first segment that is neither.
 */
export function anchorSegments(rows) {
  const globsOf = (row) => [
    ...arrayOf(row.stores).filter((s) => typeof s === 'string'),
    ...arrayOf(row.token_commands)
      .flatMap((command) => arrayOf(command?.programs))
      .filter((p) => typeof p === 'string' && p.includes('/')),
  ];
  const rowsUsing = new Map();
  rows.forEach((row, index) => {
    for (const glob of globsOf(row)) {
      for (const segment of literalSegments(glob)) {
        const key = keyOf(segment);
        if (!rowsUsing.has(key)) rowsUsing.set(key, new Set());
        rowsUsing.get(key).add(index);
      }
    }
  });
  return rows.map((row) =>
    globsOf(row).flatMap((glob) => {
      const anchor = literalSegments(glob).find(
        (segment) => !BASE_FOLDERS.has(keyOf(segment)) && rowsUsing.get(keyOf(segment)).size < 2
      );
      return anchor ? [{ glob, anchor }] : [];
    })
  );
}

/**
 * Every name the catalog carries, keyed by its comparison key. Each entry
 * records its spellings, where each came from, and which catalog files carry
 * it (`kinds`: extensions, skills, credentials).
 */
export function catalogNames(root) {
  const names = new Map();
  const ignored = [];
  const ordinary = [];
  const files = {};
  const add = (spelling, origin, kind) => {
    if (typeof spelling !== 'string') return;
    const text = spelling.trim();
    const key = keyOf(text);
    if (!key) return;
    if (key.length < MIN_LEN) {
      ignored.push({ spelling: text, origin });
      return;
    }
    if (!names.has(key)) names.set(key, { key, spellings: new Map(), kinds: new Set() });
    const entry = names.get(key);
    entry.kinds.add(kind);
    if (!entry.spellings.has(text)) entry.spellings.set(text, origin);
  };

  for (const [kind, rel] of Object.entries(CATALOG_FILES)) {
    const data = readJsonFile(path.join(root, rel), rel, root, rel);
    files[rel] = data !== null;
    if (data === null) continue;
    if (kind === 'credentials') {
      const rows = arrayOf(data.rows);
      const anchors = anchorSegments(rows);
      // An ordinary word read from a credentials row is not a name (see
      // "Ordinary words" in the header); it is listed by --list-names.
      const ordinaryWords = ordinaryWordsOf(rows);
      const addCredential = (spelling, origin) => {
        if (typeof spelling === 'string' && ordinaryWords.has(keyOf(spelling))) {
          ordinary.push({ spelling: spelling.trim(), origin });
          return;
        }
        add(spelling, origin, kind);
      };
      rows.forEach((row, i) => {
        const at = `${rel} rows[${i}]`;
        addCredential(row?.id, `${at}.id`);
        arrayOf(row?.used_by).forEach((id) => addCredential(id, `${at}.used_by`));
        arrayOf(row?.token_commands).forEach((command, c) => {
          arrayOf(command?.programs).forEach((program) => {
            if (typeof program === 'string' && !program.includes('/') && !GLOB_CHARS.test(program)) {
              addCredential(program, `${at}.token_commands[${c}].programs`);
            }
          });
        });
        for (const { glob, anchor } of anchors[i]) addCredential(anchor, `${at} anchor of ${glob}`);
      });
      continue;
    }
    arrayOf(data.items).forEach((item, i) => {
      const at = `${rel} items[${i}]`;
      add(item?.id, `${at}.id`, kind);
      add(item?.display_name, `${at}.display_name`, kind);
      add(item?.manifest_name, `${at}.manifest_name`, kind);
      add(item?.renamed_locally_to, `${at}.renamed_locally_to`, kind);
      arrayOf(item?.aliases).forEach((alias) => add(alias, `${at}.aliases`, kind));
      arrayOf(item?.bundled_skills).forEach((skill) => add(skill?.name, `${at}.bundled_skills`, kind));
      if (item?.components && typeof item.components === 'object' && !Array.isArray(item.components)) {
        for (const [id, component] of Object.entries(item.components)) {
          add(id, `${at}.components`, kind);
          add(component?.name, `${at}.components`, kind);
        }
      }
    });
  }
  return { names, ignored, ordinary, files };
}

/** True for a spelling that is one word: no separator and no capital inside. */
const oneWord = (spelling) => /^[A-Za-z0-9][a-z0-9]*$/.test(spelling);

/**
 * How a name may be written in source (see "How a name matches" above).
 * Returns `{ rule, forms }`. `forms` is null for a name that matches by its
 * key alone; otherwise it maps the letters-to-letters core of each exact
 * spelling (`Example (Tool` for "Example (Tool)") to the ways that core may
 * stand: the text that must surround it and how it must be bounded.
 */
export function matchRule(entry) {
  const proper = entry.kinds.has('extensions') || entry.kinds.has('credentials');
  if (proper && entry.key.length >= SHORT_LEN) return { rule: 'any case', forms: null };
  const forms = new Map();
  const add = (spelling, how) => {
    const [, prefix, core, suffix] = spelling.match(/^([^A-Za-z0-9]*)([\s\S]*?)([^A-Za-z0-9]*)$/);
    if (!forms.has(core)) forms.set(core, []);
    forms.get(core).push({ prefix, suffix, how });
  };
  if (proper) {
    for (const spelling of entry.spellings.keys()) add(spelling, 'alnum');
    return { rule: 'short', forms };
  }
  const hows = new Set();
  for (const spelling of entry.spellings.keys()) {
    const how = oneWord(spelling) ? 'quoted' : 'word';
    hows.add(how);
    add(spelling, how);
  }
  return { rule: hows.size === 2 ? 'skill' : hows.has('quoted') ? 'skill, quoted' : 'skill, exact', forms };
}

/** How one spelling of a name is matched, for --list-names. */
export function spellingRule(entry, spelling) {
  const { rule, forms } = matchRule(entry);
  if (!forms) return rule;
  return entry.key.length < SHORT_LEN && rule === 'short' ? 'short' : oneWord(spelling) ? 'skill, quoted' : 'skill, exact';
}

/** Compile the names into a matcher over source lines. */
export function compileMatcher(names) {
  const byKey = new Map();
  let maxLen = 0;
  for (const entry of names.values()) {
    byKey.set(entry.key, { key: entry.key, forms: matchRule(entry).forms });
    maxLen = Math.max(maxLen, entry.key.length);
  }
  return { byKey, maxLen };
}

const WORD = /[A-Za-z0-9]+/g;
const CONNECTORS = new Set(['', '_', '-', '.', ' ']);

/** Split a line into words: alphanumeric runs, then camelCase parts. */
function wordsOf(line) {
  const words = [];
  for (const match of line.matchAll(WORD)) {
    const run = match[0];
    const base = match.index;
    // Lower or digit to upper, and the last capital of a capital run before a
    // lower-case letter, start a new part: `EXAMPLEAgent` is EXAMPLE|Agent.
    const cuts = [0];
    for (let i = 1; i < run.length; i++) {
      const prev = run[i - 1];
      const here = run[i];
      const next = run[i + 1] ?? '';
      const upper = (c) => c >= 'A' && c <= 'Z';
      const lower = (c) => c >= 'a' && c <= 'z';
      const digit = (c) => c >= '0' && c <= '9';
      if (upper(here) && (lower(prev) || digit(prev) || (upper(prev) && lower(next)))) cuts.push(i);
    }
    cuts.push(run.length);
    for (let c = 0; c + 1 < cuts.length; c++) {
      words.push({ start: base + cuts[c], end: base + cuts[c + 1] });
    }
  }
  return words;
}

const isAlnum = (c) => c !== undefined && /[A-Za-z0-9]/.test(c);
const isNamePart = (c) => c !== undefined && /[A-Za-z0-9_-]/.test(c);
const QUOTES = new Set(['"', "'", '`']);

/**
 * The span of an exact spelling whose core is at [start, end), or null when
 * the text around it or its boundaries are not what its rule asks.
 */
function exactSpan(line, start, end, variants) {
  for (const { prefix, suffix, how } of variants) {
    const from = start - prefix.length;
    const to = end + suffix.length;
    if (from < 0 || line.slice(from, start) !== prefix || line.slice(end, to) !== suffix) continue;
    const before = line[from - 1];
    const after = line[to];
    const ok =
      how === 'alnum'
        ? !isAlnum(before) && !isAlnum(after)
        : how === 'word'
          ? !isNamePart(before) && !isNamePart(after)
          : QUOTES.has(before) && after === before;
    if (ok) return { start: from, end: to };
  }
  return null;
}

/** Every catalog name in one line, longest first at each place. */
export function hitsInLine(line, matcher) {
  const words = wordsOf(line);
  const hits = [];
  let i = 0;
  while (i < words.length) {
    let best = null;
    let concat = '';
    // Whether every gap so far is a join; a name matched by its key needs
    // that, while an exact spelling carries its own gaps ("A&B Example").
    let joined = true;
    for (let j = i; j < words.length; j++) {
      if (j > i && !CONNECTORS.has(line.slice(words[j - 1].end, words[j].start))) joined = false;
      concat += line.slice(words[j].start, words[j].end).toLowerCase();
      if (concat.length > matcher.maxLen) break;
      const name = matcher.byKey.get(concat);
      if (!name) continue;
      let span = { start: words[i].start, end: words[j].end };
      if (name.forms) {
        const variants = name.forms.get(line.slice(span.start, span.end));
        span = variants ? exactSpan(line, span.start, span.end, variants) : null;
        if (!span) continue;
      } else if (!joined) {
        continue;
      }
      best = { key: name.key, ...span, next: j + 1 };
    }
    if (best) {
      hits.push({ key: best.key, column: best.start + 1, text: line.slice(best.start, best.end) });
      i = best.next;
    } else {
      i += 1;
    }
  }
  return hits;
}

function looksBinary(buffer) {
  return buffer.subarray(0, 8192).includes(0);
}

/** Every regular file under the scanned crates, as root-relative posix paths. */
export function scopeFiles(root) {
  const files = [];
  const skipped = { symlinks: [], missing: [] };
  const walk = (rel) => {
    const abs = path.join(root, rel);
    const stat = lstatOrNull(abs);
    if (!stat) return;
    if (stat.isSymbolicLink()) {
      skipped.symlinks.push(rel);
      return;
    }
    if (stat.isDirectory()) {
      for (const entry of readdirSync(abs).sort()) walk(`${rel}/${entry}`);
    } else if (stat.isFile()) {
      files.push(rel);
    }
  };
  for (const dir of SCOPE) {
    const stat = lstatInside(root, dir);
    if (!stat) {
      skipped.missing.push(dir);
      continue;
    }
    if (!stat.isDirectory()) throw new UsageError(`${dir} is not a folder`);
    walk(dir);
  }
  return { files, skipped };
}

/** Scan the tree under `root`. */
export function census(root) {
  const { names, ignored, files: catalogs } = catalogNames(root);
  const matcher = compileMatcher(names);
  const { files, skipped } = scopeFiles(root);
  const hits = [];
  const allowed = [];
  const binary = [];
  for (const rel of files) {
    const reason = allowedReason(rel);
    if (reason) {
      allowed.push({ file: rel, reason });
      continue;
    }
    if (names.size === 0) continue;
    const buffer = readFileSync(path.join(root, rel));
    if (looksBinary(buffer)) {
      binary.push(rel);
      continue;
    }
    const lines = buffer.toString('utf8').split('\n');
    lines.forEach((line, index) => {
      for (const hit of hitsInLine(line, matcher)) hits.push({ file: rel, line: index + 1, ...hit });
    });
  }
  return { names, ignored, catalogs, hits, allowed, binary, skipped, filesScanned: files.length };
}

/** Hits counted per file and name, sorted, as the baseline stores them. */
export function countHits(hits) {
  const counts = new Map();
  for (const hit of hits) {
    const id = `${hit.file}\u0000${hit.key}`;
    counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return [...counts.entries()]
    .map(([id, count]) => {
      const [file, name] = id.split('\u0000');
      return { file, name, count };
    })
    .sort((a, b) => (a.file === b.file ? a.name.localeCompare(b.name) : a.file < b.file ? -1 : 1));
}

/** Read a baseline file; with `root`, `rel` is checked for links from the root down. */
export function readBaseline(abs, root = null, rel = null) {
  const data = readJsonFile(abs, rel ?? abs, root, rel);
  if (data === null) return { exists: false, entries: [] };
  if (!Array.isArray(data.hits)) throw new UsageError(`${abs} has no "hits" array`);
  const seen = new Set();
  const entries = data.hits.map((entry, i) => {
    const ok =
      entry &&
      typeof entry.file === 'string' &&
      typeof entry.name === 'string' &&
      Number.isInteger(entry.count) &&
      entry.count > 0;
    if (!ok) throw new UsageError(`${abs} hits[${i}] needs a file, a name and a positive whole count`);
    const id = `${entry.file}\u0000${entry.name}`;
    if (seen.has(id)) throw new UsageError(`${abs} lists ${entry.file} ${entry.name} twice`);
    seen.add(id);
    return { file: entry.file, name: entry.name, count: entry.count };
  });
  return { exists: true, entries };
}

/**
 * Compare found hits with the baseline. `added` holds hits beyond what the
 * baseline allows for their file and name; `stale` holds baseline entries
 * that record more hits than exist now.
 */
export function compare(hits, baselineEntries) {
  const found = new Map(countHits(hits).map((e) => [`${e.file}\u0000${e.name}`, e.count]));
  const allowed = new Map(baselineEntries.map((e) => [`${e.file}\u0000${e.name}`, e.count]));
  const added = [];
  const byId = new Map();
  for (const hit of hits) {
    const id = `${hit.file}\u0000${hit.key}`;
    if (!byId.has(id)) byId.set(id, []);
    byId.get(id).push(hit);
  }
  for (const [id, list] of byId) {
    const limit = allowed.get(id) ?? 0;
    if (list.length > limit) added.push({ limit, found: list.length, hits: list });
  }
  const stale = baselineEntries
    .filter((e) => (found.get(`${e.file}\u0000${e.name}`) ?? 0) < e.count)
    .map((e) => ({ ...e, found: found.get(`${e.file}\u0000${e.name}`) ?? 0 }));
  return { added, stale };
}

export function baselineDocument(hits) {
  return {
    format: 1,
    description:
      'Recorded exceptions to the harness decoupling census (scripts/check-harness-decoupling.mjs): ' +
      'each entry is a source file in the four harness crates, a catalog name by its comparison key ' +
      '(letters and digits, lower case) and how many times it appears there today. This file may only ' +
      'shrink: a hit it does not hold fails the check, and an entry that records more hits than exist ' +
      '(a stale entry) fails too. ' +
      'Regenerate with --write-baseline and explain any growth in review.',
    hits: countHits(hits),
  };
}

function parseArgs(argv, here) {
  const options = { root: path.resolve(here, '..'), baseline: null, write: false, listNames: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--root' || arg === '--baseline') {
      const value = argv[++i];
      if (!value) throw new UsageError(`${arg} needs a path`);
      options[arg === '--root' ? 'root' : 'baseline'] = path.resolve(value);
    } else if (arg === '--write-baseline') {
      options.write = true;
    } else if (arg === '--list-names') {
      options.listNames = true;
    } else if (arg === '--help' || arg === '-h') {
      options.help = true;
    } else {
      throw new UsageError(`unknown argument ${arg}`);
    }
  }
  return options;
}

export function main(argv, here, out = console.log, err = console.error) {
  let options;
  try {
    options = parseArgs(argv, here);
    if (options.help) {
      out('usage: node scripts/check-harness-decoupling.mjs [--root <path>] [--baseline <path>] [--write-baseline] [--list-names]');
      return 0;
    }
    try {
      options.root = realpathSync(options.root);
    } catch {
      throw new UsageError(`--root ${options.root} does not exist`);
    }
    if (!lstatSync(options.root).isDirectory()) throw new UsageError(`--root ${options.root} is not a folder`);
    // The default baseline lives in the tree and is checked for links like
    // every other file there; an explicit --baseline is the caller's choice.
    const baselineArgs = options.baseline
      ? [options.baseline]
      : [path.join(options.root, DEFAULT_BASELINE), options.root, DEFAULT_BASELINE];
    options.baseline ??= baselineArgs[0];

    if (options.listNames) {
      const { names, ignored, ordinary, files } = catalogNames(options.root);
      for (const [rel, present] of Object.entries(files)) out(`# ${rel}: ${present ? 'read' : 'absent'}`);
      for (const entry of [...names.values()].sort((a, b) => a.key.localeCompare(b.key))) {
        for (const [spelling, origin] of entry.spellings) {
          out(`${entry.key}\t${spellingRule(entry, spelling)}\t${spelling}\t${origin}`);
        }
      }
      for (const { spelling, origin } of ignored) out(`(ignored, under ${MIN_LEN} letters)\t${spelling}\t${origin}`);
      for (const { spelling, origin } of ordinary) out(`(ordinary word, not a name)\t${spelling}\t${origin}`);
      return 0;
    }

    const result = census(options.root);
    const present = Object.entries(result.catalogs).filter(([, p]) => p).map(([rel]) => rel);
    const absent = Object.entries(result.catalogs).filter(([, p]) => !p).map(([rel]) => rel);
    if (result.skipped.missing.length === SCOPE.length) {
      throw new UsageError(`none of the scanned crates exists under ${options.root}`);
    }
    const summary =
      `${result.names.size} names from ${present.length ? present.join(', ') : 'no catalog file'}` +
      `${absent.length ? ` (absent: ${absent.join(', ')})` : ''}; ` +
      `${result.filesScanned - result.allowed.length - result.binary.length} files scanned, ` +
      `${result.allowed.length} allowed, ${result.binary.length} binary` +
      `${result.skipped.symlinks.length ? `, ${result.skipped.symlinks.length} links skipped` : ''}` +
      `${result.skipped.missing.length ? `; missing: ${result.skipped.missing.join(', ')}` : ''}`;

    if (options.write) {
      const previous = readBaseline(...baselineArgs);
      const document = baselineDocument(result.hits);
      const before = new Map(previous.entries.map((e) => [`${e.file}\u0000${e.name}`, e.count]));
      const grew = document.hits.filter((e) => e.count > (before.get(`${e.file}\u0000${e.name}`) ?? 0));
      const blStat = lstatOrNull(options.baseline);
      if (blStat?.isSymbolicLink()) throw new UsageError(`${options.baseline} is a symbolic link; refusing to write through it`);
      try {
        writeFileSync(options.baseline, `${JSON.stringify(document, null, 2)}\n`);
      } catch (error) {
        throw new UsageError(`cannot write ${options.baseline}: ${error.message}`);
      }
      out(`harness decoupling: wrote ${document.hits.length} baseline entries (${result.hits.length} hits) to ${options.baseline}`);
      out(`harness decoupling: ${summary}`);
      if (previous.exists && grew.length) {
        err(`harness decoupling: the baseline GREW for ${grew.length} entries; each needs a reason in review:`);
        for (const e of grew) err(`  ${e.file}  ${e.name}  ${before.get(`${e.file}\u0000${e.name}`) ?? 0} -> ${e.count}`);
      }
      return 0;
    }

    const baseline = readBaseline(...baselineArgs);
    const { added, stale } = compare(result.hits, baseline.entries);
    if (!added.length && !stale.length) {
      out(
        `harness decoupling: ok, ${result.hits.length} hits, all in the baseline ` +
          `(${baseline.entries.length} entries${baseline.exists ? '' : ', no baseline file'}); ${summary}`
      );
      return 0;
    }
    for (const group of added) {
      const { file, key } = group.hits[0];
      err(
        `harness decoupling: ${file} names catalog item "${key}" ${group.found} time(s), ` +
          `baseline allows ${group.limit}:`
      );
      for (const hit of group.hits) err(`  ${hit.file}:${hit.line}:${hit.column}  ${hit.text}`);
    }
    for (const e of stale) {
      err(
        `harness decoupling: stale baseline entry ${e.file} "${e.name}" records ${e.count}, ` +
          `found ${e.found}; shrink it (--write-baseline)`
      );
    }
    err(
      `harness decoupling: FAILED, ${added.reduce((n, g) => n + g.found - g.limit, 0)} hit(s) outside the baseline, ` +
        `${stale.length} stale entr${stale.length === 1 ? 'y' : 'ies'}; ${summary}`
    );
    err(
      'Name the item in catalog data (landing/catalog/) rather than in harness code. ' +
        'See the header of scripts/check-harness-decoupling.mjs.'
    );
    return 1;
  } catch (error) {
    if (error instanceof UsageError) {
      err(`harness decoupling: ${error.message}`);
      return 2;
    }
    throw error;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2), path.dirname(fileURLToPath(import.meta.url)));
}
