#!/usr/bin/env node
// The Node reference for the figure worker's vega role (crates/biorouter/src/figure_worker.rs).
//
// Draws every case of engine-cases.json in a bare Node `vm` context with the same files, in the same order, that
// the worker loads into Boa: shims.js, canvas-shim.js, vega, vega-lite, vega-interpreter, then dry.js with the font
// width table. Each case gets a fresh context, and promise jobs and timers are drained the way the worker drains
// them. crates/biorouter/tests/vega_dry_run.rs then requires Boa's answers to equal these, field by field.
//
// It also draws the first case with the published vega-lite.min.js in place of the lowered es2020 build, and
// requires the same answer: the lowering changes the syntax, never what a figure draws. Boa cannot load the
// published file (the test the_published_vega_lite_still_fails_in_boa), which is why the worker loads the other.
//
//   node scripts/figure-vega-reference.mjs           write engine-cases.node.json
//   node scripts/figure-vega-reference.mjs --check   fail if engine-cases.node.json differs from a fresh run
//
// Needs Node and nothing installed: everything it reads is in the repository.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import vm from 'node:vm';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const FIGURE = join(ROOT, 'crates/biorouter-mcp/src/autovisualiser/figure');
const VEGA = join(FIGURE, 'vega');
const LIB = join(FIGURE, 'lib');
const read = (...parts) => readFileSync(join(...parts), 'utf8');

// The same three files figure_libraries::text serves (crates/biorouter-mcp/build.rs embeds them), in load order.
const LIBRARIES = [
  ['vega', 'vega/build/vega.js'],
  ['vega-lite', 'vega-lite/vega-lite.es2020.min.js'],
  ['vega-interpreter', 'vega-interpreter/vega-interpreter.min.js'],
];
const PUBLISHED_VEGA_LITE = 'vega-lite/upstream/vega-lite.min.js';
// The worker's cap on timers run for one figure (figure_worker::TIMERS_UP_TO).
const TIMERS_UP_TO = 10000;

const shims = read(VEGA, 'shims.js');
const canvas = read(VEGA, 'canvas-shim.js');
const dry = read(VEGA, 'dry.js');
const widths = read(FIGURE, 'font-widths.json');
const libraries = Object.fromEntries(LIBRARIES.map(([name, file]) => [name, read(LIB, file)]));

const flush = () => new Promise((done) => setImmediate(done));

async function draw(specText, vegaLite = libraries['vega-lite']) {
  const context = vm.createContext({});
  vm.runInContext(shims, context, { filename: 'shims.js' });
  vm.runInContext(canvas, context, { filename: 'canvas-shim.js' });
  vm.runInContext(libraries.vega, context, { filename: 'vega.js' });
  vm.runInContext(vegaLite, context, { filename: 'vega-lite.js' });
  vm.runInContext(libraries['vega-interpreter'], context, { filename: 'vega-interpreter.js' });
  const figure = vm.runInContext(`(${dry})(${widths})`, context, { filename: 'dry.js' });
  figure.start(specText);
  for (let timers = 0; ; timers++) {
    await flush();
    if (timers >= TIMERS_UP_TO || !context.__br_run_timer()) break;
  }
  await flush();
  return JSON.parse(figure.take());
}

const { cases } = JSON.parse(read(VEGA, 'engine-cases.json'));
const answers = {};
for (const { name, spec } of cases) answers[name] = await draw(JSON.stringify(spec));
const first = cases[0];
const published = await draw(JSON.stringify(first.spec), read(LIB, PUBLISHED_VEGA_LITE));
if (!isDeepStrictEqual(published, answers[first.name])) {
  console.error(`The published vega-lite.min.js draws "${first.name}" differently from the es2020 build.`);
  process.exit(1);
}
const reference = {
  about: 'Written by scripts/figure-vega-reference.mjs from engine-cases.json; do not edit by hand.',
  published: { case: first.name, answer: published },
  cases: answers,
};

const target = join(VEGA, 'engine-cases.node.json');
if (process.argv.includes('--check')) {
  let recorded;
  try {
    recorded = JSON.parse(readFileSync(target, 'utf8'));
  } catch (e) {
    console.error(`Cannot read ${target}: ${e.message}`);
    process.exit(1);
  }
  if (!isDeepStrictEqual(recorded, reference)) {
    const stale = Object.keys(answers).filter((name) => !isDeepStrictEqual(recorded.cases?.[name], answers[name]));
    console.error(
      `engine-cases.node.json is stale${stale.length ? ` (${stale.join(', ')})` : ''}; ` +
        'run node scripts/figure-vega-reference.mjs and commit the result.',
    );
    process.exit(1);
  }
  console.log(`engine-cases.node.json matches Node for ${cases.length} cases.`);
} else {
  writeFileSync(target, JSON.stringify(reference, null, 1) + '\n');
  console.log(`Wrote ${target} (${cases.length} cases).`);
}
