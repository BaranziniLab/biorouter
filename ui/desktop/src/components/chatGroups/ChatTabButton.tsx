import { useLayoutEffect, useRef, useState, type ComponentPropsWithoutRef } from 'react';
import { ContextMenuTrigger } from '../ui/context-menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';

interface ChatTabButtonProps extends ComponentPropsWithoutRef<'button'> {
  tooltip: string;
  label: string;
}

/** Only the hovered or focused tab needs a text measurement. Reserve the close slot
 * even while it is fading in. A subagent's task is useful even if its role fits. */
export function ChatTabButton({ tooltip, label, children, ...props }: ChatTabButtonProps) {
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

  return (
    <Tooltip open={requested && (clipped || tooltip !== label)} onOpenChange={setRequested}>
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
      <TooltipContent side="bottom">{tooltip}</TooltipContent>
    </Tooltip>
  );
}
