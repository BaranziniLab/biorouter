const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const test = require('node:test');
const {
  LICENSE_SHA256,
  LLAMA_BUILD,
  downloadVerified,
  placeLicense,
  sha256File,
} = require('./fetch-llama-server');

const COPY = path.join(__dirname, 'licenses', 'llama.cpp-LICENSE.txt');

function scratch(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fetch-llama-server-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('the LICENSE a build needs comes from this repository, without a request', (t) => {
  const dest = path.join(scratch(t), 'LICENSE');
  placeLicense(dest, { fetch: () => assert.fail('no request is needed') });
  assert.equal(
    sha256File(dest),
    LICENSE_SHA256,
    `${COPY} is not llama.cpp's LICENSE at ${LLAMA_BUILD}`
  );
});

test('a copy that is not the pinned LICENSE is never used', (t) => {
  const dir = scratch(t);
  const dest = path.join(dir, 'LICENSE');
  const changed = path.join(dir, 'changed.txt');
  fs.writeFileSync(changed, `${fs.readFileSync(COPY, 'utf8')}\n`);
  for (const copy of [changed, path.join(dir, 'absent.txt')]) {
    const asked = [];
    placeLicense(dest, { copy, fetch: (...args) => asked.push(args) });
    assert.deepEqual(asked, [
      [
        `https://raw.githubusercontent.com/ggml-org/llama.cpp/${LLAMA_BUILD}/LICENSE`,
        dest,
        LICENSE_SHA256,
      ],
    ]);
    assert.equal(fs.existsSync(dest), false);
  }
});

test('a download that is not the pinned file is refused and not kept', (t) => {
  const dir = scratch(t);
  const dest = path.join(dir, 'LICENSE');
  const changed = path.join(dir, 'changed.txt');
  fs.writeFileSync(changed, 'another text');
  assert.throws(
    () => downloadVerified(pathToFileURL(changed).href, dest, LICENSE_SHA256),
    /SHA-256 mismatch/
  );
  assert.deepEqual(fs.readdirSync(dir), ['changed.txt']);
  downloadVerified(pathToFileURL(COPY).href, dest, LICENSE_SHA256);
  assert.equal(sha256File(dest), LICENSE_SHA256);
});
