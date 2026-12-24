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
/** Harmless, and on neither list. */
const HARMLESS = ['Token economy score', 'Anesthesia recovery room code'];

describe('what a question may ask for', () => {
  // The server's half passes the same table (`a2ui/validate.rs`). "Study PIN" and "Pin site
  // infection" are questions of a page, and refused here: a drawn form has nothing but its label to
  // go by, and the list has no exceptions.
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
    const weak = [
      'pin',
      'user_pin',
      'mfa',
      'pwd',
      'ssn',
      'type_your_pin',
      'pin_type',
      'apiKeyName',
    ];
    for (const name of [...weak, ...refusedNames]) expect(nameAsksForSecret(name), name).toBe(true);
    for (const name of ordinaryNames)
      expect(nameAsksForSecret(name), name).toBe(refusedNames.includes(name));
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
    for (const label of HARMLESS) expect(() => field(label), label).not.toThrow();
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
    for (const label of HARMLESS) expect(() => form(label), label).not.toThrow();
    for (const label of [
      'Server password',
      'Employee PIN',
      'P-card number',
      'Badge PIN',
      'Study PIN',
      'Pin site infection',
      'What is the password policy',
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
 * label. Whatever that list refuses is refused, with no exceptions. The list is written out here a
 * second time, on purpose: this is what was decided, and the code is held to it.
 * `a2ui/secret_words.rs` has the same test.
 */
describe('a drawn form refuses what the list refused', () => {
  const PARTS =
    'password passwd passphrase passcode apikey privatekey secretkey sshkey accesstoken refreshtoken ' +
    'apitoken authtoken bearertoken clientsecret credential seedphrase recoveryphrase recoverycode ' +
    'verificationcode securitycode onetimecode cardnumber socialsecurity bankaccount accountnumber ' +
    'routingnumber';
  const WORDS = 'secret pin ssn cvv otp pw pwd mfa 2fa totp';
  const [parts, whole] = [PARTS.split(' '), WORDS.split(' ')];
  const wasRefused = (label: string) => {
    const words = label.toLowerCase().split(/[^a-z0-9]/);
    const joined = words.join('');
    return (
      parts.some((part) => joined.includes(part)) || whole.some((word) => words.includes(word))
    );
  };

  const ENTRIES = [
    ...parts,
    ...whole,
    ...['API key', 'private key', 'SSH key', 'access token', 'seed phrase', 'recovery code'],
    ...['verification code', 'security code', 'one-time code', 'card number', 'bank account'],
    ...['Account number', 'PIN', 'Pin', 'Password', 'pass word', 'credentials', 'myPassword'],
  ];
  const BEFORE = [
    ...['', 'New ', 'Your ', 'Enter ', 'Study ', 'Type of ', 'Number of ', 'Date of last '],
    ...[
      'Patient ',
      'Participant debit ',
      'Staff ',
      'Number of the ',
      'What is the ',
      'When was a ',
    ],
    ...['Do you share your ', 'How often do participants change a ', 'Please add the '],
  ];
  const AFTER = [
    ...['', ' policy', ' type', ' types', ' site', ' score', ' used here', ' to type', 's'],
    ...[' entry', ' for REDCap', ' was changed'],
  ];
  const NOTES = [
    ...['', '?', ' (type here)', ' - type it again', ' — send', ': paste it', ' (Y/N)', ' (mm)'],
    ...[' (add below)', ', please', ' 2', ' (required)', '\npaste', ' [optional]'],
    ...[' and expiry date', ' for the clinic visit'],
  ];
  const generated = ENTRIES.flatMap((entry) =>
    BEFORE.flatMap((before) =>
      AFTER.flatMap((after) => NOTES.map((note) => before + entry + after + note))
    )
  );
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

  it('in a label', () => {
    const labels = [...new Set([...written, ...generated])].filter(wasRefused);
    expect(labels.length).toBeGreaterThan(100_000);
    expect(labels.filter((label) => !labelAsksForSecret(label))).toEqual([]);
  }, 120_000);

  it('and in the name of a field', () => {
    const names = [
      ...corpus.names,
      ...ordinaryNames,
      ...protectedNames.map(({ text }) => text),
      ...cases.words.weakNames.map(({ text }) => text),
      ...[...written, ...generated].map((label) => label.trim().replace(/\W+/g, '_')),
    ];
    const listed = [...new Set(names)].filter(wasRefused);
    expect(listed.length).toBeGreaterThan(100_000);
    expect(listed.filter((name) => !nameAsksForSecret(name))).toEqual([]);
  }, 120_000);
});
