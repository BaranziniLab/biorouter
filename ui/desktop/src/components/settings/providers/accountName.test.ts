import { describe, expect, it } from 'vitest';
import {
  ACCOUNT_NAME_RULE,
  accountDisplayName,
  accountNameProblem,
  accountNameTaken,
  cleanAccountName,
  isValidAccountName,
  sameAccountName,
} from './accountName';

/** The daemon's rule (`provider_profiles.rs`, `clean_account_name`), answered before a request. */
describe('account names', () => {
  it('keeps letters in any script, digits, spaces, dots, hyphens and underscores', () => {
    expect(isValidAccountName('Lab')).toBe(true);
    expect(isValidAccountName('Wet lab 2.0_b-side')).toBe(true);
    expect(isValidAccountName('Labor Ökologie')).toBe(true);
    expect(isValidAccountName('研究室')).toBe(true);
    expect(isValidAccountName('a'.repeat(40))).toBe(true);
  });

  it('refuses brackets, quotes, line breaks, tabs, an empty name and a long one', () => {
    for (const name of ['bad (name)', 'say "hi"', 'two\nlines', 'tab\there', '', '   ']) {
      expect(isValidAccountName(name)).toBe(false);
    }
    expect(isValidAccountName('a'.repeat(41))).toBe(false);
  });

  it('stores a name with its spaces collapsed and its ends trimmed', () => {
    expect(cleanAccountName('  Wet   lab ')).toBe('Wet lab');
    // The limit counts the stored name, so spaces that collapse do not count.
    expect(isValidAccountName(`  ${'a'.repeat(40)}  `)).toBe(true);
  });

  it('reads two names as one when they match with case folded', () => {
    expect(sameAccountName('Lab', ' lab ')).toBe(true);
    expect(sameAccountName('Wet  Lab', 'wet lab')).toBe(true);
    expect(sameAccountName('Lab', 'Lab 2')).toBe(false);
  });

  it('answers a taken name with the daemon sentence, article and all', () => {
    expect(accountNameTaken('OpenAI', 'Lab')).toBe('You already have an OpenAI account named Lab.');
    expect(accountNameTaken('Claude Code', ' home ')).toBe(
      'You already have a Claude Code account named home.'
    );
  });

  it('says what is wrong with a name, or nothing', () => {
    expect(accountNameProblem('Lab', 'Codex', ['Home', 'work'])).toBeNull();
    expect(accountNameProblem('WORK', 'Codex', ['Home', 'work'])).toBe(
      'You already have a Codex account named WORK.'
    );
    expect(accountNameProblem('bad (name)', 'Codex', [])).toBe(ACCOUNT_NAME_RULE);
  });

  it('names an account the way the pickers do', () => {
    expect(accountDisplayName('Claude Code', 'Lab')).toBe('Claude Code (Lab)');
  });
});
