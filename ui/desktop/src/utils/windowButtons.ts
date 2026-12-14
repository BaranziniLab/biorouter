import type { BrowserWindow } from 'electron';
import { SIDEBAR_RAIL_MIN_WIDTH } from '../components/Layout/yieldLadder';

export function windowButtonPosition(width: number) {
  return { x: 16, y: width < SIDEBAR_RAIL_MIN_WIDTH ? 16 : 26 };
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
