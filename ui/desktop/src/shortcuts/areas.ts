import { focusRegion } from '../utils/focusRegion';
import { ROUTE_SURFACE_SELECTOR } from '../utils/navigationUtils';
import { ARTIFACT_PANEL_ATTR } from '../utils/tabCycle';
import { TERMINAL_DOCK_SELECTOR } from '../utils/terminalFocus';

/**
 * The parts of the window, for the keys that move between them (`area.next`, `area.previous`) and
 * the one that goes to the message box (`composer.focus`). They are found in the page when the key
 * is pressed, so a part that is not on screen is not in the round.
 *
 * In a split each of these is the one of the pane in use.
 */

/** The field of a chat's composer, and of Crew's. Never a queued message or one being edited. */
const MESSAGE_BOX = '.br-composer-input, .crew-compose-card textarea';
const TRANSCRIPT = '[data-preview-transcript]';
const PANE = '[data-chat-group-id][data-active-group="true"]';
const CONVERSATIONS = '#conversations-column';

/** Where a press of Tab would stop. */
const STOP =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]';

type AreaName = 'conversations' | 'chat' | 'message' | 'panel' | 'terminal';

interface Area {
  name: AreaName;
  root: HTMLElement;
  /** Puts the keyboard in the area the first time, or when what had it is gone. */
  enter: () => boolean;
}

/** On screen, and not set aside: a pane too small for its chat holds it inert. */
function reachable(element: HTMLElement): boolean {
  if (!element.isConnected || element.closest('[inert], [hidden]')) return false;
  // jsdom has no `checkVisibility`.
  return typeof element.checkVisibility === 'function'
    ? element.checkVisibility({ visibilityProperty: true })
    : getComputedStyle(element).display !== 'none';
}

function find(selector: string, within: Document | Element): HTMLElement | null {
  return (
    Array.from(within.querySelectorAll<HTMLElement>(selector)).find((one) => reachable(one)) ?? null
  );
}

/** The pane in use, or the whole page where there are no panes. */
const pane = (): Document | Element => document.querySelector(PANE) ?? document;

function focus(element: HTMLElement | null): boolean {
  if (!element || !reachable(element)) return false;
  element.focus();
  return document.activeElement === element;
}

const firstStop = (root: HTMLElement) =>
  Array.from(root.querySelectorAll<HTMLElement>(STOP)).find(
    (one) => one.tabIndex >= 0 && reachable(one)
  ) ?? null;

/** Puts the cursor in the message box in use, after what is written. False when there is none. */
export function focusMessageBox(): boolean {
  const field = find(MESSAGE_BOX, pane());
  if (!focus(field)) return false;
  if (field instanceof HTMLTextAreaElement) {
    field.setSelectionRange(field.value.length, field.value.length);
  }
  return true;
}

/** Puts the cursor in the terminal of the pane in use. False when none is open. */
export function focusTerminal(): boolean {
  const terminal = find(TERMINAL_DOCK_SELECTOR, pane());
  return terminal !== null && enterTerminal(terminal);
}

/** Of several terminals in one dock, the one in front is the one on screen. */
const enterTerminal = (terminal: HTMLElement) =>
  focus(find('.xterm-helper-textarea', terminal)) || focus(firstStop(terminal));

/** The areas on screen, in the order the keys go through them. */
function areas(): Area[] {
  const scope = pane();
  const found: Area[] = [];

  const conversations = find(CONVERSATIONS, document);
  if (conversations) {
    const enter = () =>
      focus(find('[aria-current="page"]', conversations)) || focus(firstStop(conversations));
    found.push({ name: 'conversations', root: conversations, enter });
  }

  const field = find(MESSAGE_BOX, scope);
  // A new chat's greeting stands around its message box, and is not a place of its own. A page
  // with no chat in it is one place.
  const page =
    find(TRANSCRIPT, scope) ?? document.querySelector<HTMLElement>(ROUTE_SURFACE_SELECTOR);
  if (page && !(field && page.matches(TRANSCRIPT) && page.contains(field))) {
    const enter = () => focusRegion(find('.br-scroll-viewport', page) ?? page);
    found.push({ name: 'chat', root: page, enter });
  }

  if (field) {
    // The composer's own controls and its footer are part of it.
    const root = field.closest<HTMLElement>('.biorouter-composer-card')?.parentElement ?? field;
    found.push({ name: 'message', root, enter: () => focus(field) });
  }

  const panel = find(`[${ARTIFACT_PANEL_ATTR}]`, scope);
  if (panel) {
    const enter = () =>
      focus(find('[role="tab"][aria-selected="true"]', panel)) || focus(firstStop(panel));
    found.push({ name: 'panel', root: panel, enter });
  }

  const terminal = find(TERMINAL_DOCK_SELECTOR, scope);
  if (terminal) {
    found.push({ name: 'terminal', root: terminal, enter: () => enterTerminal(terminal) });
  }
  return found;
}

/** A page without a chat holds its own controls, and the panel beside it. The smallest wins. */
const areaOf = (element: Element | null, found: readonly Area[]): Area | undefined =>
  found
    .filter((area) => element !== null && area.root.contains(element))
    .sort((a, b) => (a.root.contains(b.root) ? 1 : b.root.contains(a.root) ? -1 : 0))[0];

/** What last had the keyboard in each area. */
const last = new Map<AreaName, HTMLElement>();

function remember(event: FocusEvent): void {
  const { target } = event;
  if (!(target instanceof HTMLElement)) return;
  const area = areaOf(target, areas());
  if (area) last.set(area.name, target);
}

/** Notes where the keyboard is in each area. One per window; returns the function that stops it. */
export function trackAreas(): () => void {
  document.addEventListener('focusin', remember);
  return () => {
    document.removeEventListener('focusin', remember);
    last.clear();
  };
}

/** Moves the keyboard to the next area, or the one before, where it last was there. */
export function moveToArea(offset: 1 | -1): boolean {
  const found = areas();
  const here = areaOf(document.activeElement, found);
  const at = here ? found.indexOf(here) : offset === 1 ? -1 : 0;
  for (let step = 1; step <= found.length; step += 1) {
    const area = found[(at + offset * step + found.length * step) % found.length];
    if (area === here) return false;
    const before = last.get(area.name);
    // The message box is the place to write, whatever of it was used last.
    const back = area.name !== 'message' && before && area.root.contains(before) ? before : null;
    if (focus(back) || area.enter()) return true;
  }
  return false;
}
