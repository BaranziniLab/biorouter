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
//
// It must not import check-catalog.mjs: that module runs its CLI when
// process.argv[1] names it, which it already does while a preload runs.

import { appendFileSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const LANDING = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const log = process.env.PV16_FAKE_FETCH_LOG;
const mode = process.env.PV16_FAKE_FETCH_MODE ?? 'refuse';

globalThis.fetch = async (input) => {
  const url = String(input);
  if (log) appendFileSync(log, `${url}\n`);
  if (mode === 'missing') return new Response('not found', { status: 404 });
  if (mode === 'mirror') {
    if (/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/[0-9a-f]{40}\/catalog\.json$/.test(url)) {
      const text = readFileSync(join(LANDING, 'catalog', 'skills.json'), 'utf8');
      return new Response(text.replace(/^ {2}"source_commit": "[0-9a-f]{40}",\n/m, ''), { status: 200 });
    }
    if (/^https:\/\/raw\.githubusercontent\.com\/BaranziniLab\/biorouter-skills\/[0-9a-f]{40}\/scripts\/lib\/catalog-rules\.mjs$/.test(url)) {
      return new Response(readFileSync(join(LANDING, 'scripts', 'lib', 'catalog-rules.mjs'), 'utf8'), { status: 200 });
    }
  }
  throw new Error(`fake-fetch (${mode}) refuses ${url}`);
};
