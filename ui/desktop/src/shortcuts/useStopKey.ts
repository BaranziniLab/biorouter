import { useCallback, useEffect, useRef, type RefObject } from 'react';

import { escapeOnlyHidATooltip } from '../components/ui/Tooltip';
import { SEARCH_UI_ATTRIBUTE } from '../utils/searchHighlighter';
import { isTerminalFocused } from '../utils/terminalFocus';
import { matches } from './match';
import { overlayOpen, takesText } from './overlays';

/**
 * Escape stops the answer in the pane you are in, and ⌘. does too on a Mac.
 *
 * Escape belongs first to whatever is nearest: a menu, a dialog, a list of mentions, a recording,
 * a tab being dragged, a name being edited. One press does one thing, so if any of them took it
 * the answer goes on. Each of them prevents the event, and this listener looks at the event after
 * every other one has run, so it does not matter who listened first.
 *
 * A tooltip is not nearer. Nobody opened it, and the Stop button's own says Esc.
 */

/** The box `BaseChat` draws around one chat's transcript and composer. */
const CHAT = '[data-preview-area="column"]';
const TRANSCRIPT = '[data-preview-transcript]';
/** Something being written inside the transcript or the queue, buttons included. */
const EDITING = `[data-message-editor], [data-a2ui-editor], [${SEARCH_UI_ATTRIBUTE}]`;

export interface StopKeyOptions {
  /** An answer is running here. */
  running: boolean;
  /** The composer. Its chat's transcript is found from it. */
  composer: RefObject<HTMLElement | null>;
  /** The message box, the one field in the composer where Escape can mean Stop. */
  field: RefObject<HTMLElement | null>;
  /** The composer wants the key for itself: a recording, or the list of mentions. */
  busy: () => boolean;
  stop: () => void;
}

export function useStopKey(options: StopKeyOptions): void {
  const latest = useRef(options);
  latest.current = options;
  const { running } = options;

  /** The element is in this chat's message box or transcript, and not in something being written. */
  const holds = useCallback((element: EventTarget | null): boolean => {
    const { composer, field } = latest.current;
    const box = composer.current;
    if (!box || !(element instanceof Element) || box.closest('[inert]')) return false;
    const transcript = box.closest(CHAT)?.querySelector(TRANSCRIPT);
    if (!box.contains(element) && !transcript?.contains(element)) return false;
    if (isTerminalFocused(element) || element.closest(EDITING)) return false;
    return element === field.current || !takesText(element);
  }, []);

  // A press on the words of the transcript leaves focus on the page itself, and so does Send when
  // Stop takes its place. Then the last place the person was in says which chat they mean.
  const wasHere = useRef(false);
  useEffect(() => {
    const note = (event: Event) => {
      wasHere.current = holds(event.target);
    };
    window.addEventListener('pointerdown', note, true);
    window.addEventListener('focusin', note, true);
    return () => {
      window.removeEventListener('pointerdown', note, true);
      window.removeEventListener('focusin', note, true);
    };
  }, [holds]);

  useEffect(() => {
    if (!running) return;

    const isHere = (): boolean => {
      const focused = document.activeElement;
      const nowhere = !focused || focused === document.body || focused === document.documentElement;
      if (!nowhere) return holds(focused);
      return wasHere.current && !latest.current.composer.current?.closest('[inert]');
    };

    const pending = new Set<number>();
    const onKeyDown = (event: KeyboardEvent) => {
      if (!matches(event, 'turn.stop')) return;
      // Read now: by the time the others have run, what they closed is gone.
      if (!isHere() || overlayOpen() || latest.current.busy()) return;
      const timer = window.setTimeout(() => {
        pending.delete(timer);
        if (event.defaultPrevented && !escapeOnlyHidATooltip(event)) return;
        latest.current.stop();
      }, 0);
      pending.add(timer);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      pending.forEach((timer) => window.clearTimeout(timer));
    };
  }, [holds, running]);
}
