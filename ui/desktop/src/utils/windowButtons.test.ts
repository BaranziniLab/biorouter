import { EventEmitter } from 'node:events';
import type { BrowserWindow } from 'electron';
import { expect, it, vi } from 'vitest';
import { followWindowButtons, windowButtonPosition } from './windowButtons';

it('centers the native buttons over the rail or on the narrow band at first paint', () => {
  expect(windowButtonPosition(814)).toEqual({ x: 12, y: 15 });
  expect(windowButtonPosition(815)).toEqual({ x: 12, y: 25 });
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
    [{ x: 12, y: 15 }],
    [{ x: 12, y: 25 }],
    [{ x: 12, y: 15 }],
  ]);
});
