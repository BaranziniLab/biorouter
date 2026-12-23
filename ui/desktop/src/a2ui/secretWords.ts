import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import { PROTECTED_WORDS, protectedWordRule } from '../browser/agent/protectedWords';
import { plainText } from './plainText';

// What no question asks for. The words for a password, a code, a card and a key are the ones the
// Biorouter Browser goes by. A form has only its label to go by, so it is read more strictly than a
// page: a label that mentions a password at all is refused unless it plainly asks about something
// else ("Password policy"). Before there was that rule there was a list of words, `neverAsked` in
// the catalog, and it still holds: what it refuses stays refused, unless the words are the plain
// name of an ordinary thing, "Pin site infection", and the words right beside each thing on the list
// say so. So a question about passwords, however it is put, is not one Biorouter draws. The server's
// half is `a2ui/secret_words.rs`.
const rule = protectedWordRule(PROTECTED_WORDS);
const { labelParts, labelWords, always, spelled } = catalog.neverAsked;

/** The list as it was: which of its entries these words hold, spaces and marks left out. */
function neverAsked(text: string): string[] {
  const words = text.toLowerCase().split(/[^a-z0-9]/);
  const joined = words.join('');
  return [
    ...labelParts.filter((part) => joined.includes(part)),
    ...labelWords.filter((word) => words.includes(word)),
  ];
}

const THINGS = [...spelled, ...labelParts, ...labelWords];
const PARTS = labelParts.map((part) => ({
  part,
  usual: spelled.find((words) => words.replace(/ /g, '') === part) ?? part,
  // Whole words, however they are cut: "API keys", "securitycode", "pass word".
  cut: new RegExp(`\\b${[...part].join('[^a-z0-9]*')}(s?)\\b`, 'g'),
}));

/**
 * The words with each entry spelled as usual, as one of it and as they are, one or many. Null where an
 * entry hides in a word: "mypassword".
 */
function spelledOut(text: string): { one: string; many: string } | null {
  let one = text.toLowerCase().replace(/_/g, ' ');
  let many = one;
  let rest = one;
  for (const { usual, cut } of PARTS) {
    one = one.replace(cut, usual);
    many = many.replace(cut, `${usual}$1`);
    rest = rest.replace(cut, '\n');
  }
  const joined = rest.replace(/[^a-z0-9\n]/g, '');
  return PARTS.some(({ part }) => joined.includes(part)) ? null : { one, many };
}

/** The plain name of a thing the rule knows to be ordinary, however it is spelled. */
function isOrdinaryName(name: string): boolean {
  if (!rule.isPlainName(name) || rule.drawn(name)) return false;
  const usual = spelledOut(name);
  return !!usual && !rule.drawn(usual.one) && rule.isAnotherThing(usual.many, THINGS);
}

/** The list refuses these words, and they are more than the plain name of an ordinary thing. */
function isListed(text: string, name = text): boolean {
  const found = neverAsked(text);
  return found.length > 0 && (found.some((it) => always.includes(it)) || !isOrdinaryName(name));
}

/** The words a person reads ask for a password, a code, a card value, a key or an identity number. */
export function labelAsksForSecret(label: string): boolean {
  const text = plainText(label);
  return rule.drawn(text) || isListed(text);
}

/** The name a program gives a field says so: a strong word, or one the list refuses. */
export function nameAsksForSecret(given: string): boolean {
  const name = plainText(given);
  const verdict = rule.name(name);
  const strong = !!verdict && 'weight' in verdict && verdict.weight === 'strong';
  return strong || isListed(name, rule.nameWords(name));
}
