import { describe, expect, it, vi } from 'vitest';
import {
  codingAgentCatalogNote,
  fetchModelsForProviders,
  listModelsForProvider,
  modelSupportedInputMimeTypes,
  modelSupportsVision,
  resolveKnownModelInfo,
} from './modelInterface';
import type { CatalogRead, ProviderDetails, ProviderMetadata } from '../../../api';

const metadata: ProviderMetadata = {
  name: 'versa_azure',
  display_name: 'Versa API Azure',
  description: 'Test provider',
  default_model: 'gpt-5.5-2026-04-24',
  known_models: [
    { name: 'gpt-5.5', context_limit: 1_050_000, supports_vision: true },
    { name: 'gpt-5.3-codex', context_limit: 400_000 },
    { name: 'text-only', context_limit: 128_000 },
  ],
  model_doc_link: '',
  config_keys: [],
  allows_unlisted_models: true,
};

const claudeMetadata: ProviderMetadata = {
  name: 'claude_test',
  display_name: 'Claude Test',
  description: 'Test provider',
  default_model: 'claude-sonnet-4-6',
  known_models: [
    { name: 'claude-sonnet-4-6', context_limit: 1_000_000, supports_vision: true },
    {
      name: 'claude-opus-4-6',
      context_limit: 1_000_000,
      supports_vision: true,
      supported_input_mime_types: [
        'image/png',
        'image/jpeg',
        'image/jpg',
        'image/gif',
        'image/webp',
      ],
    },
    { name: 'claude-sonnet-4-20250514', context_limit: 200_000, supports_vision: true },
  ],
  model_doc_link: '',
  config_keys: [],
  allows_unlisted_models: true,
};

describe('model vision resolution', () => {
  it('matches exact known model metadata', () => {
    expect(modelSupportsVision(metadata, 'gpt-5.5')).toBe(true);
    expect(modelSupportsVision(metadata, 'text-only')).toBe(false);
  });

  it('keeps Copilot Sonnet 5.5 attachments through retained Sonnet 5 family metadata', () => {
    const copilotMetadata: ProviderMetadata = {
      ...metadata,
      name: 'github_copilot',
      known_models: [{ name: 'claude-sonnet-5', context_limit: 128_000, supports_vision: true }],
    };
    expect(resolveKnownModelInfo(copilotMetadata, 'claude-sonnet-5.5')?.name).toBe(
      'claude-sonnet-5'
    );
    expect(modelSupportsVision(copilotMetadata, 'claude-sonnet-5.5')).toBe(true);
    expect(modelSupportedInputMimeTypes(copilotMetadata, 'claude-sonnet-5.5')).toEqual([
      'image/png',
      'image/jpeg',
      'image/jpg',
      'image/gif',
      'image/webp',
    ]);
  });

  it('matches dated deployments to their vision-capable family', () => {
    expect(modelSupportsVision(metadata, 'gpt-5.5-2026-04-24')).toBe(true);
    expect(resolveKnownModelInfo(metadata, 'gpt-5.5-2026-04-24')?.name).toBe('gpt-5.5');
  });

  it('does not infer vision for codex variants', () => {
    expect(modelSupportsVision(metadata, 'gpt-5.3-codex-2026-01-01')).toBe(false);
  });

  it.each([
    ['anthropic/claude-sonnet-4.6', 'claude-sonnet-4-6'],
    ['anthropic/claude-sonnet-4-6', 'claude-sonnet-4-6'],
    ['databricks-claude-sonnet-4-6', 'claude-sonnet-4-6'],
    ['us.anthropic.claude-sonnet-4-6', 'claude-sonnet-4-6'],
    ['us.anthropic.claude-opus-4-6-v1', 'claude-opus-4-6'],
    ['us.anthropic.claude-opus-4-6-v1:0', 'claude-opus-4-6'],
    ['claude-sonnet-4@20250514', 'claude-sonnet-4-20250514'],
  ])('matches Claude alias %s to known model %s', (modelName, expectedKnownModel) => {
    expect(resolveKnownModelInfo(claudeMetadata, modelName)?.name).toBe(expectedKnownModel);
    expect(modelSupportsVision(claudeMetadata, modelName)).toBe(true);
  });

  it('does not overmatch similarly named Claude models', () => {
    expect(resolveKnownModelInfo(claudeMetadata, 'claude-sonnet-4-60')).toBeUndefined();
    expect(modelSupportsVision(claudeMetadata, 'claude-sonnet-4-60')).toBe(false);
  });

  it('resolves structured input MIME types through provider aliases', () => {
    expect(modelSupportedInputMimeTypes(claudeMetadata, 'us.anthropic.claude-opus-4-6-v1')).toEqual(
      ['image/png', 'image/jpeg', 'image/jpg', 'image/gif', 'image/webp']
    );
  });
});

describe('provider catalogue defaults', () => {
  /** A provider row. Copilot and Codex (and a Codex profile) read their list live, as the daemon says. */
  function provider(
    models: string[],
    defaultModel = 'recommended',
    name = 'example'
  ): ProviderDetails {
    const live = name === 'github_copilot' || name.split('@', 1)[0] === 'codex';
    return {
      name,
      provider_type: 'Builtin',
      is_configured: true,
      metadata: {
        ...metadata,
        name,
        default_model: defaultModel,
        known_models: models.map((name) => ({ name, context_limit: 128_000 })),
        live_model_catalogue: live,
      },
    } as ProviderDetails;
  }

  function read(models: string[], overrides: Partial<CatalogRead> = {}): CatalogRead {
    return {
      models: models.map((id, index) => ({
        id,
        cliDefault: index === 0,
        efforts: [],
      })),
      source: 'live',
      ...overrides,
    } as CatalogRead;
  }

  it('puts an available declared default first and preserves the remaining catalogue order', async () => {
    const getModels = vi.fn();
    const row = provider(['older', 'recommended', 'fast']);
    const [result] = await fetchModelsForProviders([row], getModels);

    expect(result.models).toEqual(['recommended', 'older', 'fast']);
    expect(row.metadata.known_models.map(({ name }) => name)).toEqual([
      'older',
      'recommended',
      'fast',
    ]);
    expect(getModels).not.toHaveBeenCalled();
  });

  it('keeps the available catalogue when its declared default is not listed', async () => {
    const [result] = await fetchModelsForProviders(
      [provider(['available', 'fast'], 'unavailable')],
      vi.fn()
    );

    expect(result.models).toEqual(['available', 'fast']);
  });

  it('preserves a live account list default ahead of the static metadata fallback', async () => {
    const getModels = vi.fn().mockResolvedValue(['account-default', 'recommended', 'fast']);
    const [result] = await fetchModelsForProviders([provider([])], getModels);

    expect(result.models).toEqual(['account-default', 'recommended', 'fast']);
    expect(getModels).toHaveBeenCalledWith('example');
  });

  it('uses the Copilot account catalogue and keeps its server default order without merging static IDs', async () => {
    const getModels = vi.fn().mockResolvedValue(['account-default', 'claude-sonnet-5.5']);
    const row = provider(
      ['gpt-5.3-codex', 'grok-4.7', 'claude-opus-4.8', 'gpt-5.6-terra'],
      'gpt-5.3-codex',
      'github_copilot'
    );
    const [result] = await fetchModelsForProviders([row], getModels);

    expect(getModels).toHaveBeenCalledWith('github_copilot');
    expect(result.models).toEqual(['account-default', 'claude-sonnet-5.5']);
    expect(row.metadata.default_model).toBe('gpt-5.3-codex');
    expect(row.metadata.known_models.map(({ name }) => name)).toEqual([
      'gpt-5.3-codex',
      'grok-4.7',
      'claude-opus-4.8',
      'gpt-5.6-terra',
    ]);
  });

  it('keeps an authoritative empty Copilot account catalogue empty for Auto-only accounts', async () => {
    const getModels = vi.fn().mockResolvedValue([]);
    const [result] = await fetchModelsForProviders(
      [
        provider(
          ['gpt-5.3-codex', 'grok-4.7', 'claude-opus-4.8', 'gpt-5.6-terra'],
          'gpt-5.3-codex',
          'github_copilot'
        ),
      ],
      getModels
    );

    expect(getModels).toHaveBeenCalledWith('github_copilot');
    expect(result.models).toEqual([]);
    expect(result.error).toBeNull();
  });

  it('uses only the declared Copilot LTS fallback when account discovery is unavailable', async () => {
    const getModels = vi.fn().mockRejectedValue(new Error('synthetic catalogue unavailable'));
    const [result] = await fetchModelsForProviders(
      [
        provider(
          ['gpt-5.3-codex', 'grok-4.7', 'claude-opus-4.8', 'gpt-5.6-terra'],
          'gpt-5.3-codex',
          'github_copilot'
        ),
      ],
      getModels
    );

    expect(getModels).toHaveBeenCalledWith('github_copilot');
    expect(result.models).toEqual(['gpt-5.3-codex']);
    expect(result.error).toBeNull();
  });

  it.each(['codex', 'codex@work'])(
    'reads the %s list from the shared catalog, in its order, with where it came from',
    async (selector) => {
      const getModels = vi.fn();
      const catalog = read(['account-default', 'account-other']);
      const readCatalog = vi.fn().mockResolvedValue(catalog);
      const [result] = await fetchModelsForProviders(
        [provider(['bundled', 'bundled-other'], 'bundled', selector)],
        getModels,
        readCatalog
      );

      expect(result.models).toEqual(['account-default', 'account-other']);
      expect(result.catalog).toBe(catalog);
      expect(readCatalog).toHaveBeenCalledWith(selector);
      expect(getModels).not.toHaveBeenCalled();
    }
  );

  it.each([
    ['unavailable', () => Promise.reject(new Error('CLI unavailable'))],
    ['empty', () => Promise.resolve(read([]))],
  ])('uses the declared Codex list when the catalog is %s', async (_, response) => {
    const readCatalog = vi.fn().mockImplementation(response);
    const [result] = await fetchModelsForProviders(
      [provider(['older', 'bundled'], 'bundled', 'codex')],
      vi.fn(),
      readCatalog
    );

    expect(readCatalog).toHaveBeenCalledWith('codex');
    expect(result.models).toEqual(['bundled', 'older']);
    expect(result.error).toBeNull();
  });

  it('decides by the capability flag, never by the provider name', async () => {
    // A Codex row whose daemon does not read the list live keeps its curated list.
    const row = provider(['bundled', 'older'], 'bundled', 'codex');
    row.metadata.live_model_catalogue = false;
    const readCatalog = vi.fn();
    const getModels = vi.fn();
    const result = await listModelsForProvider(row, getModels, readCatalog);

    expect(result.models).toEqual(['bundled', 'older']);
    expect(readCatalog).not.toHaveBeenCalled();
    expect(getModels).not.toHaveBeenCalled();

    // Any other provider that declares the flag asks the account's models route.
    const other = provider(['declared'], 'declared', 'some_gateway');
    other.metadata.live_model_catalogue = true;
    getModels.mockResolvedValue(['account-model']);
    const live = await listModelsForProvider(other, getModels, readCatalog);
    expect(live.models).toEqual(['account-model']);
    expect(readCatalog).not.toHaveBeenCalled();
  });
});

describe('codingAgentCatalogNote', () => {
  const base = { models: [], source: 'live' } as unknown as CatalogRead;

  it('says nothing about the account’s own list', () => {
    expect(codingAgentCatalogNote('Codex', base)).toBeNull();
    expect(codingAgentCatalogNote('Codex', { ...base, source: 'cached' })).toBeNull();
  });

  it('reports a failed refresh even if the previous list is still cached', () => {
    expect(
      codingAgentCatalogNote('Codex', { ...base, source: 'cached', reason: 'did_not_answer' })
    ).toContain('Codex did not list its models');
  });

  it('says why a list is not the account’s own, in one line', () => {
    expect(
      codingAgentCatalogNote('Codex', { ...base, source: 'previous', reason: 'signed_out' })
    ).toBe('Codex is not signed in, so this is the list from your last sign-in.');
    expect(
      codingAgentCatalogNote('Codex', { ...base, source: 'bundled', reason: 'signed_out' })
    ).toBe("Codex is not signed in, so this is Biorouter's built-in list.");
    expect(
      codingAgentCatalogNote('Codex', { ...base, source: 'bundled', reason: 'refreshing' })
    ).toBe("Codex is still listing its models, so this is Biorouter's built-in list.");
    expect(
      codingAgentCatalogNote('Codex', { ...base, source: 'previous', reason: 'did_not_answer' })
    ).toBe('Codex did not list its models, so this is the list from your last sign-in.');
  });

  it('prefers the daemon’s own sentence when it gave one', () => {
    expect(
      codingAgentCatalogNote('Codex', {
        ...base,
        source: 'bundled',
        reason: 'did_not_answer',
        detail: 'Codex is signed in with an API key.',
      })
    ).toBe('Codex is signed in with an API key.');
  });

  it('names the default the account does not offer, as the menu shows it', () => {
    expect(
      codingAgentCatalogNote(
        'Codex',
        { ...base, reason: 'owner_default_not_offered', ownerDefault: 'gpt-6.2-sol' },
        (id) => id.toUpperCase()
      )
    ).toBe("GPT-6.2-SOL is not offered for this account, so Codex's own default is first.");
  });
});
