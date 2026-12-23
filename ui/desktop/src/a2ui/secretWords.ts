import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import { PROTECTED_WORDS, protectedWordRule } from '../browser/agent/protectedWords';
import { plainText } from './plainText';

// What no question asks for. Two rules read the words, and what either refuses is not drawn:
// - The words the Biorouter Browser goes by. A form has only its label to go by, so it is read more
//   strictly than a page: a label that mentions a password at all is refused unless it plainly asks
//   about something else.
// - The list of words that decided before there was that rule, `neverAsked` in the catalog. It has no
//   exceptions, so "Password policy" and "Pin site infection" are refused too. The refusal names the
//   question, and the model can word it differently or ask the rest.
// The server's half is `a2ui/secret_words.rs`.
const rule = protectedWordRule(PROTECTED_WORDS);
const { labelParts, labelWords } = catalog.neverAsked;

/** The list refuses these words: a part anywhere, spaces and marks left out, or a whole word. */
function isListed(text: string): boolean {
  const words = text.toLowerCase().split(/[^a-z0-9]/);
  const joined = words.join('');
  return (
    labelParts.some((part) => joined.includes(part)) ||
    labelWords.some((word) => words.includes(word))
  );
}

/** The words a person reads ask for a password, a code, a card value, a key or an identity number. */
export function labelAsksForSecret(label: string): boolean {
  const text = plainText(label);
  return isListed(text) || rule.drawn(text);
}

/** The name a program gives a field says so: a strong word, or one the list refuses. */
export function nameAsksForSecret(given: string): boolean {
  const name = plainText(given);
  if (isListed(name)) return true;
  const verdict = rule.name(name);
  return !!verdict && 'weight' in verdict && verdict.weight === 'strong';
}
