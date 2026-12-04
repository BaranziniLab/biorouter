// Offline checks on what search engines, link previews and AI crawlers read
// from the published site. Run from the repository root:
//
//   node landing/scripts/check-seo.mjs              check landing/
//   node landing/scripts/check-seo.mjs --root <dir> check another landing folder (tests)
//
// Exits 1 with one line per problem. The rules:
//   - every landing/*.html is in seo-pages.mjs, and every page there exists;
//     the one exception is a search engine's site verification file, named
//     exactly in SITE_VERIFICATION_FILES, which must exist and hold the one line
//     the search engine gave, unchanged;
//   - every SEO block is what build-seo.mjs writes (it reuses that renderer);
//   - an indexed page has exactly one title, description and canonical; the
//     canonical is an absolute https://biorouter.ucsf.edu URL and names the page
//     itself; titles and descriptions are unique, within their length bounds,
//     and the title names Biorouter; nothing indexed says noindex;
//   - og:url is the canonical, og:image is absolute and its file exists at the
//     size the tags give and under OG_IMAGE.maxBytes;
//   - every JSON-LD script parses, has @context https://schema.org, and uses
//     none of FAQPage, HowTo, SearchAction, AggregateRating, Review,
//     aggregateRating, review or softwareVersion (retired rich results, or
//     claims the page does not show, or a version nothing rewrites on release);
//   - every bare {"@id": ...} reference names a node defined (with an @type) in
//     the same script, except a breadcrumb item, which may name a page by URL;
//   - a BreadcrumbList counts its positions 1..n and every item is an absolute
//     URL of a page that exists; an Organization logo is a PNG of 112 px or more;
//   - a redirect page's canonical is its meta refresh target; the 404 page says
//     noindex, has no canonical, and every href and src in it is root-absolute
//     (GitHub Pages serves it at any missing address, at any depth);
//   - robots.txt names the sitemap and does not disallow / for every agent;
//   - llms.txt exists and links to no page of this site that is missing;
//   - no file under landing/ names the internal usage dashboard.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DEFAULT_ROOT, staleBlocks } from './build-seo.mjs';
import { fileOfUrl, OG_IMAGE, PAGES, SITE, urlOfFile } from './seo-pages.mjs';

export const TITLE_MIN = 10;
export const TITLE_MAX = 65;
export const DESCRIPTION_MIN = 110;
export const DESCRIPTION_MAX = 160;
export const SITEMAP_LINE = `Sitemap: ${SITE}/sitemap.xml`;
const BANNED_TYPES = ['FAQPage', 'HowTo', 'SearchAction', 'AggregateRating', 'Review'];
const BANNED_KEYS = ['aggregateRating', 'review', 'softwareVersion'];
// Site verification files: the search engine names the file and fixes its one
// line, so it is not a page and carries no SEO block. Exact names only, never a
// pattern. Keep each file after verification, or the verification lapses.
// google4be095823cb5a1f9.html: Google Search Console, https://biorouter.ucsf.edu/
// (URL-prefix property, added 2026-12-04).
export const SITE_VERIFICATION_FILES = new Map([
  ['google4be095823cb5a1f9.html', 'google-site-verification: google4be095823cb5a1f9.html'],
]);
// Spelled in two pieces so this file does not trip its own rule.
const DASHBOARD = 'biorouter-usage-' + 'dashboard';

const decode = (s) =>
  s
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&nbsp;/g, ' ')
    .replace(/&amp;/g, '&');

/** Attributes of one start tag, lowercased names, decoded values. */
function attributes(tag) {
  const out = {};
  const re = /([a-zA-Z_:][-a-zA-Z0-9_:.]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
  const body = tag.replace(/^<\s*[a-zA-Z0-9]+/, '').replace(/\/?>$/, '');
  let m;
  while ((m = re.exec(body))) out[m[1].toLowerCase()] = decode(m[2] ?? m[3] ?? m[4] ?? '');
  return out;
}

/** What a page's <head> declares. */
export function readHead(html) {
  const open = html.search(/<head(\s[^>]*)?>/i);
  const close = html.search(/<\/head>/i);
  const head = open === -1 || close === -1 ? '' : html.slice(open, close);
  const titles = [...head.matchAll(/<title[^>]*>([\s\S]*?)<\/title>/gi)].map((m) => decode(m[1].trim()));
  const metas = [...head.matchAll(/<meta\b[^>]*>/gi)].map((m) => attributes(m[0]));
  const links = [...head.matchAll(/<link\b[^>]*>/gi)].map((m) => attributes(m[0]));
  const jsonld = [...head.matchAll(/<script\b[^>]*type\s*=\s*["']application\/ld\+json["'][^>]*>([\s\S]*?)<\/script>/gi)].map(
    (m) => m[1]
  );
  const named = (name) => metas.filter((m) => (m.name ?? '').toLowerCase() === name).map((m) => m.content ?? '');
  const property = (name) => metas.filter((m) => (m.property ?? '').toLowerCase() === name).map((m) => m.content ?? '');
  return {
    titles,
    descriptions: named('description'),
    robots: named('robots'),
    canonicals: links.filter((l) => (l.rel ?? '').toLowerCase().split(/\s+/).includes('canonical')).map((l) => l.href ?? ''),
    refresh: metas.filter((m) => (m['http-equiv'] ?? '').toLowerCase() === 'refresh').map((m) => m.content ?? ''),
    property,
    named,
    jsonld,
  };
}

/** Every object in a JSON-LD document, nested ones and @graph members included. */
function nodes(value, out = []) {
  if (Array.isArray(value)) value.forEach((v) => nodes(v, out));
  else if (value && typeof value === 'object') {
    out.push(value);
    Object.values(value).forEach((v) => nodes(v, out));
  }
  return out;
}

const typesOf = (node) => [node['@type']].flat().filter((t) => typeof t === 'string');

/** Width and height from a PNG's IHDR chunk, or null. */
function pngSize(path) {
  try {
    const b = readFileSync(path);
    if (b.length < 24 || b.subarray(0, 8).toString('hex') !== '89504e470d0a1a0a') return null;
    return { width: b.readUInt32BE(16), height: b.readUInt32BE(20) };
  } catch {
    return null;
  }
}

/** Every file under `dir`, skipping .git and node_modules. */
function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    if (name === '.git' || name === 'node_modules') continue;
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path, out);
    else out.push(path);
  }
  return out;
}

/** The URL a meta refresh sends a page at `pageUrl` to, or null. */
function refreshTarget(content, pageUrl) {
  const m = /url\s*=\s*['"]?([^'"\s;]+)/i.exec(content);
  if (!m) return null;
  try {
    return new URL(m[1], pageUrl).href;
  } catch {
    return null;
  }
}

/**
 * Every href and src value in `html` that a browser would resolve against the
 * page's own address: not root-absolute (`/`), not a fragment, no scheme.
 */
export function relativeReferences(html) {
  const out = [];
  for (const m of html.matchAll(/\s(href|src)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))/gi)) {
    const value = decode(m[2] ?? m[3] ?? m[4] ?? '').trim();
    if (value.startsWith('/') || value.startsWith('#') || /^[a-z][a-z0-9+.-]*:/i.test(value)) continue;
    out.push(`${m[1].toLowerCase()}="${value}"`);
  }
  return out;
}

/** A site URL in its canonical spelling (`/index.html` is `/`); anything else as given. */
const normalise = (url) => {
  const file = fileOfUrl(url);
  return file ? urlOfFile(file) + (url.includes('#') ? url.slice(url.indexOf('#')) : '') : url;
};

/**
 * Every problem in the landing folder at `root`, as { file, message, missing }.
 * `missing` names the manifest page a problem comes from when that page does
 * not exist, so a caller can tell "a page is not written yet" from the rest.
 */
export function checkSeo(root = DEFAULT_ROOT, pages = PAGES) {
  const problems = [];
  const add = (file, message, missing) => problems.push({ file, message, ...(missing ? { missing } : {}) });
  const exists = (file) => existsSync(join(root, file));
  const manifestFiles = new Set(pages.map((p) => p.file));

  // The manifest and the folder agree.
  for (const name of readdirSync(root).filter((n) => n.endsWith('.html')).sort()) {
    if (!manifestFiles.has(name) && !SITE_VERIFICATION_FILES.has(name)) add(name, 'is not in landing/scripts/seo-pages.mjs');
  }
  for (const [name, line] of SITE_VERIFICATION_FILES) {
    if (!exists(name)) add(name, 'is a site verification file and is missing (the verification lapses without it)');
    else if (readFileSync(join(root, name), 'utf8').replace(/\r?\n$/, '') !== line) add(name, `is a site verification file and no longer holds exactly ${JSON.stringify(line)}`);
  }
  const missingPages = new Set(pages.filter((p) => !exists(p.file)).map((p) => p.file));
  for (const file of missingPages) add(file, 'is in seo-pages.mjs but the page does not exist', file);

  // The blocks are what build-seo.mjs writes.
  for (const p of staleBlocks(root, pages)) {
    if (p.missing && missingPages.has(p.missing)) continue; // reported above
    add(p.file, `${p.message} (run node landing/scripts/build-seo.mjs)`, p.missing);
  }

  const seenTitles = new Map();
  const seenDescriptions = new Map();
  const weighedImages = new Set();
  for (const page of pages) {
    if (missingPages.has(page.file)) continue;
    const head = readHead(readFileSync(join(root, page.file), 'utf8'));
    const f = page.file;

    if (page.kind === 'page' || page.kind === 'noindex') {
      if (head.titles.length !== 1) add(f, `has ${head.titles.length} <title> elements, not 1`);
      if (head.descriptions.length !== 1) add(f, `has ${head.descriptions.length} meta descriptions, not 1`);
      const [title = '', description = ''] = [head.titles[0], head.descriptions[0]];
      if (title && !title.includes('Biorouter')) add(f, `its title does not name Biorouter: ${JSON.stringify(title)}`);
      if (title) {
        if (seenTitles.has(title)) add(f, `has the same title as ${seenTitles.get(title)}: ${JSON.stringify(title)}`);
        else seenTitles.set(title, f);
      }
      if (description) {
        if (seenDescriptions.has(description)) add(f, `has the same description as ${seenDescriptions.get(description)}`);
        else seenDescriptions.set(description, f);
      }
      if (page.kind === 'page') {
        if (title && (title.length < TITLE_MIN || title.length > TITLE_MAX)) {
          add(f, `its title is ${title.length} characters, outside ${TITLE_MIN} to ${TITLE_MAX}`);
        }
        if (description && (description.length < DESCRIPTION_MIN || description.length > DESCRIPTION_MAX)) {
          add(f, `its description is ${description.length} characters, outside ${DESCRIPTION_MIN} to ${DESCRIPTION_MAX}`);
        }
      }
    }

    if (page.kind === 'page') {
      const self = urlOfFile(f);
      if (head.canonicals.length !== 1) add(f, `has ${head.canonicals.length} canonical links, not 1`);
      const canonical = head.canonicals[0];
      if (canonical !== undefined) {
        if (!canonical.startsWith(`${SITE}/`)) add(f, `its canonical is not an absolute ${SITE} URL: ${canonical}`);
        else if (canonical !== self) add(f, `its canonical ${canonical} does not name the page itself (${self})`);
      }
      if (head.robots.some((r) => /noindex/i.test(r))) add(f, 'is indexed but its meta robots says noindex');

      const ogUrl = head.property('og:url');
      if (ogUrl.length !== 1 || ogUrl[0] !== canonical) add(f, `og:url ${JSON.stringify(ogUrl)} is not its canonical ${canonical}`);
      const ogImage = head.property('og:image');
      if (ogImage.length !== 1) add(f, `has ${ogImage.length} og:image tags, not 1`);
      for (const image of ogImage) {
        const file = fileOfUrl(image);
        if (!file) add(f, `og:image is not an absolute ${SITE} URL: ${image}`);
        else if (!exists(file)) add(f, `og:image ${image} names a file that does not exist`);
        else {
          const size = pngSize(join(root, file));
          const want = { width: Number(head.property('og:image:width')[0]), height: Number(head.property('og:image:height')[0]) };
          if (size && (size.width !== want.width || size.height !== want.height)) {
            add(f, `og:image is ${size.width} x ${size.height}, the tags say ${want.width} x ${want.height}`);
          }
          if (!weighedImages.has(file)) {
            weighedImages.add(file);
            const bytes = statSync(join(root, file)).size;
            if (bytes > OG_IMAGE.maxBytes) add(file, `is ${bytes} bytes, over the ${OG_IMAGE.maxBytes} byte og:image budget`);
          }
        }
      }
      for (const image of head.named('twitter:image')) {
        if (!fileOfUrl(image)) add(f, `twitter:image is not an absolute ${SITE} URL: ${image}`);
      }
    }

    if (page.kind === 'redirect') {
      if (head.refresh.length !== 1) add(f, `has ${head.refresh.length} meta refresh tags, not 1`);
      if (head.canonicals.length !== 1) add(f, `has ${head.canonicals.length} canonical links, not 1`);
      const target = head.refresh[0] && refreshTarget(head.refresh[0], urlOfFile(f));
      if (target && head.canonicals.length === 1 && normalise(head.canonicals[0]) !== normalise(target)) {
        add(f, `its canonical ${head.canonicals[0]} is not its refresh target ${normalise(target)}`);
      }
    }

    if (page.kind === 'noindex') {
      if (!head.robots.some((r) => /noindex/i.test(r))) add(f, 'is not indexed but has no meta robots noindex');
      if (head.canonicals.length) add(f, 'is not indexed but has a canonical link');
    }

    // GitHub Pages serves 404.html at any missing address, so a relative link
    // or asset in it breaks one folder down.
    if (f === '404.html') {
      for (const ref of relativeReferences(readFileSync(join(root, f), 'utf8'))) {
        add(f, `${ref} is relative; this page is served at any depth, so it must start with /`);
      }
    }

    head.jsonld.forEach((text, i) => checkJsonLd(text, `JSON-LD ${i + 1}`, (m) => add(f, m), root));
  }

  // robots.txt
  const robotsPath = join(root, 'robots.txt');
  if (!existsSync(robotsPath)) add('robots.txt', 'does not exist');
  else {
    const lines = readFileSync(robotsPath, 'utf8').split(/\r?\n/).map((l) => l.replace(/#.*$/, '').trim());
    if (!lines.includes(SITEMAP_LINE)) add('robots.txt', `has no "${SITEMAP_LINE}" line`);
    let agents = [];
    let inRules = false;
    for (const line of lines) {
      const m = /^([a-z-]+)\s*:\s*(.*)$/i.exec(line);
      if (!m) continue;
      const [key, value] = [m[1].toLowerCase(), m[2].trim()];
      if (key === 'user-agent') {
        if (inRules) agents = [];
        inRules = false;
        agents.push(value);
      } else if (key === 'allow' || key === 'disallow') {
        inRules = true;
        if (key === 'disallow' && value === '/' && agents.includes('*')) add('robots.txt', 'disallows / for User-agent: *');
      }
    }
  }

  // llms.txt
  const llmsPath = join(root, 'llms.txt');
  if (!existsSync(llmsPath)) add('llms.txt', 'does not exist');
  else {
    const llms = readFileSync(llmsPath, 'utf8');
    if (!llms.startsWith('# Biorouter\n')) add('llms.txt', 'does not open with "# Biorouter"');
    if (!/^> \S/m.test(llms)) add('llms.txt', 'has no blockquote summary');
    const docsHtml = exists('docs.html') ? readFileSync(join(root, 'docs.html'), 'utf8') : '';
    for (const [, href] of llms.matchAll(/\]\(([^)\s]+)\)/g)) {
      const url = /^[a-z]+:/i.test(href) ? href : new URL(href, `${SITE}/`).href;
      const file = fileOfUrl(url);
      if (!file) continue;
      if (!exists(file)) {
        add('llms.txt', `links to ${url}, and ${file} does not exist`, manifestFiles.has(file) ? file : undefined);
        continue;
      }
      const hash = url.includes('#') ? url.slice(url.indexOf('#') + 1) : '';
      if (file === 'docs.html' && hash && !docsHtml.includes(`id="doc-${hash}"`) && !docsHtml.includes(`id="${hash}"`)) {
        add('llms.txt', `links to ${url}, and docs.html has no page doc-${hash}`);
      }
    }
  }

  // The internal usage dashboard is never linked or named from the site.
  for (const path of walk(root)) {
    if (readFileSync(path).includes(DASHBOARD)) add(path.slice(root.length + 1), `names ${DASHBOARD}`);
  }

  return problems;
}

/** The JSON-LD rules, for one script's text. */
function checkJsonLd(text, label, report, root) {
  let data;
  try {
    data = JSON.parse(text);
  } catch (e) {
    report(`${label} does not parse: ${e.message}`);
    return;
  }
  const docs = Array.isArray(data) ? data : [data];
  for (const doc of docs) {
    if (!doc || doc['@context'] !== 'https://schema.org') report(`${label} has no @context https://schema.org`);
  }
  const all = nodes(data);
  for (const node of all) {
    for (const type of typesOf(node)) if (BANNED_TYPES.includes(type)) report(`${label} uses @type ${type}`);
    for (const key of Object.keys(node)) if (BANNED_KEYS.includes(key)) report(`${label} uses ${key}`);
  }
  // A bare {"@id": ...} is a reference: it must name a node this script
  // defines, or a crawler reads it as a node with no type and no properties. A
  // breadcrumb item is the exception; it may name a page by its URL.
  const defined = new Set(all.filter((n) => typesOf(n).length && typeof n['@id'] === 'string').map((n) => n['@id']));
  const pageLinks = new Set(all.filter((n) => typesOf(n).includes('ListItem')).map((n) => n.item));
  const dangling = new Set();
  for (const node of all) {
    const keys = Object.keys(node);
    if (keys.length === 1 && keys[0] === '@id' && !pageLinks.has(node) && !defined.has(node['@id'])) dangling.add(node['@id']);
  }
  for (const id of dangling) report(`${label}: the reference {"@id": ${JSON.stringify(id)}} names no node defined in it`);

  for (const list of all.filter((n) => typesOf(n).includes('BreadcrumbList'))) {
    const items = Array.isArray(list.itemListElement) ? list.itemListElement : [];
    if (items.length < 2) report(`${label}: a BreadcrumbList needs at least 2 items, it has ${items.length}`);
    items.forEach((item, i) => {
      if (item?.position !== i + 1) report(`${label}: breadcrumb item ${i + 1} has position ${JSON.stringify(item?.position)}`);
      const url = typeof item?.item === 'string' ? item.item : item?.item?.['@id'];
      const file = typeof url === 'string' ? fileOfUrl(url) : null;
      if (!file) report(`${label}: breadcrumb item ${i + 1} is not an absolute ${SITE} URL: ${JSON.stringify(url)}`);
      else if (!existsSync(join(root, file))) report(`${label}: breadcrumb item ${i + 1} names ${file}, which does not exist`);
    });
  }
  for (const org of all.filter((n) => typesOf(n).includes('Organization') && n.logo)) {
    const url = typeof org.logo === 'string' ? org.logo : org.logo.url;
    const file = typeof url === 'string' ? fileOfUrl(url) : null;
    const size = file && pngSize(join(root, file));
    if (!size) report(`${label}: the Organization logo ${JSON.stringify(url)} is not a PNG on this site`);
    else if (size.width < 112 || size.height < 112) report(`${label}: the Organization logo is ${size.width} x ${size.height}, under 112 x 112`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const argv = process.argv.slice(2);
  const i = argv.indexOf('--root');
  const root = resolve(i === -1 ? DEFAULT_ROOT : argv[i + 1]);
  const problems = checkSeo(root);
  if (problems.length) {
    for (const p of problems) console.error(`${p.file}: ${p.message}`);
    console.error(`${problems.length} SEO problem${problems.length === 1 ? '' : 's'}.`);
    process.exitCode = 1;
  } else {
    console.log(`All ${PAGES.length} pages, robots.txt and llms.txt pass the SEO checks.`);
  }
}
