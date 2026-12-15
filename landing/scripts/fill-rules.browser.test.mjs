// Fills before lines, measured in a real browser (owner message 13, R-27).
//
//     node --test landing/scripts/fill-rules.browser.test.mjs
//
// look-rules.test.mjs reads the stylesheets as text. This reads what the page
// PAINTS, because a rule can be written correctly and still lose the cascade,
// and because the animations build most of their boxes from script. It asserts,
// at 1440 and 390 wide:
//   - cards, fields, ordinary buttons and notes rest on the subtle fill with no
//     visible edge, and steps to the strong fill under the pointer;
//   - a chip or field INSIDE a filled box rests on the page ground (a fill never
//     sits on a fill);
//   - the composer cards the animations draw are the one box the fill rule does not
//     reach (owner message 17, R-32): the page ground with the app's resting hairline,
//     and the edge turns coral where the animation shows the box focused;
//   - the art frame has no border and a shadow, the Slack link is a wash with no
//     outline, and no box on any page still draws a visible outline except the
//     floating surfaces, Crew's own recipes and file download controls;
//   - forced colours draw the outlines the fills dropped;
//   - no page scrolls sideways.
//
// The site follows the visitor's system setting, light or dark (owner ruling,
// 2026-12-03), so the fill and composer rules run in both colour schemes, each
// against that scheme's tokens, and a dark page is also held to have no light
// box left in it.
//
// Playwright is resolved out of ui/desktop/node_modules, as the other browser
// tests here do. LANDING_ROOT points the test at another copy of the site, which
// is how it was shown red against the pre-sweep stylesheets.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createReadStream, existsSync, readFileSync, statSync } from 'node:fs';
import { dirname, extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPTS = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(SCRIPTS, '../..');
const ROOT = process.env.LANDING_ROOT ? resolve(process.env.LANDING_ROOT) : resolve(SCRIPTS, '..');
const PLAYWRIGHT = join(REPO, 'ui/desktop/node_modules/playwright/index.mjs');

// The tokens of site.css as the browser computes them, in each colour scheme. HAIRLINE is
// --line-composer: --border-subtle at 60%, the resting hairline of the app's composer card (R-32).
const SCHEMES = {
  light: {
    FILL: 'rgb(244, 244, 242)',
    MUTED: 'rgb(99, 92, 84)',
    FILL_STRONG: 'rgb(234, 234, 230)',
    PAPER: 'rgb(255, 255, 255)',
    CORAL: 'rgb(184, 90, 50)',
    HAIRLINE: 'rgba(228, 228, 224, 0.6)',
  },
  dark: {
    FILL: 'rgb(35, 35, 32)',
    MUTED: 'rgb(176, 168, 146)',
    FILL_STRONG: 'rgb(44, 44, 41)',
    PAPER: 'rgb(27, 27, 25)',
    CORAL: 'rgb(232, 137, 95)',
    HAIRLINE: 'rgba(48, 47, 44, 0.6)',
  },
};
const CLEAR = /^(transparent|rgba\(\d+, \d+, \d+, 0\))$/;

// Every docs page, read from the docs nav (docs/website/shell.html, assembled into docs.html), so a
// page added there is covered with no edit here.
const DOC_PAGES = [...readFileSync(join(ROOT, 'docs.html'), 'utf8').matchAll(/class="docs-nav-item"[^>]*data-page="([a-z0-9-]+)"/g)]
  .map((m) => `docs.html#${m[1]}`);
// The six guide pages (guides.css) and the 404 page, which GitHub Pages serves at any missing address.
const GUIDE_PAGES = ['faq.html', 'local-models.html', 'mcp-client.html', 'browser-access.html', 'knowledge-bases.html', 'r-and-python.html', '404.html'];

// What may still draw a full outline: a floating surface the animations show, the
// schedule's ring marker, Crew's recipes (the app has not converted Crew), and the
// composer cards (R-32: the page ground with a resting hairline). On download.html#ways: the
// Jupyter tile's mention menu, and the desktop app's and browser tile's composer cards.
const OUTLINE_OK = /hub-pick|wall-pop|sk-picker|apps-ask|sch-dot|crew-|apps-go|is-moving|hub-card|wall-card|sk-composer|acc-pick|acc-gui-comp|acs-card|dx-composer/;

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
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
  throw new Error(`no chromium could be launched:\n  ${failures.join('\n  ')}`);
}

if (!existsSync(PLAYWRIGHT)) {
  test('playwright is available', () => {
    assert.fail(`${PLAYWRIGHT} is missing: run \`cd ui/desktop && npm ci\`.`);
  });
} else {
  const { chromium } = await import(PLAYWRIGHT);
  const server = await serve();
  const BASE = `http://127.0.0.1:${server.address().port}`;
  const browser = await launch(chromium);
  test.after(async () => {
    await browser.close();
    server.close();
  });

  /** Open a page with motion reduced (the animations draw their final frame) and every reveal shown. */
  async function open(path, width, extra = {}) {
    const ctx = await browser.newContext({ viewport: { width, height: 900 }, reducedMotion: 'reduce', ...extra });
    const page = await ctx.newPage();
    await page.goto(`${BASE}/${path}`);
    await page.addStyleTag({ content: 'html{scroll-behavior:auto !important}' });
    await page.evaluate(() => document.querySelectorAll('.reveal').forEach((e) => e.classList.add('visible')));
    return { page, close: () => ctx.close() };
  }

  /** The painted styles of the first element matching `selector`. */
  const paint = (page, selector) =>
    page.locator(selector).first().evaluate((e) => {
      const cs = getComputedStyle(e);
      const edge = (s) => ({ w: parseFloat(cs[`border${s}Width`]), c: cs[`border${s}Color`], st: cs[`border${s}Style`] });
      return {
        bg: cs.backgroundColor,
        top: edge('Top'), right: edge('Right'), bottom: edge('Bottom'), left: edge('Left'),
        shadow: cs.boxShadow,
        color: cs.color,
      };
    });
  /**
   * Hovers and focus edges ease over 125 to 175ms, and under load a frame can land late, so one read
   * after a fixed wait could catch a colour mid transition (a flake seen once in twelve runs). This
   * polls the painted value until it is the one wanted, then asserts on a last read, which names the
   * value it saw when the wanted one never came.
   */
  async function landed(page, selector, prop, want, message) {
    await page.waitForFunction(
      ([s, p, w]) => { const e = document.querySelector(s); return !!e && getComputedStyle(e)[p] === w; },
      [selector, prop, want],
      { polling: 50, timeout: 3000 },
    ).catch(() => {});
    const got = await page.locator(selector).first().evaluate((e, p) => getComputedStyle(e)[p], prop);
    assert.equal(got, want, message);
  }
  const quiet = (edge) => edge.w === 0 || edge.st === 'none' || CLEAR.test(edge.c);
  const noEdge = (p, what) => {
    for (const side of ['top', 'right', 'bottom', 'left']) assert.ok(quiet(p[side]), `${what}: a visible ${side} edge ${JSON.stringify(p[side])}`);
  };
  async function fileEdge(page, selector) {
    const ratios = await page.locator(selector).first().evaluate((element) => {
      const cs = getComputedStyle(element);
      const canvas = document.createElement('canvas');
      const ctx = canvas.getContext('2d');
      // Let the browser resolve color-mix and composite the transparent hover wash.
      function luminance(...layers) {
        for (const layer of layers) {
          ctx.fillStyle = layer;
          ctx.fillRect(0, 0, 1, 1);
        }
        const [r, g, b] = Array.from(ctx.getImageData(0, 0, 1, 1).data, value => {
          const c = value / 255;
          return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * r + 0.7152 * g + 0.0722 * b;
      }
      const paper = cs.getPropertyValue('--paper');
      const wash = cs.getPropertyValue('--tl-wash');
      const edge = luminance(paper, cs.borderTopColor);
      return [luminance(paper), luminance(paper, wash)].map(bg =>
        (Math.max(edge, bg) + 0.05) / (Math.min(edge, bg) + 0.05)
      );
    });
    for (const ratio of ratios) assert.ok(ratio >= 3, selector + ' edge against paper and row hover: ' + ratio);
  }

  for (const scheme of ['light', 'dark']) {
  const { FILL, FILL_STRONG, PAPER, CORAL, HAIRLINE, MUTED } = SCHEMES[scheme];
  const idleSend = async (page, selector) => {
    const send = await paint(page, selector);
    assert.match(send.bg, CLEAR, selector + ' rests on the card without a fill');
    assert.equal(send.color, MUTED, selector + ' has a muted idle arrow');
  };
  /** open() in this colour scheme. */
  const at = (path, width, extra = {}) => open(path, width, { colorScheme: scheme, ...extra });
  for (const width of [1440, 390]) {
    test(`the shared parts rest on fills with no outline at ${width}px in ${scheme}`, async () => {
      const { page, close } = await at('baam.html', width);
      await page.waitForSelector('#ext-featured .ext-card');

      const slack = await paint(page, '.header-slack, .nav .slack-link');
      noEdge(slack, 'the Slack link');
      assert.ok(!CLEAR.test(slack.bg), 'the Slack link is a wash');

      const search = await paint(page, '#baam-search');
      assert.equal(search.bg, FILL, 'the BAAM search rests on the fill');
      noEdge(search, 'the BAAM search');
      await page.hover('#baam-search');
      await landed(page, '#baam-search', 'backgroundColor', FILL_STRONG, 'the search steps to the strong fill under the pointer');
      await page.focus('#baam-search');
      await landed(page, '#baam-search', 'borderTopColor', CORAL, 'a focused search draws the coral edge');
      await landed(page, '#baam-search', 'backgroundColor', FILL, 'and a focused field does not change under the pointer');

      const tag = await paint(page, '#ext-featured .tag:not(.private):not(.public):not(.affiliation)');
      assert.match(tag.bg, CLEAR, 'a subject tag is plain text on the row');
      noEdge(tag, 'a tag');

      const dl = await paint(page, '#ext-featured .brxt-chip');
      assert.equal(dl.bg, PAPER, 'a file is on paper inside a visible outline');
      for (const side of ['top', 'right', 'bottom', 'left']) {
        assert.equal(dl[side].w, 1);
        assert.equal(dl[side].st, 'solid');
        assert.equal(dl[side].c, dl.top.c);
      }
      await fileEdge(page, '#ext-featured .brxt-chip');
      if (width > 640) {
        await page.hover('#ext-featured .brxt-chip');
        await landed(page, '#ext-featured .brxt-chip', 'backgroundColor', FILL, 'the file steps to the subtle fill');
        await fileEdge(page, '#ext-featured .brxt-chip');
        assert.notEqual((await paint(page, '#ext-featured .brxt-chip')).top.c, dl.top.c, 'the outline darkens on hover');
        assert.notEqual((await paint(page, '#ext-featured .brxt-chip')).color, CORAL, 'a hover is neutral, never coral');
      }

      const band = await paint(page, '.community');
      assert.equal(band.bg, FILL, 'the Community band is a filled card');
      noEdge(band, 'the Community band');
      await close();
    });

    test(`the docs parts rest on fills with no outline at ${width}px in ${scheme}`, async () => {
      const { page, close } = await at('docs.html#privacy', width);
      await page.waitForSelector('.doc-page.active .note');

      const note = await paint(page, '.doc-page.active .note:not(.warn)');
      assert.equal(note.bg, FILL, 'a note is the fill');
      noEdge(note, 'a note');
      const warn = await paint(page, '.doc-page.active .note.warn');
      assert.ok(!CLEAR.test(warn.bg) && warn.bg !== FILL, 'a warning is a wash of the danger hue');
      noEdge(warn, 'a warning');

      const half = await paint(page, '.doc-page.active .split > div');
      assert.equal(half.bg, FILL, 'a half of the split is the fill');
      noEdge(half, 'the split');
      const node = await paint(page, '.doc-page.active .node');
      assert.equal(node.bg, FILL, 'a diagram box is the fill');
      noEdge(node, 'a diagram box');

      // A chip inside a filled box rests on the page ground.
      const chip = await paint(page, '.doc-page.active .split .privacy.is-private');
      assert.equal(chip.bg, PAPER, 'the private pill inside the split rests on the page ground');

      if (width > 880) {
        const search = await paint(page, '.docs-search input');
        assert.equal(search.bg, FILL, 'the docs search rests on the fill');
        noEdge(search, 'the docs search');
        await page.focus('.docs-search input');
        await landed(page, '.docs-search input', 'borderTopColor', CORAL, 'a focused docs search draws the coral edge');
      }
      await close();
    });

    test(`the index draws windows on fills and its composer cards on the page ground at ${width}px in ${scheme}`, async () => {
      const { page, close } = await at('index.html', width);
      await page.waitForSelector('.art-hub .hub-card');
      const frame = await paint(page, '.art-hub');
      noEdge(frame, 'the art frame');
      assert.notEqual(frame.shadow, 'none', 'the art frame is lifted by a shadow');
      assert.equal((await paint(page, '.art-hub .hub-mark')).bg, FILL, "the mark's tile is the fill");

      // R-32: a composer card is the page ground with the resting hairline on all four
      // sides. The idle Send uses a muted arrow on the card.
      const edgeOf = (p) => ['top', 'right', 'bottom', 'left'].map((s) => `${p[s].w}px ${p[s].st} ${p[s].c}`);
      const hairline = (p, what) => {
        assert.equal(p.bg, PAPER, `${what} is the page ground, not a fill`);
        assert.deepEqual(edgeOf(p), Array(4).fill(`1px solid ${HAIRLINE}`), `${what} draws the resting hairline`);
      };
      hairline(await paint(page, '.art-hub .hub-card'), 'the hub composer card');
      await idleSend(page, '.art-hub .hub-send');

      await page.waitForSelector('.art-skills .sk-composer', { state: 'attached' });
      hairline(await paint(page, '.art-skills .sk-composer'), 'the skills composer card');
      await idleSend(page, '.art-skills .sk-send');

      // The dictation still has the text inserted, so its Send is armed.
      await page.waitForSelector('.art-dictation .dx-composer', { state: 'attached' });
      hairline(await paint(page, '.art-dictation .dx-composer'), 'the dictation composer card');
      assert.equal((await paint(page, '.art-dictation .dx-send')).bg, CORAL);
      const dict = await paint(page, '.art-dictation .dx-dict');
      assert.equal(dict.bg, FILL, "the dictation tile's Dictionary slice is the fill");
      noEdge(dict, "the dictation tile's Dictionary slice");

      await page.waitForSelector('.art-wall .wall-card', { state: 'attached' });
      for (const [i, card] of (await page.locator('.art-wall .wall-card').all()).entries()) {
        const p = await card.evaluate((e) => {
          const cs = getComputedStyle(e);
          const edge = (s) => ({ w: parseFloat(cs[`border${s}Width`]), c: cs[`border${s}Color`], st: cs[`border${s}Style`] });
          return { bg: cs.backgroundColor, top: edge('Top'), right: edge('Right'), bottom: edge('Bottom'), left: edge('Left') };
        });
        hairline(p, `the wall's composer card ${i + 1}`);
      }
      await idleSend(page, '.art-wall .wall-priv .wall-send');
      await idleSend(page, '.art-wall .wall-pub .wall-send');
      const crewSend = await paint(page, '[data-art="crew"] .crew-send');
      assert.equal(crewSend.bg, FILL, 'Crew retains its distinct Send fill');
      assert.equal(crewSend.color, MUTED);
      await close();
    });

    test(`a composer card's edge turns coral where the animation shows it focused, and nothing moves, at ${width}px in ${scheme}`, async () => {
      const { page, close } = await at('index.html', width);
      await page.waitForSelector('.art-hub .hub-card');
      await page.waitForSelector('.art-skills .sk-composer', { state: 'attached' });
      const box = (sel) => page.locator(sel).first().evaluate((e) => {
        const r = e.getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map((n) => Math.round(n * 100) / 100);
      });
      const top = async (sel) => (await paint(page, sel)).top.c;

      // The hub shows the box focused for as long as the prompt types: the caret is on.
      const hubBefore = await box('.art-hub .hub-card');
      assert.equal(await top('.art-hub .hub-card'), HAIRLINE);
      await page.evaluate(() => document.querySelector('.art-hub .hub-caret').classList.add('on'));
      await landed(page, '.art-hub .hub-card', 'borderTopColor', CORAL, 'the hub card takes the focus edge while the prompt types');
      assert.deepEqual(await box('.art-hub .hub-card'), hubBefore, 'the hub card does not move when the edge turns');
      await page.evaluate(() => document.querySelector('.art-hub .hub-caret').classList.remove('on'));
      await landed(page, '.art-hub .hub-card', 'borderTopColor', HAIRLINE, 'the hub card returns to its hairline');

      // The skills tile turns its card's edge while the command is typed.
      const skillsBefore = await box('.art-skills .sk-composer');
      assert.equal(await top('.art-skills .sk-composer'), HAIRLINE);
      await page.evaluate(() => document.querySelector('.art-skills').classList.add('is-edge'));
      await landed(page, '.art-skills .sk-composer', 'borderTopColor', CORAL, 'the skills card takes the focus edge while typing');
      assert.deepEqual(await box('.art-skills .sk-composer'), skillsBefore, 'the skills card does not move when the edge turns');

      // The dictation tile turns its card's edge while the field is focused for recording.
      await page.waitForSelector('.art-dictation .dx-composer', { state: 'attached' });
      const dictationBefore = await box('.art-dictation .dx-composer');
      assert.equal(await top('.art-dictation .dx-composer'), HAIRLINE);
      await page.evaluate(() => document.querySelector('.art-dictation').classList.add('is-edge'));
      await landed(page, '.art-dictation .dx-composer', 'borderTopColor', CORAL, 'the dictation card takes the focus edge while recording');
      assert.deepEqual(await box('.art-dictation .dx-composer'), dictationBefore, 'the dictation card does not move when the edge turns');
      await close();
    });

    test(`the download page's ways-to-use tiles follow the fills and the composer rule at ${width}px in ${scheme}`, async () => {
      const { page, close } = await at('download.html#ways', width);
      await page.waitForSelector('[data-art="access-jupyter"] .ajl', { state: 'attached' });
      for (const name of ['access-gui', 'access-tui', 'access-cli', 'access-serve', 'access-jupyter']) {
        const frame = await paint(page, `[data-art="${name}"]`);
        noEdge(frame, `the ${name} frame`);
        assert.notEqual(frame.shadow, 'none', `the ${name} frame is lifted by a shadow`);
      }
      // The terminal panes are recessed into the frame: the subtle fill, no outline.
      for (const pane of ['[data-art="access-tui"] .acc-tui-pane', '[data-art="access-cli"] .acli-pane', '[data-art="access-serve"] .acs-term']) {
        const p = await paint(page, pane);
        assert.equal(p.bg, FILL, `${pane} rests on the fill`);
        noEdge(p, pane);
      }
      // A box inside a filled box steps back to the page ground.
      const tuiBox = await paint(page, '[data-art="access-tui"] .acc-tui-box');
      assert.equal(tuiBox.bg, PAPER, "the terminal chat's input box rests on the page ground inside its pane");
      noEdge(tuiBox, "the terminal chat's input box at rest");
      const card = await paint(page, '[data-art="access-gui"] .acc-gui-card');
      assert.equal(card.bg, FILL, 'the artifact card rests on the fill');
      noEdge(card, 'the artifact card');
      assert.equal((await paint(page, '[data-art="access-gui"] .acc-gui-card-tile')).bg, PAPER, "the card's kind tile rests on the page ground");
      const field = await paint(page, '[data-art="access-jupyter"] .ajl-field');
      assert.equal(field.bg, FILL, "Jupyter AI's message box is a field on the fill");
      noEdge(field, "Jupyter AI's message box at rest");
      assert.equal((await paint(page, '[data-art="access-jupyter"] .ajl-files')).bg, FILL, 'the file browser is a recessed strip');

      // R-32: both composer cards are the page ground with the resting hairline, the idle Send
      // has no fill, and the edge turns coral while the question is typed, in place.
      const edgeOf = (p) => ['top', 'right', 'bottom', 'left'].map((s) => `${p[s].w}px ${p[s].st} ${p[s].c}`);
      const box = (sel) => page.locator(sel).first().evaluate((e) => {
        const r = e.getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map((n) => Math.round(n * 100) / 100);
      });
      for (const [tile, cardSel, sendSel, focus] of [
        ['access-gui', '.acc-gui-comp', '.acc-gui-send', ['.acc-gui', 'is-focus']],
        ['access-serve', '.acs-card', '.acs-send', ['.acs', 'is-edge']],
      ]) {
        const sel = `[data-art="${tile}"] ${cardSel}`;
        const rest = await paint(page, sel);
        assert.equal(rest.bg, PAPER, `the ${tile} composer card is the page ground, not a fill`);
        assert.deepEqual(edgeOf(rest), Array(4).fill(`1px solid ${HAIRLINE}`), `the ${tile} composer card draws the resting hairline`);
        await idleSend(page, `[data-art="${tile}"] ${sendSel}`);
        const before = await box(sel);
        await page.evaluate(([s, c]) => document.querySelector(s).classList.add(c), [`[data-art="${tile}"] ${focus[0]}`, focus[1]]);
        await landed(page, sel, 'borderTopColor', CORAL, `the ${tile} card takes the focus edge while typing`);
        assert.deepEqual(await box(sel), before, `the ${tile} card does not move when the edge turns`);
        await page.evaluate(([s, c]) => document.querySelector(s).classList.remove(c), [`[data-art="${tile}"] ${focus[0]}`, focus[1]]);
        await landed(page, sel, 'borderTopColor', HAIRLINE, `the ${tile} card returns to its hairline`);
      }
      await close();
    });

    // The colour scheme moves no box, so the page width is measured once. Every docs page in the
    // nav is measured (decisions and orchestration among them), not only the privacy page.
    if (scheme === 'light') test(`no page scrolls sideways at ${width}px`, async () => {
      for (const path of ['index.html', 'download.html', 'about.html', 'baam.html', ...GUIDE_PAGES, ...DOC_PAGES]) {
        const { page, close } = await at(path, width);
        const [sw, iw] = await page.evaluate(() => [document.documentElement.scrollWidth, window.innerWidth]);
        assert.ok(sw <= iw, `${path}: scrollWidth ${sw} > ${iw}`);
        await close();
      }
    });
  }
  }

  // A dark page keeps no light box: a hard coded white, a light window or a white chip would show as
  // a lamp on the dark ground. The ink button, its matching detected download and the skip link use
  // light ink as their ground in dark mode. The scan skips anything smaller than a 16px square
  // (status dots and the cursor). Every
  // animation draws its final frame here, since motion is reduced. This reads background-color only:
  // a literal text colour or SVG fill is caught where it is written, by look-rules.test.mjs.
  const LIGHT_OK = /btn-dark|^a\.skip /;
  test('no box on a dark page paints a light ground', async () => {
    assert.ok(DOC_PAGES.length >= 10, `the docs nav lists ${DOC_PAGES.length} pages`);
    const pages = ['index.html', 'download.html', 'about.html', 'baam.html', ...GUIDE_PAGES, ...DOC_PAGES];
    const lit = new Map();
    for (const path of pages) {
      const { page, close } = await open(path, 1440, { colorScheme: 'dark' });
      await page.waitForTimeout(250);
      const hits = await page.evaluate(() => {
        const lin = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
        const out = [];
        // Only a detected platform repeats the primary action in the table. An
        // unknown platform or Mac architecture has no solid download row.
        const detected = location.pathname === '/download.html'
          ? document.querySelector('.dl-table tr.is-detected[data-row] .c-file > a.dl-link.tl-dl.tl-dl--solid[href]')
          : null;
        if (detected) {
          const cs = getComputedStyle(detected);
          if (document.querySelectorAll('.dl-table .tl-dl--solid').length !== 1 ||
              !/\.(dmg|exe|deb|rpm|zip)$/i.test(detected.pathname) ||
              detected.href !== document.querySelector('#get-primary:not([hidden])')?.href ||
              cs.backgroundColor !== 'rgb(244, 240, 230)' || cs.color !== 'rgb(22, 18, 12)') {
            out.push(`unexpected detected download: ${detected.href} ${cs.backgroundColor} / ${cs.color}`);
          }
        }
        for (const e of document.querySelectorAll('body *')) {
          if (e === detected) continue;
          const cs = getComputedStyle(e);
          if (cs.display === 'none' || cs.visibility === 'hidden') continue;
          const r = e.getBoundingClientRect();
          if (r.width < 16 || r.height < 16) continue;
          const m = cs.backgroundColor.match(/^rgba?\((\d+), (\d+), (\d+)(?:, ([\d.]+))?\)$/);
          if (!m || (m[4] !== undefined && +m[4] < 0.5)) continue;
          const L = 0.2126 * lin(+m[1]) + 0.7152 * lin(+m[2]) + 0.0722 * lin(+m[3]);
          if (L > 0.5) {
            const cls = String(e.className && e.className.baseVal !== undefined ? e.className.baseVal : e.className);
            out.push(`${e.tagName.toLowerCase()}.${cls.split(' ').join('.')} ${cs.backgroundColor}`);
          }
        }
        return out;
      });
      for (const h of hits) if (!LIGHT_OK.test(h) && !lit.has(h)) lit.set(h, path);
      await close();
    }
    assert.deepEqual([...lit].map(([h, p]) => `${h} @ ${p}`), []);
  });

  test('only file actions and the documented surfaces draw outlines', async () => {
    const pages = ['index.html', 'download.html', 'about.html', 'baam.html', ...GUIDE_PAGES, ...DOC_PAGES];
    const outlined = new Map();
    for (const path of pages) {
      const { page, close } = await open(path, 1440);
      await page.waitForTimeout(250);
      const hits = await page.evaluate(() => {
        const out = [];
        const visible = (c) => c && !/^(transparent|rgba\(\d+, \d+, \d+, 0\))$/.test(c);
        for (const e of document.querySelectorAll('body *')) {
          const cs = getComputedStyle(e);
          if (cs.display === 'none') continue;
          const r = e.getBoundingClientRect();
          if (!r.width || !r.height) continue;
          const sides = ['Top', 'Right', 'Bottom', 'Left'].filter(
            (s) => parseFloat(cs[`border${s}Width`]) > 0 && cs[`border${s}Style`] !== 'none' && visible(cs[`border${s}Color`])
          );
          const ring = /inset 0px 0px 0px 1px/.test(cs.boxShadow);
          if (sides.length >= 3 || ring) {
            if (!ring && e.matches('a.tl-dl[href]') &&
                /\.(dmg|exe|deb|rpm|zip|brxt|yaml)$/i.test(e.pathname)) continue;
            const cls = String(e.className && e.className.baseVal !== undefined ? e.className.baseVal : e.className);
            out.push(`${e.tagName.toLowerCase()}.${cls.split(' ').join('.')}`);
          }
        }
        return out;
      });
      for (const h of hits) if (!OUTLINE_OK.test(h) && !outlined.has(h)) outlined.set(h, path);
      await close();
    }
    assert.deepEqual([...outlined].map(([h, p]) => `${h} @ ${p}`), []);
  });

  test('forced colours draw the outlines the fills dropped', async () => {
    const { page, close } = await open('docs.html#privacy', 1440, { forcedColors: 'active' });
    await page.waitForSelector('.doc-page.active .note');
    for (const selector of ['.doc-page.active .note', '.doc-page.active .node', '.doc-page.active .split > div', '.community']) {
      const p = await paint(page, selector);
      for (const side of ['top', 'right', 'bottom', 'left']) assert.ok(p[side].w >= 1, `${selector}: no ${side} edge in forced colours`);
    }
    await close();
    const idx = await open('index.html', 1440, { forcedColors: 'active' });
    assert.ok((await paint(idx.page, '.art-hub')).top.w >= 1, 'the art frame keeps an edge in forced colours');
    await idx.close();
  });

  test('forced colours paint an icon\'s accents in the colour of its lines', async () => {
    const { page, close } = await open('baam.html', 1440, { forcedColors: 'active' });
    await page.waitForSelector('.icon-tile.pi .pi-f1');
    const marks = await page.evaluate(() => [...document.querySelectorAll('.icon-tile.pi :is(.pi-f1, .pi-f2)')].map((mark) => {
      const s = getComputedStyle(mark);
      return s.fill === s.color;
    }));
    assert.ok(marks.length > 0, 'the page has an icon with an accent');
    assert.ok(marks.every(Boolean), `${marks.filter((same) => !same).length} of ${marks.length} accents keep their own colour`);
    await close();
  });
}
