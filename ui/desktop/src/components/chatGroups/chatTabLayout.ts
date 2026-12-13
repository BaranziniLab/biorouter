import { TAB_MIN_WIDTH } from '../Layout/yieldLadder';

const TAB_GAP = 4;
export const TAB_START = 8;
const CONTROL = 28;
const MAX_WIDTH = 240;

/** Measure the stable row before reserving overflow so the menu can disappear again. */
export function chatTabLayout(width: number, count: number, hasNewChat: boolean) {
  const available = width - TAB_START - (hasNewChat ? 8 + CONTROL : 0);
  const minimum = count * TAB_MIN_WIDTH + (count - 1) * TAB_GAP;
  const overflow = count > 1 && minimum > available;
  const room = Math.max(1, available - (overflow ? CONTROL + (hasNewChat ? 4 : 8) : 0));
  const capacity = Math.floor((room + TAB_GAP) / (TAB_MIN_WIDTH + TAB_GAP));
  const visible = Math.max(1, Math.min(count, capacity));
  const tabWidth = Math.min(MAX_WIDTH, Math.floor((room + TAB_GAP) / visible) - TAB_GAP);
  return {
    overflow,
    tabWidth,
    pitch: tabWidth + TAB_GAP,
    stripWidth: count ? TAB_START + visible * (tabWidth + TAB_GAP) - TAB_GAP : TAB_START,
  };
}
