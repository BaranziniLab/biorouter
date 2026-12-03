import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { compareMirror } from './check-catalog.mjs';
import { heldIdsMissingUpstream, readHeldIds, withoutHeld } from './lib/app-holds.mjs';

const catalog = `${JSON.stringify({ format: 2, items: [{ id: 'a' }, { id: 'b' }] }, null, 2)}\n`;

test('a catalog directory with no holds file holds nothing', () => {
  assert.deepEqual(readHeldIds(mkdtempSync(join(tmpdir(), 'holds-'))), []);
  assert.equal(withoutHeld(catalog, []), catalog);
});

test('held items are dropped and the catalog keeps its format', () => {
  const out = withoutHeld(catalog, ['b']);
  assert.deepEqual(JSON.parse(out).items, [{ id: 'a' }]);
  assert.ok(out.endsWith('}\n'));
});

test('a hold without a reason is refused', () => {
  const dir = mkdtempSync(join(tmpdir(), 'holds-'));
  writeFileSync(join(dir, 'app-holds.json'), JSON.stringify({ format: 1, held: [{ id: 'a' }] }));
  assert.throws(() => readHeldIds(dir), /id and a reason/);
});

// ---- the holds file ----------------------------------------------------------

const holdsDir = (doc) => {
  const dir = mkdtempSync(join(tmpdir(), 'holds-'));
  writeFileSync(join(dir, 'app-holds.json'), typeof doc === 'string' ? doc : JSON.stringify(doc));
  return dir;
};
const hold = (id) => ({ id, reason: 'a reason' });

test('a holds file lists each id once', () => {
  assert.deepEqual(readHeldIds(holdsDir({ format: 1, held: [hold('a'), hold('b')] })), ['a', 'b']);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [hold('a'), hold('b'), hold('a')] })), /"a" is held twice/);
});

test('a malformed holds file is refused, whatever way it is malformed', () => {
  assert.throws(() => readHeldIds(holdsDir('not json')));
  assert.throws(() => readHeldIds(holdsDir({ format: 2, held: [] })), /must be/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: 'a' })), /must be/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [null] })), /id and a reason/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [{ id: 'a', reason: '' }] })), /id and a reason/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [{ id: 7, reason: 'r' }] })), /id and a reason/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [hold('Not A Skill')] })), /is not a skill id/);
  assert.throws(() => readHeldIds(holdsDir({ format: 1, held: [hold('../a')] })), /is not a skill id/);
});

test('a held id that upstream does not list is reported', () => {
  assert.deepEqual(heldIdsMissingUpstream(catalog, ['b']), []);
  assert.deepEqual(heldIdsMissingUpstream(catalog, ['b', 'typo']), ['typo']);
  assert.deepEqual(heldIdsMissingUpstream(catalog, []), []);
});

// ---- compareMirror with a hold -----------------------------------------------

/** What sync writes: the source_commit line, then catalog.json without its held items. */
const mirrorOf = (upstream, held) => `{\n  "source_commit": "${'a'.repeat(40)}",\n${withoutHeld(upstream, held).slice(2)}`;
const subjects = (failures) => failures.map((f) => f.subject);

test('compareMirror accepts a mirror that is upstream minus the held skills', () => {
  assert.deepEqual(compareMirror('upstream', catalog, mirrorOf(catalog, ['b']), ['b']), []);
  assert.deepEqual(compareMirror('upstream', catalog, mirrorOf(catalog, []), []), []);
});

test('compareMirror fails a mirror that still carries the held skill', () => {
  const failures = compareMirror('upstream', catalog, mirrorOf(catalog, []), ['b']);
  assert.deepEqual(subjects(failures), ['upstream']);
  assert.equal(failures[0].rule, 'mirror');
});

test('compareMirror fails a mirror once its hold is removed', () => {
  const failures = compareMirror('upstream', catalog, mirrorOf(catalog, ['b']), []);
  assert.deepEqual(subjects(failures), ['upstream']);
});

test('compareMirror fails a hold on an id upstream does not list, even when the mirror equals upstream', () => {
  const failures = compareMirror('upstream', catalog, mirrorOf(catalog, []), ['typo']);
  assert.deepEqual(subjects(failures), ['hold:typo']);
  assert.match(failures[0].message, /holds "typo"/);
});

// ---- sync-skill-catalog with a hold --------------------------------------------

const SYNC = join(dirname(fileURLToPath(import.meta.url)), 'sync-skill-catalog.mjs');
const RULES_TEXT = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'lib/catalog-rules.mjs'), 'utf8');

function syncFixture(t, holdsText) {
  const root = mkdtempSync(join(tmpdir(), 'holds-sync-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const repo = join(root, 'skills');
  mkdirSync(join(repo, 'scripts/lib'), { recursive: true });
  const git = (...args) =>
    execFileSync('git', ['-C', repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', ...args], { encoding: 'utf8' }).trim();
  git('init', '-q');
  writeFileSync(join(repo, 'catalog.json'), catalog);
  writeFileSync(join(repo, 'scripts/lib/catalog-rules.mjs'), RULES_TEXT);
  git('add', '-A');
  git('commit', '-q', '-m', 'catalog');
  const commit = git('rev-parse', 'HEAD');
  const landing = join(root, 'site', 'landing');
  mkdirSync(join(landing, 'catalog'), { recursive: true });
  mkdirSync(join(landing, 'scripts/lib'), { recursive: true });
  writeFileSync(join(landing, 'catalog/skills.json'), 'untouched\n');
  const rulesPath = join(landing, 'scripts/lib/catalog-rules.mjs');
  writeFileSync(rulesPath, 'untouched rules\n');
  writeFileSync(join(landing, 'catalog/app-holds.json'), holdsText);
  const run = spawnSync(process.execPath, [SYNC, '--skills-repo', repo, '--commit', commit, '--mirror-only', '--landing-dir', landing], { encoding: 'utf8' });
  return { landing, commit, run };
}

const holdsText = (...ids) => JSON.stringify({ format: 1, held: ids.map(hold) });

test('sync leaves a held skill out of the mirror', (t) => {
  const { landing, commit, run } = syncFixture(t, holdsText('b'));
  assert.equal(run.status, 0, run.stderr);
  const mirror = JSON.parse(readFileSync(join(landing, 'catalog/skills.json'), 'utf8'));
  assert.deepEqual(mirror.items, [{ id: 'a' }]);
  assert.equal(mirror.source_commit, commit);
  assert.match(run.stdout, /without the held skills b/);
});

for (const [name, holds, message] of [
  ['unknown id', holdsText('b', 'typo'), /holds typo/],
  ['malformed file', 'not json', /SyntaxError/],
  ['invalid id', holdsText('../b'), /is not a skill id/],
  ['duplicate id', holdsText('b', 'b'), /"b" is held twice/],
]) {
  test(`sync refuses a hold with a ${name} before writing either mirror`, (t) => {
    const { landing, run } = syncFixture(t, holds);
    assert.equal(run.status, 1);
    assert.match(run.stderr, message);
    assert.equal(readFileSync(join(landing, 'catalog/skills.json'), 'utf8'), 'untouched\n');
    assert.equal(readFileSync(join(landing, 'scripts/lib/catalog-rules.mjs'), 'utf8'), 'untouched rules\n');
  });
}
