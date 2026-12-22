import { describe, expect, it } from 'vitest';
import cases from '../../../../crates/biorouter-mcp/src/protected_fields/cases.json';
import { A2UIError } from './data';
import { foldMessages, parseMessages } from './engine';
import { CATALOG_ID } from './protocol';
import { asksForAccount, labelAsksForSecret, nameAsksForSecret } from './secretWords';

const { ordinary, protected: secret, protectedNames, ordinaryNames, form } = cases.words;

describe('what a question may ask for', () => {
  // The server's half passes the same table (`a2ui/validate.rs`).
  it.each([...new Set([...ordinary, ...form.ordinary])])('asks for %s', (label) => {
    expect(labelAsksForSecret(label) || asksForAccount(label)).toBe(false);
  });

  it.each([...new Set([...secret.map(({ text }) => text), ...form.protected])])(
    'never asks for %s',
    (label) => {
      expect(labelAsksForSecret(label)).toBe(true);
    }
  );

  it('reads the name a program gives a field', () => {
    for (const { text } of protectedNames) expect(nameAsksForSecret(text), text).toBe(true);
    for (const name of [...ordinaryNames, 'pin'])
      expect(nameAsksForSecret(name) || asksForAccount(name), name).toBe(false);
  });

  it.each(['SSN', 'Social security number', 'Bank routing number'])(
    'leaves %s to the person',
    (label) => expect(asksForAccount(label)).toBe(true)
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
});
