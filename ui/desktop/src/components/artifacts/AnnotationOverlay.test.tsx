import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';
import AnnotationOverlay, { ANNOTATION_KEYS_PROMPT, ANNOTATION_PROMPT } from './AnnotationOverlay';

/**
 * The interaction is lifted from `Cmd+Shift+4`, and these tests pin the parts
 * that make it feel exact rather than approximate. jsdom has no layout, so the
 * overlay's own box is stubbed and every assertion is about the *arithmetic* —
 * which is where the modifier behaviour actually lives.
 */

beforeEach(() => {
  Element.prototype.setPointerCapture = vi.fn();
  Element.prototype.releasePointerCapture = vi.fn();
  Element.prototype.getBoundingClientRect = vi.fn(
    () =>
      ({
        left: 0,
        top: 0,
        width: 1000,
        height: 800,
        right: 1000,
        bottom: 800,
        x: 0,
        y: 0,
      }) as DOMRect
  );
});

function setup() {
  const onSelect = vi.fn();
  const onCancel = vi.fn();
  render(<AnnotationOverlay onSelect={onSelect} onCancel={onCancel} />);
  return { onSelect, onCancel, overlay: screen.getByTestId('annotation-overlay') };
}

const drag = (overlay: HTMLElement, from: [number, number], to: [number, number]) => {
  fireEvent.pointerDown(overlay, { button: 0, clientX: from[0], clientY: from[1], pointerId: 1 });
  fireEvent.pointerMove(overlay, { clientX: to[0], clientY: to[1], pointerId: 1 });
};

describe('selecting a region', () => {
  it('reports the dragged rectangle after hiding the capture chrome', async () => {
    const { onSelect, overlay } = setup();
    drag(overlay, [100, 100], [340, 280]);
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    expect(overlay).toHaveClass('invisible');
    await waitFor(() =>
      expect(onSelect).toHaveBeenCalledWith({ x: 100, y: 100, width: 240, height: 180 })
    );
  });

  it('normalises a drag that goes up and to the left', async () => {
    const { onSelect, overlay } = setup();
    drag(overlay, [400, 400], [300, 250]);
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    await waitFor(() =>
      expect(onSelect).toHaveBeenCalledWith({ x: 300, y: 250, width: 100, height: 150 })
    );
  });

  // The live readout is the detail that makes drag-to-crop feel precise; it is
  // the one thing every implementation of this gets asked for.
  it('shows the size while dragging', () => {
    const { overlay } = setup();
    drag(overlay, [10, 10], [210, 130]);
    expect(screen.getByTestId('annotation-dimensions')).toHaveTextContent('200 × 120');
  });

  it('ignores a click that is really a click', () => {
    const { onSelect, onCancel, overlay } = setup();
    drag(overlay, [50, 50], [52, 51]);
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    expect(onSelect).not.toHaveBeenCalled();
    // And stays in the mode. Reviewing a figure produces several notes, not
    // one, and exiting on a stray click is the most-complained-about detail in
    // every shipped version of this feature.
    expect(onCancel).not.toHaveBeenCalled();
  });
});

describe('the modifiers', () => {
  it('Shift constrains to a square, on the larger axis', async () => {
    const { onSelect, overlay } = setup();
    fireEvent.pointerDown(overlay, { button: 0, clientX: 100, clientY: 100, pointerId: 1 });
    fireEvent.keyDown(window, { key: 'Shift' });
    fireEvent.pointerMove(overlay, { clientX: 300, clientY: 180, pointerId: 1 });
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    await waitFor(() =>
      expect(onSelect).toHaveBeenCalledWith({ x: 100, y: 100, width: 200, height: 200 })
    );
  });

  it('Option sizes from the centre', async () => {
    const { onSelect, overlay } = setup();
    fireEvent.pointerDown(overlay, { button: 0, clientX: 500, clientY: 400, pointerId: 1 });
    fireEvent.keyDown(window, { key: 'Alt' });
    fireEvent.pointerMove(overlay, { clientX: 600, clientY: 450, pointerId: 1 });
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    await waitFor(() =>
      expect(onSelect).toHaveBeenCalledWith({ x: 400, y: 350, width: 200, height: 100 })
    );
  });

  it('Space moves the marquee without resizing it', async () => {
    const { onSelect, overlay } = setup();
    drag(overlay, [100, 100], [300, 250]);
    fireEvent.keyDown(window, { key: ' ' });
    fireEvent.pointerMove(overlay, { clientX: 340, clientY: 300, pointerId: 1 });
    fireEvent.keyUp(window, { key: ' ' });
    fireEvent.pointerUp(overlay, { pointerId: 1 });

    await waitFor(() => expect(onSelect).toHaveBeenCalledOnce());
    const region = onSelect.mock.calls[0][0];
    expect(region.width).toBe(200);
    expect(region.height).toBe(150);
    expect(region.x).toBe(140);
    expect(region.y).toBe(150);
  });

  it('Escape always cancels', () => {
    const { onCancel, overlay } = setup();
    drag(overlay, [100, 100], [300, 250]);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCancel).toHaveBeenCalledOnce();
  });
});

// With `chosen` the caller holds the rectangle: it stays while the menu at it is open.
describe('a rectangle the caller holds', () => {
  const region = { x: 100, y: 120, width: 240, height: 180 };

  it('is reported at once, and the overlay stays up', () => {
    const onSelect = vi.fn();
    const onStart = vi.fn();
    render(
      <AnnotationOverlay onSelect={onSelect} onCancel={vi.fn()} onStart={onStart} chosen={null} />
    );
    const overlay = screen.getByTestId('annotation-overlay');
    drag(overlay, [100, 120], [340, 300]);
    expect(onStart).toHaveBeenCalledOnce();
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    expect(onSelect).toHaveBeenCalledWith(region);
    expect(overlay).not.toHaveClass('invisible');
  });

  it('stays drawn, and leaves the picture when it is taken', () => {
    const props = { onSelect: vi.fn(), onCancel: vi.fn(), chosen: region };
    const view = render(<AnnotationOverlay {...props} />);
    const overlay = screen.getByTestId('annotation-overlay');
    const box = [...overlay.querySelectorAll<HTMLElement>('*')].find(
      (element) => element.style.width === '240px'
    );
    expect(box).toHaveStyle({ left: '100px', top: '120px', height: '180px' });
    view.rerender(<AnnotationOverlay {...props} hidden />);
    expect(overlay).toHaveClass('invisible');
  });
});

describe('without a pointer', () => {
  function inPanel(props: Partial<Parameters<typeof AnnotationOverlay>[0]> = {}) {
    const onSelect = vi.fn();
    const onToggle = vi.fn();
    const panel = (shown: boolean) => (
      <div {...{ [ARTIFACT_PANEL_ATTR]: '' }}>
        <div role="toolbar">
          <button onClick={onToggle}>Select an area</button>
        </div>
        <input aria-label="Elsewhere" />
        {shown && (
          <AnnotationOverlay onSelect={onSelect} onCancel={vi.fn()} chosen={null} {...props} />
        )}
      </div>
    );
    const view = render(panel(false));
    const button = screen.getByRole('button', { name: 'Select an area' });
    button.focus();
    view.rerender(panel(true));
    return { onSelect, onToggle, button, overlay: screen.getByTestId('annotation-overlay') };
  }

  // The surface is 1000 by 800.
  it('an arrow draws a rectangle, the arrows move and size it, and Enter chooses it', () => {
    const { onSelect, overlay } = inPanel();
    expect(overlay).toHaveFocus();
    expect(overlay).toHaveAccessibleDescription(ANNOTATION_PROMPT);

    fireEvent.keyDown(overlay, { key: 'ArrowRight' });
    expect(screen.getByTestId('annotation-marquee')).toHaveStyle({ left: '250px', width: '500px' });
    expect(screen.getByRole('status')).toHaveTextContent(ANNOTATION_KEYS_PROMPT);

    fireEvent.keyDown(overlay, { key: 'ArrowRight' });
    fireEvent.keyDown(overlay, { key: 'ArrowUp' });
    fireEvent.keyDown(overlay, { key: 'ArrowRight', shiftKey: true });
    fireEvent.keyDown(overlay, { key: 'ArrowUp', shiftKey: true });
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.keyDown(overlay, { key: 'Enter' });
    expect(onSelect).toHaveBeenCalledExactlyOnceWith({ x: 258, y: 192, width: 508, height: 392 });
  });

  it('keeps the rectangle inside the surface, and at least one selection wide', () => {
    const { onSelect, overlay } = inPanel();
    const press = (key: string, times: number, shiftKey = false) => {
      for (let i = 0; i < times; i++) fireEvent.keyDown(overlay, { key, shiftKey });
    };
    press('ArrowLeft', 60);
    press('ArrowLeft', 100, true);
    press('ArrowDown', 100, true);
    fireEvent.keyDown(overlay, { key: 'Enter' });
    expect(onSelect).toHaveBeenCalledWith({ x: 0, y: 200, width: 8, height: 600 });
  });

  it('answers from the bar it was started from, whose button keeps nothing of the keys', () => {
    const { onSelect, onToggle, button } = inPanel();
    button.focus();
    expect(fireEvent.keyDown(button, { key: 'ArrowDown' })).toBe(false);
    expect(fireEvent.keyDown(button, { key: 'Enter' })).toBe(false);
    expect(onSelect).toHaveBeenCalledOnce();
    expect(onToggle).not.toHaveBeenCalled();
  });

  it('leaves the keys alone anywhere else, with nothing drawn, and once one is chosen', () => {
    const { overlay } = inPanel();
    expect(fireEvent.keyDown(screen.getByLabelText('Elsewhere'), { key: 'ArrowDown' })).toBe(true);
    // Enter with no rectangle is the button's: it cancels.
    expect(fireEvent.keyDown(overlay, { key: 'Enter' })).toBe(true);
    expect(screen.queryByTestId('annotation-marquee')).not.toBeInTheDocument();
  });

  it('a drag takes over from the rectangle the keys drew', () => {
    const { onSelect, overlay } = inPanel();
    fireEvent.keyDown(overlay, { key: 'ArrowRight' });
    drag(overlay, [10, 10], [110, 90]);
    fireEvent.pointerUp(overlay, { pointerId: 1 });
    expect(onSelect).toHaveBeenCalledExactlyOnceWith({ x: 10, y: 10, width: 100, height: 80 });
  });
});

it('takes no focus from a person who is writing in the chat', () => {
  const chat = (shown: boolean) => (
    <>
      <input aria-label="Message" />
      <div {...{ [ARTIFACT_PANEL_ATTR]: '' }}>
        {shown && <AnnotationOverlay onSelect={vi.fn()} onCancel={vi.fn()} chosen={null} />}
      </div>
    </>
  );
  const view = render(chat(false));
  const message = screen.getByLabelText('Message');
  message.focus();
  view.rerender(chat(true));
  expect(message).toHaveFocus();
  expect(fireEvent.keyDown(message, { key: 'ArrowDown' })).toBe(true);
  expect(screen.queryByTestId('annotation-marquee')).not.toBeInTheDocument();
});

describe('the pill over the preview', () => {
  it('is one line: how to choose an area, and the way out', () => {
    setup();
    const pill = screen.getByRole('status');
    expect(pill).toHaveTextContent(ANNOTATION_PROMPT);
    expect(pill).toHaveTextContent('Esc to cancel');
    expect(pill).not.toHaveTextContent(/Shift|Option|Space/);
  });
});
