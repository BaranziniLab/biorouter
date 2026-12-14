import { codingAgentCatalog } from '../../../api';
import type { CatalogRead, ModelInfo, ProviderDetails, ProviderMetadata } from '../../../api';
import { AGENT_COMMAND_CONFIG } from '../../onboarding/codingAgentStatus';
import { agentCopy } from '../../onboarding/copy';

export default interface Model {
  id?: number; // Make `id` optional to allow user-defined models
  name: string;
  provider: string;
  lastUsed?: string;
  alias?: string; // optional model display name
  subtext?: string; // goes below model name if not the provider
  context_limit?: number; // optional context limit override
  request_params?: Record<string, unknown>; // provider-specific request parameters
}

export function createModelStruct(
  modelName: string,
  provider: string,
  id?: number, // Make `id` optional to allow user-defined models
  lastUsed?: string,
  alias?: string, // optional model display name
  subtext?: string
): Model {
  // use the metadata to create a Model
  return {
    name: modelName,
    provider: provider,
    alias: alias,
    id: id,
    lastUsed: lastUsed,
    subtext: subtext,
  };
}

export async function getProviderMetadata(
  providerName: string,
  getProvidersFunc: (b: boolean) => Promise<ProviderDetails[]>
) {
  const providers = await getProvidersFunc(false);
  const matches = providers.find((providerMatch) => providerMatch.name === providerName);
  if (!matches) {
    throw Error(`No match for provider: ${providerName}`);
  }
  return matches.metadata;
}

function normalizedModelCandidates(modelName: string): Set<string> {
  const base = modelName
    .toLowerCase()
    .trim()
    .replace(/^([^/\s]+\/)/, '')
    .replace(/^(?:us|eu|apac)\.anthropic\./, '')
    .replace(/^anthropic\./, '')
    .replace(/^databricks-/, '')
    .replace(/@(\d{8})$/, '-$1')
    .replace(/-v\d+(?::\d+)?$/, '');

  const candidates = new Set<string>([base]);
  candidates.add(base.replace(/\./g, '-'));

  const numericDot = base.replace(/-(\d+)-(\d+)(?=-|$)/g, '-$1.$2');
  candidates.add(numericDot);

  const numericHyphen = base.replace(/-(\d+)\.(\d+)(?=-|$)/g, '-$1-$2');
  candidates.add(numericHyphen);

  for (const candidate of [...candidates]) {
    candidates.add(candidate.replace(/-v\d+(?::\d+)?$/, ''));
  }

  return candidates;
}

const DEFAULT_IMAGE_INPUT_MIME_TYPES = [
  'image/png',
  'image/jpeg',
  'image/jpg',
  'image/gif',
  'image/webp',
];

export function resolveKnownModelInfo(
  metadata: ProviderMetadata,
  modelName: string
): ModelInfo | undefined {
  const normalizedName = modelName.toLowerCase().trim();
  const exact = metadata.known_models.find(
    (model) => model.name.toLowerCase().trim() === normalizedName
  );
  if (exact) return exact;

  if (normalizedName.includes('codex')) return undefined;

  const activeCandidates = normalizedModelCandidates(normalizedName);

  return [...metadata.known_models]
    .sort((a, b) => b.name.length - a.name.length)
    .find((model) => {
      const knownCandidates = normalizedModelCandidates(model.name);
      for (const active of activeCandidates) {
        for (const known of knownCandidates) {
          if (
            active === known ||
            active.startsWith(`${known}-`) ||
            active.startsWith(`${known}.`) ||
            active.startsWith(`${known}@`)
          ) {
            return true;
          }
        }
      }
      return false;
    });
}

export function modelSupportsVision(metadata: ProviderMetadata, modelName: string): boolean {
  return resolveKnownModelInfo(metadata, modelName)?.supports_vision === true;
}

export function modelSupportedInputMimeTypes(
  metadata: ProviderMetadata,
  modelName: string
): string[] | null {
  const modelInfo = resolveKnownModelInfo(metadata, modelName);
  if (!modelInfo) return null;
  if (Array.isArray(modelInfo.supported_input_mime_types)) {
    return modelInfo.supported_input_mime_types;
  }
  return modelInfo.supports_vision === true ? DEFAULT_IMAGE_INPUT_MIME_TYPES : null;
}

export interface ProviderModelsResult {
  provider: ProviderDetails;
  models: string[] | null;
  error: string | null;
  /**
   * For a coding agent read through `GET /coding_agents/{provider}/catalog`: the
   * read itself, so a picker can say where the list came from and mark rows.
   */
  catalog?: CatalogRead | null;
}

/**
 * Does this provider read its model list from the account at run time (the
 * coding-agent CLIs, GitHub Copilot)? The provider declares it in its metadata,
 * so no surface keeps a list of provider names.
 */
export function usesLiveCatalogue(provider: ProviderDetails): boolean {
  return provider.metadata?.live_model_catalogue === true;
}

/** `codex` and `codex@work` both run the Codex CLI. */
export function usesCodingAgentCatalog(provider: ProviderDetails): boolean {
  const base = provider.name.split('@', 1)[0];
  return (
    usesLiveCatalogue(provider) && Object.prototype.hasOwnProperty.call(AGENT_COMMAND_CONFIG, base)
  );
}

/** A coding agent's list with where it came from: the daemon's shared catalog. */
export async function readCodingAgentCatalog(
  providerName: string,
  signal?: AbortSignal,
  refresh = false
): Promise<CatalogRead> {
  const timeout = AbortSignal.timeout(10_000);
  const { data } = await codingAgentCatalog({
    path: { provider: providerName },
    query: refresh ? { refresh: true } : undefined,
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
    throwOnError: true,
  });
  return data as CatalogRead;
}

/**
 * The one line a picker shows when a coding agent's list is not the account's
 * own, or `null` when it is. Worded as `biorouter configure` words it.
 */
export function codingAgentCatalogNote(
  agentName: string,
  read: CatalogRead,
  displayModel: (id: string) => string = (id) => id
): string | null {
  const whose =
    read.source === 'previous' || (read.source === 'cached' && read.reason === 'did_not_answer')
      ? agentCopy.catalogLastSignIn
      : read.source === 'bundled'
        ? agentCopy.catalogBuiltIn
        : null;
  switch (read.reason) {
    case 'signed_out':
      return whose ? agentCopy.catalogSignedOut(agentName, whose) : null;
    case 'did_not_answer':
      return whose ? read.detail || agentCopy.catalogDidNotAnswer(agentName, whose) : null;
    case 'refreshing':
      return whose ? agentCopy.catalogRefreshing(agentName, whose) : null;
    case 'owner_default_not_offered':
      return read.ownerDefault
        ? agentCopy.catalogDefaultNotOffered(displayModel(read.ownerDefault), agentName)
        : null;
    default:
      return null;
  }
}

/** The models declared in the provider's metadata, its default first. */
function declaredModelsOf(p: ProviderDetails): string[] {
  const knownModels = p.metadata?.known_models?.map((m) => m.name) || [];
  const defaultIndex = knownModels.indexOf(p.metadata?.default_model);
  return defaultIndex > 0
    ? [
        knownModels[defaultIndex],
        ...knownModels.slice(0, defaultIndex),
        ...knownModels.slice(defaultIndex + 1),
      ]
    : knownModels;
}

/**
 * One provider's models, as every picker shows them (the model menu, the
 * default worker, Crew task and Crew pickers, the knowledge ingest picker).
 *
 * - A coding agent that reads its list live: the catalog route, in its order,
 *   with the read. The declared list when the route fails or lists nothing.
 * - Another live provider (GitHub Copilot): the account's list from the models
 *   route, kept as it is even when empty; on an error only its default.
 * - Any other provider with a curated list: that list, so only tested models
 *   show. Without one: the models route.
 */
export async function listModelsForProvider(
  p: ProviderDetails,
  getProviderModelsFunc: (providerName: string) => Promise<string[]>,
  readCatalog: (providerName: string) => Promise<CatalogRead> = readCodingAgentCatalog
): Promise<ProviderModelsResult> {
  const providerName = p.name;
  const declaredModels = declaredModelsOf(p);
  const live = usesLiveCatalogue(p);

  if (usesCodingAgentCatalog(p)) {
    try {
      const read = await readCatalog(providerName);
      const models = (read.models ?? []).map((row) => row.id).filter(Boolean);
      return {
        provider: p,
        models: models.length > 0 ? models : declaredModels,
        error: null,
        catalog: read,
      };
    } catch (e: unknown) {
      if (declaredModels.length > 0) {
        return { provider: p, models: declaredModels, error: null };
      }
      return {
        provider: p,
        models: null,
        error: `Failed to fetch models for ${providerName}${e instanceof Error ? `: ${e.message}` : ''}`,
      };
    }
  }

  // When a curated known_models list exists, use it exclusively so only
  // tested/supported models are shown (live API includes old deprecated models).
  if (declaredModels.length > 0 && !live) {
    return { provider: p, models: declaredModels, error: null };
  }

  try {
    const models = await getProviderModelsFunc(providerName);
    return { provider: p, models: models || [], error: null };
  } catch (e: unknown) {
    if (live) {
      // Capability metadata also serves saved models; it is not an account catalogue.
      return { provider: p, models: [p.metadata?.default_model].filter(Boolean), error: null };
    }
    return {
      provider: p,
      models: null,
      error: `Failed to fetch models for ${providerName}${e instanceof Error ? `: ${e.message}` : ''}`,
    };
  }
}

/**
 * Fetches models for all active providers in parallel, through
 * {@link listModelsForProvider}.
 */
export async function fetchModelsForProviders(
  activeProviders: readonly ProviderDetails[],
  getProviderModelsFunc: (providerName: string) => Promise<string[]>,
  readCatalog: (providerName: string) => Promise<CatalogRead> = readCodingAgentCatalog
): Promise<ProviderModelsResult[]> {
  return await Promise.all(
    activeProviders.map((p) => listModelsForProvider(p, getProviderModelsFunc, readCatalog))
  );
}

// The daemon returns a usable list while its single CLI request finishes (up to 15 s).
// Only the initial, user-initiated read may force a refresh. Follow-ups join that request.
export async function* providerModelUpdates(
  providers: readonly ProviderDetails[],
  getProviderModels: (name: string) => Promise<string[]>,
  signal: AbortSignal,
  refresh = false
): AsyncGenerator<ProviderModelsResult[]> {
  if (signal.aborted) return;
  let results = await fetchModelsForProviders(providers, getProviderModels, (name) =>
    readCodingAgentCatalog(name, signal, refresh)
  );
  if (signal.aborted) return;
  yield results;

  for (const delay of [500, 1000, 2000, 4000, 4000, 4000]) {
    if (signal.aborted || !results.some((r) => r.catalog?.refreshing)) return;
    await new Promise<void>((resolve) => {
      const finish = () => {
        clearTimeout(timer);
        signal.removeEventListener('abort', finish);
        resolve();
      };
      const timer = setTimeout(finish, delay);
      signal.addEventListener('abort', finish, { once: true });
    });
    if (signal.aborted) return;
    results = await Promise.all(
      results.map(async (current) => {
        if (!current.catalog?.refreshing) return current;
        const next = await listModelsForProvider(current.provider, getProviderModels, (name) =>
          readCodingAgentCatalog(name, signal)
        );
        // A transport failure must not replace a usable account list with the static fallback.
        return next.catalog ? next : current;
      })
    );
    if (signal.aborted) return;
    yield results;
  }
}
