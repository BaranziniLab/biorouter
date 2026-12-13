/**
 * A daemon and an Electron bridge for census 12 (`settings/settingsRegistryCensus.test.tsx`), so
 * Settings and the Models page render the rows drawn only from daemon answers: the Models page's
 * rows and dialogs, Speech models and the dictation, dictionary and history rows, usage limits, privacy, memory, the
 * Copilot setup check, an extension's tool rules and the Configuration editor.
 *
 * Every answer is shaped as the route answers it (the generated types say which). A request this
 * daemon does not know is answered 404 and recorded in `unanswered`, so a census run can say what
 * a new row asked for; the census does not fail on it, it fails when a row that should render
 * does not.
 */
import { vi } from 'vitest';
import type {
  ConfigResponse,
  ExtensionResponse,
  DictationHistorySettings,
  DictionarySettings,
  LlamaCppStatusResponse,
  MemoryInventoryResponse,
  ModelRow,
  ModelStatus,
  PricingResponse,
  PrivacyDisclosureResponse,
  ProviderDetails,
  ToolInfo,
  UsageGroup,
  UsageReportResponse,
  UsageSummaryResponse,
  UsageTotals,
} from '../api';
import { speechStatus } from '../components/dictation/dictationTestKit';
import { scan, settings as dictionarySettings } from '../components/dictionary/dictionaryTestKit';
import { historySettings } from '../components/dictionary/history/historyTestKit';

/** The states a census case renders its pages in. */
export interface CensusDaemonState {
  /** Dictation history kept (`keep_history`), so its second row shows. */
  history: boolean;
  /** Managed policy in force (dictation, dictionary and the managed-policy notes). */
  managed: boolean;
}

export interface CensusDaemon {
  fetch: (input: string | URL | Request, init?: RequestInit) => Promise<Response>;
  /** `METHOD /path` of every request this daemon had no answer for. */
  unanswered: Set<string>;
  /** `METHOD /path` of every request it answered. */
  answered: Set<string>;
}

const allowed = { allowed: true, reason: null };
const refusedByPolicy = { allowed: false, reason: 'MSG-POLICY' };

const PROVIDER: ProviderDetails = {
  name: 'anthropic',
  is_configured: true,
  provider_type: 'Preferred',
  resolved_tier: 'public',
  metadata: {
    name: 'anthropic',
    display_name: 'Anthropic',
    description: 'Claude models',
    default_model: 'claude-sonnet-4-5',
    known_models: [{ name: 'claude-sonnet-4-5', context_limit: 200_000 }],
    model_doc_link: 'https://docs.anthropic.com',
    config_keys: [{ name: 'ANTHROPIC_API_KEY', required: true, secret: true }],
    tier: 'public',
  },
} as ProviderDetails;

/**
 * The configuration a census daemon holds; `/config/read` answers from it, and the Configuration
 * editor draws a row for each key, so the entries whose only control is that editor (the
 * certificate paths, the Llama Server program) are drawn with their ids.
 */
function configFor(): Record<string, unknown> {
  return {
    BIOROUTER_PROVIDER: 'anthropic',
    BIOROUTER_MODEL: 'claude-sonnet-4-5',
    BIOROUTER_MODE: 'smart_approve',
    BIOROUTER_MAX_TURNS: 1000,
    BIOROUTER_WORKER_PROVIDER: 'anthropic',
    BIOROUTER_WORKER_MODEL: 'claude-sonnet-4-5',
    BIOROUTER_CA_CERT_PATH: '/etc/ssl/lab-ca.pem',
    BIOROUTER_CLIENT_CERT_PATH: '/Users/person/.ssl/client.pem',
    BIOROUTER_LLAMACPP_BIN: '/opt/llama.cpp/llama-server',
  };
}

/** Two enabled capabilities, so their switches are live and Permission rules lists one. */
const EXTENSIONS = {
  extensions: [
    {
      type: 'builtin',
      name: 'developer',
      description: 'Edit files and run commands.',
      enabled: true,
    },
    {
      type: 'builtin',
      name: 'computercontroller',
      description: 'Biorouter Copilot.',
      enabled: true,
    },
  ],
  warnings: [],
} satisfies ExtensionResponse;

/** The Developer capability's tools, as Permission rules lists them for one extension. */
const TOOLS: ToolInfo[] = [
  {
    name: 'developer__shell',
    description: 'Run a command.',
    parameters: ['command'],
    permission: 'ask_before',
  },
  {
    name: 'developer__text_editor',
    description: 'View and edit files.',
    parameters: ['path', 'command'],
    permission: null,
  },
];

/** Biorouter Copilot's readiness, as "Check setup" reads it. */
const COPILOT_SETUP = {
  status: 'ready',
  runtime_version: '0.1.0',
  target: 'aarch64-apple-darwin',
  executable:
    '/Applications/Biorouter.app/Contents/Resources/computer-use/Biorouter Copilot.app/Contents/MacOS/engine',
  app_bundle: '/Applications/Biorouter.app/Contents/Resources/Biorouter Copilot.app',
  permissions: { accessibility: true, screen_recording: true },
  desktop_available: true,
  capture_available: true,
};

/**
 * A speech model that is not installed and too slow for this computer, so its Install asks first
 * (the install confirmation), beside the installed one (whose Remove asks too).
 */
const SLOW_SPEECH_MODEL = {
  id: 'whisper-large-v3-turbo-q5_0',
  display_name: 'Whisper large-v3 turbo',
  installed: false,
  bytes: 574_041_195,
  location: 'user',
  superseded: false,
  suitability: 'too_slow',
  recommended: false,
} as const;

function dictationStatusFor(state: CensusDaemonState) {
  const status = speechStatus(
    state.managed
      ? {
          policy: {
            managed: true,
            enabled: allowed,
            capture: allowed,
            install: refusedByPolicy,
            external_engine: allowed,
            dictionary: allowed,
            agent_writes: refusedByPolicy,
            allowed_models: ['whisper-small.en-q8_0'],
          },
        }
      : {},
    {}
  );
  return { ...status, models: [...status.models, SLOW_SPEECH_MODEL] };
}

const LLAMACPP = {
  catalog: [
    {
      name: 'qwen3.8-27b',
      display_name: 'Qwen3.8 27B',
      description: 'A dense 27B model. Runs on 32 GB of memory.',
      family: 'qwen',
      hf_spec: 'ggml-org/Qwen3.8-27B-GGUF:Q4_K_M',
      active_params_b: 27,
      context_limit: 262_144,
      download_size: '19 GB',
      download_source: 'huggingface',
      download_status: 'downloaded',
      downloaded: true,
      fallback_download_status: 'not_downloaded',
      fallback_downloaded: false,
      is_default: true,
      min_gpu_memory_gib: 32,
      recommended_gpu_memory_gib: 48,
      official_url: 'https://huggingface.co/ggml-org/Qwen3.8-27B-GGUF',
      speed_hint: 'about 18 words a second',
      suitability_message: 'Suits this computer.',
      suitability_status: 'suitable',
      suitable: true,
    },
  ],
  sidecar: { build: 'b12977', state: 'stopped' },
  decision: {
    catalog: [],
    sidecar: { build: 'b12977', state: 'stopped', downloading: false },
  },
  system: {
    accelerator_memory_kind: 'unified',
    default_context_size: 65_536,
    model_cache_dir: '/Users/person/.ollama/models',
    model_cache_layout: 'ollama',
    os: 'macos',
    total_memory_gib: 64,
  },
} satisfies LlamaCppStatusResponse;

const MEMORY = {
  global: {
    categories: [
      {
        name: 'preferences',
        revision: 'r1',
        size_bytes: 40,
        modified: 1_796_000_000,
        entries: [{ content: 'Prefers short answers.', digest: 'd1', index: 0, tags: [] }],
      },
    ],
    exists: true,
    path: '/Users/person/.config/biorouter/memory',
    scope: 'global',
  },
  local: null,
} satisfies MemoryInventoryResponse;

const DISCLOSURE = {
  acknowledged: true,
  long: 'A public model is hosted outside your institution.',
  settings: 'Your chats with public models leave this computer.',
  settings_title: 'Public models',
  short: 'This model is hosted outside your institution.',
  title_template: '{model} is a public model',
} satisfies PrivacyDisclosureResponse;

const TOTALS = {
  inputTokens: 900,
  outputTokens: 100,
  totalTokens: 1000,
  cost: 1.25,
  costExcludesCache: false,
  hasUnpriced: false,
  turns: 4,
} satisfies UsageTotals;

const USAGE_SUMMARY = {
  month: '2026-12',
  monthToDate: TOTALS,
  allTime: TOTALS,
  monthlyNear: false,
  monthlyReached: false,
  monthlyDollarLimit: 50,
  defaultSessionDollarLimit: 5,
} satisfies UsageSummaryResponse;

const usageReport = (group: UsageGroup): UsageReportResponse => ({
  from: 1_796_112_000,
  to: 1_796_549_503,
  group,
  rows: [{ ...TOTALS, date: '2026-12-05', modelId: 'claude-sonnet-4-5', provider: 'anthropic' }],
});

type Answer = { status?: number; body: unknown };

/** One set-up model of each kind, so the Models page has a row in every section. */
const MODEL_ROWS: ModelRow[] = [
  {
    id: 'chat/anthropic',
    target: { kind: 'chat', provider: 'anthropic' },
    display_name: 'Anthropic',
    model: 'claude-sonnet-4-5',
    local: false,
    state: 'not_checked',
    tier: 'public',
    destination: {
      default: { kind: 'default' },
      host: 'api.anthropic.com',
      key_names: ['ANTHROPIC_API_KEY'],
    },
  },
  {
    id: 'decision/baseten_decision/census/classifier',
    target: { kind: 'decision', provider: 'baseten_decision', model: 'census/classifier' },
    display_name: 'Census classifier',
    local: false,
    state: 'not_checked',
    tier: 'public',
    destination: {
      default: { kind: 'default' },
      host: 'inference.baseten.co',
      key_names: ['BASETEN_API_KEY'],
    },
  },
  {
    id: 'speech/whisper-small.en-q8_0',
    target: { kind: 'speech', provider: 'dictation', model: 'whisper-small.en-q8_0' },
    display_name: 'Whisper small.en (Light)',
    local: true,
    state: 'not_checked',
    tier: 'private',
  },
];

/** The census daemon: answers the routes Settings and the Models page read, records the rest. */
export function censusDaemon(state: CensusDaemonState): CensusDaemon {
  const unanswered = new Set<string>();
  const answered = new Set<string>();
  const config = configFor();

  const route = async (method: string, url: URL, body: unknown): Promise<Answer | null> => {
    const path = url.pathname;
    const key = `${method} ${path}`;
    switch (key) {
      case 'GET /config':
        return { body: { config } satisfies ConfigResponse };
      case 'POST /config/read': {
        const wanted = (body as { key?: string } | null)?.key ?? '';
        return { body: wanted in config ? config[wanted] : null };
      }
      case 'GET /config/extensions':
        return { body: EXTENSIONS };
      case 'GET /agent/tools':
        return { body: url.searchParams.get('extension_name') === 'developer' ? TOOLS : [] };
      case 'GET /agent/computer_use/setup':
        return { body: COPILOT_SETUP };
      case 'GET /config/providers':
        return { body: [PROVIDER] };
      case 'GET /models/status':
        return { body: { rows: MODEL_ROWS } satisfies ModelStatus };
      case 'GET /llamacpp/status':
        return { body: LLAMACPP };
      case 'GET /memory/inventory':
        return { body: MEMORY };
      case 'GET /privacy/disclosure':
        return { body: DISCLOSURE };
      case 'GET /skills/catalog':
        return { body: { skills: [], bundles: [], roots: [] } };
      case 'GET /catalog/changes':
        return { body: { revision: 1, changes: [] } };
      case 'GET /usage/summary':
        return { body: USAGE_SUMMARY };
      case 'GET /usage/report':
        return { body: usageReport((url.searchParams.get('group') ?? 'day') as UsageGroup) };
      case 'GET /dictation/status':
        return { body: dictationStatusFor(state) };
      case 'GET /dictionary/settings':
        return {
          body: dictionarySettings({
            suggest_from_chats: true,
            learn_from_chats: true,
          }) satisfies DictionarySettings,
        };
      case 'GET /dictionary/suggestions/scan':
        return { body: scan({ state: 'idle', chats_read: 4, chats_total: 4 }) };
      case 'POST /config/pricing':
        return { body: { pricing: [], source: 'census' } satisfies PricingResponse };
      case 'GET /dictation/history/settings':
        return {
          body: historySettings({ keep_history: state.history }) satisfies DictationHistorySettings,
        };
      default:
        return null;
    }
  };

  const fetch = vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
    const request = input instanceof Request ? input : null;
    const url = new URL(
      typeof input === 'string' ? input : input instanceof URL ? input.href : input.url,
      'http://localhost'
    );
    const method = (init?.method ?? request?.method ?? 'GET').toUpperCase();
    let body: unknown = null;
    const raw = init?.body ?? (request ? await request.clone().text() : null);
    if (typeof raw === 'string' && raw) {
      try {
        body = JSON.parse(raw);
      } catch {
        body = raw;
      }
    }
    const answer = await route(method, url, body);
    if (!answer) {
      unanswered.add(`${method} ${url.pathname}`);
      return new Response(JSON.stringify({ message: 'not in the census daemon' }), {
        status: 404,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    answered.add(`${method} ${url.pathname}`);
    return new Response(JSON.stringify(answer.body), {
      status: answer.status ?? 200,
      headers: { 'Content-Type': 'application/json' },
    });
  });

  return { fetch, unanswered, answered };
}
