import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ContextWindowGauge } from './ContextWindowIndicator';

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  put: vi.fn(),
  upsert: vi.fn(),
}));

vi.mock('../api', () => ({
  getSessionCompaction: mocks.get,
  putSessionCompaction: mocks.put,
}));

vi.mock('../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-proof' }),
}));

vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ upsert: mocks.upsert }),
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
  mocks.get.mockImplementation(async ({ path }: { path: { session_id: keyof typeof readings } }) => ({
    data: readings[path.session_id],
  }));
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
      await waitFor(() => expect(screen.getByRole('slider')).toHaveAttribute('aria-disabled', 'false'));
      fireEvent.mouseDown(screen.getByRole('slider'), { clientX: 100 });
      expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '50');
      expect(mocks.put).not.toHaveBeenCalled();

      rerender(gauge('chat-b'));

      await waitFor(() => expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '65'));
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
      () => new Promise((resolve) => { finishOldRead = resolve; })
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
