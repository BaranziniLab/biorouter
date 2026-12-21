import { expect, it } from 'vitest';
import { holdInitialComposerSubmit, takeInitialComposerSubmit } from './initialComposerSubmit';

it('spends first-send provenance once for the same new session and exact text', () => {
  holdInitialComposerSubmit('new-session', 'Connect to hpc');

  expect(takeInitialComposerSubmit('different-session', 'Connect to hpc', [])).toBe(false);
  expect(takeInitialComposerSubmit('new-session', 'Connect to hpc', [])).toBe(true);
  expect(takeInitialComposerSubmit('new-session', 'Connect to hpc', [])).toBe(false);
});

it('discards first-send provenance if initial cargo was changed', () => {
  holdInitialComposerSubmit('new-session', 'Connect to hpc');

  expect(takeInitialComposerSubmit('new-session', 'Connect to production', [])).toBe(false);
  expect(takeInitialComposerSubmit('new-session', 'Connect to hpc', [])).toBe(false);
});
