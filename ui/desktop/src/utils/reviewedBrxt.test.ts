// @vitest-environment node
import { expect, it } from 'vitest';
import { ReviewedBrxt } from './reviewedBrxt';

it('binds a preview to its window, service, exact file, bytes and declared manifest', () => {
  const previews = new ReviewedBrxt<object, object>();
  const window = {},
    daemon = {};
  const bytes = Buffer.from('fixture package');
  const manifest = { name: 'notes' };
  previews.remember(window, daemon, 'notes.brxt', bytes, manifest);
  expect(() => previews.verify(window, daemon, 'notes.brxt', bytes, { ...manifest })).not.toThrow();
  expect(() => previews.verify({}, daemon, 'notes.brxt', bytes, manifest)).toThrow(/review/i);
  expect(() => previews.verify(window, {}, 'notes.brxt', bytes, manifest)).toThrow(/review/i);
  expect(() => previews.verify(window, daemon, 'other.brxt', bytes, manifest)).toThrow(/review/i);
  expect(() =>
    previews.verify(window, daemon, 'notes.brxt', Buffer.from('changed notes'), manifest)
  ).toThrow(/review/i);
  expect(() =>
    previews.verify(window, daemon, 'notes.brxt', bytes, { name: 'unselected' })
  ).toThrow(/review/i);
});
