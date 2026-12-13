/**
 * One of this window's own window-owned or main-owned values changed (agent-settings S4): a
 * person's click in this window, or a chat's change applied here. `clientState.ts` hears it and
 * reports the window's snapshot within a quarter second.
 *
 * Without it the daemon read the value from before the click until the next heartbeat, up to
 * twenty seconds later: it answered "already" for a value the window no longer showed, or raised
 * a card showing the old value and then heard "it changed while waiting". Another window's write
 * arrives here as a `storage` event, which the reporter hears on its own.
 *
 * No imports, so a store anywhere in the app can call it without pulling the settings channel in.
 */
export const WINDOW_SETTING_CHANGED_EVENT = 'biorouter:window-setting-changed';

export function noteWindowSettingChanged(): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new Event(WINDOW_SETTING_CHANGED_EVENT));
}
