#!/usr/bin/env node --test
// A mutant suite for build-pages-artifact.mjs, plus the real tree.
//
// The script's job is to refuse: to publish a file that is not the website, or
// to deploy without a file the website needs. A run against a tree that already
// passes proves neither, so every rule below gets a mutant: a fixture with
// exactly one thing wrong and the failure that one thing must produce. The
// fixture links the real site files into a temporary folder; nothing here
// writes to the tree.
import {
  existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  checkArtifact, checkList, excludedReason, GENERATED, KEEP, LANDING, NOT_PUBLISHED, PAGE_FILES,
  references, REQUIRED, stage, walk, WHEN_PRESENT,
} from './build-pages-artifact.mjs';
import { PAGES } from './seo-pages.mjs';
import { SITE_VERIFICATION_FILES } from './check-seo.mjs';

// What the real tree holds today that must never be published, one of each kind.
const NOT_THE_WEBSITE = [
  'README.md', 'MIGRATION.md', 'video/AGENTS.md', 'video/CLAUDE.md', 'video/index.html',
  'video/scripts/render.sh', 'scripts/build-seo.mjs', 'scripts/fixtures/page.html',
  'catalog/extensions.json', 'catalog/skills.json', 'docs/superpowers/specs/spec.md',
  'withdrawn-cards/card.html', 'assets/og/og-card.html', 'assets/landing-site-content.md',
  '.gitignore', 'assets/.DS_Store',
  // One per rule that the folder rules above would otherwise cover: a name, an extension
  // and node_modules, each outside an excluded folder.
  'CLAUDE.md', 'AGENTS.md', 'assets/helper.mjs', 'art/build.sh', 'art/node_modules/pkg/index.js',
];

/** The site's files linked into a temporary landing/, plus files that are not the website. */
function fixture({ sitemap = true, baseten = true, icons = true } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'pages-artifact-'));
  const landing = join(dir, 'landing');
  const path = (rel) => join(landing, rel);
  const link = (rel) => {
    if (!existsSync(join(LANDING, rel))) return;
    mkdirSync(dirname(path(rel)), { recursive: true });
    symlinkSync(join(LANDING, rel), path(rel));
  };
  const write = (rel, text) => {
    mkdirSync(dirname(path(rel)), { recursive: true });
    rmSync(path(rel), { force: true });
    writeFileSync(path(rel), text);
  };
  for (const rel of KEEP) if (!GENERATED.includes(rel)) link(rel);
  for (const rel of Object.keys(NOT_PUBLISHED)) link(rel);
  for (const rel of NOT_THE_WEBSITE) write(rel, 'not the website\n');
  if (sitemap) write('sitemap.xml', '<?xml version="1.0" encoding="UTF-8"?>\n<urlset/>\n');
  if (baseten) write('provider-catalogs/baseten.json', '{}\n');
  if (icons) write('icons.json', '{"version":1,"source":"https://biorouter.ucsf.edu/baam","icons":{}}\n');
  // What git would list: everything except what the deploy writes.
  const tracked = () => walk(landing).filter((rel) => !GENERATED.includes(rel) && !WHEN_PRESENT.includes(rel));
  const out = join(dir, 'site');
  return {
    landing,
    out,
    write,
    read: (rel) => readFileSync(path(rel), 'utf8'),
    edit(rel, fn) {
      write(rel, fn(readFileSync(path(rel), 'utf8')));
    },
    remove: (rel) => rmSync(path(rel), { force: true }),
    list: (options = {}) => checkList({ landing, tracked: tracked(), ...options }),
    stage: (options = {}) => stage(out, { landing, tracked: tracked(), ...options }),
    staged: () => (existsSync(out) ? walk(out) : []),
    done: () => rmSync(dir, { recursive: true, force: true }),
  };
}

const replaceOnce = (haystack, needle, replacement) => {
  const at = haystack.indexOf(needle);
  assert.notEqual(at, -1, `the fixture no longer contains ${JSON.stringify(needle)}; update this suite`);
  assert.equal(haystack.indexOf(needle, at + needle.length), -1, `${JSON.stringify(needle)} appears more than once`);
  return haystack.slice(0, at) + replacement + haystack.slice(at + needle.length);
};

/** Asserts some problem contains every given fragment. */
const assertProblem = (problems, ...fragments) => {
  assert.ok(
    problems.some((p) => fragments.every((f) => p.includes(f))),
    `expected a problem naming ${fragments.join(' and ')}, got:\n${problems.join('\n') || '(none)'}`,
  );
};

// ── The real tree ────────────────────────────────────────────────────────────

test('the real tree passes the list check', () => {
  assert.deepEqual(checkList(), []);
});

test('the real list publishes exactly the list, and nothing that is not the website', () => {
  const f = fixture();
  try {
    const { files, problems } = f.stage();
    assert.deepEqual(problems, []);
    const expected = [...KEEP, ...WHEN_PRESENT].sort();
    assert.deepEqual(files, expected);
    assert.deepEqual(f.staged(), expected);
    for (const rel of NOT_THE_WEBSITE) assert.ok(!f.staged().includes(rel), `${rel} was published`);
  } finally {
    f.done();
  }
});

test('the contract: what a deploy may never go without', () => {
  for (const rel of ['registry.json', 'credits.json', 'CNAME', 'sitemap.xml', 'robots.txt', 'llms.txt', 'assets/og/biorouter-card.png']) {
    assert.ok(REQUIRED.includes(rel), `${rel} is not required`);
  }
  for (const page of PAGES) assert.ok(REQUIRED.includes(page.file), `${page.file} is not required`);
  for (const rel of SITE_VERIFICATION_FILES.keys()) assert.ok(REQUIRED.includes(rel), `${rel} is not required`);
  assert.deepEqual(WHEN_PRESENT, ['provider-catalogs/baseten.json', 'icons.json']);
  assert.deepEqual(GENERATED, ['sitemap.xml']);
  for (const rel of NOT_THE_WEBSITE) assert.ok(excludedReason(rel), `${rel} is not excluded`);
  // Each rule on its own, so removing one is caught even where another would also exclude the file.
  assert.equal(excludedReason('CLAUDE.md'), 'CLAUDE.md is never published');
  assert.equal(excludedReason('art/AGENTS.md'), 'AGENTS.md is never published');
  assert.equal(excludedReason('assets/helper.mjs'), '.mjs files are never published');
  assert.equal(excludedReason('art/build.sh'), '.sh files are never published');
  assert.equal(excludedReason('assets/notes.md'), '.md files are never published');
  assert.equal(excludedReason('art/node_modules/pkg/index.js'), 'nothing under node_modules/ is published');
  assert.equal(excludedReason('assets/og/og-card.html'), 'assets/og/og-card.html is a working file, not a page');
  assert.equal(excludedReason('catalog/jobs.json'), 'nothing under catalog/ is published');
  assert.equal(excludedReason('art/hub.js'), null);
});

// ── An excluded file that slips onto the list ────────────────────────────────

for (const rel of NOT_THE_WEBSITE) {
  test(`a list that names ${rel} fails, and copies nothing`, () => {
    const f = fixture();
    try {
      const { problems } = f.stage({ keep: [...KEEP, rel] });
      assertProblem(problems, rel, 'is on the published list, but');
      assert.deepEqual(f.staged(), []);
    } finally {
      f.done();
    }
  });
}

test('a WHEN_PRESENT entry that is excluded fails too', () => {
  const f = fixture();
  try {
    assertProblem(f.list({ whenPresent: [...WHEN_PRESENT, 'catalog/jobs.json'] }), 'catalog/jobs.json', 'nothing under catalog/');
  } finally {
    f.done();
  }
});

// ── A needed file that falls off the list, or is missing ─────────────────────

for (const rel of ['registry.json', 'credits.json', 'CNAME', 'sitemap.xml', 'robots.txt', 'llms.txt',
  ...PAGES.filter((page) => page.sitemap).map((page) => page.file)]) {
  test(`a list without ${rel} fails`, () => {
    const f = fixture();
    try {
      assertProblem(f.list({ keep: KEEP.filter((k) => k !== rel) }), rel, 'must be published');
    } finally {
      f.done();
    }
  });
}

test('a deploy whose sitemap.xml was not written fails, and copies nothing', () => {
  const f = fixture({ sitemap: false });
  try {
    const { problems } = f.stage();
    assertProblem(problems, 'sitemap.xml', 'written by the deploy');
    assert.deepEqual(f.staged(), []);
    // The pull-request check does not need it: the deploy writes it.
    assert.deepEqual(f.list(), []);
  } finally {
    f.done();
  }
});

for (const rel of ['credits.json', 'registry.json', 'CNAME', 'art/hub.js', 'assets/og/biorouter-card.png']) {
  test(`a tree without ${rel} fails`, () => {
    const f = fixture();
    try {
      f.remove(rel);
      assertProblem(f.list(), rel, 'does not exist');
    } finally {
      f.done();
    }
  });
}

// ── The Baseten feed: published whenever the deploy produced it ──────────────

test('a deploy with no Baseten feed still publishes the site', () => {
  const f = fixture({ baseten: false });
  try {
    const { files, problems } = f.stage();
    assert.deepEqual(problems, []);
    assert.ok(!files.includes('provider-catalogs/baseten.json'));
    assert.ok(files.includes('registry.json'));
  } finally {
    f.done();
  }
});

test('an artifact that drops the Baseten feed the deploy produced fails', () => {
  const f = fixture();
  try {
    // The list without the feed stages a site without it ...
    const { problems } = f.stage({ whenPresent: WHEN_PRESENT.filter((rel) => rel !== 'provider-catalogs/baseten.json') });
    assert.deepEqual(problems, []);
    // ... which the artifact check, holding the real list, refuses.
    assertProblem(checkArtifact(f.out, { landing: f.landing }), 'provider-catalogs/baseten.json', 'the artifact lacks it');
  } finally {
    f.done();
  }
});

// ── icons.json: published whenever the tree holds it ─────────────────────────

test('icons.json is published when the tree holds it, and the site deploys without it until then', () => {
  const f = fixture();
  try {
    const { files, problems } = f.stage();
    assert.deepEqual(problems, []);
    assert.ok(files.includes('icons.json'));
    assert.equal(readFileSync(join(f.out, 'icons.json'), 'utf8'), f.read('icons.json'));
  } finally {
    f.done();
  }
  const g = fixture({ icons: false });
  try {
    const { files, problems } = g.stage();
    assert.deepEqual(problems, []);
    assert.ok(!files.includes('icons.json'));
  } finally {
    g.done();
  }
});

test('the BAAM page fetches icons.json, so a list without it fails, and an artifact that drops it fails', () => {
  const f = fixture();
  try {
    assertProblem(f.list({ whenPresent: ['provider-catalogs/baseten.json'] }), 'baam.js names icons.json');
    rmSync(f.out, { recursive: true, force: true });
    const { problems } = f.stage();
    assert.deepEqual(problems, []);
    rmSync(join(f.out, 'icons.json'));
    assertProblem(checkArtifact(f.out, { landing: f.landing }), 'icons.json', 'the artifact lacks it');
  } finally {
    f.done();
  }
});

// ── The artifact read back ───────────────────────────────────────────────────

test('the artifact check refuses an excluded file, a stray file and a missing one', () => {
  const f = fixture();
  try {
    assert.deepEqual(f.stage().problems, []);
    const put = (rel) => {
      mkdirSync(dirname(join(f.out, rel)), { recursive: true });
      writeFileSync(join(f.out, rel), 'x\n');
    };
    put('video/AGENTS.md');
    put('scripts/check-seo.mjs');
    put('notes.txt');
    rmSync(join(f.out, 'credits.json'));
    const problems = checkArtifact(f.out, { landing: f.landing });
    assertProblem(problems, 'video/AGENTS.md', 'AGENTS.md is never published');
    assertProblem(problems, 'scripts/check-seo.mjs', 'nothing under scripts/');
    assertProblem(problems, 'notes.txt', 'not on the published list');
    assertProblem(problems, 'lacks credits.json');
  } finally {
    f.done();
  }
});

test('staging refuses a folder that already holds files', () => {
  const f = fixture();
  try {
    mkdirSync(f.out, { recursive: true });
    writeFileSync(join(f.out, 'leftover.html'), 'x\n');
    assertProblem(f.stage().problems, 'is not empty');
    assert.deepEqual(readdirSync(f.out), ['leftover.html']);
  } finally {
    f.done();
  }
});

// ── Every tracked file is accounted for ──────────────────────────────────────

test('a new file under landing/ that nobody classified fails', () => {
  const f = fixture();
  try {
    f.write('new-widget.js', 'console.log(1)\n');
    assertProblem(f.list(), 'landing/new-widget.js', 'neither published nor excluded');
  } finally {
    f.done();
  }
});

test('a file both published and listed as not published fails', () => {
  const f = fixture();
  try {
    assertProblem(f.list({ keep: [...KEEP, 'theme.js'] }), 'theme.js', 'both published and listed as not published');
  } finally {
    f.done();
  }
});

// ── What the published files load and link ───────────────────────────────────

test('a page that loads a file nobody put on the list fails', () => {
  const f = fixture();
  try {
    f.write('art/orbit.js', '// a new animation\n');
    f.write('art/orbit.css', '/* a new animation */\n');
    f.edit('docs.html', (html) => replaceOnce(html, '</body>', '<script src="art/orbit.js"></script>\n</body>'));
    const problems = f.list({ tracked: walk(f.landing).filter((r) => r !== 'sitemap.xml' && !r.startsWith('provider-catalogs/')) });
    assertProblem(problems, 'docs.html names art/orbit.js', 'not on the published list');
  } finally {
    f.done();
  }
});

test('a page that loads an excluded file fails', () => {
  const f = fixture();
  try {
    f.edit('index.html', (html) => replaceOnce(html, '</body>', '<script src="scripts/build-seo.mjs"></script>\n</body>'));
    assertProblem(f.list(), 'index.html names scripts/build-seo.mjs', 'nothing under scripts/');
  } finally {
    f.done();
  }
});

test('a page that loads a file kept off the site fails', () => {
  const f = fixture();
  try {
    f.edit('about.html', (html) => replaceOnce(html, '</head>', '<link rel="stylesheet" href="shared.css">\n</head>'));
    assertProblem(f.list(), 'about.html names shared.css', 'not published');
  } finally {
    f.done();
  }
});

test('a script that fetches an excluded file fails', () => {
  const f = fixture();
  try {
    f.edit('baam.js', (js) => `${js}\nfetch('catalog/extensions.json');\n`);
    assertProblem(f.list(), 'baam.js names catalog/extensions.json', 'nothing under catalog/');
  } finally {
    f.done();
  }
});

test('a script that writes an image of a file kept off the list fails', () => {
  const f = fixture();
  try {
    f.edit('art/hub.js', (js) => `${js}\nvar img = '<img src="icon-new.svg" alt="">';\n`);
    assertProblem(f.list(), 'art/hub.js names icon-new.svg', 'not a file of the site');
  } finally {
    f.done();
  }
});

test('a page whose srcset names an unlisted image fails', () => {
  const f = fixture();
  try {
    f.edit('about.html', (html) => replaceOnce(html, '</body>', '<img src="icon.png" srcset="icon.png 1x, art/team-2x.png 2x" alt="">\n</body>'));
    assertProblem(f.list(), 'about.html names art/team-2x.png', 'not a file of the site');
  } finally {
    f.done();
  }
});

test('a video poster nobody put on the list fails', () => {
  const f = fixture();
  try {
    f.edit('index.html', (html) => replaceOnce(html, '</body>', '<video poster="assets/videos/posters/new.jpg"></video>\n</body>'));
    assertProblem(f.list(), 'index.html names assets/videos/posters/new.jpg', 'not a file of the site');
  } finally {
    f.done();
  }
});

test('a page whose inline style loads a missing image fails', () => {
  const f = fixture();
  try {
    f.edit('faq.html', (html) => replaceOnce(html, '</body>', '<div style="background:url(art/wave.svg)"></div>\n</body>'));
    assertProblem(f.list(), 'faq.html names art/wave.svg', 'not a file of the site');
  } finally {
    f.done();
  }
});

test('a stylesheet that imports a file kept off the site fails', () => {
  const f = fixture();
  try {
    f.edit('site.css', (css) => `@import "shared.css";\n${css}`);
    assertProblem(f.list(), 'site.css names shared.css', 'not published');
  } finally {
    f.done();
  }
});

test('a script that fetches an excluded file with a template string fails', () => {
  const f = fixture();
  try {
    f.edit('baam.js', (js) => js + '\nfetch(`catalog/skills.json`);\n');
    assertProblem(f.list(), 'baam.js names catalog/skills.json', 'nothing under catalog/');
  } finally {
    f.done();
  }
});

test('a stylesheet that loads a missing image fails, resolved against its own folder', () => {
  const f = fixture();
  try {
    f.edit('art/hub.css', (css) => `${css}\n.x { background: url("mark.svg"); }\n`);
    assertProblem(f.list(), 'art/hub.css names mark.svg', 'not a file of the site');
  } finally {
    f.done();
  }
});

test('llms.txt that links an excluded file on the site fails', () => {
  const f = fixture();
  try {
    f.edit('llms.txt', (text) => `${text}\n- [Readme](https://biorouter.ucsf.edu/README.md): notes\n`);
    assertProblem(f.list(), 'llms.txt names /README.md', 'README.md is never published');
  } finally {
    f.done();
  }
});

test('the JSON-LD logo must be published', () => {
  const f = fixture();
  try {
    assertProblem(f.list({ keep: KEEP.filter((k) => k !== 'icon.png'), tracked: [] }), 'index.html names /icon.png');
  } finally {
    f.done();
  }
});

// ── Reading references ───────────────────────────────────────────────────────

test('references skip other sites and run-time values, and resolve the rest', () => {
  const html = [
    '<a href="https://github.com/BaranziniLab/biorouter">x</a>',
    '<a href="mailto:a@b.c">x</a>',
    '<img src="data:image/png;base64,AAAA">',
    '<a href="//cdn.example.org/x.js">x</a>',
    '<a href="#top">x</a>',
    '<a href="./">home</a>',
    '<a href="/download.html#mac">x</a>',
    '<a href="docs.html?x=1">x</a>',
    '<meta property="og:image" content="https://biorouter.ucsf.edu/assets/og/biorouter-card.png">',
  ].join('\n');
  assert.deepEqual(references('index.html', html).map((r) => r.target).sort(),
    ['', 'assets/og/biorouter-card.png', 'docs.html', 'download.html']);
  const js = "el.innerHTML = '<img src=\"' + url + '\">'; fetch(`${base}/x.json`); fetch('registry.json');";
  assert.deepEqual(references('site.js', js).map((r) => r.target), ['registry.json']);
  assert.deepEqual(references('art/hub.css', '.a{background:url(../icon.svg)}').map((r) => r.target), ['icon.svg']);
});

test('PAGE_FILES is every page in seo-pages.mjs', () => {
  assert.deepEqual(PAGE_FILES, PAGES.map((page) => page.file));
});

// ── The command line ─────────────────────────────────────────────────────────

const SCRIPT = join(LANDING, 'scripts', 'build-pages-artifact.mjs');

test('--check passes on the real tree', () => {
  const out = execFileSync(process.execPath, [SCRIPT, '--check'], { cwd: join(LANDING, '..'), encoding: 'utf8' });
  assert.match(out, /^build-pages-artifact: ok, /);
});

test('the command refuses a missing argument', () => {
  const run = spawnSync(process.execPath, [SCRIPT], { encoding: 'utf8' });
  assert.equal(run.status, 2);
  assert.match(run.stderr, /usage:/);
});
