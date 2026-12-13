import { useId, type ReactNode } from 'react';
import { MessageSquarePlus } from '../components/icons/app-icons';
import { Button } from '../components/ui/button';
import './a2ui.css';

interface FrameProps {
  title: string;
  caption?: string;
  children: ReactNode;
  compact?: boolean;
  onAsk?: () => void;
  onAskCaption?: () => void;
}

export function A2UIFrame({
  title,
  caption,
  children,
  compact = false,
  onAsk,
  onAskCaption,
}: FrameProps) {
  const titleId = useId();
  const captionId = useId();
  if (compact) {
    return (
      <div className="br-a2ui-compact" role="group" aria-label={title}>
        {children}
        {caption && <p className="br-a2ui-caption">{caption}</p>}
      </div>
    );
  }
  return (
    <figure
      className="br-a2ui-frame"
      aria-labelledby={titleId}
      aria-describedby={caption ? captionId : undefined}
    >
      <header className="br-a2ui-heading">
        <h3 id={titleId}>
          <bdi>{title}</bdi>
        </h3>
        {onAsk && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={onAsk}
            aria-label={'Ask about ' + title}
          >
            <MessageSquarePlus aria-hidden />
            Ask
          </Button>
        )}
      </header>
      {children}
      {caption && (
        <figcaption className="br-a2ui-caption">
          <span id={captionId} dir="auto">
            {caption}
          </span>
          {onAskCaption && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={onAskCaption}
              aria-label={'Ask about the caption for ' + title}
            >
              Ask about caption
            </Button>
          )}
        </figcaption>
      )}
    </figure>
  );
}
