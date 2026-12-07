import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ContextWindowGauge } from './ContextWindowIndicator';

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  put: vi.fn(),
  upsert: vi.fn(),
  config: {} as Record<string, unknown>,
}));

vi.mock('../api', () => ({
  getSessionCompaction: mocks.get,
  putSessionCompaction: mocks.put,
}));

vi.mock('../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-proof' }),
}));

vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ upsert: mocks.upsert, config: mocks.config }),
}));

const readings = {
  'chat-a': { threshold: null, defaultThreshold: 0.8, incarnation: '111', editable: true },
  'chat-b': { threshold: 0.65, defaultThreshold: 0.8, incarnation: '222', editable: true },
};

function gauge(sessionId: keyof typeof readings) {
  return (
    <ContextWindowGauge
      sessionId={sessionId}
      totalTokens={24_000}
      tokenLimit={1_100_000}
      isTokenLimitLoaded
      onCompact={vi.fn()}
    />
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.config = {};
  mocks.get.mockImplementation(
    async ({ path }: { path: { session_id: keyof typeof readings } }) => ({
      data: readings[path.session_id],
    })
  );
  mocks.put.mockImplementation(async () => ({
    data: { ...readings['chat-a'], threshold: 0.5 },
  }));
});

describe('the context card writes a preference only to its originating chat', () => {
  it('flushes a pending drag to the original incarnation after switching chats', async () => {
    const rect = vi
      .spyOn(Element.prototype, 'getBoundingClientRect')
      .mockReturnValue({ left: 0, top: 0, width: 200, height: 4 } as DOMRect);
    try {
      const { rerender } = render(gauge('chat-a'));
      await waitFor(() =>
        expect(screen.getByRole('slider')).toHaveAttribute('aria-disabled', 'false')
      );
      fireEvent.mouseDown(screen.getByRole('slider'), { clientX: 100 });
      expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '50');
      expect(mocks.put).not.toHaveBeenCalled();

      rerender(gauge('chat-b'));

      await waitFor(() =>
        expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '65')
      );
      expect(mocks.put).toHaveBeenCalledExactlyOnceWith({
        path: { session_id: 'chat-a' },
        body: { threshold: 0.5 },
        headers: { 'X-User-Action': 'test-proof', 'X-Biorouter-Session-Incarnation': '111' },
        throwOnError: true,
      });
      expect(mocks.upsert).not.toHaveBeenCalled();
    } finally {
      rect.mockRestore();
    }
  });

  it('aborts the old chat request and ignores a stale reply', async () => {
    let finishOldRead: (value: unknown) => void = () => undefined;
    mocks.get.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishOldRead = resolve;
        })
    );
    const { rerender } = render(gauge('chat-a'));
    await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(1));
    const signal = mocks.get.mock.calls[0][0].signal as AbortSignal;

    rerender(gauge('chat-b'));

    expect(signal.aborted).toBe(true);
    await waitFor(() => expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '65'));
    finishOldRead({ data: readings['chat-a'] });
    await waitFor(() => expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '65'));
  });
});

/**
 * An incarnation is the identity of one chat (`sessions.incarnation`, minted with the row), and
 * the daemon refuses a write that names another. So the same id with another incarnation is
 * another chat, and a drag begun on the first one must never be saved to it.
 */
describe('a drag belongs to the chat where it began', () => {
  const sameChat = { ...readings['chat-a'], threshold: 0.65 };
  const otherChat = { ...sameChat, incarnation: '333' };

  // A 200px bar, pressed at 50%.
  async function draggableMarker() {
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      width: 200,
      height: 4,
    } as DOMRect);
    const view = render(gauge('chat-a'));
    const slider = screen.getByRole('slider');
    await waitFor(() => expect(slider).toHaveAttribute('aria-disabled', 'false'));
    const press = () => fireEvent.mouseDown(slider, { clientX: 100 });
    // A changed Settings default is what makes the open card read the chat again.
    const readAgain = () => {
      mocks.config = { BIOROUTER_AUTO_COMPACT_THRESHOLD: 0.7 };
      view.rerender(gauge('chat-a'));
    };
    return { ...view, slider, press, readAgain };
  }

  afterEach(() => vi.restoreAllMocks());

  it('keeps the drag when the same chat is read again under it', async () => {
    const { slider, press, readAgain } = await draggableMarker();
    press();
    mocks.get.mockResolvedValueOnce({ data: sameChat });
    readAgain();
    await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(2));
    await act(async () => {});
    expect(slider).toHaveAttribute('aria-valuenow', '50');
    fireEvent.mouseMove(window, { clientX: 120 });
    expect(slider).toHaveAttribute('aria-valuenow', '60');
    fireEvent.mouseUp(window, { clientX: 120 });
    await waitFor(() => expect(mocks.put).toHaveBeenCalledTimes(1));
    expect(mocks.put.mock.calls[0][0]).toMatchObject({
      path: { session_id: 'chat-a' },
      body: { threshold: 0.6 },
      headers: { 'X-Biorouter-Session-Incarnation': '111' },
    });
  });

  it.each([
    ['another chat takes its id', otherChat],
    ['the chat stops being editable', { ...sameChat, editable: false }],
  ])('ends the drag unsaved when %s', async (_, reading) => {
    const { slider, press, readAgain, unmount } = await draggableMarker();
    press();
    expect(slider).toHaveAttribute('aria-valuenow', '50');
    mocks.get.mockResolvedValueOnce({ data: reading });
    readAgain();
    // The marker is that reading's, and the button still held no longer moves it.
    await waitFor(() => expect(slider).toHaveAttribute('aria-valuenow', '65'));
    fireEvent.mouseMove(window, { clientX: 120 });
    expect(slider).toHaveAttribute('aria-valuenow', '65');
    fireEvent.mouseUp(window, { clientX: 120 });
    unmount();
    await act(async () => {});
    expect(mocks.put).not.toHaveBeenCalled();
  });

  // The reading has landed and React has not drawn it yet, so the press meets the marker of the
  // chat before it. Saving "the latest" from there wrote that chat's drag to the new one.
  it('refuses a press on a marker that another chat’s reading is about to replace', async () => {
    const { slider, press, readAgain, unmount } = await draggableMarker();
    let land: (value: unknown) => void = () => undefined;
    mocks.get.mockImplementationOnce(() => new Promise((resolve) => (land = resolve)));
    readAgain();
    await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(2));
    land({ data: otherChat });
    // Microtasks only: the reply's handlers run and the render it queued, a task, does not.
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
    expect(slider).toHaveAttribute('aria-valuenow', '80');
    press();
    fireEvent.mouseMove(window, { clientX: 120 });
    await waitFor(() => expect(slider).toHaveAttribute('aria-valuenow', '65'));
    unmount();
    await act(async () => {});
    expect(mocks.put).not.toHaveBeenCalled();
  });
});
