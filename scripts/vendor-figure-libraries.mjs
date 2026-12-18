#!/usr/bin/env node
// Vendors the figure libraries into crates/biorouter-mcp/src/autovisualiser/figure/lib, and
// re-derives the three files made from them, offline.
//
// Usage:
//   node scripts/vendor-figure-libraries.mjs --vendor <empty folder>
//       The only mode that reaches the network, run by a person when a version changes. It
//       downloads each package below from the npm registry by its exact version into the
//       folder (which must be new or empty), refuses a tarball whose SHA-512 is not the
//       integrity pinned below and published by the registry, copies the listed files, derives
//       the three derived files, writes pin.json and checks the result as --verify-tarballs
//       and --check-derived do before it replaces figure/lib. Nothing is installed and no
//       package script runs: the tarballs are read as data by the reader in this file.
//   node scripts/vendor-figure-libraries.mjs --verify-tarballs <folder>
//       Offline. Reads <name>-<version>.tgz for every package from the folder, checks its
//       integrity, and checks every published file in figure/lib byte for byte against the
//       tarball (a package kept whole: its folder equals the tarball's file list exactly).
//   node scripts/vendor-figure-libraries.mjs --derive
//       Offline. Re-derives the derived files from the vendored upstream/ files with the
//       repository's pinned esbuild and records them in pin.json. Run it after an esbuild
//       bump in ui/desktop, on purpose: the bytes the figure worker runs may change.
//   node scripts/vendor-figure-libraries.mjs --check-derived
//       Offline (CI `Static checks`). Re-derives in memory and fails when a derived file, its
//       record or its source disagrees, or when the installed esbuild is not the pinned one.
//   node scripts/vendor-figure-libraries.mjs --self-test
//       Proves --check-derived fails when it must, on a scratch copy.
//
// The derived files are made with the esbuild in ui/desktop/node_modules (installed by `npm ci`
// there), never a fetched copy: the version ui/desktop/package-lock.json and
// ui/desktop/scripts/fetch-esbuild.js pin. scripts/check-vendored-figure-libraries.sh checks
// the vendored tree against pin.json and needs no Node.
import { createHash } from 'node:crypto';
import { gunzipSync } from 'node:zlib';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const LIB_REL = 'crates/biorouter-mcp/src/autovisualiser/figure/lib';
const LIB = path.join(ROOT, LIB_REL);
const UI = path.join(ROOT, 'ui/desktop');
const REGISTRY = 'https://registry.npmjs.org';
const SCHEMA = 1;
const DERIVE_COMMAND = 'node scripts/vendor-figure-libraries.mjs --derive';

// The packages and what each keeps. `files` maps a path in the package to a path under
// lib/<name>/; every package also keeps its package.json and its licence file (as LICENSE). A
// published file kept only as the source of a derived file goes under upstream/. `whole: true`
// keeps every file of the package, each at its own path.
export const PACKAGES = [
  {
    name: 'vega',
    version: '6.4.3',
    integrity: 'sha512-FxtKA/Xc4WCwxvUiynrfNirPNwgc4idhpbO/VvlNHnznExIZlNw10dx/2CIikB9jX5QEbZr0mUOr10Y7T5L1fw==',
    // The published unminified build: build/vega.min.js makes Boa 0.21 panic.
    files: [['build/vega.js', 'build/vega.js']],
  },
  {
    name: 'vega-lite',
    version: '6.5.0',
    integrity: 'sha512-fMXF6s0MrIg0UTWnLIfeFtgSLzVhyzSKobzGrh5rhS+mL6FOYFG3m7ouJ4U23gj65EK+gl9FIIT5w7wLNaAzkA==',
    files: [
      ['build/vega-lite.min.js', 'upstream/vega-lite.min.js'],
      ['build/vega-lite-schema.json', 'build/vega-lite-schema.json'],
    ],
  },
  {
    name: 'vega-interpreter',
    version: '2.3.3',
    integrity: 'sha512-0WqWQ6ozBXqkIR8QodM1PwOj7VFCF8qnzmYeXNRiX5bUNZKrhlV7BDocpe2HcA3z3g1CnGy7KnljGMFqQvJJRQ==',
    files: [['build/vega-interpreter.js', 'upstream/vega-interpreter.js']],
  },
  {
    name: 'vega-tooltip',
    version: '1.1.1',
    integrity: 'sha512-slc09Cd+r4RECeHfIsoSTXUfCIJdX6rL0KtJz+fxgejdTAUQJ/eCGZIL83lWTpaY6kWH6ggs9vkK9YaYJWkyhQ==',
    files: [['build/index.js', 'upstream/index.js']],
  },
  {
    name: 'plotly.js-strict-dist-min',
    version: '4.3.1',
    integrity: 'sha512-OQmpj31UnTDakCHLa/QAuTcwlLMqtirJS6byQK7GIHS2YfM1jphWO1I9uZFF1WFKhmvN+iGkdYHJ0NggJ2moxA==',
    whole: true,
  },
];

// The files made from published ones. vega-interpreter and vega-tooltip ship only as ES modules
// that import vega-util, which the vega global already carries, so each becomes a plain script
// bound to that global instead of carrying a second copy (`globals`).
export const DERIVED = [
  {
    path: 'vega-lite/vega-lite.es2020.min.js',
    source: 'vega-lite/upstream/vega-lite.min.js',
    // Boa 0.21 throws a false "uninitialized binding" error when a class field reads a variable
    // of an enclosing function. es2020 turns class fields into constructor code.
    esbuild: { target: 'es2020', minify: true },
  },
  {
    path: 'vega-interpreter/vega-interpreter.min.js',
    source: 'vega-interpreter/upstream/vega-interpreter.js',
    esbuild: { bundle: true, format: 'iife', globalName: 'vegaInterpreter', platform: 'browser', target: 'es2020', minify: true },
    globals: { 'vega-util': 'vega' },
  },
  {
    path: 'vega-tooltip/vega-tooltip.min.js',
    source: 'vega-tooltip/upstream/index.js',
    esbuild: { bundle: true, format: 'iife', globalName: 'vegaTooltip', platform: 'browser', target: 'es2020', minify: true },
    globals: { 'vega-util': 'vega' },
  },
];

const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');
const sri512 = (bytes) => 'sha512-' + createHash('sha512').update(bytes).digest('base64');
const tarballName = (pkg) => `${pkg.name.split('/').pop()}-${pkg.version}.tgz`;
const tarballUrl = (pkg) => `${REGISTRY}/${pkg.name}/-/${tarballName(pkg)}`;
const fail = (message) => {
  console.error(`::error::${message}`);
  process.exit(1);
};

// ---------------------------------------------------------------------------------------------
// A tarball, read as data. npm tarballs are gzipped ustar archives, sometimes with pax headers.
// Only regular files and folders are accepted, every path must lie inside the one top folder,
// and no path may climb out of it.

export function readTarball(gz) {
  const tar = gunzipSync(gz);
  const files = new Map();
  let offset = 0;
  let paxPath = null;
  let longName = null;
  let top = null;
  const text = (buf, start, length) => {
    const raw = buf.subarray(start, start + length);
    const end = raw.indexOf(0);
    return raw.subarray(0, end === -1 ? raw.length : end).toString('utf8');
  };
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((b) => b === 0)) break;
    let sum = 0;
    for (let i = 0; i < 512; i++) sum += i >= 148 && i < 156 ? 32 : header[i];
    if (sum !== parseInt(text(header, 148, 8).trim(), 8)) throw new Error(`a tar header at byte ${offset} has a bad checksum`);
    if (header[124] & 0x80) throw new Error(`a tar entry at byte ${offset} uses a size encoding this reader refuses`);
    const size = parseInt(text(header, 124, 12).trim() || '0', 8);
    const type = header[156] === 0 ? '0' : String.fromCharCode(header[156]);
    const start = offset + 512;
    const data = tar.subarray(start, start + size);
    if (data.length !== size) throw new Error(`a tar entry at byte ${offset} runs past the end of the archive`);
    offset = start + Math.ceil(size / 512) * 512;
    if (type === 'x') {
      paxPath = null;
      for (const record of data.toString('utf8').split('\n')) {
        const match = /^\d+ path=(.*)$/.exec(record);
        if (match) paxPath = match[1];
      }
      continue;
    }
    if (type === 'g') continue;
    if (type === 'L') {
      longName = text(data, 0, data.length);
      continue;
    }
    const prefix = text(header, 345, 155);
    const name = paxPath ?? longName ?? (prefix ? `${prefix}/${text(header, 0, 100)}` : text(header, 0, 100));
    paxPath = null;
    longName = null;
    if (type === '5') continue;
    if (type !== '0') throw new Error(`${name} is not a regular file (tar type ${type}); a vendored package holds regular files only`);
    const parts = name.split('/');
    if (name.includes('\\') || parts.some((p) => p === '' || p === '.' || p === '..') || parts.length < 2) {
      throw new Error(`refusing a tar entry with an unsafe path: ${name}`);
    }
    top ??= parts[0];
    if (parts[0] !== top) throw new Error(`the tarball has more than one top folder (${top}, ${parts[0]})`);
    const rel = parts.slice(1).join('/');
    if (files.has(rel)) throw new Error(`the tarball holds ${rel} twice`);
    files.set(rel, Buffer.from(data));
  }
  return files;
}

// ---------------------------------------------------------------------------------------------
// Derivation.

function loadEsbuild() {
  const require = createRequire(path.join(UI, 'package.json'));
  try {
    return require('esbuild');
  } catch {
    fail('esbuild is not installed in ui/desktop; run `npm ci` there first (it installs the pinned esbuild)');
  }
}

function globalsPlugin(globals) {
  return {
    name: 'figure-library-globals',
    setup(build) {
      const names = Object.keys(globals).map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
      build.onResolve({ filter: new RegExp(`^(${names.join('|')})$`) }, (args) => ({ path: args.path, namespace: 'figure-global' }));
      build.onLoad({ filter: /.*/, namespace: 'figure-global' }, (args) => ({
        contents: `module.exports = globalThis[${JSON.stringify(globals[args.path])}];`,
        loader: 'js',
      }));
    },
  };
}

// The arguments a derived file was made with, as pin.json records them.
const recordedArguments = (d) => ({ ...d.esbuild, ...(d.globals ? { globals: d.globals } : {}) });

async function deriveOne(esbuild, libDir, d) {
  const source = path.join(libDir, d.source);
  const result = await esbuild.build({
    ...d.esbuild,
    entryPoints: [source],
    outfile: path.join(path.dirname(source), 'derived.js'),
    absWorkingDir: path.dirname(source),
    write: false,
    logLevel: 'silent',
    plugins: d.globals ? [globalsPlugin(d.globals)] : [],
  });
  if (result.errors.length || result.warnings.length) {
    throw new Error(`esbuild reported problems deriving ${d.path}: ${JSON.stringify([...result.errors, ...result.warnings])}`);
  }
  if (result.outputFiles.length !== 1) throw new Error(`esbuild wrote ${result.outputFiles.length} files for ${d.path}`);
  return Buffer.from(result.outputFiles[0].contents);
}

async function deriveAll(libDir) {
  const esbuild = loadEsbuild();
  const records = [];
  for (const d of DERIVED) {
    const bytes = await deriveOne(esbuild, libDir, d);
    fs.mkdirSync(path.dirname(path.join(libDir, d.path)), { recursive: true });
    fs.writeFileSync(path.join(libDir, d.path), bytes);
    records.push({
      path: d.path,
      size: bytes.length,
      sha256: sha256(bytes),
      source: d.source,
      source_sha256: sha256(fs.readFileSync(path.join(libDir, d.source))),
      esbuild: esbuild.version,
      arguments: recordedArguments(d),
    });
  }
  return records;
}

const writePin = (libDir, pin) => fs.writeFileSync(path.join(libDir, 'pin.json'), JSON.stringify(pin, null, 2) + '\n');

function readPin(libDir, problems) {
  let pin;
  try {
    pin = JSON.parse(fs.readFileSync(path.join(libDir, 'pin.json'), 'utf8'));
  } catch (error) {
    problems.push(`pin.json cannot be read: ${error.message}`);
    return null;
  }
  if (pin === null || typeof pin !== 'object' || Array.isArray(pin)) {
    problems.push('pin.json must be a JSON object');
    return null;
  }
  return pin;
}

// What --check-derived checks. Returns a list of problems; empty means the derived files are
// exactly what the pinned esbuild makes from the vendored sources.
export async function checkDerived(libDir, esbuild = loadEsbuild()) {
  const problems = [];
  const pin = readPin(libDir, problems);
  if (!pin) return problems;
  const packages = Array.isArray(pin.packages) ? pin.packages : [];
  for (const want of PACKAGES) {
    const have = packages.find((p) => p && p.name === want.name);
    if (!have || have.version !== want.version || have.integrity !== want.integrity) {
      problems.push(
        `pin.json records ${want.name} ${have ? `${have.version} (${have.integrity})` : 'nowhere'}, but scripts/vendor-figure-libraries.mjs pins ${want.version} (${want.integrity}); vendor it again with --vendor`,
      );
    }
  }
  const records = Array.isArray(pin.derived) ? pin.derived : [];
  if (records.length !== DERIVED.length) problems.push(`pin.json records ${records.length} derived file(s), this script makes ${DERIVED.length}`);
  for (const d of DERIVED) {
    const record = records.find((r) => r && r.path === d.path);
    if (!record) {
      problems.push(`pin.json does not record the derived file ${d.path}`);
      continue;
    }
    if (record.esbuild !== esbuild.version) {
      problems.push(
        `${d.path} was derived with esbuild ${record.esbuild}, but ui/desktop installs esbuild ${esbuild.version}; re-derive on purpose with \`${DERIVE_COMMAND}\` (the figure worker's Boa tests then check the new bytes)`,
      );
      continue;
    }
    if (record.source !== d.source || JSON.stringify(record.arguments) !== JSON.stringify(recordedArguments(d))) {
      problems.push(
        `pin.json records ${d.path} as made from ${record.source} with ${JSON.stringify(record.arguments)}, but this script makes it from ${d.source} with ${JSON.stringify(recordedArguments(d))}; run \`${DERIVE_COMMAND}\``,
      );
      continue;
    }
    let source;
    try {
      source = fs.readFileSync(path.join(libDir, d.source));
    } catch {
      problems.push(`the source of ${d.path} is missing: ${d.source}`);
      continue;
    }
    if (sha256(source) !== record.source_sha256) {
      problems.push(`${d.source} is not the source ${d.path} was derived from (its SHA-256 is not the recorded source_sha256)`);
      continue;
    }
    let vendored;
    try {
      vendored = fs.readFileSync(path.join(libDir, d.path));
    } catch {
      problems.push(`the derived file ${d.path} is missing; run \`${DERIVE_COMMAND}\``);
      continue;
    }
    const made = await deriveOne(esbuild, libDir, d);
    if (!made.equals(vendored)) {
      problems.push(
        `${d.path} is not what esbuild ${esbuild.version} makes from ${d.source} (re-derived ${made.length} B, ${sha256(made)}; vendored ${vendored.length} B, ${sha256(vendored)})`,
      );
    }
    if (record.sha256 !== sha256(vendored) || record.size !== vendored.length) {
      problems.push(`pin.json's size or SHA-256 for ${d.path} is not the file's`);
    }
  }
  return problems;
}

// ---------------------------------------------------------------------------------------------
// Vendoring.

async function download(url) {
  const response = await fetch(url, { redirect: 'error' });
  if (!response.ok) throw new Error(`GET ${url} answered ${response.status}`);
  return Buffer.from(await response.arrayBuffer());
}

function selectFiles(pkg, tarball) {
  const licence = [...tarball.keys()].filter((p) => /^licen[cs]e(\.md|\.txt)?$/i.test(p));
  if (licence.length !== 1) throw new Error(`${pkg.name} ${pkg.version} has ${licence.length} licence files at its top (${licence.join(', ')}); expected one`);
  const pairs = pkg.whole
    ? [...tarball.keys()].sort().map((p) => [p, p])
    : [['package.json', 'package.json'], [licence[0], 'LICENSE'], ...pkg.files];
  for (const [from] of pairs) if (!tarball.has(from)) throw new Error(`${pkg.name} ${pkg.version} has no ${from}`);
  return { pairs, licence: pkg.whole ? licence[0] : 'LICENSE' };
}

function listFiles(base, rel = '') {
  const out = [];
  if (!fs.existsSync(path.join(base, rel))) return out;
  for (const entry of fs.readdirSync(path.join(base, rel), { withFileTypes: true })) {
    const child = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) out.push(...listFiles(base, child));
    else out.push(child);
  }
  return out;
}

function verifyAgainstTarballs(libDir, folder) {
  const problems = [];
  const pin = readPin(libDir, problems);
  if (!pin) return problems;
  for (const want of PACKAGES) {
    const record = (Array.isArray(pin.packages) ? pin.packages : []).find((p) => p && p.name === want.name);
    if (!record) {
      problems.push(`pin.json does not record ${want.name}`);
      continue;
    }
    if (record.version !== want.version || record.integrity !== want.integrity) {
      problems.push(`pin.json's ${want.name} is not the version and integrity this script pins`);
    }
    let gz;
    try {
      gz = fs.readFileSync(path.join(folder, tarballName(want)));
    } catch {
      problems.push(`${tarballName(want)} is not in ${folder}`);
      continue;
    }
    if (sri512(gz) !== want.integrity) {
      problems.push(`${tarballName(want)} is not the pinned tarball (its SHA-512 is not ${want.integrity})`);
      continue;
    }
    const tarball = readTarball(gz);
    for (const file of record.files || []) {
      const bytes = tarball.get(file.from);
      let vendored = null;
      try {
        vendored = fs.readFileSync(path.join(libDir, file.path));
      } catch {
        // reported below
      }
      if (!bytes) problems.push(`${want.name}'s tarball has no ${file.from}, which pin.json says ${file.path} came from`);
      else if (!vendored) problems.push(`${file.path} is missing`);
      else if (!bytes.equals(vendored)) problems.push(`${file.path} is not ${want.name}'s ${file.from} byte for byte`);
    }
    if (want.whole) {
      const tarList = [...tarball.keys()].sort();
      const vendoredList = listFiles(path.join(libDir, want.name)).sort();
      if (JSON.stringify(tarList) !== JSON.stringify(vendoredList)) {
        problems.push(`${want.name} is kept whole, but its folder holds [${vendoredList.join(', ')}] and the tarball [${tarList.join(', ')}]`);
      }
    }
  }
  return problems;
}

async function vendor(folder) {
  if (!folder) fail('--vendor needs the folder to download into');
  folder = path.resolve(folder);
  if (fs.existsSync(folder) && fs.readdirSync(folder).length > 0) fail(`${folder} is not empty; give --vendor a new or empty folder`);
  fs.mkdirSync(folder, { recursive: true });
  const staging = `${LIB}.new`;
  fs.rmSync(staging, { recursive: true, force: true });
  fs.mkdirSync(staging, { recursive: true });
  const packages = [];
  for (const pkg of PACKAGES) {
    const meta = JSON.parse((await download(`${REGISTRY}/${pkg.name}/${pkg.version}`)).toString('utf8'));
    if (meta.version !== pkg.version) fail(`the registry answered ${pkg.name} ${meta.version} for ${pkg.version}`);
    if (meta.dist?.integrity !== pkg.integrity) fail(`the registry publishes ${pkg.name} ${pkg.version} with integrity ${meta.dist?.integrity}, not the pinned ${pkg.integrity}`);
    if (meta.dist?.tarball !== tarballUrl(pkg)) fail(`the registry's tarball for ${pkg.name} ${pkg.version} is ${meta.dist?.tarball}, not ${tarballUrl(pkg)}`);
    const gz = await download(tarballUrl(pkg));
    if (sri512(gz) !== pkg.integrity) fail(`${tarballUrl(pkg)} does not match its integrity ${pkg.integrity}`);
    fs.writeFileSync(path.join(folder, tarballName(pkg)), gz);
    const tarball = readTarball(gz);
    const manifest = JSON.parse(tarball.get('package.json').toString('utf8'));
    if (manifest.name !== pkg.name || manifest.version !== pkg.version) fail(`${tarballName(pkg)} holds ${manifest.name} ${manifest.version}`);
    const { pairs, licence } = selectFiles(pkg, tarball);
    const files = [];
    for (const [from, to] of pairs) {
      const bytes = tarball.get(from);
      const target = path.join(staging, pkg.name, to);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.writeFileSync(target, bytes);
      files.push({ path: `${pkg.name}/${to}`, from, size: bytes.length, sha256: sha256(bytes) });
    }
    files.sort((a, b) => (a.path < b.path ? -1 : 1));
    packages.push({
      name: pkg.name,
      version: pkg.version,
      tarball: tarballUrl(pkg),
      integrity: pkg.integrity,
      license: manifest.license,
      license_file: `${pkg.name}/${licence}`,
      whole_package: !!pkg.whole,
      ...(pkg.whole ? { tarball_files: [...tarball.keys()].sort() } : {}),
      files,
    });
    console.log(`${pkg.name} ${pkg.version}: kept ${files.length} of the tarball's ${tarball.size} file(s)`);
  }
  const derived = await deriveAll(staging);
  writePin(staging, { schema_version: SCHEMA, registry: REGISTRY, packages, derived });
  const problems = [...verifyAgainstTarballs(staging, folder), ...(await checkDerived(staging))];
  if (problems.length) {
    console.error(problems.map((p) => `::error::${p}`).join('\n'));
    fail(`the staged tree at ${staging} did not verify; figure/lib is unchanged`);
  }
  fs.rmSync(LIB, { recursive: true, force: true });
  fs.renameSync(staging, LIB);
  for (const d of derived) console.log(`derived ${d.path}: ${d.size} B with esbuild ${d.esbuild}`);
  console.log(`vendored into ${LIB_REL}; tarballs kept in ${folder}`);
}

async function derive() {
  const problems = [];
  const pin = readPin(LIB, problems);
  if (!pin) fail(problems.join('; '));
  pin.derived = await deriveAll(LIB);
  writePin(LIB, pin);
  for (const d of pin.derived) console.log(`derived ${d.path}: ${d.size} B with esbuild ${d.esbuild}`);
}

function report(problems, okLine) {
  if (problems.length) {
    console.error(`${problems.length} problem(s) with the figure libraries (${LIB_REL}):\n`);
    for (const p of problems) console.error(`::error::${p}\n`);
    process.exit(1);
  }
  console.log(okLine);
}

// Each case copies figure/lib into a scratch folder, breaks one thing, and runs --check-derived
// there. The untouched copy must pass, and every broken one must fail for its own reason.
async function selfTest() {
  const esbuild = loadEsbuild();
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'figure-lib-selftest-'));
  const editPin = (change) => (dir) => {
    const pin = JSON.parse(fs.readFileSync(path.join(dir, 'pin.json'), 'utf8'));
    change(pin);
    writePin(dir, pin);
  };
  // A derived file edited, and its record moved to match it: the hashes agree, the source does not.
  const reblessed = (dir) => {
    const target = path.join(dir, DERIVED[1].path);
    const bytes = Buffer.concat([fs.readFileSync(target), Buffer.from('globalThis.unreviewed=1;\n')]);
    fs.writeFileSync(target, bytes);
    editPin((pin) => Object.assign(pin.derived.find((r) => r.path === DERIVED[1].path), { size: bytes.length, sha256: sha256(bytes) }))(dir);
  };
  const cases = [
    ['the vendored tree as committed passes', () => {}, null],
    ['a derived file that matches its record but not its source fails', reblessed, 'is not what esbuild'],
    ['an edited source fails', (dir) => fs.appendFileSync(path.join(dir, DERIVED[0].source), '\n'), 'is not the source'],
    ['a missing derived file fails', (dir) => fs.rmSync(path.join(dir, DERIVED[2].path)), 'is missing'],
    ['another esbuild version fails and names the command', editPin((pin) => { pin.derived[0].esbuild = '0.0.1'; }), DERIVE_COMMAND],
    ['other arguments fail', editPin((pin) => { pin.derived[1].arguments.target = 'es2015'; }), 'this script makes it'],
    ['a derived record that is gone fails', editPin((pin) => { pin.derived.pop(); }), 'derived file(s)'],
    ['a package version this script does not pin fails', editPin((pin) => { pin.packages[0].version = '0.0.1'; }), 'vendor it again'],
    ['pin.json replaced by null fails', (dir) => fs.writeFileSync(path.join(dir, 'pin.json'), 'null\n'), 'JSON object'],
  ];
  let failures = 0;
  try {
    for (const [name, mutate, expected] of cases) {
      const dir = path.join(scratch, 'lib');
      fs.rmSync(dir, { recursive: true, force: true });
      fs.cpSync(LIB, dir, { recursive: true });
      mutate(dir);
      const problems = await checkDerived(dir, esbuild);
      const good = expected === null ? problems.length === 0 : problems.some((p) => p.includes(expected));
      console.log(`${good ? 'ok  ' : 'FAIL'} ${name}`);
      if (!good) {
        failures++;
        console.error(`  expected ${expected === null ? 'no problem' : JSON.stringify(expected)}, got:\n  ${problems.join('\n  ') || '(no problem)'}`);
      }
    }
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
  if (failures) fail(`${failures} of ${cases.length} self test case(s) did not behave as expected`);
  console.log(`vendor-figure-libraries self test: ${cases.length} cases behaved as expected`);
}

async function main() {
  const [mode, arg] = process.argv.slice(2);
  switch (mode) {
    case '--vendor':
      return vendor(arg);
    case '--verify-tarballs':
      if (!arg) fail('--verify-tarballs needs the folder that holds the tarballs');
      return report(verifyAgainstTarballs(LIB, path.resolve(arg)), `every published file in ${LIB_REL} matches its tarball in ${arg}`);
    case '--derive':
      return derive();
    case '--check-derived': {
      const esbuild = loadEsbuild();
      return report(await checkDerived(LIB, esbuild), `derived figure libraries OK: ${DERIVED.length} files re-derived with esbuild ${esbuild.version}, byte for byte`);
    }
    case '--self-test':
      return selfTest();
    default:
      fail('usage: node scripts/vendor-figure-libraries.mjs --vendor <empty folder> | --verify-tarballs <folder> | --derive | --check-derived | --self-test');
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
