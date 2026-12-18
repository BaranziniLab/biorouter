import type { KeyPress } from './match';

/**
 * A held key's repeat, read as if it were the first press.
 *
 * `matches` takes a repeat for no press at all, which is right for a command that runs once. Where
 * holding the key goes on, as through the matches of a search or along a strip of tabs, ask with
 * this. In a browser it also keeps the repeats of ⌘F and ⌘G from opening the browser's own find.
 */
export const firstPress = (event: KeyPress): KeyPress => ({
  key: event.key,
  code: event.code,
  metaKey: event.metaKey,
  ctrlKey: event.ctrlKey,
  altKey: event.altKey,
  shiftKey: event.shiftKey,
  keyCode: event.keyCode,
  isComposing: event.isComposing,
  nativeEvent: event.nativeEvent,
});
