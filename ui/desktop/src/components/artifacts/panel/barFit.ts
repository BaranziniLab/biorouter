/**
 * Which of the bar's parts fit in it (panel.md 8.3), from its measured width. Pure.
 *
 * The location keeps 150px. What does not fit goes into `⋯`, always in one order: the area button,
 * then the view switch, then Copy. `⋯` and Update never fold.
 *
 * The sizes are the Small text size's. A larger one draws the buttons a little wider (30px at
 * Standard, 32px at Large) and the location gives way for it, so that what a 360px panel holds is
 * the same at every text size: its place is 152, 137 and 120px wide there.
 */

export const BAR_BUTTON = 28;
/** Between two controls of a group. */
export const BAR_GAP = 2;
/** Between two groups, and at the bar's ends. */
export const BAR_GROUP_GAP = 8;
export const LOCATION_MIN = 150;

export interface BarParts {
  area: boolean;
  view: boolean;
  copy: boolean;
}

export function panelBarFit({
  width,
  leftButtons,
  switchWidth,
  hasCopy,
  hasArea,
  updateWidth = 0,
}: {
  width: number;
  leftButtons: number;
  /** 0 without a view switch. */
  switchWidth: number;
  hasCopy: boolean;
  hasArea: boolean;
  /** 0 while no update waits. */
  updateWidth?: number;
}): BarParts {
  const left =
    leftButtons > 0 ? leftButtons * BAR_BUTTON + (leftButtons - 1) * BAR_GAP + BAR_GROUP_GAP : 0;
  const always = BAR_GROUP_GAP + left + LOCATION_MIN + BAR_GROUP_GAP + BAR_BUTTON + BAR_GROUP_GAP;
  const cost = (part: number) => (part > 0 ? part + BAR_GAP : 0);
  const costs = {
    area: hasArea ? cost(BAR_BUTTON) : 0,
    view: cost(switchWidth),
    copy: hasCopy ? cost(BAR_BUTTON) : 0,
  };
  const parts: BarParts = { area: hasArea, view: switchWidth > 0, copy: hasCopy };
  let needed = always + cost(updateWidth) + costs.area + costs.view + costs.copy;
  for (const part of ['area', 'view', 'copy'] as const) {
    if (needed <= width) break;
    needed -= costs[part];
    parts[part] = false;
  }
  return parts;
}
