// Approved skill rows the app marketplace lists before a full skills catalog sync.
//
// landing/catalog/app-skill-addition.json pins each row by id, upstream commit,
// version and release SHA-256:
//
//   {"format": 2, "additions": [{"id", "commit", "version", "sha256"}, ...]}
//
// The skills.json mirror keeps its base source_commit and appends each pinned row,
// copied from catalog.json at that row's own commit, in the order the file lists
// them. The check and the credits read the same pins, so a row's credit links
// point at its own commit. Remove a pin when the base moves to a commit that
// already holds the row.

import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { withoutHeld } from './app-holds.mjs';
import { withoutCrossKindBaseline } from './mirror-baseline.mjs';

export const ADDITIONS_FILE = 'app-skill-addition.json';
const FORMAT = 2;
const ENTRY_KEYS = ['commit', 'id', 'sha256', 'version'];

function validEntry(entry) {
  return (
    entry !== null && typeof entry === 'object' && !Array.isArray(entry) &&
    JSON.stringify(Object.keys(entry).sort()) === JSON.stringify(ENTRY_KEYS) &&
    typeof entry.id === 'string' && /^[a-z0-9][a-z0-9-]*$/.test(entry.id) &&
    typeof entry.commit === 'string' && /^[0-9a-f]{40}$/.test(entry.commit) &&
    typeof entry.version === 'string' && /^\d+\.\d+\.\d+$/.test(entry.version) &&
    typeof entry.sha256 === 'string' && /^[0-9a-f]{64}$/.test(entry.sha256)
  );
}

/**
 * The pinned additions in a catalog directory, in file order; empty when there is
 * no additions file. The file is refused unless it is {"format": 2, "additions":
 * [...]} with at least one entry, every entry is exactly an id, a full commit, a
 * plain version and a SHA-256, and no id is pinned twice.
 */
export function readAppSkillAdditions(dir) {
  const path = join(dir, ADDITIONS_FILE);
  if (!existsSync(path)) return [];

  const doc = JSON.parse(readFileSync(path, 'utf8'));
  if (doc?.format !== FORMAT || Object.keys(doc).length !== 2 || !Array.isArray(doc.additions) || doc.additions.length === 0) {
    throw new Error(`${path} must be {"format": ${FORMAT}, "additions": [...]} with at least one pinned skill`);
  }
  const seen = new Set();
  for (const entry of doc.additions) {
    if (!validEntry(entry)) {
      throw new Error(`${path} must pin each skill by id, commit, version and SHA-256 and nothing else`);
    }
    if (seen.has(entry.id)) throw new Error(`${path} pins ${entry.id} twice`);
    seen.add(entry.id);
  }
  return doc.additions;
}

/** skills.json with its pinned additions attached as appAdditions (absent when there are none). */
export function readSkillsCatalog(dir) {
  const catalog = JSON.parse(readFileSync(join(dir, 'skills.json'), 'utf8'));
  for (const key of ['appAddition', 'appAdditions']) {
    if (catalog && Object.hasOwn(catalog, key)) {
      throw new Error(`${key} belongs in ${ADDITIONS_FILE}`);
    }
  }
  const additions = readAppSkillAdditions(dir);
  return additions.length ? { ...catalog, appAdditions: additions } : catalog;
}

/** The distinct commits the additions are pinned to, in first-use order. */
export function additionCommits(additions = []) {
  return [...new Set(additions.map((a) => a.commit))];
}

export function pinnedSkillRow(catalog, addition) {
  if (catalog?.format !== 2 || !Array.isArray(catalog.items)) {
    throw new Error('expected a format 2 skills catalog');
  }
  const rows = catalog.items.filter((row) => row?.id === addition.id);
  const [row] = rows;
  if (rows.length !== 1 || row.status !== 'active' || row.version !== addition.version ||
      row.release?.sha256 !== addition.sha256 || row.release.tag !== `skill-${addition.id}` ||
      row.release.asset !== `${addition.id}.zip`) {
    throw new Error(`${addition.id} must have one active row matching the pinned release, version and SHA-256`);
  }
  return row;
}

const serialize = (doc) => `${JSON.stringify(doc, null, 2)}\n`;
/** An error about one addition; `additionId` lets a check name it. */
const additionError = (id, message) => Object.assign(new Error(message), { additionId: id });

/**
 * The mirror's expected text: the base catalog without held rows and without its
 * cross-kind baseline entries (lib/mirror-baseline.mjs), then each pinned row
 * from catalog.json at its own commit. `supplementals` maps each addition commit
 * to that commit's catalog.json text.
 */
export function projectSkillsCatalog(base, held, additions = [], supplementals = new Map()) {
  const kept = withoutCrossKindBaseline(withoutHeld(base, held));
  if (additions.length === 0) return kept;

  const catalog = JSON.parse(kept);
  if (serialize(catalog) !== kept) {
    throw new Error('the base skills catalog must use the canonical two-space format to preserve its existing records');
  }
  const parsed = new Map();
  for (const addition of additions) {
    if (held.includes(addition.id)) {
      throw additionError(addition.id, `${addition.id} is held by the app`);
    }
    if (catalog.items.some((row) => row.id === addition.id)) {
      throw additionError(addition.id, `${addition.id} is already in the base catalog; remove its app addition before changing the base pin`);
    }
    if (!parsed.has(addition.commit)) {
      const text = supplementals.get(addition.commit);
      if (typeof text !== 'string') throw additionError(addition.id, `${addition.id}: no catalog.json was read at ${addition.commit}`);
      parsed.set(addition.commit, JSON.parse(text));
    }
    try {
      catalog.items.push(pinnedSkillRow(parsed.get(addition.commit), addition));
    } catch (e) {
      throw additionError(addition.id, e.message);
    }
  }
  return serialize(catalog);
}
