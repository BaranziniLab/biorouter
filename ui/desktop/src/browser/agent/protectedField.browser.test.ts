// @vitest-environment node
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import cases from '../../../../../crates/biorouter-mcp/src/protected_fields/cases.json';
import corpus from '../../../../../crates/biorouter-mcp/src/protected_fields/corpus.json';
import {
  HIDE_PROTECTED_FIELDS,
  PICTURE_FRAME_ANSWER_MS,
  RESTORE_PROTECTED_FIELDS,
} from './pictureGuard';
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

  /**
   * The table of docs/security/secret-guard.md: data entry forms with the attributes a study data
   * site gives its text boxes, whatever a program calls them, and pages that ask for a secret.
   */
  it('leaves every study question alone, in forms of every size', async () => {
    if (!browser) return;
    const questions = Object.values(corpus.questions).flat();
    for (const size of [1, 2, 3, 8, 40]) {
      const forms: string[] = [];
      for (let start = 0; start < questions.length; start += size) {
        const rows = questions.slice(start, start + size).map((said, i) => {
          const name = corpus.names[(start + i * 5 + size) % corpus.names.length];
          const id = `f${start + i}`;
          return `<tr><td><label id="l-${id}" for="${id}">${said}</label></td><td><input id="${id}" aria-labelledby="l-${id}" type="text" name="${name}" autocomplete="new-password"></td></tr>`;
        });
        forms.push(`<form><table>${rows.join('')}</table><button>Save</button></form>`);
      }
      await show('<main></main>');
      const refused = await page.evaluate(
        `(forms) => {
          const refused = [];
          const world = ${PROTECTED_FIELD_WORLD};
          for (const html of forms) {
            document.body.innerHTML = html;
            for (const box of document.querySelectorAll('input'))
              if (world.check(box)) refused.push(box.name + ': ' + box.labels[0].textContent);
          }
          return refused;
        }`.replace(/^/, '(') + `)(${JSON.stringify(forms)})`
      );
      expect(refused, `${size} a form`).toEqual([]);
    }
  }, 60_000);

  it.each(corpus.secrets)(
    'protects every box that asks for a secret: $name',
    async (row) => {
      if (!browser) return;
      for (const label of row.labels) {
        await show(row.html.split('{label}').join(label));
        expect(await check(), label).not.toBeNull();
      }
    },
    60_000
  );

  it('knows a password shown as text when the page reuses its box for the next question', async () => {
    if (!browser) return;
    await show(
      '<h1>Sign in</h1><form><label for="cred">Portal credential</label><input id="cred" name="cred" data-t type="password" value="invented-77"><button type="button">Next</button></form>'
    );
    await check();
    await page.evaluate(`document.querySelector('input').type = 'text'`);
    expect((await check())?.reason).toBe('was-password');
    // Next: the same element, emptied, for the first question of the visit.
    await page.evaluate(`(() => {
      const box = document.querySelector('input');
      Object.assign(box, { id: 'quality', name: 'quality', value: '' });
      Object.assign(document.querySelector('label'), { htmlFor: 'quality', textContent: 'Quality' });
      document.querySelector('h1').textContent = 'Visit 1';
      document.querySelector('button').textContent = 'Save';
    })()`);
    expect(await check()).toBeNull();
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

  const spans = (parts: string[], by = '') => parts.map((it) => `<span>${it}</span>`).join(by);
  const slots = (value: string) => [...value].map((it) => `<div>${it}</div>`).join('');
  const CARD = '<form><label>Card number <input value="4000 1234 1234 1234"></label></form>';
  const CODE = '<input autocomplete="one-time-code" value="482913">';
  const PASSWORD = '<form><input type="password" value="plum-tree-7!"></form>';
  const PIN = '<form><label>Your PIN <input value="4821"></label></form>';
  const groups = ['4000', '1234', '1234', '1234'];
  it.each([
    ['a card number in four groups', `${CARD}<p>${spans(groups)}</p>`, ['(hidden)']],
    ['the same with spaces', `${CARD}<p>${spans(groups, ' ')}</p>`, ['(hidden)']],
    [
      'groups of a number typed without spaces',
      `<p>No. <b>4000</b>-<b>1234</b> 1234 <b>1234</b> exp</p>${CARD.replace(/ (?=1234)/g, '')}`,
      ['No.', '(hidden)', 'exp'],
    ],
    ['a code above its form', `<div>${slots('482913')}</div><form>${CODE}</form>`, ['(hidden)']],
    [
      'a code with no form around it',
      `<div><div>${CODE}</div></div><section><div>${slots('482')}<i>-</i>${slots('913')}</div></section>`,
      ['(hidden)'],
    ],
    [
      'a code in a component of its own',
      `<form>${CODE}</form><x-code><template shadowrootmode="open"><b>${slots('482913')}</b></template></x-code>`,
      ['(hidden)'],
    ],
    ['a password after its form', `${PASSWORD}<div>${slots('plum-tree-7!')}</div>`, ['(hidden)']],
    [
      'a PIN after its form',
      `${PIN}<p>Set</p>${slots('4821')}<p>Next</p>`,
      ['Set', '(hidden)', 'Next'],
    ],
    // What only looks like it.
    [
      'a row of answers that has the PIN in it',
      `${PIN}<table><tr><td>4</td><td>8</td><td>2</td><td>1</td><td>5</td></tr></table>`,
      ['4', '8', '2', '1', '5'],
    ],
    ['two answers beside each other', `${PIN}<p>48</p><p>21</p>`, ['48', '21']],
    [
      'numbers that hold the code between them',
      `<form>${CODE}</form><p>1482</p><p>9134</p>`,
      ['1482', '9134'],
    ],
  ])('hides what the page draws in pieces: %s', async (_, html, wanted) => {
    if (!browser) return;
    await show(html);
    const { read, drawn } = (await page.evaluate(`(() => {
      const world = ${PROTECTED_FIELD_WORLD};
      const hide = world.hider();
      const read = [];
      const under = (top) => {
        const nodes = document.createTreeWalker(top, 5);
        while (nodes.nextNode()) {
          const at = nodes.currentNode;
          if (at.shadowRoot) under(at.shadowRoot);
          if (at.nodeType === 3 && !at.parentElement?.closest('label'))
            read.push(hide(at.data, at).trim());
        }
      };
      under(document.body);
      return { read: read.filter(Boolean), drawn: world.drawn().nodes.length };
    })()`)) as { read: string[]; drawn: number };
    expect(read).toEqual(wanted);
    expect(drawn > 0).toBe(wanted.includes('(hidden)'));
  });

  /**
   * What the rule costs a frame for one picture, in ms: the best of five, in processor time of the
   * page's own thread, so that a busy machine does not count. By the clock where Chromium does not
   * tell the processor time.
   */
  const pictureCost = async (html: string): Promise<number> => {
    const own = await browser!.newPage();
    try {
      await own.setContent(html);
      const session = await own.context().newCDPSession(own);
      await session.send('Performance.enable');
      const now = async () => {
        const { metrics } = await session.send('Performance.getMetrics');
        const read = (name: string) => metrics.find((it) => it.name === name)?.value ?? 0;
        return { thread: read('ThreadTime') * 1000, clock: performance.now() };
      };
      const costs: number[] = [];
      for (let i = 0; i < 5; i += 1) {
        const before = await now();
        const hidden = await own.evaluate(HIDE_PROTECTED_FIELDS);
        const after = await now();
        expect(hidden).toBe(1);
        costs.push(after.thread - before.thread || after.clock - before.clock);
        await own.evaluate(RESTORE_PROTECTED_FIELDS);
      }
      return Math.min(...costs);
    } finally {
      await own.close();
    }
  };
  const label = (i: number) => `<label for="f${i}">Measurement ${i} (um)</label>`;
  const box = (i: number) => `<input id="f${i}" name="m_${i}" autocomplete="new-password">`;
  const each = (count: number, row: (i: number) => string) =>
    Array.from({ length: count }, (_, i) => row(i)).join('');
  const PASSWORD_BOX = '<input type="password">';
  it.each<[string, (count: number) => string]>([
    [
      'a table in a form',
      (count) =>
        `<form><table>${each(count, (i) => `<tr><td>${label(i)}</td><td>${box(i)}</td></tr>`)}</table>${PASSWORD_BOX}</form>`,
    ],
    [
      'rows in one element, with no form and no button',
      (count) =>
        `<main><div>${each(count, (i) => `<div>${label(i)}${box(i)}</div>`)}</div></main>${PASSWORD_BOX}`,
    ],
    [
      'boxes with no label in one element',
      (count) =>
        `<form><div>${each(count, (i) => `<div>${box(i)}</div>`)}</div>${PASSWORD_BOX}<button>Save</button></form>`,
    ],
  ])(
    'judges 1,500 fields for a picture in time, and in step with their number: %s',
    async (name, page) => {
      if (!browser) return;
      const [few, many] = [await pictureCost(page(375)), await pictureCost(page(1_500))];
      console.info(
        `protected fields for a picture, ${name}: 375 in ${Math.round(few)} ms, 1,500 in ${Math.round(many)} ms`
      );
      // Four times the fields take about four times as long. Work that is done again for every
      // field over the whole form takes sixteen times as long.
      expect(many / few).toBeLessThan(6);
      expect(many).toBeLessThan(PICTURE_FRAME_ANSWER_MS);
    },
    60_000
  );
});
