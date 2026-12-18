/**
 * A look the chat did not keep (`figureLooks.ts`): the figure says so in one line beside itself and
 * keeps the look on screen. It used to be a toast, away from the figure it was about.
 */
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const api = vi.hoisted(() => ({ getSession: vi.fn(), setFigureLook: vi.fn() }));
const toastWarning = vi.hoisted(() => vi.fn());
vi.mock('../api', async (actual) => ({ ...(await actual<typeof import('../api')>()), ...api }));
vi.mock('../toasts', async (actual) => ({
  ...(await actual<typeof import('../toasts')>()),
  toastWarning,
}));
vi.mock('../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));

import { foldMessages } from './engine';
import { keptFigure, resetFigureLooksForTests, toggleQuickLook } from './figureLooks';
import { CATALOG_ID, type Prompt } from './protocol';
import { HostFigureContext } from './ScientificView';
import { SurfaceView } from './SurfaceView';

const NOT_SAVED = 'This look was not saved with the chat.';

const surface = foldMessages([
  {
    version: '1.0',
    createSurface: {
      surfaceId: 'sample',
      catalogId: CATALOG_ID,
      components: [
        {
          id: 'root',
          component: 'Figure',
          kind: 'chart',
          title: 'Visits',
          summary: 'Three observations.',
        },
      ],
      dataModel: {},
    },
  },
])[0];

const settle = () => act(async () => void (await new Promise((done) => setTimeout(done, 0))));

function drawFigure() {
  const onPrompt = vi.fn<Prompt>();
  render(
    <HostFigureContext.Provider
      value={{
        ownTitle: false,
        earlier: false,
        kept: keptFigure('chat-1', { id: 'fig-1', callId: 'call-1' }),
      }}
    >
      <SurfaceView surface={surface} onPrompt={onPrompt} figure={<span>Host preview</span>} />
    </HostFigureContext.Provider>
  );
  const frame = screen.getByRole('figure', { name: 'Visits' });
  // The block's own id, as the chips above the composer learn it.
  fireEvent.click(within(frame).getByRole('button', { name: 'Ask about it' }));
  const block = onPrompt.mock.calls[0][1].action.context.figure as string;
  return { frame, block };
}

beforeEach(() => {
  vi.clearAllMocks();
  resetFigureLooksForTests();
  api.getSession.mockResolvedValue({ data: { extension_data: {} } });
  api.setFigureLook.mockImplementation(async ({ body }) => ({ data: body }));
});

describe('a look the chat did not keep', () => {
  it('is said in one line beside the figure, never in a toast', async () => {
    api.setFigureLook.mockRejectedValue('There is no chat with that id.');
    const { frame, block } = drawFigure();
    await settle();
    expect(within(frame).queryByText(NOT_SAVED)).toBeNull();
    act(() => toggleQuickLook(block, 'larger'));
    await settle();
    expect(within(frame).getByText(NOT_SAVED)).toHaveAttribute('role', 'status');
    // A second look the chat refuses is still one line.
    act(() => toggleQuickLook(block, 'other'));
    await settle();
    expect(within(frame).getAllByText(NOT_SAVED)).toHaveLength(1);
    expect(toastWarning).not.toHaveBeenCalled();
    expect(within(frame).getByText('Host preview')).toBeVisible();
  });

  it('goes once the chat keeps the look after all', async () => {
    api.setFigureLook.mockRejectedValueOnce('The chat is busy.');
    const { frame, block } = drawFigure();
    await settle();
    act(() => toggleQuickLook(block, 'larger'));
    await settle();
    expect(within(frame).getByText(NOT_SAVED)).toBeVisible();
    act(() => toggleQuickLook(block, 'other'));
    await settle();
    expect(within(frame).queryByText(NOT_SAVED)).toBeNull();
  });
});
