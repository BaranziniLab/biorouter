import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import { PROTECTED_WORDS, protectedWordRule } from '../browser/agent/protectedWords';
import { plainText } from './plainText';

// What no question asks for. The words for a password, a code, a card and a key are the ones the
// Biorouter Browser goes by, so "Pin site infection" is a question like any other. A form has only
// its label to go by, so it is read more strictly than a page: a label that mentions a password at
// all is refused unless it plainly asks about something else ("Password policy"). The catalog adds
// identity numbers for a form a model writes. The server's half is `a2ui/validate.rs`.
const rule = protectedWordRule(PROTECTED_WORDS);
const { labelParts, labelWords } = catalog.neverAsked;

/** The words a person reads ask for a password, a code, a card value or a key. */
export function labelAsksForSecret(label: string): boolean {
  return rule.form(plainText(label));
}

/** The name a program gives a field says so. Only a strong word counts: `pin` has a label too. */
export function nameAsksForSecret(name: string): boolean {
  const verdict = rule.name(name);
  return !!verdict && 'weight' in verdict && verdict.weight === 'strong';
}

/** An identity number, which a model's own form does not ask for either. */
export function asksForAccount(text: string): boolean {
  const words = plainText(text)
    .toLowerCase()
    .split(/[^a-z0-9]/);
  const joined = words.join('');
  return (
    labelParts.some((part) => joined.includes(part)) ||
    words.some((word) => labelWords.includes(word))
  );
}
