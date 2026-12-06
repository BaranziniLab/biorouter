// The declarations channel: the shape of landing/declarations.json, the
// function that builds it from the BAAM catalogs, and the validation floors
// every row must pass.
//
// registry.json cannot grow a field: registry v2 is parsed with
// deny_unknown_fields by every released app, so one new key there makes every
// released app reject the live registry. Item data that a released app needs
// (a catalog version floor, tool kinds, credential stores and token commands)
// travels in this second document instead, published beside registry.json.
//
//   { format: 1,
//     extensions:  { <id>: { min_biorouter } },
//     tool_kinds:  [ { id, version, bundle_sha256, tools: { <name>: kind } } ],
//     credentials: [ { id, used_by, stores, token_commands } ],
//     skills:      { <id>: { version, sha256, kind, status, replacement?, components? } } }
//
// A skills row is the release of one BAAM skill: its version and the SHA-256
// of the asset at its one release address, which is never written here. The
// app derives that address from the id alone (skillReleaseAddress below, and
// skill_release_address in marketplace_declarations.rs), and a row naming any
// other address is dropped. The app updates installed BAAM skills from these
// rows (docs/extensions/skill-updates.md).
//
// Its reader in the app is tolerant where registry v2 is strict: unknown
// fields are ignored, a row whose known fields fail the floors is dropped on
// its own, and a format above 1 keeps the app's last good copy. The build is
// strict: a row the floors refuse stops the run.
//
// The floors are held identical in the app parser
// (crates/biorouter-mcp/src/secret_guard/declared.rs and
// crates/biorouter/src/marketplace_declarations.rs) by one case table,
// declarations-cases.json beside this file, which both test suites read. This
// module reads its limits, the shared folder list and the ordinary-file
// ceiling from that table, so the table is the one copy of them on this side.
//
// Shared by build-registry.mjs (writes declarations.json and compares it in
// --check) and check-catalog.mjs (validates the sources and the committed
// copy, and holds each credentials row's stores and token commands to a digest
// the owner approved, rule credentials-approved). No network.

import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

/** The table both implementations read. */
export const CASES = Object.freeze(JSON.parse(readFileSync(new URL('./declarations-cases.json', import.meta.url), 'utf8')));
export const LIMITS = Object.freeze({ ...CASES.limits });
export const SHARED_FOLDERS = Object.freeze([...CASES.shared_folders]);
export const ORDINARY_FILES = Object.freeze([...CASES.ordinary_files]);

export const DECLARATIONS_FORMAT = 1;
export const DECLARATIONS_PATH = 'landing/declarations.json';
export const CREDENTIALS_FORMAT = 1;
export const CREDENTIALS_FILE = 'credentials.json';
/** The keys a credentials.json row may carry; the source is strict, the app reader is not. */
export const CREDENTIAL_ROW_KEYS = Object.freeze(['id', 'used_by', 'stores', 'token_commands']);
/**
 * Keys a credentials.json row may carry that stay in the source: the build
 * never copies them into declarations.json, and the app never sees them.
 * `id_is_ordinary_word: true` says the row's id is an ordinary English word
 * the harness also uses for its own features; the harness decoupling census
 * (scripts/check-harness-decoupling.mjs) reads it, so that census spells no
 * such word in its own source. Only `true` is accepted.
 */
export const CREDENTIAL_SOURCE_ONLY_KEYS = Object.freeze(['id_is_ordinary_word']);
export const TOOL_KINDS = Object.freeze(['read', 'consequential']);
export const SKILL_KINDS = Object.freeze(['skill', 'bundle']);
export const SKILL_STATUSES = Object.freeze(['active', 'superseded', 'retired']);
/** The keys a skills row may carry when this repository builds it. */
export const SKILL_ROW_KEYS = Object.freeze(['version', 'sha256', 'kind', 'status', 'replacement', 'components']);
/** Where every BAAM skill release lives; the tag is skill-<id> and the asset <id>.zip. */
export const SKILL_RELEASES = 'https://github.com/BaranziniLab/biorouter-skills/releases/download';

const isObject = (v) => v !== null && typeof v === 'object' && !Array.isArray(v);
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
const lower = (s) => s.replace(/[A-Z]/g, (c) => c.toLowerCase());
const PRINTABLE = /^[\x20-\x7e]*$/;
const BARE_PROGRAM = /^[A-Za-z0-9._+-]+$/;
const WORD = /^[A-Za-z0-9][A-Za-z0-9._+-]*$/;
const FLAG_NAME = /^[A-Za-z0-9][A-Za-z0-9-]*$/;
const TOOL_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const SHA256 = /^[0-9a-f]{64}$/;
const NUMBER_PART = /^(0|[1-9][0-9]{0,8})$/;
const IDENTIFIER = /^[0-9A-Za-z-]+$/;
const hasWildcard = (segment) => /[*?[]/.test(segment);

// ---- Ids and versions ------------------------------------------------------

/** The catalog id rule, the one the app's registry reader applies. */
export function isCatalogId(value) {
  if (typeof value !== 'string' || value.length === 0 || value.length > LIMITS.id_bytes) return false;
  if (!/^[a-z0-9._-]+$/.test(value)) return false;
  if (!/^[a-z0-9]/.test(value) || !/[a-z0-9]$/.test(value)) return false;
  return !value.includes('..');
}

/** MAJOR.MINOR.PATCH, each part 1 to 9 digits with no leading zero. */
export function isPlainVersion(value) {
  if (typeof value !== 'string') return false;
  const parts = value.split('.');
  return parts.length === 3 && parts.every((p) => NUMBER_PART.test(p));
}

/** A plain version, then an optional pre-release and build, as semantic versioning writes them. */
export function isExactVersion(value) {
  if (typeof value !== 'string' || value.length === 0 || value.length > LIMITS.exact_version_chars) return false;
  let rest = value;
  let build = null;
  const plus = rest.indexOf('+');
  if (plus !== -1) {
    build = rest.slice(plus + 1);
    rest = rest.slice(0, plus);
  }
  let pre = null;
  const dash = rest.indexOf('-');
  if (dash !== -1) {
    pre = rest.slice(dash + 1);
    rest = rest.slice(0, dash);
  }
  if (!isPlainVersion(rest)) return false;
  if (pre !== null) {
    const ids = pre.split('.');
    if (!ids.every((id) => IDENTIFIER.test(id))) return false;
    if (ids.some((id) => /^[0-9]+$/.test(id) && id.length > 1 && id.startsWith('0'))) return false;
  }
  if (build !== null && !build.split('.').every((id) => IDENTIFIER.test(id))) return false;
  return true;
}

// ---- Globs -----------------------------------------------------------------

/**
 * The checks a store glob and a program glob share, in table order: characters,
 * length, negation, backslash, prefix, segment, class. Returns the reason or
 * null, and the segments after the leading `**`.
 */
function globBasics(glob) {
  if (typeof glob !== 'string') return { reason: 'characters' };
  if (!PRINTABLE.test(glob)) return { reason: 'characters' };
  if (glob.length > LIMITS.glob_chars) return { reason: 'length' };
  if (glob.includes('!')) return { reason: 'negation' };
  if (glob.includes('\\')) return { reason: 'backslash' };
  if (!glob.startsWith('**/')) return { reason: 'prefix' };
  const segments = glob.slice(3).split('/');
  if (segments.some((s) => s === '' || s === '.' || s === '..')) return { reason: 'segment' };
  if (!segments.every(classesClose)) return { reason: 'class' };
  return { reason: null, segments };
}

/** Every '[' in a segment closes with a ']' after at least one other character. */
function classesClose(segment) {
  for (let i = 0; i < segment.length; i++) {
    if (segment[i] !== '[') continue;
    if (segment[i + 1] === ']' || i + 1 >= segment.length) return false;
    const close = segment.indexOf(']', i + 2);
    if (close === -1) return false;
    i = close;
  }
  return true;
}

/** The reason a declared store glob is refused, or null when it passes. */
export function storeGlobRefusal(glob) {
  const { reason, segments } = globBasics(glob);
  if (reason) return reason;
  if (!anchorHolds(segments)) return 'anchor';
  if (ORDINARY_FILES.some((path) => globMatchesPath(glob, path))) return 'ordinary-file';
  return null;
}

const SHARED = new Set(SHARED_FOLDERS.map(lower));

/**
 * The anchor is the run of literal segments before the first wildcard. It
 * passes with two or more segments of which one counts, or with one counted
 * segment that starts with '.'.
 */
function anchorHolds(segments) {
  const literal = [];
  for (const s of segments) {
    if (hasWildcard(s)) break;
    literal.push(s);
  }
  const counted = literal.filter((s) => !SHARED.has(lower(s)));
  if (literal.length >= 2) return counted.length >= 1;
  return literal.length === 1 && counted.length === 1 && literal[0].startsWith('.');
}

/** One glob segment as tokens: a literal character, any one character, or a run. */
function segmentTokens(segment) {
  const tokens = [];
  for (let i = 0; i < segment.length; i++) {
    const c = segment[i];
    if (c === '*') {
      if (tokens.at(-1) !== '*') tokens.push('*');
    } else if (c === '?') {
      tokens.push('?');
    } else if (c === '[') {
      const close = segment.indexOf(']', i + 2);
      if (close === -1) {
        tokens.push({ lit: '[' });
      } else {
        // A class matches one character, whatever it lists: over-matching only refuses more.
        tokens.push('?');
        i = close;
      }
    } else {
      tokens.push({ lit: lower(c) });
    }
  }
  return tokens;
}

/** Does one glob segment match one path segment, without ASCII case? */
function segmentMatches(pattern, name) {
  const tokens = segmentTokens(pattern);
  const text = lower(name);
  let t = 0;
  let n = 0;
  let star = -1;
  let mark = 0;
  while (n < text.length) {
    const tok = tokens[t];
    if (t < tokens.length && tok !== '*' && (tok === '?' || tok.lit === text[n])) {
      t++;
      n++;
    } else if (t < tokens.length && tok === '*') {
      star = t++;
      mark = n;
    } else if (star !== -1) {
      t = star + 1;
      n = ++mark;
    } else {
      return false;
    }
  }
  while (t < tokens.length && tokens[t] === '*') t++;
  return t === tokens.length;
}

/**
 * Does `glob` match `path` or a folder above it? A '**' segment matches zero
 * or more segments. Used for the ordinary-file ceiling only.
 */
export function globMatchesPath(glob, path) {
  const pattern = glob.split('/');
  const parts = path.split('/');
  const go = (p, s) => {
    if (p === pattern.length) return true;
    if (pattern[p] === '**') return go(p + 1, s) || (s < parts.length && go(p, s + 1));
    return s < parts.length && segmentMatches(pattern[p], parts[s]) && go(p + 1, s + 1);
  };
  return go(0, 0);
}

// ---- Token commands --------------------------------------------------------

const isBareProgram = (p) =>
  typeof p === 'string' && p.length >= 1 && p.length <= LIMITS.program_chars && BARE_PROGRAM.test(p) && !/^\.+$/.test(p);

/** The reason a program is refused ('program'), or null. */
export function programRefusal(program) {
  if (isBareProgram(program)) return null;
  if (typeof program !== 'string' || !program.startsWith('**/')) return 'program';
  const { reason, segments } = globBasics(program);
  if (reason || segments.length < 2) return 'program';
  const last = segments.at(-1);
  if (!isBareProgram(last)) return 'program';
  if (!segments.slice(0, -1).some((s) => !hasWildcard(s))) return 'program';
  return null;
}

/** The reason a token command is refused, or null. */
export function tokenCommandRefusal(command) {
  if (!isObject(command)) return 'command';
  const programs = command.programs;
  if (!Array.isArray(programs) || programs.length === 0 || programs.length > LIMITS.programs_per_command) return 'programs';
  if (programs.some((p) => programRefusal(p) !== null)) return 'program';
  const hasFlag = own(command, 'flag');
  if (hasFlag) {
    const flag = command.flag;
    if (!isObject(flag) || typeof flag.boolean !== 'boolean') return 'flag';
    const names = flag.names;
    if (!Array.isArray(names) || names.length === 0 || names.length > LIMITS.flag_names) return 'flag';
    if (!names.every((n) => typeof n === 'string' && n.length <= LIMITS.path_word_chars && FLAG_NAME.test(n))) return 'flag';
  }
  const path = own(command, 'path') ? command.path : [];
  if (!Array.isArray(path) || path.length > LIMITS.path_levels) return 'path';
  if (path.length === 0 && !hasFlag) return 'path';
  for (const level of path) {
    if (!Array.isArray(level) || level.length === 0 || level.length > LIMITS.path_words) return 'path';
    if (!level.every((w) => typeof w === 'string' && w.length <= LIMITS.path_word_chars && WORD.test(w))) return 'path';
  }
  return null;
}

// ---- Rows ------------------------------------------------------------------

/** The reason a credentials row is refused, or null. Unknown fields are ignored. */
export function credentialRowRefusal(row) {
  if (!isObject(row)) return 'row';
  if (!isCatalogId(row.id)) return 'id';
  const usedBy = row.used_by;
  if (!Array.isArray(usedBy) || usedBy.length === 0 || usedBy.length > LIMITS.used_by_per_row || !usedBy.every(isCatalogId)) {
    return 'used_by';
  }
  const stores = own(row, 'stores') ? row.stores : [];
  if (!Array.isArray(stores) || stores.length > LIMITS.globs_per_row) return 'stores';
  if (stores.some((g) => storeGlobRefusal(g) !== null)) return 'stores';
  if (stores.reduce((sum, g) => sum + g.length, 0) > LIMITS.glob_chars_per_row) return 'stores';
  const commands = own(row, 'token_commands') ? row.token_commands : [];
  if (!Array.isArray(commands) || commands.length > LIMITS.token_commands_per_row) return 'token_commands';
  if (commands.some((c) => tokenCommandRefusal(c) !== null)) return 'token_commands';
  if (stores.length === 0 && commands.length === 0) return 'empty';
  return null;
}

/** The reason a tool kinds row is refused, or null. Unknown fields are ignored. */
export function toolKindRowRefusal(row) {
  if (!isObject(row)) return 'row';
  if (!isCatalogId(row.id)) return 'id';
  if (!isExactVersion(row.version)) return 'version';
  const tools = row.tools;
  if (!isObject(tools)) return 'tools';
  const names = Object.keys(tools);
  if (names.length === 0 || names.length > LIMITS.tools_per_row) return 'tools';
  for (const name of names) {
    if (name.length > LIMITS.tool_name_chars || !TOOL_NAME.test(name) || name.includes('__')) return 'tools';
    if (!TOOL_KINDS.includes(tools[name])) return 'tools';
  }
  if (own(row, 'bundle_sha256') && !(typeof row.bundle_sha256 === 'string' && SHA256.test(row.bundle_sha256))) {
    return 'bundle_sha256';
  }
  if (names.some((n) => tools[n] === 'read') && !own(row, 'bundle_sha256')) return 'bundle_sha256';
  return null;
}

/** The reason an `extensions` entry is refused, or null. Unknown fields are ignored. */
export function extensionEntryRefusal(id, entry) {
  if (!isCatalogId(id)) return 'id';
  if (!isObject(entry)) return 'entry';
  if (own(entry, 'min_biorouter') && !isPlainVersion(entry.min_biorouter)) return 'min_biorouter';
  return null;
}

// ---- Skill release rows ----------------------------------------------------

/**
 * The one address a BAAM skill's release asset is downloaded from. Never read
 * from published data: the app builds the same string from the id
 * (skill_release_address in crates/biorouter/src/marketplace_declarations.rs),
 * and the case table holds the two together.
 */
export function skillReleaseAddress(id) {
  return `${SKILL_RELEASES}/skill-${id}/${id}.zip`;
}

/** A replacement: a catalog id, or builtin:<name> for a skill Biorouter ships. */
export function isSkillReplacement(value) {
  if (typeof value !== 'string') return false;
  if (value.startsWith('builtin:')) return isCatalogId(value.slice('builtin:'.length));
  return isCatalogId(value);
}

/**
 * The reason a skills row is refused, or null, judged in the case table's
 * order: id, entry, version, sha256, kind, status, replacement, components,
 * download. Unknown fields are ignored.
 */
export function skillRowRefusal(id, row) {
  if (!isCatalogId(id)) return 'id';
  if (!isObject(row)) return 'entry';
  if (!isPlainVersion(row.version)) return 'version';
  if (typeof row.sha256 !== 'string' || !SHA256.test(row.sha256)) return 'sha256';
  if (!SKILL_KINDS.includes(row.kind)) return 'kind';
  if (!SKILL_STATUSES.includes(row.status)) return 'status';
  const hasReplacement = own(row, 'replacement');
  if (row.status === 'superseded') {
    if (!hasReplacement || !isSkillReplacement(row.replacement) || row.replacement === id) return 'replacement';
  } else if (hasReplacement) {
    return 'replacement';
  }
  const hasComponents = own(row, 'components');
  if (row.kind === 'bundle') {
    const c = row.components;
    if (!hasComponents || !Array.isArray(c) || c.length > LIMITS.components_per_bundle || !c.every(isCatalogId)) return 'components';
  } else if (hasComponents) {
    return 'components';
  }
  if (own(row, 'download') && row.download !== skillReleaseAddress(id)) return 'download';
  return null;
}

/**
 * The superseded rows of a skills map whose replacement is not a current
 * target: an active row of the same map, or builtin:<name>. Returns their ids.
 * Such a row is dropped by the build and failed by check-catalog.mjs; the app
 * reads one as having no usable replacement.
 */
export function deadReplacements(skills) {
  const out = [];
  for (const [id, row] of Object.entries(skills ?? {})) {
    if (!isObject(row) || row.status !== 'superseded') continue;
    const target = row.replacement;
    if (typeof target === 'string' && target.startsWith('builtin:')) continue;
    if (skills[target]?.status === 'active') continue;
    out.push(id);
  }
  return out;
}

// ---- The document ----------------------------------------------------------

/**
 * Parse a declarations document the way the app does. Returns
 * { refused: reason } for a document the app would not load at all, else
 * { document, dropped, kept }: `dropped` lists each row the floors refused
 * ({ field, key, reason }), `kept` the ids of the rows that stand.
 */
export function parseDeclarations(text) {
  if (Buffer.byteLength(text, 'utf8') > LIMITS.document_bytes) return { refused: 'too-large' };
  let doc;
  try {
    doc = JSON.parse(text);
  } catch {
    return { refused: 'json' };
  }
  if (!isObject(doc)) return { refused: 'document' };
  if (!Number.isInteger(doc.format) || doc.format < 1) return { refused: 'format' };
  if (doc.format > DECLARATIONS_FORMAT) return { refused: 'format-too-new' };
  if (own(doc, 'extensions') && !isObject(doc.extensions)) return { refused: 'extensions' };
  if (own(doc, 'tool_kinds') && !Array.isArray(doc.tool_kinds)) return { refused: 'tool_kinds' };
  if (own(doc, 'credentials') && !Array.isArray(doc.credentials)) return { refused: 'credentials' };
  const dropped = [];
  const kept = { extensions: [], tool_kinds: [], credentials: [], skills: [] };
  for (const [id, entry] of Object.entries(doc.extensions ?? {})) {
    const reason = extensionEntryRefusal(id, entry);
    if (reason) dropped.push({ field: 'extensions', key: id, reason });
    else kept.extensions.push(id);
  }
  (doc.tool_kinds ?? []).forEach((row, i) => {
    const reason = toolKindRowRefusal(row);
    if (reason) dropped.push({ field: 'tool_kinds', key: String(row?.id ?? i), reason });
    else kept.tool_kinds.push(row.id);
  });
  (doc.credentials ?? []).forEach((row, i) => {
    const reason = credentialRowRefusal(row);
    if (reason) dropped.push({ field: 'credentials', key: String(row?.id ?? i), reason });
    else kept.credentials.push(row.id);
  });
  // A skills value of the wrong type drops the skill rows and nothing else:
  // the credential rows the secret guard relies on never depend on it.
  if (own(doc, 'skills')) {
    if (!isObject(doc.skills)) {
      dropped.push({ field: 'skills', key: '*', reason: 'skills' });
    } else if (Object.keys(doc.skills).length > LIMITS.skill_rows) {
      dropped.push({ field: 'skills', key: '*', reason: 'skill_rows' });
    } else {
      for (const [id, row] of Object.entries(doc.skills)) {
        const reason = skillRowRefusal(id, row);
        if (reason) dropped.push({ field: 'skills', key: id, reason });
        else kept.skills.push(id);
      }
    }
  }
  return { document: doc, dropped, kept };
}

/**
 * The failures of landing/catalog/credentials.json as a source: its shape, a
 * key the app would ignore (so a typo there would silently weaken a row) other
 * than a source-only key, a source-only key with a value it does not accept,
 * the floors, duplicate ids, and used_by naming an item the catalogs do not hold.
 * `itemIds` is every extension and skill row id, retired rows included.
 * Returns [{ subject, message }].
 */
export function credentialsSourceFailures(source, itemIds) {
  const out = [];
  const f = (subject, message) => out.push({ subject, message });
  if (!isObject(source)) {
    f('shape', `${CREDENTIALS_FILE} must be an object with "format", "description" and "rows"`);
    return out;
  }
  for (const key of Object.keys(source)) {
    if (!['format', 'description', 'rows'].includes(key)) f(`key:${key}`, `${CREDENTIALS_FILE} has an unknown key "${key}"`);
  }
  if (source.format !== CREDENTIALS_FORMAT) f('format', `${CREDENTIALS_FILE} must have "format": ${CREDENTIALS_FORMAT}`);
  if (!Array.isArray(source.rows)) {
    f('rows', `${CREDENTIALS_FILE} must have a "rows" list`);
    return out;
  }
  const seen = new Set();
  source.rows.forEach((row, i) => {
    const id = isObject(row) && typeof row.id === 'string' ? row.id : `#${i}`;
    if (isObject(row)) {
      for (const key of Object.keys(row)) {
        if (!CREDENTIAL_ROW_KEYS.includes(key) && !CREDENTIAL_SOURCE_ONLY_KEYS.includes(key)) {
          f(`row-key:${id}:${key}`, `credentials row ${id} has an unknown key "${key}"; the app would ignore it`);
        }
      }
      if (own(row, 'id_is_ordinary_word') && row.id_is_ordinary_word !== true) {
        f(`ordinary-word:${id}`, `credentials row ${id} has "id_is_ordinary_word" other than true; leave the key out instead`);
      }
    }
    const reason = credentialRowRefusal(row);
    if (reason) f(`row:${id}`, `credentials row ${id} fails the declarations floors (${reason}); see docs/extensions/baam-catalog.md#declarations`);
    if (seen.has(id)) f(`duplicate:${id}`, `two credentials rows have the id ${id}`);
    seen.add(id);
    if (isObject(row) && Array.isArray(row.used_by)) {
      for (const used of row.used_by) {
        if (typeof used === 'string' && !itemIds.has(used)) {
          f(`used_by:${id}:${used}`, `credentials row ${id} names "${used}" in used_by, which is no extension or skill row`);
        }
      }
    }
  });
  return out;
}

/**
 * One credentials row as declarations.json publishes it: the fields of
 * CREDENTIAL_ROW_KEYS and nothing else, each written in one key order, so a
 * source-only key (CREDENTIAL_SOURCE_ONLY_KEYS) or the key order of the source
 * never reaches it. buildDeclarations writes exactly this for every row, and
 * credentialRowDigest takes the row's stores and token_commands from exactly
 * this, so the two cannot drift. For a row the floors pass; buildDeclarations
 * checks them first.
 */
export function publishedCredentialRow(row) {
  return {
    id: row.id,
    used_by: [...row.used_by],
    stores: [...(row.stores ?? [])],
    token_commands: (row.token_commands ?? []).map((c) => {
      const cmd = { programs: [...c.programs], path: (c.path ?? []).map((level) => [...level]) };
      if (own(c, 'flag')) cmd.flag = { names: [...c.flag.names], boolean: c.flag.boolean };
      return cmd;
    }),
  };
}

/** JSON with every object's keys sorted and no whitespace. */
function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (isObject(value)) {
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value);
}

/**
 * The fields of a credentials row that the owner approves, as declarations.json
 * publishes them (publishedCredentialRow): `stores`, whose every glob the
 * secret guard of released apps refuses to read, and `token_commands`, which
 * the app parses with the row and keeps for refusals to come. The row's `id`
 * and `used_by` refuse nothing: used_by only says which catalog items need the
 * row, and changes whenever one is added or removed, so neither is here.
 */
function approvedCredentialFields(row) {
  const { stores, token_commands } = publishedCredentialRow(row);
  return { stores, token_commands };
}

/**
 * The SHA-256, as 64 lowercase hex digits, of a credentials row's stores and
 * token commands as declarations.json publishes them (approvedCredentialFields),
 * written as JSON with every object's keys sorted and no whitespace. A change to
 * a store or a token command moves it; the row's id, its used_by, a source-only
 * key and the source's key order do not, so two rows that list the same stores
 * and token commands share a digest. check-catalog.mjs's credentials-approved
 * rule holds each row to the digests the owner approved. For a row the floors
 * pass.
 */
export function credentialRowDigest(row) {
  return createHash('sha256').update(canonicalJson(approvedCredentialFields(row)), 'utf8').digest('hex');
}

/**
 * The skills map from the skills catalog: one row per catalog row with a
 * release, sorted by id. `superseded_by:<target>` becomes status superseded
 * with that replacement; a bundle carries its component names. No address is
 * written. A superseded row whose replacement is not an active row of the map
 * or a builtin:<name> is dropped (check-catalog.mjs fails the build on it).
 * Throws on a row the floors refuse.
 */
export function buildSkillReleases(skills) {
  const rows = [...(skills?.items ?? [])].filter((r) => isObject(r?.release));
  rows.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const out = {};
  for (const r of rows) {
    if (own(out, r.id)) throw new Error(`two skill rows have the id ${r.id}`);
    const raw = String(r.status ?? '');
    const status = raw.startsWith('superseded_by:') ? 'superseded' : raw;
    const entry = { version: r.version, sha256: r.release.sha256, kind: r.kind, status };
    if (status === 'superseded') entry.replacement = raw.slice('superseded_by:'.length);
    if (r.kind === 'bundle') entry.components = Object.keys(r.components ?? {}).sort();
    const reason = skillRowRefusal(r.id, entry);
    if (reason) throw new Error(`skill ${r.id}: fails the declarations floors (${reason})`);
    out[r.id] = entry;
  }
  for (const id of deadReplacements(out)) delete out[id];
  return out;
}

/**
 * declarations.json from the extensions catalog, the credentials source and
 * the skills catalog. Deterministic: extension ids, credential rows and skill
 * ids are sorted by id, every object is written in one key order, and nothing
 * but the fields below is copied. `toolKinds` is the tool kinds rows (none
 * yet). Throws on a row the floors refuse, so a run can never publish one.
 */
export function buildDeclarations({ extensions, credentials, skills, toolKinds = [] }) {
  const floors = {};
  const byId = (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  const rows = [...(extensions?.items ?? [])].filter((r) => own(r, 'min_biorouter')).sort(byId);
  for (const r of rows) {
    if (own(floors, r.id)) throw new Error(`two extension rows have the id ${r.id}`);
    const entry = { min_biorouter: r.min_biorouter };
    const reason = extensionEntryRefusal(r.id, entry);
    if (reason) throw new Error(`extension ${r.id}: min_biorouter fails the declarations floors (${reason})`);
    floors[r.id] = entry;
  }
  const byKey = (key) => (a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0);
  const kinds = [...toolKinds].sort(byKey((r) => `${r?.id}@${r?.version}`)).map((row) => {
    const reason = toolKindRowRefusal(row);
    if (reason) throw new Error(`tool kinds row ${row?.id}: fails the declarations floors (${reason})`);
    const out = { id: row.id, version: row.version };
    if (own(row, 'bundle_sha256')) out.bundle_sha256 = row.bundle_sha256;
    out.tools = Object.fromEntries(Object.keys(row.tools).sort().map((n) => [n, row.tools[n]]));
    return out;
  });
  const seen = new Set();
  const creds = [...(credentials?.rows ?? [])].sort(byId).map((row) => {
    const reason = credentialRowRefusal(row);
    if (reason) throw new Error(`credentials row ${row?.id}: fails the declarations floors (${reason})`);
    if (seen.has(row.id)) throw new Error(`two credentials rows have the id ${row.id}`);
    seen.add(row.id);
    return publishedCredentialRow(row);
  });
  return { format: DECLARATIONS_FORMAT, extensions: floors, tool_kinds: kinds, credentials: creds, skills: buildSkillReleases(skills) };
}

export const serializeDeclarations = (declarations) => `${JSON.stringify(declarations, null, 2)}\n`;
