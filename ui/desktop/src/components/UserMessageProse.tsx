import type { ReactNode, RefObject } from 'react';
import type { Message } from '../api';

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

/**
 * The words of a user message. The conversation's selection menu finds them by
 * `data-user-prose`, to hold back a message with a key in it, and by
 * `data-clamped`, to leave out what the collapsed bubble hides.
 */
export function UserMessageProse({
  contentRef,
  clamped = false,
  className,
  children,
}: {
  contentRef?: RefObject<HTMLDivElement | null>;
  clamped?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      ref={contentRef}
      data-user-prose=""
      data-clamped={clamped || undefined}
      className={className}
    >
      {children}
    </div>
  );
}
