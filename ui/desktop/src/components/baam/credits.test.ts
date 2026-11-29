import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import bundled from './credits.fallback.json';
import {
  bundleCredit,
  cleanCreditText,
  creditHelp,
  extensionCredit,
  loadMarketplaceCredits,
  readCreditsDocument,
  readCreditsResponse,
  registryCredit,
  resetMarketplaceCreditsForTest,
  sharedMarketplaceCredits,
  skillCredit,
  CREDITS_TTL_MS,
  type CreditsView,
} from './credits';
import type { BaamRegistry } from './registry';

const mocks = vi.hoisted(() => ({ marketplaceCredits: vi.fn() }));
vi.mock('../../api', () => ({
  marketplaceCredits: (...a: unknown[]) => mocks.marketplaceCredits(...a),
}));

const CURATED = 'Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.';
const MADE = 'Made by the Baranzini Lab (Wanjun Gu, UCSF).';
const PHI = 'Adapted from medsci-skills by Aperivue (MIT).';

function doc(extra: Record<string, unknown> = {}) {
  return {
    version: 1,
    source: 'https://biorouter.ucsf.edu/baam',
    curated_by: CURATED,
    made_by_lab: MADE,
    extensions: { cdwagent: { status: 'active', origin: 'in-house', line: MADE, sources: [] } },
    skills: { 'phi-deidentification': { origin: 'adapted', line: PHI } },
    ...extra,
  };
}

beforeEach(() => {
  mocks.marketplaceCredits.mockReset();
  resetMarketplaceCreditsForTest();
});
afterEach(() => vi.useRealTimers());

describe('readCreditsDocument, the reader the bundled copy goes through', () => {
  it('reads a version 1 file to its lines', () => {
    const view = readCreditsDocument(doc());
    expect(view).toEqual({
      curatedBy: CURATED,
      extensions: { cdwagent: { origin: 'in-house', line: MADE } },
      skills: { 'phi-deidentification': { origin: 'adapted', line: PHI } },
      source: 'bundled',
    });
  });

  it('refuses a malformed document', () => {
    for (const bad of [null, 'text', [1, 2], 7, { version: 1 }]) {
      expect(readCreditsDocument(bad)).toBeNull();
    }
    for (const missing of ['extensions', 'skills', 'curated_by']) {
      const d: Record<string, unknown> = doc();
      delete d[missing];
      expect(readCreditsDocument(d), missing).toBeNull();
    }
    expect(readCreditsDocument(doc({ skills: [] }))).toBeNull();
    expect(readCreditsDocument(doc({ curated_by: 'one\ntwo' }))).toBeNull();
  });

  it('refuses any version but 1', () => {
    for (const version of [0, 2, '1', 1.5, null, undefined]) {
      expect(readCreditsDocument(doc({ version })), String(version)).toBeNull();
    }
  });

  it('refuses a map with more entries than the daemon keeps', () => {
    const many = Object.fromEntries(
      Array.from({ length: 4097 }, (_, i) => [`skill-${i}`, { line: MADE }])
    );
    expect(readCreditsDocument(doc({ skills: many }))).toBeNull();
  });

  it('ignores unknown fields at every level', () => {
    const view = readCreditsDocument(
      doc({
        a_future_field: { nested: [1] },
        skills: { 'phi-deidentification': { origin: 'adapted', line: PHI, future: true } },
      })
    );
    expect(view?.skills['phi-deidentification']).toEqual({ origin: 'adapted', line: PHI });
  });

  it('drops a bad entry and keeps the rest', () => {
    const view = readCreditsDocument(
      doc({
        skills: {
          good: { origin: 'third-party', line: 'From bioSkills by GPTomics (MIT).' },
          'no-line': { origin: 'adapted' },
          'empty-line': { line: '  ' },
          'two-lines': { line: 'one\ntwo' },
          bidi: { line: 'Made by \u202ethe lab' },
          long: { line: 'x'.repeat(513) },
          'Bad Id': { line: MADE },
          '../escape': { line: MADE },
          'not-an-object': 'Made by',
          'odd-origin': { origin: 'native', line: MADE },
        },
      })
    );
    expect(Object.keys(view?.skills ?? {}).sort()).toEqual(['good', 'odd-origin']);
    expect(view?.skills['odd-origin']).toEqual({ line: MADE });
  });

  it('reads the copy bundled with the app, with a line for every BAAM item it lists', () => {
    const view = readCreditsDocument(bundled);
    expect(view?.curatedBy).toBe(CURATED);
    expect(view?.skills['phi-deidentification']?.line).toBe(PHI);
    expect(view?.extensions.cdwagent?.line).toBe(MADE);
  });
});

describe('readCreditsResponse, the daemon answer', () => {
  it('reads the route shape and cleans it like the file', () => {
    const view = readCreditsResponse({
      source: 'lastGood',
      curatedBy: CURATED,
      extensions: {},
      skills: { x: { line: PHI, origin: 'adapted' }, y: { line: 'a\u0007b' } },
    });
    expect(view).toEqual({
      curatedBy: CURATED,
      extensions: {},
      skills: { x: { line: PHI, origin: 'adapted' } },
      source: 'lastGood',
    });
    expect(readCreditsResponse({ curatedBy: CURATED, skills: {} })).toBeNull();
  });
});

describe('cleanCreditText', () => {
  it('keeps one clean line and nothing else', () => {
    expect(cleanCreditText('  Made by the lab.  ')).toBe('Made by the lab.');
    for (const bad of ['', '   ', 'a\nb', 'a\tb', 'a\u200eb', 'a\u2066b', 7, null, undefined]) {
      expect(cleanCreditText(bad), JSON.stringify(bad)).toBeNull();
    }
    // 512 bytes, not 512 characters: an accented letter is two.
    expect(cleanCreditText('é'.repeat(256))).not.toBeNull();
    expect(cleanCreditText('é'.repeat(257))).toBeNull();
  });
});

describe('loadMarketplaceCredits', () => {
  it("uses the daemon's answer", async () => {
    mocks.marketplaceCredits.mockResolvedValue({
      data: { source: 'live', curatedBy: CURATED, extensions: {}, skills: { x: { line: MADE } } },
    });
    const view = await loadMarketplaceCredits();
    expect(view?.source).toBe('live');
    expect(view?.skills.x?.line).toBe(MADE);
  });

  it('falls back to the bundled copy when the daemon is older or unreachable', async () => {
    mocks.marketplaceCredits.mockRejectedValue(new Error('404 Not Found'));
    const view = await loadMarketplaceCredits();
    expect(view?.source).toBe('bundled');
    expect(view?.skills['phi-deidentification']?.line).toBe(PHI);
  });

  it('falls back when the API client has no such function (a module mock, an old client)', async () => {
    mocks.marketplaceCredits.mockImplementation(() => {
      throw new TypeError('marketplaceCredits is not a function');
    });
    expect((await loadMarketplaceCredits())?.source).toBe('bundled');
  });

  it('falls back when the daemon answers with something it cannot read', async () => {
    mocks.marketplaceCredits.mockResolvedValue({ data: { version: 2 } });
    expect((await loadMarketplaceCredits())?.source).toBe('bundled');
  });

  it('serves one answer per window until it is ten minutes old', async () => {
    mocks.marketplaceCredits.mockResolvedValue({
      data: { source: 'live', curatedBy: CURATED, extensions: {}, skills: {} },
    });
    await sharedMarketplaceCredits(1_000);
    await sharedMarketplaceCredits(2_000);
    expect(mocks.marketplaceCredits).toHaveBeenCalledTimes(1);
    await sharedMarketplaceCredits(1_000 + CREDITS_TTL_MS + 1);
    expect(mocks.marketplaceCredits).toHaveBeenCalledTimes(2);
  });
});

describe('the formatter', () => {
  const credits: CreditsView = {
    curatedBy: CURATED,
    extensions: { cdwagent: { line: MADE, origin: 'in-house' } },
    skills: {
      'phi-deidentification': { line: PHI, origin: 'adapted' },
      'single-cell': { line: 'From bioSkills by GPTomics (MIT).', origin: 'third-party' },
    },
    source: 'live',
  };

  it('gives a BAAM row its line and the curator', () => {
    expect(registryCredit(credits, 'skills', 'phi-deidentification')).toEqual({
      line: PHI,
      curator: CURATED,
    });
    expect(registryCredit(credits, 'skills', 'unknown')).toBeNull();
    expect(registryCredit(null, 'skills', 'phi-deidentification')).toBeNull();
  });

  it("prefers a skill's own front matter, with its own curator", () => {
    expect(
      skillCredit(credits, {
        name: 'phi-deidentification',
        credit: 'Adapted from medsci-skills by Aperivue (MIT), version 2.',
        curatedBy: 'Curated by someone else.',
      })
    ).toEqual({
      line: 'Adapted from medsci-skills by Aperivue (MIT), version 2.',
      curator: 'Curated by someone else.',
    });
  });

  it("falls back to the catalog by the skill's folder, then its name", () => {
    expect(skillCredit(credits, { name: 'deid', slug: 'phi-deidentification' })).toEqual({
      line: PHI,
      curator: CURATED,
    });
    expect(skillCredit(credits, { name: 'Phi-Deidentification' })?.line).toBe(PHI);
    expect(skillCredit(credits, { name: 'my-own-skill' })).toBeNull();
  });

  it("does not call a person's own skill curated by the lab, and does call a built-in so", () => {
    expect(skillCredit(credits, { name: 'mine', credit: 'Written by me.' })).toEqual({
      line: 'Written by me.',
      curator: null,
    });
    expect(skillCredit(credits, { name: 'about-biorouter', credit: MADE, builtin: true })).toEqual({
      line: MADE,
      curator: CURATED,
    });
  });

  it('ignores a front matter credit that is not one clean line', () => {
    expect(skillCredit(credits, { name: 'phi-deidentification', credit: 'a\u202eb' })?.line).toBe(
      PHI
    );
  });

  it('finds a bundle by its folder, an alias or its display name', () => {
    expect(bundleCredit(credits, { name: 'single-cell' })?.line).toMatch(/^From bioSkills/);
    expect(
      bundleCredit(credits, { name: 'd92c1c985d54-single-cell' }, ['single-cell'])?.line
    ).toMatch(/^From bioSkills/);
    expect(bundleCredit(credits, { name: 'sc', displayName: 'single-cell' })?.line).toMatch(
      /^From bioSkills/
    );
  });

  it('finds an installed extension through its registry entry', () => {
    const registry = {
      version: 2,
      source: 'x',
      extensions: [
        {
          id: 'cdwagent',
          name: 'CDWAgent',
          organization: 'BaranziniLab · UCSF',
          version: 'v0.7.0',
          description: '',
          tags: [],
          github: '',
          download: '',
          filename: 'cdwagent.brxt',
          extension_name: 'cdwagent',
        },
      ],
      skills: [],
    } as BaamRegistry;
    expect(extensionCredit(credits, registry, 'CDWAgent')).toEqual({
      line: MADE,
      curator: CURATED,
    });
    expect(extensionCredit(credits, registry, 'developer')).toBeNull();
    expect(extensionCredit(null, registry, 'CDWAgent')).toBeNull();
    expect(extensionCredit(credits, null, 'CDWAgent')).toBeNull();
  });

  it('joins the line and the curator for an InfoTip', () => {
    expect(creditHelp({ line: MADE, curator: CURATED })).toBe(`${MADE} ${CURATED}`);
    expect(creditHelp({ line: MADE, curator: null })).toBe(MADE);
  });
});
