import { readFileSync } from 'node:fs';
import * as path from 'node:path';
import { beforeEach, describe, expect, it } from 'vitest';
import {
  RETRACTED_PRIVATE_EXTENSION_KEYS,
  learnedPrivateExtensionKeys,
  rememberPrivateExtensionKeys,
} from './privateSet';
import { effectivePrivacy, FALLBACK_REGISTRY } from './registry';
import { PRIVATE_EXTENSION_KEYS, classifyExtension } from '../settings/extensions/extensionPrivacy';

/**
 * Owner decision 63 (2026-12-05) made gptr public. A desktop that fetched a
 * registry from before it learned `gptr` and `gptragent` as private, and that
 * learned set only grows, so the retraction list is the one thing that lets
 * such a machine badge gptr Public. These tests pin the list to the daemon's
 * copy and check that it lowers those two keys and nothing else.
 */

const STORAGE_KEY = 'biorouter.baam.privateExtensionKeys';

const DAEMON_SOURCE = path.join(
  __dirname,
  '..',
  '..',
  '..',
  '..',
  '..',
  'crates/biorouter/src/privacy/registry_live.rs'
);

/** The string literals of `RETRACTED_PRIVATE_EXTENSIONS` in the daemon's source. */
function daemonRetractedList(): string[] {
  const source = readFileSync(DAEMON_SOURCE, 'utf8');
  const declaration =
    /pub\(crate\) const RETRACTED_PRIVATE_EXTENSIONS: &\[&str\] =\s*&\[([^\]]*)\];/.exec(source);
  expect(
    declaration,
    'RETRACTED_PRIVATE_EXTENSIONS must still be one slice literal'
  ).not.toBeNull();
  return [...declaration![1].matchAll(/"([^"]*)"/g)].map((m) => m[1]);
}

beforeEach(() => {
  localStorage.clear();
});

describe('the retracted private keys', () => {
  it('equal the list the daemon compiles in', () => {
    expect([...RETRACTED_PRIVATE_EXTENSION_KEYS]).toEqual(daemonRetractedList());
    expect([...RETRACTED_PRIVATE_EXTENSION_KEYS]).toEqual(['gptr', 'gptragent']);
  });

  it('are not in the compiled private set', () => {
    for (const key of RETRACTED_PRIVATE_EXTENSION_KEYS) {
      expect(PRIVATE_EXTENSION_KEYS, key).not.toContain(key);
    }
  });

  it('are dropped from a set stored before the decision, and nothing else is', () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(['gptr', 'gptragent', 'labarchivesagent']));

    expect([...learnedPrivateExtensionKeys()]).toEqual(['labarchivesagent']);
    expect(classifyExtension('gptr')).toBe('public');
    expect(classifyExtension(' GptrAgent ')).toBe('public');
    expect(classifyExtension('labarchivesagent')).toBe('private');
  });

  it('are never learned again from a stale document, and the next write leaves them out', () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(['gptr', 'gptragent']));

    rememberPrivateExtensionKeys(['gptr', 'gptragent', 'labarchivesagent']);

    const stored: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null');
    expect(stored).toEqual(['labarchivesagent']);
    expect(learnedPrivateExtensionKeys().has('gptr')).toBe(false);

    // A key that is not retracted still never lowers.
    rememberPrivateExtensionKeys([]);
    expect(learnedPrivateExtensionKeys().has('labarchivesagent')).toBe(true);
  });

  it('leave gptr public in the registry the app ships', () => {
    expect(effectivePrivacy(FALLBACK_REGISTRY, 'gptr')).toBe('public');
    expect(effectivePrivacy(FALLBACK_REGISTRY, 'gptragent')).toBe('public');
    expect(effectivePrivacy(FALLBACK_REGISTRY, 'cdw')).toBe('private');
  });
});
