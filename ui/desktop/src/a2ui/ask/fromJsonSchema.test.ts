import { describe, expect, it } from 'vitest';
import { choicesOf, startAnswer } from './ask';
import { answerData, askFromJsonSchema } from './fromJsonSchema';

const build = (properties: Record<string, unknown>, required: string[] = []) =>
  askFromJsonSchema(
    'Where should the issue go?',
    { type: 'object', properties, required },
    'GitHub'
  );

describe("another server's question", () => {
  it('becomes the same fields, with who asks', () => {
    const ask = build(
      {
        repo: { type: 'string', title: 'Repository', description: 'Owner and name' },
        label: { type: 'string', enum: ['bug', 'data'], default: 'data' },
        count: { type: 'integer', title: 'How many', minimum: 1, maximum: 9 },
        share: { type: 'number', minimum: 0, maximum: 1 },
        day: { type: 'string', format: 'date', title: 'Day' },
        notify: { type: 'boolean', description: 'Tell the group' },
        body: { type: 'string', title: 'Text', maxLength: 4000 },
      },
      ['repo']
    );
    expect(ask).toMatchObject({
      kind: 'form',
      title: 'Where should the issue go?',
      server: 'GitHub',
    });
    expect(ask.fields.map(({ type, label, required }) => [type, label, required])).toEqual([
      ['text', 'Repository', true],
      ['choice', 'label', false],
      ['number', 'How many', false],
      ['number', 'share', false],
      ['date', 'Day', false],
      ['boolean', 'Tell the group', false],
      ['text', 'Text', false],
    ]);
    const [repo, label, count, , , , body] = ask.fields;
    expect(repo.help).toBe('Owner and name');
    expect(label).toMatchObject({ closed: true, value: 'data' });
    expect(count).toMatchObject({ min: 1, max: 9, step: 1 });
    expect(body.long).toBe(true);
  });

  it('gives back the typed values the server asked for, not the words', () => {
    const ask = build({
      level: {
        type: 'number',
        oneOf: [
          { const: 0.05, title: 'Usual' },
          { const: 0.01, title: 'Strict' },
        ],
      },
      sites: { type: 'array', items: { enum: [1, 2, 3], enumNames: ['Puno', 'Lima', 'Cusco'] } },
      count: { type: 'integer' },
      name: { type: 'string' },
    });
    const answer = startAnswer(ask);
    Object.assign(answer.values, {
      level: 'Strict',
      sites: ['Cusco', 'Puno'],
      count: 4,
      name: '  ',
    });
    expect(answerData(ask, answer)).toEqual({ level: 0.01, sites: [1, 3], count: 4 });
  });

  it('gives two values with one name two labels', () => {
    const ask = build({
      org: {
        type: 'string',
        enum: ['ucsf-a', 'ucsf-b'],
        enumNames: ['UCSF', 'UCSF'],
      },
    });
    expect(choicesOf(ask.fields[0]).map(({ label }) => label)).toEqual(['UCSF', 'ucsf-b']);
    const answer = startAnswer(ask);
    answer.values.org = 'ucsf-b';
    expect(answerData(ask, answer)).toEqual({ org: 'ucsf-b' });
  });

  it('cuts a long name of a server, and puts a long message under its first sentence', () => {
    const rest = 'It needs to be one you can write to. '.repeat(6);
    const ask = askFromJsonSchema(`Which repository? ${rest}`, {}, 'A'.repeat(90));
    expect(ask.server).toHaveLength(40);
    expect(ask.title).toBe('Which repository?');
    expect(ask.note).toContain('one you can write to');
    expect(ask.fields).toEqual([]);
  });

  it('asks for measurements, and draws no box for a password, a code, a card or a key', () => {
    const ask = build({
      quality: { type: 'number', title: 'Quality' },
      site: { type: 'string', title: 'Site of the lesion' },
      token: { type: 'string', title: 'Token economy score' },
      pin: { type: 'string', title: 'Pin site infection' },
      login: { type: 'string', title: 'Password' },
      extra: { type: 'string', title: 'Second word', format: 'password' },
      apiToken: { type: 'string', title: 'Paste it here' },
      code: { type: 'integer', title: 'Verification code' },
    });
    expect(ask.fields.map(({ label }) => label)).toEqual([
      'Quality',
      'Site of the lesion',
      'Token economy score',
    ]);
    expect(ask.skipOnly).toBeUndefined();
    expect(ask.note).toBe(
      'Not asked here: Pin site infection, Password, Second word, Paste it here, Verification code. ' +
        'An answer is kept in this chat, so Biorouter takes no passwords, codes or keys in one. ' +
        "Enter it in the extension's own settings."
    );
  });

  it('can only be skipped when it needs a secret', () => {
    const login = { type: 'string', title: 'Password' };
    const name = { type: 'string', title: 'User name' };
    expect(build({ name, login }, ['login'])).toMatchObject({ fields: [], skipOnly: true });
    expect(build({ login })).toMatchObject({ fields: [], skipOnly: true });
    const optional = build({ name, login }, ['name']);
    expect(optional.fields.map(({ label }) => label)).toEqual(['User name']);
    expect(optional.skipOnly).toBeUndefined();
  });

  it('draws what it does not know as a text field, and never trusts its shape', () => {
    expect(build({ odd: { type: 'object' }, gone: null }).fields.map(({ type }) => type)).toEqual([
      'text',
    ]);
    expect(askFromJsonSchema('Hello', 'not a schema').fields).toEqual([]);
  });
});
