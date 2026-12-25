#!/usr/bin/env node
// Checks the BAAM catalogs in landing/catalog/ against the page and each other.
//
//   node landing/scripts/check-catalog.mjs
//   node landing/scripts/check-catalog.mjs --skills-repo <biorouter-skills checkout>
//   node landing/scripts/check-catalog.mjs --remote
//   node landing/scripts/check-catalog.mjs --released-private
//   node landing/scripts/check-catalog.mjs --remote-repos
//   node landing/scripts/check-catalog.mjs --json
//
// The catalogs are the tracking system of docs/extensions/baam-catalog.md:
// extensions.json (every BAAM extension, active or not), skills.json (a mirror
// of biorouter-skills catalog.json at source_commit, with app holds and any pinned additions)
// and jobs.json (the job vocabulary, Biorouter's own jobs and the gap list).
// extensions.json and skills.json are in provenance format 2 ("format": 2);
// jobs.json stays format 1. This check reads them, the committed
// landing/registry.json and the parts of landing/baam.html that registry.json
// does not carry (skill card versions, the Moved and retired list, the
// hand-written counts, the credit lines), and fails when any of them disagree
// or when a rule fails:
//
//   D1 to D4, G1   the duplicate rules and the gap rule (lib/catalog-rules.mjs)
//   PV1 to PV13    the provenance row rules (lib/catalog-rules.mjs, ruleProvenance),
//                  over the extension rows only: biorouter-skills gates the skill
//                  rows itself, with a provenance baseline this repository does
//                  not mirror
//   PV14           the page and credits.json: every card's credit line, the shelf
//                  and footer curator lines, no credit wording written by hand
//                  on the page or in the panel data of landing/baam-details.js
//                  (lib/credits.mjs, creditPageProblems and detailsCredit), and,
//                  from the CLI, landing/credits.json and the app's copy
//                  byte-equal to what buildCredits gives, with an entry for
//                  every active row
//   PV15           the extension rows' credits (ruleExtensionCredits below),
//                  the extension line forms PV13's shared pattern does not
//                  know included
//   PV16           opt-in, with --remote-repos only: each active extension
//                  repository's README.md, NOTICE and manifest.json on its
//                  default branch against its row (ruleExtensionRepos below),
//                  and its icon.svg at the released tag: present, passing the
//                  icon check (lib/icon-check.mjs) and byte-equal to the mirror
//                  in landing/catalog/icons/extension/ (ruleExtensionIcons)
//
// and the declarations channel (lib/declarations.mjs, docs/extensions/
// baam-catalog.md#declarations):
//
//   registry-keys  registry.json keeps exactly the registry v2 keys
//                  (REGISTRY_V2_KEYS): every released app parses it with
//                  deny_unknown_fields, so one new key there makes every
//                  released app reject the live registry
//   credentials    landing/catalog/credentials.json passes the floors, names
//                  no key the app would ignore, and its used_by names extension
//                  or skill rows (retired rows included)
//   credentials-approved
//                  every credentials row is one the owner approved: its digest
//                  (credentialRowDigest, a SHA-256 over the row's stores and
//                  token_commands as declarations.json publishes them, so its
//                  id, its used_by, a source-only key or the source's key order
//                  does not move it) is in APPROVED_CREDENTIAL_ROWS, and every
//                  approved digest matches a row. Each row is a refusal in the
//                  secret guard of released apps, so a new row adds a refusal
//                  and a removed one lowers a refusal the guard already had; a
//                  changed store or token command does both and reports both.
//                  Each is an owner decision, after which the digest the
//                  failure prints is added to (or removed from)
//                  APPROVED_CREDENTIAL_ROWS. Renaming a row or changing its
//                  used_by, which only says which items need it, refuses
//                  nothing and needs no decision. Digests rather than ids, so
//                  the rule names no item
//   declarations   from the CLI, the committed landing/declarations.json loads
//                  in the app with no row dropped, and is byte-equal to what
//                  the catalogs build
//
// An extension row's optional min_biorouter must be a plain version (rule row).
// --remote and --released-private also hold it to the app's releases (rule
// released-floor, checkReleasedFloors below): it must name a published stable
// release at or below the latest one, because the app refuses the install on
// any version below the floor.
// These failures never pass through the baseline: there is nothing old to
// accept.
//
// It also holds the catalog to Biorouter's extension id rename map,
// crates/biorouter/src/config/extension_renames.json (docs/extensions/
// extension-renames.md): a row whose id or manifest_name the map renames
// records the new id in renamed_locally_to and in aliases, and no row records
// a rename the map does not hold.
//
// build-registry.mjs runs the same checkCatalogs() on the registry it has just
// built in memory, before it writes or compares anything, so the published
// outputs can never be regenerated while a catalog disagrees with the page. It
// passes no credits.json or declarations.json texts: it writes those itself and
// compares them in --check.
//
// --skills-repo also compares the mirror with that checkout's catalog.json at
// source_commit, and landing/scripts/lib/catalog-rules.mjs with that commit's
// scripts/lib/catalog-rules.mjs (the rules file is shared verbatim); --remote
// compares both with the copies on GitHub at that commit. --remote-repos runs
// PV16, which fetches three files from each active extension repository's
// default branch and its icon.svg at the release tag; the landing deploy's
// --remote run leaves it out until every repository carries its generated
// section and its icon. --released-private checks the published Biorouter
// version that covers the active private rows (by compiled key, or, once the
// pin records the tier at install, by the release alone). It reads the release
// and its tag through GitHub's API, as the released floor check reads the
// app's releases, with GITHUB_TOKEN (else GH_TOKEN) as a bearer token when one
// is set, sent to https://api.github.com and nowhere else:
// unauthenticated, a hosted runner shares 60 requests an hour with every other
// job on its address and the API answers 403 at random. A run without remote checks
// makes no request. No dependencies.

import { heldIdsMissingUpstream, readHeldIds } from './lib/app-holds.mjs';
import { additionCommits, pinnedSkillRow, projectSkillsCatalog, readSkillsCatalog } from './lib/app-skill-addition.mjs';
import { execFileSync } from 'node:child_process';
import { readFileSync, existsSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  DEFAULT_COMPONENT_SIMILARITY_THRESHOLD,
  DEFAULT_GENERIC_WORDS,
  DEFAULT_SIMILARITY_THRESHOLD,
  applyBaseline,
  hasBoundary,
  methodSkillWarnings,
  normalizeName,
  ruleD1,
  ruleD2,
  ruleD3,
  ruleD4,
  ruleG1,
  BRIDGE_USES,
  CARD_CREDIT_PATTERN,
  CURATED_BY,
  RUN_USES,
  SHIPPED_USES,
  containsCopyright,
  creditLine,
  fixedTextProblems,
  isLabOwned,
  licenceTokens,
  ruleProvenance,
  sourceKey,
  sourceName,
  usesOf,
} from './lib/catalog-rules.mjs';
import {
  CREDITS_PATHS,
  EXTENSION_NOTICE_PATHS,
  buildCredits,
  creditPageProblems,
  creditWording,
  detailsCredit,
  lineLead,
  serializeCredits,
} from './lib/credits.mjs';
import {
  CREDENTIALS_FILE,
  DECLARATIONS_PATH,
  buildDeclarations,
  credentialRowDigest,
  credentialRowRefusal,
  credentialsSourceFailures,
  isPlainVersion,
  parseDeclarations,
  serializeDeclarations,
  skillReleaseAddress,
} from './lib/declarations.mjs';
import { ownReferences, readIcon } from './lib/icon-check.mjs';

const LANDING = join(dirname(fileURLToPath(import.meta.url)), '..');
export const REPO_ROOT = join(LANDING, '..');
export const CATALOG_DIR = join(LANDING, 'catalog');
const SKILLS_REPO = 'BaranziniLab/biorouter-skills';
const APP_REPO = 'BaranziniLab/biorouter';
// Advance this pin only after an app release ships any newly listed private keys.
// Once the pin is at or above RECORDS_TIER_AT_INSTALL_SINCE, it no longer has to.
const RELEASED_PRIVATE = {
  tag: 'v1.94.7',
  commit: 'd282e2d78679e083f9ddd32d8a8214e08d28fec1',
};
// The first app release that records a marketplace row's tier in its install
// receipt (Brief 11): every app from it on reads a private row's tier from the
// registry at install and keeps it, so a new private row is Private from its
// first install without a compiled key. Null until that release ships; set it
// to that release's tag, then advance RELEASED_PRIVATE to it or later.
export const RECORDS_TIER_AT_INSTALL_SINCE = null;
const RELEASE_TAG = /^v?(\d+)\.(\d+)\.(\d+)$/;
const SKILL_DOWNLOAD = (id) => `https://github.com/${SKILLS_REPO}/releases/download/skill-${id}/${id}.zip`;
const SHA = /^[0-9a-f]{40}$/;
const SHA256 = /^[0-9a-f]{64}$/;
const SEMVER = /^\d+\.\d+\.\d+(\+[0-9A-Za-z.-]+)?$/;
const GROUPS = new Set(['ucsf', 'tools', 'adapters']);
/** The provenance format extensions.json and skills.json are in; jobs.json stays 1. */
export const CATALOG_FORMAT = 2;
/** The rules file, here and in biorouter-skills (shared verbatim, compared by --skills-repo and --remote). */
export const RULES_PATH = 'landing/scripts/lib/catalog-rules.mjs';
export const SKILLS_RULES_PATH = 'scripts/lib/catalog-rules.mjs';
/** catalog.json is 1.1 MB in format 2; git's output buffer defaults to 1 MiB (ENOBUFS). */
const GIT_MAX_BUFFER = 64 * 1024 * 1024;
const CATEGORY_LABEL = { core: 'Core', developer: 'Developer', biomedical: 'Biomedical' };

// ---------------------------------------------------------------- inputs

/**
 * The catalogs. credentials.json is null when the file is absent, which the
 * credentials rule reports; the other three are required.
 */
export function loadCatalogs(dir = CATALOG_DIR) {
  const read = (name) => JSON.parse(readFileSync(join(dir, name), 'utf8'));
  const credentials = existsSync(join(dir, CREDENTIALS_FILE)) ? read(CREDENTIALS_FILE) : null;
  return { extensions: read('extensions.json'), skills: readSkillsCatalog(dir), jobs: read('jobs.json'), credentials };
}

/**
 * The keys registry v2 holds, and the only keys registry.json may carry. The
 * app's RawRegistry, RawExtension and RawSkill (crates/biorouter/src/
 * marketplace.rs) are deny_unknown_fields, so a key outside these lists makes
 * every released app reject the whole live registry. New item data goes in
 * landing/declarations.json.
 */
export const REGISTRY_V2_KEYS = Object.freeze({
  registry: Object.freeze(['version', 'source', 'institutions', 'extensions', 'skills']),
  extension: Object.freeze([
    'id',
    'name',
    'organization',
    'version',
    'description',
    'tags',
    'github',
    'download',
    'filename',
    'license',
    'privacy',
    'extension_name',
    'affiliation',
  ]),
  skill: Object.freeze(['id', 'name', 'category', 'type', 'description', 'tags', 'keywords', 'download', 'filename', 'license']),
});

/** registry-keys: a key registry v2 does not hold, at the top, on a card or on a skill. */
export function registryKeyFailures(registry) {
  const out = [];
  const unknown = (obj, allowed) => (obj && typeof obj === 'object' ? Object.keys(obj).filter((k) => !allowed.includes(k)) : []);
  const say = (subject, where, key) =>
    out.push(
      failure(
        'registry-keys',
        subject,
        `${where} carries "${key}", which registry v2 does not hold; every released app would reject the whole registry. Item data goes in ${DECLARATIONS_PATH}`
      )
    );
  for (const k of unknown(registry, REGISTRY_V2_KEYS.registry)) say(`registry:${k}`, 'registry.json', k);
  for (const e of registry?.extensions ?? []) {
    for (const k of unknown(e, REGISTRY_V2_KEYS.extension)) say(`extension:${e.id}:${k}`, `the extension card ${e.id}`, k);
  }
  for (const s of registry?.skills ?? []) {
    for (const k of unknown(s, REGISTRY_V2_KEYS.skill)) say(`skill:${s.id}:${k}`, `the skill card ${s.id}`, k);
  }
  return out;
}

/**
 * credentials-approved: the credentials rows the owner approved, one digest
 * each (credentialRowDigest in lib/declarations.mjs, a SHA-256 over the row's
 * stores and token_commands as declarations.json publishes them). Each row
 * makes the secret guard of released apps refuse a read of every store it
 * lists, and the app keeps its token commands for refusals to come, so
 * credentials.json carries only the rows whose stores the guard's compiled
 * floor already refused before they moved to data
 * (docs/extensions/baam-catalog.md#declarations). Adding a row adds a refusal
 * and removing or weakening one lowers a refusal: both are the owner's
 * decision, and after it the digest the check prints is added here or taken
 * out. A row's id and used_by refuse nothing, so they are not in the digest:
 * used_by changes whenever an item that needs the row is added or removed, and
 * that needs no decision. Digests rather than ids, so this list names no item.
 */
export const APPROVED_CREDENTIAL_ROWS = Object.freeze([
  '9c4989b83e0321d1c12433709c31e302a9c13253800a8af4e297cdf39893b206',
  '13e0f8a677b9738ac52d6d20edcc6bcea768529e907783f555cd0f50931ed94c',
  'a51bfc26bd5bd00f714f277b1b5b1961a8ac566c621d81a689ea4cd2ca5c8027',
]);

/**
 * credentials-approved: every credentials row's digest is in `approved`, and
 * every approved digest matches a row, so a changed store or token command
 * reports both. A row the floors refuse is left to the credentials rule: the
 * build never publishes it, so it has no published form to digest. Subjects:
 * unapproved:<id>, the id as the data gives it, and unmatched:<digest>.
 */
export function credentialsApprovalFailures(credentials, approved = APPROVED_CREDENTIAL_ROWS) {
  const out = [];
  const want = new Set(approved);
  const found = new Set();
  const rows = Array.isArray(credentials?.rows) ? credentials.rows : [];
  for (const row of rows) {
    if (credentialRowRefusal(row) !== null) continue;
    const digest = credentialRowDigest(row);
    found.add(digest);
    if (want.has(digest)) continue;
    out.push(
      failure(
        'credentials-approved',
        `unapproved:${row.id}`,
        `credentials row ${row.id} (digest ${digest}) is not an approved row. Each credentials row is a refusal in released apps: their secret guard refuses a read of every store it lists, so a new or changed row needs an owner decision. After the decision, add ${digest} to APPROVED_CREDENTIAL_ROWS in landing/scripts/check-catalog.mjs (docs/extensions/baam-catalog.md#declarations)`
      )
    );
  }
  for (const digest of want) {
    if (found.has(digest)) continue;
    out.push(
      failure(
        'credentials-approved',
        `unmatched:${digest}`,
        `the approved credentials row digest ${digest} matches no row of ${CREDENTIALS_FILE}. A removed or changed row lowers a refusal the secret guard of released apps already had, which needs an owner decision. After the decision, take ${digest} out of APPROVED_CREDENTIAL_ROWS in landing/scripts/check-catalog.mjs; a changed row also reports its new digest`
      )
    );
  }
  return out;
}

/**
 * credentials, credentials-approved and declarations. declarationsText:
 * undefined skips the committed-copy half (build-registry.mjs compares it
 * itself); null means the file is absent. The approval runs either way, so
 * build-registry.mjs, which passes no declarationsText, refuses an unapproved
 * row before it writes anything.
 */
export function declarationFailures(catalogs, declarationsText) {
  const out = [];
  const { extensions: extCat, skills: skillCat, credentials } = catalogs;
  if (credentials === null || credentials === undefined) {
    out.push(failure('credentials', 'missing', `landing/catalog/${CREDENTIALS_FILE} is missing; it holds the credential rows of ${DECLARATIONS_PATH}`));
  } else {
    const ids = new Set([...(extCat?.items ?? []), ...(skillCat?.items ?? [])].map((r) => r.id));
    for (const f of credentialsSourceFailures(credentials, ids)) out.push(failure('credentials', f.subject, f.message));
  }
  out.push(...credentialsApprovalFailures(credentials));
  if (declarationsText === undefined) return out;
  if (declarationsText === null) {
    out.push(failure('declarations', 'missing', `${DECLARATIONS_PATH} is missing; run node landing/scripts/build-registry.mjs`));
    return out;
  }
  const parsed = parseDeclarations(declarationsText);
  if (parsed.refused) {
    out.push(failure('declarations', 'parse', `${DECLARATIONS_PATH} would not load in the app (${parsed.refused}); run node landing/scripts/build-registry.mjs`));
    return out;
  }
  for (const d of parsed.dropped) {
    out.push(failure('declarations', `dropped:${d.field}:${d.key}`, `${DECLARATIONS_PATH}: the app would drop the ${d.field} row ${d.key} (${d.reason})`));
  }
  let built = null;
  try {
    built = serializeDeclarations(buildDeclarations({ extensions: extCat, credentials, skills: skillCat }));
  } catch {
    // The row and credentials rules above already name what the build refuses.
  }
  if (built !== null && built !== declarationsText) {
    out.push(failure('declarations', 'stale', `${DECLARATIONS_PATH} is not what the BAAM catalogs build; run node landing/scripts/build-registry.mjs`));
  }
  return out;
}

/** The table the Rust crate compiles in; its own tests validate it fully. */
export const RENAMES_FILE = 'crates/biorouter/src/config/extension_renames.json';

/**
 * The extension id rename map, [{ from, to }], read from this repository. Both
 * names are already name_to_key keys. The Rust crate refuses a malformed table
 * in its tests; this only refuses what would make the catalog rule meaningless.
 */
export function loadRenames(repo = REPO_ROOT) {
  const table = JSON.parse(readFileSync(join(repo, RENAMES_FILE), 'utf8'));
  if (table?.version !== 1 || !Array.isArray(table.renames)) {
    throw new Error(`${RENAMES_FILE}: expected "version": 1 and a "renames" list`);
  }
  return table.renames.map((r, i) => {
    if (typeof r?.from !== 'string' || typeof r?.to !== 'string' || !r.from || !r.to) {
      throw new Error(`${RENAMES_FILE}: rename ${i} needs a "from" and a "to"`);
    }
    const { from, to, previous_ids: previousIds = [] } = r;
    if (!Array.isArray(previousIds) || previousIds.some((id) => typeof id !== 'string' || !id)) {
      throw new Error(`${RENAMES_FILE}: rename ${i} needs an array of historical IDs`);
    }
    return { from, to, ...(previousIds.length ? { previous_ids: previousIds } : {}) };
  });
}

/** Rust's name_to_key: whitespace stripped, lowercased. The rename map is keyed by it. */
const extensionKey = (name) => String(name ?? '').replace(/\s+/g, '').toLowerCase();

/**
 * Biorouter's own skill, bundle and extension names, read from this repository
 * the way biorouter-skills scripts/builtin-names.mjs reads them, so a BAAM item
 * can never take a name Biorouter ships (rule D2).
 */
export function readBuiltins(repo = REPO_ROOT) {
  const text = (p) => readFileSync(join(repo, p), 'utf8');
  const skillsRs = text('crates/biorouter/src/agents/skills_extension.rs');
  const soulRs = text('crates/biorouter/src/knowledge/soul.rs');
  const glyph = text('ui/desktop/src/utils/toolGlyph.ts');
  const arrayNames = (src, ident) => {
    const start = src.indexOf(`pub static ${ident}`);
    if (start === -1) throw new Error(`${ident} not found in skills_extension.rs`);
    const end = src.indexOf('];', start);
    return [...src.slice(start, end).matchAll(/\(\s*"([a-z0-9-]+)",\s*include_str!/g)].map((m) => m[1]);
  };
  const constValue = (src, ident) => {
    const m = src.match(new RegExp(`pub const ${ident}: &str = "([^"]+)"`));
    if (!m) throw new Error(`${ident} not found`);
    return m[1];
  };
  const skills = [
    ...arrayNames(skillsRs, 'BUILTIN_SKILLS'),
    ...arrayNames(skillsRs, 'KNOWLEDGE_SKILLS'),
    constValue(soulRs, 'SOUL_SKILL_DIR'),
  ];
  const dir = join(repo, 'crates/biorouter/src/agents/builtin_skills');
  for (const f of readdirSync(dir).filter((n) => !n.startsWith('.'))) {
    if (!skills.includes(f)) throw new Error(`builtin_skills/${f} is not in BUILTIN_SKILLS or KNOWLEDGE_SKILLS`);
  }
  const keysAt = glyph.indexOf('export const BUILT_IN_EXTENSION_KEYS');
  const labelsAt = glyph.indexOf('const DISPLAY_KEY_ALIASES');
  if (keysAt === -1 || labelsAt === -1) throw new Error('toolGlyph.ts no longer declares BUILT_IN_EXTENSION_KEYS and DISPLAY_KEY_ALIASES');
  const keys = [...glyph.slice(keysAt, glyph.indexOf(']);', keysAt)).matchAll(/'([a-z_]+)'/g)]
    .map((m) => m[1])
    .filter((k) => k !== 'platform' && k !== 'workflow');
  const labels = [...glyph.slice(labelsAt, glyph.indexOf('] as const', labelsAt)).matchAll(/\['([^']+)', '[a-z_]+'\]/g)].map((m) => m[1]);
  return {
    skills: [...new Set(skills)].sort(),
    bundles: [constValue(skillsRs, 'KNOWLEDGE_BUNDLE')],
    extensions: [...new Set([...keys, ...labels])].sort(),
  };
}

const attr = (tag, name) => {
  const m = tag.match(new RegExp(`\\s${name}="([^"]*)"`));
  return m ? m[1] : null;
};

/** data-version of every skill card, keyed by the id its download names. */
export function skillCardVersions(html) {
  const out = new Map();
  for (const m of html.matchAll(/<div class="skill-card(?: [^"]*)?"[^>]*>/g)) {
    const rest = html.slice(m.index, m.index + 6000);
    const dl = rest.match(/releases\/download\/skill-([a-z0-9-]+)\//);
    if (!dl) continue;
    const id = dl[1];
    const featured = /\bis-feat\b/.test(m[0]);
    const v = attr(m[0], 'data-version');
    if (!out.has(id)) out.set(id, []);
    out.get(id).push({ version: v, featured });
  }
  return out;
}

/** The Moved and retired list: one <li data-moved-id> per superseded or retired item. */
export function movedEntries(html) {
  const at = html.indexOf('id="baam-moved"');
  if (at === -1) return null;
  const end = html.indexOf('</details>', at);
  const block = html.slice(at, end === -1 ? undefined : end);
  return [...block.matchAll(/<li\b[^>]*>/g)].map((m) => ({
    id: attr(m[0], 'data-moved-id'),
    kind: attr(m[0], 'data-moved-kind'),
    to: attr(m[0], 'data-moved-to'),
  }));
}

/** The counts the page states before baam.js runs. */
export function pageCounts(html) {
  const num = (id) => {
    const m = html.match(new RegExp(`id="${id}">(\\d+)`));
    return m ? Number(m[1]) : null;
  };
  const packaged = html.match(/<span class="sub-note">(\d+) packaged skills<\/span>/);
  const all = html.match(/<h2>All extensions<\/h2><span class="n">(\d+)<\/span>/);
  return {
    'tab-count-extensions': num('tab-count-extensions'),
    'tab-count-skills': num('tab-count-skills'),
    'count-adapters': num('count-adapters'),
    'count-core': num('count-core'),
    'count-dev': num('count-dev'),
    'count-bio': num('count-bio'),
    'packaged skills note': packaged ? Number(packaged[1]) : null,
    'All extensions': all ? Number(all[1]) : null,
  };
}

// ---------------------------------------------------------------- rule items

export function skillRuleItems(catalog) {
  const items = [];
  for (const row of catalog?.items ?? []) {
    const ref = `skill:${row.id}`;
    items.push({
      ref, catalog: 'skills', kind: row.kind, id: row.id, display_name: row.display_name,
      status: row.status, aliases: row.aliases ?? [], job: row.job, distinct_from: row.distinct_from ?? [],
      text: [row.display_name, row.summary ?? '', ...(row.keywords ?? [])],
    });
    for (const [folder, entry] of Object.entries(row.components ?? {})) {
      items.push({
        ref: `component:${row.id}/${folder}`, catalog: 'skills', kind: 'component', id: `${row.id}/${folder}`,
        name: entry.name ?? folder, display_name: entry.name ?? folder,
        status: row.status === 'active' ? entry.status : row.status === 'retired' ? 'retired' : entry.status,
        aliases: [], job: entry.job, distinct_from: entry.distinct_from ?? [], parent: ref,
        text: [entry.name ?? folder],
      });
    }
  }
  return items;
}

/** The "Replaces <name>." sentences of a card description (rule D4's wording). */
export const withoutRedirectSentences = (text) => String(text).replace(/\s*Replaces (?:\S+ )*?\S*Agent\.(?=\s|$)/g, '');

export function extensionRuleItems(catalog) {
  const items = [];
  for (const row of catalog?.items ?? []) {
    const ref = `extension:${row.id}`;
    items.push({
      ref, catalog: 'extensions', kind: 'extension', id: row.id, display_name: row.display_name,
      status: row.status, aliases: row.aliases ?? [], job: row.job, distinct_from: row.distinct_from ?? [],
      // A "Replaces X." sentence is redirect metadata that rule D4 reads off the
      // card; it says nothing about the job, so the look-alike screen (D3) does
      // not read it. Left in, the word "replaces" is shared by every renamed row.
      text: [row.display_name, withoutRedirectSentences(row.summary ?? ''), ...(row.keywords ?? [])],
    });
    for (const b of row.bundled_skills ?? []) {
      items.push({
        ref: `bundled:${row.id}/${b.name}`, catalog: 'extensions', kind: 'bundled-skill', id: b.name,
        display_name: b.name, status: row.status, aliases: [], job: b.job, distinct_from: [], parent: ref,
        method_skill: b.method_skill ?? null, text: [b.name],
      });
    }
  }
  return items;
}

// ---------------------------------------------------------------- the check

const failure = (rule, subject, message, refs = []) => ({ rule, subject, message, refs });
const sameList = (a, b) => JSON.stringify([...(a ?? [])].sort()) === JSON.stringify([...(b ?? [])].sort());
const statusTarget = (status) => (status.startsWith('superseded_by:') ? status.slice('superseded_by:'.length) : '');
const filled = (x) => typeof x === 'string' && x.trim().length > 0;
const HTTP_URL = /^https?:\/\/\S+$/;

// ---------------------------------------------------------------- PV15

/** The uses that let a third-party extension's line say "Runs X" or "Bridges to X" about its lead source. */
const RUN_OR_BRIDGE_USES = Object.freeze([...RUN_USES, ...BRIDGE_USES]);
/** The uses of an outside source an adapted or third-party extension is made of (the campaign checker's set). */
const MATCH_USES = Object.freeze(['text', 'code', 'data', 'bundled', 'bundled-modified', 'launched']);

/**
 * PV15, over the extension rows (format 2). Subjects:
 *
 *   run:<id>                 a third-party row with no outside upstream it bundles,
 *                            launches or forwards calls to (RUN_USES, BRIDGE_USES):
 *                            its line would say "Runs X" or "Bridges to X" about a
 *                            source it only copies from or depends on
 *   match:<id>               an adapted or third-party row with no outside upstream
 *                            whose use is text, code, data, bundled, bundled-modified
 *                            or launched
 *   entry:<id>:<source>      a bundled, bundled-modified or launched upstream without
 *                            a display or repo, a licence, a credit or a what, or with
 *                            neither a version nor a commit
 *   data:<id>:<name>         a data or service entry with no name, no http(s) url or
 *                            no terms, or terms that wait on the owner ("Pending the
 *                            owner"); terms that were not read ("Not read") are a
 *                            warning of the row rules instead
 *   field:<id>:third_party   a row that still carries third_party (format 2 records
 *                            it in source.upstreams)
 *   card-credit:<id>         an active row whose summary or card.description
 *                            carries credit wording PV13 does not catch: the
 *                            shared CARD_CREDIT_PATTERN (catalog-rules.mjs, the
 *                            file biorouter-skills shares verbatim) knows no
 *                            extension line, so "Runs X by Y (L); extension by
 *                            the Baranzini Lab.", "Bridges to X by Y", an origin
 *                            sentence or any row's line lead (lineLead) is
 *                            caught here, with the page's words (creditWording)
 *
 * Every row is read, active or not, except card-credit, which reads the active
 * rows as PV13 does.
 */
export function ruleExtensionCredits(rows) {
  const out = [];
  const phrases = [...new Set((Array.isArray(rows) ? rows : [])
    .map((r) => lineLead(creditLine(r, { catalog: 'extensions' })).replace(/\s+/g, ' ').toLowerCase())
    .filter((lead) => lead.length >= 12))];
  for (const row of Array.isArray(rows) ? rows : []) {
    const id = row?.id;
    const f = (subject, message) => out.push(failure('PV15', subject, `extension ${id}: ${message}`, [`extension:${id}`]));
    const src = row?.source ?? {};
    const ups = Array.isArray(src.upstreams) ? src.upstreams : [];
    const outside = (uses) => ups.filter((u) => !isLabOwned(u) && usesOf(u).some((x) => uses.includes(x)));
    if (src.origin === 'third-party' && !outside(RUN_OR_BRIDGE_USES).length) {
      f(`run:${id}`, `is third-party, but no outside upstream is bundled, launched or hosted (${RUN_OR_BRIDGE_USES.join(', ')}), so its line would say "Runs" about a source it does not run; record the use of the program it runs`);
    }
    if ((src.origin === 'adapted' || src.origin === 'third-party') && !outside(MATCH_USES).length) {
      f(`match:${id}`, `is ${src.origin}, but no outside upstream supplies text, code or data or is bundled or launched`);
    }
    ups.forEach((u, i) => {
      if (!usesOf(u).some((x) => RUN_USES.includes(x))) return;
      const missing = [];
      if (!filled(u?.display) && !filled(u?.repo)) missing.push('a display or repo');
      if (!filled(u?.licence)) missing.push('a licence');
      if (!filled(u?.credit)) missing.push('a credit');
      if (!filled(u?.what)) missing.push('a what');
      if (!filled(u?.version) && !filled(u?.commit)) missing.push('a version or a commit');
      const key = sourceKey(u) || `#${i}`;
      if (missing.length) f(`entry:${id}:${key}`, `upstream ${key} is ${usesOf(u).join(', ')} but has no ${missing.join(', no ')}`);
    });
    (Array.isArray(src.data_and_services) ? src.data_and_services : []).forEach((d, n) => {
      const problems = [];
      if (!filled(d?.name)) problems.push('no name');
      if (!filled(d?.url) || !HTTP_URL.test(d.url.trim())) problems.push('no http(s) url');
      if (!filled(d?.terms)) problems.push('no terms');
      else if (/^pending the owner\b/i.test(d.terms.trim())) problems.push(`terms that wait on the owner ("${d.terms.trim()}")`);
      const name = filled(d?.name) ? d.name : `#${n}`;
      if (problems.length) f(`data:${id}:${name}`, `data or service ${name}: ${problems.join('; ')}`);
    });
    if (row && Object.hasOwn(row, 'third_party')) f(`field:${id}:third_party`, '`third_party` is retired in format 2; its entries belong in source.upstreams');
    if (row?.status === 'active') {
      // PV13 already fails a text its shared pattern matches; this names the rest.
      const texts = [['summary', row.summary], ['card.description', row.card?.description]].filter(([, t]) => filled(t));
      const hit = texts
        .filter(([, t]) => !CARD_CREDIT_PATTERN.test(t))
        .map(([where, t]) => [where, creditWording(t, phrases)[0]])
        .find(([, h]) => h);
      if (hit) f(`card-credit:${id}`, `${hit[0]} carries credit wording ("${hit[1]}"); the credit line is generated, so take it out of summary and card.description`);
    }
  }
  return out;
}

// ---------------------------------------------------------------- PV14

/**
 * PV14: the page's credit lines (creditPageProblems in lib/credits.mjs:
 * "card:<kind>:<id>", "card-id:<kind>:<offset>", "shelf:<shelf id>", "footer",
 * "stray" (a curator class on a card or outside a shelf or the footer, or an
 * item-credit class outside a card, counted page-wide), "text:<excerpt>", and
 * "page" when the page lacks a landmark the finders need); when `detailsText`
 * (landing/baam-details.js) is given, "details:<excerpt>" for credit wording in
 * the panel data (detailsCredit); and, when `creditsTexts` is given
 * ({ <CREDITS_PATHS entry>: text or null }), "file:<path>" for a copy that is
 * missing or not byte-equal to serializeCredits(buildCredits(...)), and
 * "entry:<kind>:<id>" for an active row with no entry in the parsed
 * landing/credits.json.
 */
export function ruleCredits({ html, extensions, skills, creditsTexts = null, detailsText = null }) {
  const out = [];
  const expected = buildCredits({ extensions, skills });
  let page;
  try {
    page = creditPageProblems(html, expected);
  } catch (e) {
    page = [{ subject: 'page', message: `landing/baam.html cannot be read for its credit lines: ${e.message}` }];
  }
  for (const p of page) out.push(failure('PV14', p.subject, p.message));
  if (detailsText !== null && detailsText !== undefined) {
    for (const hit of detailsCredit(detailsText, expected)) {
      out.push(failure('PV14', `details:${hit}`, `landing/baam-details.js says "${hit}"; an opened panel shows that text beside its generated Provenance and credits row, so take the credit out of it`));
    }
  }
  if (!creditsTexts) return out;
  const want = serializeCredits(expected);
  for (const path of CREDITS_PATHS) {
    const text = creditsTexts[path] ?? null;
    if (text === null) out.push(failure('PV14', `file:${path}`, `${path} is missing; run node landing/scripts/build-registry.mjs`));
    else if (text !== want) out.push(failure('PV14', `file:${path}`, `${path} differs from what the catalogs give (buildCredits); run node landing/scripts/build-registry.mjs`));
  }
  let published = null;
  try {
    published = JSON.parse(creditsTexts[CREDITS_PATHS[0]] ?? 'null');
  } catch {
    published = null;
  }
  if (published && typeof published === 'object') {
    for (const [kind, cat] of [['extensions', extensions], ['skills', skills]]) {
      const map = published[kind] && typeof published[kind] === 'object' ? published[kind] : {};
      for (const row of (cat?.items ?? []).filter((r) => r.status === 'active')) {
        if (!Object.hasOwn(map, row.id)) out.push(failure('PV14', `entry:${kind}:${row.id}`, `${CREDITS_PATHS[0]} has no ${kind} entry for the active row ${row.id}`));
      }
    }
  }
  return out;
}

/**
 * The local id renames, held to the rows (docs/extensions/extension-renames.md).
 * A row is renamed when its id or its manifest_name is a rename's `from`; it
 * must then say so in renamed_locally_to and carry the new id in aliases,
 * whatever its status, because the record outlives the turn-on that supersedes
 * the row. A row that states renamed_locally_to must match a rename in the map.
 */
export function renameFailures(extRows, renames) {
  const out = [];
  const f = (sub, row, msg) => out.push(failure('rename', `${sub}:${row.id}`, `extension ${row.id}: ${msg}`, [`extension:${row.id}`]));
  const keysOf = (row) => [...new Set([extensionKey(row.id), extensionKey(row.manifest_name)].filter(Boolean))];
  for (const row of extRows) {
    const keys = keysOf(row);
    const mine = renames.filter((r) => [r.from, ...(r.previous_ids ?? [])].some((id) => keys.includes(id)));
    if (mine.length > 1) {
      f('ambiguous', row, `the rename map renames both ${mine.map((r) => r.from).join(' and ')}, which name this one row`);
      continue;
    }
    const [rename] = mine;
    const claimed = row.renamed_locally_to;
    if (rename) {
      if (claimed !== rename.to) {
        f('renamed-to', row, `${RENAMES_FILE} renames ${rename.from} to ${rename.to}, but the row's renamed_locally_to is ${claimed === undefined ? '(absent)' : JSON.stringify(claimed)}; set it to "${rename.to}"`);
      }
      if (!(row.aliases ?? []).includes(rename.to)) {
        f('alias', row, `${RENAMES_FILE} renames ${rename.from} to ${rename.to}, but "${rename.to}" is not in the row's aliases`);
      }
    }
    if (claimed !== undefined && !renames.some((r) => [r.from, ...(r.previous_ids ?? [])].some((id) => keys.includes(id)) && r.to === claimed)) {
      f('unmapped', row, `renamed_locally_to is ${JSON.stringify(claimed)}, but ${RENAMES_FILE} holds no rename of ${keys.join(' or ')} to it; add the rename there first`);
    }
  }
  return out;
}

/**
 * registry: { extensions, skills } as build-registry.mjs builds it.
 * html: landing/baam.html. catalogs: loadCatalogs(). builtins: readBuiltins().
 * creditsTexts (optional): { 'landing/credits.json': text | null,
 * 'ui/desktop/src/components/baam/credits.fallback.json': text | null }, the
 * committed copies PV14 compares (CREDITS_PATHS); the CLI reads them, and
 * build-registry.mjs passes none.
 * detailsText (optional): landing/baam-details.js, the panel data PV14 scans
 * for credit wording; the CLI and a real build-registry.mjs run pass it.
 * declarationsText (optional): the committed landing/declarations.json (null
 * when absent); the CLI passes it, build-registry.mjs compares it itself.
 * renames: loadRenames(), read from this repository when left out.
 * Returns { errors, warnings, accepted, counts }.
 */
export function checkCatalogs({
  registry,
  html,
  catalogs,
  builtins,
  creditsTexts = null,
  detailsText = null,
  declarationsText = undefined,
  renames = loadRenames(),
}) {
  const raw = [];
  const warnings = [];
  const { extensions: extCat, skills: skillCat, jobs } = catalogs;

  // Shapes.
  if (extCat?.format !== CATALOG_FORMAT) {
    raw.push(failure('shape', 'format:extensions', `extensions.json must have "format": ${CATALOG_FORMAT} (it has ${JSON.stringify(extCat?.format)})`));
  }
  if (skillCat?.format !== CATALOG_FORMAT) {
    raw.push(failure('shape', 'format:skills', `skills.json must have "format": ${CATALOG_FORMAT} (it has ${JSON.stringify(skillCat?.format)}); mirror a format 2 catalog.json with landing/scripts/sync-skill-catalog.mjs`));
  }
  if (jobs?.format !== 1) raw.push(failure('shape', 'format:jobs', 'jobs.json must have "format": 1'));
  if (!SHA.test(skillCat?.source_commit ?? '')) {
    raw.push(failure('mirror', 'source-commit', 'skills.json has no source_commit; write it with landing/scripts/sync-skill-catalog.mjs'));
  }
  if (jobs && (jobs.similarity_threshold !== DEFAULT_SIMILARITY_THRESHOLD ||
      jobs.component_similarity_threshold !== DEFAULT_COMPONENT_SIMILARITY_THRESHOLD ||
      JSON.stringify(jobs.generic_words) !== JSON.stringify([...DEFAULT_GENERIC_WORDS]))) {
    raw.push(failure('jobs', 'rules-drift', 'jobs.json similarity_threshold, component_similarity_threshold or generic_words differ from landing/scripts/lib/catalog-rules.mjs; change both together'));
  }
  for (const addition of skillCat?.appAdditions ?? []) {
    try {
      pinnedSkillRow(skillCat, addition);
    } catch (e) {
      raw.push(failure('mirror', `addition:${addition.id}`, e.message));
    }
  }
  const extRows = extCat?.items ?? [];
  const skillRows = skillCat?.items ?? [];
  const seen = new Set();
  for (const r of extRows) {
    const s = (sub, msg) => raw.push(failure('row', `${sub}:${r.id}`, `extension ${r.id}: ${msg}`, [`extension:${r.id}`]));
    if (seen.has(r.id)) s('duplicate', 'two rows have this id');
    seen.add(r.id);
    if (!GROUPS.has(r.group)) s('group', `group "${r.group}" is not ucsf, tools or adapters`);
    if (!SEMVER.test(r.version ?? '')) s('version', `version "${r.version}" is not semver`);
    if (!Array.isArray(r.history) || r.history.at(-1)?.version !== r.version) s('history', `the last history entry is not the row's version ${r.version}`);
    if (r.status === 'retired' && !r.retired?.reason) s('retired', 'a retired row says why in retired.reason');
    if (Object.hasOwn(r, 'min_biorouter') && !isPlainVersion(r.min_biorouter)) {
      s('min_biorouter', `min_biorouter ${JSON.stringify(r.min_biorouter)} is not a plain MAJOR.MINOR.PATCH version`);
    }
    if (r.status === 'active') {
      const rel = r.release ?? {};
      if (!rel.legacy_tag && rel.tag !== `v${r.version}`) s('release-tag', `release.tag must be "v${r.version}" (tags are plain vX.Y.Z)`);
      if (!SHA256.test(rel.sha256 ?? '')) s('release-sha', 'release.sha256 is missing; take it from the release SHA256SUMS');
      if (r.privacy !== 'public' && r.privacy !== 'private') s('privacy', `privacy "${r.privacy}" is not public or private`);
    }
  }
  raw.push(...renameFailures(extRows, renames));

  // Registry ↔ catalog: extensions.
  const cards = new Map((registry?.extensions ?? []).map((e) => [e.id, e]));
  const activeExt = extRows.filter((r) => r.status === 'active');
  for (const e of registry?.extensions ?? []) {
    const r = extRows.find((x) => x.id === e.id);
    if (!r || r.status !== 'active') {
      raw.push(failure('card', `ext-unlisted:${e.id}`, `the card ${e.id} has no active row in landing/catalog/extensions.json`));
    }
  }
  for (const r of activeExt) {
    const e = cards.get(r.id);
    const f = (sub, msg) => raw.push(failure('card', `${sub}:${r.id}`, `extension ${r.id}: ${msg}`, [`extension:${r.id}`]));
    if (!e) {
      f('ext-missing', 'is active in the catalog but has no card in landing/baam.html');
      continue;
    }
    if (e.name !== r.display_name) f('name', `the card says "${e.name}", the catalog "${r.display_name}"`);
    const adapters = /BRXT/i.test(e.organization ?? '');
    const group = adapters ? 'adapters' : (e.affiliation ?? []).includes('ucsf') ? 'ucsf' : 'tools';
    if (group !== r.group) f('group', `the card sits in ${group}, the catalog says ${r.group}`);
    if (e.license !== r.licence) f('licence', `the card says ${e.license}, the catalog ${r.licence}`);
    if (e.privacy !== r.privacy) f('privacy', `the card says ${e.privacy}, the catalog ${r.privacy}`);
    const cardAff = e.affiliation ?? null;
    if (JSON.stringify(cardAff) !== JSON.stringify(r.affiliation ?? null)) {
      f('affiliation', `the card declares ${JSON.stringify(cardAff)}, the catalog ${JSON.stringify(r.affiliation ?? null)}`);
    }
    if (e.version !== `v${r.version}`) f('version', `the card shows ${e.version}, the catalog ${r.version}`);
    const rel = r.release ?? {};
    const want = `https://github.com/${r.repository}/releases/download/${encodeURIComponent(rel.tag ?? '')}/${rel.asset}`;
    if (e.download !== want) f('download', `the card downloads ${e.download}, the catalog names ${want}`);
    if ((r.summary ?? '') !== e.description) f('summary', 'summary differs from the card description (run the catalog sync in docs/extensions/baam-catalog.md)');
    if (!sameList(r.keywords, e.tags)) f('keywords', 'keywords differ from the card tags');
  }

  // Skill releases: the update channel (docs/extensions/skill-updates.md).
  // The app downloads a BAAM skill only from skillReleaseAddress(id) and only
  // when the asset's SHA-256 is the declarations row's, so every row with a
  // release must sit at that address, and a superseded row must point at
  // something a person can switch to: an active row, or a skill Biorouter ships.
  const builtinSkills = new Set(builtins?.skills ?? []);
  for (const r of skillRows) {
    const f = (sub, msg) => raw.push(failure('skill-release', `${sub}:${r.id}`, `skill ${r.id}: ${msg}`, [`skill:${r.id}`]));
    const rel = r.release;
    if (!rel) {
      f('missing', 'has no release; every BAAM skill is updated from its release');
      continue;
    }
    if (rel.tag !== `skill-${r.id}`) f('tag', `release.tag is "${rel.tag}", it must be "skill-${r.id}"`);
    if (rel.asset !== `${r.id}.zip`) f('asset', `release.asset is "${rel.asset}", it must be "${r.id}.zip"`);
    if (!SHA256.test(rel.sha256 ?? '')) f('sha', 'release.sha256 is not a lowercase SHA-256');
    if (!isPlainVersion(r.version)) f('version', `version "${r.version}" is not a plain MAJOR.MINOR.PATCH version`);
    const target = statusTarget(String(r.status ?? ''));
    if (target.startsWith('builtin:')) {
      if (!builtinSkills.has(target.slice('builtin:'.length))) f('replacement', `is superseded by ${target}, which Biorouter does not ship`);
    } else if (target) {
      const next = skillRows.find((x) => x.id === target);
      if (!next || next.status !== 'active') f('replacement', `is superseded by ${target}, which is not an active skill, so the app could not switch to it`);
    }
  }
  for (const s of registry?.skills ?? []) {
    if (s.download !== skillReleaseAddress(s.id)) {
      raw.push(failure('skill-release', `download:${s.id}`, `the registry downloads ${s.id} from ${s.download}, not ${skillReleaseAddress(s.id)}`, [`skill:${s.id}`]));
    }
  }

  // Registry ↔ catalog: skills.
  const skillCards = new Map((registry?.skills ?? []).map((s) => [s.id, s]));
  const versions = skillCardVersions(html);
  for (const s of registry?.skills ?? []) {
    const r = skillRows.find((x) => x.id === s.id);
    if (!r || r.status !== 'active') {
      raw.push(failure('card', `skill-unlisted:${s.id}`, `the skill card ${s.id} has no active row in landing/catalog/skills.json`));
    }
  }
  for (const r of skillRows.filter((x) => x.status === 'active')) {
    const s = skillCards.get(r.id);
    const f = (sub, msg) => raw.push(failure('card', `${sub}:${r.id}`, `skill ${r.id}: ${msg}`, [`skill:${r.id}`]));
    if (!s) {
      f('skill-missing', 'is active in the catalog but has no card in landing/baam.html');
      continue;
    }
    if (normalizeName(s.name) !== normalizeName(r.display_name) && !(r.aliases ?? []).includes(s.name)) {
      f('name', `the card says "${s.name}", the catalog "${r.display_name}"`);
    }
    if (s.category !== CATEGORY_LABEL[r.category]) f('category', `the card sits in ${s.category}, the catalog says ${r.category}`);
    if (s.license !== r.licence) f('licence', `the card says ${s.license}, the catalog ${r.licence}`);
    if (s.download !== SKILL_DOWNLOAD(r.id)) f('download', `the card downloads ${s.download}, expected ${SKILL_DOWNLOAD(r.id)}`);
    for (const v of versions.get(r.id) ?? []) {
      if (v.version !== r.version) {
        f(v.featured ? 'featured-version' : 'version', `the ${v.featured ? 'featured ' : ''}card's data-version is ${v.version ?? '(absent)'}, the catalog ${r.version}`);
      }
    }
  }

  // Redirects on the page (D4's page half).
  const byExt = new Map(extRows.map((r) => [r.id, r]));
  for (const r of extRows.filter((x) => x.status.startsWith('superseded_by:'))) {
    const t = cards.get(statusTarget(r.status));
    if (t && !t.description.includes(`Replaces ${r.display_name}`)) {
      raw.push(failure('D4', `card-names-old:${r.id}`, `the card of ${t.id} replaces ${r.display_name} but its description does not say "Replaces ${r.display_name}"`, [`extension:${r.id}`]));
    }
  }
  for (const r of skillRows.filter((x) => x.status.startsWith('superseded_by:') && !x.status.startsWith('superseded_by:builtin:'))) {
    const t = skillCards.get(statusTarget(r.status));
    if (t && !(t.keywords ?? []).includes(r.id)) {
      raw.push(failure('D4', `card-tags-old:${r.id}`, `the card of ${t.id} replaces ${r.id} but its data-tags do not carry "${r.id}", so a search for the old name misses it`, [`skill:${r.id}`]));
    }
  }

  // The Moved and retired list.
  const moved = movedEntries(html);
  const inactive = [
    ...extRows.filter((r) => r.status !== 'active').map((r) => ({ kind: 'extension', r })),
    ...skillRows.filter((r) => r.status !== 'active').map((r) => ({ kind: 'skill', r })),
  ];
  if (moved === null) {
    raw.push(failure('moved', 'missing', 'landing/baam.html has no <details id="baam-moved"> list'));
  } else {
    const key = (kind, id) => `${kind}:${id}`;
    const listed = new Map();
    for (const m of moved) {
      const k = key(m.kind, m.id);
      listed.set(k, (listed.get(k) ?? 0) + 1);
    }
    for (const { kind, r } of inactive) {
      const k = key(kind, r.id);
      const n = listed.get(k) ?? 0;
      if (n !== 1) raw.push(failure('moved', `count:${k}`, `${k} is ${r.status} and must appear exactly once in the Moved and retired list (it appears ${n} times)`));
      const entry = moved.find((m) => m.kind === kind && m.id === r.id);
      if (entry && (entry.to ?? '') !== statusTarget(r.status)) {
        raw.push(failure('moved', `target:${k}`, `${k}: the moved list points at "${entry.to}", the catalog at "${statusTarget(r.status)}"`));
      }
    }
    const want = new Set(inactive.map(({ kind, r }) => key(kind, r.id)));
    for (const m of moved) {
      if (!want.has(key(m.kind, m.id))) raw.push(failure('moved', `extra:${key(m.kind, m.id)}`, `the Moved and retired list names ${key(m.kind, m.id)}, which the catalogs do not list as superseded or retired`));
    }
  }

  // The hand-written counts.
  const adapters = activeExt.filter((r) => r.group === 'adapters').length;
  const activeSkills = skillRows.filter((r) => r.status === 'active');
  const count = (cat) => activeSkills.filter((r) => r.category === cat).length;
  const packaged = activeSkills
    .filter((r) => r.category === 'biomedical')
    .reduce((n, r) => n + Object.values(r.components ?? {}).filter((c) => c.status === 'active').length, 0);
  const counts = {
    'tab-count-extensions': activeExt.length,
    'All extensions': activeExt.length,
    'tab-count-skills': activeSkills.length,
    'count-adapters': adapters,
    'count-core': count('core'),
    'count-dev': count('developer'),
    'count-bio': count('biomedical'),
    'packaged skills note': packaged,
  };
  const onPage = pageCounts(html);
  for (const [k, v] of Object.entries(counts)) {
    if (onPage[k] !== v) raw.push(failure('count', k, `landing/baam.html states ${k} = ${onPage[k]}, the catalogs give ${v}`));
  }

  // The duplicate rules and the gap rule, across both catalogs.
  const all = [...skillRuleItems(skillCat), ...extensionRuleItems(extCat)];
  raw.push(...ruleD1(all, { builtinJobs: jobs?.builtin ?? [] }));
  const ms = methodSkillWarnings(all);
  raw.push(...ms.failures);
  warnings.push(...ms.warnings.filter((w) => w.startsWith('bundled:')));
  // A retired item's id stays reserved (D2), with one written exception: a
  // retired row may pass its name to the active item in the other catalog that
  // took over its job (UCSFHPCAgent's name to the ucsf-hpc skill), stated as
  // retired.name_passes_to on the retired row.
  const rowOf = (ref) => {
    const [kind, id] = ref.split(':');
    return kind === 'extension' ? extRows.find((r) => r.id === id) : kind === 'skill' ? skillRows.find((r) => r.id === id) : null;
  };
  // A renamed extension's old row stays reserved under its old id, and the
  // old id often folds to the very name the new row, or the skill the new
  // row bundles, carries (cdwagent and cdw, adaptyvbiofoundryagent and the
  // bundled adaptyv-biofoundry). D2's own exceptions each take exactly two
  // owners, so a third, the superseded row, failed them. It is covered when
  // its successor is among the owners; what is left must then be one owner,
  // an extension and a skill it bundles, or a skill and extension with distinct
  // IDs and a written boundary.
  function coveredByTheirSuccessor(owners, rowOfRef) {
    const succ = (ref) => {
      const [kind, id] = ref.split(':');
      if (kind !== 'extension') return null;
      const row = rowOfRef(ref);
      return row?.status?.startsWith('superseded_by:') ? `extension:${statusTarget(row.status)}` : null;
    };
    const parentOf = (ref) => (ref.startsWith('bundled:') ? `extension:${ref.slice('bundled:'.length).split('/')[0]}` : null);
    const covered = owners.filter((o) => {
      const t = succ(o);
      return t && owners.some((x) => x === t || parentOf(x) === t);
    });
    if (!covered.length) return false;
    const rest = owners.filter((o) => !covered.includes(o));
    if (rest.length <= 1) return true;
    if (rest.length === 2) {
      if (parentOf(rest[0]) === rest[1] || parentOf(rest[1]) === rest[0]) return true;
      const [a, b] = rest.map(rowOfRef);
      return a?.status === 'active' && b?.status === 'active' &&
        rest[0].split(':')[0] !== rest[1].split(':')[0] && a.id !== b.id && hasBoundary(a, b);
    }
    return false;
  }
  raw.push(
    ...ruleD2(all, builtins).filter((f) => {
      const owners = [...new Set(f.refs)];
      if (coveredByTheirSuccessor(owners, rowOf)) return false;
      if (owners.length !== 2) return true;
      const [a, b] = owners.map(rowOf);
      if (!a || !b) return true;
      const passes = (old, ref) => old.status !== 'active' && old.retired?.name_passes_to === ref;
      return !(passes(a, owners[1]) && b.status === 'active') && !(passes(b, owners[0]) && a.status === 'active');
    })
  );
  // D3 within skills belongs to biorouter-skills, which reads each SKILL.md;
  // the extensions are screened here.
  raw.push(...ruleD3(all.filter((i) => i.kind === 'extension'), {
    threshold: jobs?.similarity_threshold ?? DEFAULT_SIMILARITY_THRESHOLD,
    genericWords: jobs?.generic_words ?? DEFAULT_GENERIC_WORDS,
  }));
  raw.push(...ruleD4(all, builtins));
  const g = ruleG1(all, jobs?.required ?? []);
  raw.push(...g.failures);
  warnings.push(...g.warnings);
  for (const r of extRows) {
    for (const b of r.overlaps_builtin ?? []) {
      if (!b?.builtin || !String(b.boundary ?? '').trim()) {
        raw.push(failure('D1', `overlap-boundary:${r.id}`, `extension ${r.id}: an overlaps_builtin entry needs a builtin and a boundary`));
      }
    }
  }
  if (!byExt.size) raw.push(failure('shape', 'empty:extensions', 'extensions.json lists no extensions'));

  // Provenance and credits. The row rules (PV1 to PV13) read the extension rows
  // only: biorouter-skills runs them on the skill rows, with a provenance
  // baseline this repository does not mirror.
  const prov = ruleProvenance(extRows, { catalogFormat: CATALOG_FORMAT, catalog: 'extensions' });
  raw.push(...prov.failures);
  warnings.push(...prov.warnings);
  raw.push(...ruleExtensionCredits(extRows));
  raw.push(...ruleCredits({ html, extensions: extCat, skills: skillCat, creditsTexts, detailsText }));

  const baseline = [...(extCat?.baseline_violations ?? []), ...(skillCat?.baseline_violations ?? [])];
  const done = [...(extCat?.done_work_packages ?? []), ...(skillCat?.done_work_packages ?? [])];
  const result = applyBaseline(raw, baseline, done);
  // The declarations channel's rules have no baseline: nothing old to accept.
  const channel = [...registryKeyFailures(registry), ...declarationFailures(catalogs, declarationsText)];
  return { errors: [...result.errors, ...channel], warnings, accepted: result.accepted, counts };
}

/** The catalog.json bytes skills.json mirrors: skills.json without its source_commit line. */
export function mirroredBytes(skillsJsonText) {
  return skillsJsonText.replace(/^ {2}"source_commit": "[0-9a-f]{40}",\n/m, '');
}

/**
 * skills.json against catalog.json at source_commit with app holds and any
 * pinned additions applied. A held id upstream does not list is its own failure, subject
 * `hold:<id>`, because a hold on nothing leaves the mirror equal to upstream
 * and so passes the comparison while holding nothing back. `supplementals` maps
 * each addition commit to catalog.json at that commit.
 */
export function compareMirror(label, upstream, local, held = [], additions = [], supplementals = new Map()) {
  const out = heldIdsMissingUpstream(upstream, held).map((id) =>
    failure('mirror', `hold:${id}`, `landing/catalog/app-holds.json holds "${id}", which ${label} does not list; correct the id or delete the hold`));
  let expected;
  try {
    expected = projectSkillsCatalog(upstream, held, additions, supplementals);
  } catch (e) {
    out.push(failure('mirror', `addition:${e.additionId ?? 'invalid'}`, e.message));
    return out;
  }
  if (expected !== mirroredBytes(local)) {
    out.push(failure('mirror', label, `landing/catalog/skills.json differs from ${label}; run landing/scripts/sync-skill-catalog.mjs`));
  }
  return out;
}

/**
 * The rules file is shared verbatim: `local` (landing/scripts/lib/catalog-rules.mjs)
 * must equal `upstream` (biorouter-skills scripts/lib/catalog-rules.mjs at
 * source_commit; null when that commit has none). Rule "mirror", subject "rules".
 */
export function compareRulesMirror(label, upstream, local) {
  if (upstream === null || upstream === undefined) {
    return [failure('mirror', 'rules', `${label} does not exist, so ${RULES_PATH} cannot be checked against it`)];
  }
  if (upstream === local) return [];
  return [failure('mirror', 'rules', `${RULES_PATH} differs from ${label}; copy it with landing/scripts/sync-skill-catalog.mjs (never edit it here)`)];
}

const readOrNull = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : null);

// ---------------------------------------------------------------- PV16

/** The files PV16 reads from each active extension repository's default branch. */
export const PV16_FILES = Object.freeze(['README.md', 'NOTICE', 'manifest.json']);
/** The most PV16 reads of one file, and how long it waits for it. */
export const PV16_MAX_BYTES = 1024 * 1024;
export const PV16_TIMEOUT_MS = 20_000;
/** Requests in flight at once. */
export const PV16_CONCURRENCY = 6;
/** The pauses before the second and the third try of a read that failed for a reason that may not last. */
export const RETRY_PAUSES_MS = Object.freeze([5_000, 20_000]);
/** Extra tries in one run, all reads together, so that an outage is still reported within minutes. */
export const RETRY_ALLOWANCE = 12;
/** The most the mirror comparison reads of one file (catalog.json is 3 MB), and how long it waits for it. */
const MIRROR_MAX_BYTES = 64 * 1024 * 1024;
const MIRROR_TIMEOUT_MS = 60_000;
/** The most redirects PV16 follows for one file, each to an https address. */
export const PV16_MAX_REDIRECTS = 5;
/**
 * The uses that make a source a component the repository's NOTICE must name,
 * with its copyright and licence: every use but hosted. Copied text, code and
 * data ship with the extension as bundled components do (SHIPPED_USES), and a
 * launched program or a dependency is installed with it; a hosted service runs
 * on its publisher's servers, so nothing of it ships.
 */
export const NOTICE_COMPONENT_USES = Object.freeze([...SHIPPED_USES, 'launched', 'dependency']);
/** The README heading the generated section starts with (the kit's SECTION_HEADING). */
export const PROVENANCE_HEADING = '## Provenance and credits';
const REPO_NAME = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/;

/**
 * The address of `file` in the extension's repository, on its default branch
 * (raw.githubusercontent.com reads HEAD as the default branch), or at `ref`. An
 * extension built from a folder of its repository (EXTENSION_NOTICE_PATHS in
 * lib/credits.mjs: gptr Agent's mcp-bridge/) is read in that folder. Null for a
 * row whose repository is not "owner/name".
 */
export function extensionRepoFileUrl(row, file, ref = 'HEAD') {
  const repo = typeof row?.repository === 'string' ? row.repository.trim() : '';
  if (!REPO_NAME.test(repo)) return null;
  if (typeof ref !== 'string' || !ref.trim()) return null;
  const notice = Object.hasOwn(EXTENSION_NOTICE_PATHS, row.id) ? EXTENSION_NOTICE_PATHS[row.id] : 'NOTICE';
  const folder = notice.includes('/') ? notice.slice(0, notice.lastIndexOf('/') + 1) : '';
  return `https://raw.githubusercontent.com/${repo}/${ref === 'HEAD' ? 'HEAD' : encodeURIComponent(ref.trim())}/${folder}${file}`;
}

/** The file an extension's icon is, at the top of its .brxt and of the folder it is built from. */
export const EXTENSION_ICON = 'icon.svg';
/** The address of an extension's icon.svg at its released tag, or null without a repository or a tag. */
export function extensionIconUrl(row) {
  const tag = typeof row?.release?.tag === 'string' ? row.release.tag.trim() : '';
  // Never the default branch: the icon PV16 holds to the mirror is the released one.
  return tag && tag !== 'HEAD' ? extensionRepoFileUrl(row, EXTENSION_ICON, tag) : null;
}

const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308]);
const isHttps = (u) => /^https:\/\//i.test(String(u));

/** The one origin a GitHub token is ever sent to. */
export const GITHUB_API_ORIGIN = 'https://api.github.com';

/**
 * The token GitHub API reads are made with: GITHUB_TOKEN, else GH_TOKEN,
 * trimmed; null when neither holds one. Without it every read shares GitHub's
 * limit of 60 unauthenticated requests an hour per address, which a hosted
 * runner's shared address runs out of, so the API answers 403 at random there.
 * The value is never printed.
 */
export function githubApiToken(env = process.env) {
  for (const name of ['GITHUB_TOKEN', 'GH_TOKEN']) {
    const value = typeof env?.[name] === 'string' ? env[name].trim() : '';
    if (value) return value;
  }
  return null;
}

/** True when `url` is on GITHUB_API_ORIGIN exactly (https, default port), with no user or password in it. */
export function isGithubApiUrl(url) {
  let parsed;
  try {
    parsed = new URL(String(url));
  } catch {
    return false;
  }
  return parsed.origin === GITHUB_API_ORIGIN && parsed.username === '' && parsed.password === '';
}

/**
 * What a run shares between its reads for fetchBounded's `retry`. One read of
 * GitHub that fails for a moment then no longer fails the whole check.
 * CHECK_CATALOG_RETRY_PAUSES_MS ("0,0", or empty for no second try) replaces the
 * pauses, for the tests.
 */
export function secondTries({ pausesMs, allowance = RETRY_ALLOWANCE } = {}, env = process.env) {
  const asked = env.CHECK_CATALOG_RETRY_PAUSES_MS;
  const fromEnv = asked?.split(',').filter((ms) => ms.trim() !== '').map(Number);
  return { pausesMs: pausesMs ?? fromEnv ?? RETRY_PAUSES_MS, left: allowance };
}

/** The answers that say "not now": the same request may succeed a moment later. */
const isTransientStatus = (status) => status === 408 || status === 429 || status >= 500;

/**
 * One file over https, read as text and never run: { status: 'ok', text },
 * or { status: 'ok', bytes } (a Uint8Array, undecoded) with `as: 'bytes'`,
 * { status: 'missing' } for a 404, or { status: 'error', message }. At most
 * `maxBytes` are read (a larger body is refused, not cut), and the requests and
 * the body together get `timeoutMs`. Redirects are followed by hand, at most
 * `maxRedirects` of them: each Location is resolved and refused unless it is
 * https, before anything is sent to it, so no hop ever reaches a plain http
 * address.
 *
 * `githubToken` is sent as a bearer token with the first request only, and only
 * when `url` is on GITHUB_API_ORIGIN (isGithubApiUrl): never to another host and
 * never on a redirect hop, wherever the hop points. No error message carries it.
 *
 * With `retry` (secondTries) a read is tried again after a network error, an
 * answer that did not come in time, or HTTP 408, 429 or 5xx. Any other answer is
 * the answer.
 */
export async function fetchBounded(url, { githubToken = null, retry = null, ...options } = {}) {
  const token = typeof githubToken === 'string' ? githubToken.trim() : '';
  const authorization = token && isGithubApiUrl(url) ? `Bearer ${token}` : null;
  let { transient, ...result } = await fetchBoundedUnscrubbed(url, options, authorization);
  for (const pause of retry?.pausesMs ?? []) {
    if (!transient || retry.left <= 0) break;
    retry.left -= 1;
    await new Promise((resume) => setTimeout(resume, pause));
    ({ transient, ...result } = await fetchBoundedUnscrubbed(url, options, authorization));
  }
  if (token && result.status === 'error' && String(result.message).includes(token)) {
    return { ...result, message: String(result.message).split(token).join('<token>') };
  }
  return result;
}

/**
 * One try of fetchBounded; `authorization` is the header value for the first request, or null.
 * Its messages are not scrubbed. `transient: true` marks an error that a second try may not meet.
 */
async function fetchBoundedUnscrubbed(url, { fetchImpl = globalThis.fetch, maxBytes = PV16_MAX_BYTES, timeoutMs = PV16_TIMEOUT_MS, maxRedirects = PV16_MAX_REDIRECTS, as = 'text' } = {}, authorization = null) {
  if (!isHttps(url)) return { status: 'error', message: `${url} is not an https address` };
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const late = () => ({ status: 'error', message: `no complete answer from ${url} within ${timeoutMs} ms`, transient: true });
  let reader = null;
  const stop = () => reader?.cancel().catch(() => {});
  controller.signal.addEventListener('abort', stop);
  try {
    const headers = { accept: 'text/plain, application/json, */*;q=0.1' };
    let current = String(url);
    let resp;
    for (let hops = 0; ; hops += 1) {
      const sent = hops === 0 && authorization ? { ...headers, authorization } : headers;
      resp = await fetchImpl(current, { signal: controller.signal, redirect: 'manual', headers: sent });
      if (!REDIRECT_STATUSES.has(resp.status)) break;
      const location = resp.headers?.get?.('location');
      await resp.body?.cancel().catch(() => {});
      if (!location) return { status: 'error', message: `${current} answered HTTP ${resp.status} with no Location` };
      let next;
      try {
        next = new URL(location, current).href;
      } catch {
        return { status: 'error', message: `${current} redirected to ${JSON.stringify(location)}, which is not an address` };
      }
      if (!isHttps(next)) return { status: 'error', message: `${url} redirected to ${next}, which is not https` };
      if (hops + 1 > maxRedirects) return { status: 'error', message: `${url} took more than ${maxRedirects} redirects` };
      current = next;
    }
    if (resp.url && !isHttps(resp.url)) {
      await resp.body?.cancel().catch(() => {});
      return { status: 'error', message: `${url} redirected to ${resp.url}, which is not https` };
    }
    if (resp.status === 404) {
      await resp.body?.cancel().catch(() => {});
      return { status: 'missing' };
    }
    if (!resp.ok) {
      await resp.body?.cancel().catch(() => {});
      return { status: 'error', message: `${url} answered HTTP ${resp.status}`, transient: isTransientStatus(resp.status) };
    }
    const declared = Number(resp.headers?.get?.('content-length'));
    const tooLarge = { status: 'error', message: `${url} is larger than ${maxBytes} bytes` };
    if (Number.isFinite(declared) && declared > maxBytes) {
      await resp.body?.cancel().catch(() => {});
      return tooLarge;
    }
    const chunks = [];
    let total = 0;
    if (resp.body) {
      reader = resp.body.getReader();
      if (controller.signal.aborted) stop();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        total += value.byteLength;
        if (total > maxBytes) {
          await reader.cancel().catch(() => {});
          return tooLarge;
        }
        chunks.push(value);
      }
    }
    if (controller.signal.aborted) return late();
    const bytes = new Uint8Array(total);
    let at = 0;
    for (const c of chunks) {
      bytes.set(c, at);
      at += c.byteLength;
    }
    if (as === 'bytes') return { status: 'ok', bytes };
    return { status: 'ok', text: new TextDecoder('utf-8').decode(bytes) };
  } catch (e) {
    if (controller.signal.aborted) return late();
    return { status: 'error', message: `could not fetch ${url}: ${e?.message ?? e}`, transient: true };
  } finally {
    clearTimeout(timer);
    controller.signal.removeEventListener('abort', stop);
  }
}

/** Whether version `tag` is at or above version `since`, compared as numbers; false when either is malformed. */
function releaseAtOrAbove(tag, since) {
  const version = (value) => RELEASE_TAG.exec(String(value ?? ''))?.slice(1).map(Number);
  const pin = version(tag);
  const first = version(since);
  if (!pin || !first) return false;
  for (let i = 0; i < pin.length; i += 1) {
    if (pin[i] !== first[i]) return pin[i] > first[i];
  }
  return true;
}

/**
 * Whether release `tag` is at or above release `since`, compared as numbers.
 * A missing or malformed value answers false, which keeps the compiled-key rule.
 */
export function pinRecordsTier(tag, since) {
  return releaseAtOrAbove(tag, since);
}

/** A release the GitHub API gave that is published and stable, under exactly `tag`. */
const isStableRelease = (release, tag) =>
  release?.tag_name === tag && release.draft === false && release.prerelease === false &&
  Number.isFinite(Date.parse(release.published_at));

/**
 * Rule released-floor. The app refuses an install when a row's min_biorouter
 * is above the version that runs (validate_floor in crates/biorouter/src/
 * marketplace.rs), so every floor must name a published stable app release at
 * or below the latest one: else one data push refuses the install on every
 * released app. Every row with a plain-version floor is read, retired ones
 * included, since declarations.json carries them all; a floor that is not a
 * plain version is the shape rule's. No floor, no request. A latest release
 * that cannot be read refuses every floor rather than passing it. Its API
 * reads carry `githubToken` (GITHUB_TOKEN or GH_TOKEN by default), as
 * checkPrivateRelease's do; fetchBounded keeps it from every other host.
 */
export async function checkReleasedFloors(rows, { fetchImpl = globalThis.fetch, githubToken = githubApiToken(), retry = null } = {}) {
  const floored = rows.filter((row) => Object.hasOwn(row, 'min_biorouter') && isPlainVersion(row.min_biorouter));
  if (!floored.length) return [];

  const api = `https://api.github.com/repos/${APP_REPO}`;
  const release = async (url) => {
    const result = await fetchBounded(url, { fetchImpl, maxRedirects: 0, githubToken, retry });
    if (result.status === 'missing') return { missing: true };
    if (result.status !== 'ok') throw new Error(result.message);
    return { release: JSON.parse(result.text) };
  };
  const refuse = (why) => floored.map((row) => failure('released-floor', row.id,
    `extension ${row.id}: min_biorouter ${row.min_biorouter} is unchecked: ${why}`, [`extension:${row.id}`]));

  let latest;
  try {
    const answer = await release(`${api}/releases/latest`);
    if (answer.missing) throw new Error(`${api}/releases/latest names none`);
    const tag = answer.release?.tag_name;
    if (typeof tag !== 'string' || !tag.startsWith('v') || !isPlainVersion(tag.slice(1)) || !isStableRelease(answer.release, tag)) {
      throw new Error(`${JSON.stringify(tag ?? null)} is not a published stable vMAJOR.MINOR.PATCH release`);
    }
    latest = tag;
  } catch (error) {
    return refuse(`could not read the latest published stable app release (${error.message})`);
  }

  const verdicts = new Map();
  for (const floor of new Set(floored.map((row) => row.min_biorouter))) {
    const tag = `v${floor}`;
    if (!releaseAtOrAbove(latest, floor)) {
      verdicts.set(floor, `is above the latest app release ${latest}, so every released app would refuse the install`);
      continue;
    }
    try {
      const answer = await release(`${api}/releases/tags/${tag}`);
      if (answer.missing || !isStableRelease(answer.release, tag)) {
        verdicts.set(floor, `does not name a published stable app release (${tag})`);
      }
    } catch (error) {
      verdicts.set(floor, `could not be verified as a published stable app release (${tag}: ${error.message})`);
    }
  }
  return floored.flatMap((row) => {
    const why = verdicts.get(row.min_biorouter);
    return why ? [failure('released-floor', row.id, `extension ${row.id}: min_biorouter ${row.min_biorouter} ${why}`, [`extension:${row.id}`])] : [];
  });
}

/**
 * The catalog may publish private names after a stable app release ships
 * those same keys. Verify the release and its pinned tag before reading
 * the compiled allowlist at that commit. A pin at or above
 * `recordsTierSince` needs no compiled key: that release records the row's
 * tier at install. The two API reads carry `githubToken` (GITHUB_TOKEN or
 * GH_TOKEN by default); fetchBounded keeps it from every other host.
 */
export async function checkPrivateRelease(rows, {
  pin = RELEASED_PRIVATE,
  recordsTierSince = RECORDS_TIER_AT_INSTALL_SINCE,
  fetchImpl = globalThis.fetch,
  githubToken = githubApiToken(),
  retry = null,
} = {}) {
  const activePrivate = rows.filter((row) => row.status === 'active' && row.privacy === 'private');
  if (!activePrivate.length) return [];

  const { tag, commit } = pin;
  const api = `https://api.github.com/repos/${APP_REPO}`;
  const read = async (url) => {
    const result = await fetchBounded(url, { fetchImpl, maxRedirects: 0, githubToken, retry });
    if (result.status !== 'ok') throw new Error(result.message ?? `${url} was not found`);
    return result.text;
  };
  const incomplete = (message) => [failure('released-private', tag, message)];
  try {
    const release = JSON.parse(await read(`${api}/releases/tags/${tag}`));
    if (release?.tag_name !== tag || release.draft !== false || release.prerelease !== false ||
        !Number.isFinite(Date.parse(release.published_at))) {
      return incomplete(`${tag} is not a published stable release`);
    }
  } catch (error) {
    return incomplete(`could not verify ${tag} as a published stable release (${error.message})`);
  }
  try {
    const ref = JSON.parse(await read(`${api}/git/ref/tags/${tag}`));
    if (ref?.ref !== `refs/tags/${tag}` || ref.object?.type !== 'commit' || ref.object.sha !== commit) {
      return incomplete(`${tag} does not name the pinned commit ${commit}`);
    }
  } catch (error) {
    return incomplete(`could not verify the pinned commit for ${tag} (${error.message})`);
  }
  if (pinRecordsTier(tag, recordsTierSince)) return [];

  let keys;
  try {
    const source = await read(`https://raw.githubusercontent.com/${APP_REPO}/${commit}/crates/biorouter/src/privacy/registry_private.rs`);
    const body = source.match(/^pub const PRIVATE_EXTENSIONS: &\[&str\] = &\[([\s\S]*?)\];/m)?.[1];
    if (body === undefined || !/^\s*(?:"[^"\\\r\n]+"\s*,\s*)*(?:"[^"\\\r\n]+"\s*)?$/.test(body)) {
      return incomplete(`${tag} has no readable PRIVATE_EXTENSIONS allowlist`);
    }
    keys = new Set([...body.matchAll(/"([^"]+)"/g)].map((match) => match[1]));
  } catch (error) {
    return incomplete(`could not read the private allowlist for ${tag} (${error.message})`);
  }

  return activePrivate.flatMap((row) => {
    const missing = [...new Set([row.id, row.manifest_name].map(extensionKey))]
      .filter((key) => !keys.has(key));
    if (!missing.length) return [];
    return [failure('released-private', row.id,
      `extension ${row.id}: ${tag} is missing private key(s) ${missing.map((key) => JSON.stringify(key)).join(', ')}`,
      [`extension:${row.id}`])];
  });
}

/**
 * PV16's input: { <id>: { 'README.md': result, NOTICE: result, 'manifest.json': result } }
 * for every active row, each result as fetchBounded gives it. At most
 * PV16_CONCURRENCY requests run at once.
 */
export async function fetchExtensionRepos(rows, { fetchImpl = globalThis.fetch, maxBytes, timeoutMs, retry = null, concurrency = PV16_CONCURRENCY } = {}) {
  const jobs = [];
  const out = {};
  for (const row of (Array.isArray(rows) ? rows : []).filter((r) => r?.status === 'active')) {
    out[row.id] = {};
    for (const file of PV16_FILES) jobs.push({ id: row.id, file, url: extensionRepoFileUrl(row, file) });
  }
  let next = 0;
  const worker = async () => {
    while (next < jobs.length) {
      const job = jobs[next++];
      out[job.id][job.file] = job.url
        ? await fetchBounded(job.url, { fetchImpl, maxBytes, timeoutMs, retry })
        : { status: 'error', message: 'the row names no "owner/name" repository' };
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(concurrency, jobs.length)) }, worker));
  return out;
}

/** The README's Provenance and credits section (to the next first or second level heading) and how many it has. */
export function provenanceSection(text) {
  const lines = String(text ?? '').split(/\r?\n/);
  const starts = lines.flatMap((line, n) => (line.trimEnd() === PROVENANCE_HEADING ? [n] : []));
  if (starts.length !== 1) return { section: null, count: starts.length };
  const from = starts[0];
  let to = lines.findIndex((line, n) => n > from && /^#{1,2}\s/.test(line));
  if (to === -1) to = lines.length;
  return { section: lines.slice(from, to).join('\n'), count: 1 };
}

/** A Markdown line as a reader sees it: backslash escapes removed, ends trimmed. */
const shownLine = (line) => line.replace(/\\([!-/:-@[-`{-~])/g, '$1').trim();
const collapse = (s) => String(s ?? '').replace(/\s+/g, ' ');

/**
 * NOTICE's component entries, in order: { head, text, licences }. An entry
 * starts at a line "* <head>" and runs to the next blank line or the next
 * "* " line. `licences` holds the licence ids of its "Licence:" lines
 * ("License:" is read too), as whole ids.
 */
export function noticeEntries(text) {
  const entries = [];
  let current = null;
  for (const raw of String(text ?? '').split(/\r?\n/)) {
    const head = /^\*\s+(.*)$/.exec(raw);
    if (head) {
      current = { head: collapse(head[1]).trim(), lines: [raw], licences: [] };
      entries.push(current);
      continue;
    }
    if (!raw.trim()) {
      current = null;
      continue;
    }
    if (!current) continue;
    current.lines.push(raw);
    const licence = /^\s*Licen[cs]e:\s*(.*)$/.exec(raw);
    if (licence) current.licences.push(...licenceTokens(licence[1]));
  }
  return entries.map(({ head, lines, licences }) => ({ head, text: lines.join('\n'), licences }));
}

/** True when an entry's head names `name`: the head is the name, or the name then a comma. */
const headNames = (head, name, ignoreCase) => {
  const normalizedName = collapse(name).trim();
  const expected = ignoreCase ? normalizedName.toLowerCase() : normalizedName;
  const actual = ignoreCase ? head.toLowerCase() : head;
  return actual === expected || actual.startsWith(`${expected},`);
};

/** What the NOTICE entry for upstream `u` lacks: [] when one entry names it with its licence ids and copyright line. */
function componentProblems(entries, u) {
  const name = sourceName(u);
  const dependencyPackage = u.kind === 'package' && usesOf(u).every((use) => use === 'dependency');
  const mine = entries.filter((e) => headNames(e.head, name, dependencyPackage));
  if (!mine.length) return [`there is no entry "* ${collapse(name).trim()}, ..." (its name, then its version or commit and its uses)`];
  const tokens = licenceTokens(u.licence);
  const copyright = typeof u.copyright === 'string' && u.copyright.trim() ? u.copyright.trim() : null;
  let best = null;
  for (const e of mine) {
    const missing = [];
    for (const token of tokens) if (!e.licences.includes(token)) missing.push(`its entry's "Licence:" line lacks ${token}`);
    if (copyright && !containsCopyright(e.text, copyright)) missing.push(`its entry lacks its copyright line "${copyright}"`);
    if (!missing.length) return [];
    if (!best || missing.length < best.length) best = missing;
  }
  return best;
}

/**
 * PV16 (opt-in): every active extension's repository says what its row says.
 * `files` is fetchExtensionRepos' result. Subjects:
 *
 *   readme:<id>             README.md is missing or could not be read
 *   section:<id>            README.md has no "## Provenance and credits" section, or more than one
 *   line:<id>               the section has no line that reads as the row's credit line
 *   curator:<id>            the section has no line that reads as the curator line
 *   notice:<id>             NOTICE is missing or could not be read
 *   component:<id>:<key>    NOTICE has no entry for a component the row lists
 *                           (an upstream it copies text, code or data from,
 *                           bundles, launches or depends on: every use but
 *                           hosted), or the entry lacks one of its licence ids
 *                           on its "Licence:" line or its copyright line. An
 *                           entry is a "* <name>, ..." line and the lines under
 *                           it up to a blank line (noticeEntries); licence ids
 *                           are compared whole
 *   fixed:<id>              NOTICE or the section has a copyright line for the
 *                           lab's work that is not the lab's line (PV13's
 *                           fixedTextProblems, with the row's own upstream
 *                           copyright lines allowed as written)
 *   manifest:<id>           manifest.json is not JSON, or carries a credits key
 *                           whose origin, line or curated_by differs from the row
 *
 * A manifest.json that is missing, or carries no credits key, is not a failure
 * (the key is optional); a missing one is a warning. Returns { failures, warnings }.
 */
export function ruleExtensionRepos(rows, files) {
  const failures = [];
  const warnings = [];
  for (const row of (Array.isArray(rows) ? rows : []).filter((r) => r?.status === 'active')) {
    const id = row.id;
    const f = (subject, message) => failures.push(failure('PV16', subject, `extension ${id}: ${message}`, [`extension:${id}`]));
    const got = files?.[id] ?? {};
    const where = (file) => extensionRepoFileUrl(row, file) ?? `${row.repository} ${file}`;
    const unread = (file) => {
      const r = got[file];
      if (!r) return `${where(file)} was not fetched`;
      if (r.status === 'missing') return `${where(file)} does not exist`;
      if (r.status !== 'ok') return r.message ?? `${where(file)} could not be read`;
      return null;
    };
    const line = creditLine(row, { catalog: 'extensions' });
    const ups = Array.isArray(row.source?.upstreams) ? row.source.upstreams : [];
    // Upstream copyright lines keep the wording their sources publish (fixedTextProblems' allowed list).
    const allowed = ups.map((u) => u?.copyright).filter((c) => typeof c === 'string' && c.trim());
    const fixedTexts = [];

    const readmeProblem = unread('README.md');
    if (readmeProblem) {
      f(`readme:${id}`, `${readmeProblem}; the repository's README must carry the "Provenance and credits" section`);
    } else {
      const { section, count } = provenanceSection(got['README.md'].text);
      if (count !== 1) {
        f(`section:${id}`, count === 0
          ? `README.md has no "${PROVENANCE_HEADING}" section`
          : `README.md has ${count} "${PROVENANCE_HEADING}" sections; keep one`);
      } else {
        const shown = section.split('\n').map(shownLine);
        if (!shown.includes(line)) f(`line:${id}`, `README.md's "${PROVENANCE_HEADING}" section has no line that reads "${line}" (the row's credit line, as credits.json publishes it)`);
        if (!shown.includes(CURATED_BY)) f(`curator:${id}`, `README.md's "${PROVENANCE_HEADING}" section has no line that reads "${CURATED_BY}"`);
        fixedTexts.push(...fixedTextProblems(shown.join('\n'), { allowed }).map((p) => ({ file: `README.md's "${PROVENANCE_HEADING}" section,`, ...p })));
      }
    }

    const noticeProblem = unread('NOTICE');
    if (noticeProblem) {
      f(`notice:${id}`, `${noticeProblem}; the repository's NOTICE must name every component with its copyright and licence`);
    } else {
      const entries = noticeEntries(got.NOTICE.text);
      ups.forEach((u, n) => {
        if (!usesOf(u).some((x) => NOTICE_COMPONENT_USES.includes(x))) return;
        const missing = componentProblems(entries, u);
        if (missing.length) f(`component:${id}:${sourceKey(u) || `#${n}`}`, `NOTICE omits the component ${sourceName(u)} (${usesOf(u).join(', ')}): ${missing.join('; ')}`);
      });
      fixedTexts.push(...fixedTextProblems(got.NOTICE.text, { allowed }).map((p) => ({ file: 'NOTICE', ...p })));
    }
    if (fixedTexts.length) {
      const first = fixedTexts[0];
      f(`fixed:${id}`, `${first.file} line ${first.line} reads "${first.text}"; the lab's fixed text is "${first.expected}"${fixedTexts.length > 1 ? ` (and ${fixedTexts.length - 1} more)` : ''}`);
    }

    const manifest = got['manifest.json'];
    if (manifest?.status === 'ok') {
      let data;
      try {
        data = JSON.parse(manifest.text);
      } catch (e) {
        f(`manifest:${id}`, `manifest.json is not JSON (${e.message})`);
        continue;
      }
      if (data && typeof data === 'object' && Object.hasOwn(data, 'credits')) {
        const want = { origin: row.source?.origin ?? null, line, curated_by: CURATED_BY };
        const credits = data.credits;
        const wrong = credits && typeof credits === 'object' && !Array.isArray(credits)
          ? Object.keys(want).filter((k) => credits[k] !== want[k])
          : ['credits'];
        if (wrong.length) {
          const k = wrong[0];
          f(`manifest:${id}`, k === 'credits'
            ? 'manifest.json credits is not an object'
            : `manifest.json credits.${k} is ${JSON.stringify(credits[k] ?? null)}, the row gives ${JSON.stringify(want[k])}`);
        }
      }
    } else if (manifest?.status === 'missing') {
      warnings.push(`extension ${id}: ${where('manifest.json')} does not exist, so PV16 compared no manifest credits`);
    } else if (manifest) {
      warnings.push(`extension ${id}: manifest.json could not be read (${manifest.message}), so PV16 compared no manifest credits`);
    }
  }
  return { failures, warnings };
}

// ---------------------------------------------------------------- PV16: icons

/** The mirror of each listed extension's icon.svg (write-icons.mjs reads it, sync-icons.mjs writes it). */
export const EXTENSION_ICON_MIRROR = 'icons/extension';
/** The most of one icon.svg PV16 reads: a larger file is refused by the icon check anyway. */
export const PV16_ICON_MAX_BYTES = 4097;

/**
 * Each active extension's icon.svg at its released tag: { <id>: result }, each
 * result as fetchBounded gives it with `as: 'bytes'`. At most PV16_CONCURRENCY
 * requests run at once.
 */
export async function fetchExtensionIcons(rows, { fetchImpl = globalThis.fetch, timeoutMs, retry = null, concurrency = PV16_CONCURRENCY } = {}) {
  const jobs = (Array.isArray(rows) ? rows : []).filter((r) => r?.status === 'active').map((row) => ({ id: row.id, url: extensionIconUrl(row) }));
  const out = {};
  let next = 0;
  const worker = async () => {
    while (next < jobs.length) {
      const job = jobs[next++];
      out[job.id] = job.url
        ? await fetchBounded(job.url, { fetchImpl, maxBytes: PV16_ICON_MAX_BYTES, timeoutMs, retry, as: 'bytes' })
        : { status: 'error', message: 'the row names no "owner/name" repository or no release tag' };
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(concurrency, jobs.length)) }, worker));
  return out;
}

/** The mirrored icon.svg of each active extension: { <id>: bytes | null }, null where there is none. */
export function readExtensionIconMirror(catalogDir, rows) {
  const out = {};
  for (const row of (Array.isArray(rows) ? rows : []).filter((r) => r?.status === 'active')) {
    const path = join(catalogDir, EXTENSION_ICON_MIRROR, `${row.id}.svg`);
    out[row.id] = existsSync(path) ? readFileSync(path) : null;
  }
  return out;
}

const sameBytes = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);

/**
 * PV16's icon half (opt-in, with --remote-repos): every active extension carries
 * its own icon.svg (docs/extensions/package-icons.md) at the top of its .brxt,
 * which is the folder it is built from at its released tag. `icons` is
 * fetchExtensionIcons' result, `mirror` readExtensionIconMirror's, and `own`
 * Biorouter's own icons, a copy of which is refused. Subjects:
 *
 *   icon:<id>          icon.svg is missing at the tag, could not be read, or
 *                      does not pass the icon check (lib/icon-check.mjs)
 *   icon-mirror:<id>   landing/catalog/icons/extension/<id>.svg is missing, or
 *                      is not byte-equal to the icon.svg at the tag
 *
 * Returns { failures, warnings }.
 */
export function ruleExtensionIcons(rows, icons, { mirror = {}, own = ownReferences() } = {}) {
  const failures = [];
  const warnings = [];
  for (const row of (Array.isArray(rows) ? rows : []).filter((r) => r?.status === 'active')) {
    const id = row.id;
    const f = (subject, message) => failures.push(failure('PV16', subject, `extension ${id}: ${message}`, [`extension:${id}`]));
    const tag = row.release?.tag ?? '(no release tag)';
    const where = extensionIconUrl(row) ?? `${row.repository} ${EXTENSION_ICON} at ${tag}`;
    const sync = `run node landing/scripts/sync-icons.mjs --only extension:${id}, then node landing/scripts/write-icons.mjs`;
    const got = icons?.[id];
    if (!got) {
      f(`icon:${id}`, `${where} was not fetched`);
      continue;
    }
    if (got.status === 'missing') {
      f(`icon:${id}`, `${where} does not exist: every listed extension carries its own icon (docs/extensions/package-icons.md)`);
      continue;
    }
    if (got.status !== 'ok') {
      f(`icon:${id}`, got.message ?? `${where} could not be read`);
      continue;
    }
    const bytes = got.bytes instanceof Uint8Array ? got.bytes : new TextEncoder().encode(String(got.text ?? ''));
    const result = readIcon(Buffer.from(bytes), { own });
    if (!result.ok) {
      f(`icon:${id}`, `${where} does not pass the icon check: ${result.problems.join(' ')}`);
      continue;
    }
    const mirrored = mirror?.[id];
    if (!mirrored) f(`icon-mirror:${id}`, `landing/catalog/${EXTENSION_ICON_MIRROR}/${id}.svg is missing; ${sync}`);
    else if (!sameBytes(Uint8Array.from(mirrored), bytes)) f(`icon-mirror:${id}`, `landing/catalog/${EXTENSION_ICON_MIRROR}/${id}.svg differs from ${where}; ${sync}`);
  }
  return { failures, warnings };
}

// ---------------------------------------------------------------- CLI

async function main(argv) {
  const opt = (name) => {
    const i = argv.indexOf(name);
    return i === -1 ? null : argv[i + 1];
  };
  const dir = resolve(opt('--catalog') ?? CATALOG_DIR);
  const registry = JSON.parse(readFileSync(resolve(opt('--registry') ?? join(LANDING, 'registry.json')), 'utf8'));
  const html = readFileSync(resolve(opt('--html') ?? join(LANDING, 'baam.html')), 'utf8');
  const catalogs = loadCatalogs(dir);
  const held = readHeldIds(dir);
  // The committed credits.json and the app's copy (absent = null), for PV14's file and entry halves.
  const creditsTexts = Object.fromEntries(CREDITS_PATHS.map((p) => [p, readOrNull(join(REPO_ROOT, p))]));
  // The panel data PV14 scans for credit wording.
  const detailsText = readFileSync(resolve(opt('--details') ?? join(LANDING, 'baam-details.js')), 'utf8');
  // The committed declarations.json (absent = null), checked against the catalogs.
  const declarationsText = readOrNull(resolve(opt('--declarations') ?? join(REPO_ROOT, DECLARATIONS_PATH)));
  const res = checkCatalogs({ registry, html, catalogs, builtins: readBuiltins(REPO_ROOT), creditsTexts, detailsText, declarationsText });
  const mirroredIds = new Set(catalogs.skills.items.map((item) => item.id));
  for (const id of held) {
    if (mirroredIds.has(id)) {
      res.errors.push(failure('mirror', `hold:${id}`, `landing/catalog/skills.json includes held skill "${id}"; run landing/scripts/sync-skill-catalog.mjs`));
    }
  }
  const skillsText = readFileSync(join(dir, 'skills.json'), 'utf8');
  const rulesText = readFileSync(join(REPO_ROOT, RULES_PATH), 'utf8');
  const { source_commit: commit, appAdditions: additions = [] } = catalogs.skills;
  // catalog.json at each addition commit that `read` returns; one it cannot read
  // (it throws) fails every addition pinned to that commit.
  const readSupplementals = async (read) => {
    const supplementals = new Map();
    for (const sha of additionCommits(additions)) {
      try {
        supplementals.set(sha, await read(sha));
      } catch (e) {
        for (const a of additions.filter((x) => x.commit === sha)) {
          res.errors.push(failure('mirror', `addition:${a.id}`, e.message));
        }
      }
    }
    return supplementals;
  };
  const repo = opt('--skills-repo');
  if (repo) {
    if (!existsSync(join(repo, '.git'))) throw new Error(`${repo} is not a git checkout`);
    const git = (...args) => execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8', maxBuffer: GIT_MAX_BUFFER });
    const upstream = git('show', `${commit}:catalog.json`);
    const supplementals = await readSupplementals(async (sha) => {
      try {
        return git('show', `${sha}:catalog.json`);
      } catch {
        throw new Error(`${repo} has no catalog.json at ${sha}`);
      }
    });
    if (supplementals.size === additionCommits(additions).length) {
      res.errors.push(...compareMirror(`${repo} catalog.json at ${commit}`, upstream, skillsText, held, additions, supplementals));
    }
    let upstreamRules = null;
    try {
      upstreamRules = execFileSync('git', ['-C', repo, 'show', `${commit}:${SKILLS_RULES_PATH}`], {
        encoding: 'utf8',
        maxBuffer: GIT_MAX_BUFFER,
        stdio: ['ignore', 'pipe', 'pipe'],
      });
    } catch {
      upstreamRules = null;
    }
    res.errors.push(...compareRulesMirror(`${repo} ${SKILLS_RULES_PATH} at ${commit}`, upstreamRules, rulesText));
  }
  const retry = secondTries();
  if (argv.includes('--remote')) {
    const catalogUrl = (sha) => `https://raw.githubusercontent.com/${SKILLS_REPO}/${sha}/catalog.json`;
    const read = async (url) => {
      const got = await fetchBounded(url, { maxBytes: MIRROR_MAX_BYTES, timeoutMs: MIRROR_TIMEOUT_MS, retry });
      if (got.status === 'ok') return got.text;
      throw new Error(got.status === 'missing' ? `could not fetch ${url}: HTTP 404` : got.message);
    };
    const readOrFail = async (url, subject) => {
      try {
        return await read(url);
      } catch (e) {
        res.errors.push(failure('mirror', subject, e.message));
        return null;
      }
    };
    const upstream = await readOrFail(catalogUrl(commit), 'remote');
    const supplementals = await readSupplementals((sha) => read(catalogUrl(sha)));
    if (upstream !== null && supplementals.size === additionCommits(additions).length) {
      res.errors.push(...compareMirror(catalogUrl(commit), upstream, skillsText, held, additions, supplementals));
    }
    const rulesUrl = `https://raw.githubusercontent.com/${SKILLS_REPO}/${commit}/${SKILLS_RULES_PATH}`;
    const upstreamRules = await readOrFail(rulesUrl, 'rules');
    if (upstreamRules !== null) res.errors.push(...compareRulesMirror(rulesUrl, upstreamRules, rulesText));
  }
  if (argv.includes('--released-private')) {
    res.errors.push(...await checkPrivateRelease(catalogs.extensions.items, { retry }));
  }
  // Either remote run holds each min_biorouter to the app's releases, once.
  if (argv.includes('--remote') || argv.includes('--released-private')) {
    res.errors.push(...await checkReleasedFloors(catalogs.extensions.items, { retry }));
  }
  if (argv.includes('--remote-repos')) {
    const repoFiles = await fetchExtensionRepos(catalogs.extensions.items, { fetchImpl: globalThis.fetch, retry });
    const repos = ruleExtensionRepos(catalogs.extensions.items, repoFiles);
    res.errors.push(...repos.failures);
    res.warnings.push(...repos.warnings);
    const iconFiles = await fetchExtensionIcons(catalogs.extensions.items, { fetchImpl: globalThis.fetch, retry });
    const mirror = readExtensionIconMirror(dir, catalogs.extensions.items);
    const iconRule = ruleExtensionIcons(catalogs.extensions.items, iconFiles, { mirror });
    res.errors.push(...iconRule.failures);
    res.warnings.push(...iconRule.warnings);
  }
  if (argv.includes('--json')) {
    console.log(JSON.stringify({ ok: res.errors.length === 0, ...res }, null, 2));
  } else {
    const ext = catalogs.extensions.items;
    const sk = catalogs.skills.items;
    console.log(
      `catalog: ${ext.length} extension rows (${ext.filter((r) => r.status === 'active').length} active), ` +
        `${sk.length} skill rows (${sk.filter((r) => r.status === 'active').length} active), skills at ${commit?.slice(0, 7)}`
    );
    if (res.accepted.length) console.log(`baseline violations still open: ${res.accepted.length}`);
    for (const w of res.warnings) console.log(`warning: ${w}`);
    for (const e of res.errors) console.log(`FAIL [${e.rule}] ${e.message}`);
    console.log(res.errors.length ? `${res.errors.length} failure(s)` : 'ok');
  }
  return res.errors.length ? 1 : 0;
}

// exitCode, not process.exit(): stdout to a pipe is asynchronous on macOS, and
// exiting at once cut --json output at 64 KiB.
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (e) => {
      console.error(e.stack || e.message);
      process.exitCode = 2;
    }
  );
}
