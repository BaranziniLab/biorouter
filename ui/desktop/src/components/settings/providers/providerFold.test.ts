import { describe, expect, it } from 'vitest';
import type { ProviderDetails } from '../../../api';
import {
  FOLDED_PROVIDER_ROWS,
  arrangeProviders,
  foldProviders,
  foldedProviders,
} from './providerFold';

const provider = (
  name: string,
  over: Partial<Pick<ProviderDetails, 'is_configured' | 'unavailable_reason'>> = {}
) => ({ name, is_configured: false, ...over }) as ProviderDetails;

/** A section as `getOrderedProviderGroups` gives it: the pinned three, then by name. */
const SECTION = [
  'anthropic',
  'openai',
  'google',
  'azure_openai',
  'baseten',
  'databricks',
  'groq',
  'mistral',
  'openrouter',
  'venice',
  'xai',
  'zai',
];
const section = (setUp: readonly string[] = []) =>
  SECTION.map((name) => provider(name, { is_configured: setUp.includes(name) }));
const names = (rows: readonly ProviderDetails[]) => rows.map((row) => row.name);
const none = new Set<string>();

describe('foldProviders', () => {
  it('leads with what is in use, then what is set up, then the order the section had', () => {
    const { order } = foldProviders(section(['baseten', 'openai', 'zai']), new Set(['zai']));
    expect(order).toEqual([
      'zai',
      'openai',
      'baseten',
      ...SECTION.filter((name) => !['zai', 'openai', 'baseten'].includes(name)),
    ]);
  });

  it('counts a provider whose saved setup cannot run just now as set up', () => {
    const rows = SECTION.map((name) =>
      provider(name, name === 'venice' ? { unavailable_reason: 'The command is missing.' } : {})
    );
    expect(foldProviders(rows, none).order[0]).toBe('venice');
  });

  it('leads with a provider in use that is not set up', () => {
    expect(foldProviders(section(['groq']), new Set(['xai'])).order.slice(0, 2)).toEqual([
      'xai',
      'groq',
    ]);
  });

  it('opens on five suggestions when nothing is set up', () => {
    expect(foldProviders(section(), none).shown).toEqual(SECTION.slice(0, FOLDED_PROVIDER_ROWS));
  });

  it('tops up what is set up to five rows', () => {
    expect(foldProviders(section(['groq', 'xai']), none).shown).toEqual([
      'groq',
      'xai',
      'anthropic',
      'openai',
      'google',
    ]);
  });

  it('shows every provider that is set up, however many', () => {
    const setUp = SECTION.slice(2, 11);
    expect(foldProviders(section(setUp), none).shown).toEqual(setUp);
  });

  it('never folds to hide fewer than three', () => {
    const short = section().slice(0, FOLDED_PROVIDER_ROWS + 2);
    expect(foldProviders(short, none).shown).toEqual(names(short));
    const longer = section().slice(0, FOLDED_PROVIDER_ROWS + 3);
    expect(foldProviders(longer, none).shown).toHaveLength(FOLDED_PROVIDER_ROWS);
  });

  it('keeps a provider and its accounts together, in the standing of the best of them', () => {
    const rows = [
      ...section(['openai']),
      provider('xai@lab', { is_configured: true }),
      provider('xai@clinic', { is_configured: true }),
    ];
    const { order, shown } = foldProviders(rows, new Set(['xai@clinic']));
    expect(order.slice(0, 4)).toEqual(['xai', 'xai@lab', 'xai@clinic', 'openai']);
    expect(shown).toEqual(['xai', 'xai@lab', 'xai@clinic', 'openai', 'anthropic']);
  });
});

describe('arrangeProviders', () => {
  it('keeps the order it was given when what is set up changes', () => {
    const { order } = foldProviders(section(), none);
    expect(names(arrangeProviders(section(['zai', 'venice']), order))).toEqual(SECTION);
  });

  it('drops a provider that is gone, and adds a new one at the end', () => {
    const rows = [
      provider('custom_lab', { is_configured: true }),
      ...section().filter((row) => row.name !== 'groq'),
    ];
    expect(names(arrangeProviders(rows, SECTION))).toEqual([
      ...SECTION.filter((name) => name !== 'groq'),
      'custom_lab',
    ]);
  });

  it('puts a new account after its provider and the accounts that were there', () => {
    const order = ['openai', 'openai@lab', 'anthropic'];
    const rows = [...order, 'openai@clinic'].map((name) => provider(name));
    expect(names(arrangeProviders(rows, order))).toEqual([
      'openai',
      'openai@lab',
      'openai@clinic',
      'anthropic',
    ]);
  });
});

describe('foldedProviders', () => {
  const fold = foldProviders(section(), none);

  it('draws the rows the section opened with', () => {
    expect(names(foldedProviders(section(), fold, () => false))).toEqual(fold.shown);
  });

  it('keeps a row that stays in its own place, and one that has just arrived', () => {
    const rows = arrangeProviders([...section(), provider('custom_lab')], fold.order);
    expect(names(foldedProviders(rows, fold, (row) => row.name === 'mistral'))).toEqual([
      ...fold.shown,
      'mistral',
      'custom_lab',
    ]);
  });

  it('draws everything once fewer than three rows would be hidden', () => {
    const open = new Set(SECTION.slice(0, SECTION.length - 2));
    expect(names(foldedProviders(section(), fold, (row) => open.has(row.name)))).toEqual(SECTION);
  });
});
