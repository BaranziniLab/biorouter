import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ElicitationRequest from '../components/ElicitationRequest';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';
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

const request = {
  type: 'actionRequired' as const,
  data: {
    actionType: 'elicitation' as const,
    id: 'request-7',
    message: 'Choose a display.',
    requested_schema: {
      type: 'object',
      properties: {
        name: { type: 'string', title: 'Label', minLength: 2 },
        axis: {
          type: 'string',
          title: 'Axis',
          oneOf: [
            { const: 'a', title: 'Horizontal' },
            { const: 'b', title: 'Vertical' },
          ],
        },
        legend: { type: 'boolean', title: 'Show legend' },
        size: { type: 'integer', title: 'Size', minimum: 1, maximum: 5 },
      },
      required: ['name'],
    },
  },
};

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
});

describe('live elicitation', () => {
  it('keeps schema validation and sends the selected values to the original request only', async () => {
    const user = userEvent.setup();
    const send = vi.fn(async () => {});
    render(
      <ElicitationRequest
        isCancelledMessage={false}
        isClicked={false}
        actionRequiredContent={request}
        onSubmit={send}
      />
    );
    const card = within(screen.getByRole('group', { name: 'Information request' }));
    const submit = card.getByRole('button', { name: 'Submit' });
    await user.click(submit);
    expect(send).not.toHaveBeenCalled();
    expect(card.getByText('This field is required')).toBeInTheDocument();
    await user.type(card.getByRole('textbox', { name: /Label/ }), 'Example');
    const axis = card.getByRole('combobox', { name: 'Axis' });
    expect(axis.closest('[data-a2ui-component]')).toHaveAttribute(
      'data-a2ui-component',
      'ChoicePicker'
    );
    await user.selectOptions(axis, 'b');
    await user.click(card.getByLabelText('Show legend'));
    fireEvent.change(card.getByRole('spinbutton', { name: 'Size' }), { target: { value: '3' } });
    await user.click(submit);
    await waitFor(() =>
      expect(send).toHaveBeenCalledWith('request-7', {
        name: 'Example',
        axis: 'b',
        legend: true,
        size: 3,
      })
    );
    expect(send).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('group', { name: 'Information request' })).toBeNull();
  });

  it('offers no answer or submission in the served browser', () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const send = vi.fn(async () => {});
    render(
      <ElicitationRequest
        isCancelledMessage={false}
        isClicked={false}
        actionRequiredContent={request}
        onSubmit={send}
      />
    );
    expect(screen.queryByRole('button', { name: /Submit|Cancel/ })).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });
});
