import {
  previewSelectionFromMessage,
  hasSelectedText,
  type SelectedText,
} from '../utils/previewTextSelection';
import { useEffect, useRef, useState, type RefObject, type ReactElement } from 'react';
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuItem,
} from './ui/context-menu';
import { sendQuotedText, type QuoteSource } from '../utils/quotedText';
import { toastError } from '../toasts';
import { selectionSort, sourceWithSort } from './tableSortSelection';

export type SelectionSnapshot = { text: SelectedText; sort?: string };

export function textSelectedInside(root: HTMLElement | null): string {
  const selection = root?.ownerDocument.getSelection();
  if (
    !root ||
    !selection ||
    selection.isCollapsed ||
    !selection.anchorNode ||
    !selection.focusNode ||
    !root.contains(selection.anchorNode) ||
    !root.contains(selection.focusNode)
  )
    return '';
  const protectedContent = root.querySelectorAll(
    'input,textarea,select,[contenteditable="true"],[inert],[hidden],[data-preview-layer="outgoing"]'
  );
  for (let i = 0; i < selection.rangeCount; i++) {
    const range = selection.getRangeAt(i);
    if (!root.contains(range.commonAncestorContainer)) return '';
    if (Array.from(protectedContent).some((node) => range.intersectsNode(node))) return '';
  }
  return selection.toString();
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
      setSelection((previous) =>
        previous.key === sourceKey && previous.text === text && previous.sort === sort
          ? previous
          : { key: sourceKey, text, sort }
      );
    };
    const receive = (event: MessageEvent) => {
      if (!root.current) return;
      const text = previewSelectionFromMessage(root.current, event);
      if (text !== null) setSelection({ key: sourceKey, text });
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

export function attachSelectedText(
  source: QuoteSource,
  { text, sort }: SelectionSnapshot,
  origin?: HTMLElement
): boolean {
  try {
    if (origin && !origin.isConnected) throw new Error('Select text in the current chat.');
    if (typeof text !== 'string') throw new Error(text.error);
    sendQuotedText({ source: sourceWithSort(source, sort), text }, origin);
    return true;
  } catch (error) {
    toastError({
      title: 'Could not attach selected text',
      msg: error instanceof Error ? error.message : 'Please select the text again.',
    });
    return false;
  }
}

async function copySelection(text: string) {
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
  const current =
    snapshot &&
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
        {!readOnly && (source.sessionId || source.scope) && (
          <ContextMenuItem
            disabled={!current}
            onSelect={() => {
              if (!current) return;
              if (onAsk) {
                const { text, sort } = current.selection;
                onAsk({ text, sort });
              } else {
                attachSelectedText(current.source, current.selection, current.origin);
              }
            }}
          >
            Ask about it
          </ContextMenuItem>
        )}
        <ContextMenuItem
          disabled={!current || typeof current.selection.text !== 'string'}
          onSelect={() => {
            if (current && typeof current.selection.text === 'string')
              void copySelection(current.selection.text);
          }}
        >
          Copy
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
