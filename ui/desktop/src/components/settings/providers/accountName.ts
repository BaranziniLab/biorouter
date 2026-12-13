/**
 * A provider account's name, as the person types it ("Lab", "Wet lab 2"). The daemon holds the
 * rule (`provider_profiles.rs`, `clean_account_name`) and refuses a name that breaks it; these
 * helpers say the same thing before a request is sent, so the field can answer as the person
 * types.
 */

/** The longest name, in characters, after the ends are trimmed. */
export const ACCOUNT_NAME_LIMIT = 40;

/** What the field says when a name breaks the rule. */
export const ACCOUNT_NAME_RULE = `Use 1 to ${ACCOUNT_NAME_LIMIT} letters, digits, spaces, dots, hyphens or underscores.`;

/** Letters and digits in any script, spaces, `.`, `-` and `_`; a tab or a line break is none. */
const ALLOWED = /^[\p{Alphabetic}\p{N} ._-]*$/u;

/** The name as it is stored: inner runs of spaces collapsed, the ends trimmed. */
export function cleanAccountName(name: string): string {
  return name.split(' ').filter(Boolean).join(' ');
}

/** Whether a name keeps the rule, as the daemon reads it. */
export function isValidAccountName(name: string): boolean {
  if (!ALLOWED.test(name)) return false;
  const length = [...cleanAccountName(name)].length;
  return length >= 1 && length <= ACCOUNT_NAME_LIMIT;
}

/** Two names are one name when they read the same with case folded. */
export function sameAccountName(a: string, b: string): boolean {
  return cleanAccountName(a).toLowerCase() === cleanAccountName(b).toLowerCase();
}

/** The sentence the daemon answers a taken name with, for the field to show before it asks. */
export function accountNameTaken(providerName: string, name: string): string {
  const article = /^[aeiou]/i.test(providerName) ? 'an' : 'a';
  return `You already have ${article} ${providerName} account named ${cleanAccountName(name)}.`;
}

/**
 * What is wrong with a name, or `null` when it can be saved. `taken` holds the names the
 * provider's other accounts read by (an unnamed account reads by its alias) and its main
 * account's name.
 */
export function accountNameProblem(
  name: string,
  providerName: string,
  taken: readonly string[]
): string | null {
  if (!isValidAccountName(name)) return ACCOUNT_NAME_RULE;
  if (taken.some((other) => sameAccountName(other, name))) {
    return accountNameTaken(providerName, name);
  }
  return null;
}

/** The account as the model pickers name it: "Claude Code (Lab)". */
export function accountDisplayName(providerName: string, label: string): string {
  return `${providerName} (${label})`;
}
