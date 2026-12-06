import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import ModelSettingsButtons from './models/subcomponents/ModelSettingsButtons';
import ModelsSection from './models/ModelsSection';
import ResetProviderSection from './reset_provider/ResetProviderSection';
import { DefaultWorkerModelRow } from './models/subcomponents/DefaultWorkerModelRow';
import { defaultWorkerModelCopy, modelsPageLinkCopy } from './models/copy';
import ConfigSettings from './config/ConfigSettings';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';
import {
  loadProviderSetupAccess,
  resetProviderSetupAccessForTests,
} from '../../utils/providerSetupAccess';

/**
 * SD-1 across the remaining Settings surfaces that write a capability config
 * key. Each of them 409s on a browser-served daemon today, and each does it
 * through a different verb:
 *
 * - `ModelSettingsButtons` → the switch-model dialog → `/config/set_provider`.
 * - `ResetProviderSection` → `/config/remove` on `BIOROUTER_PROVIDER`. ⚠ Easy
 *   to miss: a delete is guarded by the SAME predicate as a write, because a
 *   delete is not the absence of a write — it is a write of the key's default.
 * - `ConfigSettings` → `/config/upsert` on whichever key the row names, which
 *   is why that one is guarded per key rather than per page.
 *
 * SD-18: a daemon that admits the served page to provider setup takes all three,
 * so in that browser every one of these works as on the desktop (last block).
 * The blocks before it are the browser the daemon has not admitted, which is
 * also every browser until the daemon has answered.
 */

const mocks = vi.hoisted(() => ({
  read: vi.fn(),
  upsert: vi.fn(),
  remove: vi.fn(),
  refreshConfig: vi.fn(),
  getProviders: vi.fn(),
  getProviderModels: vi.fn(),
  config: {} as Record<string, unknown>,
  currentProvider: 'openai' as string | null,
  refreshCurrentModelAndProvider: vi.fn(),
  getProviderSetupAccess: vi.fn(),
}));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getProviderSetupAccess: mocks.getProviderSetupAccess,
}));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    read: mocks.read,
    upsert: mocks.upsert,
    remove: mocks.remove,
    refreshConfig: mocks.refreshConfig,
    getProviders: mocks.getProviders,
    getProviderModels: mocks.getProviderModels,
    config: mocks.config,
  }),
}));

vi.mock('../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    currentModel: 'gpt-5.5',
    currentProvider: mocks.currentProvider,
    refreshCurrentModelAndProvider: mocks.refreshCurrentModelAndProvider,
  }),
}));

vi.mock('./models/subcomponents/SwitchModelModal', () => ({
  SwitchModelModal: () => <div>SWITCH-MODEL-MODAL</div>,
}));

vi.mock('./models/predefinedModelsUtils', () => ({
  getPredefinedModelsFromEnv: () => [],
  shouldShowPredefinedModels: () => false,
}));

vi.mock('./models/modelInterface', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  fetchModelsForProviders: async () => [],
}));

const browser = () => {
  document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
};

beforeEach(() => {
  vi.clearAllMocks();
  mocks.read.mockResolvedValue('');
  mocks.upsert.mockResolvedValue(undefined);
  mocks.remove.mockResolvedValue(undefined);
  mocks.refreshConfig.mockResolvedValue(undefined);
  mocks.getProviders.mockResolvedValue([]);
  mocks.getProviderModels.mockResolvedValue([]);
  mocks.currentProvider = 'openai';
  mocks.config = {};
  resetProviderSetupAccessForTests();
});

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  resetProviderSetupAccessForTests();
});

describe('Models > In use — Switch models', () => {
  /**
   * ⚠ Fails against today's code: the button carries no `disabled` and there is
   * no note to find, so a browser user opens the dialog and meets the 409.
   */
  it('is disabled with a reason on a browser surface', async () => {
    browser();
    render(<ModelSettingsButtons setView={vi.fn()} />);

    expect(screen.getByRole('button', { name: 'Switch models' })).toBeDisabled();
    expect((await screen.findByTestId('host-managed-model-note')).textContent).toMatch(
      /biorouter configure/
    );
  });

  /**
   * ⚠ **Deliberately still enabled.** Storing a provider's API key is not a
   * capability write and does not 409, so disabling the way to the provider
   * catalog too would remove a capability the browser actually has. The block
   * belongs on the step that is genuinely refused, and this asserts the change
   * did not over-reach. The catalog is the Models page's Chat models section now
   * (models page design PR 2), reached from Settings by Open Models.
   */
  it('leaves the way to the provider catalog reachable, because keys still save', () => {
    browser();
    const setView = vi.fn();
    render(<ModelsSection setView={setView} />);
    const open = screen.getByRole('button', { name: modelsPageLinkCopy.openName });
    expect(open).toBeEnabled();
    fireEvent.click(open);
    expect(setView).toHaveBeenCalledWith('models');
  });

  /** The control: passes before and after. */
  it('is untouched in the desktop application', () => {
    render(<ModelSettingsButtons setView={vi.fn()} />);
    const button = screen.getByRole('button', { name: 'Switch models' });
    expect(button).toBeEnabled();
    expect(screen.queryByTestId('host-managed-model-note')).toBeNull();

    fireEvent.click(button);
    expect(screen.getByText('SWITCH-MODEL-MODAL')).toBeInTheDocument();
  });
});

/**
 * The Danger zone button's name, matched in full. A pattern would also match the row's InfoTip
 * ("About Reset provider and model"), which the row gains when it moves onto `SettingRow`, and
 * `getByRole` then finds two buttons instead of one.
 */
const RESET_BUTTON = 'Reset provider and model';

describe('Settings, Models tab — Reset provider and model', () => {
  /**
   * ⚠ Fails against today's code, which offers the button on every surface.
   * Worth its own case rather than folding into the picker's: this one reaches
   * `/config/remove`, and it is the verb an implementation guarding only
   * *writes* would leave open — while succeeding here would strand the browser
   * session with no provider at all and no way to choose another.
   */
  it('is disabled with a reason on a browser surface', async () => {
    browser();
    render(<ResetProviderSection setView={vi.fn()} />);

    expect(screen.getByRole('button', { name: RESET_BUTTON })).toBeDisabled();
    expect(await screen.findByTestId('host-managed-model-note')).toBeInTheDocument();
  });

  /** The control: passes before and after. */
  it('is untouched in the desktop application', () => {
    render(<ResetProviderSection setView={vi.fn()} />);
    expect(screen.getByRole('button', { name: RESET_BUTTON })).toBeEnabled();
    expect(screen.queryByTestId('host-managed-model-note')).toBeNull();
  });
});

describe('Models > In use — Default worker model', () => {
  /**
   * The control that is NOT host-managed. The default worker model is not a
   * capability key: a subagent always runs at its chat's privacy tier, and a
   * default the daemon may not use for a chat runs that chat's subagents on the
   * chat's model. So the row stays live on a browser surface, like Crew tasks.
   */
  it('stays live on a browser surface', async () => {
    browser();
    render(<DefaultWorkerModelRow />);
    const change = screen.getByRole('button', { name: defaultWorkerModelCopy.changeName });
    await waitFor(() => expect(change).toBeEnabled());
    expect(screen.getByText(defaultWorkerModelCopy.sameAsChat)).toBeInTheDocument();
  });
});

describe('Settings > Configuration editor', () => {
  async function openEditor() {
    render(<ConfigSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'Edit configuration' }));
  }

  /**
   * ⚠ **The row-level test, and the reason `isHostManagedConfigKey` exists.**
   *
   * This editor renders every non-secret key, and only six of them 409. Fails
   * against a code path that never disables a row — but it would ALSO fail a
   * lazy fix that disabled the whole page, because `OLLAMA_TIMEOUT` here must
   * stay editable: it is not a capability key, so it still saves from a
   * browser. `BIOROUTER_MODEL` is frozen since 2026-10, because `ollama`'s
   * `tier()` reads the model name (a `-cloud` tag is Public).
   */
  it('freezes only the keys the daemon actually refuses', async () => {
    browser();
    // `ollama`, so the editor's own provider-prefix filter keeps the two
    // `OLLAMA_*` rows on screen — one a capability key, one not, which is the
    // pair that separates a per-key guard from a per-page one.
    mocks.currentProvider = 'ollama';
    mocks.config = {
      BIOROUTER_PROVIDER: 'ollama',
      OLLAMA_HOST: 'http://localhost:11434',
      BIOROUTER_MODEL: 'gpt-5.5',
      OLLAMA_TIMEOUT: '600',
    };
    await openEditor();

    for (const frozen of ['BIOROUTER_PROVIDER', 'OLLAMA_HOST', 'BIOROUTER_MODEL']) {
      const note = await screen.findByTestId(`host-managed-config-${frozen}`);
      const row = note.closest('.grid');
      expect(row).not.toBeNull();
      expect(within(row as HTMLElement).getByRole('textbox')).toBeDisabled();
      expect(within(row as HTMLElement).getByRole('button')).toBeDisabled();
    }

    expect(screen.queryByTestId('host-managed-config-OLLAMA_TIMEOUT')).toBeNull();
    const stillEditable = screen.getByDisplayValue('600');
    expect(stillEditable).toBeEnabled();
    fireEvent.change(stillEditable, { target: { value: '900' } });
    expect(stillEditable).toBeEnabled();
  });

  /**
   * W2-PRV-2, round 4. The daemon also refuses, to anyone it cannot prove is a
   * person, a change to a setting that decides where a provider sends its
   * requests and key: a host, an endpoint, the AWS endpoint overrides. A
   * browser never can prove one, so those rows are frozen too, with their own
   * reason, and a setting beside them that goes nowhere stays editable.
   */
  it('freezes the settings that decide where a provider sends its key', async () => {
    browser();
    mocks.currentProvider = 'openai';
    mocks.config = {
      BIOROUTER_PROVIDER: 'openai',
      OPENAI_HOST: 'https://gateway.example',
      OPENAI_TIMEOUT: '600',
      AWS_ENDPOINT_URL_BEDROCK_RUNTIME: 'https://vpce.example',
    };
    await openEditor();

    for (const frozen of ['OPENAI_HOST', 'AWS_ENDPOINT_URL_BEDROCK_RUNTIME']) {
      const note = await screen.findByTestId(`host-managed-config-${frozen}`);
      expect(note.textContent).toContain('where a provider sends its key');
      expect(note.textContent).not.toContain('the model comes from');
      const row = note.closest('.grid');
      expect(row).not.toBeNull();
      expect(within(row as HTMLElement).getByRole('textbox')).toBeDisabled();
      expect(within(row as HTMLElement).getByRole('button')).toBeDisabled();
    }
    expect(screen.queryByTestId('host-managed-config-OPENAI_TIMEOUT')).toBeNull();
    expect(screen.getByDisplayValue('600')).toBeEnabled();
  });

  /** The control: passes before and after. */
  it('leaves every row editable in the desktop application', async () => {
    mocks.currentProvider = 'ollama';
    mocks.config = { BIOROUTER_PROVIDER: 'ollama', OLLAMA_HOST: 'http://localhost:11434' };
    await openEditor();

    expect(await screen.findByDisplayValue('http://localhost:11434')).toBeEnabled();
    expect(screen.getByDisplayValue('ollama')).toBeEnabled();
    expect(screen.queryByTestId('host-managed-config-BIOROUTER_PROVIDER')).toBeNull();
    expect(screen.queryByTestId('host-managed-config-OLLAMA_HOST')).toBeNull();
  });

  it('leaves a provider host editable in the desktop application', async () => {
    mocks.currentProvider = 'openai';
    mocks.config = { BIOROUTER_PROVIDER: 'openai', OPENAI_HOST: 'https://gateway.example' };
    await openEditor();

    expect(await screen.findByDisplayValue('https://gateway.example')).toBeEnabled();
    expect(screen.queryByTestId('host-managed-config-OPENAI_HOST')).toBeNull();
  });
});

describe('The model controls in a browser the daemon admits to provider setup (SD-18)', () => {
  beforeEach(async () => {
    browser();
    mocks.getProviderSetupAccess.mockResolvedValue({ data: { allowed: true } });
    await loadProviderSetupAccess();
  });

  it('opens Switch models, with no host note', () => {
    render(<ModelSettingsButtons setView={vi.fn()} />);
    const button = screen.getByRole('button', { name: 'Switch models' });
    expect(button).toBeEnabled();
    expect(screen.queryByTestId('host-managed-model-note')).toBeNull();

    fireEvent.click(button);
    expect(screen.getByText('SWITCH-MODEL-MODAL')).toBeInTheDocument();
  });

  it('offers Reset provider and model', () => {
    render(<ResetProviderSection setView={vi.fn()} />);
    expect(screen.getByRole('button', { name: RESET_BUTTON })).toBeEnabled();
    expect(screen.queryByTestId('host-managed-model-note')).toBeNull();
  });

  it('leaves the provider and its host editable in the configuration editor', async () => {
    mocks.currentProvider = 'ollama';
    mocks.config = { BIOROUTER_PROVIDER: 'ollama', OLLAMA_HOST: 'http://localhost:11434' };
    render(<ConfigSettings />);
    fireEvent.click(await screen.findByRole('button', { name: 'Edit configuration' }));

    expect(await screen.findByDisplayValue('http://localhost:11434')).toBeEnabled();
    expect(screen.getByDisplayValue('ollama')).toBeEnabled();
    expect(screen.queryByTestId('host-managed-config-BIOROUTER_PROVIDER')).toBeNull();
    expect(screen.queryByTestId('host-managed-config-OLLAMA_HOST')).toBeNull();
  });
});
