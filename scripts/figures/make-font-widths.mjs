#!/usr/bin/env node
// Writes crates/biorouter-mcp/src/autovisualiser/figure/font-widths.json: the advance width of every character in the
// figure font, read from the Schibsted Grotesk file the app bundles. A plot is laid out once with no browser before the
// answer goes back (generic-plot.md 9.3), and its words must be measured as the page will draw them, not guessed.
//
//   node scripts/figures/make-font-widths.mjs           write the file
//   node scripts/figures/make-font-widths.mjs --check   fail when the file on disk is not what it would write
//
// The file holds font units at the font's default instance, which is the weight figures draw text at (400). Kerning is
// left out: the page's canvas applies it, so a measured word can be a pixel or two narrower on the page.
import { readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { brotliDecompressSync } from 'node:zlib';
import { dirname, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const FONT = resolve(ROOT, 'ui/desktop/public/fonts/files/schibsted-grotesk-latin-wght-normal.woff2');
const OUT = resolve(ROOT, 'crates/biorouter-mcp/src/autovisualiser/figure/font-widths.json');
const TEXT_WEIGHT = 400;

const fail = (text) => {
  console.error(`make-font-widths: ${text}`);
  process.exit(1);
};

// ── WOFF2 (https://www.w3.org/TR/WOFF2/): a header, a table directory, then one Brotli stream holding every table.
const KNOWN_TAGS = [
  'cmap',
  'head',
  'hhea',
  'hmtx',
  'maxp',
  'name',
  'OS/2',
  'post',
  'cvt ',
  'fpgm',
  'glyf',
  'loca',
  'prep',
  'CFF ',
  'VORG',
  'EBDT',
  'EBLC',
  'gasp',
  'hdmx',
  'kern',
  'LTSH',
  'PCLT',
  'VDMX',
  'vhea',
  'vmtx',
  'BASE',
  'GDEF',
  'GPOS',
  'GSUB',
  'EBSC',
  'JSTF',
  'MATH',
  'CBDT',
  'CBLC',
  'COLR',
  'CPAL',
  'SVG ',
  'sbix',
  'acnt',
  'avar',
  'bdat',
  'bloc',
  'bsln',
  'cvar',
  'fdsc',
  'feat',
  'fmtx',
  'fvar',
  'gvar',
  'hsty',
  'just',
  'lcar',
  'mort',
  'morx',
  'opbd',
  'prop',
  'trak',
  'Zapf',
  'Silf',
  'Glat',
  'Gloc',
  'Feat',
  'Sill',
];

const tablesOf = (file) => {
  if (file.toString('latin1', 0, 4) !== 'wOF2') fail('the font is not a WOFF2 file');
  if (file.toString('latin1', 4, 8) === 'ttcf') fail('a font collection is not read here');
  const count = file.readUInt16BE(12),
    packed = file.readUInt32BE(20);
  let at = 48;
  // UIntBase128: seven bits a byte, high bit set on every byte but the last.
  const base128 = () => {
    let value = 0;
    for (let i = 0; i < 5; i++) {
      const byte = file[at++];
      value = value * 128 + (byte & 0x7f);
      if (!(byte & 0x80)) return value;
    }
    return fail('a table length in the directory is malformed');
  };
  const directory = [];
  for (let i = 0; i < count; i++) {
    const flags = file[at++],
      tag = (flags & 0x3f) === 0x3f ? file.toString('latin1', at, (at += 4)) : KNOWN_TAGS[flags & 0x3f],
      version = flags >> 6,
      length = base128(),
      // glyf and loca are transformed unless their version is 3; every other table is transformed unless it is 0.
      transformed = tag === 'glyf' || tag === 'loca' ? version !== 3 : version !== 0;
    directory.push({ tag, transformed, length: transformed ? base128() : length });
  }
  const stream = brotliDecompressSync(file.subarray(at, at + packed));
  const tables = new Map();
  let offset = 0;
  for (const t of directory) {
    tables.set(t.tag, { data: stream.subarray(offset, offset + t.length), transformed: t.transformed });
    offset += t.length;
  }
  if (offset !== stream.length) fail(`the tables hold ${offset} bytes, the stream ${stream.length}`);
  return tables;
};

// ── The tables a width needs.
const read = (file) => {
  const tables = tablesOf(file),
    table = (tag) => tables.get(tag) ?? fail(`the font has no ${tag} table`);
  const head = table('head').data,
    hhea = table('hhea').data,
    maxp = table('maxp').data,
    unitsPerEm = head.readUInt16BE(18),
    metrics = hhea.readUInt16BE(34),
    glyphs = maxp.readUInt16BE(4);
  // hmtx starts with its advance widths whether or not it is transformed; a transformed one has a flags byte first.
  const hmtx = table('hmtx'),
    first = hmtx.transformed ? 1 : 0,
    step = hmtx.transformed ? 2 : 4;
  const advance = (glyph) => hmtx.data.readUInt16BE(first + Math.min(glyph, metrics - 1) * step);
  // A variable font's widths move with its axes, so the default instance must be the weight text is drawn at.
  if (tables.has('fvar')) {
    const fvar = tables.get('fvar').data,
      axesAt = fvar.readUInt16BE(4),
      axes = fvar.readUInt16BE(8),
      size = fvar.readUInt16BE(10);
    for (let i = 0; i < axes; i++) {
      const a = axesAt + i * size,
        tag = fvar.toString('latin1', a, a + 4),
        value = fvar.readInt32BE(a + 8) / 65536;
      if (tag === 'wght' && value !== TEXT_WEIGHT)
        fail(`the font's default weight is ${value}, not ${TEXT_WEIGHT}; its widths would need the HVAR deltas`);
    }
  }
  return { unitsPerEm, glyphs, advance, map: characters(table('cmap').data) };
};

// Every character the font maps, from its best Unicode subtable (format 12, else format 4).
const characters = (cmap) => {
  const count = cmap.readUInt16BE(2),
    subtables = [];
  for (let i = 0; i < count; i++) {
    const at = 4 + i * 8;
    subtables.push({
      platform: cmap.readUInt16BE(at),
      encoding: cmap.readUInt16BE(at + 2),
      at: cmap.readUInt32BE(at + 4),
    });
  }
  const unicode = (s) => s.platform === 0 || (s.platform === 3 && (s.encoding === 1 || s.encoding === 10));
  const ranked = subtables
    .filter(unicode)
    .map((s) => ({ ...s, format: cmap.readUInt16BE(s.at) }))
    .filter((s) => s.format === 12 || s.format === 4)
    .sort((a, b) => b.format - a.format);
  const best = ranked[0] ?? fail('the font has no Unicode character map');
  const map = new Map();
  if (best.format === 12) {
    const groups = cmap.readUInt32BE(best.at + 12);
    for (let i = 0; i < groups; i++) {
      const g = best.at + 16 + i * 12,
        start = cmap.readUInt32BE(g),
        end = cmap.readUInt32BE(g + 4),
        glyph = cmap.readUInt32BE(g + 8);
      for (let c = start; c <= end; c++) map.set(c, glyph + (c - start));
    }
  } else {
    const segments = cmap.readUInt16BE(best.at + 6) / 2,
      ends = best.at + 14,
      starts = ends + segments * 2 + 2,
      deltas = starts + segments * 2,
      ranges = deltas + segments * 2;
    for (let i = 0; i < segments; i++) {
      const end = cmap.readUInt16BE(ends + i * 2),
        start = cmap.readUInt16BE(starts + i * 2),
        delta = cmap.readInt16BE(deltas + i * 2),
        range = cmap.readUInt16BE(ranges + i * 2);
      for (let c = start; c <= end && c !== 0xffff; c++) {
        let glyph;
        if (range === 0) glyph = (c + delta) & 0xffff;
        else {
          const g = cmap.readUInt16BE(ranges + i * 2 + range + (c - start) * 2);
          glyph = g === 0 ? 0 : (g + delta) & 0xffff;
        }
        if (glyph) map.set(c, glyph);
      }
    }
  }
  return map;
};

const file = readFileSync(FONT),
  font = read(file);
const widths = {};
for (const [code, glyph] of [...font.map].sort((a, b) => a[0] - b[0])) {
  // Control characters are never drawn as text.
  if (code < 0x20 || (code >= 0x7f && code < 0xa0)) continue;
  if (glyph >= font.glyphs) fail(`U+${code.toString(16)} maps past the last glyph`);
  widths[String.fromCodePoint(code)] = font.advance(glyph);
}
// A character the font lacks is drawn from another font; it is measured as a letter of average width.
const letters = [...'abcdefghijklmnopqrstuvwxyz'].map((c) => widths[c] ?? fail(`the font has no "${c}"`));
const table = {
  about:
    'Advance widths of every character in the figure font, in font units at its default weight. ' +
    'Written by scripts/figures/make-font-widths.mjs; do not edit by hand.',
  font: 'Schibsted Grotesk',
  source: relative(ROOT, FONT),
  sha256: createHash('sha256').update(file).digest('hex'),
  weight: TEXT_WEIGHT,
  unitsPerEm: font.unitsPerEm,
  missing: Math.round(letters.reduce((a, b) => a + b, 0) / letters.length),
  widths,
};
const text = JSON.stringify(table, null, 1) + '\n';
if (process.argv.includes('--check')) {
  let now = '';
  try {
    now = readFileSync(OUT, 'utf8');
  } catch {
    // A missing file is stale too.
  }
  if (now !== text) fail(`${relative(ROOT, OUT)} is stale; run node scripts/figures/make-font-widths.mjs`);
  console.log(`${relative(ROOT, OUT)} is up to date (${Object.keys(widths).length} characters).`);
} else {
  writeFileSync(OUT, text);
  console.log(
    `wrote ${relative(ROOT, OUT)}: ${Object.keys(widths).length} characters, ${font.unitsPerEm} units an em.`
  );
}
