import { useLayoutEffect, useRef, useState, type ComponentPropsWithoutRef } from 'react';
import { ContextMenuTrigger } from '../ui/context-menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import type { ChatKindSource } from '../chats/chatKind';
import { useChatKindHint } from '../chats/useChatKindHint';
import type { SessionClassification } from '../../api';

interface ChatTabButtonProps extends ComponentPropsWithoutRef<'button'> {
  tooltip: string;
  label: string;
  /** The chat's kind and tier, exactly as its glyph was given them. */
  session: ChatKindSource;
  tier: SessionClassification | undefined;
}

/** Only the hovered or focused tab needs a text measurement. Reserve the close slot
 * even while it is fading in. A subagent's task is useful even if its role fits, and
 * so are the words behind a glyph that marks a kind or a private chat. */
export function ChatTabButton({
  tooltip,
  label,
  session,
  tier,
  children,
  ...props
}: ChatTabButtonProps) {
  const kindHint = useChatKindHint(session, tier);
  const ref = useRef<HTMLSpanElement>(null);
  const [requested, setRequested] = useState(false);
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const span = ref.current;
    if (!requested || !span || tooltip !== label) return;
    const measure = () => {
      const range = document.createRange();
      range.selectNodeContents(span);
      const width = range.getBoundingClientRect?.().width ?? span.scrollWidth;
      setClipped(width > span.getBoundingClientRect().width - 22 + 0.5);
    };
    measure();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    observer?.observe(span);
    document.fonts?.addEventListener('loadingdone', measure);
    return () => {
      observer?.disconnect();
      document.fonts?.removeEventListener('loadingdone', measure);
    };
  }, [label, requested, tooltip]);

  const showsTitle = clipped || tooltip !== label;
  return (
    <Tooltip open={requested && (showsTitle || !!kindHint)} onOpenChange={setRequested}>
      <TooltipTrigger asChild>
        <ContextMenuTrigger asChild>
          <button
            type="button"
            role="tab"
            aria-description={tooltip !== label ? tooltip : undefined}
            {...props}
          >
            {children}
            <span ref={ref} className="br-tab__label">
              {label}
            </span>
          </button>
        </ContextMenuTrigger>
      </TooltipTrigger>
      <TooltipContent side="bottom">
        {showsTitle ? <span className="block">{tooltip}</span> : null}
        {kindHint ? <span className="block">{kindHint}</span> : null}
      </TooltipContent>
    </Tooltip>
  );
}
