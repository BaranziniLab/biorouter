import {
  previewSelectionReport,
  previewMenuPoint,
  previewZoom,
  type PreviewSelection,
  hasSelectedText,
} from '../utils/previewTextSelection';
import { useEffect, useRef, useState, type RefObject, type ReactElement } from 'react';
import { flushSync } from 'react-dom';
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuLabel,
  ContextMenuSeparator,
  ContextMenuItem,
} from './ui/context-menu';
import { highlightedText, withoutEdgeBreaks } from '../utils/conversationSelection';
import { sendQuotedText, type QuoteSource } from '../utils/quotedText';
import { toastError } from '../toasts';
import { pdfPageLocator } from './artifacts/pdfLocator';
import { selectionSort, sourceWithSort } from './tableSortSelection';

/** `page`: the PDF page the text is on, as it ends a quote's locator (", page 3"). */
export type SelectionSnapshot = PreviewSelection & { sort?: string; page?: string };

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
      const text = (readProse ?? textSelectedInside)(root.current);
      const sort = text ? selectionSort(root.current) : undefined;
      const page = (text && pdfPageLocator(root.current)) || undefined;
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
      const updateSelection = () => setSelection({ key: sourceKey, ...report });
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
    origin: HTMLElement;
    sourceKey?: string;
  } | null>(null);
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
          open && origin ? { source: { ...source }, selection, origin, sourceKey } : null
        );
      }}
    >
      <ContextMenuTrigger asChild ref={trigger} disabled={!hasSelectedText(selection.text)}>
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent onCloseAutoFocus={(event) => event.preventDefault()}>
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
        {!readOnly && (source.sessionId || source.scope) && (
          <ContextMenuItem
            action="ask"
            disabled={!current}
            onSelect={() => {
              if (!current || selectionContext(current.selection, current.origin) === null) return;
              if (onAsk) {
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
            if (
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
