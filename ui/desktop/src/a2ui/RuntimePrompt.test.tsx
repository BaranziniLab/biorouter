import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { foldMessages } from './engine';
import { CATALOG_ID, type RendererAction } from './protocol';
import { RuntimeButton, RuntimePrompt, useRuntimeButton } from './RuntimePrompt';
import { SurfaceView } from './SurfaceView';

describe('native A2UI controls', () => {
  it('emits a v1.0 action for the activated local control, without DOM or proof data', async () => {
    const send = vi.fn<(event: RendererAction) => void>();
    const user = userEvent.setup();
    render(
      <>
        <RuntimePrompt title="First request">
          <RuntimeButton action="dismiss" aria-label="Private label" onPress={send}>
            Dismiss
          </RuntimeButton>
        </RuntimePrompt>
        <RuntimePrompt title="Second request">
          <RuntimeButton action="dismiss" onPress={send}>
            Dismiss
          </RuntimeButton>
        </RuntimePrompt>
      </>
    );
    const first = within(screen.getByRole('group', { name: 'First request' }));
    const control = first.getByRole('button', { name: 'Private label' });
    expect(control).toHaveAttribute('data-a2ui-component', 'Button');
    control.focus();
    await user.keyboard('{Enter}');
    expect(send).toHaveBeenCalledTimes(1);
    const event = send.mock.calls[0][0];
    expect(event).toEqual({
      version: '1.0',
      action: {
        name: 'dismiss',
        surfaceId: expect.stringMatching(/^runtime-/),
        sourceComponentId: 'dismiss',
        timestamp: expect.any(String),
        context: {},
      },
    });
    expect(new Date(event.action.timestamp).toISOString()).toBe(event.action.timestamp);
    await user.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(send.mock.calls[1][0].action.surfaceId).not.toBe(event.action.surfaceId);
  });

  it('rejects stale controls even when the replacement has the same action name', () => {
    const send = vi.fn();
    const old = { press: () => {} };
    function Capture() {
      const control = useRuntimeButton('submit', 'Submit');
      old.press = () => control.press(send);
      return null;
    }
    const view = render(
      <RuntimePrompt title="Information request">
        <Capture />
      </RuntimePrompt>
    );
    view.rerender(
      <RuntimePrompt title="Information request">
        <RuntimeButton action="submit" disabled onPress={send}>
          Submit
        </RuntimeButton>
      </RuntimePrompt>
    );
    old.press();
    fireEvent.click(screen.getByRole('button', { name: 'Submit' }));
    expect(send).not.toHaveBeenCalled();
  });

  it('does not route matching model action names or component ids to a runtime command', async () => {
    const send = vi.fn();
    const draft = vi.fn();
    const [surface] = foldMessages([
      {
        version: '1.0',
        createSurface: {
          surfaceId: 'runtime-1',
          catalogId: CATALOG_ID,
          components: [
            { id: 'root', component: 'Column', children: ['allow_once'] },
            {
              id: 'allow_once',
              component: 'Button',
              child: 'label',
              action: { event: { name: 'allow_once' } },
            },
            { id: 'label', component: 'Text', text: 'Allow once' },
          ],
        },
      },
    ]);
    render(
      <>
        <RuntimePrompt title="Tool approval">
          <RuntimeButton action="allow_once" onPress={send}>
            Allow once
          </RuntimeButton>
        </RuntimePrompt>
        <SurfaceView surface={surface} onPrompt={draft} />
      </>
    );
    await userEvent.click(screen.getByRole('button', { name: 'Draft reply for Allow once' }));
    expect(draft).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Allow once' }));
    expect(send).toHaveBeenCalledTimes(1);
    expect(draft).toHaveBeenCalledTimes(1);
  });
});
