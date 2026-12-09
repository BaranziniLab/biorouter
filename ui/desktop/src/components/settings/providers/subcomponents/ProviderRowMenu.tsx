import { useState } from 'react';
import { MoreHorizontal } from '../../../icons/app-icons';
import { Button } from '../../../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../../../ui/dropdown-menu';
import { RowActionMenuItems, type RowActionItem } from '../../../ui/row-actions';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../../ui/Tooltip';
import { useSurfaceTriggerHint } from '../../../ui/surfaceTriggerHint';

/**
 * A provider row's `⋯` menu: Add another account, Rename and Remove account (the Models page and
 * Settings only). It sits in the row's action cell beside Configure, so it is revealed the same
 * way, on hover or focus, and stays in the tab order.
 *
 * ⚠ A press on the button or in the menu must not reach the row: a click on a row opens its
 * Configure dialog, and the menu's items (a portal) still bubble their React events through the
 * row. So the wrapper stops both, as the Models page's chip slot does.
 */
export function ProviderRowMenu({
  items,
  label,
  slug,
}: {
  items: ReadonlyArray<RowActionItem>;
  /** The button's name and tooltip: "More actions for Claude Code (Lab)". */
  label: string;
  slug: string;
}) {
  const [open, setOpen] = useState(false);
  // The tooltip names the `⋯` on a hover and never comes back over its open menu (H2).
  const hint = useSurfaceTriggerHint(open);
  return (
    <span
      className="inline-flex"
      data-row-no-toggle
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <DropdownMenu open={open} onOpenChange={setOpen}>
        <Tooltip {...hint.tooltip}>
          <TooltipTrigger asChild {...hint.trigger}>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                shape="round"
                size="sm"
                aria-label={label}
                data-testid={`provider-row-menu-${slug}`}
                data-row-action=""
                className="br-surface-trigger"
              >
                <MoreHorizontal aria-hidden />
              </Button>
            </DropdownMenuTrigger>
          </TooltipTrigger>
          <TooltipContent>{label}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent align="end">
          <RowActionMenuItems items={items} />
        </DropdownMenuContent>
      </DropdownMenu>
    </span>
  );
}
