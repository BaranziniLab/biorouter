import { useLayoutEffect, useRef, useState } from 'react';
import { SlidersHorizontal } from '../icons/app-icons';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';
import { lastInputWasKey } from '../ui/inputTrail';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { sidebarCopy } from './copy';
import {
  SIDEBAR_GROUP_BY_OPTIONS,
  SIDEBAR_SORT_BY_OPTIONS,
  type SidebarChatView,
} from './sidebarChatView';

interface SidebarViewMenuProps {
  view: SidebarChatView;
  onViewChange: (view: SidebarChatView) => void;
}

export default function SidebarViewMenu({ view, onViewChange }: SidebarViewMenuProps) {
  const { view: copy, chats } = sidebarCopy;
  const trigger = useRef<HTMLButtonElement>(null);
  const picked = useRef(false);
  const [open, setOpen] = useState(false);
  const [hint, setHint] = useState(false);
  const group = copy.groupByOptions[view.groupBy];
  const sort = copy.sortByOptions[view.sortBy];

  useLayoutEffect(() => {
    const button = trigger.current;
    const slot = button?.parentElement;
    if (!button || !slot) return;
    const measure = () => {
      button.removeAttribute('data-tight');
      button.removeAttribute('data-wrap');
      const label = button.querySelector('span')!;
      if (label.scrollWidth > label.clientWidth) button.dataset.tight = '';
      if (label.scrollWidth > label.clientWidth) button.dataset.wrap = '';
    };
    measure();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    observer?.observe(slot);
    document.fonts?.addEventListener('loadingdone', measure);
    return () => {
      observer?.disconnect();
      document.fonts?.removeEventListener('loadingdone', measure);
    };
  }, [group, sort]);

  const select = (next: SidebarChatView) => {
    picked.current = true;
    onViewChange(next);
  };

  return (
    <div className="br-sidebar-view-slot">
      <DropdownMenu
        open={open}
        onOpenChange={(next) => {
          setHint(false);
          setOpen(next);
        }}
      >
        <Tooltip
          open={hint && !open}
          onOpenChange={(show) =>
            setHint(show && !open && !trigger.current?.hasAttribute('data-pointer-focus'))
          }
        >
          <TooltipTrigger asChild>
            <DropdownMenuTrigger asChild>
              <button
                ref={trigger}
                type="button"
                className="br-sidebar-view no-drag"
                aria-label={`${chats.viewOptions}: ${copy.groupBy} ${group}, ${copy.sortBy} ${sort}`}
                data-testid="sidebar-view-options"
                onBlur={(event) => event.currentTarget.removeAttribute('data-pointer-focus')}
                onKeyDown={(event) => {
                  event.currentTarget.removeAttribute('data-pointer-focus');
                  if (event.key === 'ArrowUp') {
                    event.preventDefault();
                    setOpen(true);
                  }
                }}
              >
                <SlidersHorizontal aria-hidden />
                <span>
                  {group} · {sort}
                </span>
              </button>
            </DropdownMenuTrigger>
          </TooltipTrigger>
          <TooltipContent side="bottom">{chats.viewOptions}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent
          align="end"
          className="br-sidebar-view-menu"
          aria-label={chats.viewOptions}
          aria-labelledby={undefined}
          loop
          onFocus={(event) => {
            if (event.target !== event.currentTarget || !lastInputWasKey()) return;
            const checked = event.currentTarget.querySelector<HTMLElement>('[aria-checked="true"]');
            if (checked) {
              event.preventDefault();
              checked.focus({ preventScroll: true });
            }
          }}
          onCloseAutoFocus={(event) => {
            if (!picked.current) return;
            picked.current = false;
            event.preventDefault();
            const button = trigger.current;
            if (!button) return;
            button.toggleAttribute('data-pointer-focus', !lastInputWasKey());
            button.focus({ preventScroll: true });
          }}
        >
          <DropdownMenuLabel>{copy.groupBy}</DropdownMenuLabel>
          <DropdownMenuRadioGroup
            aria-label={copy.groupBy}
            data-testid="sidebar-view-group-by"
            value={view.groupBy}
          >
            {SIDEBAR_GROUP_BY_OPTIONS.map((option) => (
              <DropdownMenuRadioItem
                key={option}
                value={option}
                onSelect={() => select({ ...view, groupBy: option })}
              >
                {copy.groupByOptions[option]}
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
          <DropdownMenuSeparator />
          <DropdownMenuLabel>{copy.sortBy}</DropdownMenuLabel>
          <DropdownMenuRadioGroup
            aria-label={copy.sortBy}
            data-testid="sidebar-view-sort-by"
            value={view.sortBy}
          >
            {SIDEBAR_SORT_BY_OPTIONS.map((option) => (
              <DropdownMenuRadioItem
                key={option}
                value={option}
                onSelect={() => select({ ...view, sortBy: option })}
              >
                {copy.sortByOptions[option]}
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
