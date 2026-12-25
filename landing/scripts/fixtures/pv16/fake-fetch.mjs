// Test-only preload for check-catalog.test.mjs: replaces globalThis.fetch before
// landing/scripts/check-catalog.mjs runs, so the CLI's network use can be
// observed offline.
//
//   node --import <this file> landing/scripts/check-catalog.mjs [flags]
//
// PV16_FAKE_FETCH_LOG   a file each requested URL is appended to, one per line
// PV16_FAKE_FETCH_MODE  "refuse": every request throws
//                       "mirror": --remote reads this checkout's reconstructed
//                       upstream catalogs and landing/scripts/lib/catalog-rules.mjs;
//                       every other request throws
//                       "missing": every request answers 404
//                       "forbidden": every request answers 403, as GitHub's API
//                       does when an address runs out of unauthenticated requests
// PV16_FAKE_FETCH_BUSY  how many times each address first answers 503, in any
//                       mode; none when absent
// PV16_FAKE_FETCH_CATALOGS  optional directory of independent <sha>.json catalogs
//                       for "mirror" mode
// PV16_FAKE_FETCH_AUTH_LOG  a file each requested URL is appended to with
//                       " authorization" when the request carried an
//                       Authorization header and " none" when it did not. The
//                       header's value is never written.
//
// It must not import check-catalog.mjs: that module runs its CLI when
// process.argv[1] names it, which it already does while a preload runs.

import { appendFileSync, existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const LANDING = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const log = process.env.PV16_FAKE_FETCH_LOG;
const authLog = process.env.PV16_FAKE_FETCH_AUTH_LOG;
const mode = process.env.PV16_FAKE_FETCH_MODE ?? 'refuse';
const busy = Number(process.env.PV16_FAKE_FETCH_BUSY ?? 0);
const asked = new Map();

globalThis.fetch = async (input, init) => {
  const url = String(input);
  if (log) appendFileSync(log, `${url}\n`);
  if (authLog) appendFileSync(authLog, `${url} ${new Headers(init?.headers).has('authorization') ? 'authorization' : 'none'}\n`);
  asked.set(url, (asked.get(url) ?? 0) + 1);
  if (asked.get(url) <= busy) return new Response('busy', { status: 503 });
  if (mode === 'missing') return new Response('not found', { status: 404 });
  if (mode === 'forbidden') return new Response('{"message":"API rate limit exceeded"}', { status: 403 });
  if (mode === 'mirror') {
    const catalogCommit = url.match(/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/([0-9a-f]{40})\/catalog\.json$/)?.[1];
    if (catalogCommit) {
      const independent = process.env.PV16_FAKE_FETCH_CATALOGS;
      if (independent) {
        const path = join(independent, `${catalogCommit}.json`);
        return existsSync(path) ? new Response(readFileSync(path)) : new Response(null, { status: 404 });
      }
      const text = readFileSync(join(LANDING, 'catalog', 'skills.json'), 'utf8');
      const { source_commit: baseCommit } = JSON.parse(text);
      const mirrored = text.replace(/^ {2}"source_commit": "[0-9a-f]{40}",\n/m, '');
      const additionPath = join(LANDING, 'catalog', 'app-skill-addition.json');
      const additions = existsSync(additionPath) ? JSON.parse(readFileSync(additionPath, 'utf8')).additions : [];
      const addedIds = new Set(additions.map((a) => a.id));
      // Upstream still lists held skills, and each addition commit has only the rows pinned to it.
      const holds = join(LANDING, 'catalog', 'app-holds.json');
      const held = existsSync(holds) ? JSON.parse(readFileSync(holds, 'utf8')).held.map((h) => h.id) : [];
      if (catalogCommit === baseCommit && held.length === 0 && additions.length === 0) return new Response(mirrored);
      const doc = JSON.parse(mirrored);
      const pinnedHere = new Set(additions.filter((a) => a.commit === catalogCommit).map((a) => a.id));
      if (catalogCommit === baseCommit) {
        doc.items = doc.items.filter((row) => !addedIds.has(row.id));
        for (const id of held) doc.items.push({ id });
      } else if (pinnedHere.size) {
        doc.items = doc.items.filter((row) => pinnedHere.has(row.id));
      } else {
        return new Response(null, { status: 404 });
      }
      return new Response(`${JSON.stringify(doc, null, 2)}\n`);
    }
    if (/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/[0-9a-f]{40}\/scripts\/lib\/catalog-rules\.mjs$/.test(url)) {
      return new Response(readFileSync(join(LANDING, 'scripts', 'lib', 'catalog-rules.mjs'), 'utf8'), { status: 200 });
    }
  }
  throw new Error(`fake-fetch (${mode}) refuses ${url}`);
};
