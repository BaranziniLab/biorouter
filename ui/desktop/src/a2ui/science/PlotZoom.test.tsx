import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { FigurePlaceContext } from '../figurePlace';
import { useViewDetails } from '../viewInteraction';
import { PlotZoom, revealPlotPoint } from './PlotZoom';

vi.mock('../viewInteraction', () => ({ useViewDetails: vi.fn() }));

function mount() {
  const select = vi.fn();
  render(
    <FigurePlaceContext.Provider value="panel">
      <PlotZoom>
        <button type="button" onClick={select}>
          Point
        </button>
      </PlotZoom>
    </FigurePlaceContext.Provider>
  );
  const box = screen.getByRole('region', { name: 'Plot viewport' });
  const point = screen.getByRole('button', { name: 'Point' });
  const stage = point.parentElement!;
  // jsdom has no layout. Supply scroll extents that follow the stage's real size.
  Object.defineProperties(box, {
    clientWidth: { value: 400 },
    clientHeight: { value: 240 },
    offsetWidth: { value: 400 },
    offsetHeight: { value: 240 },
    scrollWidth: { get: () => 4 * parseFloat(stage.style.width) },
    scrollHeight: { get: () => 2.4 * parseFloat(stage.style.width) },
    setPointerCapture: { value: vi.fn() },
  });
  return { box, point, stage, select };
}

describe('plot zoom', () => {
  it('adds nothing in the conversation, where a plot is read where it stands', () => {
    const { container } = render(<PlotZoom>Plot</PlotZoom>);
    expect(container.innerHTML).toBe('Plot');
  });

  it('zooms around the visible center and shares the position with a question after native scroll and reset', () => {
    const { box, stage } = mount();
    expect(screen.getByRole('button', { name: 'Zoom out' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }));
    expect(stage.style.width).toBe('125%');
    expect(Number(stage.style.zoom)).toBe(1.25);
    expect(box.scrollLeft).toBe(50);
    expect(box.scrollTop).toBe(30);
    expect(useViewDetails).toHaveBeenLastCalledWith({ Zoom: '125%', Pan: '50% across, 50% down' });
    box.scrollLeft = 75;
    box.scrollTop = 0;
    fireEvent.scroll(box);
    expect(useViewDetails).toHaveBeenLastCalledWith({
      Zoom: '125%',
      Pan: '75% across, 0% down',
    });
    fireEvent.click(screen.getByRole('button', { name: 'Reset zoom' }));
    expect(box.scrollLeft).toBe(0);
    expect(box.scrollTop).toBe(0);
    expect(useViewDetails).toHaveBeenLastCalledWith({ Zoom: '100%' });
  });

  it('bounds viewport keyboard controls and leaves chart and cell navigation alone', () => {
    const { box, point } = mount();
    for (let i = 0; i < 10; i++) fireEvent.keyDown(box, { key: '+' });
    expect(screen.getByRole('button', { name: 'Zoom in' })).toBeDisabled();
    expect(screen.getByText('300%')).toBeVisible();
    const left = box.scrollLeft;
    fireEvent.keyDown(point, { key: 'ArrowRight' });
    expect(box.scrollLeft).toBe(left);
    fireEvent.keyDown(box, { key: 'ArrowRight' });
    expect(box.scrollLeft).toBe(left + 48);
    fireEvent.keyDown(box, { key: '-' });
    expect(screen.getByText('275%')).toBeVisible();
    fireEvent.keyDown(box, { key: '0' });
    expect(screen.getByText('100%')).toBeVisible();
  });

  it('pans by dragging without selecting a point, and preserves ordinary clicks', () => {
    const { box, point, select } = mount();
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }));
    fireEvent.pointerDown(point, { pointerId: 7, button: 0, clientX: 85, clientY: 60 });
    fireEvent.pointerMove(point, { pointerId: 7, buttons: 1, clientX: 65, clientY: 70 });
    fireEvent.pointerUp(box, { pointerId: 7 });
    fireEvent.click(point, { detail: 1 });
    expect(select).not.toHaveBeenCalled();
    expect(box.scrollLeft).toBe(70);
    expect(box.scrollTop).toBe(20);
    fireEvent.pointerDown(point, { pointerId: 8, button: 0 });
    fireEvent.pointerUp(point, { pointerId: 8 });
    fireEvent.click(point, { detail: 1 });
    expect(select).toHaveBeenCalledOnce();
  });

  it('brings a point read from the keyboard into the closer look, and moves nothing else', () => {
    const { box, point } = mount();
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }));
    vi.spyOn(box, 'getBoundingClientRect').mockReturnValue(new DOMRect(80, 90, 400, 240));
    vi.spyOn(point, 'getBoundingClientRect').mockReturnValue(new DOMRect(30, 60, 500, 300));
    revealPlotPoint(point, 200, 120, 400);
    expect([box.scrollLeft, box.scrollTop]).toEqual([50, 30]);
    revealPlotPoint(point, 360, 200, 400);
    expect([box.scrollLeft, box.scrollTop]).toEqual([82, 42]);
    expect(document.documentElement.scrollTop).toBe(0);
    expect(() => revealPlotPoint(null, 0, 0, 1)).not.toThrow();
  });
});
