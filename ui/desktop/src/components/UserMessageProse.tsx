import { useRef, type ReactNode, type RefObject } from 'react';
import type { Message } from '../api';
import { apiKeyShapeIn } from '../utils/apiKeyShape';
import type { QuoteSource } from '../utils/quotedText';
import { QuotedTextSelection, textSelectedInside, useTextSelection } from './QuotedTextSelection';

export type UserQuoteTarget = Pick<QuoteSource, 'sessionId' | 'scope'>;

export function visibleUserText(message: Message) {
  return message.content
    .map((part) => {
      if (part.type !== 'text') return '';
      const audience = part.annotations?.audience;
      return audience == null || (Array.isArray(audience) && audience.includes('user'))
        ? part.text
        : '';
    })
    .join('')
    .replace(/<info-msg>[\s\S]*?<\/info-msg>(\s*\\?")?/gi, '');
}

function selectedProse(root: HTMLElement | null) {
  const text = textSelectedInside(root);
  if (!root || !text || root.closest('[hidden],[inert],[data-active-group="false"]')) return '';
  const selection = root.ownerDocument.getSelection();
  if (selection?.rangeCount !== 1) return '';
  const range = selection.getRangeAt(0);
  // Chips carry their own labels, references and sometimes another author's
  // quotation. A range spanning one is not a continuous excerpt of user prose.
  for (const element of root.querySelectorAll(
    '[data-ref-kind],[data-command],.br-quote-chip,.sr-only,[aria-hidden="true"],button'
  )) {
    if (range.intersectsNode(element)) return '';
  }
  if (root.hasAttribute('data-clamped')) {
    // The clamp intentionally leaves the full message in the DOM for Find
    // and whole-message Copy. A range can extend below the visible preview.
    const bubble = root.parentElement?.getBoundingClientRect();
    const bounds = range.getBoundingClientRect?.();
    if (!bubble || !bounds?.height || bounds.top < bubble.top || bounds.bottom > bubble.bottom)
      return '';
  }
  const prose = root.textContent ?? '';
  if (apiKeyShapeIn(prose) || /<\/?(?:info-msg|tool-output|private|system)\b/i.test(prose))
    return '';
  return text;
}

export function UserMessageProse({
  message,
  text,
  target,
  contentRef,
  clamped = false,
  className,
  children,
}: {
  message: Message;
  text: string;
  target?: UserQuoteTarget;
  contentRef?: RefObject<HTMLDivElement | null>;
  clamped?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const localRef = useRef<HTMLDivElement>(null);
  const ref = contentRef ?? localRef;
  const { sessionId = '', scope } = target ?? {};
  const sourceKey = JSON.stringify([sessionId, scope, message.id, message.created, clamped]) + text;
  const selection = useTextSelection(ref, sourceKey, selectedProse);
  const prose = (
    <div ref={ref} data-clamped={clamped || undefined} className={className}>
      {children}
    </div>
  );
  if (
    message.role !== 'user' ||
    !message.metadata?.userVisible ||
    message.metadata.provenance ||
    message.metadata.decisionId ||
    message.metadata.decisionSummary ||
    !message.content.every(({ type }) => type === 'text' || type === 'image')
  )
    return prose;
  return (
    <QuotedTextSelection
      source={{
        sessionId,
        scope,
        title: 'Your message',
        locator: message.id ? `conversation:${sessionId}/message:${message.id}` : undefined,
      }}
      sourceKey={sourceKey}
      selection={selection}
      readOnly={!target}
    >
      {prose}
    </QuotedTextSelection>
  );
}
