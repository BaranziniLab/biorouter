import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProviderDetails, ProviderTier } from '../../../api';
import ProviderCatalog, {
  AGENT_PROBE_WAIT_MS,
  defaultCatalogTab,
  tabFromHint,
} from './ProviderCatalog';
import { getOrderedProviderGroups } from './providerOrdering';
import { catalogCopy, customProviderCopy, providerPageCopy, providerRowSummary } from './copy';
import { ACCOUNT_NAME_RULE } from './accountName';
import { agentCopy } from '../../onboarding/copy';
import { __resetDisclosureStoreForTests } from '../../privacy/disclosureCopy';
import type { CodingAgentAuth, CodingAgentAvailability } from '../../onboarding/codingAgentStatus';
import { menuKeys } from '../../../test/menuKeys';

const mocks = vi.hoisted(() => ({
  getPrivacyDisclosure: vi.fn(),
  ackPrivacyDisclosure: vi.fn(),
  fetchCodingAgentStatus: vi.fn(),
  upsert: vi.fn(),
  checkProvider: vi.fn(),
  read: vi.fn(),
  getCustomProvider: vi.fn(),
  listProviderProfiles: vi.fn(),
  renameProviderAccount: vi.fn(),
  getSetupFields: vi.fn(),
  deleteProviderProfile: vi.fn(),
  updateCustomProvider: vi.fn(),
  createCustomProvider: vi.fn(),
  removeCustomProvider: vi.fn(),
  previewProviderSecret: vi.fn(),
  removeConfig: vi.fn(),
  readConfig: vi.fn(),
  codingAgentAccounts: vi.fn(),
  codingAgentAccountStatus: vi.fn(),
  signOutProviderAccount: vi.fn(),
}));

vi.mock('../../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPrivacyDisclosure: mocks.getPrivacyDisclosure,
  ackPrivacyDisclosure: mocks.ackPrivacyDisclosure,
  // The configure form's submit handler validates the saved keys through it.
  checkProvider: mocks.checkProvider,
  getCustomProvider: mocks.getCustomProvider,
  listProviderProfiles: mocks.listProviderProfiles,
  renameProviderAccount: mocks.renameProviderAccount,
  // The account form reads its one difference line (a second account's own key) from it.
  getSetupFields: mocks.getSetupFields,
  deleteProviderProfile: mocks.deleteProviderProfile,
  updateCustomProvider: mocks.updateCustomProvider,
  createCustomProvider: mocks.createCustomProvider,
  removeCustomProvider: mocks.removeCustomProvider,
  previewProviderSecret: mocks.previewProviderSecret,
  removeConfig: mocks.removeConfig,
  readConfig: mocks.readConfig,
  // The account rows' state line (Claude Code and Codex accounts), from the daemon's cache.
  codingAgentAccounts: mocks.codingAgentAccounts,
  // An account's own dialog reads that one account now.
  codingAgentAccountStatus: mocks.codingAgentAccountStatus,
  signOutProviderAccount: mocks.signOutProviderAccount,
}));
// The configure modal asks which provider is bound before offering "Remove".
vi.mock('../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    getCurrentModelAndProvider: async () => ({ provider: 'versa_azure', model: 'm' }),
  }),
}));
// A successful save opens the model picker; what it shows is its own suite's
// business (`SwitchModelModal.*.test.tsx`), not this one's.
// It does show which provider it opens on, since the catalog decides that.
vi.mock('../models/subcomponents/SwitchModelModal', () => ({
  SwitchModelModal: ({ initialProvider }: { initialProvider?: string | null }) => (
    <div data-testid="switch-model-modal" data-initial-provider={initialProvider ?? ''} />
  ),
}));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));
vi.mock('../../onboarding/codingAgentStatus', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  fetchCodingAgentStatus: mocks.fetchCodingAgentStatus,
}));
// `useCodingAgents` writes the provider selection through `useConfig`, so the
// catalog now needs the config context that `ProviderGrid` never touched.
vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({
    upsert: mocks.upsert,
    read: mocks.read,
    getProviders: vi.fn(async () => []),
  }),
  usePrivacyTiersEnabled: () => true,
}));
// The real dock wires xterm and the terminal:create IPC, neither of which exists
// in jsdom. Every other suite in the repo mocks it the same way.
vi.mock('../../InAppTerminalDock', () => ({
  default: () => <div data-testid="in-app-terminal-dock" />,
}));
// The Local tab mounts `OllamaInlineCard`, whose mount effect calls
// `checkOllamaStatus()` -> `fetch('http://127.0.0.1:11434/api/tags')`. Left
// un-mocked that is a REAL request to whatever the developer is running: with
// `ollama serve` up it resolves `isRunning: true`, takes the branch at
// OllamaInlineCard.tsx:39, fires a second request for `hasModel()`, and lands two
// more state updates after the test body. CI, where nothing listens on 11434,
// takes neither. Reporting "not running" is what CI sees, so that is what every
// machine should see. App.test.tsx, App.routing.test.tsx and
// LocalModelInventory.test.tsx already mock this module; this suite did not.
vi.mock('../../../utils/ollamaDetection', () => ({
  DEFAULT_OLLAMA_HOST: 'http://127.0.0.1:11434',
  // The card asks the daemon (`/ollama/recommended`) for its models and host
  // through this module, so mocking it here keeps that request off the wire too.
  getOllamaSetup: vi.fn(async () => ({
    recommendations: {
      models: [
        {
          tag: 'qwen3.8:27b',
          display_name: 'Qwen3.8 27B',
          approx_download_gb: 18,
          is_default: true,
        },
      ],
      default_model: 'qwen3.8:27b',
      min_memory_gib: 32,
      memory_gib: 64,
      memory_kind: 'apple_unified',
      suitability: 'suitable',
      suitability_message: '',
      base_url: 'http://localhost:11434/',
      host_configured: false,
      tier: 'private',
    },
    host: 'http://127.0.0.1:11434',
    reachable: true,
    private: true,
  })),
  getOllamaReadiness: vi.fn(async () => ({
    base_url: 'http://localhost:11434/',
    reachable: false,
    models: [],
    error: null,
    context_window: null,
  })),
  getOllamaModels: vi.fn(async () => []),
  hasModel: vi.fn(async () => false),
  sameOllamaTag: (a: string, b: string) => a === b,
  pullOllamaModel: vi.fn(async () => ({ ok: false, error: 'not in this test' })),
  deleteOllamaModel: vi.fn(async () => false),
  pollForOllama: vi.fn(() => () => {}),
  getOllamaDownloadUrl: () => 'https://ollama.com/download',
}));

type Backend = {
  tier?: ProviderTier;
  runs_locally?: boolean;
  institutions?: { id: string; display_name?: string | null }[];
  affiliation?: ProviderDetails['affiliation'];
  resolved_tier?: ProviderTier | null;
  is_configured?: boolean;
  unavailable_reason?: string | null;
};

function provider(name: string, backend: Backend = {}, display = name): ProviderDetails {
  return {
    name,
    is_configured: backend.is_configured ?? true,
    provider_type: 'Builtin',
    affiliation: backend.affiliation,
    resolved_tier: backend.resolved_tier ?? null,
    unavailable_reason: backend.unavailable_reason ?? null,
    metadata: {
      config_keys: [],
      default_model: '',
      description: '',
      display_name: display,
      known_models: [],
      model_doc_link: '',
      name,
      tier: backend.tier ?? 'public',
      runs_locally: backend.runs_locally ?? false,
      institutions: backend.institutions ?? [],
    },
  } as ProviderDetails;
}

const UCSF = [{ id: 'ucsf', display_name: 'UCSF' }];
const PRIVATE_REMOTE = { tier: 'private' as ProviderTier, runs_locally: false };
const PRIVATE_LOCAL = { tier: 'private' as ProviderTier, runs_locally: true };

const agent = (
  kind: 'claude_code' | 'codex',
  auth: CodingAgentAuth,
  over: Partial<CodingAgentAvailability> = {}
): CodingAgentAvailability => ({
  kind,
  providerId: kind,
  displayName: kind === 'codex' ? 'Codex' : 'Claude Code',
  path: null,
  version: null,
  auth,
  loginCommand: `${kind} auth login`,
  installHint: `install ${kind}`,
  ...over,
});

/**
 * ⚠ **Radix's `TabsTrigger` activates on `mousedown`, not on a synthetic
 * `click`.** A `fireEvent.click` alone leaves the panel untouched — and because
 * an unopened panel renders nothing, every assertion after it quietly tests
 * whichever tab happened to be open, passing or failing for the wrong reason.
 */
const clickTab = (key: 'local' | 'institutional' | 'commercial') => {
  const trigger = screen.getByTestId(`catalog-tab-${key}`);
  fireEvent.mouseDown(trigger);
  fireEvent.click(trigger);
};

const openTab = () =>
  ['local', 'institutional', 'commercial'].find(
    (key) => screen.getByTestId(`catalog-tab-${key}`).getAttribute('data-state') === 'active'
  );

beforeEach(() => {
  vi.clearAllMocks();
  mocks.read.mockResolvedValue(null);
  mocks.listProviderProfiles.mockResolvedValue({});
  mocks.getSetupFields.mockResolvedValue({ data: { difference: null } });
  mocks.codingAgentAccounts.mockResolvedValue({ data: { accounts: [] } });
  mocks.codingAgentAccountStatus.mockImplementation(
    async ({ path }: { path: { account: string } }) => ({
      data: {
        account: path.account,
        provider: path.account.split('@')[0],
        displayName: path.account,
        main: false,
        state: 'not_signed_in',
        loginCommand: `biorouter models profile login ${path.account}`,
      },
    })
  );
  __resetDisclosureStoreForTests();
  mocks.fetchCodingAgentStatus.mockResolvedValue({ agents: [] });
  mocks.getPrivacyDisclosure.mockResolvedValue({
    data: { title_template: '{provider}', long: 'L', short: 'S', acknowledged: true },
  });
});

/**
 * The default-tab rule, as a pure function.
 *
 * ⚠ Tested here rather than only through the rendered catalog, because the
 * interesting clauses are the ones that need a *combination* of state — a
 * configured provider that is also an agent, an empty computed tab — and driving
 * each of those through a mount would take five renders to say what five
 * assertions say.
 */
describe('defaultCatalogTab', () => {
  const groups = (rows: ProviderDetails[]) => getOrderedProviderGroups(rows);
  const rows = [
    provider('llamacpp', PRIVATE_LOCAL),
    provider('versa_azure', { ...PRIVATE_REMOTE, institutions: UCSF }),
    provider('anthropic'),
    provider('claude_code', {}, 'Claude Code'),
  ];

  it('opens the tab holding the provider that is already bound', () => {
    expect(
      defaultCatalogTab({
        groups: groups(rows),
        configuredProvider: 'versa_azure',
        hasSubscriptionReadyAgent: false,
      })
    ).toBe('institutional');
  });

  it('opens Public when a coding agent is signed in on a subscription and nothing is bound', () => {
    expect(
      defaultCatalogTab({
        groups: groups(rows),
        configuredProvider: null,
        hasSubscriptionReadyAgent: true,
      })
    ).toBe('commercial');
  });

  it('opens Local otherwise', () => {
    expect(
      defaultCatalogTab({
        groups: groups(rows),
        configuredProvider: null,
        hasSubscriptionReadyAgent: false,
      })
    ).toBe('local');
  });

  /**
   * ⚠ **The bound provider outranks the ready agent**, and the fixture makes the
   * two disagree on purpose. A rule that checked the agent first would drag a
   * user who works on Versa every day onto Public because a `claude` binary
   * happens to be signed in on the machine.
   */
  it('prefers the bound provider over a ready agent', () => {
    expect(
      defaultCatalogTab({
        groups: groups(rows),
        configuredProvider: 'llamacpp',
        hasSubscriptionReadyAgent: true,
      })
    ).toBe('local');
  });

  it('lets a route hint override every computed default, in either spelling', () => {
    for (const hint of ['public', 'commercial', 'PUBLIC ']) {
      expect(
        defaultCatalogTab({
          groups: groups(rows),
          configuredProvider: 'versa_azure',
          hasSubscriptionReadyAgent: false,
          routeHint: hint,
        })
      ).toBe('commercial');
    }
    expect(tabFromHint('nonsense')).toBeNull();
    expect(tabFromHint(undefined)).toBeNull();
  });

  /**
   * ⚠ Reachable, not hypothetical: a build with no local providers at all sends
   * every unconfigured user to an empty Local tab under the rule above.
   */
  it('falls to the first non-empty tab rather than opening an empty one', () => {
    expect(
      defaultCatalogTab({
        groups: groups([provider('anthropic')]),
        configuredProvider: null,
        hasSubscriptionReadyAgent: false,
      })
    ).toBe('commercial');
  });

  /** …but an explicit hint still wins, even when it names an empty tab. */
  it('honours a hint at an empty tab, because a CTA said to go there', () => {
    expect(
      defaultCatalogTab({
        groups: groups([provider('anthropic')]),
        configuredProvider: null,
        hasSubscriptionReadyAgent: false,
        routeHint: 'institutional',
      })
    ).toBe('institutional');
  });
});

describe('ProviderCatalog — institutions', () => {
  /**
   * ⚠ **The heading is the daemon's word, not ours.** The fixture's display name
   * is deliberately not "UCSF": a catalog that printed a literal would pass with
   * the real payload and fail here, which is the only way to tell the two apart.
   */
  it('heads each institution group with the display name the daemon sent', () => {
    render(
      <ProviderCatalog
        providers={[
          provider('versa_azure', {
            ...PRIVATE_REMOTE,
            institutions: [{ id: 'ucsf', display_name: 'Fictional University' }],
          }),
        ]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    expect(screen.getByText('Fictional University')).toBeInTheDocument();
  });

  it('renders the real UCSF payload as UCSF, holding both Versa rows', () => {
    render(
      <ProviderCatalog
        providers={[
          provider('versa_azure', { ...PRIVATE_REMOTE, institutions: UCSF }, 'Versa API Azure'),
          provider('versa_bedrock', { ...PRIVATE_REMOTE, institutions: UCSF }, 'Versa API Bedrock'),
        ]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    const group = screen.getByTestId('catalog-section-ucsf');
    expect(group).toHaveTextContent('UCSF');
    expect(group).toHaveTextContent('Versa API Azure');
    expect(group).toHaveTextContent('Versa API Bedrock');
    expect(screen.queryByTestId('catalog-section-unaffiliated')).toBeNull();
  });

  /**
   * The instance-resolved affiliation outranks the shipped metadata. ⚠ A
   * fallback written as a *preference* would keep the institution's name on a
   * gateway the daemon has already repointed and demoted.
   */
  it('drops the group when a resolved instance names no institution', () => {
    render(
      <ProviderCatalog
        providers={[
          provider('versa_azure', {
            ...PRIVATE_REMOTE,
            institutions: UCSF,
            resolved_tier: 'private',
            affiliation: { kind: 'unstated', institutions: [] },
          }),
        ]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    expect(screen.queryByTestId('catalog-section-ucsf')).toBeNull();
    expect(screen.getByTestId('catalog-section-unaffiliated')).toBeInTheDocument();
  });

  /**
   * The decision providers `GET /config/providers` serves (`baseten_decision`,
   * `ollama_decision`) are not chat providers needing setup: no row, no Configure, no Use. The
   * tab their tier puts them in says where they are instead, in Settings only.
   */
  it('shows no row for a decision provider, and says where decision models are', () => {
    const providers = [
      provider('baseten'),
      provider('baseten_decision', { is_configured: false }, 'Baseten decision models'),
      provider('ollama', PRIVATE_LOCAL, 'Ollama'),
      provider('ollama_decision', PRIVATE_LOCAL, 'Ollama decision models'),
    ];
    render(<ProviderCatalog providers={providers} mode="settings" configuredProvider={null} />);

    clickTab('local');
    expect(screen.queryByText('Ollama decision models', { exact: true })).toBeNull();
    const local = screen.getByTestId('catalog-decision-models-local');
    expect(local).toHaveTextContent(catalogCopy.decisionModels(['Ollama decision models']));
    expect(
      within(local).getByRole('button', { name: `About ${catalogCopy.decisionModelsLabel}` })
    ).toBeInTheDocument();

    clickTab('commercial');
    expect(
      screen.queryByRole('button', {
        name: /(Set up|Configure|Use) Baseten decision models/,
      })
    ).toBeNull();
    expect(screen.queryByText('Baseten decision models', { exact: true })).toBeNull();
    expect(screen.getByTestId('catalog-decision-models-commercial')).toHaveTextContent(
      catalogCopy.decisionModels(['Baseten decision models'])
    );
    expect(screen.queryByTestId('catalog-decision-models-local')).toBeNull();
  });

  it('says nothing about decision models on first run', () => {
    render(
      <ProviderCatalog
        providers={[provider('ollama_decision', PRIVATE_LOCAL, 'Ollama decision models')]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    clickTab('local');
    expect(screen.queryByTestId('catalog-decision-models-local')).toBeNull();
    expect(screen.queryByText('Ollama decision models', { exact: true })).toBeNull();
  });

  it('always explains where other institutions come from', () => {
    render(<ProviderCatalog providers={[]} mode="settings" configuredProvider={null} />);
    clickTab('institutional');
    const note = screen.getByTestId('other-institutions-note');
    expect(note).toHaveTextContent(/recognizes its endpoint as private/i);
    // Case-sensitive on purpose: this used to be `/Add Custom Provider/i`,
    // which kept passing when the control was renamed to sentence case — so
    // it was asserting the words, not that the note names the real label.
    expect(note).toHaveTextContent('Add custom provider');
  });
});

describe('ProviderCatalog — AI agents', () => {
  const withAgents = (agents: CodingAgentAvailability[]) => {
    mocks.fetchCodingAgentStatus.mockResolvedValue({ agents });
    return render(
      <ProviderCatalog
        providers={[
          provider('claude_code', {}, 'Claude Code'),
          provider('codex', {}, 'Codex'),
          provider('anthropic', {}, 'Anthropic'),
        ]}
        mode="settings"
        configuredProvider={null}
      />
    );
  };

  // The ready pill is not in this table: on a CONFIGURED agent it would be the same news as
  // "Configured" (see 'says one status'), so it is asserted on a row that is not set up yet.
  it.each([
    ['not_installed', 'Not installed'],
    ['signed_out', 'Installed · not signed in'],
    ['signed_in_with_api_key', 'Signed in with an API key'],
  ] as const)('renders the %s pill on the agent row', async (state, label) => {
    withAgents([agent('claude_code', { state } as CodingAgentAuth)]);
    clickTab('commercial');
    expect(await screen.findByText(label)).toBeInTheDocument();
  });

  it('invites setup with the ready pill on an agent that is not configured yet', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue({
      agents: [agent('claude_code', { state: 'signed_in_subscription' })],
    });
    render(
      <ProviderCatalog
        providers={[provider('claude_code', { is_configured: false }, 'Claude Code')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('commercial');
    const row = await screen.findByTestId('provider-card-claude_code');
    expect(
      await within(row).findByText('Ready · signed in on your subscription')
    ).toBeInTheDocument();
    expect(within(row).queryByText('Configured')).toBeNull();
  });

  it('renders the indeterminate pill and its detail', async () => {
    withAgents([agent('claude_code', { state: 'indeterminate', detail: 'probe exploded' })]);
    clickTab('commercial');
    expect(await screen.findByText('Status unclear')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('provider-row-toggle-claude_code'));
    expect(screen.getByTestId('coding-agent-detail-claude_code')).toHaveTextContent(
      'probe exploded'
    );
  });

  /**
   * ⚠ **Fetched ONCE.** `GET /coding_agents/status` spawns both vendor CLIs, so
   * the probe is mounted at the catalog rather than at each row — two rows and a
   * tab change must not become three probes, and a timer must never appear.
   */
  it('probes the vendor CLIs once, not per row and not on a timer', async () => {
    vi.useFakeTimers();
    try {
      withAgents([
        agent('claude_code', { state: 'signed_in_subscription' }),
        agent('codex', { state: 'signed_out' }),
      ]);
      await vi.advanceTimersByTimeAsync(60_000);
      clickTab('local');
      clickTab('commercial');
      await vi.advanceTimersByTimeAsync(60_000);
      expect(mocks.fetchCodingAgentStatus).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('re-probes exactly once when the user asks it to', async () => {
    withAgents([agent('claude_code', { state: 'signed_out' })]);
    clickTab('commercial');
    fireEvent.click(await screen.findByTestId('provider-row-toggle-claude_code'));
    fireEvent.click(screen.getByTestId('coding-agent-recheck-claude_code'));
    await waitFor(() => expect(mocks.fetchCodingAgentStatus).toHaveBeenCalledTimes(2));
  });

  /**
   * F6 of the 2026-09-10 provider QA run, as the renderer can reproduce it: the
   * row read "Codex · Not installed" and "✓ Configured" on one line.
   *
   * The check is `is_configured`, and the daemon no longer grants it to a coding
   * agent whose CLI does not resolve — but the catalog reads the provider list
   * once, when the page opens. Here the list was read while Codex was installed;
   * the CLI is then removed and "Check again" says so. Unless the re-check also
   * re-reads the list, the stale check sits beside the fresh pill.
   */
  it('drops the Configured check when a re-check finds the CLI gone', async () => {
    const NOT_INSTALLED = 'Codex is not installed, or is not on a path Biorouter searches';
    mocks.fetchCodingAgentStatus
      .mockResolvedValueOnce({ agents: [agent('codex', { state: 'signed_in_subscription' })] })
      .mockResolvedValueOnce({ agents: [agent('codex', { state: 'not_installed' })] });

    function CatalogWithLiveList() {
      const [rows, setRows] = useState([provider('codex', {}, 'Codex')]);
      return (
        <ProviderCatalog
          providers={rows}
          mode="settings"
          configuredProvider={null}
          // What the daemon serves once the CLI is gone.
          refreshProviders={() =>
            setRows([
              provider(
                'codex',
                { is_configured: false, unavailable_reason: NOT_INSTALLED },
                'Codex'
              ),
            ])
          }
        />
      );
    }

    render(<CatalogWithLiveList />);
    clickTab('commercial');
    const row = await screen.findByTestId('provider-card-codex');
    // The row opens only once the probe has been read, so the probe is in before the status is.
    fireEvent.click(await screen.findByTestId('provider-row-toggle-codex'));
    // One status: a configured, ready agent says "Configured" and nothing else.
    expect(within(row).getByText('Configured')).toBeInTheDocument();
    expect(within(row).queryByText('Ready · signed in on your subscription')).toBeNull();

    fireEvent.click(screen.getByTestId('coding-agent-recheck-codex'));

    await within(row).findByText('Not installed');
    await waitFor(() => expect(within(row).queryByText('Configured')).toBeNull());
  });

  // The other half: the mount probe must not re-read a list the page fetched
  // at the same moment, or opening the catalog costs two provider sweeps.
  it('re-reads the provider list only on an explicit re-check', async () => {
    const refreshProviders = vi.fn();
    mocks.fetchCodingAgentStatus.mockResolvedValue({
      agents: [agent('codex', { state: 'not_installed' })],
    });
    render(
      <ProviderCatalog
        providers={[provider('codex', { is_configured: false }, 'Codex')]}
        mode="settings"
        configuredProvider={null}
        refreshProviders={refreshProviders}
      />
    );
    clickTab('commercial');
    await screen.findByText('Not installed');
    expect(refreshProviders).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('provider-row-toggle-codex'));
    fireEvent.click(screen.getByTestId('coding-agent-recheck-codex'));
    await waitFor(() => expect(refreshProviders).toHaveBeenCalledTimes(1));
  });

  /**
   * The same contradiction from the other side, found by driving the running
   * app: `CODEX_COMMAND` corrected in the configure form. The save re-read the
   * provider list, so the check came back — beside a pill still saying "Not
   * installed" from the probe taken when the path was wrong. A change to an
   * agent's setup has to re-probe as well.
   */
  it('re-probes when an agent’s command key is corrected in the configure form', async () => {
    const NOT_INSTALLED = 'Codex is not installed, or is not on a path Biorouter searches';
    const codexKeys = {
      config_keys: [{ name: 'CODEX_COMMAND', required: true, secret: false, default: 'codex' }],
    };
    const codexRow = (backend: Backend) => {
      const row = provider('codex', backend, 'Codex');
      return { ...row, metadata: { ...row.metadata, ...codexKeys } } as ProviderDetails;
    };
    mocks.checkProvider.mockResolvedValue({ data: {} });
    mocks.upsert.mockResolvedValue(undefined);
    const readyStatus = {
      agents: [
        agent('codex', { state: 'signed_in_subscription' }, { path: '/opt/homebrew/bin/codex' }),
      ],
    };
    mocks.fetchCodingAgentStatus
      .mockResolvedValueOnce({ agents: [agent('codex', { state: 'not_installed' })] })
      .mockResolvedValueOnce(readyStatus)
      .mockResolvedValueOnce(readyStatus);

    function CatalogWithLiveList() {
      const [rows, setRows] = useState([
        codexRow({ is_configured: false, unavailable_reason: NOT_INSTALLED }),
      ]);
      return (
        <ProviderCatalog
          providers={rows}
          mode="settings"
          configuredProvider={null}
          refreshProviders={() => setRows([codexRow({ is_configured: true })])}
        />
      );
    }

    render(<CatalogWithLiveList />);
    clickTab('commercial');
    const row = await screen.findByTestId('provider-card-codex');
    await within(row).findByText('Not installed');

    fireEvent.click(within(row).getByRole('button', { name: catalogCopy.setUpRow('Codex') }));
    fireEvent.click(await screen.findByRole('button', { name: 'Save' }));

    // The corrected command re-probed: the stale "Not installed" is gone, and the ready agent
    // says "Configured" alone.
    await waitFor(() => {
      expect(within(row).getByText('Configured')).toBeInTheDocument();
      expect(within(row).queryByText('Not installed')).toBeNull();
    });
    expect(within(row).queryByText('Ready · signed in on your subscription')).toBeNull();
    expect(mocks.upsert).toHaveBeenCalledWith('CODEX_COMMAND', 'codex', false);
    expect(screen.getByTestId('switch-model-modal')).toBeInTheDocument();
    expect(mocks.fetchCodingAgentStatus).toHaveBeenCalledTimes(3);
  });

  // "Use Codex" saves the command key, which is what makes the daemon report it
  // configured — so the row behind the picker that opens must re-read the list.
  it('re-reads the provider list after "Use" saves an agent’s command key', async () => {
    const refreshProviders = vi.fn();
    mocks.upsert.mockResolvedValue(undefined);
    mocks.fetchCodingAgentStatus.mockResolvedValue({
      agents: [agent('codex', { state: 'signed_in_subscription' })],
    });
    render(
      <ProviderCatalog
        providers={[provider('codex', { is_configured: false }, 'Codex')]}
        mode="settings"
        configuredProvider={null}
        refreshProviders={refreshProviders}
      />
    );
    clickTab('commercial');
    fireEvent.click(await screen.findByTestId('provider-row-toggle-codex'));
    fireEvent.click(await screen.findByTestId('coding-agent-connect-codex'));

    await screen.findByTestId('switch-model-modal');
    expect(refreshProviders).toHaveBeenCalledTimes(1);
    expect(mocks.upsert).toHaveBeenCalledWith('CODEX_COMMAND', 'codex', false);
  });

  /**
   * The control: a usable agent keeps its check, so the case above is not "never show it". And it
   * keeps it ALONE (V4-26): a ready, configured agent used to say "Ready · signed in…" beside
   * "Configured", the same news twice on one row.
   */
  it('says one status on an agent that is ready and configured', async () => {
    withAgents([agent('claude_code', { state: 'signed_in_subscription' })]);
    clickTab('commercial');
    const row = await screen.findByTestId('provider-card-claude_code');
    // The toggle exists only once the probe has been read.
    await screen.findByTestId('provider-row-toggle-claude_code');
    expect(within(row).getByText('Configured')).toBeInTheDocument();
    expect(within(row).queryByText('Ready · signed in on your subscription')).toBeNull();
  });

  // FR-R3-4 (principle 3, one family per line): the daemon's backticked command used to be drawn
  // as a mono run inside a sans line ("Run `biorouter configure` and select copilot"); the line and
  // its tooltip are now one face, and a one-sentence line drops its closing period.
  it('draws a daemon description in one face, without the marks or a closing period', async () => {
    const row = provider('anthropic', {}, 'Anthropic');
    row.metadata.description = 'Uses your own installed `claude` command-line app.';
    render(<ProviderCatalog providers={[row]} mode="settings" configuredProvider={null} />);
    clickTab('commercial');
    const description = await screen.findByTestId('provider-description-anthropic');
    expect(description).toHaveTextContent(/^Uses your own installed claude command-line app$/);
    expect(description.querySelector('code')).toBeNull();
  });

  // FR-R3-4: the rows UCSF users choose from said two clauses each, with "API Key" capitalised and a
  // "+"; GitHub Copilot's told a person to run a CLI its own dialog does not need; Xiaomi MiMo's
  // named an environment variable. Each shows a short line, and the daemon's sentence stays what
  // the row's control is described by.
  it.each([
    [
      'versa_azure',
      'Versa API Azure',
      'institutional',
      'UCSF ChatGPT via Azure OpenAI. API Key only; endpoint and deployment are pre-configured.',
    ],
    [
      'versa_bedrock',
      'Versa API Bedrock',
      'institutional',
      'UCSF Anthropic models via Amazon Bedrock. Access key + secret only; endpoint and region are pre-configured.',
    ],
    [
      'github_copilot',
      'GitHub Copilot',
      'commercial',
      'GitHub Copilot. Run `biorouter configure` and select copilot to set up.',
    ],
    [
      'xiaomi_mimo',
      'Xiaomi MiMo',
      'commercial',
      'Xiaomi MiMo models via an OpenAI-compatible API. Set XIAOMI_MIMO_HOST to your MiMo endpoint.',
    ],
  ] as const)(
    'gives %s a short line and keeps the daemon sentence as its description',
    async (name, display, tab, sentence) => {
      const backend = tab === 'institutional' ? { ...PRIVATE_REMOTE, institutions: UCSF } : {};
      const row = provider(name, backend, display);
      row.metadata.description = sentence;
      render(<ProviderCatalog providers={[row]} mode="settings" configuredProvider={null} />);
      clickTab(tab);
      const line = await screen.findByTestId(`provider-description-${name}`);
      expect(line).toHaveTextContent(providerRowSummary[name]);
      expect(line).not.toHaveTextContent(/pre-configured|biorouter configure|XIAOMI_MIMO_HOST|\+/);
      const action = within(screen.getByTestId(`provider-actions-${name}`)).getByRole('button');
      expect(action).toHaveAccessibleDescription(sentence.replace(/`/g, ''));
    }
  );

  // FR-R1-8: the daemon's sentence ("Uses the Claude subscription you are already signed in to,
  // through your own installed `claude` command. No API key. Requires …") was cut mid-word, with a
  // mono command inside a sans sentence. The row says the plan in one short line; the sentence is
  // its tooltip.
  it('gives an agent row a short line of its own, with the daemon’s sentence in its tooltip', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue({ agents: [] });
    const row = provider('claude_code', {}, 'Claude Code');
    row.metadata.description = 'Uses the Claude subscription, through your own `claude` command.';
    render(<ProviderCatalog providers={[row]} mode="settings" configuredProvider={null} />);
    clickTab('commercial');
    const line = await screen.findByTestId('provider-description-claude_code');
    expect(line).toHaveTextContent(agentCopy.rowSummary('Claude'));
    expect(line.querySelector('code')).toBeNull();
  });

  it('puts the disclosure chevron after the name, so every title starts on one x', async () => {
    withAgents([agent('claude_code', { state: 'signed_out' })]);
    clickTab('commercial');
    const toggle = await screen.findByTestId('provider-row-toggle-claude_code');
    const name = within(toggle).getByText('Claude Code');
    const chevron = toggle.querySelector('.br-provider-chevron');
    expect(chevron).not.toBeNull();
    // The name comes first in the toggle's DOM, and nothing precedes it.
    expect(toggle.querySelector('p, svg')).toBe(name);
    expect(name.compareDocumentPosition(chevron!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(chevron).toHaveAttribute('data-expanded', 'false');
    fireEvent.click(toggle);
    expect(chevron).toHaveAttribute('data-expanded', 'true');
  });

  it('puts the agents ahead of the pinned API providers, in their fixed order', async () => {
    withAgents([
      // Served the "wrong" way round on purpose: the order is the catalog's,
      // not the daemon's response order.
      agent('codex', { state: 'signed_out' }),
      agent('claude_code', { state: 'signed_out' }),
    ]);
    clickTab('commercial');
    await screen.findByTestId('catalog-section-agents');
    const rendered = screen
      .getAllByTestId(/^provider-card-/)
      .map((node) => node.getAttribute('data-testid'));
    expect(rendered).toEqual([
      'provider-card-claude_code',
      'provider-card-codex',
      'provider-card-anthropic',
    ]);
  });
});

describe('ProviderCatalog — modes', () => {
  it('opens a local row into its setup panel in onboarding mode', async () => {
    render(
      <ProviderCatalog
        providers={[
          provider('llamacpp', PRIVATE_LOCAL, 'Llama Server'),
          provider('ollama', PRIVATE_LOCAL, 'Ollama'),
        ]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    // The recommended local provider opens by default; the other does not.
    expect(await screen.findByTestId('provider-row-panel-llamacpp')).toBeInTheDocument();
    expect(screen.queryByTestId('provider-row-panel-ollama')).toBeNull();

    // Each row opens on its own: opening the second leaves the first open, because closing a
    // panel above the clicked row moved that row out from under the pointer (vision FR-R4-2).
    fireEvent.click(screen.getByTestId('provider-row-toggle-ollama'));
    expect(screen.getByTestId('provider-row-panel-ollama')).toBeInTheDocument();
    expect(screen.getByTestId('provider-row-panel-llamacpp')).toBeInTheDocument();
    expect(screen.getByTestId('provider-row-toggle-llamacpp')).toHaveAttribute(
      'aria-expanded',
      'true'
    );

    // And each closes on its own.
    fireEvent.click(screen.getByTestId('provider-row-toggle-llamacpp'));
    expect(screen.queryByTestId('provider-row-panel-llamacpp')).toBeNull();
    expect(screen.getByTestId('provider-row-panel-ollama')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('provider-row-toggle-ollama'));
    expect(screen.queryByTestId('provider-row-panel-ollama')).toBeNull();
  });

  it('leaves local rows as click-to-configure in settings mode', () => {
    render(
      <ProviderCatalog
        providers={[provider('llamacpp', PRIVATE_LOCAL, 'Llama Server')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    expect(screen.queryByTestId('provider-row-toggle-llamacpp')).toBeNull();
    expect(screen.getByTestId('provider-card-llamacpp')).toBeInTheDocument();
  });

  /**
   * ⚠ The institutional setup form is offered only by a row it sets up. A form written for UCSF's
   * Versa endpoints opened from another institution's gateway would ask for the wrong credentials
   * and bind the wrong gateway.
   *
   * FR-R1-6 / FR-S-6: the ROW is the selector. The tab used to list the two Versa rows (which
   * opened the Configure dialog) and under them a second form with its own gateway switch.
   */
  it('opens a Versa row into its own gateway form in place, with no second form below the rows', () => {
    const { unmount } = render(
      <ProviderCatalog
        providers={[
          provider('versa_azure', { ...PRIVATE_REMOTE, institutions: UCSF, is_configured: false }),
          provider('versa_bedrock', {
            ...PRIVATE_REMOTE,
            institutions: UCSF,
            is_configured: false,
          }),
        ]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    // Nothing is open, and there is no form below the rows.
    expect(screen.queryByLabelText('API key')).toBeNull();
    expect(screen.queryByRole('radiogroup')).toBeNull();

    fireEvent.click(screen.getByTestId('provider-row-toggle-versa_bedrock'));
    const panel = screen.getByTestId('provider-row-panel-versa_bedrock');
    expect(within(panel).getByLabelText('Access key ID')).toBeInTheDocument();
    expect(within(panel).queryByRole('radiogroup')).toBeNull();

    fireEvent.click(screen.getByTestId('provider-row-toggle-versa_azure'));
    expect(
      within(screen.getByTestId('provider-row-panel-versa_azure')).getByLabelText('API key')
    ).toBeInTheDocument();
    unmount();

    // Another institution's gateway opens nothing of UCSF's.
    render(
      <ProviderCatalog
        providers={[
          provider('someone_elses_gateway', {
            ...PRIVATE_REMOTE,
            institutions: [{ id: 'elsewhere', display_name: 'Elsewhere University' }],
            is_configured: false,
          }),
        ]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    expect(screen.getByText('Elsewhere University')).toBeInTheDocument();
    expect(screen.queryByTestId('provider-row-toggle-someone_elses_gateway')).toBeNull();
    expect(screen.queryByLabelText('API key')).toBeNull();
  });

  it('chooses a configured Versa gateway on a click, as any configured row is', () => {
    render(
      <ProviderCatalog
        providers={[provider('versa_azure', { ...PRIVATE_REMOTE, institutions: UCSF })]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    expect(screen.queryByTestId('provider-row-toggle-versa_azure')).toBeNull();
    fireEvent.click(screen.getByTestId('provider-card-versa_azure'));
    expect(screen.getByTestId('switch-model-modal')).toBeInTheDocument();
  });

  it('puts the paste-a-key detector at the top of the API section in onboarding only', () => {
    const { unmount } = render(
      <ProviderCatalog
        providers={[provider('anthropic')]}
        mode="onboarding"
        configuredProvider={null}
      />
    );
    clickTab('commercial');
    expect(screen.getByLabelText('API key')).toBeInTheDocument();
    unmount();

    render(
      <ProviderCatalog
        providers={[provider('anthropic')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('commercial');
    expect(screen.queryByLabelText('API key')).toBeNull();
  });

  it('opens on the bound provider tab without being told which one that is', async () => {
    render(
      <ProviderCatalog
        providers={[
          provider('llamacpp', PRIVATE_LOCAL),
          provider('versa_azure', { ...PRIVATE_REMOTE, institutions: UCSF }),
        ]}
        mode="settings"
        configuredProvider="versa_azure"
      />
    );
    await waitFor(() => expect(openTab()).toBe('institutional'));
  });
});

/**
 * W2-PRV-1. Configs saved before the Azure OpenAI default was removed keep
 * UCSF's gateway as their endpoint, and send a commercial key and every
 * transcript there under a Public label. The row says so, and offers Configure;
 * nothing is rewritten.
 */
describe('Azure OpenAI saved with the retired default endpoint', () => {
  const renderCatalog = () =>
    render(
      <ProviderCatalog
        providers={[provider('azure_openai', {}, 'Azure OpenAI')]}
        mode="settings"
        refreshProviders={vi.fn()}
        initialTab="public"
      />
    );

  it('says what the endpoint is, with Configure', async () => {
    mocks.read.mockImplementation(async (key: string) =>
      key === 'AZURE_OPENAI_ENDPOINT' ? 'https://unified-api.ucsf.edu/general/' : null
    );
    renderCatalog();
    const notice = await screen.findByTestId('azure-retired-endpoint-notice');
    // One visible line; how it got there and the UCSF alternative are its InfoTip (design.md 9.16).
    expect(notice).toHaveTextContent("This endpoint is UCSF's gateway, not your Azure resource.");
    expect(
      within(notice).getByRole('button', { name: 'About this endpoint' })
    ).toHaveAccessibleDescription(
      "Older versions filled it in by mistake. Enter your own Azure resource's endpoint, or use Versa API Azure for UCSF."
    );
    expect(within(notice).getByRole('button', { name: 'Configure' })).toBeInTheDocument();
    expect(mocks.upsert).not.toHaveBeenCalled();
  });

  it('says nothing for the person’s own Azure resource', async () => {
    mocks.read.mockImplementation(async (key: string) =>
      key === 'AZURE_OPENAI_ENDPOINT' ? 'https://my-company.openai.azure.com' : null
    );
    renderCatalog();
    await waitFor(() => expect(mocks.read).toHaveBeenCalledWith('AZURE_OPENAI_ENDPOINT', false));
    expect(screen.queryByTestId('azure-retired-endpoint-notice')).toBeNull();
  });
});

/**
 * W2-PRV-13. A built-in declarative provider opened as "Configure  Provider"
 * with "Update Provider" and "Leave blank to keep existing key" whether or not
 * a key was ever saved.
 */
describe('a declarative provider nobody has set up', () => {
  it('opens as "Set up <name>", asking for the key', async () => {
    mocks.getCustomProvider.mockResolvedValue({
      data: {
        is_editable: false,
        config: {
          engine: 'openai',
          display_name: 'DeepSeek',
          base_url: 'https://api.deepseek.com',
          models: [{ name: 'deepseek-chat' }],
          supports_streaming: true,
        },
      },
    });
    const deepseek = {
      ...provider('custom_deepseek', { is_configured: false }, 'DeepSeek'),
      provider_type: 'Declarative',
    } as ProviderDetails;
    render(
      <ProviderCatalog
        providers={[deepseek]}
        mode="settings"
        refreshProviders={vi.fn()}
        initialTab="public"
      />
    );
    fireEvent.click(await screen.findByTestId('provider-card-custom_deepseek'));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('Set up DeepSeek')).toBeInTheDocument();
    expect(within(dialog).queryByText(/Provider$/)).toBeNull();
    expect(within(dialog).getByRole('button', { name: 'Save' })).toBeInTheDocument();
    expect(within(dialog).queryByPlaceholderText(/keep existing key/)).toBeNull();
  });
});

/**
 * Review of W2-PRV-2, round 3. The daemon refuses an update that moves a custom
 * provider's URL while keeping its saved key unless the request proves a person
 * made it, so the catalog's update carries that proof.
 */
describe('provider configuration intent ownership', () => {
  const customResult = (id: string, displayName: string) => ({
    data: {
      is_editable: true,
      config: {
        engine: 'openai',
        display_name: displayName,
        base_url: `https://${id}.example/v1`,
        api_key_env: `${id.toUpperCase()}_API_KEY`,
        models: [{ name: `${id}-model` }],
        supports_streaming: true,
      },
    },
  });

  it('retains a same-provider draft, resets it on an identity switch, and isolates a stale save completion', async () => {
    let releaseUpdate!: () => void;
    const pendingUpdate = new Promise<void>((resolve) => {
      releaseUpdate = resolve;
    });
    mocks.getCustomProvider.mockImplementation(async ({ path }: { path: { id: string } }) =>
      path.id === 'custom_a'
        ? customResult('custom_a', 'Alpha gateway')
        : customResult('custom_b', 'Beta gateway')
    );
    mocks.updateCustomProvider.mockImplementationOnce(async () => {
      await pendingUpdate;
      return { data: 'updated' };
    });
    const refreshProviders = vi.fn();
    const customA = {
      ...provider('custom_a', { is_configured: true }, 'Alpha gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    const customB = {
      ...provider('custom_b', { is_configured: true }, 'Beta gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    const view = render(
      <ProviderCatalog
        providers={[customA, customB]}
        mode="settings"
        refreshProviders={refreshProviders}
        initialTab="public"
      />
    );

    try {
      fireEvent.click(await screen.findByTestId('provider-card-custom_a'));
      let dialog = await screen.findByRole('dialog');
      expect(await within(dialog).findByDisplayValue('••••••••')).toHaveAttribute('readonly');
      expect(mocks.previewProviderSecret).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole('button', { name: 'Edit API key' }));
      const alphaDraft = within(dialog).getByLabelText('API key');
      expect(alphaDraft).toHaveValue('');
      fireEvent.change(alphaDraft, { target: { value: 'synthetic-alpha-candidate' } });

      view.rerender(
        <ProviderCatalog
          providers={[
            { ...customA, metadata: { ...customA.metadata } },
            { ...customB, metadata: { ...customB.metadata } },
          ]}
          mode="settings"
          refreshProviders={refreshProviders}
          initialTab="public"
        />
      );
      dialog = screen.getByRole('dialog');
      expect(within(dialog).getByLabelText('API key')).toHaveValue('synthetic-alpha-candidate');

      fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.update }));
      await waitFor(() => expect(mocks.updateCustomProvider).toHaveBeenCalledOnce());
      expect(mocks.updateCustomProvider.mock.calls[0][0]).toMatchObject({
        path: { id: 'custom_a' },
        body: expect.objectContaining({
          api_url: 'https://custom_a.example/v1',
          api_key: 'synthetic-alpha-candidate',
        }),
      });

      fireEvent.click(screen.getByTestId('provider-card-custom_b'));
      await waitFor(() =>
        expect(screen.getByRole('dialog')).toHaveAccessibleName(
          customProviderCopy.edit('Beta gateway')
        )
      );
      dialog = screen.getByRole('dialog');
      expect(within(dialog).getByDisplayValue('Beta gateway')).toBeInTheDocument();
      expect(within(dialog).getByDisplayValue('https://custom_b.example/v1')).toBeInTheDocument();
      expect(within(dialog).getByDisplayValue('custom_b-model')).toBeInTheDocument();
      expect(within(dialog).getByDisplayValue('••••••••')).toHaveAttribute('readonly');
      fireEvent.click(within(dialog).getByRole('button', { name: 'Edit API key' }));
      const betaDraft = within(dialog).getByLabelText('API key');
      expect(betaDraft).toHaveValue('');
      // The key field's own Cancel, not the dialog footer's Cancel.
      const betaKeyField = betaDraft.closest<HTMLElement>('[data-slot="field"]');
      if (!betaKeyField) throw new Error('The API key must stay in its labelled Field.');
      fireEvent.click(within(betaKeyField).getByRole('button', { name: /^Cancel$/ }));
      expect(within(dialog).getByDisplayValue('••••••••')).toHaveAttribute('readonly');

      const refreshesBeforeLateCompletion = refreshProviders.mock.calls.length;
      await act(async () => releaseUpdate());
      await waitFor(() => expect(screen.getAllByRole('dialog')).toHaveLength(1));
      dialog = screen.getByRole('dialog');
      expect(dialog).toHaveAccessibleName(customProviderCopy.edit('Beta gateway'));
      expect(within(dialog).getByDisplayValue('https://custom_b.example/v1')).toBeInTheDocument();
      expect(refreshProviders).toHaveBeenCalledTimes(refreshesBeforeLateCompletion);
      expect(screen.queryByTestId('switch-model-modal')).toBeNull();
      expect(mocks.updateCustomProvider).toHaveBeenCalledOnce();
      expect(mocks.previewProviderSecret).not.toHaveBeenCalled();
    } finally {
      await act(async () => releaseUpdate());
    }
  });

  it('keeps the latest built-in configure intent when an earlier custom lookup completes', async () => {
    let releaseLookup!: (value: ReturnType<typeof customResult>) => void;
    const pendingLookup = new Promise<ReturnType<typeof customResult>>((resolve) => {
      releaseLookup = resolve;
    });
    mocks.getCustomProvider.mockImplementationOnce(async () => pendingLookup);
    mocks.previewProviderSecret.mockResolvedValue({ data: 'forbidden-partial-preview' });
    mocks.read.mockImplementation(async (_key: string, secret: boolean) =>
      secret ? { maskedValue: '••••••••' } : null
    );
    const customA = {
      ...provider('custom_a', { is_configured: true }, 'Alpha gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    const anthropic = {
      ...provider('anthropic', { is_configured: true }, 'Anthropic'),
      metadata: {
        ...provider('anthropic', { is_configured: true }, 'Anthropic').metadata,
        config_keys: [
          {
            name: 'ANTHROPIC_API_KEY',
            required: true,
            secret: true,
            oauth_flow: false,
            default: null,
          },
        ],
      },
    } as ProviderDetails;
    render(
      <ProviderCatalog
        providers={[customA, anthropic]}
        mode="settings"
        refreshProviders={vi.fn()}
        initialTab="public"
      />
    );

    try {
      fireEvent.click(await screen.findByTestId('provider-card-custom_a'));
      await waitFor(() => expect(mocks.getCustomProvider).toHaveBeenCalledOnce());
      fireEvent.click(screen.getByTestId('provider-card-anthropic'));
      const builtInDialog = await screen.findByRole('dialog', { name: 'Configure Anthropic' });

      await act(async () => releaseLookup(customResult('custom_a', 'Alpha gateway')));
      await waitFor(() => expect(screen.getAllByRole('dialog')).toHaveLength(1));
      expect(screen.getByRole('dialog')).toBe(builtInDialog);
      expect(screen.getByRole('dialog')).toHaveAccessibleName('Configure Anthropic');
      expect(
        screen.queryByRole('dialog', { name: customProviderCopy.edit('Alpha gateway') })
      ).toBeNull();

      const key = await within(builtInDialog).findByDisplayValue('••••••••');
      expect(key).toHaveAttribute('readonly');
      expect(
        within(builtInDialog).queryByRole('button', { name: 'Show Anthropic API key' })
      ).toBeNull();
      expect(mocks.previewProviderSecret).not.toHaveBeenCalled();
      expect(mocks.upsert).not.toHaveBeenCalled();
      expect(mocks.removeConfig).not.toHaveBeenCalled();
      expect(mocks.updateCustomProvider).not.toHaveBeenCalled();
    } finally {
      await act(async () => releaseLookup(customResult('custom_a', 'Alpha gateway')));
    }
  });
});

describe('updating a custom provider', () => {
  it('shows only the fixed mask for the selected custom provider without retrieval', async () => {
    mocks.getCustomProvider.mockResolvedValue({
      data: {
        is_editable: true,
        config: {
          engine: 'openai',
          display_name: 'Lab gateway',
          base_url: 'https://lab.example/v1',
          api_key_env: 'CUSTOM_LAB_API_KEY',
          models: [{ name: 'lab-model' }],
          supports_streaming: true,
        },
      },
    });
    const lab = {
      ...provider('custom_lab', { is_configured: true }, 'Lab gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    render(
      <ProviderCatalog
        providers={[lab]}
        mode="settings"
        refreshProviders={vi.fn()}
        initialTab="public"
      />
    );
    fireEvent.click(await screen.findByTestId('provider-card-custom_lab'));
    const dialog = await screen.findByRole('dialog');
    const input = await within(dialog).findByDisplayValue('••••••••');
    expect(input).toHaveAttribute('readonly');
    expect(within(dialog).queryByRole('button', { name: 'Show API key' })).toBeNull();
    expect(mocks.getCustomProvider).toHaveBeenCalledWith({
      path: { id: 'custom_lab' },
      throwOnError: true,
    });
    expect(mocks.previewProviderSecret).not.toHaveBeenCalled();
  });

  it('refreshes the catalog when closing after a custom provider key is removed', async () => {
    mocks.getCustomProvider.mockResolvedValue({
      data: {
        is_editable: true,
        config: {
          engine: 'openai',
          display_name: 'Lab gateway',
          base_url: 'https://lab.example/v1',
          api_key_env: 'CUSTOM_LAB_API_KEY',
          models: [{ name: 'lab-model' }],
          supports_streaming: true,
        },
      },
    });
    mocks.removeConfig.mockResolvedValue({ data: 'removed' });
    mocks.readConfig.mockResolvedValue({ data: null });
    const refreshProviders = vi.fn();
    const lab = {
      ...provider('custom_lab', { is_configured: true }, 'Lab gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    render(
      <ProviderCatalog
        providers={[lab]}
        mode="settings"
        refreshProviders={refreshProviders}
        initialTab="public"
      />
    );
    fireEvent.click(await screen.findByTestId('provider-card-custom_lab'));
    const dialog = await screen.findByRole('dialog');
    const savedKey = await within(dialog).findByDisplayValue('••••••••');
    expect(savedKey).toHaveAttribute('readonly');
    expect(within(dialog).queryByRole('button', { name: 'Show API key' })).toBeNull();
    expect(mocks.getCustomProvider).toHaveBeenCalledWith({
      path: { id: 'custom_lab' },
      throwOnError: true,
    });
    expect(mocks.previewProviderSecret).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Remove API key' }));
    fireEvent.click(within(dialog).getByRole('button', { name: 'Remove API key' }));
    await waitFor(() =>
      expect(within(dialog).getByLabelText('API key')).toHaveAttribute('type', 'password')
    );
    const callsBeforeClose = refreshProviders.mock.calls.length;
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(refreshProviders).toHaveBeenCalledTimes(callsBeforeClose + 1);
  });

  it('sends the proof that the user made the change', async () => {
    mocks.getCustomProvider.mockResolvedValue({
      data: {
        is_editable: true,
        config: {
          engine: 'openai',
          display_name: 'Lab gateway',
          base_url: 'https://lab.example/v1',
          models: [{ name: 'lab-model' }],
          supports_streaming: true,
        },
      },
    });
    mocks.updateCustomProvider.mockResolvedValue({ data: 'ok' });
    const lab = {
      ...provider('custom_lab', { is_configured: true }, 'Lab gateway'),
      provider_type: 'Custom',
    } as ProviderDetails;
    render(
      <ProviderCatalog
        providers={[lab]}
        mode="settings"
        refreshProviders={vi.fn()}
        initialTab="public"
      />
    );
    fireEvent.click(await screen.findByTestId('provider-card-custom_lab'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.update }));
    await waitFor(() => expect(mocks.updateCustomProvider).toHaveBeenCalledTimes(1));
    expect(mocks.updateCustomProvider.mock.calls[0][0]).toMatchObject({
      path: { id: 'custom_lab' },
      headers: { 'X-User-Action': 'test-key' },
    });
  });
});

const LAB_GATEWAY = {
  data: {
    is_editable: true,
    config: {
      engine: 'openai',
      display_name: 'Lab gateway',
      base_url: 'https://lab.example/v1',
      models: [{ name: 'lab-model' }],
      supports_streaming: true,
    },
  },
};

/**
 * W1-33: a custom provider opens in its own edit dialog, and that dialog had only Cancel and
 * Update, so a provider added by mistake could not be removed in the app. The one Remove the
 * catalog had lived in the built-in providers' dialog, which a custom provider never reaches.
 */
describe('removing a custom provider from its edit dialog', () => {
  const lab = {
    ...provider('custom_lab', { is_configured: true }, 'Lab gateway'),
    provider_type: 'Custom',
  } as ProviderDetails;

  const openEdit = async (refreshProviders = vi.fn()) => {
    mocks.getCustomProvider.mockResolvedValue(LAB_GATEWAY);
    render(
      <ProviderCatalog
        providers={[lab]}
        mode="settings"
        refreshProviders={refreshProviders}
        initialTab="public"
      />
    );
    fireEvent.click(await screen.findByTestId('provider-card-custom_lab'));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(customProviderCopy.edit('Lab gateway'))).toBeInTheDocument();
    return dialog;
  };

  it('removes it after one confirmation that says what is deleted', async () => {
    mocks.removeCustomProvider.mockResolvedValue({ data: 'Removed custom provider: custom_lab' });
    mocks.read.mockImplementation(async (key: string) =>
      key === 'BIOROUTER_PROVIDER' ? 'versa_azure' : null
    );
    const refreshProviders = vi.fn();
    const dialog = await openEdit(refreshProviders);

    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.remove }));
    // The confirmation: one line of consequence, and the removal behind its own button.
    expect(
      await within(dialog).findByText(customProviderCopy.removeConsequence)
    ).toBeInTheDocument();
    expect(within(dialog).getByText(customProviderCopy.removeTitle('Lab gateway'))).toBeVisible();
    expect(mocks.removeCustomProvider).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.removeConfirm }));

    await waitFor(() => expect(mocks.removeCustomProvider).toHaveBeenCalledTimes(1));
    expect(mocks.removeCustomProvider.mock.calls[0][0]).toMatchObject({
      path: { id: 'custom_lab' },
    });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(refreshProviders).toHaveBeenCalled();
    expect(screen.queryByTestId('switch-model-modal')).toBeNull();
  });

  it('stays open and says so, in muted ink, when the removal fails', async () => {
    mocks.read.mockResolvedValue(null);
    mocks.removeCustomProvider.mockRejectedValue(new Error(''));
    const refreshProviders = vi.fn();
    const dialog = await openEdit(refreshProviders);
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.remove }));
    fireEvent.click(
      await within(dialog).findByRole('button', { name: customProviderCopy.removeConfirm })
    );
    const failure = await within(dialog).findByTestId('custom-provider-remove-error');
    expect(failure).toHaveTextContent(customProviderCopy.removeFailed);
    expect(failure.className).toContain('text-text-muted');
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(refreshProviders).not.toHaveBeenCalled();
  });

  it('goes back to the form when the confirmation is cancelled', async () => {
    mocks.read.mockResolvedValue(null);
    const dialog = await openEdit();
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.remove }));
    await within(dialog).findByText(customProviderCopy.removeConsequence);
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.cancel }));
    expect(
      await within(dialog).findByRole('button', { name: customProviderCopy.update })
    ).toBeInTheDocument();
    expect(within(dialog).getByDisplayValue('https://lab.example/v1')).toBeInTheDocument();
    expect(mocks.removeCustomProvider).not.toHaveBeenCalled();
  });

  it('refuses while it is the provider new chats use', async () => {
    mocks.read.mockImplementation(async (key: string) =>
      key === 'BIOROUTER_PROVIDER' ? 'custom_lab' : null
    );
    const dialog = await openEdit();
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.remove }));
    expect(await within(dialog).findByText(customProviderCopy.inUse)).toBeInTheDocument();
    expect(
      within(dialog).queryByRole('button', { name: customProviderCopy.removeConfirm })
    ).toBeNull();
    expect(mocks.removeCustomProvider).not.toHaveBeenCalled();
  });

  it('offers no Remove when adding a provider', async () => {
    render(
      <ProviderCatalog
        providers={[provider('anthropic', {}, 'Anthropic')]}
        mode="settings"
        configuredProvider={null}
        initialTab="public"
      />
    );
    fireEvent.click(screen.getByTestId('add-custom-provider-card'));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).queryByRole('button', { name: customProviderCopy.remove })).toBeNull();
  });
});

/**
 * W1-34: after Create, Choose model opened on whatever provider it would have used before (the
 * old default), while the edit and configure paths both open it on the provider just saved.
 */
describe('creating a custom provider opens Choose model on it', () => {
  it('opens Choose model on the provider the daemon just created', async () => {
    mocks.createCustomProvider.mockResolvedValue({
      data: 'Custom provider added - ID: custom_lab_gateway',
    });
    render(
      <ProviderCatalog
        providers={[provider('anthropic', {}, 'Anthropic')]}
        mode="settings"
        refreshProviders={vi.fn()}
        configuredProvider={null}
        initialTab="public"
      />
    );
    fireEvent.click(screen.getByTestId('add-custom-provider-card'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByPlaceholderText('Your provider name'), {
      target: { value: 'Lab gateway' },
    });
    fireEvent.change(within(dialog).getByPlaceholderText('https://api.example.com/v1'), {
      target: { value: 'https://lab.example/v1' },
    });
    fireEvent.change(within(dialog).getByPlaceholderText('Your API key'), {
      target: { value: 'sk-lab' },
    });
    fireEvent.change(within(dialog).getByPlaceholderText('model-a, model-b, model-c'), {
      target: { value: 'lab-model' },
    });
    fireEvent.click(within(dialog).getByRole('button', { name: customProviderCopy.create }));

    const chooser = await screen.findByTestId('switch-model-modal');
    expect(mocks.createCustomProvider).toHaveBeenCalledTimes(1);
    expect(chooser).toHaveAttribute('data-initial-provider', 'custom_lab_gateway');
  });
});

/**
 * The catalog's anatomy (codex simplicity redesign, spec 3.13): rows on the settings row
 * geometry, a section's reason behind an InfoTip beside its heading, the institution line as a
 * quiet question with its answer one hover away, and no bordered card anywhere in a panel.
 */
describe('ProviderCatalog — anatomy', () => {
  it('draws a provider as a settings row, with no tile and no card', () => {
    render(
      <ProviderCatalog
        providers={[provider('anthropic', {}, 'Anthropic')]}
        mode="settings"
        configuredProvider={null}
        initialTab="public"
      />
    );
    const row = screen.getByTestId('provider-card-anthropic');
    expect(row).toHaveClass('biorouter-settings-row');
    expect(row.className).not.toMatch(/rounded-container|py-3|px-4/);
    // The rows share one parent (the list Show all opens), inside the shared settings list.
    expect(row.parentElement).toHaveClass('br-provider-rows');
    expect(row.parentElement?.parentElement).toHaveClass('biorouter-settings-list');
    // ...and the catalog opts out of the line by the shared scope (R-27), which draws it again in
    // forced colours; `providers.css` keys the hovered row's fill on this same element.
    const catalog = row.closest('.br-provider-catalog');
    expect(catalog).not.toBeNull();
    expect(catalog).toHaveClass('br-rows-flat');
  });

  it('puts "Add custom provider" at the end of the API list, after its rows', () => {
    render(
      <ProviderCatalog
        providers={[provider('anthropic', {}, 'Anthropic')]}
        mode="settings"
        configuredProvider={null}
        initialTab="public"
      />
    );
    const add = screen.getByRole('button', { name: catalogCopy.addCustom });
    expect(add).toBe(screen.getByTestId('add-custom-provider-card'));
    expect(add.querySelector('svg')).not.toBeNull();
    expect(add.closest('[data-testid="catalog-section-api"]')).not.toBeNull();
    const end = add.closest('.br-provider-list-end');
    expect(end?.previousElementSibling).toHaveClass('br-provider-rows');
  });

  it('gives the agents’ section its reason as an InfoTip beside the heading', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue({
      agents: [agent('claude_code', { state: 'signed_out' })],
    });
    render(
      <ProviderCatalog
        providers={[provider('claude_code', {}, 'Claude Code'), provider('anthropic')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('commercial');
    const section = await screen.findByTestId('catalog-section-agents');
    expect(
      within(section).getByRole('heading', { name: 'AI agents · your subscription' })
    ).toBeInTheDocument();
    expect(
      within(section).getByRole('button', { name: 'About AI agents · your subscription' })
    ).toBeInTheDocument();
    // No paragraph under the heading.
    expect(section.querySelector('h2 + p')).toBeNull();
  });

  it('gives an institution’s section no tip: its note would only list the rows beneath it', () => {
    render(
      <ProviderCatalog
        providers={[
          provider('versa_azure', {
            ...PRIVATE_REMOTE,
            institutions: UCSF,
            resolved_tier: 'private',
            affiliation: { kind: 'institutions', institutions: UCSF },
          }),
        ]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('institutional');
    const section = screen.getByTestId('catalog-section-ucsf');
    expect(within(section).getByRole('heading', { name: 'UCSF' })).toBeInTheDocument();
    expect(within(section).queryByRole('button', { name: /^About / })).toBeNull();
  });

  it('asks "Don’t see your institution?" in one quiet line, with the answer in its InfoTip', () => {
    render(<ProviderCatalog providers={[]} mode="settings" configuredProvider={null} />);
    clickTab('institutional');
    const line = screen.getByTestId('other-institutions-note');
    expect(line).toHaveTextContent(catalogCopy.otherInstitutions);
    expect(line.className).not.toMatch(/border|rounded/);
    const tip = within(line).getByRole('button', {
      name: `About ${catalogCopy.otherInstitutions}`,
    });
    expect(tip).toBeInTheDocument();
    // Words, not an arrow.
    expect(catalogCopy.otherInstitutionsHelp).not.toMatch(/→/);
  });

  it('opens a panel with its tier line, not a heading that repeats the tab', () => {
    render(
      <ProviderCatalog
        providers={[provider('llamacpp', PRIVATE_LOCAL, 'Llama Server')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('local');
    expect(screen.queryByRole('heading', { name: /Private · Local/ })).toBeNull();
    expect(document.querySelector('.br-provider-tier-note')).toHaveTextContent(
      /^Private because inference runs on this machine/
    );
  });

  // V4-05 (request WS-PRIMITIVES-3). Radix makes every panel a Tab stop and this one draws no
  // focus edge, so Tab from the tab list would land on a panel that shows nothing.
  it('hands the panel’s Tab stop to its first control when it has rows', () => {
    render(
      <ProviderCatalog
        providers={[provider('llamacpp', PRIVATE_LOCAL, 'Llama Server')]}
        mode="settings"
        configuredProvider={null}
      />
    );
    clickTab('local');
    const panel = screen.getByRole('tabpanel');
    expect(panel).toHaveAttribute('tabindex', '-1');
    expect(within(panel).getAllByRole('button').length).toBeGreaterThan(0);
  });

  it('keeps the panel as a Tab stop when it has no control to hand it to', () => {
    render(<ProviderCatalog providers={[]} mode="settings" configuredProvider={null} />);
    clickTab('institutional');
    const panel = screen.getByRole('tabpanel');
    expect(within(panel).getByTestId('catalog-empty-institutional')).toBeInTheDocument();
    expect(panel).toHaveAttribute('tabindex', '0');
  });
});

/**
 * FR-R1-1 (first-run vision round 1). The first screen painted Local with "Nothing here yet." while
 * the list was in flight, filled it a beat later, then switched itself to Public when the agent
 * probe answered: a false empty state and a tab change under the pointer. A held catalog draws a
 * skeleton until its opening tab is known and then opens there at rest, and keeps it.
 */
/**
 * A long section opens on what matters (owner, 2026-12): the providers in use, the ones set up and
 * a few suggestions, with the rest one click away. The order itself is `providerFold.test.ts`'s.
 */
describe('ProviderCatalog: folded sections', () => {
  const NAMES = [
    'Anthropic',
    'OpenAI',
    'Google',
    'Azure',
    'Baseten',
    'Databricks',
    'Groq',
    'Mistral',
    'Venice',
    'xAI',
    'Zai',
  ];
  const OPENS_ON = ['anthropic', 'openai', 'google', 'azure', 'baseten'];
  const api = (setUp: readonly string[] = []) =>
    NAMES.map((display) => {
      const name = display.toLowerCase();
      return provider(name, { is_configured: setUp.includes(name) }, display);
    });
  const drawn = (section = 'api') =>
    within(screen.getByTestId(`catalog-section-${section}`))
      .getAllByTestId(/^provider-card-/)
      .map((row) => row.getAttribute('data-testid')!.replace('provider-card-', ''));
  const showAll = () => screen.getByTestId('catalog-show-all-api');
  const catalog = (
    providers: ProviderDetails[],
    over: Partial<React.ComponentProps<typeof ProviderCatalog>> = {}
  ) => (
    <ProviderCatalog
      providers={providers}
      mode="page"
      configuredProvider={null}
      initialTab="public"
      {...over}
    />
  );

  it('opens on what is in use and set up, then suggestions, and counts every provider', () => {
    render(
      catalog(api(['mistral', 'groq', 'xai']), {
        configuredProvider: 'mistral',
        alsoInUse: ['venice'],
      })
    );
    expect(drawn()).toEqual(['mistral', 'venice', 'groq', 'xai', 'anthropic']);
    expect(showAll()).toHaveTextContent('Show all 11 providers');
    expect(showAll()).toHaveAttribute('aria-expanded', 'false');
  });

  it.each(['page', 'settings', 'onboarding'] as const)(
    'opens on suggestions when nothing is set up, with Add custom provider in reach (%s)',
    (mode) => {
      render(catalog(api(), { mode }));
      expect(drawn()).toEqual(OPENS_ON);
      const end = showAll().parentElement!;
      expect(within(end).getByRole('button', { name: catalogCopy.addCustom })).toBeInTheDocument();
    }
  );

  it('shows every provider on Show all, in the same order, and folds again on Show fewer', async () => {
    const user = userEvent.setup();
    render(catalog(api()));
    const list = document.getElementById(showAll().getAttribute('aria-controls')!);
    expect(list).toContainElement(screen.getByTestId('provider-card-anthropic'));

    await user.click(showAll());
    expect(drawn()).toEqual([...OPENS_ON, 'databricks', 'groq', 'mistral', 'venice', 'xai', 'zai']);
    expect(showAll()).toHaveTextContent('Show fewer');
    expect(showAll()).toHaveAttribute('aria-expanded', 'true');

    // The rows above the control go, so the short section is brought back into view.
    const scrolled = vi.spyOn(Element.prototype, 'scrollIntoView');
    try {
      await user.click(showAll());
      expect(drawn()).toEqual(OPENS_ON);
      expect(showAll()).toHaveFocus();
      expect(scrolled.mock.contexts).toEqual([screen.getByTestId('catalog-section-api')]);
    } finally {
      scrolled.mockRestore();
    }
  });

  it('draws a short section whole, with no Show all', () => {
    render(catalog(api().slice(0, 7)));
    expect(drawn()).toHaveLength(7);
    expect(screen.queryByTestId('catalog-show-all-api')).toBeNull();
  });

  it('leaves every row in place when one is set up, keeps it drawn when folded, and leads with it on the next visit', async () => {
    const user = userEvent.setup();
    const visit = render(catalog(api()));
    await user.click(showAll());
    const before = drawn();

    visit.rerender(catalog(api(['venice']), { alsoInUse: ['venice'] }));
    expect(drawn()).toEqual(before);
    await user.click(showAll());
    expect(drawn()).toEqual([...OPENS_ON, 'venice']);

    visit.unmount();
    render(catalog(api(['venice'])));
    expect(drawn()).toEqual(['venice', 'anthropic', 'openai', 'google', 'azure']);
  });

  it('shows a provider added during the visit without opening the list', () => {
    const { rerender } = render(catalog(api()));
    rerender(catalog([...api(), provider('custom_lab', { is_configured: true }, 'A lab gateway')]));
    expect(drawn()).toEqual([...OPENS_ON, 'custom_lab']);
    expect(showAll()).toHaveTextContent('Show all 12 providers');
  });

  it('takes the order once the bound provider has been read, not before', async () => {
    const { rerender } = render(
      catalog(api(), { configuredProvider: undefined, holdUntilSettled: true })
    );
    await act(async () => {});
    expect(screen.queryByTestId('catalog-section-api')).toBeNull();
    rerender(catalog(api(), { configuredProvider: 'zai', holdUntilSettled: true }));
    expect(drawn()[0]).toBe('zai');
  });

  it('keeps a row drawn while its confirm is open, and after the confirm closes', async () => {
    const user = userEvent.setup();
    const confirming = (name: string | null) => (row: ProviderDetails) =>
      row.name === name ? { below: <p>Check anyway?</p> } : null;
    const { rerender } = render(catalog(api(), { decorateRow: confirming(null) }));
    await user.click(showAll());
    rerender(catalog(api(), { decorateRow: confirming('xai') }));
    await user.click(showAll());
    expect(drawn()).toEqual([...OPENS_ON, 'xai']);
    expect(screen.getByText('Check anyway?')).toBeInTheDocument();

    rerender(catalog(api(), { decorateRow: confirming(null) }));
    expect(drawn()).toEqual([...OPENS_ON, 'xai']);
  });

  it('folds any section by the same rule, and keeps a row whose panel is open', async () => {
    const user = userEvent.setup();
    const gateway = {
      ...PRIVATE_REMOTE,
      institutions: UCSF,
      resolved_tier: 'private' as ProviderTier,
      affiliation: { kind: 'institutions', institutions: UCSF } as ProviderDetails['affiliation'],
      is_configured: false,
    };
    render(
      catalog(
        [
          ...Array.from({ length: 8 }, (_, i) => provider(`g${i}`, gateway, `Gateway ${i}`)),
          provider('versa_azure', gateway, 'Versa API Azure'),
        ],
        { mode: 'onboarding', initialTab: 'institutional' }
      )
    );
    const fold = screen.getByTestId('catalog-show-all-ucsf');
    expect(drawn('ucsf')).toEqual(['g0', 'g1', 'g2', 'g3', 'g4']);
    await user.click(fold);
    await user.click(screen.getByTestId('provider-row-toggle-versa_azure'));
    await user.click(fold);
    expect(drawn('ucsf')).toEqual(['g0', 'g1', 'g2', 'g3', 'g4', 'versa_azure']);
    expect(screen.getByTestId('provider-row-panel-versa_azure')).toBeInTheDocument();
  });
});

describe('ProviderCatalog — settling (FR-R1-1)', () => {
  const rows = [
    provider('llamacpp', PRIVATE_LOCAL, 'Llama Server'),
    provider('claude_code', {}, 'Claude Code'),
    provider('anthropic', {}, 'Anthropic'),
  ];
  const ready = { agents: [agent('claude_code', { state: 'signed_in_subscription' })] };

  /** A probe that answers only when the test says so. */
  const pendingProbe = () => {
    let answer!: (value: unknown) => void;
    mocks.fetchCodingAgentStatus.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    return (value: unknown) => answer(value);
  };

  afterEach(() => {
    vi.useRealTimers();
  });

  /**
   * Held: the skeleton, and the three tab labels drawn with none selected (FR-R2-1: the band
   * holds still while the catalog settles, rather than growing its tabs at the end of the hold).
   */
  const expectHeld = () => {
    expect(screen.getByRole('status', { name: providerPageCopy.loading })).toBeInTheDocument();
    expect(screen.getAllByRole('tab')).toHaveLength(3);
    expect(screen.queryByRole('tab', { selected: true })).toBeNull();
    expect(screen.queryByRole('tabpanel')).toBeNull();
  };

  it('draws the skeleton, never an empty tab, while the provider list loads', () => {
    render(<ProviderCatalog providers={[]} loading mode="onboarding" configuredProvider={null} />);
    expectHeld();
    expect(screen.queryByText(catalogCopy.emptyTab)).toBeNull();
  });

  it('waits for the agent probe when it can decide the tab, then opens on its answer at rest', async () => {
    const answer = pendingProbe();
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    // The list is in, but a signed-in agent would open Public, so Local is not drawn first.
    expectHeld();

    await act(async () => answer(ready));
    expect(openTab()).toBe('commercial');
    expect(screen.queryByRole('status', { name: providerPageCopy.loading })).toBeNull();
  });

  it('opens without the probe once the wait is over, and a late answer never moves the tab', async () => {
    vi.useFakeTimers();
    const answer = pendingProbe();
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    expectHeld();

    act(() => {
      vi.advanceTimersByTime(AGENT_PROBE_WAIT_MS);
    });
    expect(openTab()).toBe('local');

    // The probe answers after the catalog opened: the person is already reading Local.
    await act(async () => answer(ready));
    expect(openTab()).toBe('local');
  });

  // The probe never answers here and its wait is 2.5 s; `waitFor` gives up after 1 s, so opening
  // inside it is opening without the probe (the disclosure copy, a resolved mock, is what it waits
  // for: a microtask).
  it('does not wait for the probe when a bound provider already decides the tab', async () => {
    pendingProbe();
    render(
      <ProviderCatalog
        providers={rows}
        mode="settings"
        configuredProvider="anthropic"
        holdUntilSettled
      />
    );
    await waitFor(() => expect(openTab()).toBe('commercial'));
  });

  it('does not wait for the probe when a route hint decides the tab', async () => {
    pendingProbe();
    render(
      <ProviderCatalog
        providers={rows}
        mode="settings"
        configuredProvider={null}
        initialTab="local"
        holdUntilSettled
      />
    );
    await waitFor(() => expect(openTab()).toBe('local'));
  });

  it('holds while the bound provider has not been read yet', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue({ agents: [] });
    const { rerender } = render(
      <ProviderCatalog
        providers={rows}
        mode="settings"
        configuredProvider={undefined}
        holdUntilSettled
      />
    );
    expectHeld();
    rerender(
      <ProviderCatalog
        providers={rows}
        mode="settings"
        configuredProvider="anthropic"
        holdUntilSettled
      />
    );
    await waitFor(() => expect(openTab()).toBe('commercial'));
  });

  /** A disclosure fetch that answers only when the test says so. */
  const pendingDisclosure = () => {
    let answer!: (value: unknown) => void;
    mocks.getPrivacyDisclosure.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    return (value: unknown) => answer(value);
  };

  // FR-R2-1: the API section's disclosure line arrived 300 ms after Public was drawn and pushed
  // the key field and every row down 40px under a still pointer. The held catalog now opens with
  // the line already in place.
  it('holds until the disclosure copy has answered, so Public opens with its line in place', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue(ready);
    const answer = pendingDisclosure();
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    // The probe is in and would open Public, but the line it carries is not.
    await act(async () => {});
    expectHeld();
    expect(mocks.getPrivacyDisclosure).toHaveBeenCalledTimes(1);

    await act(async () =>
      answer({
        data: { title_template: '{provider}', long: 'L', short: 'Short line', acknowledged: true },
      })
    );
    expect(openTab()).toBe('commercial');
    // The first paint of the open tab has the line, above the rows it would have pushed.
    expect(screen.getByTestId('non-private-model-note')).toHaveTextContent('Short line');
  });

  it('opens when the disclosure cannot be fetched, since the note then draws nothing', async () => {
    mocks.fetchCodingAgentStatus.mockResolvedValue(ready);
    mocks.getPrivacyDisclosure.mockRejectedValue(new Error('offline'));
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    await waitFor(() => expect(openTab()).toBe('commercial'));
    expect(screen.queryByTestId('non-private-model-note')).toBeNull();
  });

  it('opens without the disclosure once the wait is over', async () => {
    vi.useFakeTimers();
    mocks.fetchCodingAgentStatus.mockResolvedValue(ready);
    pendingDisclosure();
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    await act(async () => {});
    expectHeld();
    act(() => {
      vi.advanceTimersByTime(AGENT_PROBE_WAIT_MS);
    });
    expect(openTab()).toBe('commercial');
  });

  // A catalog that opens on Local (or any catalog in Settings) starts the fetch on mount, so the
  // first visit to Public finds the copy already in the store.
  it('asks for the disclosure when the catalog mounts, not when Public is opened', async () => {
    render(<ProviderCatalog providers={rows} mode="settings" configuredProvider="llamacpp" />);
    expect(openTab()).toBe('local');
    await waitFor(() => expect(mocks.getPrivacyDisclosure).toHaveBeenCalledTimes(1));
  });

  // The person's pick during the hold is kept: it is their choice, and the panel opens on it at
  // rest when the catalog settles.
  it('keeps a tab picked while the catalog is held, and opens on it once settled', async () => {
    const answer = pendingProbe();
    render(
      <ProviderCatalog
        providers={rows}
        mode="onboarding"
        configuredProvider={null}
        holdUntilSettled
      />
    );
    expectHeld();
    clickTab('institutional');
    expect(screen.getByTestId('catalog-tab-institutional')).toHaveAttribute('data-state', 'active');
    expect(screen.getByRole('status', { name: providerPageCopy.loading })).toBeInTheDocument();
    await act(async () => answer(ready));
    expect(openTab()).toBe('institutional');
    expect(screen.queryByRole('status', { name: providerPageCopy.loading })).toBeNull();
  });
});

describe('ProviderCatalog — named profiles', () => {
  it('opens the profile editor for a native alias and uses that selector for model selection', async () => {
    // The dialog reads the account now; a signed-in account offers Choose model.
    mocks.codingAgentAccountStatus.mockResolvedValue({
      data: {
        account: 'codex@work',
        provider: 'codex',
        displayName: 'Codex (work)',
        main: false,
        state: 'signed_in',
        loginCommand: 'biorouter models profile login codex@work',
      },
    });
    mocks.listProviderProfiles.mockResolvedValue({
      data: {
        profiles: [
          {
            provider: 'codex',
            alias: 'work',
            selector: 'codex@work',
            settings: {},
            configured_secrets: [],
            reduced: false,
            chats: 0,
          },
        ],
        providers: [{ provider: 'codex', native: true, config_keys: [] }],
        main_names: {},
      },
    });
    render(
      <ProviderCatalog
        mode="settings"
        initialTab="public"
        providers={[provider('codex', {}, 'Codex'), provider('codex@work', {}, 'Codex (work)')]}
      />
    );

    const agents = await screen.findByTestId('catalog-section-agents');
    const manage = within(agents).getByRole('button', { name: 'Configure Codex (work)' });
    fireEvent.click(manage);
    expect(
      await screen.findByRole('dialog', { name: 'Configure Codex (work)' })
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Choose model' }));

    expect(screen.getByTestId('switch-model-modal')).toHaveAttribute(
      'data-initial-provider',
      'codex@work'
    );
    expect(mocks.read).not.toHaveBeenCalledWith('CODEX_COMMAND', false);
  });
});

/**
 * The row `⋯` menu (Add another account, Rename in place, Remove account): on the Models page and
 * in Settings, never in first run, whose rows render exactly as before.
 */
describe('ProviderCatalog: account menu', () => {
  const listing = (mainNames: Record<string, string> = {}, chats = 0) => ({
    data: {
      profiles: [
        {
          provider: 'codex',
          alias: 'lab',
          selector: 'codex@lab',
          name: 'Lab',
          settings: {},
          configured_secrets: [],
          reduced: false,
          chats,
        },
      ],
      providers: [{ provider: 'codex', native: true, config_keys: [] }],
      main_names: mainNames,
    },
  });
  // The daemon serves an account row with its provider's own description, as here.
  const described = (row: ProviderDetails) => ({
    ...row,
    metadata: { ...row.metadata, description: 'Runs on your ChatGPT plan through the Codex CLI.' },
  });
  const rows = () => [
    described(provider('codex', {}, 'Codex')),
    described(provider('codex@lab', {}, 'Codex (Lab)')),
  ];

  const openMenu = async (user: ReturnType<typeof userEvent.setup>, selector: string) => {
    await user.click(await screen.findByTestId(`provider-row-menu-${selector}`));
  };

  it('is drawn on the Models page and in Settings, and never in first run', async () => {
    mocks.listProviderProfiles.mockResolvedValue(listing());
    const settings = render(
      <ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />
    );
    expect(await screen.findByTestId('provider-row-menu-codex@lab')).toBeInTheDocument();
    expect(screen.getByTestId('provider-row-menu-codex')).toBeInTheDocument();
    settings.unmount();

    const page = render(
      <ProviderCatalog mode="page" initialTab="public" accountMenu providers={rows()} />
    );
    expect(await screen.findByTestId('provider-row-menu-codex@lab')).toBeInTheDocument();
    page.unmount();

    mocks.listProviderProfiles.mockClear();
    render(
      <ProviderCatalog mode="onboarding" initialTab="public" accountMenu providers={rows()} />
    );
    await screen.findByTestId('provider-card-codex@lab');
    await waitFor(() => expect(mocks.listProviderProfiles).toHaveBeenCalled());
    await act(async () => {});
    expect(screen.queryByTestId(/^provider-row-menu-/)).toBeNull();
  });

  it('is not drawn where the catalog was not asked for it', async () => {
    mocks.listProviderProfiles.mockResolvedValue(listing());
    render(<ProviderCatalog mode="settings" initialTab="public" providers={rows()} />);
    await screen.findByTestId('provider-card-codex@lab');
    await waitFor(() => expect(mocks.listProviderProfiles).toHaveBeenCalled());
    await act(async () => {});
    expect(screen.queryByTestId(/^provider-row-menu-/)).toBeNull();
  });

  it('adds another account of the row provider', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing());
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);
    await openMenu(user, 'codex@lab');
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.addAccount }));
    expect(
      await screen.findByRole('dialog', { name: 'Add another Codex account' })
    ).toBeInTheDocument();
  });

  it('renames in place: Escape cancels, a refused name keeps the field open, Enter saves', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing({ codex: 'Home' }));
    mocks.renameProviderAccount.mockResolvedValue({});
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);

    await openMenu(user, 'codex@lab');
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.rename }));
    const label = catalogCopy.renameLabel('Codex (Lab)');
    const field = await screen.findByRole('textbox', { name: label });
    expect(field).toHaveValue('Lab');
    await waitFor(() => expect(field).toHaveFocus());
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('textbox', { name: label })).toBeNull();
    expect(mocks.renameProviderAccount).not.toHaveBeenCalled();

    await openMenu(user, 'codex@lab');
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.rename }));
    const again = await screen.findByRole('textbox', { name: label });
    await waitFor(() => expect(again).toHaveFocus());
    await user.clear(again);
    await user.type(again, 'bad (name){Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent(ACCOUNT_NAME_RULE);

    // The main account's name is taken too, in any case.
    await user.clear(again);
    await user.type(again, 'home{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'You already have a Codex account named home.'
    );
    expect(mocks.renameProviderAccount).not.toHaveBeenCalled();

    await user.clear(again);
    await user.type(again, 'Wet  Lab{Enter}');
    await waitFor(() =>
      expect(mocks.renameProviderAccount).toHaveBeenCalledWith(
        expect.objectContaining({
          body: { target: 'codex@lab', name: 'Wet Lab' },
          headers: { 'X-User-Action': 'test-key' },
        })
      )
    );
    await waitFor(() => expect(screen.queryByRole('textbox', { name: label })).toBeNull());
  });

  it('names the main account from its row, held to the same rule', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing());
    mocks.renameProviderAccount.mockResolvedValue({});
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);

    await openMenu(user, 'codex');
    expect(
      screen.queryByRole('menuitem', { name: catalogCopy.removeAccount })
    ).not.toBeInTheDocument();
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.rename }));
    const field = await screen.findByRole('textbox', { name: catalogCopy.renameLabel('Codex') });
    expect(field).toHaveValue('');
    await waitFor(() => expect(field).toHaveFocus());
    await user.type(field, 'LAB{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'You already have a Codex account named LAB.'
    );
    await user.clear(field);
    await user.type(field, 'Home{Enter}');
    await waitFor(() =>
      expect(mocks.renameProviderAccount).toHaveBeenCalledWith(
        expect.objectContaining({ body: { target: 'codex', name: 'Home' } })
      )
    );
  });

  it('signs a stored account out after a confirmation, and never a main account', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing());
    mocks.codingAgentAccounts.mockResolvedValue({ data: { accounts: [] } });
    mocks.signOutProviderAccount.mockResolvedValue({
      data: {
        account: 'codex@lab',
        provider: 'codex',
        displayName: 'Codex (Lab)',
        main: false,
        state: 'not_signed_in',
        loginCommand: 'biorouter models profile login codex@lab',
      },
    });
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);

    await openMenu(user, 'codex');
    expect(screen.queryByRole('menuitem', { name: catalogCopy.signOut })).toBeNull();
    expect(screen.queryByRole('menuitem', { name: catalogCopy.signIn })).toBeNull();
    await user.keyboard('{Escape}');

    await openMenu(user, 'codex@lab');
    expect(await screen.findByRole('menuitem', { name: catalogCopy.signIn })).toBeInTheDocument();
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.signOut }));
    const dialog = await screen.findByRole('dialog', { name: 'Sign Codex (Lab) out?' });
    expect(
      within(dialog).getByText(
        'Signs Codex (Lab) out on this computer. Chats on it stop until you sign in again.'
      )
    ).toBeInTheDocument();
    expect(mocks.signOutProviderAccount).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole('button', { name: 'Sign out' }));

    await waitFor(() =>
      expect(mocks.signOutProviderAccount).toHaveBeenCalledWith(
        expect.objectContaining({
          path: { provider: 'codex', alias: 'lab' },
          headers: { 'X-User-Action': 'test-key' },
        })
      )
    );
    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: 'Sign Codex (Lab) out?' })).toBeNull()
    );
    expect(await screen.findByText('Not signed in')).toBeInTheDocument();
  });

  it('gives every item its letter, and one S to the sign-in action that fits the account', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing());
    const account = (state: string) => ({
      account: 'codex@lab',
      provider: 'codex',
      displayName: 'Codex (Lab)',
      main: false,
      state,
      loginCommand: 'biorouter models profile login codex@lab',
    });
    const always: [string, string | null][] = [
      [catalogCopy.addAccount, 'A'],
      [catalogCopy.rename, 'R'],
    ];
    const signIn: [string, string | null] = [catalogCopy.signIn, 'S'];
    const signOut: [string, string | null] = [catalogCopy.signOut, 'S'];
    const remove: [string, string | null] = [catalogCopy.removeAccount, 'Backspace'];

    for (const [accounts, offered] of [
      [[account('signed_in')], [signOut]],
      [[account('signed_in_api_key')], [signOut]],
      [[account('not_signed_in')], [signIn]],
      // Nothing has read the folder yet, or its CLI could not say: both stay within reach.
      [[account('unknown')], [signIn, [catalogCopy.signOut, null]]],
      [[], [signIn, [catalogCopy.signOut, null]]],
    ] as const) {
      mocks.codingAgentAccounts.mockClear();
      mocks.codingAgentAccounts.mockResolvedValue({ data: { accounts } });
      const { unmount } = render(
        <ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />
      );
      await screen.findByTestId('provider-row-menu-codex@lab');
      await waitFor(() => expect(mocks.codingAgentAccounts).toHaveBeenCalled());
      await act(async () => {});
      await openMenu(user, 'codex@lab');
      expect(menuKeys(await screen.findByRole('menu'))).toEqual([...always, ...offered, remove]);
      unmount();
    }
  });

  it("shows a stored account's state and a same-account warning on its row", async () => {
    mocks.listProviderProfiles.mockResolvedValue(listing());
    mocks.codingAgentAccounts.mockResolvedValue({
      data: {
        accounts: [
          {
            account: 'codex@lab',
            provider: 'codex',
            displayName: 'Codex (Lab)',
            main: false,
            state: 'signed_in',
            hint: 'a…@example.com',
            plan: 'plus',
            sameAccountAs: 'Codex',
            loginCommand: 'biorouter models profile login codex@lab',
          },
        ],
      },
    });
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);
    expect(
      await screen.findByText('Signed in as a…@example.com · Plus · Same account as Codex.')
    ).toBeInTheDocument();
    expect(mocks.codingAgentAccounts).toHaveBeenCalledWith(
      expect.objectContaining({ headers: { 'X-User-Action': 'test-key' } })
    );
  });

  it('offers Remove anyway when a removal could not sign the account out', async () => {
    const user = userEvent.setup();
    mocks.listProviderProfiles.mockResolvedValue(listing());
    mocks.codingAgentAccounts.mockResolvedValue({ data: { accounts: [] } });
    mocks.deleteProviderProfile
      .mockResolvedValueOnce({
        error: 'Codex did not confirm the sign-out.',
        response: { ok: false, status: 424 },
      })
      .mockResolvedValueOnce({ response: { ok: true, status: 204 } });
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);

    await openMenu(user, 'codex@lab');
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.removeAccount }));
    const dialog = await screen.findByRole('dialog', {
      name: catalogCopy.removeTitle('Codex (Lab)'),
    });
    await user.click(within(dialog).getByRole('button', { name: catalogCopy.removeConfirm }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent(
      'Codex did not confirm the sign-out.'
    );
    expect(
      within(dialog).getByText(
        'The sign-in may keep working until it ends; you can end it from your ChatGPT account settings.'
      )
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole('button', { name: 'Remove anyway' }));

    await waitFor(() =>
      expect(mocks.deleteProviderProfile).toHaveBeenLastCalledWith(
        expect.objectContaining({
          path: { provider: 'codex', alias: 'lab' },
          query: { anyway: true },
        })
      )
    );
    await waitFor(() =>
      expect(
        screen.queryByRole('dialog', { name: catalogCopy.removeTitle('Codex (Lab)') })
      ).toBeNull()
    );
  });

  it('removes an account after a confirmation, and shows a refusal in place', async () => {
    const user = userEvent.setup();
    // Two saved chats are on the account: the confirmation says so, as a count.
    mocks.listProviderProfiles.mockResolvedValue(listing({}, 2));
    mocks.deleteProviderProfile
      .mockRejectedValueOnce(
        'Change the default, worker or Crew task model before deleting this profile'
      )
      .mockResolvedValueOnce({});
    render(<ProviderCatalog mode="settings" initialTab="public" accountMenu providers={rows()} />);

    await openMenu(user, 'codex@lab');
    await user.click(await screen.findByRole('menuitem', { name: catalogCopy.removeAccount }));
    const dialog = await screen.findByRole('dialog', {
      name: catalogCopy.removeTitle('Codex (Lab)'),
    });
    expect(await within(dialog).findByText(catalogCopy.removeMessage(true, 2))).toBeInTheDocument();
    expect(dialog).toHaveTextContent('Chats on it (2) will ask you to choose another model.');
    expect(mocks.deleteProviderProfile).not.toHaveBeenCalled();

    await user.click(within(dialog).getByRole('button', { name: catalogCopy.removeConfirm }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent(
      'Change the default, worker or Crew task model'
    );

    await user.click(within(dialog).getByRole('button', { name: catalogCopy.removeConfirm }));
    await waitFor(() =>
      expect(
        screen.queryByRole('dialog', { name: catalogCopy.removeTitle('Codex (Lab)') })
      ).toBeNull()
    );
    expect(mocks.deleteProviderProfile).toHaveBeenLastCalledWith(
      expect.objectContaining({
        path: { provider: 'codex', alias: 'lab' },
        headers: { 'X-User-Action': 'test-key' },
      })
    );
  });
});
