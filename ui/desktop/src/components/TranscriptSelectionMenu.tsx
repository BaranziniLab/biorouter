import {
  forwardRef,
  useId,
  useState,
  type ComponentProps,
  type MouseEvent,
  type ReactElement,
} from 'react';
import { flushSync } from 'react-dom';
import {
  EDITABLE_FIELD,
  readConversationSelection,
  selectionReachesOutside,
  type ConversationSelection,
} from '../utils/conversationSelection';
import type { QuoteSource } from '../utils/quotedText';
import { BIOROUTER_DICTIONARY_LABEL } from './dictionary/contextMenu';
import { offerTerm } from './dictionary/termDoor';
import { attachSelectedText, copySelection } from './QuotedTextSelection';
import { selectionSort } from './tableSortSelection';
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from './ui/context-menu';
import { ScrollArea, type ScrollAreaHandle } from './ui/scroll-area';

export type TranscriptQuoteTarget = Pick<QuoteSource, 'sessionId' | 'scope'>;

type Snapshot = {
  selection: ConversationSelection;
  source: QuoteSource;
  sort?: string;
  /** Adds the selection to the dictionary, where it can be a term. */
  addTerm: (() => void) | null;
  origin: HTMLElement;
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

/**
 * The right-click menu for selected text anywhere in a conversation: part of a
 * message, several messages, a tool's output, a thought or a notice. One menu on
 * the scroll box, so no row can be left with the system's.
 *
 * A selection that can be a dictionary term can be added to the dictionary too, as
 * the system's menu offers it elsewhere. Without `target` (a saved or shared
 * transcript) there is no Ask. A right click with nothing selected, in a field
 * being edited, or in a figure that has a menu of its own is left alone.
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

  // Read in the capture phase and rendered at once, so the trigger already knows
  // whether there is anything to open for when the same event reaches it.
  const read = (event: MouseEvent<HTMLElement>) => {
    const origin = event.currentTarget;
    const hit = event.target;
    const figure =
      hit instanceof Element && hit.closest<HTMLElement>('.br-a2ui-inspect, [data-artifact-frame]');
    const selection =
      !(hit instanceof Element) ||
      !origin.contains(hit) ||
      hit.closest(EDITABLE_FIELD) ||
      (figure && !selectionReachesOutside(figure, hit))
        ? null
        : readConversationSelection(origin);
    const next = selection && {
      selection,
      source: quoteSource(target ?? { sessionId: '' }, title, selection.range),
      sort: selectionSort(origin, selection.range),
      addTerm: offerTerm({ selectionText: selection.copy, x: event.clientX, y: event.clientY }),
      origin,
      open: true,
    };
    if (next || snapshot) flushSync(() => setSnapshot(next));
  };

  const ask = snapshot?.selection.ask;
  const reason = ask && 'unavailable' in ask ? ask.unavailable : null;
  // Another chat took this box while the menu was open: its composer is not the
  // one these words were picked for.
  const current =
    !!snapshot &&
    snapshot.source.sessionId === target?.sessionId &&
    snapshot.source.scope === target?.scope;
  return (
    <ContextMenu
      onOpenChange={(open) => {
        // Closing disarms the trigger and keeps the words for the menu's fade.
        if (!open) setSnapshot((shown) => shown && { ...shown, open: false });
      }}
    >
      <ContextMenuTrigger asChild disabled={!snapshot?.open} onContextMenuCapture={read}>
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent
        aria-describedby={target && reason ? reasonId : undefined}
        onCloseAutoFocus={(event) => event.preventDefault()}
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
                if (!snapshot || !ask || !('text' in ask)) return;
                attachSelectedText(
                  snapshot.source,
                  { text: ask.text, sort: snapshot.sort },
                  snapshot.origin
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
            if (snapshot) void copySelection(snapshot.selection.copy);
          }}
        >
          Copy
        </ContextMenuItem>
        {snapshot?.addTerm && (
          <ContextMenuItem action="add-to-dictionary" onSelect={snapshot.addTerm}>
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
