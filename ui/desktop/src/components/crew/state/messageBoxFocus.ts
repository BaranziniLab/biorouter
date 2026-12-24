import { useEffect, useLayoutEffect, type RefObject } from 'react';
import { canFocus, focusIsLost, FOCUS_HOLD } from './focusReturn';

/**
 * The keyboard goes back to the message box after a drop. While the workspace is away, another
 * screen stands in for the channel and takes the box with it, so someone who was typing would come
 * back to their draft with the keyboard on nothing.
 *
 * Only the box that had the keyboard when it left gets it back, on the same channel, and only when
 * the person put it nowhere else and pressed no key meanwhile. A key they pressed went nowhere, so
 * the draft lacks it, and what they typed next would make another message of it.
 */
let waiting: { destination: string; stop(): void } | null = null;

/** Keys that do nothing by themselves. */
const MODIFIERS = new Set(['Shift', 'Control', 'Alt', 'AltGraph', 'Meta', 'CapsLock', 'Fn']);

function wait(destination: string) {
  const onFocus = (event: FocusEvent) => {
    // A title that only holds the keyboard for the control before it is nobody's choice.
    if (event.target instanceof Element && event.target.hasAttribute(FOCUS_HOLD)) return;
    forget();
  };
  const onKey = (event: KeyboardEvent) => {
    if (!MODIFIERS.has(event.key)) forget();
  };
  document.addEventListener('focusin', onFocus, true);
  document.addEventListener('keydown', onKey, true);
  waiting = {
    destination,
    stop: () => {
      document.removeEventListener('focusin', onFocus, true);
      document.removeEventListener('keydown', onKey, true);
    },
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
