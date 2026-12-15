#!/usr/bin/env node
// Builds what GitHub Pages publishes at biorouter.ucsf.edu from an explicit list.
//
// The deploy used to upload all of landing/ as it is, so the domain also served
// files that are not the website: agent instruction files under video/, an
// internal design spec under docs/, the build scripts and test fixtures under
// scripts/, the catalogs under catalog/, README.md and MIGRATION.md. Now the
// deploy copies only the files on the list below into a staging folder and
// uploads that folder. A file that is not on the list is not published, so a
// new site file goes on the list in the pull request that adds it.
//
//   node landing/scripts/build-pages-artifact.mjs --check
//       Checks the list against the tree, with no copying: every tracked file
//       under landing/ is published, deliberately not published, or excluded;
//       nothing excluded is on the list; every file a published page, stylesheet
//       or script loads or links is published. Runs on every pull request.
//
//   node landing/scripts/build-pages-artifact.mjs <staging-folder>
//       Runs in the deploy, after it wrote landing/sitemap.xml and, when it
//       could, landing/provider-catalogs/baseten.json. Makes the same checks,
//       copies the files into the folder (which must not exist yet or be empty),
//       prints the file list, then reads the folder back and fails if it holds
//       an excluded name or folder, a file not on the list, or lacks one.
//
// Run both from the repository root. Paths are relative to landing/.
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
} from 'node:fs';
import { dirname, join, posix, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import { PAGES, SITE } from './seo-pages.mjs';
import { SITE_VERIFICATION_FILES } from './check-seo.mjs';

export const LANDING = resolve(dirname(fileURLToPath(import.meta.url)), '..');

// ── What is published ────────────────────────────────────────────────────────

// Every page in seo-pages.mjs, the list check-seo.mjs already holds each
// landing/*.html to: the indexed pages, the two redirect stubs and 404.html.
export const PAGE_FILES = PAGES.map((page) => page.file);

// The small animations: each name is an art/<name>.css and art/<name>.js pair.
const ART = [
  'access-cli', 'access-gui', 'access-jupyter', 'access-serve', 'access-tui',
  'agents', 'apps', 'biomed', 'crew', 'decisions', 'dictation', 'federate',
  'hub', 'knowledge', 'schedule', 'skills', 'wall', 'workflows',
];

// Rendered videos, each an .mp4, a .webm and a poster. No page loads them
// today; they stay published because they were published before and may be
// linked from elsewhere.
const VIDEOS = [
  'biorouter-baam', 'biorouter-hero', 'biorouter-tour',
  'biorouter-release-v1.86.0', 'biorouter-release-v1.86.1', 'biorouter-release-v1.87.0',
];

const FIELD_FONTS = [
  'assets/fonts/Field.css',
  ...['schibsted-grotesk', 'source-serif-4', 'jetbrains-mono'].flatMap((family) => {
    const axis = family === 'source-serif-4' ? 'standard' : 'wght';
    const subsets = ['latin', 'latin-ext'];
    if (family !== 'schibsted-grotesk') subsets.push('cyrillic', 'cyrillic-ext', 'greek', 'vietnamese');
    return [
      `assets/fonts/licenses/${family}/LICENSE`,
      `assets/fonts/licenses/${family}/OFL.txt`,
      ...subsets.flatMap((subset) => ['normal', 'italic'].map((style) =>
        `assets/fonts/files/${family}-${subset}-${axis}-${style}.woff2`)),
    ];
  }),
];

export const KEEP = [
  ...FIELD_FONTS,
  ...PAGE_FILES,
  // Stylesheets and scripts the pages load.
  'site.css', 'site-tables.css', 'home.css', 'download.css', 'about.css', 'docs.css', 'baam.css', 'guides.css',
  'site.js', 'site-tables.js', 'home.js', 'download.js', 'docs.js', 'baam.js', 'baam-details.js', 'marketplace-search.js',
  ...ART.flatMap((name) => [`art/${name}.css`, `art/${name}.js`]),
  // The BR mark. icon.png is also the Organization logo in the home page's JSON-LD.
  'brand-header.svg', 'brand-footer.svg',
  'icon.svg', 'icon.png', 'icon-transparent.svg', 'icon-transparent.png', 'icon-transparent-dark.svg',
  // The social card, and the BAAM workflow download.
  'assets/og/biorouter-card.png',
  'assets/ehr-diabetes-recipe.yaml',
  ...VIDEOS.flatMap((name) => [
    `assets/videos/${name}.mp4`,
    `assets/videos/${name}.webm`,
    `assets/videos/posters/${name}.jpg`,
  ]),
  // For crawlers and agents.
  'robots.txt', 'llms.txt', 'sitemap.xml',
  // Search engines' site verification files; check-seo.mjs holds each one's exact text.
  ...SITE_VERIFICATION_FILES.keys(),
  // Read by the installed app; registry.json and credits.json by the BAAM page too.
  'registry.json', 'credits.json', 'declarations.json',
  // Sets the custom domain on every deploy.
  'CNAME',
];

// On the list but written by the deploy, never committed.
export const GENERATED = ['sitemap.xml'];

// Published whenever the tree holds it. The Baseten feed is written by the
// deploy: fresh, carried forward from the live site, or absent when neither
// was possible. icons.json is committed, written by write-icons.mjs from the
// mirror in catalog/icons/; the app reads it as its market map and the BAAM
// page draws each listing's icon from it. It is here, not in KEEP and
// REQUIRED, only until its first copy lands; then it moves to both, as
// registry.json and credits.json are.
export const WHEN_PRESENT = ['provider-catalogs/baseten.json', 'icons.json'];

// Files a deploy must never go without. A list that loses one fails.
export const REQUIRED = [
  ...FIELD_FONTS,
  ...PAGE_FILES,
  'robots.txt', 'llms.txt', 'sitemap.xml', 'registry.json', 'credits.json', 'CNAME',
  'assets/og/biorouter-card.png',
  // Losing one unverifies the site in that search engine's console.
  ...SITE_VERIFICATION_FILES.keys(),
];

// Tracked under landing/, not excluded by a rule below, and still not
// published, each with its reason.
export const NOT_PUBLISHED = {
  'shared.css': 'the previous design; no page loads it, only the video sources do',
  'theme.js': 'the previous design; no page loads it, only the video sources do',
  'app-mockups.css': 'the previous design; no page loads it, only the video sources do',
  'app-mockups.js': 'the previous design; no page loads it, only the video sources do',
};

// ── What is never published ──────────────────────────────────────────────────

export const EXCLUDED_NAMES = ['AGENTS.md', 'CLAUDE.md', 'README.md', 'MIGRATION.md', '.gitignore', '.DS_Store'];
export const EXCLUDED_TOP_FOLDERS = ['scripts', 'catalog', 'docs', 'withdrawn-cards', 'video'];
export const EXCLUDED_PATHS = ['assets/og/og-card.html'];
export const EXCLUDED_EXTENSIONS = ['.md', '.mjs', '.sh'];

/** Why a path relative to landing/ must never be published, or null. */
export function excludedReason(rel) {
  const parts = rel.split('/');
  const name = parts[parts.length - 1];
  if (EXCLUDED_NAMES.includes(name)) return `${name} is never published`;
  if (parts.length > 1 && EXCLUDED_TOP_FOLDERS.includes(parts[0])) return `nothing under ${parts[0]}/ is published`;
  if (parts.includes('node_modules')) return 'nothing under node_modules/ is published';
  if (EXCLUDED_PATHS.includes(rel)) return `${rel} is a working file, not a page`;
  const dot = name.lastIndexOf('.');
  if (dot > 0 && EXCLUDED_EXTENSIONS.includes(name.slice(dot))) return `${name.slice(dot)} files are never published`;
  return null;
}

// ── Reading the tree ─────────────────────────────────────────────────────────

/** Tracked files under landing/, relative to it; a plain walk where git is absent. */
export function trackedFiles(landing = LANDING) {
  try {
    const out = execFileSync('git', ['ls-files', '-z', '--', '.'], { cwd: landing, encoding: 'utf8' });
    return out.split('\0').filter(Boolean).sort();
  } catch {
    return walk(landing);
  }
}

/** Every file under a folder, relative to it. */
export function walk(root, rel = '') {
  const files = [];
  for (const entry of readdirSync(join(root, rel), { withFileTypes: true })) {
    const path = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...walk(root, path));
    else files.push(path);
  }
  return files.sort();
}

// ── References: what a published file loads or links ────────────────────────

const ORIGIN_URL = new RegExp(`${SITE.replace(/[.]/g, '\\.')}/([^"'\\s<>()\\\\]*)`, 'g');
const ATTRIBUTE = /\b(?:src|href|poster)\s*=\s*["']([^"'\\]*)["']/gi;
// A srcset lists candidates, each a URL and an optional width or density.
const SRCSET = /\b(?:srcset|imagesrcset)\s*=\s*["']([^"']*)["']/gi;
const CSS_URL = /url\(\s*["']?([^"')]+)["']?\s*\)/gi;
const CSS_IMPORT = /@import\s+["']([^"']+)["']/gi;
const FETCH = /\bfetch\(\s*["'`]([^"'`]+)["'`]/g;

const textKind = (rel) => {
  if (rel.endsWith('.html')) return 'html';
  if (rel.endsWith('.css')) return 'css';
  if (rel.endsWith('.js')) return 'js';
  if (/\.(txt|xml|json)$/.test(rel)) return 'data';
  return null;
};

/**
 * The local paths a published text file names, each { ref, target } with the
 * target relative to landing/. A page and a script both resolve against the
 * page (every page sits at the root); a stylesheet against its own folder.
 * Links to other sites, data URLs and anything built at run time are skipped.
 */
export function references(rel, text) {
  const kind = textKind(rel);
  if (!kind) return [];
  const found = [];
  const add = (ref, base) => {
    const clean = ref.split('#')[0].split('?')[0].trim();
    if (!clean) return;
    if (/^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(clean)) return;
    if (/[\s${}<>+`]/.test(clean)) return;
    const target = clean.startsWith('/')
      ? posix.normalize(clean.slice(1) || '.')
      : posix.normalize(posix.join(base, clean));
    found.push({ ref, target: target === '.' || target === './' ? '' : target });
  };
  for (const match of text.matchAll(ORIGIN_URL)) add(`/${match[1]}`, '');
  if (kind === 'html' || kind === 'js') {
    for (const match of text.matchAll(ATTRIBUTE)) add(match[1], '');
    for (const match of text.matchAll(SRCSET)) {
      for (const candidate of match[1].split(',')) add(candidate.trim().split(/\s+/)[0], '');
    }
  }
  if (kind === 'js') for (const match of text.matchAll(FETCH)) add(match[1], '');
  // A page's inline styles resolve against the page; a stylesheet's against its own folder.
  if (kind === 'html' || kind === 'css') {
    const base = kind === 'css' ? posix.dirname(rel) : '';
    for (const match of text.matchAll(CSS_URL)) add(match[1], base);
    for (const match of text.matchAll(CSS_IMPORT)) add(match[1], base);
  }
  return found;
}

/** The published file a target names, as GitHub Pages resolves it, or the target itself. */
function resolveTarget(target, published) {
  if (target === '' || target.endsWith('/')) return `${target}index.html`;
  if (published.has(target)) return target;
  if (!posix.extname(target) && published.has(`${target}.html`)) return `${target}.html`;
  return target;
}

// ── The checks ───────────────────────────────────────────────────────────────

/**
 * Problems with the list, as plain sentences. `tracked` is every tracked file
 * under landing/; `stage` also requires the generated files to be present.
 */
export function checkList({
  landing = LANDING,
  tracked = trackedFiles(landing),
  keep = KEEP,
  generated = GENERATED,
  whenPresent = WHEN_PRESENT,
  required = REQUIRED,
  notPublished = NOT_PUBLISHED,
  stage = false,
} = {}) {
  const problems = [];
  const keepSet = new Set(keep);
  const published = new Set([...keep, ...whenPresent]);

  for (const rel of new Set([...keep, ...whenPresent])) {
    const why = excludedReason(rel);
    if (why) problems.push(`${rel} is on the published list, but ${why}`);
  }
  for (const rel of required) {
    if (!keepSet.has(rel)) problems.push(`${rel} must be published, and it is not on the list`);
  }
  for (const rel of keep) {
    if (generated.includes(rel) && !stage) continue;
    if (!existsSync(join(landing, rel))) {
      problems.push(generated.includes(rel)
        ? `${rel} is written by the deploy before this step, and it is missing`
        : `${rel} is on the published list, and landing/${rel} does not exist`);
    }
  }
  for (const rel of Object.keys(notPublished)) {
    if (published.has(rel)) problems.push(`${rel} is both published and listed as not published`);
  }
  for (const rel of tracked) {
    if (published.has(rel) || notPublished[rel] || excludedReason(rel)) continue;
    problems.push(`landing/${rel} is neither published nor excluded: add it to KEEP in build-pages-artifact.mjs, or to NOT_PUBLISHED with its reason`);
  }

  // Everything a published page, stylesheet, script or data file loads or links
  // must be published too, so a file a page needs can never be left behind.
  for (const rel of [...published].sort()) {
    const path = join(landing, rel);
    if (!textKind(rel) || !existsSync(path)) continue;
    const seen = new Set();
    for (const { ref, target } of references(rel, readFileSync(path, 'utf8'))) {
      const file = resolveTarget(target, published);
      if (published.has(file) || seen.has(file)) continue;
      seen.add(file);
      const why = excludedReason(file);
      if (why) problems.push(`${rel} names ${ref}, but ${why}`);
      else if (notPublished[file]) problems.push(`${rel} names ${ref}, which is not published (${notPublished[file]})`);
      else if (existsSync(join(landing, file)) && statSync(join(landing, file)).isFile()) {
        problems.push(`${rel} names ${ref}, and landing/${file} is not on the published list`);
      } else problems.push(`${rel} names ${ref}, which is not a file of the site`);
    }
  }
  return problems;
}

/** Problems with a staged folder: anything extra or excluded in it, or anything missing. */
export function checkArtifact(out, { landing = LANDING, keep = KEEP, whenPresent = WHEN_PRESENT } = {}) {
  const problems = [];
  const allowed = new Set([...keep, ...whenPresent]);
  const staged = walk(out);
  const stagedSet = new Set(staged);
  for (const rel of staged) {
    const why = excludedReason(rel);
    if (why) problems.push(`the artifact holds ${rel}, but ${why}`);
    else if (!allowed.has(rel)) problems.push(`the artifact holds ${rel}, which is not on the published list`);
  }
  for (const rel of keep) {
    if (!stagedSet.has(rel)) problems.push(`the artifact lacks ${rel}`);
  }
  for (const rel of whenPresent) {
    if (existsSync(join(landing, rel)) && !stagedSet.has(rel)) {
      problems.push(`the deploy produced ${rel}, and the artifact lacks it`);
    }
  }
  return problems;
}

/** Copies the list into `out`; returns { files, problems }. Copies nothing when the list fails. */
export function stage(out, options = {}) {
  const { landing = LANDING, keep = KEEP, whenPresent = WHEN_PRESENT } = options;
  const problems = checkList({ ...options, landing, keep, whenPresent, stage: true });
  if (problems.length) return { files: [], problems };
  if (existsSync(out) && readdirSync(out).length) {
    return { files: [], problems: [`${out} is not empty; give the deploy a new folder`] };
  }
  const files = [...keep, ...whenPresent.filter((rel) => existsSync(join(landing, rel)))];
  for (const rel of files) {
    mkdirSync(dirname(join(out, rel)), { recursive: true });
    copyFileSync(join(landing, rel), join(out, rel));
  }
  return { files: files.sort(), problems: checkArtifact(out, { landing, keep, whenPresent }) };
}

// ── Command line ─────────────────────────────────────────────────────────────

function main(argv) {
  const fail = (problems) => {
    for (const problem of problems) console.error(`build-pages-artifact: ${problem}`);
    process.exit(1);
  };
  if (argv.length !== 1 || argv[0] === '--help') {
    console.error('usage: node landing/scripts/build-pages-artifact.mjs --check | <staging-folder>');
    process.exit(2);
  }
  if (argv[0] === '--check') {
    const problems = checkList();
    if (problems.length) fail(problems);
    console.log(`build-pages-artifact: ok, ${KEEP.length} files on the published list (${GENERATED.join(', ')} written by the deploy), ${WHEN_PRESENT.length} when present, ${Object.keys(NOT_PUBLISHED).length} deliberately not published`);
    return;
  }
  const out = resolve(argv[0]);
  const { files, problems } = stage(out);
  if (problems.length) fail(problems);
  for (const rel of files) console.log(`${String(statSync(join(out, rel)).size).padStart(10)}  ${rel}`);
  console.log(`build-pages-artifact: staged ${files.length} files in ${out}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2));
