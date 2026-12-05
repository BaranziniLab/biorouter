#!/usr/bin/env node --test
// A mutant suite for check-seo.mjs, plus the real tree.
//
// The checker's job is to fail. Running it once against a tree that already
// passes proves nothing: a checkSeo rewritten to `return []` passes that run
// too. So every rule below gets a mutant: a copy of the published files in a
// temporary folder with exactly one thing broken, and the failure that one
// thing must produce. Nothing here writes to the tree.
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import test from 'node:test';
import assert from 'node:assert/strict';
import { checkSeo, SITE_VERIFICATION_FILES } from './check-seo.mjs';
import { applyBlock, BEGIN, END, renderSitemap } from './build-seo.mjs';
import { OG_IMAGE, PAGES } from './seo-pages.mjs';

const LANDING = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const lines = (problems) => problems.map((p) => `${p.file}: ${p.message}`);

test('the real tree passes every SEO check', () => {
  assert.deepEqual(lines(checkSeo()), []);
});

// ── The fixture ──────────────────────────────────────────────────────────────

/** A copy of what the checker reads, with every existing page's block written. */
function fixture() {
  const dir = mkdtempSync(join(tmpdir(), 'check-seo-'));
  const root = join(dir, 'landing');
  const copy = (rel) => {
    const from = resolve(LANDING, rel);
    if (!existsSync(from)) return;
    const to = resolve(root, rel);
    mkdirSync(dirname(to), { recursive: true });
    copyFileSync(from, to);
  };
  for (const page of PAGES) {
    copy(page.file);
    copy(page.source);
  }
  for (const rel of ['robots.txt', 'llms.txt', 'registry.json', 'credits.json', 'icon.png', 'assets/og/biorouter-card.png']) copy(rel);
  // The copy gets every block written, so the baseline below is clean even
  // while a page in the real tree is waiting for build-seo.mjs.
  for (const page of PAGES) {
    for (const rel of new Set([page.source, page.file])) {
      const path = resolve(root, rel);
      if (existsSync(path)) writeFileSync(path, applyBlock(readFileSync(path, 'utf8'), page));
    }
  }
  // Search engine verification files are not pages; copy them as they are.
  for (const rel of SITE_VERIFICATION_FILES.keys()) copy(rel);
  const path = (rel) => resolve(root, rel);
  return {
    root,
    read: (rel) => readFileSync(path(rel), 'utf8'),
    write: (rel, text) => {
      mkdirSync(dirname(path(rel)), { recursive: true });
      writeFileSync(path(rel), text);
    },
    remove: (rel) => rmSync(path(rel)),
    edit(rel, fn) {
      this.write(rel, fn(this.read(rel)));
    },
    problems: () => lines(checkSeo(root)),
    done: () => rmSync(dir, { recursive: true, force: true }),
  };
}

/** Replace exactly once, and prove it landed. */
const replaceOnce = (haystack, needle, replacement) => {
  const at = haystack.indexOf(needle);
  assert.notEqual(at, -1, `the fixture no longer contains ${JSON.stringify(needle)}; update this suite`);
  assert.equal(haystack.indexOf(needle, at + needle.length), -1, `${JSON.stringify(needle)} appears more than once`);
  return haystack.slice(0, at) + replacement + haystack.slice(at + needle.length);
};

/** Adds a line right after the SEO block, outside it. */
const afterBlock = (html, line) => replaceOnce(html, `${END}\n`, `${END}\n${line}\n`);

/** A PNG header that claims `width` x `height`. */
const png = (width, height) => {
  const b = Buffer.alloc(33);
  Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex').copy(b, 0);
  b.writeUInt32BE(width, 16);
  b.writeUInt32BE(height, 20);
  return b;
};

const page = (file) => PAGES.find((p) => p.file === file);
const ABOUT = page('about.html');
const DOWNLOAD = page('download.html');

test('the fixture passes before any mutation', () => {
  const fx = fixture();
  try {
    assert.deepEqual(fx.problems(), []);
  } finally {
    fx.done();
  }
});

/**
 * Every mutant: a name, the edit, and a fragment one failure line must
 * contain, so a mutation cannot be scored a catch by an unrelated complaint.
 */
const mutants = [
  // ── The manifest and the folder ─────────────────────────────────────────────
  { name: 'a page that is not in the manifest', mutate: (fx) => fx.write('extra.html', '<!doctype html>\n<html>\n<head>\n</head>\n</html>\n'), expect: 'extra.html: is not in landing/scripts/seo-pages.mjs' },
  { name: 'a manifest page that is missing', mutate: (fx) => fx.remove('about.html'), expect: 'about.html: is in seo-pages.mjs but the page does not exist' },
  // The verification exemption names one file exactly: a look-alike is still an unlisted page.
  { name: 'a look-alike of the verification file', mutate: (fx) => fx.write('google0123456789abcdef.html', 'google-site-verification: google0123456789abcdef.html'), expect: 'google0123456789abcdef.html: is not in landing/scripts/seo-pages.mjs' },
  { name: 'the verification file removed', mutate: (fx) => fx.remove('google4be095823cb5a1f9.html'), expect: 'google4be095823cb5a1f9.html: is a site verification file and is missing (the verification lapses without it)' },
  {
    name: 'the verification file edited',
    mutate: (fx) => fx.write('google4be095823cb5a1f9.html', '<!doctype html>\n<html><head><title>Biorouter</title></head></html>\n'),
    expect: 'google4be095823cb5a1f9.html: is a site verification file and no longer holds exactly "google-site-verification: google4be095823cb5a1f9.html"',
  },

  // ── The generated block ─────────────────────────────────────────────────────
  { name: 'a block edited by hand', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, `<title>${ABOUT.title}</title>`, '<title>About · Biorouter</title>')), expect: 'about.html: its SEO block or head is stale' },
  {
    name: 'a page with no block',
    mutate: (fx) => fx.edit('about.html', (h) => h.slice(0, h.indexOf(BEGIN)) + h.slice(h.indexOf(END) + END.length + 1)),
    expect: 'about.html: has no SEO block',
  },
  { name: 'docs.html not reassembled after a shell change', mutate: (fx) => fx.edit('docs.html', (h) => replaceOnce(h, '<meta property="og:type" content="website">', '<meta property="og:type" content="article">')), expect: 'docs.html: its SEO block differs from ../docs/website/shell.html' },

  // ── One title, description and canonical ───────────────────────────────────
  { name: 'two titles', mutate: (fx) => fx.edit('about.html', (h) => afterBlock(h, '<title>About · Biorouter</title>')), expect: 'about.html: has 2 <title> elements, not 1' },
  { name: 'two descriptions', mutate: (fx) => fx.edit('about.html', (h) => afterBlock(h, '<meta name="description" content="Another description of the About page of Biorouter, long enough to pass on its own length, so only the count fails.">')), expect: 'about.html: has 2 meta descriptions, not 1' },
  { name: 'two canonicals', mutate: (fx) => fx.edit('about.html', (h) => afterBlock(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/about.html">')), expect: 'about.html: has 2 canonical links, not 1' },
  { name: 'a relative canonical', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/about.html">', '<link rel="canonical" href="/about.html">')), expect: 'about.html: its canonical is not an absolute https://biorouter.ucsf.edu URL' },
  { name: 'a canonical naming another page', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/about.html">', '<link rel="canonical" href="https://biorouter.ucsf.edu/baam.html">')), expect: 'does not name the page itself (https://biorouter.ucsf.edu/about.html)' },
  { name: 'an http canonical', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/about.html">', '<link rel="canonical" href="http://biorouter.ucsf.edu/about.html">')), expect: 'about.html: its canonical is not an absolute' },

  // ── Unique, bounded, named ──────────────────────────────────────────────────
  { name: 'a duplicate title', mutate: (fx) => fx.edit('download.html', (h) => replaceOnce(h, `<title>${DOWNLOAD.title}</title>`, `<title>${ABOUT.title}</title>`)), expect: 'has the same title as' },
  { name: 'a duplicate description', mutate: (fx) => fx.edit('download.html', (h) => replaceOnce(h, `<meta name="description" content="${DOWNLOAD.description}">`, `<meta name="description" content="${ABOUT.description}">`)), expect: 'has the same description as' },
  { name: 'a title that is too long', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, `<title>${ABOUT.title}</title>`, `<title>${ABOUT.title} and everything else the lab has ever written about it</title>`)), expect: 'about.html: its title is' },
  { name: 'a description that is too short', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, `<meta name="description" content="${ABOUT.description}">`, '<meta name="description" content="About Biorouter.">')), expect: 'about.html: its description is 16 characters' },
  { name: 'a title that does not name Biorouter', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, `<title>${ABOUT.title}</title>`, '<title>About the Baranzini Lab team at UCSF</title>')), expect: 'about.html: its title does not name Biorouter' },
  { name: 'noindex on an indexed page', mutate: (fx) => fx.edit('about.html', (h) => afterBlock(h, '<meta name="robots" content="noindex, follow">')), expect: 'about.html: is indexed but its meta robots says noindex' },

  // ── Open Graph ──────────────────────────────────────────────────────────────
  { name: 'og:url that is not the canonical', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '<meta property="og:url" content="https://biorouter.ucsf.edu/about.html">', '<meta property="og:url" content="https://biorouter.ucsf.edu/about">')), expect: 'about.html: og:url' },
  { name: 'a relative og:image', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '<meta property="og:image" content="https://biorouter.ucsf.edu/assets/og/biorouter-card.png">', '<meta property="og:image" content="assets/og/biorouter-card.png">')), expect: 'about.html: og:image is not an absolute' },
  { name: 'an og:image file that is missing', mutate: (fx) => fx.remove('assets/og/biorouter-card.png'), expect: 'og:image https://biorouter.ucsf.edu/assets/og/biorouter-card.png names a file that does not exist' },
  { name: 'an og:image of another size', mutate: (fx) => fx.write('assets/og/biorouter-card.png', png(800, 600)), expect: 'og:image is 800 x 600, the tags say 1200 x 630' },
  {
    name: 'an og:image over its byte budget',
    mutate: (fx) => fx.write('assets/og/biorouter-card.png', Buffer.concat([png(1200, 630), Buffer.alloc(OG_IMAGE.maxBytes)])),
    expect: `assets/og/biorouter-card.png: is ${33 + OG_IMAGE.maxBytes} bytes, over the ${OG_IMAGE.maxBytes} byte og:image budget`,
  },

  // ── JSON-LD ─────────────────────────────────────────────────────────────────
  { name: 'JSON-LD that does not parse', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '"@type": "BreadcrumbList",', '"@type": "BreadcrumbList"')), expect: 'about.html: JSON-LD 1 does not parse' },
  { name: 'JSON-LD with an http @context', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '"@context": "https://schema.org"', '"@context": "http://schema.org"')), expect: 'about.html: JSON-LD 1 has no @context https://schema.org' },
  ...['FAQPage', 'HowTo', 'SearchAction', 'AggregateRating', 'Review'].map((type) => ({
    name: `JSON-LD with @type ${type}`,
    mutate: (fx) => fx.edit('about.html', (h) => afterBlock(h, `<script type="application/ld+json">{"@context": "https://schema.org", "@type": "${type}"}</script>`)),
    expect: `about.html: JSON-LD 2 uses @type ${type}`,
  })),
  { name: 'a SearchAction nested in the home graph', mutate: (fx) => fx.edit('index.html', (h) => replaceOnce(h, '"alternateName": "UCSF Biorouter",', '"alternateName": "UCSF Biorouter",\n      "potentialAction": { "@type": "SearchAction", "target": "https://biorouter.ucsf.edu/?q={q}" },')), expect: 'index.html: JSON-LD 1 uses @type SearchAction' },
  ...['aggregateRating', 'review', 'softwareVersion'].map((key) => ({
    name: `JSON-LD with ${key}`,
    mutate: (fx) => fx.edit('index.html', (h) => replaceOnce(h, '"isAccessibleForFree": true,', `"isAccessibleForFree": true,\n      "${key}": "x",`)),
    expect: `index.html: JSON-LD 1 uses ${key}`,
  })),
  {
    name: 'an @id renamed where the node is defined but not where it is referenced',
    mutate: (fx) => fx.edit('index.html', (h) => replaceOnce(h, '"@id": "https://biorouter.ucsf.edu/#organization",', '"@id": "https://biorouter.ucsf.edu/#lab",')),
    expect: 'index.html: JSON-LD 1: the reference {"@id": "https://biorouter.ucsf.edu/#organization"} names no node defined in it',
  },
  { name: 'breadcrumb positions that skip', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '"position": 2,', '"position": 3,')), expect: 'about.html: JSON-LD 1: breadcrumb item 2 has position 3' },
  { name: 'a relative breadcrumb item', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '"item": "https://biorouter.ucsf.edu/about.html"', '"item": "about.html"')), expect: 'about.html: JSON-LD 1: breadcrumb item 2 is not an absolute' },
  { name: 'a breadcrumb item naming a missing page', mutate: (fx) => fx.edit('about.html', (h) => replaceOnce(h, '"item": "https://biorouter.ucsf.edu/about.html"', '"item": "https://biorouter.ucsf.edu/team.html"')), expect: 'breadcrumb item 2 names team.html, which does not exist' },
  { name: 'an Organization logo under 112 px', mutate: (fx) => fx.write('icon.png', png(64, 64)), expect: 'index.html: JSON-LD 1: the Organization logo is 64 x 64, under 112 x 112' },

  // ── Redirects and the 404 page ──────────────────────────────────────────────
  { name: 'a redirect whose canonical is not its target', mutate: (fx) => fx.edit('skills.html', (h) => replaceOnce(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/baam.html">', '<link rel="canonical" href="https://biorouter.ucsf.edu/">')), expect: 'skills.html: its canonical https://biorouter.ucsf.edu/ is not its refresh target https://biorouter.ucsf.edu/baam.html' },
  { name: 'a redirect with two canonicals', mutate: (fx) => fx.edit('intro.html', (h) => afterBlock(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/" />')), expect: 'intro.html: has 2 canonical links, not 1' },
  { name: 'a 404 page that can be indexed', mutate: (fx) => fx.edit('404.html', (h) => replaceOnce(h, '<meta name="robots" content="noindex">\n', '')), expect: '404.html: is not indexed but has no meta robots noindex' },
  { name: 'a 404 page with a relative stylesheet', mutate: (fx) => fx.edit('404.html', (h) => replaceOnce(h, '<link rel="stylesheet" href="/site.css">', '<link rel="stylesheet" href="site.css">')), expect: '404.html: href="site.css" is relative' },
  { name: 'a 404 page with a relative script', mutate: (fx) => fx.edit('404.html', (h) => replaceOnce(h, '<script src="/site.js"></script>', '<script src="site.js"></script>')), expect: '404.html: src="site.js" is relative' },
  { name: 'a 404 page with a relative link', mutate: (fx) => fx.edit('404.html', (h) => replaceOnce(h, '<a class="text-link" href="/faq.html">', '<a class="text-link" href="faq.html">')), expect: '404.html: href="faq.html" is relative' },
  { name: 'a 404 page with a canonical', mutate: (fx) => fx.edit('404.html', (h) => afterBlock(h, '<link rel="canonical" href="https://biorouter.ucsf.edu/404.html">')), expect: '404.html: is not indexed but has a canonical link' },

  // ── robots.txt and llms.txt ─────────────────────────────────────────────────
  { name: 'robots.txt without the sitemap', mutate: (fx) => fx.edit('robots.txt', (t) => replaceOnce(t, 'Sitemap: https://biorouter.ucsf.edu/sitemap.xml\n', '')), expect: 'robots.txt: has no "Sitemap: https://biorouter.ucsf.edu/sitemap.xml" line' },
  { name: 'robots.txt that disallows everything', mutate: (fx) => fx.edit('robots.txt', (t) => replaceOnce(t, 'Allow: /\n', 'Disallow: /\n')), expect: 'robots.txt: disallows / for User-agent: *' },
  { name: 'robots.txt that is missing', mutate: (fx) => fx.remove('robots.txt'), expect: 'robots.txt: does not exist' },
  { name: 'llms.txt linking a missing page', mutate: (fx) => fx.edit('llms.txt', (t) => `${t}- [Team](https://biorouter.ucsf.edu/team.html): who builds it\n`), expect: 'llms.txt: links to https://biorouter.ucsf.edu/team.html, and team.html does not exist' },
  { name: 'llms.txt linking a docs page that does not exist', mutate: (fx) => fx.edit('llms.txt', (t) => `${t}- [Billing](https://biorouter.ucsf.edu/docs.html#billing): what it costs\n`), expect: 'llms.txt: links to https://biorouter.ucsf.edu/docs.html#billing, and docs.html has no page doc-billing' },
  { name: 'llms.txt that is missing', mutate: (fx) => fx.remove('llms.txt'), expect: 'llms.txt: does not exist' },

  // ── The usage dashboard ─────────────────────────────────────────────────────
  { name: 'a file naming the usage dashboard', mutate: (fx) => fx.write('assets/notes.txt', `see ${'biorouter-usage-'}${'dashboard'}\n`), expect: 'assets/notes.txt: names biorouter-usage-' },
];

for (const m of mutants) {
  test(`check-seo catches ${m.name}`, () => {
    const fx = fixture();
    try {
      m.mutate(fx);
      const problems = fx.problems();
      assert.ok(
        problems.some((line) => line.includes(m.expect)),
        `expected a problem containing ${JSON.stringify(m.expect)}, got:\n${problems.join('\n') || '(none)'}`
      );
    } finally {
      fx.done();
    }
  });
}

test('a breadcrumb item may name its page as a bare @id reference', () => {
  const fx = fixture();
  try {
    fx.edit('about.html', (h) => replaceOnce(h, '"item": "https://biorouter.ucsf.edu/about.html"', '"item": { "@id": "https://biorouter.ucsf.edu/about.html" }'));
    const problems = fx.problems();
    assert.ok(problems.some((l) => l.includes('about.html: its SEO block or head is stale')), 'the edit landed');
    assert.deepEqual(problems.filter((l) => l.includes('JSON-LD')), []);
  } finally {
    fx.done();
  }
});

// ── build-seo.mjs itself ─────────────────────────────────────────────────────

test('build-seo moves a page title and description into the block and is byte-stable', () => {
  const html = [
    '<!doctype html>',
    '<html lang="en">',
    '<head>',
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    '<title>Old title</title>',
    '<meta name="description" content="Old description">',
    '<link rel="stylesheet" href="site.css">',
    '</head>',
    '<body></body>',
    '</html>',
    '',
  ].join('\n');
  const once = applyBlock(html, ABOUT);
  assert.equal(applyBlock(once, ABOUT), once, 'a second run changes nothing');
  assert.ok(!once.includes('Old title') && !once.includes('Old description'), 'the old tags are gone');
  assert.equal(once.split(BEGIN).length, 2, 'one block');
  const head = once.split('\n');
  assert.equal(head[head.indexOf('<meta name="viewport" content="width=device-width, initial-scale=1">') + 1], BEGIN, 'the block follows the viewport meta');
  assert.ok(once.includes('<link rel="stylesheet" href="site.css">'), 'other head lines stay');
});

test('build-seo keeps a redirect page to one canonical and its own title', () => {
  const intro = page('intro.html');
  const html = [
    '<head>',
    '  <meta charset="UTF-8" />',
    '  <meta http-equiv="refresh" content="0; url=index.html" />',
    '  <link rel="canonical" href="https://biorouter.ucsf.edu/" />',
    '  <title>UCSF Biorouter</title>',
    '</head>',
  ].join('\n');
  const out = applyBlock(html, intro);
  assert.equal(out.match(/rel="canonical"/g).length, 1);
  assert.ok(out.includes('  <title>UCSF Biorouter</title>'));
  assert.ok(out.includes('url=index.html'));
});

test('the sitemap lists exactly the indexed pages that exist', () => {
  const fx = fixture();
  try {
    const xml = renderSitemap(fx.root);
    const locs = [...xml.matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => m[1]);
    const want = PAGES.filter((p) => p.kind === 'page' && p.sitemap && existsSync(join(fx.root, p.file))).map((p) => p.canonical);
    assert.deepEqual(locs, want);
    for (const bad of ['skills.html', 'intro.html', '404.html']) assert.ok(!xml.includes(bad), `${bad} is not in the sitemap`);
    assert.equal(renderSitemap(fx.root), xml, 'byte-stable');
  } finally {
    fx.done();
  }
});

// W3C Datetime, the form sitemaps.org gives for <lastmod>.
const W3C_DATETIME = /^\d{4}-\d{2}-\d{2}(T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2}))?$/;

test('the sitemap lastmod of each page is the W3C datetime of its last commit', () => {
  const fx = fixture();
  try {
    // A throwaway repository around the copy, committed at a known time, with
    // the caller's git environment and config kept out.
    const when = '2026-01-02T03:04:05-08:00';
    const env = { ...process.env, GIT_AUTHOR_DATE: when, GIT_COMMITTER_DATE: when, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
    for (const key of ['GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_OBJECT_DIRECTORY']) delete env[key];
    const git = (...args) =>
      execFileSync('git', ['-c', 'user.name=check-seo', '-c', 'user.email=check-seo@example.invalid', '-c', 'commit.gpgsign=false', ...args], {
        cwd: dirname(fx.root),
        env,
        stdio: 'ignore',
      });
    git('init', '-q');
    git('add', '-A');
    git('commit', '-q', '-m', 'fixture');
    const xml = renderSitemap(fx.root);
    const urls = xml.match(/<url>/g) ?? [];
    const lastmods = [...xml.matchAll(/<lastmod>([^<]+)<\/lastmod>/g)].map((m) => m[1]);
    assert.ok(urls.length > 0);
    assert.equal(lastmods.length, urls.length, 'every committed page has a <lastmod>');
    for (const lastmod of lastmods) {
      assert.match(lastmod, W3C_DATETIME);
      assert.equal(lastmod, when);
    }
  } finally {
    fx.done();
  }
});
