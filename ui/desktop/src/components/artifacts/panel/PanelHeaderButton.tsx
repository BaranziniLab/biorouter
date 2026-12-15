import { shortcutAria, shortcutText } from '../../../shortcuts/format';
import { shortcutSurface, shortcutSystem } from '../../../shortcuts/platform';
import { shortcut } from '../../../shortcuts/registry';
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
  const command = shortcut('panel.toggle');
  const system = shortcutSystem();
  const surface = shortcutSurface();
  const hint = shortcutText(command, system, surface);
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
          aria-keyshortcuts={shortcutAria(command, system, surface)}
          data-testid="panel-header-button"
          onClick={onToggle}
        >
          <PanelRight />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{hint ? `${label} (${hint})` : label}</TooltipContent>
    </Tooltip>
  );
}
