// The BAAM catalog's credit lines, for every surface that draws a skill or an
// extension: where each item came from and who made it, in the BAAM page's own
// words (the owner's rule of 2026-11-27; docs/extensions/provenance.md).
//
// The words are `credits.json`'s `line`, which landing/scripts/lib/credits.mjs
// writes with the same `creditLine` the page's cards use, so the page and the app
// never say it two ways. The daemon reads the live file through the registry's
// fetcher, cache and fallback (`GET /marketplace/credits`); this module asks it,
// and when it cannot answer (a daemon older than the route, a network or auth
// failure) reads the copy bundled with the app, `credits.fallback.json`, which
// build-registry.mjs writes with the same bytes as the published file. Both are
// read through the same rules as the daemon's reader, so a hostile answer is
// cleaned here too, and nothing here ever rejects: a view says less, it never
// goes blank or throws.
//
// Every value is plain text. Callers render it as a React text child or an
// InfoTip's `help`, never as markup, and build no link from it.

import { useEffect, useState } from 'react';
import { marketplaceCredits } from '../../api';
import { stripHiddenCharacters } from '../../utils/untrustedText';
import { marketplaceEntryFor, type BaamRegistry } from './registry';

/** The four origins (`docs/extensions/provenance.md`, "The four origins"). */
export type CreditOrigin = 'in-house' | 'ideas-derived' | 'adapted' | 'third-party';
const ORIGINS: ReadonlySet<string> = new Set([
  'in-house',
  'ideas-derived',
  'adapted',
  'third-party',
]);

export interface CreditEntry {
  origin?: CreditOrigin;
  /** The card and app line, word for word as the BAAM page prints it. */
  line: string;
}

export interface CreditsView {
  /** "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF." */
  curatedBy: string;
  extensions: Record<string, CreditEntry>;
  skills: Record<string, CreditEntry>;
  /** Where these came from: the daemon's three answers, or the copy bundled with the app. */
  source: 'live' | 'lastGood' | 'embedded' | 'bundled';
}

/** What one row shows: its credit line, and the curator line when one applies. */
export interface ItemCredit {
  line: string;
  curator: string | null;
}

/** The one version this reader understands (credits.mjs `CREDITS_VERSION`). */
export const CREDITS_VERSION = 1;
/** The daemon's `MAX_CREDIT_TEXT_BYTES`: a longer line is dropped. */
export const MAX_CREDIT_TEXT_BYTES = 512;
/** The daemon's `MAX_CREDIT_ENTRIES`: a map with more refuses the whole document. */
const MAX_CREDIT_ENTRIES = 4096;
/** Past the daemon's own 15 s fetch, as the registry's budget sits past main's. */
export const CREDITS_LOAD_BUDGET_MS = 16_000;
/** How long one answer serves every surface in this window. */
export const CREDITS_TTL_MS = 10 * 60_000;

/** The registry's id grammar (`marketplace.rs`, `validate_id`). */
const ID = /^[a-z0-9](?:[a-z0-9._-]{0,126}[a-z0-9])?$/;

/**
 * A line of text safe to show as one line: trimmed, non-empty, at most 512
 * bytes, and holding no character the renderer counts as hidden: a control
 * character, or any format character (the bidi marks, which would let a value
 * reorder the text around it, the zero-width run, the word joiners, the
 * byte-order mark and the tag block). The set is `stripHiddenCharacters`'s,
 * the renderer's one definition, never a list kept here. The value is refused
 * rather than cleaned, so a credit is shown as written or not at all. The
 * daemon's `clean_credit_text` keeps the same rule with its own one definition.
 */
export function cleanCreditText(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const text = value.trim();
  if (!text || stripHiddenCharacters(text) !== text) return null;
  if (new TextEncoder().encode(text).length > MAX_CREDIT_TEXT_BYTES) return null;
  return text;
}

const isRecord = (x: unknown): x is Record<string, unknown> =>
  !!x && typeof x === 'object' && !Array.isArray(x);

function readEntries(value: unknown): Record<string, CreditEntry> | null {
  if (!isRecord(value)) return null;
  const keys = Object.keys(value);
  if (keys.length > MAX_CREDIT_ENTRIES) return null;
  const out: Record<string, CreditEntry> = Object.create(null);
  for (const id of keys) {
    if (!ID.test(id) || id.includes('..')) continue;
    const entry = value[id];
    if (!isRecord(entry)) continue;
    const line = cleanCreditText(entry.line);
    if (!line) continue;
    const origin =
      typeof entry.origin === 'string' && ORIGINS.has(entry.origin.trim())
        ? (entry.origin.trim() as CreditOrigin)
        : undefined;
    out[id] = origin ? { origin, line } : { line };
  }
  return out;
}

/**
 * A `credits.json` document (the bundled copy, or the published file), read the
 * way the daemon reads it: `version` 1 exactly, a clean `curated_by`, and both
 * maps, else null; unknown fields ignored; an unusable entry dropped.
 */
export function readCreditsDocument(doc: unknown): CreditsView | null {
  if (!isRecord(doc) || doc.version !== CREDITS_VERSION) return null;
  const curatedBy = cleanCreditText(doc.curated_by);
  const extensions = readEntries(doc.extensions);
  const skills = readEntries(doc.skills);
  if (!curatedBy || !extensions || !skills) return null;
  return { curatedBy, extensions, skills, source: 'bundled' };
}

/** The daemon's `GET /marketplace/credits` answer, read through the same rules. */
export function readCreditsResponse(body: unknown): CreditsView | null {
  if (!isRecord(body)) return null;
  const curatedBy = cleanCreditText(body.curatedBy);
  const extensions = readEntries(body.extensions);
  const skills = readEntries(body.skills);
  if (!curatedBy || !extensions || !skills) return null;
  const source =
    body.source === 'live' || body.source === 'lastGood' || body.source === 'embedded'
      ? body.source
      : 'embedded';
  return { curatedBy, extensions, skills, source };
}

/** Resolves to null rather than rejecting once the budget is spent. */
function withBudget<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      () => {
        clearTimeout(timer);
        resolve(null);
      }
    );
  });
}

async function fromDaemon(): Promise<CreditsView | null> {
  try {
    // Inside the try: a test's module mock without this function throws on access.
    const response = await withBudget(
      marketplaceCredits<true>({ throwOnError: true }),
      CREDITS_LOAD_BUDGET_MS
    );
    return response ? readCreditsResponse(response.data) : null;
  } catch {
    return null;
  }
}

async function fromBundle(): Promise<CreditsView | null> {
  try {
    // Imported only when needed: the copy is about 0.4 MB.
    const bundled = await import('./credits.fallback.json');
    return readCreditsDocument((bundled as { default?: unknown }).default ?? bundled);
  } catch {
    return null;
  }
}

/** The daemon's credits, else the bundled copy, else null. Never rejects. */
export async function loadMarketplaceCredits(): Promise<CreditsView | null> {
  return (await fromDaemon()) ?? (await fromBundle());
}

let cached: { at: number; promise: Promise<CreditsView | null> } | null = null;

/** One answer per window for {@link CREDITS_TTL_MS}, shared by every surface. */
export function sharedMarketplaceCredits(now = Date.now()): Promise<CreditsView | null> {
  if (!cached || now - cached.at > CREDITS_TTL_MS) {
    cached = { at: now, promise: loadMarketplaceCredits() };
  }
  return cached.promise;
}

/** For tests: forget the shared answer. */
export function resetMarketplaceCreditsForTest(): void {
  cached = null;
}

/** The shared credits, `null` until they arrive (a row simply says less until then). */
export function useMarketplaceCredits(): CreditsView | null {
  const [credits, setCredits] = useState<CreditsView | null>(null);
  useEffect(() => {
    let cancelled = false;
    void sharedMarketplaceCredits().then((value) => {
      if (!cancelled) setCredits(value);
    });
    return () => {
      cancelled = true;
    };
  }, []);
  return credits;
}

// ---------------------------------------------------------------------------
// The formatter. Every surface goes through these, so a row in Browse, in
// Settings and on the BAAM page says the same words.

/** The entry for the first id the map holds, matched exactly: registry ids are lowercase. */
function lookup(
  map: Record<string, CreditEntry> | undefined,
  ids: Array<string | null | undefined>
) {
  if (!map) return null;
  for (const id of ids) {
    if (id && Object.prototype.hasOwnProperty.call(map, id)) return map[id];
  }
  return null;
}

/** A BAAM catalog row by its registry id (the Browse dialogs). */
export function registryCredit(
  credits: CreditsView | null,
  kind: 'skills' | 'extensions',
  id: string
): ItemCredit | null {
  const entry = lookup(credits?.[kind], [id]);
  return entry ? { line: entry.line, curator: credits?.curatedBy ?? null } : null;
}

/** What a skill's or bundle's own front matter states (`CatalogSkill`, `CatalogBundle`). */
export interface OwnCredit {
  credit?: string | null;
  curatedBy?: string | null;
  /** Which root it sits in (`SkillSource.kind`). Only `biorouter`'s can hold a BAAM install. */
  source?: { kind: string } | null;
}

/** Where the BAAM page's skills are released from; every registry download names it. */
const BAAM_SKILLS_REPOSITORY = ['baranzinilab', 'biorouter-skills'] as const;

/**
 * Whether an installed item may take the BAAM page's line for its id.
 *
 * Only Biorouter's own skills root holds BAAM installs: the Browse dialog and the model's
 * marketplace install both write there, and nothing else does. A skill in another root that
 * shares a BAAM id is somebody else's (Anthropic's own skill-creator in `~/.claude/skills`, a
 * person's own `python-scripting`, a project's, an extension's), and a line naming the lab
 * would name the wrong source and the wrong curator. A package also says where it came from:
 * Browse installs from a downloaded file and records no source URL, the model's install
 * records the BAAM release, and a package added from any other address (obra's superpowers
 * from its own repository) is not the BAAM item that shares its name.
 */
function mayTakeCatalogCredit(
  item: OwnCredit & { package?: { sourceUrl?: string | null } | null }
): boolean {
  if (item.source?.kind !== 'biorouter') return false;
  const sourceUrl = item.package?.sourceUrl;
  if (!sourceUrl) return true;
  try {
    const url = new URL(sourceUrl);
    if (url.protocol !== 'https:' || url.hostname.toLowerCase() !== 'github.com') return false;
    const [owner, repository] = url.pathname.split('/').filter(Boolean);
    return (
      owner?.toLowerCase() === BAAM_SKILLS_REPOSITORY[0] &&
      repository?.toLowerCase() === BAAM_SKILLS_REPOSITORY[1]
    );
  } catch {
    return false;
  }
}

function ownCredit(own: OwnCredit, fallbackCurator: string | null): ItemCredit | null {
  const line = cleanCreditText(own.credit);
  if (!line) return null;
  return { line, curator: cleanCreditText(own.curatedBy) ?? fallbackCurator };
}

/**
 * An installed skill's credit: its own front matter first (what is installed),
 * else, for a skill in Biorouter's own root, the BAAM line for its folder name or
 * its name (what the page shows until the item's next release carries the front
 * matter). The curator is the file's own, else the catalog's when the line came
 * from the catalog or the skill is Biorouter's own; a person's own skill is not
 * curated by the lab, and a skill in any other root takes no catalog line.
 */
export function skillCredit(
  credits: CreditsView | null,
  skill: OwnCredit & { name: string; slug?: string | null; builtin?: boolean }
): ItemCredit | null {
  const labCurator = credits?.curatedBy ?? null;
  const own = ownCredit(skill, skill.builtin ? labCurator : null);
  if (own) return own;
  if (!mayTakeCatalogCredit(skill)) return null;
  const folder = skill.slug ? (skill.slug.split('/').pop() ?? null) : null;
  const entry = lookup(credits?.skills, [folder, skill.name]);
  return entry ? { line: entry.line, curator: labCurator } : null;
}

/**
 * An installed bundle's credit: its members' agreed front matter, else, for a
 * BAAM install ({@link mayTakeCatalogCredit}), the BAAM line for its folder or an
 * alias of it. Never by its display name, which a manifest picks for itself.
 */
export function bundleCredit(
  credits: CreditsView | null,
  bundle: OwnCredit & {
    name: string;
    builtin?: boolean;
    package?: { sourceUrl?: string | null } | null;
  },
  aliases: Array<string | null | undefined> = []
): ItemCredit | null {
  const labCurator = credits?.curatedBy ?? null;
  const own = ownCredit(bundle, bundle.builtin ? labCurator : null);
  if (own) return own;
  if (!mayTakeCatalogCredit(bundle)) return null;
  const entry = lookup(credits?.skills, [bundle.name, ...aliases]);
  return entry ? { line: entry.line, curator: labCurator } : null;
}

/**
 * An installed extension's credit, by the registry entry its name resolves to
 * (`marketplaceEntryFor`, the lookup the row's provenance sentence uses).
 */
export function extensionCredit(
  credits: CreditsView | null,
  registry: BaamRegistry | null | undefined,
  name: string
): ItemCredit | null {
  if (!credits || !registry) return null;
  const entry = marketplaceEntryFor(registry, name);
  return entry ? registryCredit(credits, 'extensions', entry.id) : null;
}

/** The InfoTip text: the credit line, then the curator line. Two sentences, the InfoTip's limit. */
export function creditHelp(credit: ItemCredit): string {
  return credit.curator ? `${credit.line} ${credit.curator}` : credit.line;
}
