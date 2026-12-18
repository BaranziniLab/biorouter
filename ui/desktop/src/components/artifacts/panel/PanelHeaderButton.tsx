import { keyAria, withKeyHint } from '../../../shortcuts/hint';
import { cn } from '../../../utils';
import { PanelRight } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import { PREVIEW_COPY } from '../copy';

export interface PanelHeaderButtonProps {
  /** The chat's panel is open. */
  expanded: boolean;
  /** The id of the panel's `<aside>` while it is on screen, for `aria-controls`. */
  controls?: string;
  onToggle: () => void;
}

/**
 * The chat header's last button (panel.md 11): shows the side panel, with one empty tab when the
 * chat has none, or hides it. Hiding keeps every tab. Pressed while the panel is open, in the
 * summary button's look.
 */
export function PanelHeaderButton({ expanded, controls, onToggle }: PanelHeaderButtonProps) {
  const label = expanded ? PREVIEW_COPY.hidePanel : PREVIEW_COPY.showPanel;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          shape="round"
          className={cn(
            'no-drag relative text-text-muted hover:text-text-default',
            expanded && 'bg-background-fill-strong text-text-default'
          )}
          aria-label={label}
          aria-expanded={expanded}
          aria-controls={controls}
          aria-keyshortcuts={keyAria('panel.toggle')}
          data-testid="panel-header-button"
          onClick={onToggle}
        >
          <PanelRight />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{withKeyHint(label, 'panel.toggle')}</TooltipContent>
    </Tooltip>
  );
}
