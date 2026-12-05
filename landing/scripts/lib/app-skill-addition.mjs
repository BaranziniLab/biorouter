import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { withoutHeld } from './app-holds.mjs';

export function readAppSkillAddition(dir) {
  const path = join(dir, 'app-skill-addition.json');
  if (!existsSync(path)) return null;

  const entry = JSON.parse(readFileSync(path, 'utf8'));
  if (
    entry?.format !== 1 || Object.keys(entry).length !== 5 ||
    typeof entry.id !== 'string' || !/^[a-z0-9][a-z0-9-]*$/.test(entry.id) ||
    typeof entry.commit !== 'string' || !/^[0-9a-f]{40}$/.test(entry.commit) ||
    typeof entry.version !== 'string' || !/^\d+\.\d+\.\d+$/.test(entry.version) ||
    typeof entry.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(entry.sha256)
  ) {
    throw new Error(`${path} must pin one skill by id, commit, version and SHA-256 (format 1)`);
  }
  return entry;
}

export function readSkillsCatalog(dir) {
  const catalog = JSON.parse(readFileSync(join(dir, 'skills.json'), 'utf8'));
  if (catalog && Object.hasOwn(catalog, 'appAddition')) {
    throw new Error('appAddition belongs in app-skill-addition.json');
  }
  const addition = readAppSkillAddition(dir);
  return addition ? { ...catalog, appAddition: addition } : catalog;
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

export function projectSkillsCatalog(base, held, addition, supplemental) {
  const kept = withoutHeld(base, held);
  if (!addition) return kept;
  if (held.includes(addition.id)) {
    throw new Error(`${addition.id} is held by the app`);
  }

  const catalog = JSON.parse(kept);
  if (catalog.items.some((row) => row.id === addition.id)) {
    throw new Error(`${addition.id} is already in the base catalog; remove its app addition before changing the base pin`);
  }
  if (serialize(catalog) !== kept) {
    throw new Error('the base skills catalog must use the canonical two-space format to preserve its existing records');
  }
  catalog.items.push(pinnedSkillRow(JSON.parse(supplemental), addition));
  return serialize(catalog);
}
