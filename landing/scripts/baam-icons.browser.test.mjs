// The pictures on the BAAM page's cards, in a real browser.
//
//     node --test landing/scripts/baam-icons.browser.test.mjs
//
// Every skill, extension and workflow carries its own icon.svg (docs/extensions/package-icons.md).
// The page draws that icon (landing/icons.json, built from the mirror in landing/catalog/icons/ by
// write-icons.mjs, which also draws it into baam.html's static tiles) or, for a listing with none, the
// plain mark of its kind (PLAIN_MARKS in write-icons.mjs and baam.js). It never picks a picture by an
// item's id, name, keywords or category, as the page once did (GLYPHS by domain, BIO_GLYPHS by download
// slug, BRAND_GLYPHS by id). This file holds what a visitor sees:
//
//   1. On the published page, in light and dark, every card's tile (the rendered extension shelf, the
//      skill cards and the workflow card) draws exactly the paths icons.json holds for its listing, in
//      that listing's colour, or its kind's plain mark where icons.json holds none.
//   2. On the page as write-icons writes it with an empty mirror (no listing has an icon, and
//      icons.json is empty), every card's tile is its kind's plain mark: one picture for every
//      extension, one for every skill and one for the workflow, whatever their names or categories.
//   3. With icons.json answering 404, each rendered extension card keeps the icon its static card
//      carried, so a missing file never trades a maker's icon for the plain mark.
//
// The expected values are read from the served folder when the file starts, so a catalog or mirror
// change moves the test with it. LANDING_ROOT serves another copy of the site instead of landing/.
// Playwright is resolved out of ui/desktop/node_modules, as the other browser tests here do, and a
// machine where no chromium launches FAILS rather than skips.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createReadStream, cpSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { PLAIN_MARKS, build, pageCards } from './write-icons.mjs';

const SCRIPTS = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(SCRIPTS, '../..');
const ROOT = process.env.LANDING_ROOT ? resolve(process.env.LANDING_ROOT) : resolve(SCRIPTS, '..');
const PLAYWRIGHT = join(REPO, 'ui/desktop/node_modules/playwright/index.mjs');

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
};

function serve() {
  const server = createServer((req, res) => {
    const path = decodeURIComponent((req.url || '/').split('?')[0]);
    const file = join(ROOT, normalize(path).replace(/^(\.\.[/\\])+/, ''));
    if (!file.startsWith(ROOT) || !existsSync(file) || !statSync(file).isFile()) {
      res.writeHead(404).end('not found');
      return;
    }
    res.writeHead(200, { 'content-type': TYPES[extname(file)] || 'application/octet-stream' });
    createReadStream(file).pipe(res);
  });
  return new Promise((ok) => server.listen(0, '127.0.0.1', () => ok(server)));
}

async function launch(chromium) {
  const failures = [];
  for (const opts of [{}, { channel: 'chromium' }, { channel: 'chrome' }]) {
    try {
      return await chromium.launch(opts);
    } catch (err) {
      failures.push(`${JSON.stringify(opts)}: ${String(err).split('\n')[0]}`);
    }
  }
  throw new Error(`no chromium could be launched:\n  ${failures.join('\n  ')}\nInstall one with: cd ui/desktop && npx playwright install chromium`);
}

/** The page as write-icons writes it from an empty mirror: { html, icons }, built in a temporary copy. */
function withoutIcons() {
  const dir = mkdtempSync(join(tmpdir(), 'baam-icons-'));
  try {
    cpSync(join(ROOT, 'registry.json'), join(dir, 'registry.json'));
    cpSync(join(ROOT, 'baam.html'), join(dir, 'baam.html'));
    const out = build({ landing: dir, own: [] });
    assert.deepEqual(out.problems, []);
    return { html: out.html, icons: out.iconsText };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * Installed in the page as window.__bi. A drawing is read as its shapes, each its tag and its
 * attributes but the class, sorted, so markup written as text and markup built from nodes compare.
 */
function installHelpers() {
  const shapes = (svg) =>
    svg
      ? [...svg.children].map((n) =>
          [n.tagName.toLowerCase(), ...[...n.attributes].filter((a) => a.name !== 'class').map((a) => `${a.name}=${a.value}`).sort()].join(' '),
        )
      : null;
  const parse = (markup) => {
    const t = document.createElement('template');
    t.innerHTML = markup;
    return shapes(t.content.querySelector('svg'));
  };
  const keyOf = (card) => {
    const file = (href) => String(href || '').split('?')[0].split('/').pop();
    if (card.classList.contains('ext-card')) {
      const id = (card.dataset.registryId || '').trim() || file(card.querySelector('.brxt-chip')?.getAttribute('href')).replace(/\.brxt$/i, '');
      return { kind: 'extension', key: id ? `extension:${id}` : '' };
    }
    if (card.classList.contains('skill-card')) {
      const id = file(card.querySelector('.skill-dl-btn')?.getAttribute('href')).replace(/\.zip$/i, '');
      return { kind: 'skill', key: id ? `skill:${id}` : '' };
    }
    const name = file(card.querySelector('.skill-dl-btn[download]')?.getAttribute('download'));
    return { kind: 'workflow', key: /\.ya?ml$/i.test(name) ? `workflow:${name.replace(/\.ya?ml$/i, '')}` : '' };
  };
  /** Every card on the page: where it sits, its key, and its tile's drawing and colour. */
  const cards = () =>
    [...document.querySelectorAll('.ext-card, .skill-card, .wf-card')].map((card) => {
      const tile = card.querySelector('.icon-tile');
      return {
        where: card.closest('[id]')?.id ?? '',
        ...keyOf(card),
        drawing: tile ? shapes(tile.querySelector('svg')) : null,
        tiles: card.querySelectorAll('.icon-tile').length,
        colour: tile ? getComputedStyle(tile).getPropertyValue('--pi').trim() : '',
        painted: !!tile && tile.classList.contains('pi'),
      };
    });
  window.__bi = { cards, parse };
}

if (!existsSync(PLAYWRIGHT)) {
  test('playwright is available', () => {
    assert.fail(`${PLAYWRIGHT} is missing: run \`cd ui/desktop && npm ci\`.`);
  });
} else {
  const ICONS = JSON.parse(readFileSync(join(ROOT, 'icons.json'), 'utf8')).icons;
  const REGISTRY = JSON.parse(readFileSync(join(ROOT, 'registry.json'), 'utf8'));
  const STATIC = pageCards(readFileSync(join(ROOT, 'baam.html'), 'utf8'));
  const BARE = withoutIcons();

  const { chromium } = await import(PLAYWRIGHT);
  const server = await serve();
  const BASE = `http://127.0.0.1:${server.address().port}`;
  const browser = await launch(chromium);
  test.after(async () => {
    await browser.close();
    server.close();
  });

  /**
   * A page on baam.html, once the registry has rendered the extension shelf. `routes` answers
   * files itself: { 'baam.html': text, 'icons.json': text or 404 }.
   */
  async function open({ scheme = 'light', routes = {} } = {}) {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: scheme, reducedMotion: 'reduce' });
    // site.js asks the GitHub API for the release number; answer it, so no test needs a network.
    await ctx.route('https://api.github.com/**', (route) =>
      route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ tag_name: 'v9.9.9' }) }),
    );
    for (const [name, body] of Object.entries(routes)) {
      await ctx.route(`${BASE}/${name}*`, (route) =>
        body === 404
          ? route.fulfill({ status: 404, body: 'not found' })
          : route.fulfill({ status: 200, contentType: TYPES[extname(name)], body }),
      );
    }
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', (err) => errors.push(String(err)));
    await page.goto(`${BASE}/baam.html`);
    await page.waitForSelector('#ext-featured .ext-card');
    await page.evaluate(`(${installHelpers.toString()})()`);
    const cards = await page.evaluate(() => window.__bi.cards());
    const plain = await page.evaluate((marks) => Object.fromEntries(Object.entries(marks).map(([k, m]) => [k, window.__bi.parse(m)])), { ...PLAIN_MARKS });
    const staticDrawings = await page.evaluate(
      (tiles) => Object.fromEntries(tiles.map(([key, inner]) => [key, window.__bi.parse(inner)])),
      STATIC.filter((c) => c.kind === 'extension' && c.tile).map((c) => [c.key, c.tile.inner]),
    );
    await ctx.close();
    return { cards, plain, staticDrawings, errors };
  }

  /** The cards of each kind the page must show: every listed extension and skill, and the workflow. */
  function assertEveryListing(cards) {
    const keys = new Set(cards.map((c) => c.key));
    for (const e of REGISTRY.extensions) assert.ok(keys.has(`extension:${e.id}`), `extension:${e.id} has no card`);
    for (const s of REGISTRY.skills) assert.ok(keys.has(`skill:${s.id}`), `skill:${s.id} has no card`);
    assert.ok(cards.some((c) => c.kind === 'workflow' && c.key), 'the page has a workflow card');
    // The rendered extension shelf replaced the static grid.
    assert.ok(cards.filter((c) => c.kind === 'extension').every((c) => c.where !== 'extensions-grid'), 'the extension shelf rendered');
  }

  for (const scheme of ['light', 'dark']) {
    test(`every card draws its listing's own icon, or its kind's plain mark, in ${scheme}`, async () => {
      const { cards, plain, errors } = await open({ scheme });
      assert.deepEqual(errors, []);
      assertEveryListing(cards);
      const wrong = [];
      let own = 0;
      for (const card of cards) {
        assert.equal(card.tiles, 1, `${card.key} has one tile`);
        const icon = card.key && Object.hasOwn(ICONS, card.key) ? ICONS[card.key] : null;
        if (icon) {
          own++;
          const want = icon.marks.map((m) => `path d=${m.d}`);
          if (JSON.stringify(card.drawing) !== JSON.stringify(want)) wrong.push(`${card.key} (${card.where}) does not draw its icons.json entry`);
          else if (!card.painted || card.colour !== icon.color) wrong.push(`${card.key} (${card.where}) is in ${card.colour || 'no colour'}, not ${icon.color}`);
        } else if (JSON.stringify(card.drawing) !== JSON.stringify(plain[card.kind])) {
          wrong.push(`${card.key || card.kind} (${card.where}) has no icon of its own and draws something other than the ${card.kind} plain mark`);
        }
      }
      assert.deepEqual(wrong, []);
      assert.ok(own > 0, 'some listing has an icon of its own');
    });
  }

  test('with no icon in the mirror, every card draws its kind\'s plain mark, whatever its name or category', async () => {
    assert.deepEqual(JSON.parse(BARE.icons).icons, {});
    const { cards, plain, errors } = await open({ routes: { 'baam.html': BARE.html, 'icons.json': BARE.icons } });
    assert.deepEqual(errors, []);
    assertEveryListing(cards);
    // The cards of each kind that draw a picture of their own choosing.
    const chosen = { extension: [], skill: [], workflow: [] };
    for (const card of cards) {
      if (JSON.stringify(card.drawing) !== JSON.stringify(plain[card.kind])) chosen[card.kind].push(card.key || card.kind);
    }
    for (const kind of Object.keys(chosen)) chosen[kind] = [...new Set(chosen[kind])];
    assert.deepEqual(chosen, { extension: [], skill: [], workflow: [] });
    assert.ok(cards.every((c) => !c.painted), 'a plain mark sits in a neutral tile');
  });

  test('with icons.json answering 404, each rendered extension card keeps the icon its static card carried', async () => {
    const { cards, plain, staticDrawings, errors } = await open({ routes: { 'icons.json': 404 } });
    assert.deepEqual(errors, []);
    assertEveryListing(cards);
    const wrong = [];
    for (const card of cards.filter((c) => c.kind === 'extension')) {
      const want = staticDrawings[card.key] ?? plain.extension;
      if (JSON.stringify(card.drawing) !== JSON.stringify(want)) wrong.push(`${card.key} (${card.where})`);
      if (Object.hasOwn(ICONS, card.key) && !card.painted) wrong.push(`${card.key} (${card.where}) lost its colour`);
    }
    assert.deepEqual(wrong, []);
  });
}
