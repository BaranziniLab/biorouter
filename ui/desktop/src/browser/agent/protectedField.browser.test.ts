// @vitest-environment node
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import cases from '../../../../../crates/biorouter-mcp/src/protected_fields/cases.json';
import { PROTECTED_FIELD_WORLD, type ProtectedField } from './protectedField';

/**
 * The decision table of `protectedField.test.ts`, asked in Chromium of the string main really
 * sends, where layout, `-webkit-text-security`, shadow roots and frames exist.
 */

async function launchChromium(): Promise<Browser | null> {
  // The runners carry Google Chrome; on a person's machine that is their own browser.
  const channels = [
    {},
    { channel: 'chromium' },
    ...(process.env.CI ? [{ channel: 'chrome' }] : []),
  ];
  for (const options of channels) {
    try {
      return await chromium.launch(options);
    } catch {
      // The next one.
    }
  }
  return null;
}

let browser: Browser | null = null;
let page: Page;
beforeAll(async () => {
  browser = await launchChromium();
  if (!browser && process.env.CI) throw new Error('No Chromium found for the field rule tests.');
  if (!browser) console.warn('protectedField.browser.test.ts: no Chromium, skipped.');
  else page = await browser.newPage();
}, 60_000);
afterAll(async () => browser?.close());

/** Each case is a document of its own, so nothing is remembered from the last one. */
const show = (html: string) =>
  page.goto(`data:text/html;charset=utf-8,${encodeURIComponent(`<!doctype html>${html}`)}`);
const check = (selector = '[data-t]') =>
  page.evaluate(
    `${PROTECTED_FIELD_WORLD}.check(document.querySelector(${JSON.stringify(selector)}))`
  ) as Promise<ProtectedField | null>;

describe('the rule in Chromium', () => {
  it.each(cases.page.ordinary)('is ordinary: $name', async ({ html }) => {
    if (!browser) return;
    await show(html);
    expect(await check()).toBeNull();
  });

  it.each(cases.page.protected)('is protected: $name', async ({ html, kind }) => {
    if (!browser) return;
    await show(html);
    expect((await check())?.kind).toBe(kind);
  });

  it('finds fields in open shadow roots, and judges one it is handed from a closed root', async () => {
    if (!browser) return;
    await show('<div id="open"></div><div id="shut"></div>');
    const found = await page.evaluate(`(() => {
      const world = ${PROTECTED_FIELD_WORLD};
      const fill = (host, mode) => {
        const root = document.getElementById(host).attachShadow({ mode });
        root.innerHTML = '<label>Grade <input id="g"></label><input id="p" type="password">';
        return root;
      };
      const open = fill('open', 'open');
      const shut = fill('shut', 'closed');
      const answers = {
        scanned: world.scan().elements.map((el) => el.id),
        shut: world.check(shut.getElementById('p')),
        ordinary: world.check(shut.getElementById('g')),
      };
      // Asked about once, the closed root is watched from then on.
      shut.getElementById('p').type = 'text';
      open.getElementById('p').type = 'text';
      return new Promise((done) => setTimeout(() => done({
        ...answers,
        later: [world.check(shut.getElementById('p')), world.check(open.getElementById('p'))],
      }), 20));
    })()`);
    expect(found).toMatchObject({
      scanned: ['p'],
      shut: { kind: 'password' },
      ordinary: null,
      later: [{ reason: 'was-password' }, { reason: 'was-password' }],
    });
  });

  // The page shows the password in a second box, which it kept hidden beside the first.
  const TWINS: Array<[string, string]> = [
    ['another id', 'id="q"'],
    ['a name of its own', 'id="f2" name="password-text"'],
    ['an id that says nothing the rule knows', 'id="visiblePass"'],
  ];
  it.each(TWINS)('protects the second box of a Show button: %s', async (_, attributes) => {
    if (!browser) return;
    for (const label of ['Password', 'Portal credential'])
      for (const held of ['invented-77', 'abc']) {
        await show(
          `<form><label for="note">Quality</label><input id="note"><label for="f1">${label}</label><div><input id="f1" type="password" value="${held}"><input data-t type="text" style="display:none" ${attributes}></div><button type="button">Show</button></form>`
        );
        // Asked before: the box is empty and hidden.
        await check();
        await page.evaluate(`(() => {
          const [one, two] = [document.getElementById('f1'), document.querySelector('[data-t]')];
          two.value = one.value; one.style.display = 'none'; two.style.display = '';
        })()`);
        expect((await check())?.kind, `${label} ${held}`).toBe('password');
        expect(await check('#note'), label).toBeNull();
      }
  });

  it('leaves a box alone that only stands near a hidden password box', async () => {
    if (!browser) return;
    await show(
      '<form><div><input id="p" type="password" style="display:none"><label>Quality <input data-t></label></div></form>'
    );
    expect(await check()).toBeNull();
  });

  it('scans a form of 1,500 fields well inside the 500 ms a picture gives a frame', async () => {
    if (!browser) return;
    const rows = Array.from(
      { length: 1_500 },
      (_, i) =>
        `<tr id="row-${i}"><td><label for="f${i}">Measurement ${i} (um)</label></td><td><input id="f${i}" name="m_${i}" autocomplete="new-password" type="text"></td></tr>`
    ).join('');
    await page.setContent(`<form><table>${rows}</table><input type="password"></form>`);
    const { found, ms } = (await page.evaluate(`(() => {
      const start = performance.now();
      const found = ${PROTECTED_FIELD_WORLD}.scan().elements.length;
      return { found, ms: performance.now() - start };
    })()`)) as { found: number; ms: number };
    expect(found).toBe(1);
    expect(ms).toBeLessThan(500);
    console.info(`protected field scan of 1,500 fields: ${Math.round(ms)} ms`);
  });
});
