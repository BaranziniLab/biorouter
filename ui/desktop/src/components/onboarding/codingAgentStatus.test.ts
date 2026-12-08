import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  AGENT_COMMAND_CONFIG,
  CODING_AGENT_ORDER,
  fetchAccountStatus,
  fetchCodingAgentStatus,
  removeAccount,
  signOutAccount,
} from './codingAgentStatus';

const mocks = vi.hoisted(() => ({
  codingAgentsStatus: vi.fn(),
  codingAgentAccountStatus: vi.fn(),
  signOutProviderAccount: vi.fn(),
  deleteProviderProfile: vi.fn(),
}));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  codingAgentsStatus: mocks.codingAgentsStatus,
  codingAgentAccountStatus: mocks.codingAgentAccountStatus,
  signOutProviderAccount: mocks.signOutProviderAccount,
  deleteProviderProfile: mocks.deleteProviderProfile,
}));

vi.mock('../../utils/userAction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/userAction')>()),
  userActionHeaders: async () => ({ 'X-User-Action': 'the-person' }),
}));

beforeEach(() => {
  vi.clearAllMocks();
});

describe('the coding-agent status reads', () => {
  it('ask for the status with the user-action proof, so only the person sees whole addresses', async () => {
    mocks.codingAgentsStatus.mockResolvedValue({ data: { agents: [] } });
    await fetchCodingAgentStatus();
    expect(mocks.codingAgentsStatus).toHaveBeenCalledWith({
      headers: { 'X-User-Action': 'the-person' },
      throwOnError: true,
    });
  });

  // A plain read lets the daemon answer from a probe of the last few seconds,
  // so a page that reads on mount starts no CLI process when one just ran.
  it('send no refresh for a plain read', async () => {
    mocks.codingAgentsStatus.mockResolvedValue({ data: { agents: [] } });
    await fetchCodingAgentStatus();
    await fetchCodingAgentStatus({ refresh: false });
    for (const call of mocks.codingAgentsStatus.mock.calls) {
      expect(call[0]).not.toHaveProperty('query');
    }
  });

  // A person's explicit check asks both CLIs now, still with the proof.
  it('ask the daemon to probe now for an explicit check', async () => {
    mocks.codingAgentsStatus.mockResolvedValue({ data: { agents: [] } });
    await expect(fetchCodingAgentStatus({ refresh: true })).resolves.toEqual({ agents: [] });
    expect(mocks.codingAgentsStatus).toHaveBeenCalledWith({
      query: { refresh: true },
      headers: { 'X-User-Action': 'the-person' },
      throwOnError: true,
    });
  });

  it('read one account by its id, with the proof', async () => {
    mocks.codingAgentAccountStatus.mockResolvedValue({ data: { account: 'codex@lab' } });
    await fetchAccountStatus('codex@lab');
    expect(mocks.codingAgentAccountStatus).toHaveBeenCalledWith({
      path: { account: 'codex@lab' },
      headers: { 'X-User-Action': 'the-person' },
      throwOnError: true,
    });
  });

  it('sign a stored account out by its provider and alias', async () => {
    mocks.signOutProviderAccount.mockResolvedValue({ data: { account: 'codex@lab' } });
    await signOutAccount('codex@lab');
    expect(mocks.signOutProviderAccount).toHaveBeenCalledWith(
      expect.objectContaining({ path: { provider: 'codex', alias: 'lab' } })
    );
  });

  it('tell a removal whose sign-out could not finish from any other refusal', async () => {
    mocks.deleteProviderProfile.mockResolvedValueOnce({
      error: 'Codex did not confirm the sign-out.',
      response: { ok: false, status: 424 },
    });
    expect(await removeAccount('codex@lab')).toEqual({
      removed: false,
      message: 'Codex did not confirm the sign-out.',
      mayRemoveAnyway: true,
    });
    mocks.deleteProviderProfile.mockResolvedValueOnce({
      error: 'Change the default model first.',
      response: { ok: false, status: 409 },
    });
    expect(await removeAccount('codex@lab')).toMatchObject({ mayRemoveAnyway: false });
    mocks.deleteProviderProfile.mockResolvedValueOnce({ response: { ok: true, status: 204 } });
    expect(await removeAccount('codex@lab', true)).toEqual({ removed: true });
    expect(mocks.deleteProviderProfile).toHaveBeenLastCalledWith(
      expect.objectContaining({
        path: { provider: 'codex', alias: 'lab' },
        query: { anyway: true },
      })
    );
  });

  it('keep one definition of the agents and their order', () => {
    expect([...CODING_AGENT_ORDER].sort()).toEqual(Object.keys(AGENT_COMMAND_CONFIG).sort());
  });
});
