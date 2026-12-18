import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useProvidersInUse } from './useProvidersInUse';

const mocks = vi.hoisted(() => ({
  values: {} as Record<string, unknown>,
  read: vi.fn(async (_key: string, _isSecret: boolean): Promise<unknown> => null),
}));
vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ read: mocks.read }),
  usePrivacyTiersEnabled: () => true,
}));

describe('useProvidersInUse', () => {
  beforeEach(() => {
    mocks.values = {};
    mocks.read.mockReset();
    mocks.read.mockImplementation(async (key) => mocks.values[key] ?? null);
  });

  it('reads the provider of new chats, of the default worker and of Crew tasks, once', async () => {
    mocks.values = {
      BIOROUTER_PROVIDER: ' versa_azure ',
      BIOROUTER_WORKER_PROVIDER: 'claude_code@lab',
      CREW_TASK_MODEL: { provider: 'openai', model: 'gpt-6.2' },
    };
    const { result, rerender } = renderHook(() => useProvidersInUse());
    // Not read yet, which is not the same as nothing bound: the catalog waits on it.
    expect(result.current).toEqual({ configuredProvider: undefined, alsoInUse: [] });
    await waitFor(() =>
      expect(result.current).toEqual({
        configuredProvider: 'versa_azure',
        alsoInUse: ['claude_code@lab', 'openai'],
      })
    );
    const settled = result.current;
    rerender();
    expect(result.current).toBe(settled);
    expect(mocks.read).toHaveBeenCalledTimes(3);
  });

  it('counts a key that is unset, blank, half written or unreadable as nothing in use', async () => {
    mocks.read.mockImplementation(async (key) => {
      if (key === 'BIOROUTER_WORKER_PROVIDER') throw new Error('offline');
      return key === 'CREW_TASK_MODEL' ? { provider: 'openai', model: '' } : '  ';
    });
    const { result } = renderHook(() => useProvidersInUse());
    await waitFor(() =>
      expect(result.current).toEqual({ configuredProvider: null, alsoInUse: [] })
    );
  });
});
