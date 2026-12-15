import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CheckJobView,
  ModelRow,
  ProviderDetails,
  RowState,
  TargetPhase,
  TargetProgress,
} from '../../api';
import { CATALOG_CHANGED_EVENT } from '../../utils/catalogSubscription';
import ModelsView, { savedProviderTarget } from './ModelsView';
import { checkAllCopy, decisionModelsCopy, modelsPageCopy, rowCopy, statusWords } from './copy';
import { catalogCopy } from '../settings/providers/copy';
import { menuKeys } from '../../test/menuKeys';

/**
 * The Models page (models page design PR 2, "Vitest"). The daemon's four `/models/*` routes are
 * the generated client's functions, mocked; the provider catalog is a stand-in that draws each
 * provider's decoration as the real one does (its line, its slot, what goes below it) and can
 * report a save, so the page's own wiring is what is tested. The catalog itself, the In use rows,
 * the inventory and Speech models have their own tests.
 */

const PROOF = { 'X-User-Action': 'proof-of-a-person' };

const mocks = vi.hoisted(() => ({
  modelsStatus: vi.fn(),
  startChecks: vi.fn(),
  checkJob: vi.fn(),
  cancelCheckJob: vi.fn(),
  userActionHeaders: vi.fn(),
  providers: [] as unknown[],
  catalogProps: null as null | Record<string, unknown>,
}));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  modelsStatus: mocks.modelsStatus,
  startChecks: mocks.startChecks,
  checkJob: mocks.checkJob,
  cancelCheckJob: mocks.cancelCheckJob,
}));

vi.mock('../../utils/userAction', () => ({ userActionHeaders: mocks.userActionHeaders }));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: [],
    read: vi.fn().mockResolvedValue('openai'),
    getProviders: vi.fn().mockResolvedValue(mocks.providers),
    providersList: mocks.providers,
  }),
}));

vi.mock('./InUseSection', () => ({
  default: () => <section id="settings-default-model">IN-USE</section>,
}));

/** Speech models, reduced to the slot the page hands each installed model's row. */
vi.mock('../settings/models/SpeechModelSection', () => ({
  default: ({ rowSlot }: { rowSlot?: (modelId: string) => React.ReactNode }) => (
    <section id="settings-dictation">
      SPEECH-MODELS
      {['base.en', 'small.en'].map((id) => (
        <div key={id} data-testid={`speech-row-${id}`}>
          {rowSlot?.(id)}
        </div>
      ))}
    </section>
  ),
}));

vi.mock('../settings/models/LocalModelInventory', () => ({
  default: () => <section id="settings-local-models">LOCAL-MODELS</section>,
}));

vi.mock('../settings/models/llamaServerStore', () => ({
  useLlamaServer: () => ({ status: null, operation: null, lastError: null }),
  llamaServerStore: { getSnapshot: () => ({ status: {} }), refresh: vi.fn() },
}));

vi.mock('../decisions/DecisionModelInstall', () => ({
  DecisionModelInstall: () => <div>DECISION-INSTALL</div>,
}));

/** The catalog, reduced to what the page hands it. */
vi.mock('../settings/providers/ProviderCatalog', () => ({
  default: (props: {
    providers: ProviderDetails[];
    mode: string;
    decorateRow: (p: ProviderDetails) => {
      line?: React.ReactNode;
      slot?: React.ReactNode;
      below?: React.ReactNode;
    } | null;
    onProviderSaved: (name: string) => void;
    localFooter: React.ReactNode;
    addCustomProviderRequest: number;
  }) => {
    mocks.catalogProps = props as unknown as Record<string, unknown>;
    return (
      <div data-testid="catalog" data-mode={props.mode}>
        <span data-testid="custom-request">{props.addCustomProviderRequest}</span>
        {props.providers.map((provider) => {
          const decoration = props.decorateRow(provider);
          return (
            <div key={provider.name} data-testid={`catalog-row-${provider.name}`}>
              <span>{provider.metadata.display_name}</span>
              {decoration?.line}
              {decoration?.slot}
              <button type="button" onClick={() => props.onProviderSaved(provider.name)}>
                SAVE-{provider.name}
              </button>
              {decoration?.below}
            </div>
          );
        })}
        {props.localFooter}
      </div>
    );
  },
}));

function provider(name: string, display: string): ProviderDetails {
  return {
    name,
    is_configured: true,
    provider_type: 'Builtin',
    metadata: { name, display_name: display, description: '', config_keys: [] },
  } as unknown as ProviderDetails;
}

function row(overrides: Partial<ModelRow> & { id: string }): ModelRow {
  const [kind, providerName, model] = overrides.id.split('/');
  return {
    display_name: providerName,
    local: false,
    state: 'not_checked',
    tier: 'public',
    target: {
      kind: (kind === 'agent' ? 'coding_agent' : kind) as ModelRow['target']['kind'],
      provider: providerName,
      model: model ?? null,
    },
    ...overrides,
  };
}

const OPENAI = row({
  id: 'chat/openai',
  display_name: 'OpenAI',
  destination: {
    default: { kind: 'default' },
    host: 'api.openai.com',
    key_names: ['OPENAI_API_KEY'],
  },
});
const PROXY = row({
  id: 'chat/anthropic',
  display_name: 'Anthropic',
  destination: {
    default: { kind: 'not_default', default_host: 'api.anthropic.com' },
    host: 'proxy.example.org',
    key_names: ['ANTHROPIC_API_KEY'],
    note: 'Sends your key to proxy.example.org, not api.anthropic.com.',
  },
});

/** An installed speech model's row: the daemon names its target `dictation` with the model. */
const SPEECH = row({
  id: 'speech/base.en',
  display_name: 'Whisper base.en',
  local: true,
  tier: 'private',
  destination: null,
  target: { kind: 'speech', provider: 'dictation', model: 'base.en' },
});

/** A target's progress in a job: `running` while it is checked, `done` with a passed check. */
function progress(target: ModelRow['target'], phase: TargetPhase): TargetProgress {
  return {
    target,
    phase,
    result:
      phase === 'done'
        ? {
            target,
            outcome: 'passed',
            started_at: '2026-12-06T00:00:00Z',
            checked_at: '2026-12-06T00:00:01Z',
            steps: [],
          }
        : null,
  } as TargetProgress;
}

function job(overrides: Partial<CheckJobView> = {}): CheckJobView {
  return {
    id: 'job-1',
    done: false,
    stopped: false,
    started_at: '2026-12-06T00:00:00Z',
    targets: [],
    ...overrides,
  };
}

function answer(rows: ModelRow[]) {
  mocks.modelsStatus.mockResolvedValue({ data: { rows } });
}

function renderPage(path = '/models') {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <ModelsView />
    </MemoryRouter>
  );
}

/** The page's scroll area draws its scrollbar once a pointer moves over it; jsdom has no observer. */
class NoResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal('ResizeObserver', NoResizeObserver);
  mocks.userActionHeaders.mockResolvedValue(PROOF);
  mocks.providers = [provider('openai', 'OpenAI'), provider('anthropic', 'Anthropic')];
  mocks.startChecks.mockResolvedValue({ data: { job: job(), left_out: [] } });
  mocks.checkJob.mockResolvedValue({ data: job() });
  mocks.cancelCheckJob.mockResolvedValue({ data: job({ done: true, stopped: true }) });
  answer([OPENAI, PROXY]);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('the Models page', () => {
  it('draws its band and four sections, the catalog in page mode', async () => {
    renderPage();
    expect(screen.getByRole('heading', { name: modelsPageCopy.title })).toBeInTheDocument();
    expect(await screen.findByTestId('model-chip-chat/openai')).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Model setup for new chats' })).toBeVisible();
    expect(screen.getByText('IN-USE')).toBeInTheDocument();
    expect(screen.getByTestId('models-chat-models')).toBeInTheDocument();
    expect(screen.getByTestId('catalog')).toHaveAttribute('data-mode', 'page');
    expect(screen.getByTestId('models-decision-models')).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Decisions for new chats' })).toBeVisible();
    expect(screen.getByText('SPEECH-MODELS')).toBeInTheDocument();
    // The downloaded local files sit behind a closed disclosure under the Local tab.
    expect(screen.getByRole('button', { name: /Downloaded models/ })).toBeInTheDocument();
    expect(screen.queryByText('LOCAL-MODELS')).not.toBeInTheDocument();
    expect(screen.getByTestId('models-check-all')).toHaveTextContent(modelsPageCopy.checkAll);
  });

  it('sends the proof of a person with every /models request', async () => {
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    expect(mocks.modelsStatus).toHaveBeenCalledWith(expect.objectContaining({ headers: PROOF }));

    fireEvent.click(screen.getByTestId('model-check-chat/openai'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ headers: PROOF, body: { targets: ['chat/openai'] } })
      )
    );
    await waitFor(() => expect(screen.getByTestId('models-stop')).toBeInTheDocument());
    await waitFor(
      () =>
        expect(mocks.checkJob).toHaveBeenCalledWith(
          expect.objectContaining({ headers: PROOF, path: { id: 'job-1' } })
        ),
      { timeout: 3000 }
    );
    fireEvent.click(screen.getByTestId('models-stop'));
    await waitFor(() =>
      expect(mocks.cancelCheckJob).toHaveBeenCalledWith(
        expect.objectContaining({ headers: PROOF, path: { id: 'job-1' } })
      )
    );
  });

  it.each<[RowState, string]>([
    ['not_checked', statusWords.not_checked],
    ['checking', statusWords.checking],
    ['works', statusWords.works],
    ['limited', statusWords.limited],
    ['needs_attention', statusWords.needs_attention],
    ['signed_out', statusWords.signed_out],
  ])('says %s on its chip in words', async (state, word) => {
    answer([{ ...OPENAI, state }]);
    renderPage();
    const chip = await screen.findByTestId('model-chip-chat/openai');
    expect(chip).toHaveTextContent(word);
    expect(chip).toHaveAttribute('data-state', state);
    // Check is the row's primary wherever a check can run.
    const check = screen.queryByTestId('model-check-chat/openai');
    if (state === 'checking') expect(check).toBeNull();
    else expect(check).toHaveAccessibleName(rowCopy.checkName('OpenAI'));
  });

  // The catalog draws its own "Set up" where the chip would be (`ProviderCard`), so the row says
  // what to do instead of what it is not.
  it('gives a row that is not set up no chip and no Check, and keeps its address', async () => {
    answer([{ ...OPENAI, state: 'not_set_up' }, PROXY]);
    renderPage();
    const openai = await screen.findByTestId('catalog-row-openai');
    expect(
      await within(openai).findByTestId('provider-line-chat/openai-address')
    ).toHaveTextContent('api.openai.com');
    expect(openai).not.toHaveTextContent(statusWords.not_set_up);
    expect(within(openai).queryByTestId('model-chip-chat/openai')).toBeNull();
    expect(within(openai).queryByTestId('model-check-chat/openai')).toBeNull();
    // The row beside it keeps both.
    expect(screen.getByTestId('model-chip-chat/anthropic')).toBeInTheDocument();
  });

  // Until `/models/status` answers, the chips' column holds what the provider list already says,
  // so the word changes in place. An answer that never comes leaves the row to the catalog.
  it('says Configured in the chips’ column until the rows are read', async () => {
    let resolveRows: (value: unknown) => void = () => {};
    mocks.modelsStatus.mockReturnValue(new Promise((resolve) => (resolveRows = resolve)));
    mocks.providers = [
      provider('openai', 'OpenAI'),
      { ...provider('groq', 'Groq'), is_configured: false },
    ];
    renderPage();
    const openai = await screen.findByTestId('catalog-row-openai');
    const pending = within(openai).getByText(catalogCopy.configured);
    expect(pending.closest('.br-model-row-slot')).not.toBeNull();
    const groq = screen.getByTestId('catalog-row-groq');
    expect(groq).not.toHaveTextContent(catalogCopy.configured);
    expect(groq.querySelector('.br-model-row-slot')).toBeNull();

    await act(async () => resolveRows({ data: { rows: [OPENAI] } }));
    expect(within(openai).getByTestId('model-chip-chat/openai')).toBeInTheDocument();
    expect(within(openai).queryByText(catalogCopy.configured)).toBeNull();
  });

  it('draws the failed chip in ink with the transcript’s failure glyph, never red', async () => {
    answer([{ ...OPENAI, state: 'needs_attention' }]);
    renderPage();
    const chip = await screen.findByTestId('model-chip-chat/openai');
    const face = chip.querySelector('.br-model-chip__failed');
    expect(face).not.toBeNull();
    expect(face?.className).not.toMatch(/danger|red/);
  });

  it('shows where each key goes, and the warning line only when it is not the default', async () => {
    renderPage();
    const openai = await screen.findByTestId('catalog-row-openai');
    expect(within(openai).getByTestId('provider-line-chat/openai-address')).toHaveTextContent(
      'api.openai.com'
    );
    expect(within(openai).queryByTestId('provider-line-chat/openai-warning')).toBeNull();

    const proxy = screen.getByTestId('catalog-row-anthropic');
    expect(within(proxy).getByTestId('provider-line-chat/anthropic-address')).toHaveTextContent(
      'proxy.example.org'
    );
    expect(within(proxy).getByTestId('provider-line-chat/anthropic-warning')).toHaveTextContent(
      'Sends your key to proxy.example.org, not api.anthropic.com.'
    );
  });

  // Baseten's chat and decision models share one saved key, so its row says whose. The key goes
  // to Baseten's own address: a fact, not a warning, and no news on a row that sends no key yet.
  it('says in muted ink whose saved key a row sends, and not before the row is set up', async () => {
    const shared = row({
      id: 'chat/baseten',
      display_name: 'Baseten',
      destination: {
        default: { kind: 'default' },
        host: 'inference.baseten.co',
        key_names: ['BASETEN_API_KEY'],
        note: 'Sends the key saved for Baseten decision models.',
      },
    });
    mocks.providers = [provider('baseten', 'Baseten'), provider('anthropic', 'Anthropic')];
    answer([shared, { ...PROXY, state: 'not_set_up' }]);
    const { unmount } = renderPage();
    const note = await screen.findByTestId('provider-line-chat/baseten-note');
    expect(note).toHaveTextContent('Sends the key saved for Baseten decision models.');
    expect(note).toHaveClass('br-provider-line__note');
    expect(screen.queryByTestId('provider-line-chat/baseten-warning')).toBeNull();
    // An address that is not the provider's own is worth reading before a key is typed.
    expect(screen.getByTestId('provider-line-chat/anthropic-warning')).toHaveClass(
      'br-provider-line__warning'
    );
    unmount();

    answer([{ ...shared, state: 'not_set_up' }]);
    renderPage();
    expect(await screen.findByTestId('provider-line-chat/baseten-address')).toHaveTextContent(
      'inference.baseten.co'
    );
    expect(screen.queryByTestId('provider-line-chat/baseten-note')).toBeNull();
    expect(screen.queryByTestId('provider-line-chat/baseten-warning')).toBeNull();
  });

  it('checks a row with no warning line at once', async () => {
    renderPage();
    fireEvent.click(await screen.findByTestId('model-check-chat/openai'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ body: { targets: ['chat/openai'] } })
      )
    );
    expect(screen.queryByTestId('model-confirm-chat/openai')).toBeNull();
  });

  it('asks once more for a row whose line warns: Cancel focused, and nothing sent until Check anyway', async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(await screen.findByTestId('model-check-chat/anthropic'));

    const confirm = screen.getByTestId('model-confirm-chat/anthropic');
    expect(confirm).toHaveTextContent(
      'Sends your key to proxy.example.org, not api.anthropic.com.'
    );
    // Provider, tier and institution before the key goes anywhere unusual (decision 10).
    expect(screen.getByTestId('model-confirm-who-chat/anthropic')).toHaveTextContent(
      'Anthropic · Public'
    );
    expect(screen.getByTestId('model-confirm-cancel-chat/anthropic')).toHaveFocus();
    expect(mocks.startChecks).not.toHaveBeenCalled();

    // Enter on the focused Cancel sends nothing.
    await user.keyboard('{Enter}');
    expect(screen.queryByTestId('model-confirm-chat/anthropic')).toBeNull();
    expect(mocks.startChecks).not.toHaveBeenCalled();

    await user.click(screen.getByTestId('model-check-chat/anthropic'));
    await user.click(screen.getByTestId('model-confirm-check-chat/anthropic'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ body: { targets: ['chat/anthropic'] } })
      )
    );
  });

  it('opens Check all on its popover, with the cost, the left out rows and Cancel focused', async () => {
    const user = userEvent.setup();
    const busy = row({
      id: 'chat/llamacpp',
      display_name: 'Llama Server',
      local: true,
      left_out_of_check_all: 'not loaded; check it on its row',
    });
    const unset = row({ id: 'chat/groq', display_name: 'Groq', state: 'not_set_up' });
    const versa = row({
      id: 'chat/versa_azure',
      display_name: 'Versa API Azure',
      tier: 'private',
      institutions: [{ id: 'ucsf', display_name: 'UCSF' }],
      destination: {
        default: { kind: 'no_declared_default' },
        host: 'versa.example.ucsf.edu',
        key_names: ['VERSA_AZURE_API_KEY'],
      },
    });
    answer([OPENAI, PROXY, busy, unset, versa]);
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');

    await user.click(screen.getByTestId('models-check-all'));
    const popover = await screen.findByTestId('models-check-all-popover');
    expect(mocks.startChecks).not.toHaveBeenCalled();
    expect(within(popover).getByText(checkAllCopy.cost)).toBeInTheDocument();
    expect(screen.getByTestId('models-check-all-cancel')).toHaveFocus();

    // One checked box per set-up target, with its address and any warning line.
    const openai = screen.getByTestId('models-check-all-item-chat/openai');
    const anthropic = screen.getByTestId('models-check-all-item-chat/anthropic');
    expect(openai).toBeChecked();
    expect(anthropic).toBeChecked();
    expect(screen.queryByTestId('models-check-all-item-chat/groq')).toBeNull();
    expect(screen.queryByTestId('models-check-all-item-chat/llamacpp')).toBeNull();
    expect(screen.getByTestId('models-check-all-line-chat/openai-address')).toHaveTextContent(
      'api.openai.com'
    );
    expect(screen.getByTestId('models-check-all-line-chat/anthropic-warning')).toHaveTextContent(
      'not api.anthropic.com'
    );
    // One flat list mixes tiers, so each item says its tier and institution before its address.
    expect(screen.getByTestId('models-check-all-line-chat/openai-tier')).toHaveTextContent(
      'Public'
    );
    expect(screen.getByTestId('models-check-all-line-chat/versa_azure')).toHaveTextContent(
      'Private · UCSF · versa.example.ucsf.edu'
    );
    expect(screen.getByTestId('models-check-all-left-out-chat/llamacpp')).toHaveTextContent(
      'Llama Server: not loaded; check it on its row'
    );

    // Unchecking a target leaves it out of the post.
    await user.click(anthropic);
    await user.click(screen.getByTestId('models-check-all-confirm'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({
          headers: PROOF,
          body: { targets: ['chat/openai', 'chat/versa_azure'] },
        })
      )
    );
  });

  it('sends nothing when Check all is cancelled', async () => {
    const user = userEvent.setup();
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    await user.click(screen.getByTestId('models-check-all'));
    await user.click(await screen.findByTestId('models-check-all-cancel'));
    expect(screen.queryByTestId('models-check-all-popover')).toBeNull();
    expect(mocks.startChecks).not.toHaveBeenCalled();
  });

  it('shows a reduced private row the way to check it, and no Check button', async () => {
    answer([
      OPENAI,
      row({
        id: 'chat/versa_azure',
        display_name: 'Versa API Azure',
        tier: 'private',
        reduced: true,
        destination: null,
        left_out_of_check_all: 'needs private standing',
      }),
    ]);
    mocks.providers = [provider('openai', 'OpenAI'), provider('versa_azure', 'Versa API Azure')];
    renderPage();
    const note = await screen.findByTestId('model-row-note-chat/versa_azure');
    expect(note).toHaveTextContent(rowCopy.browserPrivate('chat/versa_azure'));
    expect(note).toHaveTextContent('biorouter models check chat/versa_azure');
    expect(screen.queryByTestId('model-check-chat/versa_azure')).toBeNull();
  });

  it('starts a check of the provider a save in its dialog wrote', async () => {
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    fireEvent.click(screen.getByRole('button', { name: 'SAVE-openai' }));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ headers: PROOF, body: { targets: ['chat/openai'] } })
      )
    );
  });

  it('names the target of a provider the rows do not hold yet', () => {
    expect(savedProviderTarget('custom_lab', [])).toBe('chat/custom_lab');
    expect(savedProviderTarget('codex', [])).toBe('agent/codex');
    expect(savedProviderTarget('openai', [OPENAI])).toBe('chat/openai');
  });

  it('reads the rows again on a models change from the catalog feed, and not on others', async () => {
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    expect(mocks.modelsStatus).toHaveBeenCalledTimes(1);

    answer([{ ...OPENAI, state: 'works' }, PROXY]);
    act(() => {
      window.dispatchEvent(
        new CustomEvent(CATALOG_CHANGED_EVENT, {
          detail: { revision: 2, changes: [{ revision: 2, reason: 'skills_changed' }] },
        })
      );
    });
    expect(mocks.modelsStatus).toHaveBeenCalledTimes(1);

    act(() => {
      window.dispatchEvent(
        new CustomEvent(CATALOG_CHANGED_EVENT, {
          detail: { revision: 3, changes: [{ revision: 3, reason: 'config', models: true }] },
        })
      );
    });
    await waitFor(() => expect(mocks.modelsStatus).toHaveBeenCalledTimes(2));
    expect(await screen.findByText(statusWords.works)).toBeInTheDocument();
  });

  it('opens the readout card on its chip: the steps, when it ran, the fix and Check again', async () => {
    const user = userEvent.setup();
    answer([
      {
        ...OPENAI,
        state: 'limited',
        last_check: {
          checked_at: new Date(Date.now() - 5 * 60_000).toISOString(),
          started_at: new Date(Date.now() - 5 * 60_000).toISOString(),
          outcome: 'warning',
          target: OPENAI.target,
          fix: 'Choose a model that calls tools in Models > Chat models.',
          steps: [
            { name: 'Key', outcome: 'passed', sentence: 'The key was accepted.', elapsed_ms: 120 },
            {
              name: 'Tool call',
              outcome: 'warning',
              sentence: 'It answered but did not call the tool.',
              elapsed_ms: 900,
            },
          ],
        },
      },
    ]);
    renderPage();
    await user.click(await screen.findByTestId('model-chip-chat/openai'));
    const card = await screen.findByTestId('model-readout-chat/openai');
    const steps = within(card).getAllByTestId('model-check-step');
    expect(steps).toHaveLength(2);
    expect(steps[1]).toHaveAttribute('data-outcome', 'warning');
    expect(card).toHaveTextContent('Checked 5 minutes ago');
    expect(within(card).getByTestId('model-readout-fix-chat/openai')).toHaveTextContent(
      'Choose a model that calls tools'
    );
    await user.click(within(card).getByRole('button', { name: 'Check again' }));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ body: { targets: ['chat/openai'] } })
      )
    );
  });

  it('lists installed decision models with Install…, and says where a chat’s monitors are chosen', async () => {
    const user = userEvent.setup();
    answer([
      OPENAI,
      row({
        id: 'decision/baseten_decision/tev1',
        display_name: 'TEV1 on Baseten',
        destination: { default: { kind: 'default' }, host: 'inference.baseten.co', key_names: [] },
      }),
    ]);
    renderPage();
    const decision = await screen.findByTestId('model-row-decision/baseten_decision/tev1');
    expect(decision).toHaveTextContent('TEV1 on Baseten');
    expect(decision).toHaveTextContent('inference.baseten.co');
    // No catalog tab says a decision model's tier, so its row does (DR-33 counts it).
    expect(
      screen.getByTestId('provider-line-decision/baseten_decision/tev1-tier')
    ).toHaveTextContent('Public');
    expect(screen.getByText(decisionModelsCopy.monitorsLine)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: decisionModelsCopy.installName }));
    expect(screen.getByText('DECISION-INSTALL')).toBeInTheDocument();
  });

  it('says so when no decision model is installed', async () => {
    renderPage();
    expect(await screen.findByText(decisionModelsCopy.empty)).toBeInTheDocument();
  });

  it('opens the custom provider dialog from the band’s menu', async () => {
    const user = userEvent.setup();
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    expect(screen.getByTestId('custom-request')).toHaveTextContent('0');
    await user.click(screen.getByRole('button', { name: modelsPageCopy.more }));
    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      [modelsPageCopy.addCustomProvider, 'A'],
      [modelsPageCopy.openDocs, 'O'],
    ]);
    await user.click(screen.getByText(modelsPageCopy.addCustomProvider));
    expect(screen.getByTestId('custom-request')).toHaveTextContent('1');
  });

  it('opens the Local tab with the downloaded models showing for an old local models link', async () => {
    renderPage('/models?section=localModels');
    await screen.findByTestId('model-chip-chat/openai');
    expect(screen.getByText('LOCAL-MODELS')).toBeInTheDocument();
    expect(mocks.catalogProps?.initialTab).toBe('local');
  });

  it('keeps Check all running beside a row’s Check, and Stop stops both', async () => {
    // The daemon runs jobs side by side (`POST /models/checks` starts a new one each time). The
    // page once kept one job: a row's Check during Check all replaced it, the other rows lost
    // their Checking… chips, and Stop cancelled only the newest while the first went on.
    const user = userEvent.setup();
    answer([OPENAI, PROXY]);
    const all = job({
      id: 'job-all',
      targets: [progress(OPENAI.target, 'done'), progress(PROXY.target, 'running')],
    });
    const one = job({ id: 'job-one', targets: [progress(OPENAI.target, 'running')] });
    mocks.startChecks
      .mockResolvedValueOnce({ data: { job: all, left_out: [] } })
      .mockResolvedValueOnce({ data: { job: one, left_out: [] } });
    mocks.checkJob.mockImplementation(async ({ path }: { path: { id: string } }) => ({
      data: path.id === 'job-all' ? all : one,
    }));
    mocks.cancelCheckJob.mockImplementation(async ({ path }: { path: { id: string } }) => ({
      data: { ...(path.id === 'job-all' ? all : one), done: true, stopped: true },
    }));
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');

    await user.click(screen.getByTestId('models-check-all'));
    await user.click(await screen.findByTestId('models-check-all-confirm'));
    await screen.findByTestId('models-stop');
    // OpenAI is done in Check all, so its Check is offered again while Anthropic is checked.
    expect(screen.getByTestId('model-chip-chat/openai')).toHaveAttribute('data-state', 'works');
    expect(screen.getByTestId('model-chip-chat/anthropic')).toHaveAttribute(
      'data-state',
      'checking'
    );

    await user.click(screen.getByTestId('model-check-chat/openai'));
    await waitFor(() => expect(mocks.startChecks).toHaveBeenCalledTimes(2));
    // Both jobs show: OpenAI's new one, and Check all's Anthropic, still Checking….
    await waitFor(() =>
      expect(screen.getByTestId('model-chip-chat/openai')).toHaveAttribute('data-state', 'checking')
    );
    expect(screen.getByTestId('model-chip-chat/anthropic')).toHaveAttribute(
      'data-state',
      'checking'
    );
    // Both jobs are read back.
    await waitFor(
      () => {
        const read = mocks.checkJob.mock.calls.map(([options]) => options.path.id);
        expect(read).toEqual(expect.arrayContaining(['job-all', 'job-one']));
      },
      { timeout: 3000 }
    );

    await user.click(screen.getByTestId('models-stop'));
    await waitFor(() => expect(mocks.cancelCheckJob).toHaveBeenCalledTimes(2));
    const stopped = mocks.cancelCheckJob.mock.calls.map(([options]) => options.path.id);
    expect(stopped.sort()).toEqual(['job-all', 'job-one']);
    for (const [options] of mocks.cancelCheckJob.mock.calls) {
      expect(options.headers).toEqual(PROOF);
    }
    await waitFor(() => expect(screen.queryByTestId('models-stop')).toBeNull());
    expect(screen.getByTestId('models-check-all')).toBeInTheDocument();
  });

  it('says so when one of the page’s jobs could not be stopped, and keeps Stop for it', async () => {
    const user = userEvent.setup();
    const all = job({ id: 'job-all', targets: [progress(PROXY.target, 'running')] });
    const one = job({ id: 'job-one', targets: [progress(OPENAI.target, 'running')] });
    mocks.startChecks
      .mockResolvedValueOnce({ data: { job: all, left_out: [] } })
      .mockResolvedValueOnce({ data: { job: one, left_out: [] } });
    mocks.checkJob.mockImplementation(async ({ path }: { path: { id: string } }) => ({
      data: path.id === 'job-all' ? all : one,
    }));
    mocks.cancelCheckJob.mockImplementation(async ({ path }: { path: { id: string } }) => {
      if (path.id === 'job-all') throw 'The daemon could not stop it.';
      return { data: { ...one, done: true, stopped: true } };
    });
    renderPage();
    await screen.findByTestId('model-chip-chat/openai');
    await user.click(screen.getByTestId('models-check-all'));
    await user.click(screen.getByTestId('models-check-all-item-chat/openai'));
    await user.click(await screen.findByTestId('models-check-all-confirm'));
    await screen.findByTestId('models-stop');
    await user.click(screen.getByTestId('model-check-chat/openai'));
    await waitFor(() => expect(mocks.startChecks).toHaveBeenCalledTimes(2));

    await user.click(screen.getByTestId('models-stop'));
    expect(await screen.findByTestId('models-action-error')).toHaveTextContent(
      'The daemon could not stop it.'
    );
    expect(mocks.cancelCheckJob).toHaveBeenCalledTimes(2);
    // The job that did not stop is still the page's, so Stop is still there for it.
    expect(screen.getByTestId('models-stop')).toBeInTheDocument();
  });

  it('gives an installed speech model a chip and Check, and shows what Check all found', async () => {
    const user = userEvent.setup();
    const unset = { ...SPEECH, id: 'speech/small.en', state: 'not_set_up' as const };
    unset.target = { kind: 'speech', provider: 'dictation', model: 'small.en' };
    answer([OPENAI, SPEECH, unset]);
    const running = job({
      id: 'job-speech',
      targets: [progress(OPENAI.target, 'running'), progress(SPEECH.target, 'running')],
    });
    const finished = job({
      id: 'job-speech',
      done: true,
      targets: [progress(OPENAI.target, 'done'), progress(SPEECH.target, 'done')],
    });
    mocks.startChecks.mockResolvedValueOnce({ data: { job: running, left_out: [] } });
    mocks.checkJob.mockResolvedValue({ data: finished });
    renderPage();

    const speechRow = await screen.findByTestId('speech-row-base.en');
    expect(within(speechRow).getByTestId('model-chip-speech/base.en')).toHaveAttribute(
      'data-state',
      'not_checked'
    );
    expect(within(speechRow).getByTestId('model-check-speech/base.en')).toHaveAccessibleName(
      rowCopy.checkName('Whisper base.en')
    );
    // A speech model that is not installed has Install on its own row, and no chip.
    expect(
      within(screen.getByTestId('speech-row-small.en')).queryByTestId(/model-chip/)
    ).toBeNull();

    // Check all lists the installed speech model, and its row shows the check run and its result.
    await user.click(screen.getByTestId('models-check-all'));
    expect(await screen.findByTestId('models-check-all-item-speech/base.en')).toBeChecked();
    expect(screen.queryByTestId('models-check-all-item-speech/small.en')).toBeNull();
    await user.click(screen.getByTestId('models-check-all-confirm'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ body: { targets: ['chat/openai', 'speech/base.en'] } })
      )
    );
    expect(within(speechRow).getByTestId('model-chip-speech/base.en')).toHaveAttribute(
      'data-state',
      'checking'
    );
    await waitFor(
      () =>
        expect(within(speechRow).getByTestId('model-chip-speech/base.en')).toHaveAttribute(
          'data-state',
          'works'
        ),
      { timeout: 3000 }
    );
  });

  it('checks a speech model from its own row', async () => {
    answer([OPENAI, SPEECH]);
    renderPage();
    fireEvent.click(await screen.findByTestId('model-check-speech/base.en'));
    await waitFor(() =>
      expect(mocks.startChecks).toHaveBeenCalledWith(
        expect.objectContaining({ headers: PROOF, body: { targets: ['speech/base.en'] } })
      )
    );
  });

  it('says the daemon’s words when a check cannot start', async () => {
    mocks.startChecks.mockRejectedValueOnce('A private provider needs private standing.');
    renderPage();
    fireEvent.click(await screen.findByTestId('model-check-chat/openai'));
    expect(await screen.findByTestId('models-action-error')).toHaveTextContent(
      'A private provider needs private standing.'
    );
  });
});
