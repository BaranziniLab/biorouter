// Tests for landing/scripts/lib/declarations.mjs: the validation floors against
// the shared case table (lib/declarations-cases.json, which the Rust parsers'
// tests read too), the document parser, and the generated
// landing/declarations.json. Every id, path and program here is invented.
//
//   node --test landing/scripts/declarations.test.mjs

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  CREDENTIAL_ROW_KEYS,
  DECLARATIONS_FORMAT,
  LIMITS,
  ORDINARY_FILES,
  SHARED_FOLDERS,
  buildDeclarations,
  buildSkillReleases,
  credentialRowDigest,
  credentialRowRefusal,
  credentialsSourceFailures,
  extensionEntryRefusal,
  globMatchesPath,
  isCatalogId,
  isExactVersion,
  isPlainVersion,
  parseDeclarations,
  programRefusal,
  serializeDeclarations,
  skillReleaseAddress,
  skillRowRefusal,
  storeGlobRefusal,
  tokenCommandRefusal,
  toolKindRowRefusal,
} from './lib/declarations.mjs';

const SCRIPTS = dirname(fileURLToPath(import.meta.url));
const LANDING = join(SCRIPTS, '..');
const CASES = JSON.parse(readFileSync(join(SCRIPTS, 'lib/declarations-cases.json'), 'utf8'));
const readJson = (rel) => JSON.parse(readFileSync(join(LANDING, rel), 'utf8'));
const want = (c) => (c.ok ? null : c.refused);

test('the case table is format 1, holds both outcomes of every group, and names its limits', () => {
  assert.equal(CASES.format, 1);
  for (const group of ['store_globs', 'programs', 'token_commands', 'credential_rows', 'tool_kind_rows', 'extension_entries', 'skill_rows']) {
    const cases = CASES[group];
    assert.ok(cases.some((c) => c.ok === true), `${group} has a passing case`);
    assert.ok(cases.some((c) => typeof c.refused === 'string'), `${group} has a refused case`);
    for (const c of cases) assert.ok((c.ok === true) !== (typeof c.refused === 'string'), `${group}: ${JSON.stringify(c).slice(0, 80)}`);
  }
  assert.deepEqual(LIMITS, CASES.limits);
  assert.deepEqual([...SHARED_FOLDERS], CASES.shared_folders);
  assert.deepEqual([...ORDINARY_FILES], CASES.ordinary_files);
  assert.ok(ORDINARY_FILES.length >= 40, 'the fixture home holds about 40 ordinary files');
});

test('store globs: every case in the shared table', () => {
  for (const c of CASES.store_globs) assert.equal(storeGlobRefusal(c.glob), want(c), JSON.stringify(c.glob));
});

test('the brief named the refusals that matter: a leading !, an over-long glob, a shared-folder wildcard and an example file', () => {
  const reasons = new Map(CASES.store_globs.filter((c) => !c.ok).map((c) => [c.glob, c.refused]));
  assert.equal(reasons.get('!**/.example-cli/token.json'), 'negation');
  assert.ok([...reasons].some(([g, r]) => r === 'length' && g.length === LIMITS.glob_chars + 1));
  assert.equal(reasons.get('**/.config/*'), 'anchor');
  assert.equal(reasons.get('**/.env.example'), 'ordinary-file');
  assert.ok(CASES.store_globs.some((c) => c.ok && c.glob.length === LIMITS.glob_chars), 'the longest glob still passes');
});

test('the ordinary-file ceiling: no glob that names an ordinary file passes, and every one matches its own path', () => {
  for (const path of ORDINARY_FILES) {
    assert.equal(globMatchesPath(`**/${path}`, path), true, path);
    assert.notEqual(storeGlobRefusal(`**/${path}`), null, path);
  }
  // A folder above an ordinary file is covered too: a glob that names it
  // denies everything inside.
  assert.equal(globMatchesPath('**/.vscode', 'project/.vscode/settings.json'), true);
  // And nothing passing in the table touches the fixture home.
  for (const c of CASES.store_globs.filter((x) => x.ok)) {
    for (const path of ORDINARY_FILES) assert.equal(globMatchesPath(c.glob, path), false, `${c.glob} vs ${path}`);
  }
});

test('programs: every case in the shared table', () => {
  for (const c of CASES.programs) assert.equal(programRefusal(c.program), want(c), JSON.stringify(c.program));
});

test('token commands: every case in the shared table', () => {
  for (const c of CASES.token_commands) assert.equal(tokenCommandRefusal(c.command), want(c), JSON.stringify(c.command).slice(0, 120));
});

test('credential rows: every case in the shared table', () => {
  for (const c of CASES.credential_rows) assert.equal(credentialRowRefusal(c.row), want(c), JSON.stringify(c.row).slice(0, 120));
});

test('tool kind rows: every case in the shared table', () => {
  for (const c of CASES.tool_kind_rows) assert.equal(toolKindRowRefusal(c.row), want(c), JSON.stringify(c.row).slice(0, 120));
});

test('extension entries: every case in the shared table', () => {
  for (const c of CASES.extension_entries) assert.equal(extensionEntryRefusal(c.id, c.entry), want(c), JSON.stringify(c));
});

test('ids and versions: every case in the shared table', () => {
  for (const c of CASES.ids) assert.equal(isCatalogId(c.id), c.ok, JSON.stringify(c.id));
  for (const c of CASES.plain_versions) assert.equal(isPlainVersion(c.version), c.ok, JSON.stringify(c.version));
  for (const c of CASES.exact_versions) assert.equal(isExactVersion(c.version), c.ok, JSON.stringify(c.version));
});

test('documents: every case in the shared table', () => {
  for (const c of CASES.documents) {
    const res = parseDeclarations(JSON.stringify(c.document));
    assert.equal(res.refused ?? null, want(c), c.label);
    if (c.kept) {
      assert.deepEqual(
        { extensions: res.kept.extensions, tool_kinds: res.kept.tool_kinds, credentials: res.kept.credentials },
        { extensions: c.kept.extensions, tool_kinds: c.kept.tool_kinds, credentials: c.kept.credentials },
        c.label,
      );
      if (c.kept.skills) assert.deepEqual(res.kept.skills, c.kept.skills, c.label);
    }
  }
  for (const c of CASES.document_texts) assert.equal(parseDeclarations(c.text).refused, c.refused, c.label);
  assert.equal(parseDeclarations(' '.repeat(LIMITS.document_bytes + 1)).refused, 'too-large');
});

test('skill rows: every case in the shared table', () => {
  for (const c of CASES.skill_rows) assert.equal(skillRowRefusal(c.id, c.row), want(c), `${c.id} ${JSON.stringify(c.row).slice(0, 120)}`);
});

test('skill release addresses: one pinned address per id, never read from data', () => {
  for (const c of CASES.skill_release_addresses) assert.equal(skillReleaseAddress(c.id), c.address);
});

test('a malformed skills value drops the skill rows and never the document', () => {
  const good = CASES.credential_rows.find((c) => c.ok).row;
  for (const skills of [[], 'x', 7, null]) {
    const res = parseDeclarations(JSON.stringify({ format: 1, credentials: [good], skills }));
    assert.equal(res.refused, undefined);
    assert.deepEqual(res.kept.credentials, [good.id]);
    assert.deepEqual(res.kept.skills, []);
    assert.deepEqual(res.dropped, [{ field: 'skills', key: '*', reason: 'skills' }]);
  }
  const many = Object.fromEntries(Array.from({ length: LIMITS.skill_rows + 1 }, (_, i) => [`example-${i}`, CASES.skill_rows[0].row]));
  const res = parseDeclarations(JSON.stringify({ format: 1, skills: many }));
  assert.equal(res.refused, undefined);
  assert.deepEqual(res.dropped, [{ field: 'skills', key: '*', reason: 'skill_rows' }]);
});

test('an unknown field in a row is ignored and the row still applies', () => {
  const row = { ...CASES.credential_rows.find((c) => c.ok).row, future_field: { anything: true } };
  const res = parseDeclarations(JSON.stringify({ format: 1, credentials: [row] }));
  assert.deepEqual(res.dropped, []);
  assert.deepEqual(res.kept.credentials, [row.id]);
});

test('a row with an invalid known field is dropped alone', () => {
  const good = CASES.credential_rows.find((c) => c.ok).row;
  const bad = { ...good, id: 'example-other', stores: ['**/package.json'] };
  const res = parseDeclarations(JSON.stringify({ format: 1, credentials: [bad, good] }));
  assert.deepEqual(res.kept.credentials, [good.id]);
  assert.deepEqual(res.dropped, [{ field: 'credentials', key: 'example-other', reason: 'stores' }]);
});

// ---- The generated document -------------------------------------------------

const EXAMPLE_ROW = CASES.credential_rows.find((c) => c.ok).row;
const exampleSources = () => ({
  extensions: {
    items: [
      { id: 'example-zeta', status: 'active', min_biorouter: '1.95.0' },
      { id: 'example-alpha', status: 'retired', min_biorouter: '1.90.0' },
      { id: 'example-plain', status: 'active' },
    ],
  },
  credentials: {
    format: 1,
    description: 'invented',
    rows: [
      { ...EXAMPLE_ROW, id: 'example-tool-b' },
      { id: 'example-tool-a', used_by: ['example-zeta'], token_commands: [{ programs: ['example-tool-a'], path: [['token']] }] },
    ],
  },
});

test('declarations.json carries each min_biorouter and credential row, sorted, and nothing else', () => {
  const built = buildDeclarations(exampleSources());
  assert.deepEqual(Object.keys(built), ['format', 'extensions', 'tool_kinds', 'credentials', 'skills']);
  assert.deepEqual(built.skills, {});
  assert.equal(built.format, DECLARATIONS_FORMAT);
  assert.deepEqual(built.extensions, { 'example-alpha': { min_biorouter: '1.90.0' }, 'example-zeta': { min_biorouter: '1.95.0' } });
  assert.deepEqual(built.tool_kinds, []);
  assert.deepEqual(built.credentials.map((r) => r.id), ['example-tool-a', 'example-tool-b']);
  assert.deepEqual(built.credentials[0], {
    id: 'example-tool-a',
    used_by: ['example-zeta'],
    stores: [],
    token_commands: [{ programs: ['example-tool-a'], path: [['token']] }],
  });
  const res = parseDeclarations(serializeDeclarations(built));
  assert.deepEqual(res.dropped, []);
});

const SHA = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
const exampleSkills = () => ({
  format: 2,
  items: [
    { id: 'example-zeta', version: '1.0.0', kind: 'skill', status: 'active', release: { tag: 'skill-example-zeta', asset: 'example-zeta.zip', sha256: SHA } },
    { id: 'example-pack', version: '2.1.0', kind: 'bundle', status: 'active', components: { 'example-b': {}, 'example-a': {} }, release: { tag: 'skill-example-pack', asset: 'example-pack.zip', sha256: SHA } },
    { id: 'example-old', version: '1.1.0', kind: 'skill', status: 'superseded_by:example-zeta', release: { tag: 'skill-example-old', asset: 'example-old.zip', sha256: SHA } },
    { id: 'example-shipped', version: '1.1.1', kind: 'skill', status: 'superseded_by:builtin:develop-biorouter-skill', release: { tag: 'skill-example-shipped', asset: 'example-shipped.zip', sha256: SHA } },
    { id: 'example-gone', version: '1.0.2', kind: 'skill', status: 'retired', release: { tag: 'skill-example-gone', asset: 'example-gone.zip', sha256: SHA } },
    { id: 'example-dead-end', version: '1.0.0', kind: 'skill', status: 'superseded_by:example-gone', release: { tag: 'skill-example-dead-end', asset: 'example-dead-end.zip', sha256: SHA } },
    { id: 'example-unreleased', version: '1.0.0', kind: 'skill', status: 'active' },
  ],
});

test('the skills map: one row per released skill, sorted, statuses translated, no address', () => {
  const skills = buildSkillReleases(exampleSkills());
  assert.deepEqual(Object.keys(skills), ['example-gone', 'example-old', 'example-pack', 'example-shipped', 'example-zeta']);
  assert.deepEqual(skills['example-pack'], { version: '2.1.0', sha256: SHA, kind: 'bundle', status: 'active', components: ['example-a', 'example-b'] });
  assert.deepEqual(skills['example-old'], { version: '1.1.0', sha256: SHA, kind: 'skill', status: 'superseded', replacement: 'example-zeta' });
  assert.equal(skills['example-shipped'].replacement, 'builtin:develop-biorouter-skill');
  assert.deepEqual(skills['example-gone'], { version: '1.0.2', sha256: SHA, kind: 'skill', status: 'retired' });
  assert.equal(skills['example-dead-end'], undefined, 'a replacement that is not active is dropped');
  assert.ok(!JSON.stringify(skills).includes('https://'), 'no address is ever written');
  const reversed = exampleSkills();
  reversed.items.reverse();
  assert.equal(JSON.stringify(buildSkillReleases(reversed)), JSON.stringify(skills));
  const bad = exampleSkills();
  bad.items[0].version = 'v1';
  assert.throws(() => buildSkillReleases(bad), /floors/);
});

test('the build is deterministic: input order never changes a byte', () => {
  const a = exampleSources();
  const b = exampleSources();
  b.extensions.items.reverse();
  b.credentials.rows.reverse();
  assert.equal(serializeDeclarations(buildDeclarations(a)), serializeDeclarations(buildDeclarations(b)));
});

test('the build refuses a row the floors refuse, so it is never published', () => {
  const bad = exampleSources();
  bad.credentials.rows[0].stores = ['**/settings.json'];
  assert.throws(() => buildDeclarations(bad), /floors/);
  const badFloor = exampleSources();
  badFloor.extensions.items[0].min_biorouter = 'v1.95.0';
  assert.throws(() => buildDeclarations(badFloor), /min_biorouter/);
});

test('the credentials source is strict where the app reader is tolerant', () => {
  const src = exampleSources().credentials;
  const ids = new Set(['example-zeta', 'example-notes', 'example-retired-skill']);
  assert.deepEqual(credentialsSourceFailures(src, ids), []);
  const subjects = (s) => credentialsSourceFailures(s, ids).map((f) => f.subject);
  assert.deepEqual(subjects({ ...src, rows: [{ ...src.rows[0], storez: [] }] }), ['row-key:example-tool-b:storez']);
  assert.deepEqual(subjects({ ...src, rows: [src.rows[1], src.rows[1]] }), ['duplicate:example-tool-a']);
  assert.deepEqual(subjects({ ...src, rows: [{ ...src.rows[1], used_by: ['example-unknown'] }] }), ['used_by:example-tool-a:example-unknown']);
  assert.deepEqual(subjects({ ...src, rows: [{ ...src.rows[1], token_commands: [] }] }), ['row:example-tool-a']);
  assert.deepEqual(subjects({ ...src, format: 2 }), ['format']);
  assert.deepEqual(subjects({ ...src, extra: true }), ['key:extra']);
  assert.deepEqual([...CREDENTIAL_ROW_KEYS], ['id', 'used_by', 'stores', 'token_commands']);
});

test('a credentials row may carry id_is_ordinary_word: true, a source mark the build never copies', () => {
  // The harness decoupling census (scripts/check-harness-decoupling.mjs) reads
  // the mark: the row's id is an ordinary English word the harness also uses.
  const sources = exampleSources();
  const ids = new Set(['example-zeta', 'example-notes', 'example-retired-skill']);
  const mark = (value) => ({ ...sources.credentials, rows: [{ ...sources.credentials.rows[0], id_is_ordinary_word: value }, sources.credentials.rows[1]] });
  assert.deepEqual(credentialsSourceFailures(mark(true), ids), []);
  // Only `true`: any other value is refused rather than read as no mark.
  for (const value of [false, 'true', 1, null, []]) {
    assert.deepEqual(
      credentialsSourceFailures(mark(value), ids).map((f) => f.subject),
      ['ordinary-word:example-tool-b'],
      JSON.stringify(value)
    );
  }
  // The mark stays in the source: the build writes the same document with or
  // without it, and the app's floors ignore it as an unknown field.
  const built = buildDeclarations({ ...sources, credentials: mark(true) });
  assert.equal(serializeDeclarations(built), serializeDeclarations(buildDeclarations(sources)));
  assert.ok(!serializeDeclarations(built).includes('id_is_ordinary_word'));
  assert.equal(credentialRowRefusal(mark(true).rows[0]), null);
  // A misspelt mark is still an unknown key.
  const typo = { ...sources.credentials, rows: [{ ...sources.credentials.rows[0], id_is_ordinary_words: true }] };
  assert.deepEqual(credentialsSourceFailures(typo, ids).map((f) => f.subject), ['row-key:example-tool-b:id_is_ordinary_words']);
});

test('a credentials row\'s approval digest covers its stores and token commands, and not its id or used_by', () => {
  // check-catalog.mjs's credentials-approved rule holds each row to a digest
  // the owner approved. A row adds a refusal through the stores it lists, and
  // the app parses its token commands for refusals to come. Its id and used_by
  // refuse nothing: used_by only says which catalog items need the row, and
  // changes whenever one is added or removed, which needs no owner decision.
  const row = {
    id: 'example-digest-cli',
    used_by: ['example-zeta'],
    stores: ['**/.example-digest-cli/token.json'],
    token_commands: [{ programs: ['example-digest-cli'], path: [['auth'], ['token']], flag: { names: ['show-token'], boolean: true } }],
  };
  assert.equal(credentialRowRefusal(row), null);
  const digest = credentialRowDigest(row);
  // Exactly the published stores and token_commands, as JSON with every
  // object's keys sorted and no whitespace.
  const canonical =
    '{"stores":["**/.example-digest-cli/token.json"],' +
    '"token_commands":[{"flag":{"boolean":true,"names":["show-token"]},"path":[["auth"],["token"]],"programs":["example-digest-cli"]}]}';
  assert.equal(digest, createHash('sha256').update(canonical, 'utf8').digest('hex'));

  const same = {
    'a renamed id': { ...row, id: 'example-renamed-cli' },
    'an item added to used_by': { ...row, used_by: ['example-zeta', 'example-notes'] },
    'used_by naming another item': { ...row, used_by: ['example-notes'] },
    'a source-only key': { ...row, id_is_ordinary_word: true },
    'the row\'s keys in another order': Object.fromEntries(Object.entries(row).reverse()),
  };
  for (const [label, other] of Object.entries(same)) assert.equal(credentialRowDigest(other), digest, label);
  const withoutStores = { ...row };
  delete withoutStores.stores;
  assert.equal(credentialRowDigest(withoutStores), credentialRowDigest({ ...row, stores: [] }), 'an absent field digests as published, empty');

  const command = row.token_commands[0];
  const different = {
    'a changed store': { ...row, stores: ['**/.example-digest-cli/other.json'] },
    'an added store': { ...row, stores: [...row.stores, '**/.example-digest-cli/second.json'] },
    'no stores': { ...row, stores: [] },
    'a changed token command path': { ...row, token_commands: [{ ...command, path: [['auth'], ['print']] }] },
    'a changed token command program': { ...row, token_commands: [{ ...command, programs: ['example-digest-tool'] }] },
    'a changed token command flag': { ...row, token_commands: [{ ...command, flag: { names: ['show-token'], boolean: false } }] },
    'an added token command': { ...row, token_commands: [command, { programs: ['example-digest-tool'], path: [['token']] }] },
    'no token commands': { ...row, token_commands: [] },
  };
  for (const [label, other] of Object.entries(different)) {
    assert.equal(credentialRowRefusal(other), null, `${label}: the row still passes the floors`);
    assert.notEqual(credentialRowDigest(other), digest, label);
  }
});

test('declarations.json is deterministic and current', () => {
  const sources = {
    extensions: readJson('catalog/extensions.json'),
    credentials: readJson('catalog/credentials.json'),
    skills: readJson('catalog/skills.json'),
  };
  const committed = readFileSync(join(LANDING, 'declarations.json'), 'utf8');
  assert.equal(serializeDeclarations(buildDeclarations(sources)), committed, 'run node landing/scripts/build-registry.mjs');
  const shuffled = structuredClone(sources);
  shuffled.extensions.items.reverse();
  shuffled.credentials.rows.reverse();
  shuffled.skills.items.reverse();
  assert.equal(serializeDeclarations(buildDeclarations(shuffled)), committed);
  const res = parseDeclarations(committed);
  assert.equal(res.refused, undefined);
  assert.deepEqual(res.dropped, [], 'the committed document drops no row in the app');
});
