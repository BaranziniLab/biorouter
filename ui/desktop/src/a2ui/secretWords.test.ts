import { describe, expect, it } from 'vitest';
import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import cases from '../../../../crates/biorouter-mcp/src/protected_fields/cases.json';
import corpus from '../../../../crates/biorouter-mcp/src/protected_fields/corpus.json';
import { A2UIError } from './data';
import { foldMessages, parseMessages } from './engine';
import { CATALOG_ID } from './protocol';
import { labelAsksForSecret, nameAsksForSecret } from './secretWords';

const { ordinary, protected: secret, protectedNames, ordinaryNames, form } = cases.words;
const refusedNames = form.drawnOnlyNames;

describe('what a question may ask for', () => {
  // The server's half passes the same table (`a2ui/validate.rs`). "Study PIN" is a question of a
  // page, and refused here: a drawn form has nothing but its label to go by.
  const refused = [...form.protected, ...form.drawnOnly];
  const asked = ordinary.filter((label) => !refused.includes(label));
  it.each([...new Set([...asked, ...form.ordinary])])('asks for %s', (label) => {
    expect(labelAsksForSecret(label)).toBe(false);
  });

  it.each([...new Set([...secret.map(({ text }) => text), ...refused])])(
    'never asks for %s',
    (label) => {
      expect(labelAsksForSecret(label)).toBe(true);
    }
  );

  it('reads the name a program gives a field', () => {
    for (const { text } of protectedNames) expect(nameAsksForSecret(text), text).toBe(true);
    const weak = ['pin', 'user_pin', 'mfa', 'pwd', 'otp_enrolled', 'ssn', 'type_your_pin'];
    for (const name of [...weak, ...refusedNames]) expect(nameAsksForSecret(name), name).toBe(true);
    for (const name of [...ordinaryNames, 'pinSite', 'apiKeyName', 'pin_type'])
      expect(nameAsksForSecret(name), name).toBe(name === 'otp_enrolled');
  });

  it.each(['SSN', 'Social security number', 'Bank routing number', 'SSN on file (Y/N)'])(
    'leaves %s to the person',
    (label) => expect(labelAsksForSecret(label)).toBe(true)
  );

  it('names the label it refuses, and lets a research label through', () => {
    const field = (label: string) =>
      foldMessages(
        parseMessages(
          JSON.stringify([
            {
              version: '1.0',
              createSurface: {
                surfaceId: 's',
                catalogId: CATALOG_ID,
                components: [{ id: 'root', component: 'TextField', label }],
              },
            },
          ])
        )
      );
    expect(() => field('Pin site infection')).not.toThrow();
    expect(() => field('Server password')).toThrow(A2UIError);
    expect(() => field('Server password')).toThrow('"Server password"');
  });

  it('names the question it refuses, and lets a research question through', () => {
    const form = (label: string, name = 'extra') =>
      foldMessages(
        parseMessages(
          JSON.stringify([
            {
              version: '1.0',
              createSurface: {
                surfaceId: 's',
                catalogId: CATALOG_ID,
                components: [
                  {
                    id: 'root',
                    component: 'Form',
                    fields: [
                      { name: 'quality', label: 'Quality', type: 'text' },
                      { name, label, type: 'text' },
                    ],
                  },
                ],
              },
            },
          ])
        )
      );
    for (const label of ['Pin site infection', 'Anesthesia recovery code'])
      expect(() => form(label), label).not.toThrow();
    for (const label of [
      'Server password',
      'Employee PIN',
      'P-card number',
      'Badge PIN',
      'Study PIN',
    ]) {
      expect(() => form(label), label).toThrow(A2UIError);
      expect(() => form(label), label).toThrow(`"${label}"`);
    }
    expect(() => form('Quality now', 'userPassword')).toThrow('"userPassword"');
    // A key in a label is not repeated.
    expect(() => form(`API key sk-ant-${'x1Y2'.repeat(9)}`)).toThrow(/^[^"]*$/);
  });
});

/**
 * A form Biorouter draws is never weaker than before it had a rule of words, when a list refused a
 * label. The list and what a plain noun phrase is are spelled out here a second time, on purpose:
 * this is what was decided, and the code is held to it. `a2ui/secret_words.rs` has the same test.
 */
describe('a drawn form refuses what the list refused', () => {
  const PARTS =
    'password passwd passphrase passcode apikey privatekey secretkey sshkey accesstoken refreshtoken ' +
    'apitoken authtoken bearertoken clientsecret credential seedphrase recoveryphrase recoverycode ' +
    'verificationcode securitycode onetimecode cardnumber socialsecurity bankaccount accountnumber ' +
    'routingnumber';
  const WORDS = 'secret pin ssn cvv otp pw pwd mfa 2fa totp';
  const wasRefused = (label: string) => {
    const words = label.toLowerCase().split(/[^a-z0-9]/);
    return (
      PARTS.split(' ').some((part) => words.join('').includes(part)) ||
      WORDS.split(' ').some((word) => words.includes(word))
    );
  };

  const PERSON = /^(?:you|your|yours|my|mine|me|us|our|ours|here|below|it|its|again|please)$/;
  const TELLS =
    /^(?:type|enter|add|fill|input|copy|drop|write|paste|share|send|give|tell|provide|put|submit|confirm|repeat|set|choose|create|save)$/;
  /** "What is the password policy", "When password was reset": a question without its mark. */
  const QUESTION =
    /[?？¿]|\b(?:how|what|which|when|who|whose|whom|why|where|do|does|did|is|are|was|were|has|have|had|can|could|may|might|will|would|should)\b/i;
  /** It is the plain name of the thing itself. A study word in it changes nothing. */
  const ITSELF =
    /\b(?:credit|debit|visa|patient|participant)\b.*\bcard numbers?\b|\bcard numbers? (?:for|and)\b|^(?:\w+ ){0,2}pin entry\W*$|^number of the [\w ]*(?:account|code|key|number|password|pin)\W*$|^staff credentials?\W*$|\bcredentials? for\b/i;
  const isNounPhrase = (label: string) => {
    const words = label.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
    // "PIN type 2 (mm)": the last word of the name, before a note, a number or "required".
    const name = label.toLowerCase().replace(/\s*(?:[([]|\s[-–—]\s).*$/, '');
    const kind =
      /[\p{L}\p{N}]['’]?[\s_]types?(?:[\s,#]*(?:\p{N}+|mm|optional|required|number))*\W*$/u;
    const told = words.filter((word) => TELLS.test(word));
    return (
      !QUESTION.test(label) &&
      !ITSELF.test(label) &&
      words.length <= 8 &&
      !words.some((word) => PERSON.test(word)) &&
      (told.length === 0 || (told.join() === 'type' && kind.test(name)))
    );
  };

  const ENTRIES = [
    ...PARTS.split(' '),
    ...WORDS.split(' '),
    ...['API key', 'private key', 'SSH key', 'access token', 'seed phrase', 'recovery code'],
    ...['verification code', 'security code', 'one-time code', 'card number', 'bank account'],
    ...['Account number', 'PIN', 'Pin', 'Password', 'pass word', 'credentials', 'myPassword'],
  ];
  const BEFORE = [
    '',
    'New ',
    'Your ',
    'Enter ',
    'Study ',
    'Type of ',
    'Number of ',
    'Date of last ',
    'Patient ',
    'Participant debit ',
    'Staff ',
    'Number of the ',
    'What is the ',
    'When was a ',
  ];
  const ASKS = ['Do you share your ', 'How often do participants change a ', 'Please add the '];
  const AFTER = [
    '',
    ' policy',
    ' type',
    ' types',
    ' site',
    ' score',
    ' used here',
    ' to type',
    's',
    ' entry',
    ' for REDCap',
    ' was changed',
  ];
  const NOTES = ['', '?', ' (type here)', ' - type it again', ' — send', ': paste it', ' (Y/N)'];
  const MORE = [' (mm)', ' (add below)', ', please', ' 2', ' (required)', '\npaste', ' [optional]'];
  const FOR = [' and expiry date', ' for the clinic visit'];
  // A thirteenth of them, to keep the test short.
  const generated = ENTRIES.flatMap((entry) =>
    [...BEFORE, ...ASKS].flatMap((before) =>
      AFTER.flatMap((after) =>
        [...NOTES, ...MORE, ...FOR].map((note) => before + entry + after + note)
      )
    )
  ).filter((_, i) => i % 13 === 0);
  const written = [
    ...ordinary,
    ...secret.map(({ text }) => text),
    ...form.ordinary,
    ...form.protected,
    ...form.drawnOnly,
    ...cases.words.nameless.yes,
    ...cases.words.nameless.no,
    ...cases.forms.flatMap((row) => row.boxes.flatMap((box) => box.labels)),
    ...Object.values(corpus.questions).flat(),
    ...corpus.secrets.flatMap(({ labels }) => labels),
  ];

  it('keeps the list as it was', () => {
    expect(catalog.neverAsked.labelParts.join(' ')).toBe(PARTS);
    expect(catalog.neverAsked.labelWords.join(' ')).toBe(WORDS);
  });

  it('unless the label is a plain noun phrase', () => {
    const labels = [...new Set([...written, ...generated])].filter(wasRefused);
    expect(labels.length).toBeGreaterThan(4_000);
    const drawn = labels.filter((label) => !labelAsksForSecret(label));
    // It does lift the refusal of some, or this would hold of a form that asks for nothing.
    expect(drawn).toContain('Pin site infection');
    expect(drawn).toContain('Study card number');
    expect(drawn).toContain('PIN type (mm)');
    expect(drawn.filter((label) => !isNounPhrase(label))).toEqual([]);
  }, 120_000);

  it('and so for the name of a field', () => {
    const spaced = (name: string) =>
      name.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/[^\p{L}\p{N}]+/gu, ' ');
    const names = [
      ...corpus.names,
      ...ordinaryNames,
      ...refusedNames,
      ...cases.words.weakNames.map(({ text }) => text),
      ...generated.map((label) => label.trim().replace(/\W+/g, '_')),
    ].filter(wasRefused);
    const drawn = [...new Set(names)].filter((name) => !nameAsksForSecret(name));
    expect(drawn).toContain('pin_site');
    expect(drawn.filter((name) => !isNounPhrase(spaced(name)))).toEqual([]);
  }, 120_000);
});
