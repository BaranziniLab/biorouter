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

export function useTextSelection(root: RefObject<HTMLElement | null>, sourceKey: string) {
  const [selection, setSelection] = useState<{ key: string; text: SelectedText }>({
    key: sourceKey,
    text: '',
  });
  useEffect(() => {
    const ownerDocument = root.current?.ownerDocument ?? document;
    const update = () => {
      const text = textSelectedInside(root.current);
      setSelection((previous) =>
        previous.key === sourceKey && previous.text === text ? previous : { key: sourceKey, text }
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
    ownerDocument.defaultView?.addEventListener('message', receive);
    return () => {
      ownerDocument.removeEventListener('selectionchange', update);
      ownerDocument.defaultView?.removeEventListener('message', receive);
    };
  }, [root, sourceKey]);
  return selection.key === sourceKey ? selection.text : '';
}

export function attachSelectedText(source: QuoteSource, text: SelectedText, origin?: HTMLElement) {
  try {
    if (origin && !origin.isConnected) throw new Error('Select text in the current chat.');
    if (typeof text !== 'string') throw new Error(text.error);
    sendQuotedText({ source, text }, origin);
  } catch (error) {
    toastError({
      title: 'Could not attach selected text',
      msg: error instanceof Error ? error.message : 'Please select the text again.',
    });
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
}: {
  source: QuoteSource;
  selection: SelectedText;
  children: ReactElement;
  sourceKey?: string;
  readOnly?: boolean;
}) {
  const trigger = useRef<HTMLSpanElement>(null);
  const [snapshot, setSnapshot] = useState<{
    source: QuoteSource;
    text: SelectedText;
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
          open && origin ? { source: { ...source }, text: selection, origin, sourceKey } : null
        );
      }}
    >
      <ContextMenuTrigger asChild ref={trigger} disabled={!hasSelectedText(selection)}>
        {children}
      </ContextMenuTrigger>
      <ContextMenuContent onCloseAutoFocus={(event) => event.preventDefault()}>
        {!readOnly && (source.sessionId || source.scope) && (
          <ContextMenuItem
            disabled={!current}
            onSelect={() => {
              if (current) attachSelectedText(current.source, current.text, current.origin);
            }}
          >
            Ask about it
          </ContextMenuItem>
        )}
        <ContextMenuItem
          disabled={!current || typeof current.text !== 'string'}
          onSelect={() => {
            if (current && typeof current.text === 'string') void copySelection(current.text);
          }}
        >
          Copy
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
