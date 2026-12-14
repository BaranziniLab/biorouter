import { EventEmitter } from 'node:events';
import type { BrowserWindow } from 'electron';
import { expect, it, vi } from 'vitest';
import { followWindowButtons, windowButtonPosition } from './windowButtons';

it('aligns the native buttons with the rail or the narrow band at first paint', () => {
  expect(windowButtonPosition(814)).toEqual({ x: 16, y: 16 });
  expect(windowButtonPosition(815)).toEqual({ x: 16, y: 26 });
});

it('corrects restored bounds and moves native buttons only on a width crossing', () => {
  let width = 800;
  const win = Object.assign(new EventEmitter(), {
    getContentSize: () => [width, 700],
    setWindowButtonPosition: vi.fn(),
  });
  followWindowButtons(win as unknown as BrowserWindow, 1200);
  for (width of [721, 814, 815, 820, 1440, 800]) win.emit('resize');
  expect(win.setWindowButtonPosition.mock.calls).toEqual([
    [{ x: 16, y: 16 }],
    [{ x: 16, y: 26 }],
    [{ x: 16, y: 16 }],
  ]);
});
