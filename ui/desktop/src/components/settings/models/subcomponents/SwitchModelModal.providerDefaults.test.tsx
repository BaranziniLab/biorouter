import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProviderDetails } from '../../../../api';
import { SwitchModelModal } from './SwitchModelModal';

const OPUS_55 = 'us.anthropic.claude-opus-5-5';
const OPUS_48 = 'us.anthropic.claude-opus-4-8';
const MODELS = [
  OPUS_55,
  'us.anthropic.claude-sonnet-5-5',
  'us.anthropic.claude-haiku-5-5',
  OPUS_48,
];

const mocks = vi.hoisted(() => ({
  getProviders: vi.fn(),
  getProviderModels: vi.fn(),
  codingAgentCatalog: vi.fn(),
  read: vi.fn(),
  changeModel: vi.fn(),
  currentProvider: 'anthropic' as string,
  currentModel: null as string | null,
}));

vi.mock('../../../ConfigContext', () => ({
  useConfig: () => ({
    getProviders: mocks.getProviders,
    getProviderModels: mocks.getProviderModels,
    read: mocks.read,
  }),
}));

vi.mock('../../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    changeModel: mocks.changeModel,
    currentModel: mocks.currentModel,
    currentProvider: mocks.currentProvider,
  }),
}));

vi.mock('../../../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../../api')>()),
  codingAgentCatalog: mocks.codingAgentCatalog,
}));

vi.mock('../predefinedModelsUtils', () => ({
  getPredefinedModelsFromEnv: () => [],
  shouldShowPredefinedModels: () => false,
}));

function versaProvider(models = MODELS): ProviderDetails {
  return {
    name: 'versa_bedrock',
    provider_type: 'Builtin',
    is_configured: true,
    affiliation: null,
    resolved_tier: 'private',
    unavailable_reason: null,
    metadata: {
      name: 'versa_bedrock',
      display_name: 'Versa API Bedrock',
      description: '',
      default_model: OPUS_55,
      known_models: models.map((name) => ({ name, context_limit: 1_000_000 })),
      config_keys: [],
      model_doc_link: '',
      tier: 'private',
      runs_locally: false,
      allows_unlisted_models: false,
    },
  };
}

function openPicker(provider = 'versa_bedrock') {
  return render(
    <SwitchModelModal
      sessionId={null}
      initialProvider={provider}
      onClose={vi.fn()}
      setView={vi.fn()}
    />
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.currentProvider = 'anthropic';
  mocks.currentModel = null;
  mocks.getProviders.mockResolvedValue([versaProvider()]);
  mocks.getProviderModels.mockResolvedValue([OPUS_48]);
  mocks.read.mockResolvedValue('');
  mocks.changeModel.mockResolvedValue(true);
});

function codexProvider(): ProviderDetails {
  const codex = versaProvider(['gpt-6.2-sol', 'gpt-6-sol']);
  codex.name = 'codex';
  codex.metadata.name = 'codex';
  codex.metadata.display_name = 'Codex';
  codex.metadata.default_model = 'gpt-6.2-sol';
  codex.metadata.tier = 'public';
  codex.metadata.live_model_catalogue = true;
  codex.metadata.allows_unlisted_models = true;
  codex.resolved_tier = 'public';
  return codex;
}

function catalog(
  rows: Array<{ id: string; cliDefault?: boolean; upgrade?: string }>,
  rest: Record<string, unknown> = {}
) {
  return {
    data: {
      models: rows.map((row) => ({ efforts: [], cliDefault: false, ...row })),
      source: 'live',
      ...rest,
    },
  };
}

describe('SwitchModelModal provider defaults', () => {
  it('updates an open Codex list when discovery finishes and keeps the saved choice', async () => {
    mocks.currentProvider = 'codex';
    mocks.currentModel = 'gpt-6-sol';
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog
      .mockResolvedValueOnce(catalog([{ id: 'gpt-6-sol' }], { source: 'cached', refreshing: true }))
      .mockResolvedValue(
        catalog([
          { id: 'gpt-6.2-sol' },
          { id: 'gpt-6.3-astra', cliDefault: true },
          { id: 'gpt-6-sol' },
        ])
      );
    openPicker('codex');

    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Refresh models' })).toHaveAttribute(
        'aria-busy',
        'true'
      )
    );
    expect(screen.getByText('GPT-6 Sol')).toBeInTheDocument();
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'ArrowDown' });
    const astra = await screen.findByRole('option', { name: /GPT-6\.3 Astra/ });
    expect(astra).toHaveTextContent("Codex's default");
    expect(mocks.codingAgentCatalog).toHaveBeenCalledTimes(2);
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'Escape' });
    expect(screen.getByText('GPT-6 Sol')).toBeInTheDocument();
    expect(mocks.changeModel).not.toHaveBeenCalled();
  });

  it('forces only the requested profile refresh, then follows the result without forcing', async () => {
    const profile = { ...codexProvider(), name: 'codex@work' };
    mocks.getProviders.mockResolvedValue([profile]);
    mocks.codingAgentCatalog
      .mockResolvedValueOnce(catalog([{ id: 'gpt-6-sol' }]))
      .mockResolvedValueOnce(
        catalog([{ id: 'gpt-6-sol' }], {
          source: 'previous',
          reason: 'refreshing',
          refreshing: true,
        })
      )
      .mockResolvedValue(catalog([{ id: 'gpt-6-sol' }, { id: 'next-account-only-model' }]));
    openPicker(profile.name);
    await screen.findByText('GPT-6 Sol');
    const refresh = screen.getByRole('button', { name: 'Refresh models' });
    fireEvent.click(refresh);
    expect(refresh).toBeDisabled();
    await screen.findByTestId('switch-model-catalog-note');
    await waitFor(() => expect(refresh).toBeEnabled());
    expect(screen.queryByTestId('switch-model-catalog-note')).not.toBeInTheDocument();
    expect(
      mocks.codingAgentCatalog.mock.calls.map(([options]) => [
        options.path.provider,
        options.query?.refresh,
      ])
    ).toEqual([
      ['codex@work', undefined],
      ['codex@work', true],
      ['codex@work', undefined],
    ]);
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'ArrowDown' });
    fireEvent.click(await screen.findByRole('option', { name: /next-account-only-model/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));
    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: profile.name, name: 'next-account-only-model' }),
        expect.any(Object)
      )
    );
  });

  it('keeps the last usable account list on a failed manual refresh', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog
      .mockResolvedValueOnce(catalog([{ id: 'account-model' }]))
      .mockRejectedValueOnce(new Error('Unavailable'));
    openPicker('codex');
    await screen.findByText('account-model');
    fireEvent.click(screen.getByRole('button', { name: 'Refresh models' }));
    expect(await screen.findByTestId('switch-model-catalog-note')).toHaveTextContent(
      'Couldn’t refresh'
    );
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'ArrowDown' });
    expect(await screen.findByRole('option', { name: 'account-model' })).toBeInTheDocument();
    expect(mocks.codingAgentCatalog).toHaveBeenCalledTimes(2);
  });

  it('cancels pending catalog reads on close', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog.mockResolvedValue(
      catalog([{ id: 'gpt-6-sol' }], { source: 'bundled', reason: 'refreshing', refreshing: true })
    );
    const { unmount } = openPicker('codex');
    await screen.findByTestId('switch-model-catalog-note');
    const { signal } = mocks.codingAgentCatalog.mock.calls[0][0];
    expect(signal.aborted).toBe(false);
    unmount();
    expect(signal.aborted).toBe(true);
  });

  it('stops following a stuck catalog and leaves the list usable for retry', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog.mockResolvedValue(
      catalog([{ id: 'account-model' }], { source: 'cached', refreshing: true })
    );
    vi.useFakeTimers();
    try {
      openPicker('codex');
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      expect(mocks.codingAgentCatalog).toHaveBeenCalledTimes(7);
      expect(screen.getByRole('button', { name: 'Refresh models' })).toBeEnabled();
      expect(screen.getByTestId('switch-model-catalog-note')).toHaveTextContent('Couldn’t refresh');
      expect(screen.getByText('account-model')).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('waits for the new default when returning to a previously visited account', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider(), versaProvider()]);
    mocks.codingAgentCatalog
      .mockResolvedValueOnce(catalog([{ id: 'account-first' }]))
      .mockResolvedValueOnce(catalog([{ id: 'account-second' }]));
    openPicker('codex');
    await screen.findByText('account-first');
    const chooseProvider = async (name: RegExp) => {
      fireEvent.keyDown(screen.getAllByRole('combobox')[0], { key: 'ArrowDown' });
      fireEvent.click(await screen.findByRole('option', { name }));
    };
    await chooseProvider(/Versa API Bedrock/);
    await screen.findByText('Claude Opus 5.5');
    await chooseProvider(/Codex/);
    expect(await screen.findByText('account-second')).toBeInTheDocument();
    expect(mocks.codingAgentCatalog).toHaveBeenCalledTimes(2);
  });

  it('uses the Codex account default instead of the bundled default', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog.mockResolvedValue(catalog([{ id: 'gpt-6-sol', cliDefault: true }]));
    openPicker('codex');

    await waitFor(() => expect(screen.getByRole('button', { name: 'Select model' })).toBeEnabled());
    expect(screen.getByText('GPT-6 Sol')).toBeInTheDocument();
    expect(mocks.codingAgentCatalog).toHaveBeenCalledWith(
      expect.objectContaining({ path: { provider: 'codex' } })
    );
    expect(mocks.getProviderModels).not.toHaveBeenCalled();
    expect(screen.queryByTestId('switch-model-catalog-note')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));

    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: 'codex', name: 'gpt-6-sol' }),
        expect.any(Object)
      )
    );
  });

  it('says when the Codex list is from the last sign-in, and marks older rows', async () => {
    mocks.getProviders.mockResolvedValue([codexProvider()]);
    mocks.codingAgentCatalog.mockResolvedValue(
      catalog(
        [
          { id: 'gpt-6.2-sol', cliDefault: true },
          { id: 'gpt-5.6-sol', upgrade: 'gpt-6-sol' },
        ],
        { source: 'previous', reason: 'signed_out' }
      )
    );
    openPicker('codex');

    expect(await screen.findByTestId('switch-model-catalog-note')).toHaveTextContent(
      'Codex is not signed in, so this is the list from your last sign-in.'
    );
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'ArrowDown' });
    const options = await screen.findAllByRole('option');
    const older = options.find((option) => option.textContent?.includes('gpt-5.6-sol'));
    expect(older).toHaveTextContent('Older');
    expect(options[0]).not.toHaveTextContent('Older');
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'Escape' });
  });

  it('selects the declared default when it is available later in the provider catalogue', async () => {
    mocks.getProviders.mockResolvedValue([
      versaProvider([OPUS_48, ...MODELS.filter((name) => name !== OPUS_48)]),
    ]);
    openPicker();

    await waitFor(() => expect(screen.getByRole('button', { name: 'Select model' })).toBeEnabled());
    expect(screen.getByText('Claude Opus 5.5')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));

    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: 'versa_bedrock', name: OPUS_55 }),
        expect.any(Object)
      )
    );
  });

  it('starts fresh Versa setup on Opus 5.5 and offers all 5.5 models before 4.8', async () => {
    openPicker();

    await screen.findByText('Claude Opus 5.5');
    expect(screen.queryByRole('button', { name: 'Refresh models' })).not.toBeInTheDocument();
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], {
      key: 'ArrowDown',
      code: 'ArrowDown',
    });
    const options = await screen.findAllByRole('option');
    expect(options).toHaveLength(4);
    for (const [index, label] of [
      'Claude Opus 5.5',
      'Claude Sonnet 5.5',
      'Claude Haiku 5.5',
      'Claude Opus 4.8',
    ].entries()) {
      expect(options[index]).toHaveTextContent(label);
      expect(options[index]).toHaveTextContent(MODELS[index]);
    }
    expect(mocks.getProviderModels).not.toHaveBeenCalled();
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));

    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: 'versa_bedrock', name: OPUS_55 }),
        expect.any(Object)
      )
    );
  });

  it('preserves an explicitly selected Opus 4.8 when the same provider is reopened', async () => {
    mocks.currentProvider = 'versa_bedrock';
    mocks.currentModel = OPUS_48;
    openPicker();

    await screen.findByText('Claude Opus 4.8');
    await waitFor(() => expect(mocks.getProviders).toHaveBeenCalled());
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));

    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: 'versa_bedrock', name: OPUS_48 }),
        expect.any(Object)
      )
    );
  });
});

function copilotProvider(): ProviderDetails {
  const provider = versaProvider(['gpt-5.3-codex', 'grok-4.7', 'claude-opus-4.8', 'gpt-5.6-terra']);
  provider.name = 'github_copilot';
  provider.metadata.name = 'github_copilot';
  provider.metadata.display_name = 'GitHub Copilot';
  provider.metadata.default_model = 'gpt-5.3-codex';
  provider.metadata.allows_unlisted_models = true;
  provider.metadata.live_model_catalogue = true;
  provider.metadata.tier = 'public';
  provider.resolved_tier = 'public';
  return provider;
}

describe('SwitchModelModal Copilot account defaults', () => {
  it('selects the eligible account daily model instead of the static LTS fallback', async () => {
    mocks.getProviders.mockResolvedValue([copilotProvider()]);
    mocks.getProviderModels.mockResolvedValue(['claude-sonnet-5.5', 'gpt-5.3-codex']);
    openPicker('github_copilot');

    await screen.findByText('Claude Sonnet 5.5');
    expect(mocks.getProviderModels).toHaveBeenCalledWith('github_copilot');
    fireEvent.click(screen.getByRole('button', { name: 'Select model' }));
    await waitFor(() =>
      expect(mocks.changeModel).toHaveBeenCalledWith(
        null,
        expect.objectContaining({ provider: 'github_copilot', name: 'claude-sonnet-5.5' }),
        expect.any(Object)
      )
    );
  });

  it.each(['claude-opus-4.8', 'gpt-5.6-terra'])(
    'preserves an explicit saved %s even when account discovery no longer suggests it',
    async (savedModel) => {
      mocks.currentProvider = 'github_copilot';
      mocks.currentModel = savedModel;
      mocks.getProviders.mockResolvedValue([copilotProvider()]);
      mocks.getProviderModels.mockResolvedValue(['claude-sonnet-5.5', 'gpt-5.3-codex']);
      openPicker('github_copilot');

      await waitFor(() => expect(mocks.getProviderModels).toHaveBeenCalledWith('github_copilot'));
      await waitFor(() =>
        expect(screen.getByRole('button', { name: 'Select model' })).toBeEnabled()
      );
      fireEvent.click(screen.getByRole('button', { name: 'Select model' }));
      await waitFor(() =>
        expect(mocks.changeModel).toHaveBeenCalledWith(
          null,
          expect.objectContaining({ provider: 'github_copilot', name: savedModel }),
          expect.any(Object)
        )
      );
    }
  );

  it('offers only the LTS fallback when discovery rejects despite broad capability metadata', async () => {
    mocks.getProviders.mockResolvedValue([copilotProvider()]);
    mocks.getProviderModels.mockRejectedValue(new Error('synthetic catalogue unavailable'));
    openPicker('github_copilot');

    await waitFor(() => expect(screen.getByRole('button', { name: 'Select model' })).toBeEnabled());
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'ArrowDown' });
    const options = await screen.findAllByRole('option');
    expect(options).toHaveLength(2);
    expect(options[0]).toHaveTextContent('gpt-5.3-codex');
    expect(options[1]).toHaveTextContent('Enter a model not listed');
    expect(options.map((option) => option.textContent).join(' ')).not.toContain('gpt-5.6-terra');
    expect(options.map((option) => option.textContent).join(' ')).not.toContain('claude-opus-4.8');
    fireEvent.keyDown(screen.getAllByRole('combobox')[1], { key: 'Escape' });
  });

  it('does not select a named LTS model for a successful empty Auto-only account catalogue', async () => {
    mocks.getProviders.mockResolvedValue([copilotProvider()]);
    mocks.getProviderModels.mockResolvedValue([]);
    openPicker('github_copilot');

    await waitFor(() => expect(mocks.getProviderModels).toHaveBeenCalledWith('github_copilot'));
    expect(screen.getByRole('button', { name: 'Select model' })).toBeDisabled();
    expect(mocks.changeModel).not.toHaveBeenCalled();
  });
});
