import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fetchCodingAgentStatus } from './codingAgentStatus';

const mockStatus = vi.fn();
vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  codingAgentsStatus: (...args: unknown[]) => mockStatus(...args),
}));

describe('fetchCodingAgentStatus', () => {
  beforeEach(() => {
    mockStatus.mockReset();
    mockStatus.mockResolvedValue({ data: { agents: [] } });
  });

  // A plain read lets the daemon answer from a probe of the last few seconds,
  // so a page that reads on mount starts no CLI process when one just ran.
  it('sends no refresh for a plain read', async () => {
    await fetchCodingAgentStatus();
    await fetchCodingAgentStatus({ refresh: false });
    expect(mockStatus).toHaveBeenNthCalledWith(1, { throwOnError: true });
    expect(mockStatus).toHaveBeenNthCalledWith(2, { throwOnError: true });
  });

  // A person's explicit check asks both CLIs now.
  it('asks the daemon to probe now for an explicit check', async () => {
    await expect(fetchCodingAgentStatus({ refresh: true })).resolves.toEqual({ agents: [] });
    expect(mockStatus).toHaveBeenCalledWith({ query: { refresh: true }, throwOnError: true });
  });
});
