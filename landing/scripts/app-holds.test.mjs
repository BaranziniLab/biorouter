import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { readHeldIds, withoutHeld } from './lib/app-holds.mjs';

const catalog = `${JSON.stringify({ format: 2, items: [{ id: 'a' }, { id: 'b' }] }, null, 2)}\n`;

test('a catalog directory with no holds file holds nothing', () => {
  assert.deepEqual(readHeldIds(mkdtempSync(join(tmpdir(), 'holds-'))), []);
  assert.equal(withoutHeld(catalog, []), catalog);
});

test('held items are dropped and the catalog keeps its format', () => {
  const out = withoutHeld(catalog, ['b']);
  assert.deepEqual(JSON.parse(out).items, [{ id: 'a' }]);
  assert.ok(out.endsWith('}\n'));
});

test('a hold without a reason is refused', () => {
  const dir = mkdtempSync(join(tmpdir(), 'holds-'));
  writeFileSync(join(dir, 'app-holds.json'), JSON.stringify({ format: 1, held: [{ id: 'a' }] }));
  assert.throws(() => readHeldIds(dir), /id and a reason/);
});
