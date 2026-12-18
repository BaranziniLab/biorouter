#!/usr/bin/env node
// Fetches each listed item's own icon into the mirror, landing/catalog/icons/<kind>/<id>.svg.
//
//   node landing/scripts/sync-icons.mjs                     every listed skill, extension and workflow
//   node landing/scripts/sync-icons.mjs --only skill:alignment,extension:gptr
//   node landing/scripts/sync-icons.mjs --dry-run           say what would change, change nothing
//
// A person runs it, never CI, and commits the result after write-icons.mjs:
//
//   node landing/scripts/sync-icons.mjs && node landing/scripts/write-icons.mjs
//
// Where each icon comes from, always the released version, never a default branch:
//
//   skill      icon.svg beside SKILL.md, or at a bundle's top, in BaranziniLab/biorouter-skills at the
//              commit catalog/skills.json was synced from (its source_commit, or a pinned addition's own
//              commit in catalog/app-skill-addition.json), in the folder skills.json gives as its path.
//              Not the skill-<id> tag: a republish never moves it. At that commit the folders match the
//              published zips, since the catalog's digests are the published ones.
//   extension  icon.svg at the top of the .brxt, which is the folder of its repository it is built from
//              (the repository root, or EXTENSION_NOTICE_PATHS's folder in lib/credits.mjs), at its
//              release tag in catalog/extensions.json
//   workflow   the `icon: |` block of the YAML file the BAAM card downloads (landing/assets/...)
//
// Every file is read with lib/icon-check.mjs before it is written. A file the check refuses, or one that
// could not be read, leaves the mirror's copy as it is and fails the run; an item whose package has no
// icon.svg at its release loses its mirror file (it shows its fallback), and so does an item that is no
// longer listed. Each request goes over https only, follows redirects only to https, and reads at most
// 4,097 bytes. No dependencies; it sends no token.

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, normalize, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { extensionIconUrl, fetchBounded, PV16_CONCURRENCY } from './check-catalog.mjs';
import { readSkillsCatalog } from './lib/app-skill-addition.mjs';
import { findIcons, ownReferences, readIcon } from './lib/icon-check.mjs';
import { ICON_KINDS, MIRROR, pageCards } from './write-icons.mjs';

export const LANDING = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const SKILLS_REPO = 'BaranziniLab/biorouter-skills';
/** At most this much of one icon is read: a larger file is refused by the check anyway. */
export const ICON_MAX_BYTES = 4097;
const PATH = /^[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*$/;
/** A full commit id, as skills.json's source_commit holds it. */
const COMMIT = /^[0-9a-f]{40}$/;

/**
 * The address of a released skill's icon.svg at `commit`, the commit its row was synced from, or null.
 * Null when the commit is not 40 lowercase hex characters, so a missing or broken source_commit reads nothing
 * and never removes a mirror file.
 */
export function skillIconUrl(row, commit) {
  const tag = typeof row?.release?.tag === 'string' ? row.release.tag.trim() : '';
  const path = typeof row?.path === 'string' ? row.path.trim() : '';
  if (typeof commit !== 'string' || !COMMIT.test(commit)) return null;
  if (!tag || !PATH.test(path) || path.split('/').some((s) => s === '.' || s === '..')) return null;
  return `https://raw.githubusercontent.com/${SKILLS_REPO}/${commit}/${path}/icon.svg`;
}

/**
 * Every listed item and where its icon comes from: { kind, id, key, url } for a skill or an extension,
 * { kind, id, key, file } for a workflow (a file inside landing/), or { ..., why } when there is none.
 */
export function iconSources(landing = LANDING) {
  const catalog = (name) => JSON.parse(readFileSync(join(landing, 'catalog', name), 'utf8')).items ?? [];
  const active = (rows) => rows.filter((r) => r?.status === 'active' && typeof r.id === 'string');
  const out = [];
  const skills = readSkillsCatalog(join(landing, 'catalog'));
  // A pinned addition's row was copied from its own commit, so its icon is read there too.
  const pinned = new Map((skills?.appAdditions ?? []).map((a) => [a.id, a.commit]));
  for (const row of active(skills?.items ?? [])) {
    const commit = pinned.get(row.id) ?? skills?.source_commit;
    const url = skillIconUrl(row, commit);
    const why = typeof commit === 'string' && COMMIT.test(commit) ? 'its row names no release tag or folder' : 'catalog/skills.json has no source_commit of 40 lowercase hex characters';
    out.push({ kind: 'skill', id: row.id, key: `skill:${row.id}`, ...(url ? { url } : { why }) });
  }
  for (const row of active(catalog('extensions.json'))) {
    const url = extensionIconUrl(row);
    out.push({ kind: 'extension', id: row.id, key: `extension:${row.id}`, ...(url ? { url } : { why: 'its row names no repository or release tag' }) });
  }
  const html = readFileSync(join(landing, 'baam.html'), 'utf8');
  for (const card of pageCards(html).filter((c) => c.kind === 'workflow' && c.id)) {
    const start = html.indexOf('class="skill-dl-btn"', card.at);
    const tag = start === -1 ? '' : html.slice(html.lastIndexOf('<a', start), html.indexOf('>', start) + 1);
    const href = /\shref="([^"]*)"/.exec(tag)?.[1] ?? '';
    const file = normalize(join(landing, href));
    const inside = href && !/^[a-z][a-z0-9+.-]*:|^\/\//i.test(href) && file.startsWith(landing + sep);
    out.push({ kind: 'workflow', id: card.id, key: `workflow:${card.id}`, ...(inside ? { file } : { why: `its card downloads ${href || 'nothing'}, which is not a file of the site` }) });
  }
  return out;
}

/** What the mirror holds now: { key: bytes }. */
function mirrorNow(landing) {
  const out = {};
  for (const kind of ICON_KINDS) {
    const folder = join(landing, MIRROR, kind);
    if (!existsSync(folder)) continue;
    for (const name of readdirSync(folder)) if (name.endsWith('.svg')) out[`${kind}:${name.slice(0, -4)}`] = readFileSync(join(folder, name));
  }
  return out;
}

/**
 * Reads every source and brings the mirror up to date. Returns { code, lines, changes }, where each
 * change is { key, action: 'write' | 'remove' }. Nothing is written with `dryRun`.
 */
export async function syncIcons({ landing = LANDING, fetchImpl = globalThis.fetch, own = ownReferences(), only = null, dryRun = false, concurrency = PV16_CONCURRENCY, timeoutMs } = {}) {
  const lines = [];
  const changes = [];
  let failed = 0;
  const all = iconSources(landing);
  const listed = new Set(all.map((s) => s.key));
  const unknown = only ? [...only].filter((key) => !listed.has(key)) : [];
  for (const key of unknown) {
    lines.push(`FAIL ${key} is not a listed item (write <kind>:<registry id>, kind ${ICON_KINDS.join(', ')})`);
    failed++;
  }
  const sources = only ? all.filter((s) => only.has(s.key)) : all;
  const now = mirrorNow(landing);
  const results = new Map();
  let next = 0;
  const worker = async () => {
    while (next < sources.length) {
      const source = sources[next++];
      if (source.why) results.set(source.key, { status: 'error', message: source.why });
      else if (source.url) results.set(source.key, await fetchBounded(source.url, { fetchImpl, maxBytes: ICON_MAX_BYTES, timeoutMs, as: 'bytes' }));
      else {
        const { found, notes } = findIcons(source.file);
        if (found.length === 1 && found[0].bytes) results.set(source.key, { status: 'ok', bytes: found[0].bytes });
        else if (found.length) results.set(source.key, { status: 'error', message: found.map((f) => f.why ?? `${f.label}: more than one icon`).join(' ') });
        else results.set(source.key, notes.some((n) => /not found|cannot be opened|is a link|not a plain file/.test(n)) ? { status: 'error', message: notes.join(' ') } : { status: 'missing' });
      }
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(concurrency, sources.length)) }, worker));

  const counts = { written: 0, unchanged: 0, removed: 0, none: 0 };
  const where = (s) => s.url ?? s.file ?? s.key;
  for (const source of sources) {
    const got = results.get(source.key);
    const path = join(landing, MIRROR, source.kind, `${source.id}.svg`);
    const had = now[source.key] ?? null;
    if (got.status === 'missing') {
      counts.none++;
      if (had) {
        changes.push({ key: source.key, action: 'remove' });
        lines.push(`remove ${source.key}: ${where(source)} has no icon, so the mirror's copy goes`);
        if (!dryRun) rmSync(path);
        counts.removed++;
      }
      continue;
    }
    if (got.status !== 'ok') {
      lines.push(`FAIL ${source.key}: ${got.message}${had ? '; the mirror keeps its copy' : ''}`);
      failed++;
      continue;
    }
    const bytes = Buffer.from(got.bytes);
    const result = readIcon(bytes, { own });
    if (!result.ok) {
      lines.push(`FAIL ${source.key}: ${where(source)} does not pass the icon check: ${result.problems.join(' ')}${had ? ' The mirror keeps its copy.' : ''}`);
      failed++;
      continue;
    }
    if (had && Buffer.compare(had, bytes) === 0) {
      counts.unchanged++;
      continue;
    }
    changes.push({ key: source.key, action: 'write' });
    lines.push(`${had ? 'update' : 'add'} ${source.key} from ${where(source)}`);
    if (!dryRun) {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, bytes);
    }
    counts.written++;
  }
  // A mirror file whose item is no longer listed goes too (a full run only).
  if (!only) {
    for (const key of Object.keys(now).filter((k) => !listed.has(k)).sort()) {
      const [kind, id] = [key.slice(0, key.indexOf(':')), key.slice(key.indexOf(':') + 1)];
      changes.push({ key, action: 'remove' });
      lines.push(`remove ${key}: no longer listed`);
      if (!dryRun) rmSync(join(landing, MIRROR, kind, `${id}.svg`));
      counts.removed++;
    }
  }
  lines.push(
    `sync-icons: ${sources.length} items read; ${counts.written} ${dryRun ? 'would be written' : 'written'}, ${counts.unchanged} unchanged, ` +
      `${counts.removed} ${dryRun ? 'would be removed' : 'removed'}, ${counts.none} with no icon, ${failed} failed`,
  );
  if (changes.length && !dryRun) lines.push('then run: node landing/scripts/write-icons.mjs');
  return { code: failed ? 1 : 0, lines, changes };
}

async function main(argv) {
  const value = (flag) => (argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : undefined);
  const known = new Set(['--only', '--dry-run', '--landing', '--own']);
  const stray = argv.filter((a, i) => !known.has(a) && !['--only', '--landing', '--own'].includes(argv[i - 1]));
  if (stray.length || argv.includes('--help')) {
    console.error('usage: node landing/scripts/sync-icons.mjs [--only <kind:id>[,<kind:id>...]] [--dry-run] [--landing <folder>] [--own <folder>]');
    return 2;
  }
  const only = value('--only') ? new Set(value('--only').split(',').map((s) => s.trim()).filter(Boolean)) : null;
  const { code, lines } = await syncIcons({
    landing: value('--landing') ? resolve(value('--landing')) : LANDING,
    own: value('--own') ? ownReferences(resolve(value('--own'))) : ownReferences(),
    only,
    dryRun: argv.includes('--dry-run'),
  });
  for (const line of lines) (line.startsWith('FAIL') ? console.error : console.log)(line);
  return code;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (e) => {
      console.error(e.stack || e.message);
      process.exitCode = 2;
    },
  );
}
