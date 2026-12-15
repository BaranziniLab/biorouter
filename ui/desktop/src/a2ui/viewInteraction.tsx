import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type MouseEventHandler,
  type PointerEvent,
  type PointerEventHandler,
  type ReactNode,
} from 'react';
import { flushSync } from 'react-dom';
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from '../components/ui/context-menu';
import { textSelectedInside } from '../components/QuotedTextSelection';
import { toastError } from '../toasts';
import { selectionReachesOutside } from '../utils/conversationSelection';

type Details = Record<string, unknown>;
type DetailSource = Details | (() => Details);

export function filterDetails(value: string) {
  const filter = value.trim();
  return filter ? { Filter: filter.length <= 256 ? filter : 'Long filter applied' } : {};
}

type ItemMenu = (event: MouseEvent, text: string, selection?: Details) => void;
interface ViewContext {
  register: (details: DetailSource) => () => void;
  read: () => Details;
  item: ItemMenu;
}

/** What a drawn chart can do, for the row of actions its frame puts on the title's line. */
export interface FigureHandle {
  shows: 'plot' | 'table';
  zoomed: boolean;
  do(what: 'table' | 'plot' | 'reset'): void;
  /** The data as tab-separated rows. */
  data(): string;
}
/**
 * A frame with such a row provides this and hears of every change (null when the chart is gone).
 * Without one the chart keeps its own quiet row under the plot.
 */
export const FigureHostContext = createContext<((figure: FigureHandle | null) => void) | null>(
  null
);

const Context = createContext<ViewContext | null>(null);
const noMenu: ItemMenu = () => undefined;
const empty = () => ({});

// Inspecting a chart stays local. Read the small set of visible values only
// on a deliberate action; pointer movement never sends data or updates a chat.
export function useViewDetails(details: DetailSource) {
  const context = useContext(Context);
  useLayoutEffect(() => context?.register(details), [context, details]);
}

export function useViewState() {
  return useContext(Context)?.read ?? empty;
}

export function useItemMenu() {
  return useContext(Context)?.item ?? noMenu;
}

function longPressPointer(event: PointerEvent) {
  return event.pointerType === 'touch' || event.pointerType === 'pen';
}

// Radix opens long-press menus from pointerdown without dispatching a contextmenu.
// Capture the same hit for either event, without choosing or submitting anything.
export function inspectOnPress<T extends Element = Element>(
  inspect: MouseEventHandler<T> | undefined,
  pointerDown?: PointerEventHandler<T>
) {
  return {
    onContextMenu: inspect,
    onPointerDown(event: PointerEvent<T>) {
      pointerDown?.(event);
      if (longPressPointer(event)) inspect?.(event);
    },
  };
}

function keepNativeEditor(event: MouseEvent<HTMLElement>) {
  if (
    event.target instanceof Element &&
    event.target.closest(
      'input, textarea:not(.br-data-tools__preview[readonly]), select, [contenteditable]:not([contenteditable=false])'
    )
  ) {
    event.stopPropagation();
  }
}

type Snapshot = { text: string; selection: Details; state: Details };
type Item = { native: Event; text: string; selection: Details };

interface InteractionProps {
  children: ReactNode;
  title?: string;
  onAsk?: (text: string, selection: Details, viewState: Details) => void;
}

async function copy(text: string) {
  try {
    if (window.electron?.copySelectedText) await window.electron.copySelectedText(text);
    else await navigator.clipboard.writeText(text);
  } catch {
    toastError({ title: 'Could not copy text', msg: 'Please try copying again.' });
  }
}

export function ViewInteraction({ children, title = '', onAsk }: InteractionProps) {
  const current = useRef<Item | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  // A selection that runs past this view is about the conversation around it,
  // whose own menu takes the click (`TranscriptSelectionMenu`).
  const [passed, setPassed] = useState(false);
  const pass = (event: MouseEvent<HTMLElement>) => {
    const next =
      event.target instanceof Node && selectionReachesOutside(event.currentTarget, event.target);
    if (next !== passed) flushSync(() => setPassed(next));
  };
  const context = useMemo<ViewContext>(() => {
    const details = new Map<symbol, DetailSource>();
    return {
      register(value) {
        const key = Symbol();
        details.set(key, value);
        return () => {
          details.delete(key);
        };
      },
      read: () =>
        Object.fromEntries(
          Array.from(details.values()).flatMap((entry) =>
            Object.entries(typeof entry === 'function' ? entry() : entry)
          )
        ),
      item(event, text, selection) {
        // A descendant knows the exact point under the pointer. Associate it
        // with this event only, before it reaches the enclosing Radix trigger.
        current.current = {
          native: event.nativeEvent,
          text,
          selection: selection ?? { excerpt: text },
        };
      },
    };
  }, []);

  const capture = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      event.stopPropagation();
      const target = event.target;
      // A long press or a right click on a graph can leave a different label selected.
      const excerpt = target instanceof Node ? textSelectedInside(event.currentTarget, target) : '';
      const caption =
        target instanceof Element
          ? target.closest('figcaption')?.querySelector('span')?.textContent
          : '';
      const hit = current.current?.native === event.nativeEvent ? current.current : null;
      current.current = null;
      const text = excerpt || hit?.text || caption || title;
      const selection = excerpt ? { excerpt } : (hit?.selection ?? { excerpt: text });
      setSnapshot({ text, selection, state: context.read() });
    },
    [context, title]
  );

  return (
    <Context.Provider value={context}>
      <ContextMenu
        onOpenChange={(open) => {
          if (!open) setSnapshot(null);
        }}
      >
        <ContextMenuTrigger
          asChild
          disabled={passed}
          onContextMenuCapture={pass}
          onContextMenu={passed ? undefined : capture}
          onPointerDown={(event) => {
            if (longPressPointer(event)) capture(event);
          }}
        >
          <div className="br-a2ui-inspect">
            <div onPointerDown={keepNativeEditor} onContextMenuCapture={keepNativeEditor}>
              {children}
            </div>
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent onCloseAutoFocus={(event) => event.preventDefault()}>
          {onAsk && (
            <ContextMenuItem
              action="ask"
              disabled={!snapshot?.text}
              onSelect={() => snapshot && onAsk(snapshot.text, snapshot.selection, snapshot.state)}
            >
              Ask about it
            </ContextMenuItem>
          )}
          <ContextMenuItem
            action="copy"
            disabled={!snapshot?.text}
            onSelect={() => {
              if (snapshot?.text) void copy(snapshot.text);
            }}
          >
            Copy
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    </Context.Provider>
  );
}
