// @vitest-environment node
import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { plainText } from './plainText';

// `untrusted_text::plain_text` in `biorouter-mcp` reads the same cases.
const cases: { name: string; text: string; long?: boolean; plain: string }[] = JSON.parse(
  readFileSync(
    new URL(
      '../../../../crates/biorouter-mcp/tests/fixtures/a2ui/plain-text.json',
      import.meta.url
    ),
    'utf8'
  )
);

it.each(cases)('cleans $name', ({ text, long, plain }) => {
  expect(plainText(text, long)).toBe(plain);
  expect(plainText(plain, long)).toBe(plain);
});
