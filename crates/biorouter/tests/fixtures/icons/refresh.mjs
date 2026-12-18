// Writes the expected answers the Rust icon reader's tests hold it to, from the website's reader
// (landing/scripts/lib/icon-check.mjs), so both readers give one answer on every file here.
//
//   node crates/biorouter/tests/fixtures/icons/refresh.mjs            re-answer the files already here
//   node crates/biorouter/tests/fixtures/icons/refresh.mjs --from <I>  take the files from <I>/attack and <I>/export
//
// Three tables, each gzipped JSON so the repository stays small:
//   attack.json.gz   hostile files: their bytes, what the review wants (refuse, refuse*, accept), and
//                    the reader's answer with no references.
//   export.json.gz   every exported item's icon.svg, read as the export read it: Biorouter's own icons
//                    as references, and a built-in item as itself.
//   archives.json.gz the .zip and .brxt cases: their bytes and what findIcons finds in them.
//   costly.json.gz   the files that cost the reader the most, read with Biorouter's own icons: the
//                    review's worst-cost file (as attack/timing.mjs writes it), and two good drawings
//                    that give the likeness search its most views and its most parts.
//   sheet.json.gz    the website's preview of a few icons (an accented one, a plain one beside it, and
//                    a row of Biorouter's own), as the hash of its pixels.
//   math.json.gz     Node's own Math.sin, Math.cos, Math.atan2 and Math.cbrt on inputs both languages
//                    compute from one seed, as the bits of each answer. The Rust reader carries ports
//                    of V8's functions, and an arc's step count turns on the last bit of atan2.
//   reader.sha256    the SHA-256 of landing/scripts/lib/icon-check.mjs these answers came from.
import { gunzipSync, gzipSync, inflateSync } from 'node:zlib';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { findIcons, ownReferences, readIcon, sheet } from '../../../../../landing/scripts/lib/icon-check.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const load = (name) => JSON.parse(gunzipSync(readFileSync(join(here, name))).toString('utf8'));
const save = (name, value) => writeFileSync(join(here, name), gzipSync(Buffer.from(JSON.stringify(value) + '\n'), { level: 9 }));
// Text when it is plain ASCII, so a reviewer can read it once unzipped; base64 otherwise.
const pack = (bytes) => (bytes.every((b) => b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127)) ? { text: bytes.toString('latin1') } : { base64: bytes.toString('base64') });
const unpack = (row) => (row.text !== undefined ? Buffer.from(row.text, 'latin1') : Buffer.from(row.base64, 'base64'));
// Measures as JavaScript's shortest decimal strings: Rust parses those to the same bits, while a JSON
// number may be read one unit off in the last place.
const measures = (m) => ({
  closed: String(m.closed),
  black: String(m.black),
  solid: String(m.solid),
  share: String(m.share),
  span: String(m.span),
  shapes: m.shapes,
  points: m.points,
  bounds: m.bounds.map(String),
  contrast: { line: String(m.contrast.line), accents: m.contrast.accents.map(String) },
});
const answer = (got) => (got.ok ? { ok: true, problems: [], notes: got.notes, icon: got.icon, measured: measures(got.measured) } : { ok: false, problems: got.problems, notes: got.notes });

const from = process.argv.includes('--from') ? process.argv[process.argv.indexOf('--from') + 1] : undefined;

// Hostile files.
let attack;
if (from) {
  const expect = JSON.parse(readFileSync(join(from, 'attack', 'expect.json'), 'utf8'));
  attack = readdirSync(join(from, 'attack', 'cases'))
    .sort()
    .map((file) => file.replace(/\.svg$/, ''))
    .filter((name) => expect[name])
    .map((name) => ({ name, want: expect[name].want, ...(expect[name].why ? { why: expect[name].why } : {}), ...pack(readFileSync(join(from, 'attack', 'cases', `${name}.svg`))) }));
} else attack = load('attack.json.gz');
for (const row of attack) row.answer = answer(readIcon(unpack(row)));
save('attack.json.gz', attack);

// Exported items.
const ALIASES = { autovisualiser: 'a2ui', autovisualizer: 'a2ui' };
let exported;
if (from) {
  const report = JSON.parse(readFileSync(join(from, 'export', 'report.json'), 'utf8'));
  exported = report.map((item) => ({
    kind: item.kind,
    id: item.id,
    ...(item.kind === 'builtin-skill' ? { self: `skill:${item.id}` } : item.kind === 'builtin-extension' ? { self: `extension:${ALIASES[item.id] ?? item.id}` } : {}),
    report: { ok: item.ok, problems: item.problems ?? [], notes: item.notes ?? [] },
    ...pack(readFileSync(join(from, 'export', item.kind, item.id, 'icon.svg'))),
  }));
} else exported = load('export.json.gz');
const own = ownReferences();
for (const row of exported) row.answer = answer(readIcon(unpack(row), { own, self: row.self }));
save('export.json.gz', exported);

// Archives.
let archives;
if (from) {
  const folder = join(from, 'attack', 'zips');
  archives = readdirSync(folder).sort().map((name) => ({ name, base64: readFileSync(join(folder, name)).toString('base64') }));
} else archives = load('archives.json.gz');
const scratch = mkdtempSync(join(tmpdir(), 'icon-archives-'));
try {
  for (const row of archives) {
    const path = join(scratch, row.name);
    writeFileSync(path, unpack(row));
    const got = findIcons(path);
    row.notes = got.notes;
    row.found = got.found.map((f) => (f.bytes ? { label: f.label, length: f.bytes.length, answer: answer(readIcon(f.bytes)) } : { label: f.label, why: f.why }));
  }
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
save('archives.json.gz', archives);

// The costliest files.
const ROOT = 'xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"';
// 9 paths of 12 near-full arcs, filled and stroked.
const worstCost = `<svg ${ROOT}>` + Array.from({ length: 9 }, (_, k) => { let d = `M${5 + k * 0.5} 8`; for (let i = 1; i <= 12; i++) d += `A3 3 0 1 1 ${(5 + k * 0.5 + i * 0.01).toFixed(2)} 8`; return `<path fill="#ad7208" d="${d}"/>`; }).join('') + '</svg>';
// A good drawing of a frame around nine separate strokes: likeness runs (only a good drawing gets
// it), with six groups in the whole and six again once the frame is taken away.
const mostViews = `<svg ${ROOT}><path d="M2 2H14V14H2Z"/><path d="${[4.5, 8, 11.5].flatMap((x) => [4.5, 8, 11.5].map((y) => `M${x - 0.5} ${y}h1`)).join('')}"/></svg>`;
// A good drawing of twenty-five separate dots: only the six-group cap keeps its views few.
const steps = [2.5, 5.25, 8, 10.75, 13.5];
const manyParts = `<svg ${ROOT}><path d="${steps.flatMap((x) => steps.map((y) => `M${x} ${y}h0.01`)).join('')}"/></svg>`;
const costly = [
  { name: 'ZZ-worst-cost', text: worstCost },
  { name: 'most-views', text: mostViews },
  { name: 'many-parts', text: manyParts },
];
for (const row of costly) row.answer = answer(readIcon(unpack(row), { own }));
save('costly.json.gz', costly);

// The preview. Its pixels, not its bytes: the two readers' zlib may pack them differently.
const pixelsOf = (png) => {
  let at = 8;
  const idat = [];
  let width = 0;
  let height = 0;
  while (at < png.length) {
    const len = png.readUInt32BE(at);
    const type = png.toString('latin1', at + 4, at + 8);
    const data = png.subarray(at + 8, at + 8 + len);
    if (type === 'IHDR') [width, height] = [data.readUInt32BE(0), data.readUInt32BE(4)];
    if (type === 'IDAT') idat.push(data);
    at += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const rows = Array.from({ length: height }, (_, y) => raw.subarray(y * (width * 3 + 1) + 1, (y + 1) * (width * 3 + 1)));
  return { width, height, sha256: createHash('sha256').update(Buffer.concat(rows)).digest('hex') };
};
const ACCENTED = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M5 2.5h6l2.5 3.5L8 13.5 2.5 6Z"/><circle cx="8" cy="7" r="1.25" fill="#b8860b" stroke="none"/></svg>';
const PLAIN = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M6 2.5h4M6.75 2.5v4L3 12.5a1 1 0 0 0 .9 1.5h8.2a1 1 0 0 0 .9-1.5L9.25 6.5v-4"/></svg>';
const builtin = (name) => readFileSync(join(here, '..', '..', '..', 'src', 'icons', 'builtin', name), 'latin1');
const shown = [
  { icon: ACCENTED, near: [PLAIN] },
  { icon: builtin('skills/about-biorouter.svg'), near: ['skills/office-excel.svg', 'extensions/a2ui.svg', 'extensions/crew.svg'].map(builtin) },
];
const iconOf = (text) => readIcon(text).icon;
const preview = { rows: shown, ...pixelsOf(sheet(shown.map((row) => ({ icon: iconOf(row.icon), near: row.near.map(iconOf) })))) };
save('sheet.json.gz', preview);

// Node's math. MINSTD stays exact in doubles, so Rust computes the same inputs.
let seed = 12345;
const rand = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const bits = (x) => {
  const b = Buffer.alloc(8);
  b.writeDoubleBE(x);
  return b.toString('hex');
};
const N = 400;
const math = { seed: 12345, n: N, sin: [], cos: [], atan2: [], opposite: [], cbrt: [] };
for (let i = 0; i < N; i++) {
  const x = (rand() * 2 - 1) * 3.3 * Math.PI;
  math.sin.push(bits(Math.sin(x)));
  math.cos.push(bits(Math.cos(x)));
}
for (let i = 0; i < N; i++) {
  const y = (rand() * 2 - 1) * 20;
  const x = (rand() * 2 - 1) * 20;
  math.atan2.push(bits(Math.atan2(y, x)));
}
// The two ends of an arc through its centre: atan2(y, x) and atan2(-y, -x).
for (let i = 0; i < N; i++) {
  const y = rand() * 2 - 1;
  const x = rand() * 2 - 1;
  math.opposite.push(bits(Math.atan2(-y, -x) - Math.atan2(y, x)));
}
for (let i = 0; i < N; i++) math.cbrt.push(bits(Math.cbrt((rand() * 2 - 1) * 1.2)));
save('math.json.gz', math);

// The reader these answers came from, as the hash of its bytes. A Rust test
// (`the_fixtures_were_written_by_the_websites_reader_as_it_is`, crates/biorouter/src/icons/tests.rs)
// compares it with the reader in the tree, so a change to icon-check.mjs fails there until this
// script has run again. A change to it alone would pass every Rust test while the two readers
// drifted apart, because the Rust side reads only these frozen answers.
const READER = join(here, '..', '..', '..', '..', '..', 'landing', 'scripts', 'lib', 'icon-check.mjs');
writeFileSync(join(here, 'reader.sha256'), `${createHash('sha256').update(readFileSync(READER)).digest('hex')}  landing/scripts/lib/icon-check.mjs\n`);

const count = (rows, test) => rows.filter(test).length;
console.log(`attack: ${attack.length} files, ${count(attack, (r) => r.answer.ok)} accepted`);
console.log(`export: ${exported.length} icons, ${count(exported, (r) => r.answer.ok)} accepted, ${count(exported, (r) => r.answer.ok !== r.report.ok || JSON.stringify(r.answer.problems) !== JSON.stringify(r.report.problems) || JSON.stringify(r.answer.notes) !== JSON.stringify(r.report.notes))} differ from the export's report`);
console.log(`archives: ${archives.length} files, ${archives.reduce((n, r) => n + r.found.length, 0)} icons found`);
console.log(`costly: ${costly.map((r) => `${r.name} ${r.answer.ok ? 'accepted' : 'refused'}`).join(', ')}`);
console.log(`sheet: ${preview.width} by ${preview.height}`);
console.log(`math: ${N} answers each from Node ${process.version} on ${process.arch}`);
