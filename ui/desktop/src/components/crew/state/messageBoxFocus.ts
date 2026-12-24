import { useEffect, useLayoutEffect, type RefObject } from 'react';
import { canFocus, focusIsLost, FOCUS_HOLD } from './focusReturn';

/**
 * The keyboard goes back to the message box after a drop. While the workspace is away, another
 * screen stands in for the channel and takes the box with it, so someone who was typing would come
 * back to their draft with the keyboard on nothing.
 *
 * Only the box that had the keyboard when it left gets it back, on the same channel, and only when
 * the person put it nowhere else meanwhile.
 */
let waiting: { destination: string; stop(): void } | null = null;

function wait(destination: string) {
  const onFocus = (event: FocusEvent) => {
    // A title that only holds the keyboard for the control before it is nobody's choice.
    if (event.target instanceof Element && event.target.hasAttribute(FOCUS_HOLD)) return;
    forget();
  };
  document.addEventListener('focusin', onFocus, true);
  waiting = {
    destination,
    stop: () => document.removeEventListener('focusin', onFocus, true),
  };
}

function forget() {
  waiting?.stop();
  waiting = null;
}

/** For the message box `box` of the channel `destination`. */
export function useKeyboardAfterDrop(
  box: RefObject<HTMLTextAreaElement | null>,
  destination: string
): void {
  useLayoutEffect(() => {
    const node = box.current;
    const hadIt = waiting?.destination === destination;
    forget();
    // Text the person selected meanwhile, to copy it, would be lost with a focus.
    const selecting = document.getSelection()?.isCollapsed === false;
    if (hadIt && !selecting && focusIsLost() && canFocus(node)) node.focus();
    return () => {
      // Runs before the box is taken out, so it still has the keyboard if it had it.
      if (node && document.activeElement === node) wait(destination);
    };
  }, [box, destination]);
}

/** For the Crew view: someone who left it does not find the keyboard in the box on their return. */
export function useNoKeyboardAfterLeaving(): void {
  useEffect(() => forget, []);
}
