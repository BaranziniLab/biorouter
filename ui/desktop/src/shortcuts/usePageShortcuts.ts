import { useEffect, useRef } from 'react';

import { isTerminalFocused } from '../utils/terminalFocus';
import { firstPress } from './firstPress';
import { isComposing } from './match';
import { overlayHasTheKeyboard, takesText } from './overlays';
import { ANSWERED_THERE, pageCommand, type PressPlace } from './pageCommand';
import { shortcutSurface, shortcutSystem } from './platform';
import { COMMANDS, type CommandId } from './registry';

export { ANSWERED_THERE, pageCommand, type PressPlace } from './pageCommand';

/**
 * The page's one listener for the app's shortcuts. `App.tsx` mounts it once and says what each
 * command does. Which keys are the page's to answer is in `pageCommand.ts`.
 */

/** Does the command. Return false to leave the press alone, for a page where it means nothing. */
export type RunShortcut = (id: CommandId, event: KeyboardEvent) => boolean | void;

/**
 * Commands whose key a focused row or tab takes first (F2). The page waits for the row: it answers
 * when the press has come back up unhandled.
 */
const AFTER_THE_ROW: ReadonlySet<string> = new Set(
  COMMANDS.filter((command) => command.when === 'row').flatMap((command) => command.insteadOf ?? [])
);

/** Held, the key goes on along the strip, as it does in a browser. Any other key runs once. */
const WHILE_HELD: ReadonlySet<CommandId> = new Set(['tab.next', 'tab.previous']);

const here = (): PressPlace => ({
  system: shortcutSystem(),
  surface: shortcutSurface(),
  inTerminal: isTerminalFocused(),
  inText: takesText(document.activeElement),
});

/** Listens for the page's shortcuts while the component is mounted. */
export function usePageShortcuts(run: RunShortcut): void {
  const latest = useRef(run);
  latest.current = run;

  useEffect(() => {
    /** The key whose press was answered. Its repeats are nobody else's. */
    let answered: string | null = null;
    const take = (event: KeyboardEvent) => {
      event.preventDefault();
      // The terminal sends a key to the shell whether or not it was prevented.
      if (isTerminalFocused()) event.stopPropagation();
    };
    const answer = (event: KeyboardEvent, afterTheRow: boolean) => {
      if (event.repeat) {
        if (event.code !== answered) return;
        if (!afterTheRow) {
          const id = pageCommand(firstPress(event), here());
          if (id && WHILE_HELD.has(id)) latest.current(id, event);
        }
        take(event);
        return;
      }
      if (!afterTheRow) answered = null;
      if (event.defaultPrevented || isComposing(event)) return;
      // Most presses are typing.
      const plain = !event.metaKey && !event.ctrlKey && !event.altKey;
      if (plain && event.key.length === 1) return;
      const place = here();
      const id = pageCommand(event, place);
      if (!id || ANSWERED_THERE.has(id) || AFTER_THE_ROW.has(id) !== afterTheRow) return;
      if (overlayHasTheKeyboard(id)) return;
      if (latest.current(id, event) === false) return;
      answered = event.code;
      event.preventDefault();
      if (place.inTerminal) event.stopPropagation();
    };
    // Before the field with focus, which may use the key for itself.
    const first = (event: KeyboardEvent) => answer(event, false);
    const last = (event: KeyboardEvent) => answer(event, true);
    window.addEventListener('keydown', first, true);
    window.addEventListener('keydown', last);
    return () => {
      window.removeEventListener('keydown', first, true);
      window.removeEventListener('keydown', last);
    };
  }, []);
}
