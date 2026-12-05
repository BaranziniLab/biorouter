// Test-only preload for check-catalog.test.mjs: replaces globalThis.fetch before
// landing/scripts/check-catalog.mjs runs, so the CLI's network use can be
// observed offline.
//
//   node --import <this file> landing/scripts/check-catalog.mjs [flags]
//
// PV16_FAKE_FETCH_LOG   a file each requested URL is appended to, one per line
// PV16_FAKE_FETCH_MODE  "refuse": every request throws
//                       "mirror": the two --remote mirror URLs are answered from
//                       this checkout's landing/catalog/skills.json (without its
//                       source_commit line) and landing/scripts/lib/catalog-rules.mjs;
//                       every other request throws
//                       "missing": every request answers 404
//                       "forbidden": every request answers 403, as GitHub's API
//                       does when an address runs out of unauthenticated requests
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

globalThis.fetch = async (input, init) => {
  const url = String(input);
  if (log) appendFileSync(log, `${url}\n`);
  if (authLog) appendFileSync(authLog, `${url} ${new Headers(init?.headers).has('authorization') ? 'authorization' : 'none'}\n`);
  if (mode === 'missing') return new Response('not found', { status: 404 });
  if (mode === 'forbidden') return new Response('{"message":"API rate limit exceeded"}', { status: 403 });
  if (mode === 'mirror') {
    if (/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/[0-9a-f]{40}\/catalog\.json$/.test(url)) {
      const text = readFileSync(join(LANDING, 'catalog', 'skills.json'), 'utf8');
      const mirrored = text.replace(/^ {2}"source_commit": "[0-9a-f]{40}",\n/m, '');
      // Upstream still lists every held skill; the local mirror leaves them out.
      const holds = join(LANDING, 'catalog', 'app-holds.json');
      const held = existsSync(holds) ? JSON.parse(readFileSync(holds, 'utf8')).held.map((h) => h.id) : [];
      if (held.length === 0) return new Response(mirrored, { status: 200 });
      const doc = JSON.parse(mirrored);
      for (const id of held) doc.items.push({ id });
      return new Response(`${JSON.stringify(doc, null, 2)}\n`, { status: 200 });
    }
    if (/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/[0-9a-f]{40}\/scripts\/lib\/catalog-rules\.mjs$/.test(url)) {
      return new Response(readFileSync(join(LANDING, 'scripts', 'lib', 'catalog-rules.mjs'), 'utf8'), { status: 200 });
    }
  }
  throw new Error(`fake-fetch (${mode}) refuses ${url}`);
};
