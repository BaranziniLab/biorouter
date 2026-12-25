// Tests for landing/scripts/check-catalog.mjs: the committed catalogs pass, the
// look-alike threshold is calibrated against the baseline, and each rule fails
// when the thing it guards is broken (one mutant per rule). The last tests run
// landing/scripts/sync-skill-catalog.mjs against a temporary git repository.
//
//   node --test landing/scripts/check-catalog.test.mjs
//
// LANDING_ROOT points the tests at another copy of the site (its catalog/,
// baam.html and registry.json), which is how they are run against a tree that
// is not committed yet.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync, execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  REGISTRY_V2_KEYS,
  checkCatalogs,
  checkPrivateRelease,
  compareRulesMirror,
  extensionRepoFileUrl,
  extensionRuleItems,
  fetchBounded,
  fetchExtensionRepos,
  GITHUB_API_ORIGIN,
  githubApiToken,
  isGithubApiUrl,
  loadCatalogs,
  mirroredBytes,
  movedEntries,
  PV16_FILES,
  RECORDS_TIER_AT_INSTALL_SINCE,
  provenanceSection,
  readBuiltins,
  ruleExtensionCredits,
  ruleExtensionRepos,
  skillCardVersions,
  withoutRedirectSentences,
} from './check-catalog.mjs';
import * as catalogCheck from './check-catalog.mjs';
import { CURATED_BY, DEFAULT_SIMILARITY_THRESHOLD, creditLine, lookalikeScores, ruleD1, ruleD3 } from './lib/catalog-rules.mjs';
import { CREDITS_PATHS, buildCredits, cardCreditSites, curatorSites, serializeCredits } from './lib/credits.mjs';
import { additionCommits } from './lib/app-skill-addition.mjs';
import { withoutCrossKindBaseline } from './lib/mirror-baseline.mjs';
import { DECLARATIONS_PATH, buildDeclarations, serializeDeclarations } from './lib/declarations.mjs';
import { partsOf, readIcon, reference } from './lib/icon-check.mjs';

const SCRIPTS = dirname(fileURLToPath(import.meta.url));
const LANDING = process.env.LANDING_ROOT ? resolve(process.env.LANDING_ROOT) : join(SCRIPTS, '..');
const HTML = readFileSync(join(LANDING, 'baam.html'), 'utf8');
const DETAILS = readFileSync(join(LANDING, 'baam-details.js'), 'utf8');
const REGISTRY = JSON.parse(readFileSync(join(LANDING, 'registry.json'), 'utf8'));
const CATALOGS = loadCatalogs(join(LANDING, 'catalog'));
const BUILTINS = readBuiltins();
// The extension id rename map, read here straight from the file the Rust
// crate compiles in, so the tests do not depend on the loader they test.
const RENAMES = JSON.parse(
  readFileSync(join(LANDING, '..', 'crates/biorouter/src/config/extension_renames.json'), 'utf8')
).renames.map(({ from, to }) => ({ from, to }));
const clone = (v) => structuredClone(v);

// `renames` left undefined means "the committed map", which checkCatalogs reads itself.
function check({ registry = REGISTRY, html = HTML, catalogs = CATALOGS, creditsTexts, detailsText, declarationsText, renames } = {}) {
  return checkCatalogs({ registry, html, catalogs, builtins: BUILTINS, creditsTexts, detailsText, declarationsText, renames });
}
const ext = (catalogs, id) => catalogs.extensions.items.find((r) => r.id === id);
const fails = (res, rule, subject) =>
  res.errors.some((e) => e.rule === rule && (subject === undefined || e.subject === subject || e.subject.startsWith(subject)));
/** The rule failed with exactly this subject. */
const failsAt = (res, rule, subject) => res.errors.some((e) => e.rule === rule && e.subject === subject);

test('the committed catalogs agree with the page and pass every rule', () => {
  const res = check();
  assert.deepEqual(res.errors.map((e) => `[${e.rule}] ${e.message}`), []);
  assert.equal(CATALOGS.extensions.baseline_violations.length, 0, 'the extension baseline is empty at the end state');
  assert.equal(CATALOGS.skills.baseline_violations.length, 0, 'the skill baseline is empty at the end state');
});

test('the counts the check computes are the counts of the end state', () => {
  const { counts } = check();
  assert.equal(counts['tab-count-extensions'], REGISTRY.extensions.length);
  assert.equal(counts['tab-count-skills'], REGISTRY.skills.length);
});

test('every superseded or retired row is in the Moved and retired list once', () => {
  const moved = movedEntries(HTML);
  const inactive = [
    ...CATALOGS.extensions.items.filter((r) => r.status !== 'active'),
    ...CATALOGS.skills.items.filter((r) => r.status !== 'active'),
  ];
  assert.equal(moved.length, inactive.length);
});

// ---- Calibration of D3 against the baseline (plan 1.4) ---------------------
// The baseline is BAAM before the refresh, as WP-02 recorded it. At the frozen
// threshold the screen must flag the known extension look-alike pairs, and a
// known pair it does not flag must share a job (D1).
test('calibration: the frozen threshold flags the known extension pairs of the baseline', () => {
  const baseline = JSON.parse(readFileSync(join(SCRIPTS, 'fixtures/catalog/baseline-extensions.json'), 'utf8'));
  const items = extensionRuleItems(baseline).map((i) => ({ ...i, distinct_from: [] }));
  const rows = items.filter((i) => i.kind === 'extension');
  const flagged = new Set(ruleD3(rows, { threshold: CATALOGS.jobs.similarity_threshold }).map((f) => f.subject));
  assert.equal(CATALOGS.jobs.similarity_threshold, DEFAULT_SIMILARITY_THRESHOLD);
  for (const pair of ['literatureagent|structuredpapersearchagent', 'cellxgenecensusagent|singlecellomicsagent']) {
    assert.ok(flagged.has(`pair:${pair}`), `${pair} is flagged at ${CATALOGS.jobs.similarity_threshold}`);
  }
  // ncbiagent and unifiedpublicdatabaselookupagent score below the threshold,
  // so D1 has to catch them: they shared a job in the baseline.
  const score = lookalikeScores(rows).find((p) => [p.a.id, p.b.id].sort().join('|') === 'ncbiagent|unifiedpublicdatabaselookupagent');
  assert.ok(score.score < CATALOGS.jobs.similarity_threshold);
  assert.ok(ruleD1(items).some((f) => f.subject === 'job:bio.public-database-lookup'));
});

// ---- Mutants: each rule fails when its subject is broken --------------------

test('mutant caught: two active extensions own one job (D1)', () => {
  const c = clone(CATALOGS);
  ext(c, 'literature').job = ext(c, 'biorouter-biomcp').job;
  assert.ok(fails(check({ catalogs: c }), 'D1', 'job:'));
});

test('mutant caught: an extension claims a job Biorouter owns (D1)', () => {
  const c = clone(CATALOGS);
  ext(c, 'biorouter-open-computer-use').job = 'desktop.native-app-control';
  assert.ok(fails(check({ catalogs: c }), 'D1', 'builtin:desktop.native-app-control'));
});

test('mutant caught: a bundled adapter skill whose job is not .tool-usage (D1)', () => {
  const c = clone(CATALOGS);
  ext(c, 'gptr').bundled_skills[0].job = 'r.live-session-usage';
  assert.ok(fails(check({ catalogs: c }), 'D1', 'tool-usage:'));
});

test('mutant caught: an alias that repeats another item\'s name (D2)', () => {
  const c = clone(CATALOGS);
  ext(c, 'primekg').aliases.push('SPOKEAgent');
  assert.ok(fails(check({ catalogs: c }), 'D2', 'name:spoke'));
});

test('D2 mutant: a third extension taking a superseded row\'s folded name is not covered by the successor', () => {
  // cdwagent and cdw already share the folded name "cdw" and are excused as a
  // renamed pair; a third owner must still fail.
  const c = clone(CATALOGS);
  ext(c, 'primekg').aliases.push('CDWAgent');
  assert.ok(fails(check({ catalogs: c }), 'D2', 'name:cdw'));
});

test('D2 mutant: a superseded row whose successor is not among the owners is not excused', () => {
  const c = clone(CATALOGS);
  ext(c, 'cdwagent').status = 'superseded_by:ucsfomop';
  assert.ok(fails(check({ catalogs: c }), 'D2', 'name:cdw'));
});

test('D2 mutant: an alias another extension already holds still fails when a superseded row is one owner', () => {
  const c = clone(CATALOGS);
  ext(c, 'cdw').aliases.push('SPOKE');
  assert.ok(fails(check({ catalogs: c }), 'D2', 'name:spoke'));
});

test('D2: the committed renamed pairs raise no D2 finding', () => {
  assert.equal(check().errors.filter((e) => e.rule === 'D2').length, 0);
});

test('D3 reads no "Replaces" sentence, including one whose name holds a dot', () => {
  assert.equal(withoutRedirectSentences('Reads papers. Replaces LiteratureAgent. Fast.'), 'Reads papers. Fast.');
  assert.equal(withoutRedirectSentences('Runs methods. Replaces protocols.io Agent. Fast.'), 'Runs methods. Fast.');
  assert.equal(withoutRedirectSentences('Replaces AAgent. Replaces BAgent.'), '');
  assert.equal(withoutRedirectSentences('No redirect here.'), 'No redirect here.');
  assert.equal(withoutRedirectSentences('Replaces manual pipetting scripts. Fast.'), 'Replaces manual pipetting scripts. Fast.');
  assert.equal(withoutRedirectSentences('Runs jobs. Replaces St. Jude Agent. Fast.'), 'Runs jobs. Fast.');
});

test('D3 mutant: a "Replaces" sentence does not hide a real look-alike text', () => {
  const rows = extensionRuleItems({ items: [{ id: 'x', display_name: 'X', status: 'active', job: 'j', summary: 'Searches papers. Replaces OldAgent.' }] });
  assert.ok(!rows[0].text.join(' ').includes('Replaces'));
  assert.ok(rows[0].text.join(' ').includes('Searches papers'));
});

test('mutant caught: a retired extension that no longer passes its name on (D2)', () => {
  const c = clone(CATALOGS);
  delete ext(c, 'ucsfhpcagent').retired.name_passes_to;
  assert.ok(fails(check({ catalogs: c }), 'D2', 'name:ucsfhpc'));
});

test('mutant caught: a look-alike pair with its boundary removed (D3)', () => {
  const c = clone(CATALOGS);
  ext(c, 'dnanexus').distinct_from = ext(c, 'dnanexus').distinct_from.filter((d) => d.id !== 'tamarindbio');
  ext(c, 'tamarindbio').distinct_from = ext(c, 'tamarindbio').distinct_from.filter((d) => d.id !== 'dnanexus');
  assert.ok(fails(check({ catalogs: c }), 'D3', 'pair:dnanexus|tamarindbio'));
});

test('mutant caught: a replacement that forgets the old id (D4)', () => {
  const c = clone(CATALOGS);
  const t = ext(c, 'publicbiodatabases');
  t.aliases = t.aliases.filter((a) => a !== 'ncbiagent');
  assert.ok(fails(check({ catalogs: c }), 'D4', 'alias:extension:ncbiagent'));
});

test('mutant caught: a redirect onto an item that is itself gone (D4, no chains)', () => {
  const c = clone(CATALOGS);
  const t = ext(c, 'literature');
  t.status = 'retired';
  t.retired = { reason: 'mutant', use_instead: 'nothing' };
  assert.ok(fails(check({ catalogs: c }), 'D4', 'chain:extension:structuredpapersearchagent'));
});

test('mutant caught: a replacement card that does not name what it replaces (D4, page half)', () => {
  const r = clone(REGISTRY);
  const card = r.extensions.find((e) => e.id === 'cellxgenecensus');
  card.description = card.description.replace('Replaces SingleCellOmicsAgent. ', '');
  assert.ok(fails(check({ registry: r }), 'D4', 'card-names-old:singlecellomicsagent'));
});

test('mutant caught: a skill replacement whose card search misses the old id (D4, page half)', () => {
  const r = clone(REGISTRY);
  const card = r.skills.find((s) => s.id === 'frontend-design');
  card.keywords = card.keywords.filter((k) => k !== 'taste-skill');
  assert.ok(fails(check({ registry: r }), 'D4', 'card-tags-old:taste-skill'));
});

test('mutant caught: a required job whose owner retired, with nothing planned (G1)', () => {
  const c = clone(CATALOGS);
  const g = ext(c, 'gptr');
  g.status = 'retired';
  g.retired = { reason: 'mutant', use_instead: 'nothing' };
  assert.ok(fails(check({ catalogs: c }), 'G1', 'gap:r.live-session'));
});

test('mutant caught: a superseded item missing from the Moved and retired list', () => {
  const html = HTML.replace(/<li data-moved-id="ncbiagent"[^\n]*\n/, '');
  assert.notEqual(html, HTML);
  assert.ok(fails(check({ html }), 'moved', 'count:extension:ncbiagent'));
});

test('mutant caught: the Moved and retired list names an item that is still active', () => {
  const html = HTML.replace('<ul>\n        <li data-moved-id', '<ul>\n        <li data-moved-id="spoke" data-moved-kind="extension" data-moved-to="">x</li>\n        <li data-moved-id');
  assert.notEqual(html, HTML);
  assert.ok(fails(check({ html }), 'moved', 'extra:extension:spoke'));
});

test('mutant caught: a card version that is not the catalog version', () => {
  const r = clone(REGISTRY);
  r.extensions.find((e) => e.id === 'bioroffice').version = 'v1.0.0';
  assert.ok(fails(check({ registry: r }), 'card', 'version:bioroffice'));
});

test('mutant caught: a download that is not the catalog release', () => {
  const r = clone(REGISTRY);
  const card = r.extensions.find((e) => e.id === 'idc');
  card.download = card.download.replace('/v0.2.2/', '/v0.1.0-brxt/');
  assert.ok(fails(check({ registry: r }), 'card', 'download:idc'));
});

test('mutant caught: a skill card whose data-version is not the catalog version', () => {
  const at = HTML.indexOf('skill-code-review/code-review.zip');
  const open = HTML.lastIndexOf('<div class="skill-card" ', at);
  const mutated = HTML.slice(0, open) + HTML.slice(open).replace(/data-version="[^"]*"/, 'data-version="1.0.0"');
  assert.equal(skillCardVersions(mutated).get('code-review')[0].version, '1.0.0');
  assert.ok(fails(check({ html: mutated }), 'card', 'version:code-review'));
});

test('mutant caught: a card that disagrees with the catalog about privacy', () => {
  const c = clone(CATALOGS);
  // gptr is public on the card and in the catalog (owner decision 63), so the
  // catalog row is the one changed here.
  ext(c, 'gptr').privacy = 'private';
  assert.ok(fails(check({ catalogs: c }), 'card', 'privacy:gptr'));
});

test('mutant caught: a hand-written count that drifted', () => {
  const html = HTML.replace(/(id="count-adapters">)\d+/, '$1' + '31');
  assert.ok(fails(check({ html }), 'count', 'count-adapters'));
});

test('mutant caught: a baseline entry owned by a finished work package, and a stale one', () => {
  const c = clone(CATALOGS);
  ext(c, 'literature').job = ext(c, 'biorouter-biomcp').job;
  const subject = `job:${ext(c, 'biorouter-biomcp').job}`;
  c.extensions.baseline_violations = [{ rule: 'D1', subject, wp: 'WP-01' }];
  assert.ok(check({ catalogs: c }).errors.some((e) => e.message.includes('which is marked done')));
  const d = clone(CATALOGS);
  d.extensions.baseline_violations = [{ rule: 'D1', subject: 'job:nothing.fails-here', wp: 'WP-99' }];
  assert.ok(fails(check({ catalogs: d }), 'baseline'));
});

test('mutant caught: jobs.json and the rules library disagree about the threshold', () => {
  const c = clone(CATALOGS);
  c.jobs.similarity_threshold = 0.4;
  assert.ok(fails(check({ catalogs: c }), 'jobs', 'rules-drift'));
});

// ---- The local id rename map (crates/biorouter/src/config/extension_renames.json)
// A row whose id or manifest_name the map renames records the new id in
// renamed_locally_to and in aliases, and no row records a rename the map lacks.

test('gptragent has no listing while the map keeps its rename to gptr', () => {
  // Owner decision 2026-12-06: the gptragent marketplace listing was removed,
  // and the compiled rename gptragent -> gptr stays so installs keep working.
  // So the map holds a rename whose old id has no catalog row: no superseded
  // row, no "Replaces" sentence and no Moved and retired entry. The gptr row
  // keeps gptragent in aliases, which no page or generated file publishes: it
  // keeps the old id reserved (rule D2) while the map still names it.
  assert.ok(RENAMES.some((r) => r.from === 'gptragent' && r.to === 'gptr'), 'the map renames gptragent to gptr');
  const keyed = (r) => [r.id, r.manifest_name].map((v) => String(v ?? '').replace(/\s+/g, '').toLowerCase());
  assert.equal(CATALOGS.extensions.items.filter((r) => keyed(r).includes('gptragent')).length, 0, 'no row for gptragent');
  const row = ext(CATALOGS, 'gptr');
  assert.equal(row.status, 'active');
  assert.equal(row.manifest_name, 'gptr');
  assert.equal(row.renamed_locally_to, undefined);
  assert.equal(row.version, '1.5.0');
  // BAAM installs gptr.brxt from gptr's own v1.5.0 release, which is GitHub
  // Latest; the digest is the gptr.brxt line of that release's SHA256SUMS and
  // GitHub's digest for the asset. The tag is a plain vX.Y.Z, so the row needs
  // no legacy_tag and the release-tag rule holds it like any other row.
  assert.equal(row.release.tag, 'v1.5.0');
  assert.equal(row.release.asset, 'gptr.brxt');
  assert.equal(row.release.sha256, '7cf1d5ee4643c622868b22d90c439580c24562abe78e54aff8e8e8a6251d4307');
  assert.equal(row.release.legacy_tag, undefined);
  assert.deepEqual(row.aliases, ['gptragent', 'gptr-live-r']);
  assert.ok(!row.summary.includes('GptrAgent'));
  // Owner decision 63 (2026-12-05): gptr is public.
  assert.equal(row.privacy, 'public');
  assert.equal(CATALOGS.extensions.items.filter((r) => r.status === 'superseded_by:gptr').length, 0);
  assert.equal(movedEntries(HTML).filter((m) => m.id === 'gptragent' || m.to === 'gptr').length, 0);
  assert.equal(REGISTRY.extensions.filter((e) => e.id === 'gptragent').length, 0);
  const card = REGISTRY.extensions.filter((e) => e.id === 'gptr' && e.extension_name === 'gptr');
  assert.equal(card.length, 1);
  assert.ok(!card[0].description.includes('GptrAgent'));
  // Every other renamed id records renamed_locally_to on its old row.
  const unlisted = RENAMES.filter((r) => !CATALOGS.extensions.items.some((row) => keyed(row).includes(r.from)));
  assert.deepEqual(unlisted.map((r) => r.from), ['gptragent'], 'gptragent is the one renamed id without a row');
  assert.equal(CATALOGS.extensions.items.filter((r) => r.renamed_locally_to !== undefined).length, RENAMES.length - 1,
    'every other renamed id records renamed_locally_to on its old row');
});

// A renamed id with no catalog row of its own (gptragent, since its listing
// was removed) is reserved only by an alias on the row of its new id. The
// rename rule in check-catalog.mjs walks rows, so it never asks for that
// alias; this predicate does. It names each such id whose reservation is gone.
const unreservedRenamedIds = (catalogs, renames) => {
  const keyed = (r) => [r.id, r.manifest_name].map((v) => String(v ?? '').replace(/\s+/g, '').toLowerCase());
  return renames
    .filter((r) => !catalogs.extensions.items.some((row) => keyed(row).includes(r.from)))
    .filter((r) => !(ext(catalogs, r.to)?.aliases ?? []).includes(r.from))
    .map((r) => r.from);
};

test('the gptr row keeps gptragent in aliases while the compiled map renames gptragent to gptr', () => {
  // Owner decision 2026-12-06: the gptragent listing is gone and the compiled
  // rename stays. The alias keeps gptragent in the one-name namespace (rule
  // D2), so no other catalog item can take the id an installed copy may still
  // be stored under, and keeps it a catalog name for the harness decoupling
  // census (scripts/check-harness-decoupling.mjs), whose baseline counts it.
  // It must not be dropped while the map still names gptragent.
  assert.ok(RENAMES.some((r) => r.from === 'gptragent' && r.to === 'gptr'), 'the map renames gptragent to gptr');
  assert.ok(ext(CATALOGS, 'gptr').aliases.includes('gptragent'));
  assert.deepEqual(unreservedRenamedIds(CATALOGS, RENAMES), []);
  // A later edit that drops the alias is caught, whatever else the row keeps.
  const c = clone(CATALOGS);
  ext(c, 'gptr').aliases = ext(c, 'gptr').aliases.filter((a) => a !== 'gptragent');
  assert.deepEqual(unreservedRenamedIds(c, RENAMES), ['gptragent']);
  // Only the compiled rename makes the alias necessary: without the map's row it may go.
  assert.deepEqual(unreservedRenamedIds(c, RENAMES.filter((r) => r.from !== 'gptragent')), []);
});

test('mutant caught: a renamed row without renamed_locally_to', () => {
  const c = clone(CATALOGS);
  delete ext(c, 'zoteroagent').renamed_locally_to;
  assert.ok(fails(check({ catalogs: c }), 'rename', 'renamed-to:zoteroagent'));
});

test('mutant caught: a renamed row whose renamed_locally_to is not the map\'s new id', () => {
  const c = clone(CATALOGS);
  ext(c, 'zoteroagent').renamed_locally_to = 'zotero-agent';
  const res = check({ catalogs: c });
  assert.ok(fails(res, 'rename', 'renamed-to:zoteroagent'));
  // Claiming a rename the map does not hold is the second, separate failure.
  assert.ok(fails(res, 'rename', 'unmapped:zoteroagent'));
});

test('mutant caught: a renamed row without the new id in aliases', () => {
  const c = clone(CATALOGS);
  ext(c, 'zoteroagent').aliases = [];
  const res = check({ catalogs: c });
  assert.ok(fails(res, 'rename', 'alias:zoteroagent'));
  assert.equal(fails(res, 'rename', 'renamed-to:zoteroagent'), false, 'only the alias is missing');
});

test('mutant caught: a gptragent row that comes back is held to the rename the map keeps', () => {
  // The map still renames gptragent, so a row under that id or manifest_name
  // must record gptr in renamed_locally_to and in aliases, as any renamed row does.
  const c = clone(CATALOGS);
  c.extensions.items.push({ ...clone(ext(c, 'zoteroagent')), id: 'gptragent', manifest_name: 'gptragent', renamed_locally_to: undefined, aliases: [] });
  const res = check({ catalogs: c });
  assert.ok(failsAt(res, 'rename', 'renamed-to:gptragent'));
  assert.ok(failsAt(res, 'rename', 'alias:gptragent'));
});

test('mutant caught: a row that claims a rename the map lacks', () => {
  const c = clone(CATALOGS);
  ext(c, 'bioroffice').renamed_locally_to = 'bioroffice-fixture-id';
  ext(c, 'bioroffice').aliases.push('bioroffice-fixture-id');
  const res = check({ catalogs: c });
  assert.ok(fails(res, 'rename', 'unmapped:bioroffice'));
  assert.equal(fails(res, 'rename', 'renamed-to:bioroffice'), false);
});

test('mutant caught: the map renames a row the catalog does not record (the map gains a row)', () => {
  const res = check({ renames: [...RENAMES, { from: 'bioroffice', to: 'bioroffice-fixture-id' }] });
  assert.ok(fails(res, 'rename', 'renamed-to:bioroffice'));
  assert.ok(fails(res, 'rename', 'alias:bioroffice'));
});

test('a rename whose old id is a row\'s manifest_name, not its id, is held to the row too', () => {
  const renames = [...RENAMES, { from: 'bioroffice-fixture-manifest', to: 'bioroffice-fixture-id' }];
  const c = clone(CATALOGS);
  ext(c, 'bioroffice').manifest_name = 'bioroffice-fixture-manifest';
  const res = check({ catalogs: c, renames });
  assert.ok(fails(res, 'rename', 'renamed-to:bioroffice'));
  assert.ok(fails(res, 'rename', 'alias:bioroffice'));
  // Recorded on the row, the same rename passes.
  ext(c, 'bioroffice').renamed_locally_to = 'bioroffice-fixture-id';
  ext(c, 'bioroffice').aliases.push('bioroffice-fixture-id');
  assert.deepEqual(check({ catalogs: c, renames }).errors.filter((e) => e.rule === 'rename'), []);
});

test('the rename rule holds a superseded row too, so the turn-on keeps the record', () => {
  const c = clone(CATALOGS);
  const old = ext(c, 'zoteroagent');
  old.status = 'superseded_by:zotero';
  delete old.renamed_locally_to;
  assert.ok(fails(check({ catalogs: c }), 'rename', 'renamed-to:zoteroagent'));
});

test('the mirror is catalog.json plus one source_commit line', () => {
  const text = readFileSync(join(LANDING, 'catalog/skills.json'), 'utf8');
  const upstream = mirroredBytes(text);
  assert.ok(!upstream.includes('"source_commit"'));
  assert.equal(text.split('\n').length, upstream.split('\n').length + 1);
  assert.deepEqual(JSON.parse(upstream).items, JSON.parse(text).items);
  const c = clone(CATALOGS);
  delete c.skills.source_commit;
  assert.ok(fails(check({ catalogs: c }), 'mirror', 'source-commit'));
});

// ---- Format 2 ---------------------------------------------------------------

test('mutant caught: a catalog that is not format 2 (jobs.json stays format 1)', () => {
  assert.ok(!fails(check(), 'shape', 'format:'));
  const c = clone(CATALOGS);
  c.extensions.format = 1;
  assert.ok(failsAt(check({ catalogs: c }), 'shape', 'format:extensions'));
  const s = clone(CATALOGS);
  s.skills.format = 1;
  assert.ok(failsAt(check({ catalogs: s }), 'shape', 'format:skills'));
  const j = clone(CATALOGS);
  j.jobs.format = 2;
  assert.ok(failsAt(check({ catalogs: j }), 'shape', 'format:jobs'));
});

test('mutant caught: an extension origin that is not one of the four (the provenance row rules run, PV1)', () => {
  const c = clone(CATALOGS);
  ext(c, 'cdw').source.origin = 'native';
  assert.ok(failsAt(check({ catalogs: c }), 'PV1', 'origin:cdw'));
});

test('the provenance row rules do not run on skill rows here (biorouter-skills gates them)', () => {
  const c = clone(CATALOGS);
  const row = c.skills.items.find((r) => r.status === 'active');
  row.source.origin = 'native';
  const rowRules = (e) => /^PV\d+$/.test(e.rule) && Number(e.rule.slice(2)) <= 13;
  assert.ok(!check({ catalogs: c }).errors.some((e) => rowRules(e) && e.subject.includes(row.id)));
  // The page still shows the line the record gives, so PV14 sees the change.
  assert.ok(failsAt(check({ catalogs: c }), 'PV14', `card:skills:${row.id}`));
});

// ---- PV15, extension credits -------------------------------------------------

const upstream = (row, display) => row.source.upstreams.find((u) => u.display === display);

test('PV15 passes on the committed extension rows', () => {
  assert.deepEqual(ruleExtensionCredits(CATALOGS.extensions.items), []);
  assert.ok(!fails(check(), 'PV15'));
});

test('PV15 mutant: a third-party extension whose lead source it does not run (run)', () => {
  const c = clone(CATALOGS);
  upstream(ext(c, 'biorouter-markitdown'), 'MarkItDown').use = ['dependency'];
  const res = check({ catalogs: c });
  assert.ok(failsAt(res, 'PV15', 'run:biorouter-markitdown'));
  assert.ok(!failsAt(res, 'PV15', 'match:biorouter-markitdown'), 'markitdown-mcp still supplies text, so a source matches');
});

test('PV15 mutant: an adapted extension that copies, bundles or launches nothing (match)', () => {
  const c = clone(CATALOGS);
  for (const u of ext(c, 'biorouter-open-computer-use').source.upstreams) u.use = ['dependency'];
  assert.ok(failsAt(check({ catalogs: c }), 'PV15', 'match:biorouter-open-computer-use'));
});

test('PV15 mutant: a launched program with neither a version nor a commit (entry)', () => {
  const c = clone(CATALOGS);
  const u = upstream(ext(c, 'biorouter-playwright'), 'Playwright MCP');
  delete u.version;
  delete u.commit;
  assert.ok(failsAt(check({ catalogs: c }), 'PV15', 'entry:biorouter-playwright:microsoft/playwright-mcp'));
});

test('PV15 mutant: a bundled program with no credit (entry)', () => {
  const c = clone(CATALOGS);
  delete upstream(ext(c, 'bioroffice'), 'OfficeCLI').credit;
  assert.ok(fails(check({ catalogs: c }), 'PV15', 'entry:bioroffice:'));
});

test('PV15 mutant: a service with no terms, and one whose terms wait on the owner (data)', () => {
  const c = clone(CATALOGS);
  const pubmed = ext(c, 'biorouter-biomcp').source.data_and_services.find((d) => d.name === 'PubMed');
  delete pubmed.terms;
  assert.ok(failsAt(check({ catalogs: c }), 'PV15', 'data:biorouter-biomcp:PubMed'));
  pubmed.terms = 'Pending the owner: read the terms page.';
  assert.ok(failsAt(check({ catalogs: c }), 'PV15', 'data:biorouter-biomcp:PubMed'));
  pubmed.terms = 'Not read: the terms page did not load.';
  assert.ok(!failsAt(check({ catalogs: c }), 'PV15', 'data:biorouter-biomcp:PubMed'), 'terms not read are a warning of the row rules');
});

test('PV15 mutant: a row that still carries third_party (field)', () => {
  const c = clone(CATALOGS);
  ext(c, 'zotero').third_party = [];
  assert.ok(failsAt(check({ catalogs: c }), 'PV15', 'field:zotero:third_party'));
});

// PV13's card-text check uses the pattern biorouter-skills shares, which knows no
// extension line: "Runs X by Y (L); extension by the Baranzini Lab." and
// "Bridges to X by Y; extension by the Baranzini Lab." both passed it. PV15's
// card-credit reads those with the page's words.
test('PV15 mutant: a "Runs" line appended to an extension summary (card-credit)', () => {
  const c = clone(CATALOGS);
  const row = ext(c, 'biorouter-playwright');
  row.summary += ' ' + creditLine(row, { catalog: 'extensions' });
  assert.match(row.summary, /Runs Playwright MCP .*; extension by the Baranzini Lab\.$/);
  const res = check({ catalogs: c });
  assert.ok(failsAt(res, 'PV15', 'card-credit:biorouter-playwright'), JSON.stringify(res.errors));
  assert.ok(!failsAt(res, 'PV13', 'card-credit:biorouter-playwright'), 'the shared pattern does not know the line; if it learns it, drop this half');
});

test('PV15 mutant: a "Bridges to" line, and a line lead with no lab clause, in extension text (card-credit)', () => {
  const c = clone(CATALOGS);
  ext(c, 'idc').card = { description: 'Bridges to IDC MCP server by Imaging Data Commons; extension by the Baranzini Lab.' };
  ext(c, 'biorouter-biomcp').summary += ' Runs BioMCP 0.9.3 by Ian Maurer (MIT).';
  ext(c, 'biorouter-codegraph').summary += ' The program below does the work; the Baranzini Lab wrote the extension around it.';
  const res = check({ catalogs: c });
  assert.ok(failsAt(res, 'PV15', 'card-credit:idc'));
  assert.ok(failsAt(res, 'PV15', 'card-credit:biorouter-biomcp'), 'the line lead alone credits BioMCP');
  assert.ok(failsAt(res, 'PV15', 'card-credit:biorouter-codegraph'), 'an origin sentence is credit wording too');
});

test('PV15 card-credit leaves to PV13 what the shared pattern catches, and reads active rows only', () => {
  const c = clone(CATALOGS);
  ext(c, 'biorouter-playwright').summary += ' Adapted from X.';
  const res = check({ catalogs: c });
  assert.ok(failsAt(res, 'PV13', 'card-credit:biorouter-playwright'));
  assert.ok(!failsAt(res, 'PV15', 'card-credit:biorouter-playwright'), 'one failure per hand-written credit');
  const retired = c.extensions.items.find((r) => r.status !== 'active');
  retired.summary = `${retired.summary ?? ''} Runs X by Y (MIT); extension by the Baranzini Lab.`;
  assert.ok(!failsAt(check({ catalogs: c }), 'PV15', `card-credit:${retired.id}`));
});

test('PV15 reads only what it states: an in-house row and a hosted bridge pass', () => {
  const row = (origin, upstreams, data = []) => ({ id: 'x', status: 'active', source: { origin, upstreams, data_and_services: data } });
  const hosted = { display: 'S', repo: 'o/s', owner: 'external', use: ['text', 'hosted'], licence: 'MIT', credit: 'C', what: 'w' };
  assert.deepEqual(ruleExtensionCredits([row('in-house', [])]), []);
  assert.deepEqual(ruleExtensionCredits([row('third-party', [hosted])]), []);
  const onlyHosted = { ...hosted, use: ['hosted'] };
  assert.deepEqual(ruleExtensionCredits([row('third-party', [onlyHosted])]).map((f) => f.subject), ['match:x']);
  const labLaunched = { ...hosted, owner: 'lab', use: ['launched'], version: '1.0.0' };
  assert.deepEqual(
    ruleExtensionCredits([row('third-party', [labLaunched])]).map((f) => f.subject).sort(),
    ['match:x', 'run:x'],
    'a lab-owned program is not the outside work a third-party line credits'
  );
  const service = { kind: 'service', name: 'N', url: 'ftp://n.example', terms: 'Open.' };
  assert.deepEqual(ruleExtensionCredits([row('in-house', [], [service])]).map((f) => f.subject), ['data:x:N']);
  assert.ok(ruleExtensionCredits([row('in-house', [])]).every((f) => f.rule === 'PV15'));
});

// ---- PV14, the page and credits.json -------------------------------------------

const EXPECTED = buildCredits(CATALOGS);
const site = (kind, id) => cardCreditSites(HTML).find((s) => s.kind === kind && s.id === id);
/** The page with one span replaced. */
const splice = (html, start, end, text) => html.slice(0, start) + text + html.slice(end);
/** The page without the element at [start, end), its line break and indent included. */
const cut = (html, start, end) => {
  const lineStart = html.lastIndexOf('\n', start);
  return splice(html, html.slice(lineStart, start).trim() === '' ? lineStart : start, end, '');
};

test('PV14 passes on the committed page', () => {
  assert.ok(!fails(check(), 'PV14'), check().errors.filter((e) => e.rule === 'PV14').map((e) => e.message).join('\n'));
});

test('PV14 mutant: an extension card line that is not the generated line (card)', () => {
  const s = site('extensions', 'cdw');
  assert.equal(s.credits.length, 1);
  const html = splice(HTML, s.credits[0].start, s.credits[0].end, '<p class="item-credit">Made by the Baranzini Lab.</p>');
  assert.ok(failsAt(check({ html }), 'PV14', 'card:extensions:cdw'));
});

test('PV14 mutant: a skill card with its credit line deleted (card)', () => {
  const s = cardCreditSites(HTML).find((x) => x.kind === 'skills' && x.id && x.credits.length === 1);
  const html = cut(HTML, s.credits[0].start, s.credits[0].end);
  assert.ok(failsAt(check({ html }), 'PV14', `card:skills:${s.id}`));
});

test('PV14 mutant: a card credit line that does not follow the description (card)', () => {
  const s = site('extensions', 'spoke');
  const line = HTML.slice(s.credits[0].start, s.credits[0].end);
  let html = cut(HTML, s.credits[0].start, s.credits[0].end);
  const at = html.indexOf('<div class="ext-tags"', s.start);
  assert.ok(at > s.start && at < s.end);
  html = splice(html, html.indexOf('</div>', at) + '</div>'.length, html.indexOf('</div>', at) + '</div>'.length, line);
  assert.ok(failsAt(check({ html }), 'PV14', 'card:extensions:spoke'));
});

// The text between the end of the description and the start of the credit line
// is empty when the line sits BEFORE the description (slice(a, b) with a > b),
// so the order of the two must be checked as well as the gap between them.
test('PV14 mutant: a card credit line placed before the description (card)', () => {
  const s = site('extensions', 'spoke');
  const line = HTML.slice(s.credits[0].start, s.credits[0].end);
  let html = cut(HTML, s.credits[0].start, s.credits[0].end);
  const at = html.indexOf('<p class="ext-desc">', s.start);
  html = splice(html, at, at, `${line}\n`);
  assert.ok(failsAt(check({ html }), 'PV14', 'card:extensions:spoke'));
});

test('PV14 mutant: the skills shelf without its curator line (shelf)', () => {
  const [line] = curatorSites(HTML).shelves['skills-section'];
  const html = cut(HTML, line.start, line.end);
  const res = check({ html });
  assert.ok(failsAt(res, 'PV14', 'shelf:skills-section'));
  assert.ok(!failsAt(res, 'PV14', 'shelf:extensions-section'));
});

test('PV14 mutant: the footer curator line with other words (footer)', () => {
  const [line] = curatorSites(HTML).footer;
  const html = splice(HTML, line.start, line.end, '<span class="foot-curator">Curated by the lab.</span>');
  assert.ok(failsAt(check({ html }), 'PV14', 'footer'));
});

test('PV14 mutant: a curator line on a card (stray)', () => {
  const s = site('extensions', 'cdw');
  const html = splice(HTML, s.descEnd, s.descEnd, `<span class="foot-curator">${CURATED_BY}</span>`);
  assert.ok(failsAt(check({ html }), 'PV14', 'stray'));
});

// An item-credit outside every card is not a generated line, so its wording is
// hand-written credit and the class is a stray. The stray count is page-wide,
// as it is for the curator classes; before it was, each of these passed.
for (const [where, anchor, side] of [
  ['a shelf header', '<div class="group-head"><h2>Extensions</h2>', 'before'],
  ['the footer', `<span class="foot-curator">${CURATED_BY}</span>`, 'after'],
  ['a detail template', '<dl class="detail-list">', 'after'],
]) {
  test(`PV14 mutant: an item-credit with credit wording in ${where} (stray, text)`, () => {
    const at = HTML.indexOf(anchor);
    assert.notEqual(at, -1, `the anchor must be on the page, or this proves nothing`);
    const el = '<p class="item-credit">Adapted from X.</p>';
    const html = side === 'after' ? splice(HTML, at + anchor.length, at + anchor.length, el) : splice(HTML, at, at, el);
    const res = check({ html });
    assert.ok(failsAt(res, 'PV14', 'stray'), JSON.stringify(res.errors.filter((e) => e.rule === 'PV14')));
    assert.ok(res.errors.some((e) => e.rule === 'PV14' && /^text:.*Adapted from X\./.test(e.subject)));
  });
}

test('PV14 mutant: credit wording written by hand into a card description (text)', () => {
  assert.ok(!fails(check(), 'PV14', 'text:'));
  const s = site('extensions', 'zotero');
  const close = HTML.lastIndexOf('</p>', s.descEnd);
  const html = splice(HTML, close, close, ' Adapted from X.');
  assert.ok(fails(check({ html }), 'PV14', 'text:'));
});

test('PV14 passes on the committed panel data, and fails credit wording written into it (details)', () => {
  const details = (res) => res.errors.filter((e) => e.rule === 'PV14' && e.subject.startsWith('details:'));
  assert.deepEqual(details(check({ detailsText: DETAILS })), []);
  assert.ok(!fails(check(), 'PV14', 'details:'), 'no panel data passed, none read');
  // gptr Agent's "What it does" text carried this clause until the scan read the panel data.
  const anchor = 'The bridge lives in the gptr repository';
  assert.ok(DETAILS.includes(anchor), 'the anchor must be in the panel data, or this proves nothing');
  const gptr = DETAILS.replace(anchor, 'Made by the Baranzini Lab (Wanjun Gu, UCSF); the bridge lives in the gptr repository');
  assert.ok(details(check({ detailsText: gptr })).some((e) => /Made by the Baranzini Lab/.test(e.subject)));
  // An extension line, in a string the panel shows, with a JavaScript escape inside a word.
  const runs = DETAILS.replace(anchor, 'Runs Playwright MCP 0.0.86 by Microsoft Corpor\\u0061tion (Apache-2.0). ' + anchor);
  assert.ok(details(check({ detailsText: runs })).some((e) => /Runs Playwright MCP/.test(e.subject)), JSON.stringify(details(check({ detailsText: runs }))));
});

test('PV14 mutant: credits.json and its app copy differ from the generator, or lack an active row (file, entry)', () => {
  const good = serializeCredits(EXPECTED);
  const both = (landing, app = good) => ({ [CREDITS_PATHS[0]]: landing, [CREDITS_PATHS[1]]: app });
  // Only the file and entry halves: the page half is the tests above.
  const pv14 = (texts) =>
    check({ creditsTexts: texts })
      .errors.filter((e) => e.rule === 'PV14' && /^(file|entry):/.test(e.subject))
      .map((e) => e.subject);
  assert.deepEqual(pv14(both(good)), []);
  assert.ok(!fails(check(), 'PV14', 'file:'), 'build-registry.mjs passes no texts, and none are compared');

  const changed = good.replace(/("line": ")[^"]*(")/, '$1Something else.$2');
  assert.notEqual(changed, good);
  assert.deepEqual(pv14(both(changed)), [`file:${CREDITS_PATHS[0]}`]);
  assert.deepEqual(pv14(both(good, changed)), [`file:${CREDITS_PATHS[1]}`]);
  assert.deepEqual(pv14(both(null, null)), [`file:${CREDITS_PATHS[0]}`, `file:${CREDITS_PATHS[1]}`]);
  assert.ok(pv14(both('{ not json')).includes(`file:${CREDITS_PATHS[0]}`));

  const active = CATALOGS.skills.items.find((r) => r.status === 'active').id;
  const parsed = JSON.parse(good);
  delete parsed.skills[active];
  const subjects = pv14(both(serializeCredits(parsed)));
  assert.ok(subjects.includes(`entry:skills:${active}`));
  assert.ok(subjects.includes(`file:${CREDITS_PATHS[0]}`));
  const inactive = CATALOGS.extensions.items.find((r) => r.status !== 'active').id;
  const old = JSON.parse(good);
  delete old.extensions[inactive];
  assert.ok(!pv14(both(serializeCredits(old))).includes(`entry:extensions:${inactive}`), 'an entry is required for active rows only');
});

test('PV14 reports a page it cannot read instead of throwing', () => {
  const html = HTML.replace('id="baam-moved"', 'id="baam-gone"');
  assert.ok(failsAt(check({ html }), 'PV14', 'page'));
});

// ---- The rules mirror --------------------------------------------------------

test('the rules mirror fails on a changed copy', () => {
  const rules = readFileSync(join(SCRIPTS, 'lib/catalog-rules.mjs'), 'utf8');
  assert.deepEqual(compareRulesMirror('x', rules, rules), []);
  const res = compareRulesMirror('x', rules.replace('RULES_VERSION = 1', 'RULES_VERSION = 2'), rules);
  assert.deepEqual(res.map((f) => [f.rule, f.subject]), [['mirror', 'rules']]);
  assert.deepEqual(compareRulesMirror('x', null, rules).map((f) => f.subject), ['rules'], 'a commit without the file fails');
});

// ---- sync-skill-catalog.mjs against a temporary git repository ----------------

const SYNC = join(SCRIPTS, 'sync-skill-catalog.mjs');
const RULES_TEXT = readFileSync(join(SCRIPTS, 'lib/catalog-rules.mjs'), 'utf8');

function skillsRepo(root) {
  const repo = join(root, 'skills');
  mkdirSync(join(repo, 'scripts/lib'), { recursive: true });
  const git = (...args) =>
    execFileSync('git', ['-C', repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', ...args], {
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim();
  git('init', '-q');
  const commit = (files, message) => {
    for (const [path, text] of Object.entries(files)) writeFileSync(join(repo, path), text);
    git('add', '-A');
    git('commit', '-q', '-m', message);
    return git('rev-parse', 'HEAD');
  };
  return { repo, commit };
}
const catalogText = (format) => `{\n  "format": ${format},\n  "description": "test",\n  "items": []\n}\n`;
function landingCopy(root) {
  const landing = join(root, 'site', 'landing');
  mkdirSync(join(landing, 'catalog'), { recursive: true });
  mkdirSync(join(landing, 'scripts/lib'), { recursive: true });
  writeFileSync(join(landing, 'catalog/skills.json'), 'untouched\n');
  writeFileSync(join(landing, 'scripts/lib/catalog-rules.mjs'), 'untouched\n');
  return landing;
}
const sync = (...args) => spawnSync(process.execPath, [SYNC, ...args], { encoding: 'utf8' });

test('sync refuses a catalog.json that is not format 2 and writes nothing', () => {
  const root = mkdtempSync(join(tmpdir(), 'sync-skill-catalog-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const c1 = commit({ 'catalog.json': catalogText(1), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'format 1');
    const landing = landingCopy(root);
    const r = sync('--skills-repo', repo, '--commit', c1, '--mirror-only', '--landing-dir', landing);
    assert.equal(r.status, 1, r.stderr);
    assert.match(r.stderr, /"format": 1/);
    assert.equal(readFileSync(join(landing, 'catalog/skills.json'), 'utf8'), 'untouched\n');
    assert.equal(readFileSync(join(landing, 'scripts/lib/catalog-rules.mjs'), 'utf8'), 'untouched\n');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('sync writes the mirror and the rules copy of a format 2 catalog at its commit', () => {
  const root = mkdtempSync(join(tmpdir(), 'sync-skill-catalog-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const c2 = commit({ 'catalog.json': catalogText(2), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'format 2');
    // A later commit must not be what is mirrored: the sync reads the commit it is given.
    commit({ 'catalog.json': catalogText(2).replace('"test"', '"later"'), 'scripts/lib/catalog-rules.mjs': `${RULES_TEXT}// later\n` }, 'later');
    const landing = landingCopy(root);
    const r = sync('--skills-repo', repo, '--commit', c2, '--mirror-only', '--landing-dir', landing);
    assert.equal(r.status, 0, r.stderr);
    const mirror = readFileSync(join(landing, 'catalog/skills.json'), 'utf8');
    assert.equal(mirror, `{\n  "source_commit": "${c2}",\n${catalogText(2).slice(2)}`);
    assert.equal(mirroredBytes(mirror), catalogText(2));
    assert.equal(readFileSync(join(landing, 'scripts/lib/catalog-rules.mjs'), 'utf8'), RULES_TEXT);
    assert.ok(!existsSync(join(landing, 'credits.json')), '--mirror-only runs no generator');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('sync creates the catalog and rules folders of an empty --landing-dir', () => {
  const root = mkdtempSync(join(tmpdir(), 'sync-skill-catalog-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const c2 = commit({ 'catalog.json': catalogText(2), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'format 2');
    const landing = join(root, 'empty', 'landing');
    const r = sync('--skills-repo', repo, '--commit', c2, '--mirror-only', '--landing-dir', landing);
    assert.equal(r.status, 0, r.stderr);
    assert.equal(mirroredBytes(readFileSync(join(landing, 'catalog/skills.json'), 'utf8')), catalogText(2));
    assert.equal(readFileSync(join(landing, 'scripts/lib/catalog-rules.mjs'), 'utf8'), RULES_TEXT);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('sync runs the two generators in order from the repository root and stops at the first failure', () => {
  const root = mkdtempSync(join(tmpdir(), 'sync-skill-catalog-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const c2 = commit({ 'catalog.json': catalogText(2), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'format 2');
    const landing = landingCopy(root);
    const log = join(root, 'ran.log');
    const stub = (name, code) =>
      writeFileSync(
        join(landing, 'scripts', name),
        `import { appendFileSync } from 'node:fs';\nappendFileSync(${JSON.stringify(log)}, ${JSON.stringify(name)} + ' ' + process.cwd() + '\\n');\nprocess.exit(${code});\n`
      );
    stub('write-credits.mjs', 0);
    stub('build-registry.mjs', 0);
    const ok = sync('--skills-repo', repo, '--commit', c2, '--landing-dir', landing);
    assert.equal(ok.status, 0, ok.stderr);
    const cwd = realCwd(join(landing, '..'));
    assert.deepEqual(readFileSync(log, 'utf8').trim().split('\n'), [`write-credits.mjs ${cwd}`, `build-registry.mjs ${cwd}`]);

    rmSync(log);
    stub('write-credits.mjs', 3);
    const bad = sync('--skills-repo', repo, '--commit', c2, '--landing-dir', landing);
    assert.equal(bad.status, 3);
    assert.deepEqual(readFileSync(log, 'utf8').trim().split('\n'), [`write-credits.mjs ${cwd}`], 'build-registry.mjs does not run after a failure');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
/** The directory as a child process reports it (macOS resolves /var to /private/var). */
function realCwd(dir) {
  return execFileSync(process.execPath, ['-e', 'process.stdout.write(process.cwd())'], { cwd: dir, encoding: 'utf8' });
}

test('check-catalog --skills-repo compares rules and checks holds at source_commit', () => {
  const root = mkdtempSync(join(tmpdir(), 'check-catalog-rules-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const landing = landingCopy(root);
    for (const f of ['extensions.json', 'jobs.json']) cpSync(join(LANDING, 'catalog', f), join(landing, 'catalog', f));
    const syncMirror = (sha) => {
      const s = sync('--skills-repo', repo, '--commit', sha, '--mirror-only', '--landing-dir', landing);
      assert.equal(s.status, 0, s.stderr);
    };
    const mirrorErrors = () => {
      const r = spawnSync(
        process.execPath,
        [join(SCRIPTS, 'check-catalog.mjs'), '--json', '--catalog', join(landing, 'catalog'), '--skills-repo', repo],
        { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
      );
      assert.ok(r.status === 0 || r.status === 1, r.stderr);
      return JSON.parse(r.stdout).errors.filter((e) => e.rule === 'mirror').map((e) => e.subject);
    };
    const same = commit({ 'catalog.json': catalogText(2), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'verbatim rules');
    syncMirror(same);
    assert.deepEqual(mirrorErrors(), []);
    const changed = commit({ 'scripts/lib/catalog-rules.mjs': RULES_TEXT.replace('RULES_VERSION = 1', 'RULES_VERSION = 2') }, 'changed rules');
    syncMirror(changed);
    assert.deepEqual(mirrorErrors(), ['rules']);

    const held = commit({
      'catalog.json': `${JSON.stringify({ format: 2, items: [{ id: 'fixture-held' }] }, null, 2)}\n`,
      'scripts/lib/catalog-rules.mjs': RULES_TEXT,
    }, 'one upstream skill');
    const holdsFile = join(landing, 'catalog/app-holds.json');
    const setHolds = (...ids) => writeFileSync(holdsFile, JSON.stringify({
      format: 1, held: ids.map((id) => ({ id, reason: 'Fixture' })),
    }));
    setHolds('fixture-held');
    syncMirror(held);
    assert.deepEqual(mirrorErrors(), []);
    setHolds('fixture-held', 'fixture-typo');
    assert.deepEqual(mirrorErrors(), ['hold:fixture-typo']);
    setHolds();
    assert.deepEqual(mirrorErrors(), [`${repo} catalog.json at ${held}`]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('check-catalog rejects a held row in the mirror without an upstream checkout', () => {
  const root = mkdtempSync(join(tmpdir(), 'check-catalog-holds-'));
  try {
    const dir = join(root, 'catalog');
    cpSync(join(LANDING, 'catalog'), dir, { recursive: true });
    const id = CATALOGS.skills.items.find((item) => item.status === 'active').id;
    writeFileSync(join(dir, 'app-holds.json'), JSON.stringify({ format: 1, held: [{ id, reason: 'Fixture' }] }));

    const run = spawnSync(
      process.execPath,
      [join(SCRIPTS, 'check-catalog.mjs'), '--json', '--catalog', dir],
      { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
    );
    assert.equal(run.status, 1, run.stderr);
    const errors = JSON.parse(run.stdout).errors;
    assert.ok(errors.some((error) => error.rule === 'mirror' && error.subject === `hold:${id}`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// ---- cross-kind baseline entries (lib/mirror-baseline.mjs) --------------------
// biorouter-skills accepts some failures between its catalog and the app
// catalogs it pins (cross_kind entries). The mirror leaves them out, and the
// check here has to pass on the app's own catalogs.

test('the cross-kind projection keeps a catalog without such entries byte for byte', () => {
  assert.equal(withoutCrossKindBaseline(catalogText(2)), catalogText(2));
  const loose = '{"format": 2, "baseline_violations": [{"rule": "D1", "subject": "job:x", "wp": "WP-99"}], "items": []}\n';
  assert.equal(withoutCrossKindBaseline(loose), loose);
  const both = { format: 2, baseline_violations: [
    { rule: 'D1', subject: 'job:x', wp: 'WP-99' },
    { rule: 'G1', subject: 'owner:x.y', wp: 'WP-98', cross_kind: true },
  ], items: [] };
  assert.equal(
    withoutCrossKindBaseline(JSON.stringify(both)),
    `${JSON.stringify({ ...both, baseline_violations: [both.baseline_violations[0]] }, null, 2)}\n`
  );
});

test('sync and the mirror comparison leave out the cross-kind baseline entries of a skills commit', () => {
  const root = mkdtempSync(join(tmpdir(), 'cross-kind-baseline-'));
  try {
    const { repo, commit } = skillsRepo(root);
    const landing = landingCopy(root);
    for (const f of ['extensions.json', 'jobs.json']) cpSync(join(LANDING, 'catalog', f), join(landing, 'catalog', f));
    const own = { rule: 'D1', subject: 'job:fixture.own', wp: 'WP-99', note: 'a failure inside the skills catalog' };
    const cross = { rule: 'G1', subject: 'owner:fixture.cross', wp: 'W19-G1-OWNER', cross_kind: true, note: 'jobs.json at the pinned app commit has no owner' };
    const upstream = { format: 2, description: 'test', done_work_packages: [], baseline_violations: [own, cross], items: [] };
    const upstreamText = `${JSON.stringify(upstream, null, 2)}\n`;
    const sha = commit({ 'catalog.json': upstreamText, 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'one cross-kind entry');
    const s = sync('--skills-repo', repo, '--commit', sha, '--mirror-only', '--landing-dir', landing);
    assert.equal(s.status, 0, s.stderr);
    const mirrorPath = join(landing, 'catalog/skills.json');
    const mirror = readFileSync(mirrorPath, 'utf8');
    assert.equal(mirroredBytes(mirror), `${JSON.stringify({ ...upstream, baseline_violations: [own] }, null, 2)}\n`);

    const mirrorErrors = () => {
      const r = spawnSync(
        process.execPath,
        [join(SCRIPTS, 'check-catalog.mjs'), '--json', '--catalog', join(landing, 'catalog'), '--skills-repo', repo],
        { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
      );
      assert.ok(r.status === 0 || r.status === 1, r.stderr);
      return JSON.parse(r.stdout).errors.filter((e) => e.rule === 'mirror').map((e) => e.subject);
    };
    assert.deepEqual(mirrorErrors(), []);
    // A mirror that kept the upstream bytes, cross-kind entry and all, is not what sync writes.
    writeFileSync(mirrorPath, `{\n  "source_commit": "${sha}",\n${upstreamText.slice(2)}`);
    assert.deepEqual(mirrorErrors(), [`${repo} catalog.json at ${sha}`]);
    // Nor is one that dropped an entry that is not cross-kind.
    writeFileSync(mirrorPath, `{\n  "source_commit": "${sha}",\n${JSON.stringify({ ...upstream, baseline_violations: [] }, null, 2).slice(2)}\n`);
    assert.deepEqual(mirrorErrors(), [`${repo} catalog.json at ${sha}`]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the check accepts no cross-kind failure: a skill-owned required job that jobs.json leaves unowned fails G1', () => {
  const catalogs = clone(CATALOGS);
  const job = catalogs.jobs.required.find((r) => r.owner &&
    catalogs.skills.items.some((s) => s.id === r.owner && s.status === 'active' && s.job === r.job));
  assert.ok(job, 'a required job is owned by an active skill');
  job.owner = null;
  job.planned = 'fixture';
  assert.ok(failsAt(check({ catalogs }), 'G1', `owner:${job.job}`));
});

// ---- PV16: the extension repositories (opt-in, --remote-repos) ---------------
// The fixtures under fixtures/pv16/ are what the BRXT adapter kit's renderer
// (brxt_kit/provenance.py) writes for three synthetic rows
// (scripts/brxt-adapter-kit/tests/test_provenance.py holds them to it), so the
// rule is tested against real renderer output. Two of the rows list a bundled
// component and copied code and text, which the kit refuses; they stand for
// hand-made repositories in the same format. No test reaches the network.

const PV16_DIR = join(SCRIPTS, 'fixtures/pv16');
const PV16_ROWS = JSON.parse(readFileSync(join(PV16_DIR, 'rows.json'), 'utf8')).rows;
const pv16Row = (id) => clone(PV16_ROWS.find((r) => r.id === id));
/** { <id>: { 'README.md': { status: 'ok', text }, ... } } from the fixture files; `edit(id, file, text)` may change one. */
function pv16Files(edit = (id, file, text) => text) {
  const out = {};
  for (const row of PV16_ROWS) {
    out[row.id] = {};
    for (const file of PV16_FILES) {
      const text = edit(row.id, file, readFileSync(join(PV16_DIR, row.id, file), 'utf8'));
      out[row.id][file] = text === null ? { status: 'missing' } : { status: 'ok', text };
    }
  }
  return out;
}
const pv16 = (files, rows = PV16_ROWS) => ruleExtensionRepos(rows, files);
const pv16Subjects = (res) => res.failures.map((f) => f.subject);
const swap = (id, file, from, to) => (i, f, text) => {
  if (i !== id || f !== file) return text;
  assert.ok(text.includes(from), `${id}/${file} holds ${JSON.stringify(from)}`);
  return text.replace(from, to);
};

test('PV16 passes on what the kit renders, and every failure is PV16', () => {
  const res = pv16(pv16Files());
  assert.deepEqual(res.failures, []);
  assert.deepEqual(res.warnings, []);
  const broken = pv16(pv16Files(() => null));
  assert.ok(broken.failures.length > 0);
  assert.ok(broken.failures.every((f) => f.rule === 'PV16'));
});

test('PV16 mutant: a README without the section, or with two (section)', () => {
  const without = pv16(pv16Files(swap('pv16inhouseagent', 'README.md', '## Provenance and credits', '## Credits')));
  assert.deepEqual(pv16Subjects(without), ['section:pv16inhouseagent']);
  const twice = pv16(pv16Files(swap('pv16inhouseagent', 'README.md', '## License', '## Provenance and credits\n\nAgain.\n\n## License')));
  assert.deepEqual(pv16Subjects(twice), ['section:pv16inhouseagent']);
});

test('PV16 mutant: a section whose credit line is not the generated one (line)', () => {
  const res = pv16(pv16Files(swap('pv16runsagent', 'README.md', 'Runs Fixture Program 2.0.0', 'Runs Fixture Program 1.9.0')));
  assert.deepEqual(pv16Subjects(res), ['line:pv16runsagent']);
  assert.match(res.failures[0].message, /Runs Fixture Program 2\.0\.0 by Fixture Program Authors/);
});

test('PV16 mutant: a curator line that is missing from the section (curator)', () => {
  const moved = (id, f, text) => (id === 'pv16inhouseagent' && f === 'README.md'
    ? text.replace(`\n${CURATED_BY}\n`, '\n').replace('## License\n', `## License\n\n${CURATED_BY}\n`)
    : text);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(moved))), ['curator:pv16inhouseagent']);
});

test('PV16 matches a dependency package name regardless of capitalization', () => {
  const capitalized = pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', '* fixture-lib, ', '* Fixture-Lib, ')));
  assert.deepEqual(capitalized.failures, []);
  const different = pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', '* fixture-lib, ', '* Fixture-Libs, ')));
  assert.deepEqual(pv16Subjects(different), ['component:pv16inhouseagent:example/fixture-lib']);
});

test('PV16 mutant: a NOTICE that omits a component, its licence or its copyright line (component)', () => {
  const notice = readFileSync(join(PV16_DIR, 'pv16runsagent', 'NOTICE'), 'utf8');
  const block = notice.slice(notice.indexOf('* fixture-assets'), notice.indexOf('Sources, data and services'));
  const dropped = pv16(pv16Files(swap('pv16runsagent', 'NOTICE', block, '')));
  assert.deepEqual(pv16Subjects(dropped), ['component:pv16runsagent:example/fixture-assets']);
  const licence = pv16(pv16Files(swap('pv16runsagent', 'NOTICE', 'Licence: BSD-3-Clause', 'Licence: MIT')));
  assert.deepEqual(pv16Subjects(licence), ['component:pv16runsagent:example/fixture-assets']);
  assert.match(licence.failures[0].message, /BSD-3-Clause/);
  const holder = pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', 'Copyright (c) 2026 Fixture Lib Authors', 'Copyright the authors')));
  assert.deepEqual(pv16Subjects(holder), ['component:pv16inhouseagent:example/fixture-lib']);
});

test('PV16 mutant: a manifest credits key that disagrees with the row (manifest)', () => {
  const line = pv16(pv16Files(swap('pv16inhouseagent', 'manifest.json', '"line": "Made by the Baranzini Lab (Wanjun Gu, UCSF)."', '"line": "Made by someone."')));
  assert.deepEqual(pv16Subjects(line), ['manifest:pv16inhouseagent']);
  const origin = pv16(pv16Files(swap('pv16runsagent', 'manifest.json', '"origin": "third-party"', '"origin": "in-house"')));
  assert.deepEqual(pv16Subjects(origin), ['manifest:pv16runsagent']);
  const notJson = pv16(pv16Files(swap('pv16runsagent', 'manifest.json', '{', '{{')));
  assert.deepEqual(pv16Subjects(notJson), ['manifest:pv16runsagent']);
});

test('PV16 mutant: a NOTICE that omits copied code or text, but not a hosted service (component)', () => {
  // Copied code and text ship with the extension, so NOTICE names them; a hosted service ships nothing.
  const notice = readFileSync(join(PV16_DIR, 'pv16adaptedagent', 'NOTICE'), 'utf8');
  assert.ok(!notice.includes('Fixture Hosted Service'), 'the hosted-only source is not a NOTICE component');
  const code = notice.slice(notice.indexOf('* fixture-snippets'), notice.indexOf('* fixture-tool-text'));
  assert.deepEqual(pv16Subjects(pv16(pv16Files(swap('pv16adaptedagent', 'NOTICE', code, '')))), ['component:pv16adaptedagent:example/fixture-snippets']);
  const text = notice.slice(notice.indexOf('* fixture-tool-text'), notice.indexOf('Sources, data and services'));
  assert.deepEqual(pv16Subjects(pv16(pv16Files(swap('pv16adaptedagent', 'NOTICE', text, '')))), ['component:pv16adaptedagent:example/fixture-tool-text']);
});

test('PV16 mutant: an Apache-2.0 component whose Licence line is changed, though the kit paragraph says Apache-2.0 (component)', () => {
  const notice = readFileSync(join(PV16_DIR, 'pv16runsagent', 'NOTICE'), 'utf8');
  assert.match(notice, /adapter kit 1\.1\.0 \(Apache-2\.0\)/);
  const changed = pv16(pv16Files(swap('pv16runsagent', 'NOTICE', 'Licence: Apache-2.0', 'Licence: MIT')));
  assert.deepEqual(pv16Subjects(changed), ['component:pv16runsagent:example/fixture-program']);
  assert.match(changed.failures[0].message, /Apache-2\.0/);
  const removed = pv16(pv16Files(swap('pv16adaptedagent', 'NOTICE', '  Licence: Apache-2.0\n', '')));
  assert.deepEqual(pv16Subjects(removed), ['component:pv16adaptedagent:example/fixture-tool-text']);
});

test("PV16 mutant: one component's Licence line or copyright line does not stand for another's (component)", () => {
  // Two components with their Licence lines swapped: every licence id is still somewhere in NOTICE.
  const swapped = (id, f, text) => (id === 'pv16runsagent' && f === 'NOTICE'
    ? text.replace('Licence: Apache-2.0', 'Licence: @@').replace('Licence: BSD-3-Clause', 'Licence: Apache-2.0').replace('Licence: @@', 'Licence: BSD-3-Clause')
    : text);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(swapped))).sort(), ['component:pv16runsagent:example/fixture-assets', 'component:pv16runsagent:example/fixture-program']);
  // One block's licence removed while the other block carries the same id.
  const sameId = (id, f, text) => (id === 'pv16adaptedagent' && f === 'NOTICE'
    ? text.replace('  Licence: Apache-2.0\n', '  Licence: MIT\n').replace('  Licence: MIT\n  Credit: Fixture Snippets', '  Credit: Fixture Snippets')
    : text);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(sameId))).sort(), ['component:pv16adaptedagent:example/fixture-snippets', 'component:pv16adaptedagent:example/fixture-tool-text']);
  // A copyright line moved into another component's entry.
  const moved = (id, f, text) => (id === 'pv16adaptedagent' && f === 'NOTICE'
    ? text.replace('  Copyright (c) 2025 Fixture Snippets Authors\n', '').replace('  Copyright 2024 Fixture Tool Text Authors\n', '  Copyright 2024 Fixture Tool Text Authors\n  Copyright (c) 2025 Fixture Snippets Authors\n')
    : text);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(moved))), ['component:pv16adaptedagent:example/fixture-snippets']);
});

test('PV16 mutant: a licence id or a name matched inside another word (component)', () => {
  assert.deepEqual(pv16Subjects(pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', 'Licence: MIT', 'Licence: MIT-0')))), ['component:pv16inhouseagent:example/fixture-lib']);
  const limited = pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', 'Licence: MIT', 'Licence: see LICENSE (LIMITED WARRANTY)')));
  assert.deepEqual(pv16Subjects(limited), ['component:pv16inhouseagent:example/fixture-lib']);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', '* fixture-lib, ', '* fixture-libs, ')))), ['component:pv16inhouseagent:example/fixture-lib']);
});

test("PV16 mutant: a NOTICE or section that names another holder for the lab's work (fixed)", () => {
  const regents = pv16(pv16Files(swap('pv16inhouseagent', 'NOTICE', 'Copyright 2026 Baranzini Lab, University of California, San Francisco', 'Copyright 2026 The Regents of the University of California')));
  assert.deepEqual(pv16Subjects(regents), ['fixed:pv16inhouseagent']);
  assert.match(regents.failures[0].message, /Baranzini Lab, University of California, San Francisco/);
  const section = pv16(pv16Files(swap('pv16runsagent', 'README.md', '### Contributors', 'Copyright 2026 Wanjun Gu\n\n### Contributors')));
  assert.deepEqual(pv16Subjects(section), ['fixed:pv16runsagent']);
});

test('PV16: a missing README or NOTICE fails, a missing manifest or credits key only warns', () => {
  const gone = (id, file) => (i, f, text) => (i === id && f === file ? null : text);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(gone('pv16runsagent', 'README.md')))), ['readme:pv16runsagent']);
  assert.deepEqual(pv16Subjects(pv16(pv16Files(gone('pv16runsagent', 'NOTICE')))), ['notice:pv16runsagent']);
  const noManifest = pv16(pv16Files(gone('pv16runsagent', 'manifest.json')));
  assert.deepEqual(noManifest.failures, []);
  assert.equal(noManifest.warnings.length, 1);
  const files = pv16Files();
  files.pv16runsagent['manifest.json'] = { status: 'ok', text: '{"name": "pv16runsagent", "version": "1.0.0"}\n' };
  assert.deepEqual(pv16(files).failures, []);
  files.pv16runsagent.NOTICE = { status: 'error', message: 'no answer within 20000 ms' };
  const failed = pv16(files);
  assert.deepEqual(pv16Subjects(failed), ['notice:pv16runsagent']);
  assert.match(failed.failures[0].message, /no answer within/);
});

test('PV16 reads active rows only, and reads a hand-made section by what it says', () => {
  const retired = pv16Row('pv16runsagent');
  retired.status = 'retired';
  assert.deepEqual(pv16({}, [retired]).failures, []);
  // A hand-made README: no generated comment, no tables, escaped Markdown in the line.
  const row = pv16Row('pv16inhouseagent');
  row.source.origin = 'third-party';
  row.source.changes = 'Packaging only.';
  row.source.upstreams[0].display = 'fixture*lib';
  row.source.upstreams[0].use = ['launched'];
  const line = creditLine(row, { catalog: 'extensions' });
  assert.equal(line, 'Runs fixture*lib 3.1.4 by Fixture Lib Authors (MIT); extension by the Baranzini Lab.');
  const readme = `# Hand made\n\n## Provenance and credits\n\n${line.replace('*', '\\*')}\n\nIt runs fixture-lib.\n\n${CURATED_BY}\n`;
  const notice = 'Hand made\n\n* fixture*lib, version 3.1.4, launched at run time\n  Copyright (c) 2026 Fixture Lib Authors\n  Licence: MIT\n';
  const files = { [row.id]: { 'README.md': { status: 'ok', text: readme }, NOTICE: { status: 'ok', text: notice }, 'manifest.json': { status: 'missing' } } };
  const res = pv16(files, [row]);
  assert.deepEqual(res.failures, []);
  assert.equal(provenanceSection(readme).count, 1);
  // The name, licence and copyright line loose in the text are not a component entry.
  files[row.id].NOTICE = { status: 'ok', text: 'Hand made\n\nfixture*lib 3.1.4, launched at run time\nCopyright (c) 2026 Fixture Lib Authors\nMIT\n' };
  assert.deepEqual(pv16Subjects(pv16(files, [row])), [`component:${row.id}:example/fixture-lib`]);
});

test('PV16 fetches each file over https with a size and a time bound', async () => {
  const answer = (body, init) => async () => new Response(body, init);
  assert.deepEqual(await fetchBounded('https://example.test/a', { fetchImpl: answer('hello', { status: 200 }) }), { status: 'ok', text: 'hello' });
  assert.deepEqual(await fetchBounded('https://example.test/a', { fetchImpl: answer('gone', { status: 404 }) }), { status: 'missing' });
  assert.equal((await fetchBounded('https://example.test/a', { fetchImpl: answer('boom', { status: 500 }) })).status, 'error');
  const big = await fetchBounded('https://example.test/a', { fetchImpl: answer('x'.repeat(2048), { status: 200 }), maxBytes: 1024 });
  assert.equal(big.status, 'error');
  assert.match(big.message, /1024 bytes/);
  const declared = await fetchBounded('https://example.test/a', {
    fetchImpl: answer('small', { status: 200, headers: { 'content-length': '999999' } }),
    maxBytes: 1024,
  });
  assert.equal(declared.status, 'error');
  const hang = (url, { signal }) => new Promise((_, reject) => signal.addEventListener('abort', () => reject(new Error('aborted'))));
  const slow = await fetchBounded('https://example.test/a', { fetchImpl: hang, timeoutMs: 50 });
  assert.equal(slow.status, 'error');
  assert.match(slow.message, /50 ms/);
  const stalled = async (url, { signal }) => new Response(new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode('part')); } }), { status: 200 });
  const stuck = await fetchBounded('https://example.test/a', { fetchImpl: stalled, timeoutMs: 50 });
  assert.equal(stuck.status, 'error');
  let called = false;
  const plain = await fetchBounded('http://example.test/a', { fetchImpl: async () => { called = true; return new Response('x'); } });
  assert.equal(plain.status, 'error');
  assert.equal(called, false, 'a plain http address is refused before any request');
});

test('a read that failed for a reason that may not last is tried again, a few times in one run', async () => {
  const url = 'https://example.test/a';
  /** Answers the given replies in turn, the last one for good. */
  const inTurn = (...replies) => {
    const run = { requests: 0 };
    run.impl = async (_url, init) => replies[Math.min(run.requests++, replies.length - 1)](init);
    return run;
  };
  const answer = (status) => () => new Response(status === 200 ? 'there' : 'not now', { status });
  const broken = () => { throw new Error('the connection was reset'); };
  const silent = ({ signal }) => new Promise((_, reject) => signal.addEventListener('abort', () => reject(new Error('aborted'))));
  const cutOff = () => new Response(new ReadableStream({ start(c) { c.enqueue(new Uint8Array(3)); c.error(new Error('cut off')); } }));
  const retry = () => catalogCheck.secondTries({ pausesMs: [0, 0] });

  for (const [what, first] of Object.entries({ 408: answer(408), 429: answer(429), 503: answer(503), broken, silent, cutOff })) {
    const site = inTurn(first, first, answer(200));
    assert.deepEqual(await fetchBounded(url, { fetchImpl: site.impl, timeoutMs: 200, retry: retry() }), { status: 'ok', text: 'there' }, what);
    assert.equal(site.requests, 3, what);
    // Without `retry` the first failure stands.
    const once = inTurn(first, answer(200));
    assert.equal((await fetchBounded(url, { fetchImpl: once.impl, timeoutMs: 200 })).status, 'error', what);
    assert.equal(once.requests, 1, what);
  }
  // It gives up, and says what the last try met.
  const down = inTurn(broken, broken, answer(503));
  assert.deepEqual(await fetchBounded(url, { fetchImpl: down.impl, retry: retry() }), { status: 'error', message: `${url} answered HTTP 503` });
  assert.equal(down.requests, 3);
  // Another answer is the answer: a second try would only repeat it.
  for (const status of [200, 400, 401, 403, 404]) {
    const site = inTurn(answer(status));
    await fetchBounded(url, { fetchImpl: site.impl, retry: retry() });
    assert.equal(site.requests, 1, String(status));
  }
  // All reads of a run share the extra tries, so an outage is not waited out for each of them.
  const outage = inTurn(answer(503));
  const shared = catalogCheck.secondTries({ pausesMs: [0, 0], allowance: 5 });
  for (let n = 0; n < 20; n += 1) await fetchBounded(url, { fetchImpl: outage.impl, retry: shared });
  assert.equal(outage.requests, 20 + 5);
});

test('every remote read of the command line gets its second try', { skip: !!process.env.LANDING_ROOT }, () => {
  const twice = { CHECK_CATALOG_RETRY_PAUSES_MS: '0' };
  const failing = cliWithFakeFetchEnv({ ...twice, PV16_FAKE_FETCH_BUSY: '1' }, 'mirror', '--remote');
  assert.equal(failing.status, 0, failing.stdout + failing.stderr);
  const once = new Set(failing.urls);
  assert.equal(failing.urls.length, 2 * once.size, 'each address is asked for twice');
  const stubborn = cliWithFakeFetchEnv({ ...twice, PV16_FAKE_FETCH_BUSY: '2' }, 'mirror', '--remote');
  assert.equal(stubborn.status, 1, stubborn.stdout + stubborn.stderr);
  assert.match(stubborn.stdout, /FAIL \[mirror\] https:\/\/raw\.githubusercontent\.com\/\S+ answered HTTP 503/);
  for (const flag of ['--released-private', '--remote-repos']) {
    const run = cliWithFakeFetchEnv({ ...twice, PV16_FAKE_FETCH_BUSY: '1' }, 'missing', flag);
    if (run.urls.length === 0) continue; // No row asks for this check.
    assert.equal(run.urls.length > new Set(run.urls).size, true, flag);
  }
});

test('PV16 follows a redirect only to another https address, and never requests a plain http one', async () => {
  const site = (routes) => {
    const seen = [];
    const impl = async (url, init) => {
      seen.push({ url: String(url), redirect: init?.redirect });
      const route = routes[String(url)];
      if (!route) throw new Error(`unexpected request ${url}`);
      return route();
    };
    return { seen, impl };
  };
  const moved = (location, status = 302) => () => new Response(null, { status, headers: { location } });
  const ok = (body) => () => new Response(body, { status: 200 });
  const toHttp = site({ 'https://example.test/a': moved('http://example.test/b'), 'http://example.test/b': ok('plain') });
  const refused = await fetchBounded('https://example.test/a', { fetchImpl: toHttp.impl });
  assert.equal(refused.status, 'error');
  assert.match(refused.message, /http:\/\/example\.test\/b, which is not https/);
  assert.deepEqual(toHttp.seen.map((r) => r.url), ['https://example.test/a'], 'the http address is never requested');
  assert.ok(toHttp.seen.every((r) => r.redirect === 'manual'), 'every hop is followed by hand');
  const hops = site({ 'https://example.test/a': moved('/b', 301), 'https://example.test/b': moved('https://other.test/c', 308), 'https://other.test/c': ok('there') });
  assert.deepEqual(await fetchBounded('https://example.test/a', { fetchImpl: hops.impl }), { status: 'ok', text: 'there' });
  assert.deepEqual(hops.seen.map((r) => r.url), ['https://example.test/a', 'https://example.test/b', 'https://other.test/c']);
  const loop = site({ 'https://example.test/a': moved('https://example.test/a') });
  const looped = await fetchBounded('https://example.test/a', { fetchImpl: loop.impl, maxRedirects: 3 });
  assert.equal(looped.status, 'error');
  assert.match(looped.message, /more than 3 redirects/);
  assert.equal(loop.seen.length, 4);
  const nowhere = await fetchBounded('https://example.test/a', { fetchImpl: async () => new Response(null, { status: 302 }) });
  assert.equal(nowhere.status, 'error');
  assert.match(nowhere.message, /no Location/);
  // A fetch that followed a redirect by itself and landed on http is refused too.
  const landed = await fetchBounded('https://example.test/a', {
    fetchImpl: async () => ({ status: 200, ok: true, url: 'http://example.test/b', headers: new Headers(), body: null }),
  });
  assert.equal(landed.status, 'error');
  assert.match(landed.message, /not https/);
});

test('PV16 reads the default branch of each active row, in the folder the extension is built from', async () => {
  const rows = CATALOGS.extensions.items;
  const active = rows.filter((r) => r.status === 'active');
  const seen = [];
  const files = await fetchExtensionRepos(rows, { fetchImpl: async (url) => { seen.push(String(url)); return new Response('', { status: 404 }); } });
  assert.deepEqual(Object.keys(files).sort(), active.map((r) => r.id).sort());
  assert.equal(seen.length, active.length * PV16_FILES.length);
  const cdw = rows.find((r) => r.id === 'cdw');
  assert.equal(extensionRepoFileUrl(cdw, 'README.md'), 'https://raw.githubusercontent.com/BaranziniLab/biorouter-ucsf-cdw/HEAD/README.md');
  const gptr = rows.find((r) => r.id === 'gptr');
  assert.equal(extensionRepoFileUrl(gptr, 'NOTICE'), 'https://raw.githubusercontent.com/Broccolito/gptr/HEAD/mcp-bridge/NOTICE');
  assert.ok(seen.includes('https://raw.githubusercontent.com/Broccolito/gptr/HEAD/mcp-bridge/manifest.json'));
  // BiorOffice's .brxt is every file under extension/, where its README, NOTICE and manifest are.
  for (const file of PV16_FILES) {
    assert.ok(seen.includes(`https://raw.githubusercontent.com/BaranziniLab/biorouter-office/HEAD/extension/${file}`), file);
  }
  assert.ok(seen.every((u) => u.startsWith('https://raw.githubusercontent.com/')));
});

// ---- PV16: each extension's icon.svg at its released tag ---------------------
// An icon that passes the icon check (the export's drawing for the workflow).
const PV16_ICON = [
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#3a62a3" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">',
  '  <path d="M3 2.375L6.125 2.375A.625 .625 0 0 1 6.75 3L6.75 7.375A.625 .625 0 0 1 6.125 8L3 8A.625 .625 0 0 1 2.375 7.375L2.375 3A.625 .625 0 0 1 3 2.375Z"/>',
  '  <path d="M9.875 2.375L13 2.375A.625 .625 0 0 1 13.625 3L13.625 4.875A.625 .625 0 0 1 13 5.5L9.875 5.5A.625 .625 0 0 1 9.25 4.875L9.25 3A.625 .625 0 0 1 9.875 2.375Z"/>',
  '  <path d="M9.875 8L13 8A.625 .625 0 0 1 13.625 8.625L13.625 13A.625 .625 0 0 1 13 13.625L9.875 13.625A.625 .625 0 0 1 9.25 13L9.25 8.625A.625 .625 0 0 1 9.875 8Z"/>',
  '  <path d="M3 10.5L6.125 10.5A.625 .625 0 0 1 6.75 11.125L6.75 13A.625 .625 0 0 1 6.125 13.625L3 13.625A.625 .625 0 0 1 2.375 13L2.375 11.125A.625 .625 0 0 1 3 10.5Z"/>',
  '</svg>',
  '',
].join('\n');
const pv16IconRow = () => ({ id: 'pv16iconagent', status: 'active', repository: 'Example/pv16-icon', release: { tag: 'v1.0.0' } });
const iconOk = (text = PV16_ICON) => ({ status: 'ok', bytes: new TextEncoder().encode(text) });

test('the PV16 icon fixture passes the icon check', () => {
  const result = readIcon(PV16_ICON);
  assert.equal(result.ok, true, result.problems?.join(' '));
});

test('PV16 reads each active extension\'s icon.svg at its release tag, in the folder the extension is built from', async () => {
  const rows = CATALOGS.extensions.items;
  const active = rows.filter((r) => r.status === 'active');
  const seen = [];
  const icons = await catalogCheck.fetchExtensionIcons(rows, { fetchImpl: async (url) => { seen.push(String(url)); return new Response('', { status: 404 }); } });
  assert.deepEqual(Object.keys(icons).sort(), active.map((r) => r.id).sort());
  assert.equal(seen.length, active.length);
  for (const row of active) assert.ok(seen.includes(catalogCheck.extensionIconUrl(row)), row.id);
  assert.ok(seen.every((u) => u.startsWith('https://raw.githubusercontent.com/') && u.endsWith('/icon.svg') && !u.includes('/HEAD/')));
  const gptr = rows.find((r) => r.id === 'gptr');
  assert.equal(catalogCheck.extensionIconUrl(gptr), `https://raw.githubusercontent.com/Broccolito/gptr/${encodeURIComponent(gptr.release.tag)}/mcp-bridge/icon.svg`);
  const office = rows.find((r) => r.id === 'bioroffice');
  assert.equal(catalogCheck.extensionIconUrl(office), `https://raw.githubusercontent.com/BaranziniLab/biorouter-office/${office.release.tag}/extension/icon.svg`);
  const cdw = rows.find((r) => r.id === 'cdw');
  assert.equal(catalogCheck.extensionIconUrl(cdw), `https://raw.githubusercontent.com/BaranziniLab/biorouter-ucsf-cdw/${cdw.release.tag}/icon.svg`);
  // A tag is one path segment: a "+" or a "/" in it is encoded, never read as a path.
  assert.equal(catalogCheck.extensionIconUrl({ id: 'x', repository: 'o/r', release: { tag: 'a+b/c' } }), 'https://raw.githubusercontent.com/o/r/a%2Bb%2Fc/icon.svg');
  assert.equal(catalogCheck.extensionIconUrl({ id: 'x', repository: 'o/r', release: {} }), null);
  assert.equal(catalogCheck.extensionIconUrl({ id: 'x', repository: 'not a repo', release: { tag: 'v1' } }), null);
  // The default-branch reads are unchanged.
  assert.equal(extensionRepoFileUrl(cdw, 'NOTICE'), 'https://raw.githubusercontent.com/BaranziniLab/biorouter-ucsf-cdw/HEAD/NOTICE');
});

test('PV16 reads an icon as bytes, a byte order mark and all, and refuses one over 4 KB', async () => {
  const bom = new Uint8Array([0xef, 0xbb, 0xbf, ...new TextEncoder().encode(PV16_ICON)]);
  const got = await fetchBounded('https://example.test/icon.svg', { fetchImpl: async () => new Response(bom, { status: 200 }), as: 'bytes' });
  assert.equal(got.status, 'ok');
  assert.deepEqual([...got.bytes], [...bom]);
  const icons = await catalogCheck.fetchExtensionIcons([pv16IconRow()], { fetchImpl: async () => new Response('x'.repeat(5000), { status: 200 }) });
  assert.equal(icons.pv16iconagent.status, 'error');
  assert.match(icons.pv16iconagent.message, /larger than 4097 bytes/);
});

test('PV16 icons: an icon that passes and equals the mirror passes; every other case fails with its subject', () => {
  const row = pv16IconRow();
  const mirror = { [row.id]: Buffer.from(PV16_ICON) };
  const run = (icon, m = mirror, own = []) => catalogCheck.ruleExtensionIcons([row], icon === undefined ? {} : { [row.id]: icon }, { mirror: m, own });
  const subjects = (res) => res.failures.map((f) => f.subject);
  assert.deepEqual(run(iconOk()).failures, []);
  const missing = run({ status: 'missing' });
  assert.deepEqual(subjects(missing), ['icon:pv16iconagent']);
  assert.match(missing.failures[0].message, /Example\/pv16-icon\/v1\.0\.0\/icon\.svg does not exist/);
  assert.match(missing.failures[0].message, /docs\/extensions\/package-icons\.md/);
  assert.deepEqual(subjects(run({ status: 'error', message: 'no answer within 20000 ms' })), ['icon:pv16iconagent']);
  assert.deepEqual(subjects(run(undefined)), ['icon:pv16iconagent']);
  // The icon check's refusals: something that runs, a drawing off the grid.
  const script = run(iconOk(PV16_ICON.replace('<path', '<script>x</script><path')));
  assert.deepEqual(subjects(script), ['icon:pv16iconagent']);
  assert.match(script.failures[0].message, /does not pass the icon check/);
  assert.deepEqual(subjects(run(iconOk(PV16_ICON.replace('viewBox="0 0 16 16"', 'viewBox="0 0 24 24"')))), ['icon:pv16iconagent']);
  // A copy of one of Biorouter's own icons.
  const marks = readIcon(PV16_ICON).icon.marks;
  const own = [reference('the icon of Fixture', marks.flatMap((m) => partsOf(m.d)), 0.035, 'extension:fixture')];
  const copy = run(iconOk(), mirror, own);
  assert.deepEqual(subjects(copy), ['icon:pv16iconagent']);
  assert.match(copy.failures[0].message, /looks like the icon of Fixture/);
  // The mirror: absent, or a single byte apart.
  const absent = run(iconOk(), {});
  assert.deepEqual(subjects(absent), ['icon-mirror:pv16iconagent']);
  assert.match(absent.failures[0].message, /sync-icons\.mjs --only extension:pv16iconagent/);
  assert.deepEqual(subjects(run(iconOk(), { [row.id]: Buffer.from(PV16_ICON.replace('</svg>\n', '</svg>')) })), ['icon-mirror:pv16iconagent']);
  // Every failure is PV16, and a retired row is not read.
  assert.ok(run({ status: 'missing' }).failures.every((f) => f.rule === 'PV16'));
  assert.deepEqual(catalogCheck.ruleExtensionIcons([{ ...row, status: 'retired' }], {}, { mirror: {}, own: [] }).failures, []);
});

test('PV16 reads the mirror from catalog/icons/extension/<id>.svg', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'pv16-icon-mirror-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, 'icons', 'extension'), { recursive: true });
  writeFileSync(join(dir, 'icons', 'extension', 'pv16iconagent.svg'), PV16_ICON);
  const rows = [pv16IconRow(), { ...pv16IconRow(), id: 'pv16noicon' }, { ...pv16IconRow(), id: 'pv16retired', status: 'retired' }];
  const mirror = catalogCheck.readExtensionIconMirror(dir, rows);
  assert.deepEqual(Object.keys(mirror).sort(), ['pv16iconagent', 'pv16noicon']);
  assert.equal(Buffer.from(mirror.pv16iconagent).toString('utf8'), PV16_ICON);
  assert.equal(mirror.pv16noicon, null);
});

/** Runs check-catalog.mjs with the fake fetch preloaded; returns { status, stdout, urls }. */
function cliWithFakeFetch(mode, ...args) {
  return cliWithFakeFetchEnv({}, mode, ...args);
}

/**
 * cliWithFakeFetch with `env` laid over this process's environment (an
 * undefined value removes the variable). A failed read gets no second try unless
 * `env` sets CHECK_CATALOG_RETRY_PAUSES_MS. Also returns `auth`: one
 * "<url> authorization|none" line per request, as the fake fetch logs it.
 */
function cliWithFakeFetchEnv(env, mode, ...args) {
  const root = mkdtempSync(join(tmpdir(), 'check-catalog-pv16-'));
  try {
    const log = join(root, 'fetch.log');
    const authLog = join(root, 'auth.log');
    writeFileSync(log, '');
    writeFileSync(authLog, '');
    const childEnv = { ...process.env, CHECK_CATALOG_RETRY_PAUSES_MS: '', ...env, PV16_FAKE_FETCH_LOG: log, PV16_FAKE_FETCH_AUTH_LOG: authLog, PV16_FAKE_FETCH_MODE: mode };
    for (const [name, value] of Object.entries(childEnv)) if (value === undefined) delete childEnv[name];
    const r = spawnSync(
      process.execPath,
      ['--import', pathToFileURL(join(PV16_DIR, 'fake-fetch.mjs')).href, join(SCRIPTS, 'check-catalog.mjs'), ...args],
      { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, env: childEnv }
    );
    const lines = (file) => readFileSync(file, 'utf8').split('\n').filter(Boolean);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr, urls: lines(log), auth: lines(authLog) };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('a pinned app addition copies only its row and verifies both source catalogs', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'app-skill-addition-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { repo, commit } = skillsRepo(root);
  const landing = landingCopy(root);
  const dir = join(landing, 'catalog');
  for (const name of ['extensions.json', 'jobs.json']) cpSync(join(LANDING, 'catalog', name), join(dir, name));

  const serialize = (doc) => `${JSON.stringify(doc, null, 2)}\n`;
  const baseRow = {
    id: 'fixture-app-base',
    display_name: 'Fixture app base',
    category: 'core',
    status: 'active',
    source: { origin: 'in-house' },
    licence: 'MIT',
  };
  const id = 'fixture-app-addition';
  const sha256 = 'a'.repeat(64);
  const added = {
    ...baseRow,
    id,
    display_name: 'Fixture app addition',
    version: '1.0.1',
    release: { tag: `skill-${id}`, asset: `${id}.zip`, sha256 },
  };
  const base = { format: 2, description: 'base', items: [baseRow] };
  const supplement = {
    format: 2,
    description: 'changed upstream description',
    items: [{ ...baseRow, licence: 'Apache-2.0' }, added, { ...baseRow, id: 'fixture-app-unrelated' }],
  };
  const baseCommit = commit({ 'catalog.json': serialize(base), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'base');
  const addCommit = commit({ 'catalog.json': serialize(supplement) }, 'addition with unrelated changes');
  const pin = { id, commit: addCommit, version: added.version, sha256 };
  const pinFile = join(dir, 'app-skill-addition.json');
  const writePins = (...pins) => writeFileSync(pinFile, serialize({ format: 2, additions: pins }));
  writePins(pin);
  const syncBase = (sha = baseCommit) => sync('--skills-repo', repo, '--commit', sha, '--mirror-only', '--landing-dir', landing);
  const run = syncBase();
  assert.equal(run.status, 0, run.stderr);
  const mirrorPath = join(dir, 'skills.json');
  const mirror = readFileSync(mirrorPath, 'utf8');
  const expected = { source_commit: baseCommit, ...base, items: [baseRow, added] };
  assert.equal(mirror, serialize(expected));

  const credits = buildCredits(loadCatalogs(dir));
  const previousCredits = buildCredits({ skills: { source_commit: baseCommit, ...base } });
  assert.equal(credits.skills_commit, baseCommit);
  assert.deepEqual(credits.skills[baseRow.id], previousCredits.skills[baseRow.id]);
  assert.ok(credits.skills[id].record.includes(`/blob/${addCommit}/`));
  assert.ok(credits.skills[id].licence_files.includes(`/blob/${addCommit}/`));

  const catalogs = join(root, 'remote-catalogs');
  mkdirSync(catalogs);
  writeFileSync(join(catalogs, `${baseCommit}.json`), serialize(base));
  writeFileSync(join(catalogs, `${addCommit}.json`), serialize(supplement));
  const args = ['--json', '--catalog', dir];
  const checkLocal = () => spawnSync(
    process.execPath, [join(SCRIPTS, 'check-catalog.mjs'), ...args, '--skills-repo', repo],
    { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
  );
  const checkRemote = () => cliWithFakeFetchEnv({ PV16_FAKE_FETCH_CATALOGS: catalogs }, 'mirror', ...args, '--remote');
  const mirrorErrors = (result) => {
    assert.ok(result.stdout, result.stderr);
    return JSON.parse(result.stdout).errors.filter((error) => error.rule === 'mirror');
  };
  assert.deepEqual(mirrorErrors(checkLocal()), []);
  const remote = checkRemote();
  assert.deepEqual(mirrorErrors(remote), []);
  const requestedCommits = remote.urls.filter((url) => url.endsWith('/catalog.json')).map((url) => url.split('/').at(-2));
  assert.deepEqual(requestedCommits, [baseCommit, addCommit]);
  writeFileSync(mirrorPath, serialize({ ...expected, items: [baseRow, { ...added, summary: 'tampered' }] }));
  for (const checkSource of [checkLocal, checkRemote]) {
    assert.match(mirrorErrors(checkSource()).at(0)?.message ?? '', /skills\.json differs/);
  }
  writeFileSync(mirrorPath, mirror);

  const missingSupplement = join(catalogs, `${addCommit}.json`);
  rmSync(missingSupplement);
  assert.match(mirrorErrors(checkRemote()).at(0)?.message ?? '', /HTTP 404/);

  const heldOverlap = catalogCheck.compareMirror('base', serialize(base), mirror, [id], [pin], new Map([[addCommit, serialize(supplement)]]));
  assert.match(heldOverlap.find((error) => error.subject === `addition:${id}`)?.message ?? '', /held by the app/);

  const baseCollision = syncBase(addCommit);
  assert.equal(baseCollision.status, 1);
  assert.match(baseCollision.stderr, /already in the base catalog/);
  writePins({ ...pin, sha256: 'b'.repeat(64) });
  const wrongHash = syncBase();
  assert.equal(wrongHash.status, 1);
  assert.match(wrongHash.stderr, /matching the pinned release/);
  writePins({ ...pin, commit: 'main' });
  const mutablePin = syncBase();
  assert.equal(mutablePin.status, 1);
  assert.match(mutablePin.stderr, /must pin each skill by id, commit, version and SHA-256/);
  writePins({ ...pin, note: 'an extra key' });
  assert.match(syncBase().stderr, /must pin each skill by id, commit, version and SHA-256/);
  writePins(pin, pin);
  const twice = syncBase();
  assert.equal(twice.status, 1);
  assert.match(twice.stderr, /pins fixture-app-addition twice/);
  for (const doc of [{ format: 1, ...pin }, { format: 2, additions: [] }, { format: 2, additions: [pin], description: 'x' }]) {
    writeFileSync(pinFile, serialize(doc));
    const refused = syncBase();
    assert.equal(refused.status, 1, JSON.stringify(doc));
    assert.match(refused.stderr, /must be \{"format": 2, "additions": \[\.\.\.\]\} with at least one pinned skill/);
  }
  assert.equal(readFileSync(mirrorPath, 'utf8'), mirror);
});

test('several pinned additions keep file order, read each commit once and link credits to their own commit', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'app-skill-additions-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { repo, commit } = skillsRepo(root);
  const landing = landingCopy(root);
  const dir = join(landing, 'catalog');
  for (const name of ['extensions.json', 'jobs.json']) cpSync(join(LANDING, 'catalog', name), join(dir, name));

  const serialize = (doc) => `${JSON.stringify(doc, null, 2)}\n`;
  const row = (id, version, hex) => ({
    id,
    display_name: id,
    category: 'core',
    status: 'active',
    source: { origin: 'in-house' },
    licence: 'MIT',
    version,
    release: { tag: `skill-${id}`, asset: `${id}.zip`, sha256: hex.repeat(64) },
  });
  const baseRow = row('fixture-base', '1.0.0', 'a');
  const first = row('fixture-first', '1.0.1', 'b');
  const second = row('fixture-second', '2.0.0', 'c');
  const third = row('fixture-third', '1.2.0', 'd');
  const base = { format: 2, description: 'base', items: [baseRow] };
  // One later commit carries the first row; a second carries the other two, a
  // changed base row and an unpublished row that is not pinned.
  const early = { format: 2, description: 'early', items: [baseRow, first] };
  const late = {
    format: 2,
    description: 'late',
    items: [{ ...baseRow, licence: 'Apache-2.0' }, { ...first, version: '1.0.2' }, second, third, row('fixture-unpinned', '0.1.0', 'e')],
  };
  const baseCommit = commit({ 'catalog.json': serialize(base), 'scripts/lib/catalog-rules.mjs': RULES_TEXT }, 'base');
  const earlyCommit = commit({ 'catalog.json': serialize(early) }, 'early');
  const lateCommit = commit({ 'catalog.json': serialize(late) }, 'late');
  const pin = (r, sha) => ({ id: r.id, commit: sha, version: r.version, sha256: r.release.sha256 });
  // File order, not commit order: the late pair comes first, and the early row last.
  const pins = [pin(third, lateCommit), pin(first, earlyCommit), pin(second, lateCommit)];
  writeFileSync(join(dir, 'app-skill-addition.json'), serialize({ format: 2, additions: pins }));
  const run = sync('--skills-repo', repo, '--commit', baseCommit, '--mirror-only', '--landing-dir', landing);
  assert.equal(run.status, 0, run.stderr);
  const mirrorPath = join(dir, 'skills.json');
  const mirror = readFileSync(mirrorPath, 'utf8');
  assert.equal(mirror, serialize({ source_commit: baseCommit, ...base, items: [baseRow, third, first, second] }));

  const catalogs = loadCatalogs(dir);
  assert.deepEqual(catalogs.skills.appAdditions, pins);
  assert.deepEqual(additionCommits(pins), [lateCommit, earlyCommit]);
  const credits = buildCredits(catalogs);
  assert.equal(credits.skills_commit, baseCommit);
  assert.deepEqual(credits.skills[baseRow.id], buildCredits({ skills: { source_commit: baseCommit, ...base } }).skills[baseRow.id]);
  for (const [r, sha] of [[first, earlyCommit], [second, lateCommit], [third, lateCommit]]) {
    assert.ok(credits.skills[r.id].record.includes(`/blob/${sha}/`), r.id);
  }

  const remoteDir = join(root, 'remote-catalogs');
  mkdirSync(remoteDir);
  for (const [sha, doc] of [[baseCommit, base], [earlyCommit, early], [lateCommit, late]]) {
    writeFileSync(join(remoteDir, `${sha}.json`), serialize(doc));
  }
  const args = ['--json', '--catalog', dir];
  const checkLocal = () => spawnSync(
    process.execPath, [join(SCRIPTS, 'check-catalog.mjs'), ...args, '--skills-repo', repo],
    { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
  );
  const checkRemote = () => cliWithFakeFetchEnv({ PV16_FAKE_FETCH_CATALOGS: remoteDir }, 'mirror', ...args, '--remote');
  const mirrorErrors = (result) => {
    assert.ok(result.stdout, result.stderr);
    return JSON.parse(result.stdout).errors.filter((error) => error.rule === 'mirror');
  };
  assert.deepEqual(mirrorErrors(checkLocal()), []);
  const remote = checkRemote();
  assert.deepEqual(mirrorErrors(remote), []);
  const requested = remote.urls.filter((url) => url.endsWith('/catalog.json')).map((url) => url.split('/').at(-2));
  assert.deepEqual(requested, [baseCommit, lateCommit, earlyCommit], 'the base, then each addition commit once');

  // A row moved out of file order no longer matches what the pins give.
  writeFileSync(mirrorPath, serialize({ source_commit: baseCommit, ...base, items: [baseRow, first, third, second] }));
  for (const checkSource of [checkLocal, checkRemote]) {
    assert.match(mirrorErrors(checkSource()).at(0)?.message ?? '', /skills\.json differs/);
  }
  writeFileSync(mirrorPath, mirror);

  // An unreadable commit fails each addition pinned to it, and nothing else.
  rmSync(join(remoteDir, `${lateCommit}.json`));
  const missing = mirrorErrors(checkRemote());
  assert.deepEqual(missing.map((e) => e.subject).sort(), [`addition:${second.id}`, `addition:${third.id}`]);
  assert.ok(missing.every((e) => /HTTP 404/.test(e.message)));

  // Pinning a version the commit does not carry names that addition.
  const stale = catalogCheck.compareMirror('base', serialize(base), mirror, [], [pin(first, lateCommit)], new Map([[lateCommit, serialize(late)]]));
  assert.equal(stale.at(0)?.subject, `addition:${first.id}`);
  assert.match(stale.at(0)?.message ?? '', /must have one active row matching the pinned release/);
});

// A default run (no --skills-repo, no --remote) has one check on the added row:
// pinnedSkillRow, called by checkCatalogs on what loadCatalogs reads. These
// tests change each thing it compares once, in the pin or in the committed
// mirror row, and read the result through that path.

/**
 * A copy of the committed catalog folder with an app-skill-addition.json, as a
 * listing change would commit it: the committed pin when there is one,
 * otherwise the first active row with a release, pinned at source_commit so its
 * credits stay what they are. writeRows rewrites skills.json with the pinned
 * row replaced by the rows given.
 */
function pinnedCatalog(t) {
  const root = mkdtempSync(join(tmpdir(), 'app-skill-pin-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, 'catalog');
  cpSync(join(LANDING, 'catalog'), dir, { recursive: true });
  const serialize = (doc) => `${JSON.stringify(doc, null, 2)}\n`;
  const skills = JSON.parse(readFileSync(join(dir, 'skills.json'), 'utf8'));
  const pins = CATALOGS.skills.appAdditions ?? [];
  const committed = pins[0];
  const row = skills.items.find((r) => (committed
    ? r.id === committed.id
    : r.status === 'active' && r.version && r.release?.sha256 && r.release.tag === `skill-${r.id}` && r.release.asset === `${r.id}.zip`));
  assert.ok(row, 'the committed skills catalog has an active row with a release to pin');
  const pin = committed ?? { id: row.id, commit: skills.source_commit, version: row.version, sha256: row.release.sha256 };
  // The other committed pins stay as they are; only this one changes.
  const writePin = (p) => writeFileSync(
    join(dir, 'app-skill-addition.json'),
    serialize({ format: 2, additions: committed ? pins.map((x) => (x.id === pin.id ? p : x)) : [p] })
  );
  const writeRows = (...rows) => {
    const items = skills.items.flatMap((r) => (r.id === pin.id ? rows : [r]));
    writeFileSync(join(dir, 'skills.json'), serialize({ ...skills, items }));
  };
  writePin(pin);
  return { dir, pin, row, writePin, writeRows };
}
const PINNED_ROW_MISMATCH = /must have one active row matching the pinned release, version and SHA-256/;
/** The failures the default check reports on the addition, read from `dir` as the CLI reads it. */
const additionFailures = (dir, id) =>
  check({ catalogs: loadCatalogs(dir) }).errors.filter((e) => e.rule === 'mirror' && e.subject === `addition:${id}`);
/** The same hex string with its first digit changed. */
const otherHex = (hex) => `${hex[0] === '0' ? '1' : '0'}${hex.slice(1)}`;

test('the default check passes an addition whose committed mirror row matches its pin', (t) => {
  const { dir, pin } = pinnedCatalog(t);
  const catalogs = loadCatalogs(dir);
  assert.deepEqual(catalogs.skills.appAdditions.find((a) => a.id === pin.id), pin);
  assert.deepEqual(check({ catalogs }).errors.map((e) => `[${e.rule}] ${e.subject}: ${e.message}`), []);
});

test('the default check fails an addition pin whose version is not the mirror row\'s', (t) => {
  const { dir, pin, writePin } = pinnedCatalog(t);
  const version = pin.version.replace(/\d+$/, (n) => String(Number(n) + 1));
  writePin({ ...pin, version });
  const failures = additionFailures(dir, pin.id);
  assert.equal(failures.length, 1, `pin ${version} against a ${pin.version} row`);
  assert.match(failures[0].message, PINNED_ROW_MISMATCH);
});

for (const [what, rowsFor] of [
  ['release SHA-256', (row) => [{ ...row, release: { ...row.release, sha256: otherHex(row.release.sha256) } }]],
  ['release tag', (row) => [{ ...row, release: { ...row.release, tag: `${row.release.tag}-old` } }]],
  ['release asset', (row) => [{ ...row, release: { ...row.release, asset: `${row.id}-old.zip` } }]],
  ['status', (row) => [{ ...row, status: 'retired' }]],
  ['row count', (row) => [row, row]],
]) {
  test(`the default check fails a committed mirror row whose ${what} disagrees with the addition pin`, (t) => {
    const { dir, pin, row, writeRows } = pinnedCatalog(t);
    writeRows(...rowsFor(row));
    const failures = additionFailures(dir, pin.id);
    assert.equal(failures.length, 1, `${what}: ${JSON.stringify(failures)}`);
    assert.match(failures[0].message, PINNED_ROW_MISMATCH);
  });
}

test('check-catalog with no --skills-repo or --remote fails a mirror row whose SHA-256 is not pinned, offline', { skip: !!process.env.LANDING_ROOT }, (t) => {
  const { dir, pin, row, writeRows } = pinnedCatalog(t);
  const run = () => {
    const r = cliWithFakeFetch('refuse', '--json', '--catalog', dir);
    assert.deepEqual(r.urls, [], 'a default run makes no request');
    assert.ok(r.stdout, r.stderr);
    return { status: r.status, errors: JSON.parse(r.stdout).errors };
  };
  const valid = run();
  assert.equal(valid.status, 0, JSON.stringify(valid.errors));
  assert.deepEqual(valid.errors, []);
  writeRows({ ...row, release: { ...row.release, sha256: otherHex(row.release.sha256) } });
  const tampered = run();
  assert.equal(tampered.status, 1);
  assert.match(tampered.errors.find((e) => e.rule === 'mirror' && e.subject === `addition:${pin.id}`)?.message ?? '', PINNED_ROW_MISMATCH);
});

test('PV16 is opt-in: a default run fetches nothing, --remote fetches only the mirror', { skip: !!process.env.LANDING_ROOT }, () => {
  const plain = cliWithFakeFetch('refuse');
  assert.equal(plain.status, 0, plain.stdout + plain.stderr);
  assert.deepEqual(plain.urls, []);
  const remote = cliWithFakeFetch('mirror', '--remote');
  assert.equal(remote.status, 0, remote.stdout + remote.stderr);
  assert.equal(remote.urls.length, 2 + additionCommits(CATALOGS.skills.appAdditions).length);
  assert.ok(remote.urls.every((u) => u.startsWith('https://raw.githubusercontent.com/BaranziniLab/biorouter-skills/')));
  assert.doesNotMatch(remote.stdout, /PV16/);
});

test('--remote-repos runs PV16 against every active extension repository', { skip: !!process.env.LANDING_ROOT }, () => {
  const active = CATALOGS.extensions.items.filter((r) => r.status === 'active');
  const run = cliWithFakeFetch('missing', '--remote-repos');
  assert.equal(run.status, 1, run.stdout + run.stderr);
  // Three files on each default branch, and the icon at each release tag.
  assert.equal(run.urls.length, active.length * (PV16_FILES.length + 1));
  for (const row of active) assert.ok(run.urls.includes(catalogCheck.extensionIconUrl(row)), `${row.id}'s icon was not read`);
  for (const row of active) assert.match(run.stdout, new RegExp(`FAIL \\[PV16\\] extension ${row.id}: .*icon\\.svg does not exist`));
  assert.ok(!run.urls.some((u) => u.includes('biorouter-skills')), '--remote-repos alone does not fetch the mirror');
  for (const row of active) assert.match(run.stdout, new RegExp(`FAIL \\[PV16\\] extension ${row.id}: `));
});

test('the release check requires published metadata, the pinned commit and all active private keys', async (t) => {
  const tag = 'v12.34.56';
  const commit = 'a'.repeat(40);
  const pin = { tag, commit };
  const api = 'https://api.github.com/repos/BaranziniLab/biorouter';
  const releaseUrl = `${api}/releases/tags/${tag}`;
  const tagUrl = `${api}/git/ref/tags/${tag}`;
  const sourceUrl = `https://raw.githubusercontent.com/BaranziniLab/biorouter/${commit}/crates/biorouter/src/privacy/registry_private.rs`;
  const rows = [
    { id: 'sample-id', manifest_name: 'Sample Manifest', status: 'active', privacy: 'private' },
    { id: 'sample-public', status: 'active', privacy: 'public' },
    { id: 'sample-retired', status: 'retired', privacy: 'private' },
  ];
  const files = {
    [releaseUrl]: JSON.stringify({ tag_name: tag, draft: false, prerelease: false, published_at: '2026-01-01T00:00:00Z' }),
    [tagUrl]: JSON.stringify({ ref: `refs/tags/${tag}`, object: { type: 'commit', sha: commit } }),
    [sourceUrl]: 'pub const PRIVATE_EXTENSIONS: &[&str] = &["sample-id", "samplemanifest"];',
  };
  async function checkRelease(overrides = {}, expectedUrls = Object.keys(files)) {
    const replies = { ...files, ...overrides };
    const requests = [];
    const failures = await checkPrivateRelease(rows, {
      pin,
      fetchImpl: async (url) => {
        requests.push(url);
        const reply = replies[url];
        return reply === undefined ? new Response(null, { status: 404 }) : new Response(reply);
      },
    });
    assert.deepEqual(requests, expectedUrls);
    return failures;
  }
  await t.test('public and inactive rows require no release metadata', async () => {
    const fetchImpl = () => assert.fail('no network request was expected');
    assert.deepEqual(await checkPrivateRelease(rows.slice(1), { pin, fetchImpl }), []);
  });
  await t.test('published data covers the active private row', async () => {
    assert.deepEqual(await checkRelease(), []);
  });
  for (const [name, reply] of [
    ['missing release', undefined],
    ['draft', files[releaseUrl].replace('"draft":false', '"draft":true')],
    ['prerelease', files[releaseUrl].replace('"prerelease":false', '"prerelease":true')],
    ['unpublished release', files[releaseUrl].replace('"2026-01-01T00:00:00Z"', 'null')],
  ]) {
    await t.test(name, async () => {
      assert.match((await checkRelease({ [releaseUrl]: reply }, [releaseUrl]))[0].message, /published stable release/);
    });
  }
  await t.test('a retargeted tag cannot supply the allowlist', async () => {
    const wrongTag = files[tagUrl].replace(commit, 'b'.repeat(40));
    assert.match((await checkRelease({ [tagUrl]: wrongTag }, [releaseUrl, tagUrl]))[0].message, /pinned commit/);
  });
  await t.test('a missing allowlist cannot be supplied by the checkout', async () => {
    assert.match((await checkRelease({ [sourceUrl]: undefined }))[0].message, /allowlist/);
  });
  await t.test('a manifest key must occur in the allowlist itself', async () => {
    const source = '// "samplemanifest"\npub const PRIVATE_EXTENSIONS: &[&str] = &["sample-id"];';
    assert.match((await checkRelease({ [sourceUrl]: source }))[0].message, /samplemanifest/);
  });
});

// Brief 11. An app from RECORDS_TIER_AT_INSTALL_SINCE on records a row's tier
// in the install receipt, so once the pin reaches that release a private row
// no release compiled is accepted. Until the constant is set the gate is
// today's. Every id here is invented.
test('the release check accepts an uncompiled private row only once the pin records the tier at install', async (t) => {
  const commit = 'c'.repeat(40);
  const api = 'https://api.github.com/repos/BaranziniLab/biorouter';
  const uncompiled = { id: 'example-private', manifest_name: 'Example Private', status: 'active', privacy: 'private' };
  const compiled = { id: 'example-compiled', manifest_name: 'example-compiled', status: 'active', privacy: 'private' };
  async function check(rows, tag, since) {
    const replies = {
      [`${api}/releases/tags/${tag}`]: JSON.stringify({ tag_name: tag, draft: false, prerelease: false, published_at: '2026-01-01T00:00:00Z' }),
      [`${api}/git/ref/tags/${tag}`]: JSON.stringify({ ref: `refs/tags/${tag}`, object: { type: 'commit', sha: commit } }),
      [`https://raw.githubusercontent.com/BaranziniLab/biorouter/${commit}/crates/biorouter/src/privacy/registry_private.rs`]:
        'pub const PRIVATE_EXTENSIONS: &[&str] = &["example-compiled"];',
    };
    const options = {
      pin: { tag, commit },
      fetchImpl: async (url) => (replies[url] === undefined ? new Response(null, { status: 404 }) : new Response(replies[url])),
    };
    if (since !== undefined) options.recordsTierSince = since;
    return checkPrivateRelease(rows, options);
  }
  const refused = (failures) => {
    assert.equal(failures.length, 1, JSON.stringify(failures));
    assert.equal(failures[0].rule, 'released-private');
    assert.equal(failures[0].subject, 'example-private');
    assert.match(failures[0].message, /"example-private"/);
  };

  await t.test('the constant is unset until a release records the tier', () => {
    assert.equal(RECORDS_TIER_AT_INSTALL_SINCE, null);
  });
  await t.test('unset, an uncompiled private row is refused as today', async () => {
    refused(await check([uncompiled, compiled], 'v2.1.0'));
  });
  await t.test('a pin below the constant refuses an uncompiled private row', async () => {
    refused(await check([uncompiled, compiled], 'v2.0.9', 'v2.1.0'));
  });
  await t.test('a pin at the constant accepts it', async () => {
    assert.deepEqual(await check([uncompiled, compiled], 'v2.1.0', 'v2.1.0'), []);
  });
  await t.test('a pin above the constant accepts it, compared as numbers', async () => {
    assert.deepEqual(await check([uncompiled, compiled], 'v2.10.0', 'v2.9.0'), []);
  });
  await t.test('a compiled row passes either way', async () => {
    for (const [tag, since] of [['v2.0.9', 'v2.1.0'], ['v2.1.0', 'v2.1.0'], ['v2.1.0', null]]) {
      assert.deepEqual(await check([compiled], tag, since), [], `${tag} against ${since}`);
    }
  });
  await t.test('a constant that names no release keeps today\'s rule', async () => {
    refused(await check([uncompiled, compiled], 'v2.1.0', 'next'));
  });
  await t.test('a pin that is not a published stable release still fails', async () => {
    const failures = await checkPrivateRelease([uncompiled], {
      pin: { tag: 'v2.1.0', commit },
      recordsTierSince: 'v2.1.0',
      fetchImpl: async () => new Response(null, { status: 404 }),
    });
    assert.match(failures[0].message, /published stable release/);
  });
});

// GitHub's API allows 60 unauthenticated requests an hour per address, and a
// hosted runner shares its address with other jobs, so --released-private
// answered 403 at random in CI. It now reads the API with GITHUB_TOKEN (else
// GH_TOKEN). The token is a credential: it goes to https://api.github.com and
// nowhere else, never on a redirect hop, and never into a message. The value
// below is invented.
const FAKE_TOKEN = 'fake-token-for-check-catalog-tests-0123456789';

/** A fetchImpl that records each request's URL and Authorization header, answering from `routes` (a 404 otherwise). */
function recordingFetch(routes = {}) {
  const seen = [];
  const impl = async (url, init) => {
    seen.push({ url: String(url), authorization: new Headers(init?.headers).get('authorization') });
    const route = routes[String(url)];
    return route ? route(init) : new Response(null, { status: 404 });
  };
  return { seen, impl };
}

test('the GitHub token comes from GITHUB_TOKEN, else GH_TOKEN, trimmed', () => {
  assert.equal(githubApiToken({}), null);
  assert.equal(githubApiToken({ GITHUB_TOKEN: '', GH_TOKEN: '  \n' }), null);
  assert.equal(githubApiToken({ GITHUB_TOKEN: ` ${FAKE_TOKEN}\n` }), FAKE_TOKEN);
  assert.equal(githubApiToken({ GH_TOKEN: FAKE_TOKEN }), FAKE_TOKEN);
  assert.equal(githubApiToken({ GITHUB_TOKEN: 'first', GH_TOKEN: 'second' }), 'first');
  assert.equal(githubApiToken({ GITHUB_TOKEN: ' ', GH_TOKEN: 'second' }), 'second');
});

test('a GitHub token is sent to https://api.github.com and to no other address', async () => {
  assert.equal(GITHUB_API_ORIGIN, 'https://api.github.com');
  const ok = () => new Response('{}', { status: 200 });
  const sentTo = async (url, githubToken) => {
    const site = recordingFetch({ [url]: ok });
    const result = await fetchBounded(url, { fetchImpl: site.impl, githubToken });
    assert.equal(result.status, 'ok', `${url}: ${result.message}`);
    assert.equal(site.seen.length, 1);
    return site.seen[0].authorization;
  };
  const api = 'https://api.github.com/repos/example/example/releases/tags/v0.0.1';
  assert.equal(await sentTo(api, FAKE_TOKEN), `Bearer ${FAKE_TOKEN}`);
  assert.equal(await sentTo(api, ` ${FAKE_TOKEN}\n`), `Bearer ${FAKE_TOKEN}`, 'the token is trimmed');
  // The same origin however it is spelled.
  assert.equal(await sentTo('https://API.GitHub.com/repos/a/b', FAKE_TOKEN), `Bearer ${FAKE_TOKEN}`);
  assert.equal(await sentTo('https://api.github.com:443/repos/a/b', FAKE_TOKEN), `Bearer ${FAKE_TOKEN}`);
  // No token, no header: the request is what it was before tokens.
  for (const none of [null, undefined, '', '  \n']) assert.equal(await sentTo(api, none), null, JSON.stringify(none));
  {
    const site = recordingFetch({ [api]: ok });
    await fetchBounded(api, { fetchImpl: site.impl });
    assert.equal(site.seen[0].authorization, null, 'no githubToken option sends no header');
  }
  // Every other address, look-alikes included, gets no header.
  for (const other of [
    'https://raw.githubusercontent.com/example/example/HEAD/README.md',
    'https://github.com/example/example/releases/download/v0.0.1/a.zip',
    'https://uploads.github.com/repos/a/b',
    'https://api.github.com.example.test/repos/a/b',
    'https://example.test/https://api.github.com/repos/a/b',
    'https://api.github.com@example.test/repos/a/b',
    'https://user:secret@api.github.com/repos/a/b',
    'https://api.github.com:8443/repos/a/b',
  ]) {
    assert.equal(isGithubApiUrl(other), false, other);
    assert.equal(await sentTo(other, FAKE_TOKEN), null, other);
  }
  assert.equal(isGithubApiUrl(api), true);
  assert.equal(isGithubApiUrl('http://api.github.com/repos/a/b'), false);
  assert.equal(isGithubApiUrl('not an address'), false);
});

test('a GitHub token is never carried across a redirect, and never shows in a message', async () => {
  const api = 'https://api.github.com/repos/a/b/releases/tags/v0.0.1';
  const moved = (location, status = 302) => () => new Response(null, { status, headers: { location } });
  const ok = () => new Response('there', { status: 200 });
  // To another host.
  const away = recordingFetch({ [api]: moved('https://example.test/b'), 'https://example.test/b': ok });
  assert.deepEqual(await fetchBounded(api, { fetchImpl: away.impl, githubToken: FAKE_TOKEN }), { status: 'ok', text: 'there' });
  assert.deepEqual(away.seen, [
    { url: api, authorization: `Bearer ${FAKE_TOKEN}` },
    { url: 'https://example.test/b', authorization: null },
  ]);
  // Back to the API itself: a redirect hop never carries it either.
  const home = recordingFetch({ [api]: moved('/repositories/1/releases/tags/v0.0.1', 301), 'https://api.github.com/repositories/1/releases/tags/v0.0.1': ok });
  assert.equal((await fetchBounded(api, { fetchImpl: home.impl, githubToken: FAKE_TOKEN })).status, 'ok');
  assert.deepEqual(home.seen.map((r) => r.authorization), [`Bearer ${FAKE_TOKEN}`, null]);
  // A redirect from another host to the API does not gain it.
  const start = 'https://example.test/a';
  const toApi = recordingFetch({ [start]: moved(api), [api]: ok });
  assert.equal((await fetchBounded(start, { fetchImpl: toApi.impl, githubToken: FAKE_TOKEN })).status, 'ok');
  assert.deepEqual(toApi.seen.map((r) => r.authorization), [null, null]);
  // An error that quotes the request (here, a thrown one) is scrubbed.
  const quoting = async (url, init) => {
    throw new Error(`refused ${new Headers(init?.headers).get('authorization')}`);
  };
  const thrown = await fetchBounded(api, { fetchImpl: quoting, githubToken: FAKE_TOKEN });
  assert.equal(thrown.status, 'error');
  assert.ok(!thrown.message.includes(FAKE_TOKEN), thrown.message);
  assert.match(thrown.message, /refused Bearer <token>/);
  // A 403 is still a failure, authenticated or not.
  for (const githubToken of [FAKE_TOKEN, null]) {
    const denied = recordingFetch({ [api]: () => new Response('{"message":"API rate limit exceeded"}', { status: 403 }) });
    const result = await fetchBounded(api, { fetchImpl: denied.impl, githubToken });
    assert.equal(result.status, 'error');
    assert.match(result.message, /answered HTTP 403/);
  }
});

test('the release check sends the token with its two API reads only, and a 403 still fails it', async (t) => {
  const tag = 'v12.34.56';
  const commit = 'd'.repeat(40);
  const api = 'https://api.github.com/repos/BaranziniLab/biorouter';
  const releaseUrl = `${api}/releases/tags/${tag}`;
  const tagUrl = `${api}/git/ref/tags/${tag}`;
  const sourceUrl = `https://raw.githubusercontent.com/BaranziniLab/biorouter/${commit}/crates/biorouter/src/privacy/registry_private.rs`;
  const rows = [{ id: 'sample-id', manifest_name: 'sample-id', status: 'active', privacy: 'private' }];
  const reply = (text) => () => new Response(text, { status: 200 });
  const routes = {
    [releaseUrl]: reply(JSON.stringify({ tag_name: tag, draft: false, prerelease: false, published_at: '2026-01-01T00:00:00Z' })),
    [tagUrl]: reply(JSON.stringify({ ref: `refs/tags/${tag}`, object: { type: 'commit', sha: commit } })),
    [sourceUrl]: reply('pub const PRIVATE_EXTENSIONS: &[&str] = &["sample-id"];'),
  };
  await t.test('with a token, the API reads carry it and the raw read does not', async () => {
    const site = recordingFetch(routes);
    assert.deepEqual(await checkPrivateRelease(rows, { pin: { tag, commit }, fetchImpl: site.impl, githubToken: FAKE_TOKEN }), []);
    assert.deepEqual(site.seen, [
      { url: releaseUrl, authorization: `Bearer ${FAKE_TOKEN}` },
      { url: tagUrl, authorization: `Bearer ${FAKE_TOKEN}` },
      { url: sourceUrl, authorization: null },
    ]);
  });
  await t.test('with no token, nothing carries one', async () => {
    const site = recordingFetch(routes);
    assert.deepEqual(await checkPrivateRelease(rows, { pin: { tag, commit }, fetchImpl: site.impl, githubToken: null }), []);
    assert.deepEqual(site.seen.map((r) => r.authorization), [null, null, null]);
  });
  await t.test('a 403 fails the check, and the failure does not quote the token', async () => {
    for (const githubToken of [FAKE_TOKEN, null]) {
      const site = recordingFetch({ ...routes, [releaseUrl]: () => new Response('{"message":"API rate limit exceeded"}', { status: 403 }) });
      const failures = await checkPrivateRelease(rows, { pin: { tag, commit }, fetchImpl: site.impl, githubToken });
      assert.equal(failures.length, 1, JSON.stringify(failures));
      assert.equal(failures[0].rule, 'released-private');
      assert.match(failures[0].message, /could not verify v12\.34\.56 as a published stable release \(.* answered HTTP 403\)/);
      assert.ok(!JSON.stringify(failures).includes(FAKE_TOKEN));
      assert.deepEqual(site.seen.map((r) => r.url), [releaseUrl]);
    }
  });
});

const ACTIVE_PRIVATE_ROWS = CATALOGS.extensions.items.filter((r) => r.status === 'active' && r.privacy === 'private');

test('--released-private reads the GitHub API with GITHUB_TOKEN or GH_TOKEN, and only the API', { skip: !!process.env.LANDING_ROOT || ACTIVE_PRIVATE_ROWS.length === 0 }, () => {
  const apiLine = (run) => {
    assert.ok(run.auth.length >= 1, run.stdout + run.stderr);
    assert.match(run.auth[0], /^https:\/\/api\.github\.com\/repos\/BaranziniLab\/biorouter\/releases\/tags\/\S+ (authorization|none)$/);
    return run.auth[0].split(' ')[1];
  };
  const withToken = cliWithFakeFetchEnv({ GITHUB_TOKEN: FAKE_TOKEN, GH_TOKEN: undefined }, 'missing', '--released-private');
  assert.equal(withToken.status, 1, withToken.stdout + withToken.stderr);
  assert.equal(apiLine(withToken), 'authorization');
  const ghOnly = cliWithFakeFetchEnv({ GITHUB_TOKEN: undefined, GH_TOKEN: FAKE_TOKEN }, 'missing', '--released-private');
  assert.equal(apiLine(ghOnly), 'authorization');
  const none = cliWithFakeFetchEnv({ GITHUB_TOKEN: undefined, GH_TOKEN: undefined }, 'missing', '--released-private');
  assert.equal(apiLine(none), 'none');
  // The mirror on raw.githubusercontent.com never gets it.
  const remote = cliWithFakeFetchEnv({ GITHUB_TOKEN: FAKE_TOKEN }, 'mirror', '--remote');
  assert.equal(remote.status, 0, remote.stdout + remote.stderr);
  assert.equal(remote.auth.length, 2 + additionCommits(CATALOGS.skills.appAdditions).length);
  assert.ok(remote.auth.every((line) => line.startsWith('https://raw.githubusercontent.com/') && line.endsWith(' none')), remote.auth.join('\n'));
  // A 403 fails the run, and nothing it prints quotes the token.
  const denied = cliWithFakeFetchEnv({ GITHUB_TOKEN: FAKE_TOKEN }, 'forbidden', '--released-private');
  assert.equal(denied.status, 1, denied.stdout + denied.stderr);
  assert.match(denied.stdout, /FAIL \[released-private\] could not verify \S+ as a published stable release \(.* answered HTTP 403\)/);
  for (const run of [withToken, ghOnly, denied]) assert.ok(!(run.stdout + run.stderr).includes(FAKE_TOKEN));
});

// ---- Released floors --------------------------------------------------------
// The app refuses an install when a row's min_biorouter is above the version
// that runs (validate_floor in crates/biorouter/src/marketplace.rs). So a floor
// must name a published stable app release at or below the latest one, or one
// data push could refuse the install on every released app. The remote runs
// check it against the app's releases, as they check RELEASED_PRIVATE; a plain
// run checks only its shape. Every id and version here is invented.

const APP_API = 'https://api.github.com/repos/BaranziniLab/biorouter';
const LATEST_RELEASE_URL = `${APP_API}/releases/latest`;
const releaseTagUrl = (version) => `${APP_API}/releases/tags/v${version}`;
const stableRelease = (tag) => JSON.stringify({ tag_name: tag, draft: false, prerelease: false, published_at: '2026-01-01T00:00:00Z' });
const floorRow = (id, floor, status = 'active') => (floor === undefined ? { id, status } : { id, status, min_biorouter: floor });

test('a min_biorouter floor names a published stable app release at or below the latest one', async (t) => {
  const replies = {
    [LATEST_RELEASE_URL]: stableRelease('v3.4.5'),
    [releaseTagUrl('3.4.5')]: stableRelease('v3.4.5'),
    [releaseTagUrl('3.4.0')]: stableRelease('v3.4.0'),
  };
  async function floors(rows, overrides = {}) {
    const answers = { ...replies, ...overrides };
    const requests = [];
    const failures = await catalogCheck.checkReleasedFloors(rows, {
      fetchImpl: async (url) => {
        requests.push(String(url));
        const reply = answers[url];
        return reply === undefined ? new Response(null, { status: 404 }) : new Response(reply);
      },
    });
    return { failures, requests };
  }
  const refused = ({ failures }, id, pattern) => {
    assert.equal(failures.length, 1, JSON.stringify(failures));
    assert.equal(failures[0].rule, 'released-floor');
    assert.equal(failures[0].subject, id);
    assert.deepEqual(failures[0].refs, [`extension:${id}`]);
    assert.match(failures[0].message, pattern);
  };

  await t.test('rows with no floor, or a floor the shape rule refuses, make no request', async () => {
    const fetchImpl = () => assert.fail('no network request was expected');
    const rows = [floorRow('example-none'), floorRow('example-prefixed', 'v3.4.0'), floorRow('example-number', 3.4)];
    assert.deepEqual(await catalogCheck.checkReleasedFloors(rows, { fetchImpl }), []);
  });
  await t.test('a floor at the latest release or below it passes, each release read once', async () => {
    const { failures, requests } = await floors([
      floorRow('example-at', '3.4.5'),
      floorRow('example-below', '3.4.0'),
      floorRow('example-also-below', '3.4.0'),
    ]);
    assert.deepEqual(failures, []);
    assert.deepEqual(requests, [LATEST_RELEASE_URL, releaseTagUrl('3.4.5'), releaseTagUrl('3.4.0')]);
  });
  await t.test('a floor above the latest release is refused, compared as numbers, even when that release exists', async () => {
    refused(await floors([floorRow('example-next', '3.4.6')]), 'example-next', /above the latest app release v3\.4\.5/);
    const ahead = await floors([floorRow('example-ahead', '3.10.0')], { [releaseTagUrl('3.10.0')]: stableRelease('v3.10.0') });
    refused(ahead, 'example-ahead', /above the latest app release v3\.4\.5/);
  });
  await t.test('a floor that names no app release is refused', async () => {
    refused(await floors([floorRow('example-unreleased', '3.4.1')]), 'example-unreleased', /published stable app release/);
  });
  for (const [name, reply] of [
    ['draft', stableRelease('v3.4.0').replace('"draft":false', '"draft":true')],
    ['prerelease', stableRelease('v3.4.0').replace('"prerelease":false', '"prerelease":true')],
    ['unpublished', stableRelease('v3.4.0').replace('"2026-01-01T00:00:00Z"', 'null')],
    ['another tag', stableRelease('v3.3.0')],
    ['unreadable', 'not json'],
  ]) {
    await t.test(`a floor whose release is ${name} is refused`, async () => {
      refused(await floors([floorRow('example-floor', '3.4.0')], { [releaseTagUrl('3.4.0')]: reply }), 'example-floor', /published stable app release/);
    });
  }
  await t.test('a retired row is held to the same rule', async () => {
    refused(await floors([floorRow('example-retired', '3.5.0', 'retired')]), 'example-retired', /above the latest app release/);
  });
  for (const [name, reply] of [
    ['missing', undefined],
    ['a draft', stableRelease('v3.4.5').replace('"draft":false', '"draft":true')],
    ['a prerelease', stableRelease('v3.4.5').replace('"prerelease":false', '"prerelease":true')],
    ['not a plain version tag', stableRelease('release-3.4.5')],
  ]) {
    await t.test(`a latest release that is ${name} refuses every floor rather than passing it`, async () => {
      const { failures, requests } = await floors([floorRow('example-a', '3.4.0'), floorRow('example-b', '3.4.5')], { [LATEST_RELEASE_URL]: reply });
      assert.deepEqual(failures.map((f) => [f.rule, f.subject]), [['released-floor', 'example-a'], ['released-floor', 'example-b']]);
      for (const f of failures) assert.match(f.message, /latest published stable app release/);
      assert.deepEqual(requests, [LATEST_RELEASE_URL]);
    });
  }
});

test('every skill sits at its one release address, and a superseded skill points at something to switch to', () => {
  assert.equal(fails(check({}), 'skill-release'), false);
  const moved = clone(CATALOGS);
  const row = moved.skills.items.find((r) => r.status === 'active' && r.kind === 'skill');
  row.release.tag = `v${row.version}`;
  row.release.asset = 'other.zip';
  let res = check({ catalogs: moved });
  assert.ok(failsAt(res, 'skill-release', `tag:${row.id}`));
  assert.ok(failsAt(res, 'skill-release', `asset:${row.id}`));
  const dead = clone(CATALOGS);
  const old = dead.skills.items.find((r) => r.status.startsWith('superseded_by:') && !r.status.startsWith('superseded_by:builtin:'));
  const target = dead.skills.items.find((r) => r.id === old.status.slice('superseded_by:'.length));
  target.status = 'retired';
  res = check({ catalogs: dead });
  assert.ok(failsAt(res, 'skill-release', `replacement:${old.id}`));
  const shipped = clone(CATALOGS);
  const toBuiltin = shipped.skills.items.find((r) => r.status.startsWith('superseded_by:builtin:'));
  toBuiltin.status = 'superseded_by:builtin:not-a-shipped-skill';
  assert.ok(failsAt(check({ catalogs: shipped }), 'skill-release', `replacement:${toBuiltin.id}`));
  const unreleased = clone(CATALOGS);
  delete unreleased.skills.items[0].release;
  assert.ok(failsAt(check({ catalogs: unreleased }), 'skill-release', `missing:${unreleased.skills.items[0].id}`));
});

test('--remote and --released-private check each floor against the app releases; a plain run makes no request', { skip: !!process.env.LANDING_ROOT }, () => {
  const root = mkdtempSync(join(tmpdir(), 'check-catalog-floor-'));
  try {
    const dir = join(root, 'catalog');
    cpSync(join(LANDING, 'catalog'), dir, { recursive: true });
    const catalogs = loadCatalogs(dir);
    const row = catalogs.extensions.items.find((r) => r.status === 'active');
    row.min_biorouter = '1.2.3';
    writeFileSync(join(dir, 'extensions.json'), `${JSON.stringify(catalogs.extensions, null, 2)}\n`);
    const declarations = join(root, 'declarations.json');
    writeFileSync(declarations, serializeDeclarations(buildDeclarations({ extensions: catalogs.extensions, credentials: catalogs.credentials, skills: catalogs.skills })));
    const args = ['--catalog', dir, '--declarations', declarations];
    const floorFailure = new RegExp(`FAIL \\[released-floor\\] extension ${row.id.replace(/[.]/g, '\\.')}: `);

    const plain = cliWithFakeFetch('refuse', ...args);
    assert.equal(plain.status, 0, plain.stdout + plain.stderr);
    assert.deepEqual(plain.urls, []);
    for (const [mode, flags] of [['mirror', ['--remote']], ['missing', ['--released-private']], ['missing', ['--remote', '--released-private']]]) {
      const run = cliWithFakeFetch(mode, ...args, ...flags);
      assert.equal(run.status, 1, run.stdout + run.stderr);
      assert.equal(run.urls.filter((u) => u === LATEST_RELEASE_URL).length, 1, `${flags.join(' ')} reads the latest release once`);
      assert.match(run.stdout, floorFailure, flags.join(' '));
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// The floor check reads GitHub's API too, so it carries the same token on the
// same terms as the release check above: api.github.com only, the first request
// only, never in a message.
test('the released floor check sends the GitHub token with its API reads only', async (t) => {
  const rows = [floorRow('example-floor', '3.4.0')];
  const routes = {
    [LATEST_RELEASE_URL]: () => new Response(stableRelease('v3.4.5')),
    [releaseTagUrl('3.4.0')]: () => new Response(stableRelease('v3.4.0')),
  };
  await t.test('with a token both reads carry it, and with none neither does', async () => {
    for (const [githubToken, header] of [[FAKE_TOKEN, `Bearer ${FAKE_TOKEN}`], [null, null]]) {
      const site = recordingFetch(routes);
      assert.deepEqual(await catalogCheck.checkReleasedFloors(rows, { fetchImpl: site.impl, githubToken }), []);
      assert.deepEqual(site.seen, [
        { url: LATEST_RELEASE_URL, authorization: header },
        { url: releaseTagUrl('3.4.0'), authorization: header },
      ]);
    }
  });
  await t.test('a 403 refuses the floor, and the failure does not quote the token', async () => {
    const site = recordingFetch({ ...routes, [LATEST_RELEASE_URL]: () => new Response('{"message":"API rate limit exceeded"}', { status: 403 }) });
    const failures = await catalogCheck.checkReleasedFloors(rows, { fetchImpl: site.impl, githubToken: FAKE_TOKEN });
    assert.deepEqual(failures.map((f) => [f.rule, f.subject]), [['released-floor', 'example-floor']]);
    assert.match(failures[0].message, /latest published stable app release \(.* answered HTTP 403\)/);
    assert.ok(!JSON.stringify(failures).includes(FAKE_TOKEN));
  });
  await t.test('--remote reads GITHUB_TOKEN and sends it to the release read, not to the mirror', { skip: !!process.env.LANDING_ROOT }, () => {
    const root = mkdtempSync(join(tmpdir(), 'check-catalog-floor-token-'));
    try {
      const dir = join(root, 'catalog');
      cpSync(join(LANDING, 'catalog'), dir, { recursive: true });
      const catalogs = loadCatalogs(dir);
      catalogs.extensions.items.find((r) => r.status === 'active').min_biorouter = '1.2.3';
      writeFileSync(join(dir, 'extensions.json'), `${JSON.stringify(catalogs.extensions, null, 2)}\n`);
      const declarations = join(root, 'declarations.json');
      writeFileSync(declarations, serializeDeclarations(buildDeclarations({ extensions: catalogs.extensions, credentials: catalogs.credentials, skills: catalogs.skills })));
      const args = ['--catalog', dir, '--declarations', declarations, '--remote'];
      const isApi = (line) => line.startsWith('https://api.github.com/');
      for (const [env, mark] of [[{ GITHUB_TOKEN: FAKE_TOKEN, GH_TOKEN: undefined }, 'authorization'], [{ GITHUB_TOKEN: undefined, GH_TOKEN: undefined }, 'none']]) {
        // The fake fetch answers only the mirror, so the floor is refused; the log still shows what each request carried.
        const run = cliWithFakeFetchEnv(env, 'mirror', ...args);
        assert.equal(run.status, 1, run.stdout + run.stderr);
        assert.deepEqual(run.auth.filter(isApi), [`${LATEST_RELEASE_URL} ${mark}`]);
        const others = run.auth.filter((line) => !isApi(line));
        assert.equal(others.length, 2 + additionCommits(CATALOGS.skills.appAdditions).length, run.auth.join('\n'));
        assert.ok(others.every((line) => line.startsWith('https://raw.githubusercontent.com/') && line.endsWith(' none')), others.join('\n'));
        assert.ok(!(run.stdout + run.stderr).includes(FAKE_TOKEN));
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

// ---- The declarations channel ----------------------------------------------
// registry v2 is parsed with deny_unknown_fields by every released app, so a
// key added to landing/registry.json makes every released app reject the live
// registry. Item data travels in landing/declarations.json instead. Every id
// below is invented or picked from the catalogs by status, never by name.

const DECLARATIONS = readFileSync(join(LANDING, 'declarations.json'), 'utf8');
const EXAMPLE_CREDENTIAL = {
  id: 'example-cli',
  used_by: [],
  stores: ['**/.example-cli/token.json'],
  token_commands: [{ programs: ['example-cli'], path: [['auth'], ['print-token']] }],
};
const credentialRow = (usedBy) => ({ ...clone(EXAMPLE_CREDENTIAL), used_by: usedBy });

test('registry.json keeps exactly the v2 keys', () => {
  assert.ok(Object.isFrozen(REGISTRY_V2_KEYS));
  for (const where of ['registry', 'extension', 'skill']) assert.ok(Object.isFrozen(REGISTRY_V2_KEYS[where]), where);
  assert.equal(fails(check(), 'registry-keys'), false, 'the committed registry has only v2 keys');

  // The shape 1f5456e86's generator change produced the moment a row set a floor.
  const floor = clone(REGISTRY);
  floor.extensions[0].min_biorouter = '1.95.0';
  assert.ok(failsAt(check({ registry: floor }), 'registry-keys', `extension:${floor.extensions[0].id}:min_biorouter`));

  const skill = clone(REGISTRY);
  skill.skills[0].future_field = true;
  assert.ok(failsAt(check({ registry: skill }), 'registry-keys', `skill:${skill.skills[0].id}:future_field`));

  const top = clone(REGISTRY);
  top.declarations = {};
  assert.ok(failsAt(check({ registry: top }), 'registry-keys', 'registry:declarations'));

  // Optional v2 keys stay allowed: an extension row without them is still v2.
  const optional = clone(REGISTRY);
  for (const e of optional.extensions) {
    delete e.extension_name;
    delete e.affiliation;
  }
  assert.equal(fails(check({ registry: optional }), 'registry-keys'), false);
});

test('min_biorouter on an extension row is a plain version, and reaches only declarations.json', () => {
  const catalogs = clone(CATALOGS);
  const row = catalogs.extensions.items.find((r) => r.status === 'active');
  row.min_biorouter = '1.95.0';
  const res = check({ catalogs });
  assert.equal(fails(res, 'row', `min_biorouter:${row.id}`), false);
  assert.equal(fails(res, 'registry-keys'), false);
  const built = buildDeclarations({ extensions: catalogs.extensions, credentials: catalogs.credentials, skills: catalogs.skills });
  assert.deepEqual(built.extensions[row.id], { min_biorouter: '1.95.0' });
  for (const bad of ['v1.95.0', '1.95', '1.95.0-beta', '01.95.0', 1.95]) {
    row.min_biorouter = bad;
    assert.ok(failsAt(check({ catalogs }), 'row', `min_biorouter:${row.id}`), JSON.stringify(bad));
  }
});

test('credentials.json rows pass the floors and name catalog items, retired ones included', () => {
  const ext = CATALOGS.extensions.items.find((r) => r.status === 'active').id;
  const retired = CATALOGS.extensions.items.find((r) => r.status !== 'active')?.id ?? ext;
  const skill = CATALOGS.skills.items.find((r) => r.status === 'active').id;
  const withRows = (...rows) => {
    const catalogs = clone(CATALOGS);
    catalogs.credentials.rows = rows;
    return catalogs;
  };
  assert.equal(fails(check({ catalogs: withRows(credentialRow([ext, retired, skill])) }), 'credentials'), false);
  assert.ok(failsAt(check({ catalogs: withRows(credentialRow(['example-unknown-item'])) }), 'credentials', 'used_by:example-cli:example-unknown-item'));
  assert.ok(failsAt(check({ catalogs: withRows({ ...credentialRow([ext]), stores: ['**/config.json'] }) }), 'credentials', 'row:example-cli'));
  assert.ok(failsAt(check({ catalogs: withRows({ ...credentialRow([ext]), stores: ['**/.env.example'] }) }), 'credentials', 'row:example-cli'));
  assert.ok(failsAt(check({ catalogs: withRows({ ...credentialRow([ext]), store: [] }) }), 'credentials', 'row-key:example-cli:store'));
  assert.ok(failsAt(check({ catalogs: withRows(credentialRow([ext]), credentialRow([ext])) }), 'credentials', 'duplicate:example-cli'));
  const noFile = clone(CATALOGS);
  noFile.credentials = null;
  assert.ok(failsAt(check({ catalogs: noFile }), 'credentials', 'missing'));
  const newer = clone(CATALOGS);
  newer.credentials.format = 2;
  assert.ok(failsAt(check({ catalogs: newer }), 'credentials', 'format'));
});

test('the committed declarations.json is what the catalogs build, and passes the floors', () => {
  assert.equal(fails(check({ declarationsText: DECLARATIONS }), 'declarations'), false);
  assert.equal(
    DECLARATIONS,
    serializeDeclarations(buildDeclarations({ extensions: CATALOGS.extensions, credentials: CATALOGS.credentials, skills: CATALOGS.skills }))
  );
  assert.ok(failsAt(check({ declarationsText: null }), 'declarations', 'missing'));
  assert.ok(failsAt(check({ declarationsText: DECLARATIONS.replace('"format": 1', '"format": 2') }), 'declarations', 'parse'));
  // A hand edit the app would drop row by row, and a stale copy.
  const edited = JSON.parse(DECLARATIONS);
  edited.credentials.push({ ...credentialRow(['example-notes']), stores: ['**/package.json'] });
  const res = check({ declarationsText: `${JSON.stringify(edited, null, 2)}\n` });
  assert.ok(failsAt(res, 'declarations', 'dropped:credentials:example-cli'));
  assert.ok(failsAt(res, 'declarations', 'stale'));
  const catalogs = clone(CATALOGS);
  catalogs.extensions.items.find((r) => r.status === 'active').min_biorouter = '1.95.0';
  assert.ok(failsAt(check({ catalogs, declarationsText: DECLARATIONS }), 'declarations', 'stale'));
});

test('check-catalog reads landing/declarations.json itself', () => {
  assert.equal(DECLARATIONS_PATH, 'landing/declarations.json');
  const run = spawnSync(process.execPath, [join(SCRIPTS, 'check-catalog.mjs'), '--json'], {
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  assert.ok(run.status === 0 || run.status === 1, run.stderr);
  const errors = JSON.parse(run.stdout).errors.filter((e) => ['declarations', 'credentials', 'registry-keys'].includes(e.rule));
  assert.deepEqual(errors, []);
});

// ---- credentials-approved --------------------------------------------------
// Each credentials row makes the secret guard of released apps refuse a read of
// the stores it lists, so which refusals exist is the owner's decision. The
// check holds every row to a digest the owner approved (APPROVED_CREDENTIAL_ROWS),
// computed over the row's stores and token commands as declarations.json
// publishes them: the stores are its refusals, and the app parses its token
// commands for refusals to come. Its id and used_by refuse nothing (used_by
// only says which catalog items need the row, and changes whenever one is
// added or removed), so they are not part of the digest. These tests compute
// that digest from buildDeclarations itself, never through the check's own
// helper, and every row below is picked by position or invented, never named.

/** JSON with every object's keys sorted and no whitespace. */
const canonicalJson = (value) => {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (value !== null && typeof value === 'object') {
    return `{${Object.keys(value).sort().map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`).join(',')}}`;
  }
  return JSON.stringify(value);
};
/** SHA-256 of the stores and token commands buildDeclarations publishes for `row`, and nothing else. */
const publishedDigest = (row) => {
  const published = buildDeclarations({ extensions: { items: [] }, credentials: { rows: [row] } }).credentials[0];
  const refusing = { stores: published.stores, token_commands: published.token_commands };
  return createHash('sha256').update(canonicalJson(refusing)).digest('hex');
};
const approvalFailures = (res) => res.errors.filter((e) => e.rule === 'credentials-approved');
const withCredentialRows = (edit) => {
  const catalogs = clone(CATALOGS);
  edit(catalogs.credentials.rows);
  return catalogs;
};
const inventedCredentialRow = () => ({
  id: 'example-approval-cli',
  used_by: [CATALOGS.extensions.items.find((r) => r.status === 'active').id],
  stores: ['**/.example-approval-cli/token.json'],
});
const exampleTokenCommand = () => ({ programs: ['example-approval-cli'], path: [['auth'], ['token']] });
const NEW_REFUSAL = /is a refusal in released apps/;
const OWNER = /owner decision/;
const LOWERED = /lowers a refusal/;

test('credentials-approved: the committed rows are exactly the approved ones', () => {
  const approved = catalogCheck.APPROVED_CREDENTIAL_ROWS;
  assert.ok(Array.isArray(approved) && Object.isFrozen(approved), 'APPROVED_CREDENTIAL_ROWS is a frozen list of digests');
  for (const digest of approved) assert.match(digest, /^[0-9a-f]{64}$/);
  assert.equal(new Set(approved).size, approved.length, 'no digest is listed twice');
  const rows = CATALOGS.credentials.rows;
  assert.ok(rows.length > 0, 'credentials.json holds rows');
  // Two rows that refuse the same stores share a digest, which is approved once.
  assert.deepEqual([...approved].sort(), [...new Set(rows.map(publishedDigest))].sort());
  assert.deepEqual(approvalFailures(check()), []);
});

test('credentials-approved: a row the owner has not approved is a new refusal, and the failure prints its digest', () => {
  const row = inventedCredentialRow();
  const catalogs = withCredentialRows((rows) => rows.push(row));
  const res = check({ catalogs });
  assert.equal(fails(res, 'credentials'), false, 'the row passes every other credentials rule');
  const digest = publishedDigest(row);
  const found = approvalFailures(res);
  assert.deepEqual(found.map((e) => e.subject), [`unapproved:${row.id}`]);
  const { message } = found[0];
  assert.ok(message.includes(row.id), message);
  assert.ok(message.includes(digest), message);
  assert.match(message, NEW_REFUSAL);
  assert.match(message, OWNER);
  assert.match(message, /APPROVED_CREDENTIAL_ROWS/);
  // Once the owner has decided and the digest is added, the row passes.
  const approved = [...catalogCheck.APPROVED_CREDENTIAL_ROWS, digest];
  assert.deepEqual(catalogCheck.credentialsApprovalFailures(catalogs.credentials, approved), []);
});

test('credentials-approved: removing an approved row lowers a refusal, and fails', () => {
  const removed = CATALOGS.credentials.rows[0];
  const res = check({ catalogs: withCredentialRows((rows) => rows.splice(0, 1)) });
  const digest = publishedDigest(removed);
  const found = approvalFailures(res);
  assert.deepEqual(found.map((e) => e.subject), [`unmatched:${digest}`]);
  assert.ok(found[0].message.includes(digest), found[0].message);
  assert.match(found[0].message, LOWERED);
  assert.match(found[0].message, OWNER);
  assert.doesNotMatch(found[0].message, NEW_REFUSAL);
});

test('credentials-approved: changing an approved row\'s store fails both ways', () => {
  const before = CATALOGS.credentials.rows[0];
  const catalogs = withCredentialRows((rows) => {
    rows[0].stores = ['**/.example-changed-store/token.json'];
  });
  const after = catalogs.credentials.rows[0];
  const res = check({ catalogs });
  assert.equal(fails(res, 'credentials'), false, 'the changed row still passes the floors');
  const found = approvalFailures(res);
  assert.deepEqual(found.map((e) => e.subject).sort(), [`unapproved:${after.id}`, `unmatched:${publishedDigest(before)}`].sort());
  const added = found.find((e) => e.subject.startsWith('unapproved:'));
  const lost = found.find((e) => e.subject.startsWith('unmatched:'));
  assert.ok(added.message.includes(publishedDigest(after)), added.message);
  assert.match(added.message, NEW_REFUSAL);
  assert.match(lost.message, LOWERED);
  assert.ok(lost.message.includes(publishedDigest(before)), lost.message);
});

test('credentials-approved: adding or changing a row\'s token command fails both ways', () => {
  // The app parses a row's token commands with the row and keeps them for
  // refusals to come, so they are part of what the owner approves.
  const before = CATALOGS.credentials.rows[0];
  const catalogs = withCredentialRows((rows) => {
    rows[0].token_commands = [...(rows[0].token_commands ?? []), exampleTokenCommand()];
  });
  const after = catalogs.credentials.rows[0];
  const res = check({ catalogs });
  assert.equal(fails(res, 'credentials'), false, 'the changed row still passes the floors');
  assert.notEqual(publishedDigest(after), publishedDigest(before));
  const found = approvalFailures(res);
  assert.deepEqual(found.map((e) => e.subject).sort(), [`unapproved:${after.id}`, `unmatched:${publishedDigest(before)}`].sort());
  assert.ok(found.find((e) => e.subject.startsWith('unapproved:')).message.includes(publishedDigest(after)));

  // A token command the owner approved, then changed in place.
  const row = { ...inventedCredentialRow(), token_commands: [exampleTokenCommand()] };
  const approved = [...catalogCheck.APPROVED_CREDENTIAL_ROWS, publishedDigest(row)];
  const withRow = withCredentialRows((rows) => rows.push(row));
  assert.deepEqual(catalogCheck.credentialsApprovalFailures(withRow.credentials, approved), []);
  const changes = {
    'its path': (c) => { c.path = [['auth'], ['print']]; },
    'its programs': (c) => { c.programs = ['example-approval-tool']; },
    'a flag': (c) => { c.flag = { names: ['show-token'], boolean: true }; },
  };
  for (const [label, change] of Object.entries(changes)) {
    const changed = clone(withRow);
    change(changed.credentials.rows.at(-1).token_commands[0]);
    const subjects = catalogCheck.credentialsApprovalFailures(changed.credentials, approved).map((e) => e.subject).sort();
    assert.deepEqual(subjects, [`unapproved:${row.id}`, `unmatched:${publishedDigest(row)}`].sort(), label);
  }
});

test('credentials-approved: renaming a row or changing its used_by keeps its digest, and needs no owner decision', () => {
  // Neither field refuses anything: the id names the row, and used_by only
  // says which catalog items need it, so it changes whenever one of them is
  // added or removed. The other item is picked by status, never by name.
  const original = CATALOGS.credentials.rows[0];
  const other = CATALOGS.extensions.items.find((r) => r.status === 'active' && !original.used_by.includes(r.id)).id;
  const edits = {
    'a renamed id': (row) => { row.id = 'example-renamed-row'; },
    'an item added to used_by': (row) => { row.used_by = [...row.used_by, other]; },
    'used_by naming another item': (row) => { row.used_by = [other]; },
    'a renamed id and another used_by': (row) => { row.id = 'example-renamed-row'; row.used_by = [other]; },
  };
  for (const [label, edit] of Object.entries(edits)) {
    const catalogs = withCredentialRows((rows) => edit(rows[0]));
    const row = catalogs.credentials.rows[0];
    assert.notDeepEqual(row, original, `${label}: the edit must apply, or this proves nothing`);
    const res = check({ catalogs });
    assert.equal(fails(res, 'credentials'), false, `${label}: the row still passes the credentials rule`);
    assert.equal(publishedDigest(row), publishedDigest(original), label);
    assert.deepEqual(approvalFailures(res), [], label);
  }
});

test('credentials-approved: a source-only key or the order of a row\'s keys never changes its digest', () => {
  const catalogs = withCredentialRows((rows) => {
    rows.forEach((row, i) => {
      if (row.id_is_ordinary_word === true) delete row.id_is_ordinary_word;
      else row.id_is_ordinary_word = true;
      rows[i] = Object.fromEntries(Object.entries(row).reverse());
    });
  });
  catalogs.credentials.rows.forEach((row, i) => {
    const original = CATALOGS.credentials.rows[i];
    assert.notDeepEqual(Object.keys(row), Object.keys(original), 'the edit must apply, or this proves nothing');
    assert.equal(publishedDigest(row), publishedDigest(original));
  });
  assert.equal(fails(check({ catalogs }), 'credentials'), false);
  assert.deepEqual(approvalFailures(check({ catalogs })), []);
});

test('credentials-approved: the plain command line run checks it and makes no request', { skip: !!process.env.LANDING_ROOT }, () => {
  const root = mkdtempSync(join(tmpdir(), 'check-catalog-approved-'));
  try {
    const dir = join(root, 'catalog');
    cpSync(join(LANDING, 'catalog'), dir, { recursive: true });
    const catalogs = loadCatalogs(dir);
    const row = inventedCredentialRow();
    catalogs.credentials.rows.push(row);
    writeFileSync(join(dir, 'credentials.json'), `${JSON.stringify(catalogs.credentials, null, 2)}\n`);
    // A current declarations.json, so the approval is the one thing that fails.
    const declarations = join(root, 'declarations.json');
    writeFileSync(declarations, serializeDeclarations(buildDeclarations({ extensions: catalogs.extensions, credentials: catalogs.credentials, skills: catalogs.skills })));
    const run = cliWithFakeFetch('refuse', '--catalog', dir, '--declarations', declarations);
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.deepEqual(run.urls, [], 'a plain run makes no request');
    const failed = run.stdout.split('\n').filter((line) => line.startsWith('FAIL '));
    assert.equal(failed.length, 1, run.stdout);
    assert.ok(failed[0].startsWith(`FAIL [credentials-approved] credentials row ${row.id} `), failed[0]);
    assert.ok(failed[0].includes(publishedDigest(row)), failed[0]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('credentials-approved: the check and its tests spell no real credentials row', () => {
  const reEscape = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const rows = CATALOGS.credentials.rows;
  const words = rows.flatMap((r) => [r.id, ...(r.token_commands ?? []).flatMap((c) => c.programs)]).map((w) => w.toLowerCase());
  const globs = rows.flatMap((r) => r.stores ?? []).map((g) => g.toLowerCase());
  assert.ok(words.length > 0 && globs.length > 0);
  const files = {
    'landing/scripts/check-catalog.mjs': join(SCRIPTS, 'check-catalog.mjs'),
    'landing/scripts/lib/declarations.mjs': join(SCRIPTS, 'lib/declarations.mjs'),
    'landing/scripts/check-catalog.test.mjs': fileURLToPath(import.meta.url),
    'landing/scripts/build-registry.test.mjs': join(SCRIPTS, 'build-registry.test.mjs'),
  };
  for (const [rel, path] of Object.entries(files)) {
    const text = readFileSync(path, 'utf8').toLowerCase();
    for (const word of words) {
      assert.doesNotMatch(text, new RegExp(`(?<![a-z0-9])${reEscape(word)}(?![a-z0-9])`), `${rel} spells a credentials row; read it from credentials.json`);
    }
    for (const glob of globs) {
      assert.ok(!text.includes(glob) && !text.includes(glob.replace(/^\*\*\//, '')), `${rel} spells a credentials store; read it from credentials.json`);
    }
  }
});
