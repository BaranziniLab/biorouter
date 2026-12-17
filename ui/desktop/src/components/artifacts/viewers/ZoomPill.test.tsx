import { render, screen } from '@testing-library/react';
import { createRef } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type { FrameZoom } from './useFrameZoom';
import { ZoomPill } from './ZoomPill';

const zoomAt = (percent: number): FrameZoom => ({
  percent,
  zoomIn: vi.fn(),
  zoomOut: vi.fn(),
  reset: vi.fn(),
  isSmallest: false,
  isLargest: false,
  resetLabel: 'Actual size',
  actions: [],
});

describe('ZoomPill', () => {
  // The percentage changes in place, so it takes the digits-only face (`.br-digits`,
  // styles/figures.css): 125% and 150% are one width and the pill does not jump.
  it('sets the zoom percentage in the digits-only face', () => {
    render(<ZoomPill zoom={zoomAt(125)} viewportRef={createRef()} />);
    expect(screen.getByText('125%')).toHaveClass('br-digits');
  });
});
