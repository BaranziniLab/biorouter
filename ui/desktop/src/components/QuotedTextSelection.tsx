import {
  previewSelectionReport,
  previewMenuPoint,
  previewZoom,
  type PreviewSelection,
  hasSelectedText,
} from '../utils/previewTextSelection';
import {
  useEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type RefObject,
  type ReactElement,
} from 'react';
import { flushSync } from 'react-dom';
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuLabel,
  ContextMenuSeparator,
  ContextMenuItem,
} from './ui/context-menu';
import { answersClick, highlightedText, withoutEdgeBreaks } from '../utils/conversationSelection';
import { readPointed } from '../utils/pointedText';
import { sendQuotedText, type QuoteSource } from '../utils/quotedText';
import { toastError } from '../toasts';
import { pdfPageLocator } from './artifacts/pdfLocator';
import { askAboutPointed, copyPointed, pictureAt, type PointedPicture } from './pointedPicture';
import { selectionSort, sourceWithSort } from './tableSortSelection';
import { useContextMenuKey } from './useContextMenuKey';

/**
 * `page`: the PDF page the text is on, as it ends a quote's locator (", page 3").
 * `inFrame`: the words are selected in a page's own frame, which says so in a message.
 */
export type SelectionSnapshot = PreviewSelection & {
  sort?: string;
  page?: string;
  inFrame?: boolean;
};

/**
 * The selected text, when all of it is inside `root`. A selection may end past
 * `root` as long as it picks up no text there: a triple click on the last line
 * of a preview ends at the start of whatever follows it on the page.
 */
export function textSelectedInside(root: HTMLElement | null, target?: Node): string {
  const selection = root?.ownerDocument.getSelection();
  if (!root || !selection || selection.isCollapsed) return '';
  const protectedContent = root.querySelectorAll(
    'input,textarea,select,[contenteditable="true"],[inert],[hidden],[data-preview-layer="outgoing"]'
  );
  let reachesOut = false;
  for (let i = 0; i < selection.rangeCount; i++) {
    const range = selection.getRangeAt(i);
    if (!range.intersectsNode(root) || (target && !range.intersectsNode(target))) return '';
    if (Array.from(protectedContent).some((node) => range.intersectsNode(node))) return '';
    if (root.contains(range.commonAncestorContainer)) continue;
    if (highlightedText(range).some(({ node }) => !root.contains(node))) return '';
    reachesOut = true;
  }
  return reachesOut ? withoutEdgeBreaks(selection.toString()) : selection.toString();
}

/** The selection as it is now, with what a quote says of the place it was taken from. */
function readSelection(
  root: HTMLElement | null,
  readProse: (root: HTMLElement | null) => string = textSelectedInside
) {
  const text = readProse(root);
  const sort = text ? selectionSort(root) : undefined;
  const page = (text && pdfPageLocator(root)) || undefined;
  return { text, sort, page };
}

const hasSelectionInside = (root: HTMLElement) => !!textSelectedInside(root).trim();

export function useTextSelection(
  root: RefObject<HTMLElement | null>,
  sourceKey: string,
  readProse?: (root: HTMLElement | null) => string
): SelectionSnapshot {
  const [selection, setSelection] = useState<SelectionSnapshot & { key: string }>({
    key: sourceKey,
    text: '',
  });
  useEffect(() => {
    const ownerDocument = root.current?.ownerDocument ?? document;
    const update = () => {
      const { text, sort, page } = readSelection(root.current, readProse);
      setSelection((previous) =>
        previous.key === sourceKey &&
        previous.text === text &&
        previous.sort === sort &&
        previous.page === page
          ? previous
          : { key: sourceKey, text, sort, page }
      );
    };
    const receive = (event: MessageEvent) => {
      if (!root.current) return;
      const report = previewSelectionReport(root.current, event);
      if (!report) return;
      const updateSelection = () => setSelection({ key: sourceKey, ...report, inFrame: true });
      // Chromium can clear the iframe selection in the same render batch.
      // Let the menu capture the verified point before processing that reset.
      if (report.menu) flushSync(updateSelection);
      else updateSelection();
    };
    setSelection((previous) =>
      previous.key === sourceKey ? previous : { key: sourceKey, text: '' }
    );
    ownerDocument.addEventListener('selectionchange', update);
    if (!readProse) ownerDocument.defaultView?.addEventListener('message', receive);
    return () => {
      ownerDocument.removeEventListener('selectionchange', update);
      if (!readProse) ownerDocument.defaultView?.removeEventListener('message', receive);
    };
  }, [root, sourceKey, readProse]);
  return selection.key === sourceKey ? selection : { text: '' };
}

function selectionContext({ preview, menu, sort }: SelectionSnapshot, origin?: HTMLElement) {
  if (!preview) return sort;
  const zoom = origin && previewZoom(origin, preview, !!menu);
  return zoom ? `Zoom ${zoom}%` : null;
}

/**
 * The page joins the locator here, at send time: an open menu compares its
 * source with the one on screen, and the page belongs to the selection.
 */
function sourceWithPage(source: QuoteSource, page?: string): QuoteSource {
  return page && source.locator ? { ...source, locator: source.locator + page } : source;
}

export function attachSelectedText(
  source: QuoteSource,
  selection: SelectionSnapshot,
  origin?: HTMLElement
): boolean {
  try {
    const context = selectionContext(selection, origin);
    if ((origin && !origin.isConnected) || context === null)
      throw new Error('Select text in the current chat.');
    const { text, page } = selection;
    if (typeof text !== 'string') throw new Error(text.error);
    sendQuotedText({ source: sourceWithSort(sourceWithPage(source, page), context), text }, origin);
    return true;
  } catch (error) {
    toastError({
      title: 'Could not attach selected text',
      msg: error instanceof Error ? error.message : 'Please select the text again.',
    });
    return false;
  }
}

export async function copySelection(text: string) {
  try {
    if (window.electron?.copySelectedText) await window.electron.copySelectedText(text);
    else await navigator.clipboard.writeText(text);
  } catch {
    toastError({ title: 'Could not copy text', msg: 'Please try copying again.' });
  }
}

/**
 * The right-click menu of a preview. With nothing selected it opens on what is under the
 * pointer, as a conversation's does (`TranscriptSelectionMenu`): the word is selected first, a
 * picture is taken whole, and empty space opens nothing, not the system's menu either.
 */
export function QuotedTextSelection({
  source,
  selection,
  children,
  sourceKey,
  readOnly = false,
  onAsk,
}: {
  source: QuoteSource;
  selection: SelectionSnapshot;
  children: ReactElement;
  sourceKey?: string;
  readOnly?: boolean;
  /** A portalled file picker must route through its originating composer. */
  onAsk?: (selection: SelectionSnapshot) => void;
}) {
  const trigger = useRef<HTMLSpanElement>(null);
  const [snapshot, setSnapshot] = useState<{
    source: QuoteSource;
    selection: SelectionSnapshot;
    picture?: PointedPicture;
    origin: HTMLElement;
    sourceKey?: string;
  } | null>(null);
  // What the right click of the moment is on. `selection` follows the page a moment later, and is
  // all there is to know of words selected in a page's frame.
  const [pointed, setPointed] = useState<(SelectionSnapshot & { picture?: PointedPicture }) | null>(
    null
  );
  const inFrame = !!selection.inFrame && hasSelectedText(selection.text);
  const opens = inFrame || !!pointed;
  const giveBackFocus = useContextMenuKey(trigger, hasSelectionInside);
  const point = (event: ReactMouseEvent<HTMLElement>) => {
    const { currentTarget: root, target: hit, clientX: x, clientY: y } = event;
    let next: typeof pointed = null;
    if (!inFrame && answersClick(root, hit)) {
      const picture = pictureAt(hit);
      next = picture
        ? { text: '', picture }
        : readPointed(root, hit, { x, y }, () => {
            const now = readSelection(root);
            return hasSelectedText(now.text) ? now : null;
          });
    }
    if (next || pointed) flushSync(() => setPointed(next));
  };
  const lastMenu = useRef<SelectionSnapshot['menu']>(undefined);
  const lastOpened = useRef(-Infinity);
  useEffect(() => {
    const { preview, menu } = selection;
    const root = trigger.current;
    if (!menu || lastMenu.current === menu) return;
    lastMenu.current = menu;
    // A message can only display the same host menu as a native right-click.
    // Never replace an open menu's frozen selection or replay a request on close.
    if (!root || !preview || snapshot || performance.now() - lastOpened.current < 500) return;
    const point = previewMenuPoint(root, preview, menu);
    if (!point) return;
    lastOpened.current = performance.now();
    root.dispatchEvent(
      new MouseEvent('contextmenu', {
        ...point,
        bubbles: true,
        cancelable: true,
        button: 2,
      })
    );
  }, [selection, snapshot]);
  const current =
    snapshot &&
    selectionContext(snapshot.selection, snapshot.origin) !== null &&
    snapshot.sourceKey === sourceKey &&
    snapshot.source.sessionId === source.sessionId &&
    snapshot.source.scope === source.scope &&
    snapshot.source.locator === source.locator &&
    snapshot.source.revision === source.revision &&
    snapshot.source.title === source.title
      ? snapshot
      : null;
  return (
    <ContextMenu
      onOpenChange={(open) => {
        const origin = trigger.current;
        setSnapshot(
          open && origin
            ? {
                source: { ...source },
                selection: pointed ?? selection,
                picture: pointed?.picture,
                origin,
                sourceKey,
              }
            : null
        );
        if (!open) setPointed(null);
      }}
    >
      <ContextMenuTrigger
        asChild
        ref={trigger}
        disabled={!opens}
        onContextMenuCapture={point}
        onContextMenu={(event) => {
          if (!opens && answersClick(event.currentTarget, event.target)) event.preventDefault();
        }}
      >
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          giveBackFocus();
        }}
      >
        {snapshot?.selection.preview && typeof snapshot.selection.text === 'string' && (
          <>
            <ContextMenuLabel>From preview</ContextMenuLabel>
            <blockquote
              dir="auto"
              className="mx-1 max-h-28 overflow-y-auto overscroll-contain rounded-element bg-background-well px-2 py-1.5 font-mono text-code text-text-default whitespace-pre-wrap [overflow-wrap:anywhere] [unicode-bidi:plaintext]"
            >
              {snapshot.selection.text}
            </blockquote>
            <ContextMenuSeparator />
          </>
        )}
        {!readOnly && (source.sessionId || (source.scope && !snapshot?.picture)) && (
          <ContextMenuItem
            action="ask"
            disabled={!current}
            onSelect={() => {
              if (!current || selectionContext(current.selection, current.origin) === null) return;
              if (current.picture) {
                void askAboutPointed(current.picture, source.sessionId);
              } else if (onAsk) {
                const { text, sort, page } = current.selection;
                onAsk({ text, sort, page });
              } else {
                attachSelectedText(current.source, current.selection, current.origin);
              }
            }}
          >
            Ask about it
          </ContextMenuItem>
        )}
        <ContextMenuItem
          action="copy"
          disabled={!current || typeof current.selection.text !== 'string'}
          onSelect={() => {
            if (current?.picture) void copyPointed(current.picture);
            else if (
              current &&
              selectionContext(current.selection, current.origin) !== null &&
              typeof current.selection.text === 'string'
            )
              void copySelection(current.selection.text);
          }}
        >
          Copy
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
