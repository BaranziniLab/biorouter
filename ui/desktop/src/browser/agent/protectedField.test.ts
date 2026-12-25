import { afterEach, describe, expect, it, vi } from 'vitest';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import cases from '../../../../../crates/biorouter-mcp/src/protected_fields/cases.json';
import corpus from '../../../../../crates/biorouter-mcp/src/protected_fields/corpus.json';
import {
  PROTECTED_FIELD_WORLD,
  PROTECTED_WORDS,
  WATCH_PROTECTED_FRAMES,
  protectedFieldWorld,
  protectedWordRule,
  type ProtectedField,
  type ProtectedFieldWorld,
  type WordRule,
} from './protectedField';
import type { AskedBox, FormBox, FormFacts } from './protectedWords';

/**
 * The decision table (`cases.json`), asked of the rule twice: the functions as imported, and the
 * functions rebuilt from the source string main sends to the page, where nothing outside them
 * exists. The Chromium run of the same table is `protectedField.browser.test.ts`.
 */

const KEY = Symbol.for('biorouter.protectedFields');
/**
 * A page has one rule for as long as it lives, and this file opens one per case in one document. A
 * forgotten rule stops watching too, or each one would go on reading the page of every later case:
 * the last cases took ten times as long as the first, and the file up to 207 s on a hosted runner.
 */
const watched = vi.spyOn(MutationObserver.prototype, 'observe');
const forget = () => {
  for (const observer of watched.mock.contexts as MutationObserver[]) observer.disconnect();
  watched.mockClear();
  delete (globalThis as unknown as Record<symbol, unknown>)[KEY];
};

const rebuiltRule = new Function(
  `return (${protectedWordRule.toString()})(${JSON.stringify(PROTECTED_WORDS)})`
) as () => WordRule;
const rules: Array<[string, WordRule]> = [
  ['imported', protectedWordRule(PROTECTED_WORDS)],
  ['rebuilt from its string', rebuiltRule()],
];
const worlds: Array<[string, () => ProtectedFieldWorld]> = [
  ['imported', () => protectedFieldWorld(protectedWordRule(PROTECTED_WORDS))],
  [
    'rebuilt from its string',
    new Function(`return ${PROTECTED_FIELD_WORLD}`) as () => ProtectedFieldWorld,
  ],
];

afterEach(() => {
  forget();
  document.body.innerHTML = '';
});

describe.each(rules)('the words (%s)', (_, rule) => {
  const secret = (verdict: ReturnType<WordRule['label']>) =>
    verdict && 'weight' in verdict ? verdict.kind : null;

  it.each(cases.words.ordinary)('is ordinary: %s', (text) => {
    expect(secret(rule.label(text))).toBeNull();
  });
  it.each(cases.words.protected)('is protected: $text', ({ text, kind }) => {
    expect(secret(rule.label(text))).toBe(kind);
  });
  it.each(cases.words.protectedNames)('is a protected name: $text', ({ text, kind }) => {
    expect(rule.name(text)).toEqual({ kind, weight: 'strong' });
  });
  it.each(cases.words.weakNames)('is a weak name: $text', ({ text, kind }) => {
    expect(rule.name(text)).toEqual({ kind, weight: 'weak' });
  });
  it.each(cases.words.ordinaryNames)('is an ordinary name: %s', (text) => {
    expect(secret(rule.name(text))).toBeNull();
  });
  it('knows what stands beside a box and is no name of it', () => {
    expect(cases.words.nameless.yes.filter((text) => !rule.nameless(text))).toEqual([]);
    expect(cases.words.nameless.no.filter(rule.nameless)).toEqual([]);
  });

  type Row = Partial<FormFacts> &
    Pick<AskedBox, 'description' | 'lines'> & {
      name: string;
      form: string | null;
      kind: string | null;
      target: number;
      boxes: FormFacts['boxes'];
    };
  it.each(cases.forms as Row[])('judges a form: $name', (row) => {
    const { form, kind, target, boxes, description, lines, ...words } = row;
    const verdict = rule.formOf({
      buttons: [],
      headings: [],
      above: '',
      text: '',
      ...words,
      boxes: boxes.map((box: FormBox) => ({ ...box, who: box.labels.some(rule.identity) })),
    });
    expect(verdict.kind).toBe(form);
    const asked = rule.asks({ ...boxes[target], description, lines }, () => verdict);
    expect(asked?.kind ?? null).toBe(kind);
  });

  it('leaves every study question alone, whatever a program calls its box', () => {
    const questions = Object.values(corpus.questions).flat();
    expect(questions.length).toBeGreaterThan(500);
    const refused: string[] = [];
    for (const size of [1, 2, 3, 8, 40])
      for (let start = 0; start < questions.length; start += size) {
        const boxes = questions.slice(start, start + size).map((said) => ({ labels: [said] }));
        const form = rule.formOf({ boxes, buttons: ['Save'], headings: [], above: '', text: '' });
        for (const box of boxes)
          for (const name of corpus.names)
            if (rule.asks({ ...box, names: [name] }, () => form))
              refused.push(`${box.labels[0]}, named ${name}, ${size} a form`);
      }
    expect(refused).toEqual([]);
  });
});

describe.each(worlds)('the page rule (%s)', (_, open) => {
  const ask = (html: string): ProtectedField | null => {
    forget();
    document.body.innerHTML = html;
    return open().check(document.querySelector('[data-t]'));
  };
  const scanned = (html: string): boolean => {
    forget();
    document.body.innerHTML = html;
    return open().scan().elements.includes(document.querySelector('[data-t]')!);
  };

  it.each(cases.page.ordinary)('is ordinary: $name', ({ html }) => {
    expect(ask(html)).toBeNull();
    expect(scanned(html)).toBe(false);
  });
  it.each(cases.page.protected.filter((row) => !('css' in row)))(
    'is protected: $name',
    ({ html, kind }) => {
      expect(ask(html)?.kind).toBe(kind);
      expect(scanned(html)).toBe(true);
    }
  );

  it('answers whether the field is empty, and never what it holds or how long it is', () => {
    const filled = ask('<label>Password <input data-t type="text" value="invented-9"></label>');
    expect(filled).toEqual({ kind: 'password', reason: 'says', empty: false });
    expect(ask('<label>Password <input data-t type="text"></label>')?.empty).toBe(true);
    expect(JSON.stringify(filled)).not.toContain('invented');
  });
});

describe('remembering a password field', () => {
  const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
  const open = () => protectedFieldWorld(protectedWordRule(PROTECTED_WORDS));

  it('keeps a field that a Show button turned into text, with or without its token', async () => {
    document.body.innerHTML =
      '<label for="p">Quality</label><input id="p" type="password" autocomplete="new-password">';
    const world = open();
    const field = document.querySelector('input')!;
    field.type = 'text';
    field.removeAttribute('autocomplete');
    expect(world.check(field)).toMatchObject({ kind: 'password', reason: 'was-password' });
    await settle();
    expect(world.scan().elements).toEqual([field]);
  });

  it('keeps a field that appeared later and changed before anything asked about it', async () => {
    const world = open();
    document.body.innerHTML = '<div><input type="password" id="later"></div>';
    await settle();
    document.querySelector('input')!.type = 'text';
    await settle();
    expect(world.check(document.querySelector('input'))?.reason).toBe('was-password');
  });

  it('follows a Show button that swaps in a new input', async () => {
    document.body.innerHTML =
      '<form><div id="box"><input type="password" name="q7"></div><input name="weight"></form>';
    const world = open();
    const box = document.getElementById('box')!;
    box.innerHTML = '<input type="text">';
    await settle();
    expect(world.check(box.querySelector('input'))?.reason).toBe('was-password');
    // The rest of the form stays ordinary.
    expect(world.check(document.querySelector('[name=weight]'))).toBeNull();
  });

  it('follows a new input elsewhere in the form that has the same name', async () => {
    document.body.innerHTML =
      '<form><p id="a"><input type="password" name="q7"></p><p id="b"></p></form>';
    const world = open();
    document.getElementById('a')!.innerHTML = '';
    await settle();
    await new Promise((resolve) => setTimeout(resolve, 5));
    document.getElementById('b')!.innerHTML = '<input type="text" name="q7">';
    await settle();
    expect(world.check(document.querySelector('#b input'))?.reason).toBe('was-password');
  });

  it('does not take a generated id in another field for the same field', async () => {
    document.body.innerHTML =
      '<div id="view"><label for="f1">Password</label><input id="f1" type="password"></div>';
    const world = open();
    const view = document.getElementById('view')!;
    view.innerHTML = '<p>Loading</p>';
    await settle();
    await new Promise((resolve) => setTimeout(resolve, 1100));
    view.innerHTML =
      '<label for="f1">Quality</label><input id="f1"><label for="f2">Grade</label><input id="f2">';
    await settle();
    expect(world.check(document.getElementById('f1'))).toBeNull();
  });

  const SIGN_IN =
    '<form><label for="u">User</label><input id="u"><label for="p">Password</label><input id="p" type="password"><button>Sign in</button></form>';
  const REASON =
    '<form><label for="p">Reason for change</label><input id="p" name="reason"></form>';

  it.each([0, 200, 500])(
    'asks nothing of the next view with one box, %i ms after the sign-in went',
    async (ms) => {
      for (const next of [
        '<form><label>Quality <input name="quality"></label><button>Save</button></form>',
        '<label for="q">Quality</label><div><input id="q" name="q" autocomplete="new-password"></div>',
      ]) {
        forget();
        document.body.innerHTML = `<div id="app">${SIGN_IN}</div>`;
        const world = open();
        const app = document.getElementById('app')!;
        document.querySelector<HTMLInputElement>('#p')!.value = 'invented-7';
        app.innerHTML = ms === 0 ? next : '';
        await new Promise((resolve) => setTimeout(resolve, ms));
        app.innerHTML = next;
        await settle();
        const box = app.querySelector('input')!;
        expect(world.check(box)).toBeNull();
        // Nor later, when another record with the same box is drawn.
        app.innerHTML = next;
        await settle();
        expect(world.check(app.querySelector('input'))).toBeNull();
      }
    }
  );

  it.each([200, 500])(
    'asks nothing of the reason box that opens %i ms after a signature dialog closed',
    async (ms) => {
      document.body.innerHTML = `<div role="dialog">${SIGN_IN}</div>`;
      const world = open();
      document.querySelector('[role=dialog]')!.remove();
      await new Promise((resolve) => setTimeout(resolve, ms));
      const dialog = document.createElement('div');
      dialog.setAttribute('role', 'dialog');
      dialog.innerHTML = REASON;
      document.body.append(dialog);
      await settle();
      expect(world.check(dialog.querySelector('input'))).toBeNull();
    }
  );

  it('follows the text of a password box into a box with another name and label', async () => {
    document.body.innerHTML = `<div id="app">${SIGN_IN}</div>`;
    const world = open();
    const was = document.querySelector<HTMLInputElement>('#p')!;
    was.value = 'invented-7';
    document.getElementById('app')!.innerHTML =
      '<label>Look <input id="a"></label><label>Quality <input id="b" value="7"></label>';
    document.querySelector<HTMLInputElement>('#a')!.value = 'invented-7';
    await settle();
    expect(world.check(document.getElementById('a'))?.reason).toBe('was-password');
    expect(world.check(document.getElementById('b'))).toBeNull();
  });

  it('protects a second box that holds the same text as the password box', () => {
    document.body.innerHTML =
      '<form><label for="p">Portal credential</label><input id="p" type="password" value="invented-77"><p><label>Seen <input id="q" value="invented-77"></label></p><input id="r" value="7"></form>';
    const world = open();
    expect(world.check(document.getElementById('q'))?.kind).toBe('password');
    expect(world.check(document.getElementById('r'))).toBeNull();
  });

  describe('one element the page uses again for its next question', () => {
    // React keeps the input of the step before and changes what it is.
    const STEP =
      '<form><label id="l" for="password">Password</label><input id="password" name="password" type="password"><button>Next</button></form>';
    type Change = { name?: string; id?: string; label?: string; value?: string };
    const next = async ({
      name = 'quality',
      id = 'quality',
      label = 'Quality',
      value = '',
    }: Change) => {
      document.body.innerHTML = STEP;
      const world = open();
      const field = document.querySelector('input')!;
      field.value = 'invented-7';
      await settle();
      field.value = value;
      Object.assign(field, { type: 'text', name, id });
      const words = document.getElementById('l') as HTMLLabelElement;
      words.htmlFor = id;
      words.textContent = label;
      await settle();
      return { world, field };
    };

    it.each<[string, Change]>([
      ['nothing it was called by', {}],
      ['its name', { name: 'password' }],
      ['its id', { id: 'password' }],
      ['its name and id', { name: 'password', id: 'password' }],
    ])('is an ordinary box when it is empty, has another label and keeps %s', async (_, change) => {
      const { world, field } = await next(change);
      expect(world.check(field)).toBeNull();
      expect(world.remembered()).toEqual([]);
      field.value = '7';
      expect(world.check(field)).toBeNull();
      // The step before again, and its Show button.
      Object.assign(field, { type: 'password', name: 'password', id: 'password', value: 'x' });
      document.getElementById('l')!.textContent = 'Password';
      await settle();
      field.type = 'text';
      await settle();
      expect(world.check(field)?.reason).toBe('was-password');
    });

    it('is an ordinary box when it never had a name', async () => {
      document.body.innerHTML = STEP.replace(' name="password"', '');
      const world = open();
      const field = document.querySelector('input')!;
      const words = document.getElementById('l') as HTMLLabelElement;
      Object.assign(field, { type: 'text', id: 'quality' });
      words.htmlFor = 'quality';
      words.textContent = 'Quality';
      await settle();
      expect(world.check(field)).toBeNull();
    });

    it('says nothing about the kind of its new form, also while it keeps its text', async () => {
      const { world, field } = await next({ value: 'invented-7' });
      const beside = document.createElement('input');
      beside.setAttribute('aria-label', 'Depth');
      field.after(beside);
      expect(world.check(field)?.reason).toBe('was-password');
      expect(world.check(beside)).toBeNull();
    });

    it.each(['*', '(required)'])('is told by the name before "%s"', async (mark) => {
      document.body.innerHTML = `<form><div><b>Kodo</b><i>${mark}</i><input name="q[]" type="password"></div><button>Next</button></form>`;
      const world = open();
      const field = document.querySelector('input')!;
      expect(world.check(field)?.reason).toBe('password-input');
      field.type = 'text';
      document.querySelector('b')!.textContent = 'Quality';
      await settle();
      expect(world.check(field)).toBeNull();
    });

    it('is an ordinary box when the page draws a new element under the same name', async () => {
      document.body.innerHTML =
        '<form><input name="q[]" type="password"><button>Next</button></form>';
      const world = open();
      world.scan();
      document.body.innerHTML =
        '<form><label>Quality <input name="q[]"></label><button>Next</button></form>';
      await settle();
      expect(world.check(document.querySelector('input')!)).toBeNull();
    });

    it.each<[string, Change]>([
      ['its text', { value: 'invented-7' }],
      ['its label', { label: 'Password' }],
      ['no label at all', { label: '' }],
    ])('stays protected when it keeps %s', async (_, change) => {
      const { world, field } = await next(change);
      expect(world.check(field)?.kind).toBe('password');
      field.value = 'later-9';
      expect(world.check(field)?.kind).toBe('password');
    });
  });

  it.each([
    ['wp-hide-pw', true],
    ['btn-toggle-password', true],
    ['showPwd', true],
    ['pw-toggle', true],
    ['hide-passed', false],
    ['toggle-passenger-list', false],
    ['show-compass', false],
    ['button', false],
  ])('reads the control class %s beside a new-password box', (name, protectedBox) => {
    document.body.innerHTML = `<form><div><label for="c">Zorvalo</label><input id="c" name="q7" type="text" autocomplete="new-password"><button type="button" class="${name}">Fela</button></div></form>`;
    expect(open().check(document.querySelector('input')!) !== null).toBe(protectedBox);
  });

  it('watches the documents of the same site inside a page, from one script', async () => {
    document.body.innerHTML = '<iframe></iframe>';
    const inner = document.querySelector('iframe')!.contentWindow as Window & typeof globalThis;
    inner.document.body.innerHTML = '<label>Study word <input type="password"></label>';
    expect(new Function(`return ${WATCH_PROTECTED_FRAMES}`)()).toBe(true);
    const box = inner.document.querySelector('input')!;
    box.type = 'text';
    await settle();
    const { api } = (inner as unknown as Record<symbol, { api: ProtectedFieldWorld }>)[KEY];
    expect(api.check(box)?.reason).toBe('was-password');
  });

  describe('what a field holds, in the words around it', () => {
    const page = (held: string) =>
      `<form><label>Password <input type="password" value="${held}"></label><label>Quality <input value="7"></label></form>`;

    it('is left out of every text that repeats it, and dots do not say how long it is', () => {
      document.body.innerHTML = page('zebra-41');
      const world = open();
      expect(
        world.hide(['Password zebra-41', 'Copy zebra-41', 'Quality 7', 'Protect with ••••••••', ''])
      ).toEqual(['Password (hidden)', 'Copy (hidden)', 'Quality 7', 'Protect with (hidden)', '']);
    });

    it('is left out as a whole word beside the field when it is a plain word, and not elsewhere', () => {
      document.body.innerHTML = page('eye');
      const world = open();
      expect(world.hide(['Sign eye', 'Right eye', 'Password eye'], [true, false, false])).toEqual([
        'Sign (hidden)',
        'Right eye',
        'Password (hidden)',
      ]);
      expect(world.hide(['Eyelid and eyes'], [true])).toEqual(['Eyelid and eyes']);
    });

    it('is left out of the form of the field however short or plain it is', () => {
      document.body.innerHTML = `<form><label>PIN <input type="password" value="4821"></label>
        <p id="a">4821</p><h3 id="b">Now <b>4821</b> is set</h3><button title="Copies 4821">Copy</button></form>
        <p id="c">Room 4821</p>`;
      const world = open();
      expect(
        world.hide(['4821', 'Now 4821 is set', 'Copies 4821', 'Room 4821', 'Your PIN is 4821'])
      ).toEqual([
        '(hidden)',
        'Now (hidden) is set',
        'Copies (hidden)',
        'Room 4821',
        'Your PIN is (hidden)',
      ]);
      const hide = world.hider();
      expect(hide('Set to 4821 today', document.getElementById('a'))).toBe('Set to (hidden) today');
      expect(hide('Set to 4821 today', document.getElementById('c'))).toBe('Set to 4821 today');
    });

    it('is not looked for in the rest of a form when it is one or two characters', () => {
      document.body.innerHTML =
        '<form><table><tr><td><input type="password" aria-label="Initial" value="7"></td></tr></table><p>7</p><p>Grade 7</p></form>';
      const world = open();
      expect(world.hide(['7', 'Grade 7'])).toEqual(['7', 'Grade 7']);
    });

    it('is out of a text before it is cut, wherever the cut falls', () => {
      const key = `sk-live-${'Abc123'.repeat(20)}`;
      document.body.innerHTML = `<label>API key <textarea>${key}</textarea></label>${page('4821')}`;
      const world = open();
      const lead = 'Read out at the desk: ';
      expect(world.hide([`${lead}${key}`, key, `${lead}${key}`], [], [30, 30, null])).toEqual([
        `${lead}(hidden)`,
        '(hidden)',
        `${lead}(hidden)`,
      ]);
      for (let max = 10; max < 40; max += 1) {
        const [text] = world.hide([`${lead}${key} and more words`], [], [max]);
        expect(text.length).toBe(max);
        expect(text).not.toMatch(/sk-|live|Abc/);
      }
      // A line too long to be read for what it asks is read once it is short.
      const long = `Your PIN is 4821. ${'More words follow. '.repeat(20)}`;
      expect(world.hide([long], [], [30])).toEqual(['Your PIN is (hidden). More wo…']);
    });

    it('changes nothing on a page with no such field, or with an empty one', () => {
      document.body.innerHTML = '<label>Quality <input value="zebra-41"></label>';
      expect(open().hide(['Quality zebra-41'], [true])).toEqual(['Quality zebra-41']);
      forget();
      document.body.innerHTML = page('');
      expect(open().hide(['Password and Quality'], [true])).toEqual(['Password and Quality']);
    });
  });

  it('takes no words inside an editable box for the name of the box', () => {
    document.body.innerHTML =
      '<div id="notes" contenteditable="true" aria-label="Notes"><h2>Password</h2><p>Text</p></div>';
    const world = open();
    const notes = document.getElementById('notes');
    expect(world.check(notes!.querySelector('h2'), 'Password')).toBeNull();
    expect(world.check(notes, 'Notes')).toBeNull();
    // The browser's own name for the box still counts, for what is inside it too.
    expect(world.check(notes, 'Password')?.kind).toBe('password');
    expect(world.check(notes!.querySelector('h2'), 'Text')?.kind).toBe('password');
  });

  it('leaves nothing the page can read, and stores no value', () => {
    document.body.innerHTML = '<input type="password" value="invented-9">';
    const field = document.querySelector('input')!;
    const before = document.body.innerHTML;
    const world = open();
    world.scan();
    expect(document.body.innerHTML).toBe(before);
    expect(world.remembered()).toEqual([field]);
  });
});

describe('one rule, one place', () => {
  it('no other file of the driver spells the tokens or tests for a password input', () => {
    const files = readdirSync(__dirname).filter(
      (file) => file.endsWith('.ts') && !file.includes('.test.') && file !== 'protectedField.ts'
    );
    expect(files.length).toBeGreaterThan(8);
    for (const file of files) {
      const source = readFileSync(join(__dirname, file), 'utf8');
      expect(/new-password|current-password|one-time-code|['"`(|]cc-/.test(source), file).toBe(
        false
      );
      expect(/===?\s*['"]password['"]/.test(source), file).toBe(false);
    }
  });
});
