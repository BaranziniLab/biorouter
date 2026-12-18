import type { BrowserWindow } from 'electron';
import { SIDEBAR_RAIL_MIN_WIDTH } from '../components/Layout/yieldLadder';

// macOS 26 draws three 14px circles on a 23px pitch, 60px in all. From x 12 they are centered over
// the 64px rail (10..74) and, below its width, clear the conversations button at 76. Each y centers
// them on the 44px band they share: 10px down beside the rail, at the window's top without it.
export function windowButtonPosition(width: number) {
  return { x: 12, y: width < SIDEBAR_RAIL_MIN_WIDTH ? 15 : 25 };
}

// A restored or maximized window can have a different content width from its saved bounds.
export function followWindowButtons(win: BrowserWindow, initialWidth: number) {
  let position = windowButtonPosition(initialWidth);
  const sync = () => {
    const next = windowButtonPosition(win.getContentSize()[0]);
    if (next.y === position.y) return;
    position = next;
    win.setWindowButtonPosition(next);
  };
  win.on('resize', sync);
  sync();
}
