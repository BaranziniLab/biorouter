import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { renderToString } from 'react-dom/server';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import ModelsSection from './ModelsSection';
import { defaultModelCopy, modelsDangerCopy } from './copy';
import { SETTINGS_SECTION_IDS } from '../settingsSections';

/**
 * The Models tab is four sections of rows (spec 3.13, DD-66): Default model (a Model row with a
 * Change… action and a Providers row with Manage…), Local models, Speech models, and the Danger
 * zone. These tests hold the anatomy and the deep-link ids; the dialogs, the inventory and the
 * speech models have their own.
 */

const mocks = vi.hoisted(() => ({
  read: vi.fn(),
  getProviders: vi.fn(),
  predefined: false,
  /** What the app already holds: the provider list and the model in force. */
  providersList: [] as unknown[],
  currentModel: 'gpt-5.6-sol' as string | null,
  currentProvider: 'versa_azure' as string | null,
  /** The daemon's two reads, with identities that hold still across renders. */
  getCurrentModelDisplayName: vi.fn(),
  getCurrentProviderDisplayName: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('../../../toasts', () => ({ toastError: mocks.toastError }));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({
    read: mocks.read,
    getProviders: mocks.getProviders,
    providersList: mocks.providersList,
    remove: vi.fn(),
  }),
}));

vi.mock('../../ModelAndProviderContext', () => ({
  UNKNOWN_PROVIDER_TITLE: 'Unknown provider',
  UNKNOWN_PROVIDER_MSG: 'Unknown provider message',
  useModelAndProvider: () => ({
    getCurrentModelDisplayName: mocks.getCurrentModelDisplayName,
    getCurrentProviderDisplayName: mocks.getCurrentProviderDisplayName,
    currentModel: mocks.currentModel,
    currentProvider: mocks.currentProvider,
  }),
}));

vi.mock('./subcomponents/SwitchModelModal', () => ({
  SwitchModelModal: () => <div>SWITCH-MODEL-MODAL</div>,
}));

vi.mock('./LocalModelInventory', () => ({
  default: () => <section id="settings-local-models">LOCAL-MODELS</section>,
}));

// Speech models (DD-66) has its own tests, `SpeechModelSection.test.tsx`, which render it against
// a fake daemon, and pin it absent on a serve browser.
vi.mock('./SpeechModelSection', () => ({
  default: () => <section id="settings-dictation">SPEECH-MODELS</section>,
}));

vi.mock('./predefinedModelsUtils', () => ({
  getPredefinedModelsFromEnv: () => [],
  shouldShowPredefinedModels: () => mocks.predefined,
  getModelDisplayName: (name: string) => name,
  getProviderDisplayName: () => '',
}));

describe('ModelsSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.predefined = false;
    mocks.providersList = [];
    mocks.currentModel = 'gpt-5.6-sol';
    mocks.currentProvider = 'versa_azure';
    mocks.read.mockResolvedValue('');
    mocks.getProviders.mockResolvedValue([]);
    mocks.getCurrentModelDisplayName.mockResolvedValue('gpt-5.6-sol');
    mocks.getCurrentProviderDisplayName.mockResolvedValue('Versa Azure');
  });

  it('holds four sections whose ids the Settings deep links scroll to, Speech models third', async () => {
    const { container } = render(<ModelsSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    expect(container.querySelector(`#${SETTINGS_SECTION_IDS.defaultModel}`)).not.toBeNull();
    expect(container.querySelector(`#${SETTINGS_SECTION_IDS.localModels}`)).not.toBeNull();
    expect(container.querySelector(`#${SETTINGS_SECTION_IDS.dictation}`)).not.toBeNull();
    expect(container.querySelector(`#${SETTINGS_SECTION_IDS.modelsDangerZone}`)).not.toBeNull();
    // DD-66: between the local model inventory and the danger zone, in the tab's own order.
    const sections = [...container.querySelectorAll('#models > section')].map((s) => s.id);
    expect(sections).toEqual([
      SETTINGS_SECTION_IDS.defaultModel,
      SETTINGS_SECTION_IDS.localModels,
      SETTINGS_SECTION_IDS.dictation,
      SETTINGS_SECTION_IDS.modelsDangerZone,
    ]);
    const dangerZone = container.querySelector(`#${SETTINGS_SECTION_IDS.modelsDangerZone}`);
    expect(
      within(dangerZone as HTMLElement).getByRole('heading', { name: modelsDangerCopy.section })
    ).toBeInTheDocument();
  });

  it('shows the model and provider as the Model row’s value, beside a Change… button', async () => {
    const user = userEvent.setup();
    render(<ModelsSection setView={vi.fn()} />);

    expect(await screen.findByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();
    // "Change…" is what it says; the dialog it opens keeps its name "Switch models".
    const change = screen.getByRole('button', { name: defaultModelCopy.changeName });
    expect(change).toHaveTextContent(defaultModelCopy.change);

    await user.click(change);
    expect(screen.getByText('SWITCH-MODEL-MODAL')).toBeInTheDocument();
  });

  it('opens the provider catalog from the Providers row', async () => {
    const user = userEvent.setup();
    const setView = vi.fn();
    render(<ModelsSection setView={setView} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    const manage = screen.getByRole('button', { name: defaultModelCopy.manageName });
    expect(manage).toHaveTextContent(defaultModelCopy.manage);
    await user.click(manage);
    expect(setView).toHaveBeenCalledWith('ConfigureProviders');
  });

  it('has no Providers row when the deployment pins its models', async () => {
    mocks.predefined = true;
    render(<ModelsSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    expect(
      screen.queryByRole('button', { name: defaultModelCopy.manageName })
    ).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: defaultModelCopy.changeName })).toBeInTheDocument();
  });

  it('puts the explanations in InfoTips and no description paragraph in a row', async () => {
    const { container } = render(<ModelsSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    expect(
      screen.getByRole('button', { name: `About ${defaultModelCopy.section}` })
    ).toBeInTheDocument();
    expect(container.querySelector('.biorouter-settings-row p')).toBeNull();
  });

  // #575: a fresh install with no provider configured opened Settings on a "Provider name
  // lookup" error toast, which then sat over whatever the person pinned next. No provider is not
  // a broken config; a config naming a provider nobody knows still is.
  describe('the unknown-provider toast', () => {
    const noDisplayName = (model: string) => {
      mocks.currentModel = null;
      mocks.currentProvider = null;
      mocks.getCurrentModelDisplayName.mockResolvedValue(model);
      mocks.getCurrentProviderDisplayName.mockResolvedValue('');
    };

    it.each([null, ''])('stays quiet when no provider is configured (%j)', async (unset) => {
      noDisplayName('Select Model');
      mocks.read.mockResolvedValue(unset);
      mocks.getProviders.mockResolvedValue([
        { name: 'anthropic', metadata: { display_name: 'Anthropic' } },
      ]);
      render(<ModelsSection setView={vi.fn()} />);

      expect(await screen.findByText('Select Model')).toBeInTheDocument();
      await vi.waitFor(() => expect(mocks.getProviders).toHaveBeenCalled());
      expect(mocks.toastError).not.toHaveBeenCalled();
    });

    it('still warns when the config names a provider the list does not know', async () => {
      noDisplayName('gpt-5.6-sol');
      mocks.read.mockResolvedValue('retired_provider');
      mocks.getProviders.mockResolvedValue([
        { name: 'anthropic', metadata: { display_name: 'Anthropic' } },
      ]);
      render(<ModelsSection setView={vi.fn()} />);

      await vi.waitFor(() =>
        expect(mocks.toastError).toHaveBeenCalledWith({
          title: 'Unknown provider',
          msg: 'Unknown provider message',
        })
      );
      expect(await screen.findByText('GPT-5.6 Sol · retired_provider')).toBeInTheDocument();
    });
  });

  describe('the Model row on a tab switch (V4-R7-1, principle 9)', () => {
    const provider = (name: string, display: string) => ({
      name,
      metadata: { display_name: display },
    });
    const skeletons = (container: HTMLElement) =>
      container.querySelectorAll('[data-slot="skeleton"]');
    /** A daemon that has not answered yet, so only what the app already holds can be on screen. */
    const daemonSilent = () => {
      mocks.getCurrentModelDisplayName.mockReturnValue(new Promise(() => {}));
      mocks.getCurrentProviderDisplayName.mockReturnValue(new Promise(() => {}));
    };

    it('paints the model and provider in the first render, with no skeleton, before the daemon answers', () => {
      mocks.providersList = [provider('versa_azure', 'Versa Azure')];
      daemonSilent();
      const { container } = render(<ModelsSection setView={vi.fn()} />);

      // Read synchronously: nothing has awaited, so this is the first committed frame.
      expect(screen.getByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();
      expect(skeletons(container)).toHaveLength(0);
    });

    it('has the value in the render itself, not set by an effect after the first frame', () => {
      // `render` flushes effects inside `act`, so it cannot tell a value drawn in the first frame
      // from one an effect wrote right after it. A server render runs no effects: what it returns
      // is exactly what the first frame holds.
      mocks.providersList = [provider('versa_azure', 'Versa Azure')];
      daemonSilent();
      const html = renderToString(<ModelsSection setView={vi.fn()} />);

      expect(html).toContain('GPT-5.6 Sol · Versa Azure');
      expect(html).not.toContain('data-slot="skeleton"');

      mocks.providersList = [];
      expect(renderToString(<ModelsSection setView={vi.fn()} />)).toContain('data-slot="skeleton"');
    });

    it('keeps the same value on screen when the daemon then answers with the same words', async () => {
      mocks.providersList = [provider('versa_azure', 'Versa Azure')];
      const { container } = render(<ModelsSection setView={vi.fn()} />);
      const value = screen.getByText('GPT-5.6 Sol · Versa Azure');

      await vi.waitFor(() => expect(mocks.getCurrentProviderDisplayName).toHaveBeenCalled());
      await Promise.resolve();
      // The same node, not a skeleton and then a new one.
      expect(screen.getByText('GPT-5.6 Sol · Versa Azure')).toBe(value);
      expect(skeletons(container)).toHaveLength(0);
    });

    it('waits on a skeleton only when the app cannot say yet, then shows the daemon’s answer', async () => {
      mocks.providersList = [];
      const { container } = render(<ModelsSection setView={vi.fn()} />);

      expect(skeletons(container)).toHaveLength(1);
      expect(await screen.findByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();
      expect(skeletons(container)).toHaveLength(0);
    });

    it('waits on a skeleton for a provider the list does not know, not half a sentence', () => {
      mocks.providersList = [provider('anthropic', 'Anthropic')];
      daemonSilent();
      const { container } = render(<ModelsSection setView={vi.fn()} />);

      expect(skeletons(container)).toHaveLength(1);
      expect(screen.queryByText(/GPT-5\.6 Sol/)).not.toBeInTheDocument();
    });

    it('changes the words at once when the model in force changes, never the old model beside the new', () => {
      mocks.providersList = [
        provider('versa_azure', 'Versa Azure'),
        provider('anthropic', 'Anthropic'),
      ];
      daemonSilent();
      const { rerender, container } = render(<ModelsSection setView={vi.fn()} />);
      expect(screen.getByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();

      mocks.currentModel = 'claude-opus-5';
      mocks.currentProvider = 'anthropic';
      rerender(<ModelsSection setView={vi.fn()} />);

      expect(screen.getByText('Claude Opus 5 · Anthropic')).toBeInTheDocument();
      expect(screen.queryByText(/GPT-5\.6 Sol/)).not.toBeInTheDocument();
      expect(skeletons(container)).toHaveLength(0);
    });
  });
});
