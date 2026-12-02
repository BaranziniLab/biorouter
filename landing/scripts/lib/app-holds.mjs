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

/** The held ids in a catalog directory; empty when there is no holds file. */
export function readHeldIds(catalogDir) {
  const path = join(catalogDir, HOLDS_FILE);
  if (!existsSync(path)) return [];
  const doc = JSON.parse(readFileSync(path, 'utf8'));
  if (doc?.format !== 1 || !Array.isArray(doc.held)) throw new Error(`${path} must be {"format": 1, "held": [...]}`);
  return doc.held.map((h) => {
    if (typeof h?.id !== 'string' || !h.id || typeof h.reason !== 'string' || !h.reason) {
      throw new Error(`${path}: every held entry needs an id and a reason`);
    }
    return h.id;
  });
}

/** catalog.json text without its held items, in the catalog's own two-space format. */
export function withoutHeld(catalogText, heldIds) {
  if (heldIds.length === 0) return catalogText;
  const doc = JSON.parse(catalogText);
  doc.items = doc.items.filter((item) => !heldIds.includes(item.id));
  return `${JSON.stringify(doc, null, 2)}\n`;
}
