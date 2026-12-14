import type { CSSProperties } from 'react';
import { isBrowserSurface } from '../../utils/surface';
import { SidebarTrigger, useSidebar } from '../ui/sidebar';

export { SIDEBAR_RAIL_MIN_WIDTH as SIDEBAR_COMPACT_TITLE_WIDTH } from './yieldLadder';

const TOGGLE_SIZE = 28;
const TOGGLE_GAP = 8;
export const TITLEBAR_CONTROL_RESERVE_PROPERTY = '--biorouter-titlebar-control-reserve';

// Provider setup has its own band, outside the rail and conversations layout.
export function getTitlebarControlInset(isMacOS: boolean): number {
  return isMacOS ? 100 : 16;
}

function toggleInset(isMacOS: boolean): number {
  return isMacOS ? 76 : 16;
}

export function getTitlebarControlReserve(isMacOS: boolean): number {
  return toggleInset(isMacOS) + TOGGLE_SIZE + TOGGLE_GAP;
}

export function getSessionTitlePadding(reserveTitlebarControls: boolean): string {
  return reserveTitlebarControls
    ? `var(${TITLEBAR_CONTROL_RESERVE_PROPERTY}, ${getTitlebarControlReserve(true)}px)`
    : '16px';
}

interface TitlebarControlsProps {
  hidden: boolean;
  isMacOS: boolean;
}

export function TitlebarControls({ hidden, isMacOS }: TitlebarControlsProps) {
  const { showRail, isMobile, open, openMobile } = useSidebar();
  if (hidden || showRail) return null;

  const expanded = isMobile ? openMobile : open;
  const desktop = !isBrowserSurface();
  const shortcut = !desktop ? '' : isMacOS ? ' ⌘B' : ' Ctrl+B';
  return (
    <div
      data-testid="titlebar-controls"
      className="no-drag pointer-events-auto absolute z-[190] isolate flex items-center"
      style={
        {
          top: 8,
          left: toggleInset(isMacOS),
          WebkitAppRegion: 'no-drag',
        } as CSSProperties
      }
      onPointerDown={(event) => event.stopPropagation()}
    >
      <SidebarTrigger
        data-testid="titlebar-sidebar-toggle"
        size="sm"
        shape="round"
        aria-label="Conversations"
        aria-controls="conversations-column"
        aria-keyshortcuts={desktop ? (isMacOS ? 'Meta+B' : 'Control+B') : undefined}
        aria-pressed={expanded}
        title={`${expanded ? 'Hide' : 'Show'} conversations${shortcut}`}
        style={{ width: TOGGLE_SIZE, height: TOGGLE_SIZE }}
        className="no-drag text-text-muted hover:!bg-background-fill-strong hover:text-text-default"
      />
    </div>
  );
}
