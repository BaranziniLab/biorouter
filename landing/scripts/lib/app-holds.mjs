// Skills the app marketplace holds back although biorouter-skills still lists them.
//
// landing/catalog/app-holds.json names them. A held skill is left out of the
// skills.json mirror, so every generator and check that reads the mirror (the
// registry, the credits, the card and download checks) treats it as absent, and
// the mirror comparison removes the same items from the upstream catalog before
// it compares. Nothing else about the mirror changes: it is still catalog.json at
// one commit, byte for byte, minus the held items and the source_commit line.
//
// The skill keeps its published ZIP and its row upstream. Lifting a hold is
// deleting its entry and running sync-skill-catalog.mjs again.

import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

export const HOLDS_FILE = 'app-holds.json';

const ID = /^[a-z0-9][a-z0-9-]*$/;

/**
 * The held ids in a catalog directory; empty when there is no holds file. The file
 * is refused when it is not {"format": 1, "held": [...]}, when an entry is not an
 * object with an id of lowercase letters, digits and hyphens and a reason, or
 * when one id is held twice.
 */
export function readHeldIds(catalogDir) {
  const path = join(catalogDir, HOLDS_FILE);
  if (!existsSync(path)) return [];
  const doc = JSON.parse(readFileSync(path, 'utf8'));
  if (doc?.format !== 1 || !Array.isArray(doc.held)) throw new Error(`${path} must be {"format": 1, "held": [...]}`);
  const seen = new Set();
  return doc.held.map((h) => {
    if (typeof h?.id !== 'string' || !h.id || typeof h.reason !== 'string' || !h.reason) {
      throw new Error(`${path}: every held entry needs an id and a reason`);
    }
    if (!ID.test(h.id)) throw new Error(`${path}: the held id "${h.id}" is not a skill id (lowercase letters, digits and hyphens)`);
    if (seen.has(h.id)) throw new Error(`${path}: "${h.id}" is held twice`);
    seen.add(h.id);
    return h.id;
  });
}

/**
 * The held ids that upstream catalog.json does not list. A hold on an id that
 * matches nothing holds nothing: a typo, or a skill renamed upstream, would let
 * the skill back onto the shelf at the next sync while every comparison still
 * passed, because upstream minus nothing equals the mirror.
 */
export function heldIdsMissingUpstream(catalogText, heldIds) {
  if (heldIds.length === 0) return [];
  const listed = new Set(JSON.parse(catalogText).items.map((item) => item.id));
  return heldIds.filter((id) => !listed.has(id));
}

/**
 * catalog.json text without its held items, in the catalog's own two-space format.
 * The text is parsed and written again, so an upstream change to catalog.json's
 * formatting makes the mirror comparison fail while a hold exists; the fix is to
 * sync again, not to loosen the comparison.
 */
export function withoutHeld(catalogText, heldIds) {
  if (heldIds.length === 0) return catalogText;
  const doc = JSON.parse(catalogText);
  doc.items = doc.items.filter((item) => !heldIds.includes(item.id));
  return `${JSON.stringify(doc, null, 2)}\n`;
}
