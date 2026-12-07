// Tests for check-harness-decoupling.mjs. Each one builds a small tree in a
// temporary folder: a catalog of invented items (`example.test` and the like,
// never a real skill, extension or vendor) and a few harness source files, and
// runs the check on it the way CI does, through main().
//
// Run: node --test scripts/check-harness-decoupling.test.mjs
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { BASE_FOLDERS, catalogNames, DEFAULT_BASELINE, keyOf, main } from './check-harness-decoupling.mjs';

const HERE = path.dirname(new URL(import.meta.url).pathname);
const REPO = path.resolve(HERE, '..');

/** A temporary tree holding `files` (path -> text or JSON value). */
function tree(t, files) {
  const root = mkdtempSync(path.join(tmpdir(), 'harness-decoupling-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, 'scripts'));
  for (const [rel, value] of Object.entries(files)) write(root, rel, value);
  return root;
}

function write(root, rel, value) {
  const abs = path.join(root, rel);
  mkdirSync(path.dirname(abs), { recursive: true });
  writeFileSync(abs, typeof value === 'string' ? value : JSON.stringify(value, null, 2));
}

/** Run the check; returns its status and what it printed. */
function run(root, ...args) {
  const out = [];
  const err = [];
  const status = main(['--root', root, ...args], HERE, (l) => out.push(l), (l) => err.push(l));
  return { status, out: out.join('\n'), err: err.join('\n') };
}

const EXTENSIONS = 'landing/catalog/extensions.json';
const SKILLS = 'landing/catalog/skills.json';
const CREDENTIALS = 'landing/catalog/credentials.json';
const LIB = 'crates/biorouter/src/lib.rs';

const extensionCatalog = (...items) => ({ format: 2, items });
const extension = (id, extra = {}) => ({
  id,
  display_name: `${id} display`,
  manifest_name: id,
  aliases: [],
  bundled_skills: [],
  ...extra,
});

test('a planted invented extension id in harness source fails the check', (t) => {
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('example.test', { display_name: 'Example Test Connector' })),
    [LIB]: 'fn generic() {}\nconst ITEM: &str = "example.test";\n',
  });
  const result = run(root);
  assert.equal(result.status, 1, result.err);
  assert.match(result.err, /crates\/biorouter\/src\/lib\.rs names catalog item "exampletest" 1 time\(s\), baseline allows 0/);
  assert.match(result.err, /crates\/biorouter\/src\/lib\.rs:2:21 {2}example\.test/);
  assert.match(result.err, /FAILED, 1 hit\(s\) outside the baseline, 0 stale entries/);
});

test('every identifier form of a name is one name, and the longest name wins', (t) => {
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(
      extension('example.test', { aliases: ['exampletestagent'] }),
      extension('example-test-legacy')
    ),
    [LIB]: [
      'struct ExampleTestClient;', // CamelCase part
      'const EXAMPLE_TEST_KEY: u8 = 0;', // SCREAMING_SNAKE part
      'fn example_test_tool() {}', // snake_case part
      '// talks to the example-test service', // kebab-case in prose
      'let a = ExampleTestAgent::new();', // the alias, counted once
      'let b = "example-test-legacy";', // the longer id, counted once
      'let c = examples_testing; let d = myexampletest;', // not whole words
    ].join('\n'),
  });
  const result = run(root, '--write-baseline', '--baseline', path.join(root, 'b.json'));
  assert.equal(result.status, 0);
  const hits = JSON.parse(readFileSync(path.join(root, 'b.json'), 'utf8')).hits;
  assert.deepEqual(hits, [
    { file: LIB, name: 'exampletest', count: 4 },
    { file: LIB, name: 'exampletestagent', count: 1 },
    { file: LIB, name: 'exampletestlegacy', count: 1 },
  ]);
});

test('an invented credentials row: its program, id and store anchor are found', (t) => {
  const credentials = {
    format: 1,
    rows: [
      {
        id: 'example-vault',
        used_by: ['example.test'],
        stores: ['**/.config/examplevault/token.json', '**/.exampletool/credentials/**'],
        token_commands: [
          {
            programs: ['exampletool-cli', '**/Example Tool.app/Contents/MacOS/exampletool'],
            flag: { names: ['print-token'], boolean: true },
          },
        ],
      },
      { id: 'other-store', used_by: [], stores: ['**/.config/otherstore/config.json', '**/state/auth.json'] },
      { id: 'third-store', used_by: [], stores: ['**/.thirdstore/config.ini', '**/state/auth.json'] },
    ],
  };
  const root = tree(t, {
    [CREDENTIALS]: credentials,
    [LIB]: 'let output = Command::new("exampletool-cli").arg("print-token").output();\n',
  });
  const { names } = catalogNames(root);
  for (const key of ['examplevault', 'exampletoolcli', 'exampletool', 'otherstore', 'thirdstore', 'exampletest']) {
    assert.ok(names.has(key), `expected the name ${key}`);
  }
  // Base folders two rows share (.config, state, config.*) and the layout
  // inside a tool's own folder (credentials, token, auth) are not names, and
  // neither is a flag.
  for (const key of ['config', 'state', 'credentials', 'token', 'auth', 'printtoken', 'contents', 'macos']) {
    assert.ok(!names.has(key), `did not expect the name ${key}`);
  }
  const result = run(root);
  assert.equal(result.status, 1);
  assert.match(result.err, /names catalog item "exampletoolcli" 1 time/);
  assert.match(result.err, /lib\.rs:1:28 {2}exampletool-cli/);
});

test('a home base folder is never a store anchor, even when only one row uses it', (t) => {
  // Each base folder below is used by one row only; the anchor of each store
  // is the tool's own folder after it.
  const credentials = {
    format: 1,
    rows: [
      { id: 'example-row-a', used_by: [], stores: ['**/.config/exampleatool/config.json'] },
      { id: 'example-row-b', used_by: [], stores: ['**/.local/share/examplebtool/data.json'] },
      { id: 'example-row-c', used_by: [], stores: ['**/.cache/examplectool/token'] },
      { id: 'example-row-d', used_by: [], stores: ['**/Library/Application Support/exampledtool/auth.json'] },
      { id: 'example-row-e', used_by: [], stores: ['**/AppData/Roaming/exampleetool/session.json'] },
      {
        id: 'example-row-f',
        used_by: [],
        stores: [],
        token_commands: [{ programs: ['**/.local/bin/examplef-cli'], flag: { names: ['print'], boolean: true } }],
      },
    ],
  };
  const root = tree(t, {
    [CREDENTIALS]: credentials,
    [LIB]: [
      'let dir = home.join(".config").join("settings.json");',
      '// Library/Application Support, AppData/Roaming, .local/share, .local/bin and .cache',
      'let local = Config::local(); let share = Share::new(); let bin = "bin";',
    ].join('\n'),
  });
  const { names } = catalogNames(root);
  for (const key of ['exampleatool', 'examplebtool', 'examplectool', 'exampledtool', 'exampleetool', 'examplefcli']) {
    assert.ok(names.has(key), `expected the anchor ${key}`);
  }
  for (const key of ['config', 'local', 'share', 'bin', 'cache', 'library', 'applicationsupport', 'appdata', 'roaming']) {
    assert.ok(!names.has(key), `did not expect the base folder ${key} as a name`);
  }
  const result = run(root);
  assert.equal(result.status, 0, result.err);
});

// A credentials row marked `id_is_ordinary_word` says its id is an ordinary
// English word the harness uses for its own features. `examplecommon` stands
// in for such a word here; the real one is read from the catalog below, so no
// file of the census spells it.
test('the id of a credentials row marked id_is_ordinary_word is not a name', (t) => {
  const word = 'examplecommon';
  const credentials = {
    format: 1,
    rows: [
      {
        id: word,
        id_is_ordinary_word: true,
        used_by: ['example-ordinary-user'],
        stores: [`**/.${word}.toml`, `**/.config/${word}/settings.json`],
      },
      { id: 'example-plain-row', used_by: [], stores: ['**/.exampleplain/credentials'] },
      // Only `true` marks a row.
      { id: 'examplealmost', id_is_ordinary_word: 'yes', used_by: [], stores: ['**/.examplealmost/token'] },
    ],
  };
  const source = [
    `let ${word} = Dialog::new(); // the ${word} closes on Escape`,
    `const PLACE: &str = "${word}";`,
    `struct ${word[0].toUpperCase()}${word.slice(1)}State;`,
    'const USER: &str = "example-ordinary-user";',
  ].join('\n');
  const root = tree(t, { [CREDENTIALS]: credentials, [LIB]: source });
  const { names, ordinary } = catalogNames(root);
  assert.ok(!names.has(word), 'the marked id is not a name');
  // The segments after the word's own folder are that tool's layout, not names.
  assert.ok(!names.has('settings'), 'did not expect the name settings');
  // The rest of the row, and the other rows, are still read.
  assert.ok(names.has('exampleordinaryuser'));
  assert.ok(names.has('exampleplain'));
  assert.ok(names.has('examplealmost'), 'a mark that is not true marks nothing');
  assert.deepEqual(
    ordinary.map((o) => o.origin),
    [
      `${CREDENTIALS} rows[0].id`,
      `${CREDENTIALS} rows[0] anchor of **/.${word}.toml`,
      `${CREDENTIALS} rows[0] anchor of **/.config/${word}/settings.json`,
    ]
  );
  const result = run(root);
  assert.equal(result.status, 1);
  assert.match(result.err, /names catalog item "exampleordinaryuser" 1 time/);
  assert.doesNotMatch(result.err, new RegExp(`catalog item "${word}"`));
  const listed = run(root, '--list-names').out.split('\n');
  assert.ok(listed.includes(`(ordinary word, not a name)\t${word}\t${CREDENTIALS} rows[0].id`), listed.join('\n'));
  assert.ok(listed.includes(`(ordinary word, not a name)\t${word}\t${CREDENTIALS} rows[0] anchor of **/.${word}.toml`));

  // With no mark, the same row's id is a name.
  const unmarked = structuredClone(credentials);
  delete unmarked.rows[0].id_is_ordinary_word;
  assert.ok(catalogNames(tree(t, { [CREDENTIALS]: unmarked, [LIB]: source })).names.has(word));

  // An extension that carries the same word still makes it a name.
  const both = tree(t, { [CREDENTIALS]: credentials, [EXTENSIONS]: extensionCatalog(extension(word)), [LIB]: source });
  assert.ok(catalogNames(both).names.has(word), 'an extension id is read whatever a credentials row marks');
});

test('the real catalog: the ordinary words are the marked rows, and no census file spells one', () => {
  const rows = JSON.parse(readFileSync(path.join(REPO, CREDENTIALS), 'utf8')).rows;
  const marked = new Set(rows.filter((row) => row.id_is_ordinary_word === true).map((row) => keyOf(row.id)));
  assert.ok(marked.size > 0, `${CREDENTIALS} marks the ordinary word the census skips`);
  const { names, ordinary } = catalogNames(REPO);
  assert.ok(ordinary.length > 0);
  for (const { spelling, origin } of ordinary) {
    assert.ok(marked.has(keyOf(spelling)), `${spelling} (${origin}) is skipped because a row marks it`);
  }
  for (const key of marked) {
    assert.ok(!names.get(key)?.kinds.has('credentials'), `${key} is never read from a credentials row`);
  }
  // The word lives in catalog data only: the census, its tests, the module that
  // validates the mark, its tests and the catalog's documentation spell none.
  const files = [
    'scripts/check-harness-decoupling.mjs',
    'scripts/check-harness-decoupling.test.mjs',
    'landing/scripts/lib/declarations.mjs',
    'landing/scripts/declarations.test.mjs',
    'docs/extensions/baam-catalog.md',
  ];
  for (const rel of files) {
    const text = readFileSync(path.join(REPO, rel), 'utf8').toLowerCase();
    for (const key of marked) {
      assert.doesNotMatch(text, new RegExp(`(?<![a-z0-9])${key}(?![a-z0-9])`), `${rel} spells an ordinary word; read it from ${CREDENTIALS}`);
    }
  }
});

test('every shared folder of the declarations floor is a home base folder of the census', () => {
  // By the census's own comparison key. BASE_FOLDERS holds more than the
  // floor's list; the comment above it says why.
  const cases = JSON.parse(readFileSync(path.join(REPO, 'landing/scripts/lib/declarations-cases.json'), 'utf8'));
  assert.ok(cases.shared_folders.length > 0);
  for (const folder of cases.shared_folders) {
    assert.ok(BASE_FOLDERS.has(keyOf(folder)), `the shared folder ${folder} (key ${keyOf(folder)}) is missing from BASE_FOLDERS`);
  }
});

test('a stale baseline entry fails until the baseline shrinks', (t) => {
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('example.test')),
    [LIB]: 'const A: &str = "example.test";\n',
    'crates/biorouter-cli/src/main.rs': 'fn main() {}\n',
    [DEFAULT_BASELINE]: {
      format: 1,
      hits: [
        { file: LIB, name: 'exampletest', count: 2 },
        { file: 'crates/biorouter-cli/src/main.rs', name: 'exampletest', count: 1 },
      ],
    },
  });
  const failing = run(root);
  assert.equal(failing.status, 1);
  assert.match(failing.err, /stale baseline entry crates\/biorouter\/src\/lib\.rs "exampletest" records 2, found 1/);
  assert.match(failing.err, /stale baseline entry crates\/biorouter-cli\/src\/main\.rs "exampletest" records 1, found 0/);
  assert.match(failing.err, /FAILED, 0 hit\(s\) outside the baseline, 2 stale entries/);

  assert.equal(run(root, '--write-baseline').status, 0);
  const shrunk = JSON.parse(readFileSync(path.join(root, DEFAULT_BASELINE), 'utf8')).hits;
  assert.deepEqual(shrunk, [{ file: LIB, name: 'exampletest', count: 1 }]);
  const passing = run(root);
  assert.equal(passing.status, 0, passing.err);
  assert.match(passing.out, /ok, 1 hits, all in the baseline \(1 entries\)/);

  // A second hit in the same file is outside the baseline again.
  write(root, LIB, 'const A: &str = "example.test";\nconst B: &str = "example.test";\n');
  const grown = run(root);
  assert.equal(grown.status, 1);
  assert.match(grown.err, /names catalog item "exampletest" 2 time\(s\), baseline allows 1/);
  // And writing the baseline then reports the growth for review.
  const rewritten = run(root, '--write-baseline');
  assert.equal(rewritten.status, 0);
  assert.match(rewritten.err, /baseline GREW for 1 entries/);
});

test('a missing catalog file contributes nothing', (t) => {
  const source = 'let o = Command::new("exampletool-cli");\nconst A: &str = "example.test";\n';
  // No catalog at all: nothing to find, nothing to fail.
  const empty = tree(t, { [LIB]: source });
  const none = run(empty);
  assert.equal(none.status, 0, none.err);
  assert.match(none.out, /0 names from no catalog file \(absent: landing\/catalog\/extensions\.json, landing\/catalog\/skills\.json, landing\/catalog\/credentials\.json\)/);

  // Only the extensions catalog: its id is found, the credentials program is not.
  const partial = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('example.test')),
    [LIB]: source,
  });
  const found = run(partial);
  assert.equal(found.status, 1);
  assert.match(found.err, /"exampletest" 1 time/);
  assert.doesNotMatch(found.err, /exampletoolcli/);
  assert.match(found.err, /absent: landing\/catalog\/skills\.json, landing\/catalog\/credentials\.json/);

  // A catalog file that goes missing does not pass silently: the entries it
  // used to explain are stale.
  const gone = tree(t, {
    [LIB]: source,
    [DEFAULT_BASELINE]: { format: 1, hits: [{ file: LIB, name: 'exampletest', count: 1 }] },
  });
  const stale = run(gone);
  assert.equal(stale.status, 1);
  assert.match(stale.err, /stale baseline entry .* "exampletest" records 1, found 0/);
});

test('only the four crates are scanned, and the allowed paths are not reported', (t) => {
  const line = 'const A: &str = "example.test";\n';
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('example.test')),
    'crates/biorouter/src/a.rs': line,
    'crates/biorouter-mcp/src/b.rs': line,
    'crates/biorouter-server/src/c.rs': line,
    'crates/biorouter-cli/src/d.md': line,
    'crates/biorouter/tests/e.rs': line,
    'crates/biorouter-other/src/f.rs': line,
    'ui/desktop/src/g.ts': line,
    'crates/biorouter/src/privacy/registry_private.rs': line,
    'crates/biorouter/src/config/extension_renames.json': line,
    'crates/biorouter/src/agents/skill_package/legacy_trees.json': line,
    'crates/biorouter/src/agents/builtin_skills/example/SKILL.md': line,
    'crates/biorouter/src/agents/builtin_skills/mod.rs': line,
  });
  assert.equal(run(root, '--write-baseline').status, 0);
  const files = JSON.parse(readFileSync(path.join(root, DEFAULT_BASELINE), 'utf8')).hits.map((h) => h.file);
  assert.deepEqual(files, [
    'crates/biorouter-cli/src/d.md',
    'crates/biorouter-mcp/src/b.rs',
    'crates/biorouter-server/src/c.rs',
    'crates/biorouter/src/a.rs',
    'crates/biorouter/src/agents/builtin_skills/mod.rs',
  ]);
});

test('a short name matches only its exact spelling as a whole word', (t) => {
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('exq', { display_name: 'Exq' }), extension('ex')),
    [LIB]: [
      'let a = "exq";', // hit
      'fn exq_tools() {}', // hit: snake_case part
      'let b = exq__run;', // hit
      'let c = EXQ;', // not the catalog spelling
      'let d = exqTools;', // a letter follows
      'let e = Exq::new();', // hit: the display name is a catalog spelling too
      'let f = "ex";', // under three letters: never read
    ].join('\n'),
  });
  assert.equal(run(root, '--write-baseline').status, 0);
  const hits = JSON.parse(readFileSync(path.join(root, DEFAULT_BASELINE), 'utf8')).hits;
  assert.deepEqual(hits, [{ file: LIB, name: 'exq', count: 4 }]);
  assert.match(run(root, '--list-names').out, /\(ignored, under 3 letters\)\tex\t/);
});

test('a skill name matches only its exact spelling; a one-word skill name only quoted', (t) => {
  const skills = {
    format: 2,
    items: [
      { id: 'example-topic-skill', display_name: 'Example Topic Skill', aliases: [], components: null },
      {
        id: 'examplewidgets',
        display_name: 'Examplewidgets',
        aliases: [],
        components: { 'example-member': { name: 'example-member' } },
      },
    ],
  };
  const root = tree(t, {
    [SKILLS]: skills,
    [LIB]: [
      'let a = "example-topic-skill";', // hit
      'let b = "Example Topic Skill";', // hit: the display name as written
      '// an example topic skill in prose', // not a catalog spelling
      'fn example_topic_skill() {}', // not a catalog spelling
      'let c = "prefix-example-topic-skill";', // not a whole name
      'let examplewidgets = vec![];', // a one-word skill name as an identifier
      'let d = "examplewidgets";', // hit
      "let e = 'Examplewidgets';", // hit
      'let f = "examplewidgets/one";', // not the whole string
      'let g = ["example-member"];', // hit: a bundle member
    ].join('\n'),
  });
  assert.equal(run(root, '--write-baseline').status, 0);
  const hits = JSON.parse(readFileSync(path.join(root, DEFAULT_BASELINE), 'utf8')).hits;
  assert.deepEqual(hits, [
    { file: LIB, name: 'examplemember', count: 1 },
    { file: LIB, name: 'exampletopicskill', count: 2 },
    { file: LIB, name: 'examplewidgets', count: 2 },
  ]);
});

test('a name both a skill and an extension carry follows the extension rule', (t) => {
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('examplebridge')),
    [SKILLS]: { format: 2, items: [{ id: 'examplebridge', display_name: 'Examplebridge', aliases: [] }] },
    [LIB]: 'struct ExamplebridgeClient;\n',
  });
  const result = run(root);
  assert.equal(result.status, 1);
  assert.match(result.err, /"examplebridge" 1 time/);
});

test('no symbolic link is followed', (t) => {
  const outside = tree(t, { 'secret.rs': 'const A: &str = "example.test";\n', 'cat.json': '{"items":[]}' });
  const root = tree(t, {
    [EXTENSIONS]: extensionCatalog(extension('example.test')),
    [LIB]: 'fn generic() {}\n',
  });
  // A linked source file or folder inside a crate is skipped and counted.
  symlinkSync(path.join(outside, 'secret.rs'), path.join(root, 'crates/biorouter/src/linked.rs'));
  symlinkSync(outside, path.join(root, 'crates/biorouter/src/linked_dir'));
  const skipped = run(root);
  assert.equal(skipped.status, 0, skipped.err);
  assert.match(skipped.out, /2 links skipped/);

  // A linked catalog file is an error, not a silent empty catalog.
  const linkedCatalog = tree(t, { [LIB]: 'fn generic() {}\n' });
  mkdirSync(path.join(linkedCatalog, 'landing/catalog'), { recursive: true });
  symlinkSync(path.join(outside, 'cat.json'), path.join(linkedCatalog, SKILLS));
  const refused = run(linkedCatalog);
  assert.equal(refused.status, 2);
  assert.match(refused.err, /landing\/catalog\/skills\.json goes through the symbolic link landing\/catalog\/skills\.json/);

  // So is a linked crate folder.
  const linkedCrate = tree(t, { [EXTENSIONS]: extensionCatalog(extension('example.test')), [LIB]: 'fn x() {}\n' });
  mkdirSync(path.join(linkedCrate, 'crates/biorouter-mcp'), { recursive: true });
  symlinkSync(outside, path.join(linkedCrate, 'crates/biorouter-mcp/src'));
  const crate = run(linkedCrate);
  assert.equal(crate.status, 2);
  assert.match(crate.err, /crates\/biorouter-mcp\/src goes through the symbolic link/);
});

test('usage errors exit 2', (t) => {
  const root = tree(t, { 'README.md': 'no crates here\n' });
  assert.equal(run(root).status, 2);
  assert.match(run(root).err, /none of the scanned crates exists/);
  assert.equal(run(root, '--unknown').status, 2);
  assert.equal(run(path.join(root, 'absent')).status, 2);
  const bad = tree(t, { [LIB]: 'fn x() {}\n', [DEFAULT_BASELINE]: { format: 1, hits: [{ file: LIB, name: 'x' }] } });
  assert.equal(run(bad).status, 2);
  assert.match(run(bad).err, /needs a file, a name and a positive whole count/);
});
