import {
  forwardRef,
  useCallback,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type MouseEvent,
  type ReactElement,
  type Ref,
} from 'react';
import { flushSync } from 'react-dom';
import {
  answersClick,
  readConversationSelection,
  selectionReachesOutside,
  type ConversationSelection,
} from '../utils/conversationSelection';
import { readPointed } from '../utils/pointedText';
import type { QuoteSource } from '../utils/quotedText';
import { BIOROUTER_DICTIONARY_LABEL } from './dictionary/contextMenu';
import { offerTerm } from './dictionary/termDoor';
import { askAboutPointed, copyPointed, pictureAt, type PointedPicture } from './pointedPicture';
import { attachSelectedText, copySelection } from './QuotedTextSelection';
import { selectionSort } from './tableSortSelection';
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from './ui/context-menu';
import { ScrollArea, type ScrollAreaHandle } from './ui/scroll-area';
import { useContextMenuKey } from './useContextMenuKey';

export type TranscriptQuoteTarget = Pick<QuoteSource, 'sessionId' | 'scope'>;

type Words = {
  selection: ConversationSelection;
  source: QuoteSource;
  sort?: string;
  /** Adds the selection to the dictionary, where it can be a term. */
  addTerm: (() => void) | null;
  origin: HTMLElement;
};

type Snapshot = {
  /** What the click was on: words, or a picture. */
  on: Words | PointedPicture;
  /** The chat it was in. */
  target: TranscriptQuoteTarget | undefined;
  open: boolean;
};

/**
 * What a quotation is taken from: the one message, or the one tool call, that
 * holds all of it, and otherwise the conversation. The rows say what they are
 * (`data-quote-title`, `data-message-id`).
 */
function quoteSource(target: TranscriptQuoteTarget, title: string, range: Range): QuoteSource {
  const holder = range.commonAncestorContainer;
  const element = holder instanceof Element ? holder : holder.parentElement;
  const messageId = element?.closest<HTMLElement>('[data-message-id]')?.dataset.messageId;
  return {
    ...target,
    title: element?.closest<HTMLElement>('[data-quote-title]')?.dataset.quoteTitle ?? title,
    locator: `conversation:${target.sessionId}` + (messageId ? `/message:${messageId}` : ''),
  };
}

const hasSelection = (root: HTMLElement) => readConversationSelection(root) !== null;

/**
 * The right-click menu of a conversation: part of a message, several messages, a
 * tool's output, a thought or a notice. One menu on the scroll box, so no row can
 * be left with the system's.
 *
 * It opens on what is selected, and with nothing selected on what is under the
 * pointer, which it selects first: the word, the whole of a link or a button, a
 * table's cell, a picture. The system's menu never opens here. Empty space opens
 * nothing. Only a field being edited keeps the system's, for its spelling, and a
 * figure has a menu of its own.
 *
 * A selection that can be a dictionary term can be added to the dictionary too, as
 * the system's menu offers it elsewhere. Without `target` (a saved or shared
 * transcript) there is no Ask.
 */
export function TranscriptSelectionMenu({
  target,
  title = 'Conversation',
  children,
}: {
  target?: TranscriptQuoteTarget;
  title?: string;
  children: ReactElement;
}) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const reasonId = useId();
  const box = useRef<HTMLElement | null>(null);
  // A scroll area's ref is a handle, not the box it draws.
  const setBox = useCallback((child: HTMLElement | ScrollAreaHandle | null) => {
    box.current = child && 'viewportRef' in child ? child.viewportRef.current : child;
  }, []);
  const giveBackFocus = useContextMenuKey(box, hasSelection);

  const pointed = (event: MouseEvent<HTMLElement>): Snapshot['on'] | null => {
    const { currentTarget: origin, target: hit, clientX: x, clientY: y } = event;
    if (!answersClick(origin, hit)) return null;
    const figure = hit.closest<HTMLElement>('.br-a2ui-inspect, [data-artifact-frame]');
    if (figure && !selectionReachesOutside(figure, hit)) return null;
    const picture = pictureAt(hit);
    if (picture) return picture;
    const selection = readPointed(origin, hit, { x, y }, () => readConversationSelection(origin));
    return (
      selection && {
        selection,
        source: quoteSource(target ?? { sessionId: '' }, title, selection.range),
        sort: selectionSort(origin, selection.range),
        addTerm: offerTerm({ selectionText: selection.copy, x, y }),
        origin,
      }
    );
  };

  // Read in the capture phase and rendered at once, so the trigger already knows
  // whether there is anything to open for when the same event reaches it.
  const read = (event: MouseEvent<HTMLElement>) => {
    const on = pointed(event);
    if (on || snapshot) flushSync(() => setSnapshot(on && { on, target, open: true }));
  };

  const on = snapshot?.on;
  const words = on && 'selection' in on ? on : null;
  const ask = words?.selection.ask;
  const reason = ask && 'unavailable' in ask ? ask.unavailable : null;
  // Another chat took this box while the menu was open: its composer is not the
  // one these words were picked for.
  const current =
    !!snapshot &&
    snapshot.target?.sessionId === target?.sessionId &&
    snapshot.target?.scope === target?.scope;
  return (
    <ContextMenu
      onOpenChange={(open) => {
        // Closing disarms the trigger and keeps the words for the menu's fade.
        if (!open) setSnapshot((shown) => shown && { ...shown, open: false });
      }}
    >
      <ContextMenuTrigger
        asChild
        ref={setBox as Ref<HTMLSpanElement>}
        disabled={!snapshot?.open}
        onContextMenuCapture={read}
        onContextMenu={(event) => {
          // Nothing to open for, and still not the system's to answer.
          if (!snapshot?.open && answersClick(event.currentTarget, event.target))
            event.preventDefault();
        }}
      >
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent
        aria-describedby={target && reason ? reasonId : undefined}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          giveBackFocus();
        }}
      >
        {target && (
          <>
            {reason && (
              <p id={reasonId} className="max-w-72 px-3 py-2 text-supporting text-text-muted">
                {reason}
              </p>
            )}
            <ContextMenuItem
              action="ask"
              disabled={!current || !!reason}
              onSelect={() => {
                if (on && 'image' in on) void askAboutPointed(on, target.sessionId, true);
                else if (words && ask && 'text' in ask)
                  attachSelectedText(
                    words.source,
                    { text: ask.text, sort: words.sort },
                    words.origin
                  );
              }}
            >
              Ask about it
            </ContextMenuItem>
          </>
        )}
        <ContextMenuItem
          action="copy"
          onSelect={() => {
            if (on) void ('image' in on ? copyPointed(on) : copySelection(on.selection.copy));
          }}
        >
          Copy
        </ContextMenuItem>
        {words?.addTerm && (
          <ContextMenuItem action="add-to-dictionary" onSelect={words.addTerm}>
            {BIOROUTER_DICTIONARY_LABEL}
          </ContextMenuItem>
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}

/** A conversation's scroll box: a scroll area with the menu for what is selected in it. */
export const TranscriptScrollArea = forwardRef<
  ScrollAreaHandle,
  ComponentProps<typeof ScrollArea> & { quoteTarget?: TranscriptQuoteTarget }
>(({ quoteTarget, ...props }, ref) => (
  <TranscriptSelectionMenu target={quoteTarget}>
    <ScrollArea ref={ref} {...props} />
  </TranscriptSelectionMenu>
));
TranscriptScrollArea.displayName = 'TranscriptScrollArea';

/** The same menu on a plain box beside the conversation: the Chat summary's body. */
export const QuotableBox = forwardRef<
  HTMLDivElement,
  ComponentProps<'div'> & { quoteTarget?: TranscriptQuoteTarget; quoteTitle: string }
>(({ quoteTarget, quoteTitle, ...props }, ref) => (
  <TranscriptSelectionMenu target={quoteTarget} title={quoteTitle}>
    <div ref={ref} {...props} />
  </TranscriptSelectionMenu>
));
QuotableBox.displayName = 'QuotableBox';
