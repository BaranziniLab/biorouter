import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { renderToString } from 'react-dom/server';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import InUseSection from './InUseSection';
import { defaultModelCopy } from '../settings/models/copy';
import { SETTINGS_SECTION_IDS } from '../settings/settingsSections';
import { inUseCopy } from './copy';

/**
 * The Models page's In use section (models page design PR 2): the New chats row (the model in
 * force with Change…), the Default worker model and the Crew task model, moved from Settings'
 * Models tab with the same reading of the model in force. These tests moved with it from
 * `ModelsSection.test.tsx`; the dialogs and the two other rows have their own.
 */

const mocks = vi.hoisted(() => ({
  read: vi.fn(),
  getProviders: vi.fn(),
  /** What the app already holds: the provider list and the model in force. */
  providersList: [] as unknown[],
  currentModel: 'gpt-5.6-sol' as string | null,
  currentProvider: 'versa_azure' as string | null,
  /** The daemon's two reads, with identities that hold still across renders. */
  getCurrentModelDisplayName: vi.fn(),
  getCurrentProviderDisplayName: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('../../toasts', () => ({ toastError: mocks.toastError }));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    read: mocks.read,
    getProviders: mocks.getProviders,
    providersList: mocks.providersList,
    remove: vi.fn(),
  }),
}));

vi.mock('../ModelAndProviderContext', () => ({
  UNKNOWN_PROVIDER_TITLE: 'Unknown provider',
  UNKNOWN_PROVIDER_MSG: 'Unknown provider message',
  useModelAndProvider: () => ({
    getCurrentModelDisplayName: mocks.getCurrentModelDisplayName,
    getCurrentProviderDisplayName: mocks.getCurrentProviderDisplayName,
    currentModel: mocks.currentModel,
    currentProvider: mocks.currentProvider,
  }),
}));

vi.mock('../settings/models/subcomponents/SwitchModelModal', () => ({
  SwitchModelModal: () => <div>SWITCH-MODEL-MODAL</div>,
}));

vi.mock('../settings/models/predefinedModelsUtils', () => ({
  getPredefinedModelsFromEnv: () => [],
  shouldShowPredefinedModels: () => false,
  getModelDisplayName: (name: string) => name,
  getProviderDisplayName: () => '',
}));

describe('InUseSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.providersList = [];
    mocks.currentModel = 'gpt-5.6-sol';
    mocks.currentProvider = 'versa_azure';
    mocks.read.mockResolvedValue('');
    mocks.getProviders.mockResolvedValue([]);
    mocks.getCurrentModelDisplayName.mockResolvedValue('gpt-5.6-sol');
    mocks.getCurrentProviderDisplayName.mockResolvedValue('Versa Azure');
  });

  it('is the section the old default model deep link scrolls to, titled In use', async () => {
    const { container } = render(<InUseSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    const section = container.querySelector(`#${SETTINGS_SECTION_IDS.defaultModel}`);
    expect(section).not.toBeNull();
    expect(
      within(section as HTMLElement).getByRole('heading', { name: inUseCopy.section })
    ).toBeInTheDocument();
    // The row of the model new chats start on.
    expect(screen.getByText(inUseCopy.newChats)).toBeInTheDocument();
  });

  it('shows the model and provider as the Model row’s value, beside a Change… button', async () => {
    const user = userEvent.setup();
    render(<InUseSection setView={vi.fn()} />);

    expect(await screen.findByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();
    // "Change…" is what it says; the dialog it opens keeps its name "Switch models".
    const change = screen.getByRole('button', { name: defaultModelCopy.changeName });
    expect(change).toHaveTextContent(defaultModelCopy.change);

    await user.click(change);
    expect(screen.getByText('SWITCH-MODEL-MODAL')).toBeInTheDocument();
  });

  it('has no Providers row: the page’s Chat models section is the provider catalog itself', async () => {
    render(<InUseSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    expect(screen.queryByRole('button', { name: 'Configure providers' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: defaultModelCopy.changeName })).toBeInTheDocument();
  });

  it('puts the explanations in InfoTips and no description paragraph in a row', async () => {
    const { container } = render(<InUseSection setView={vi.fn()} />);
    await screen.findByText('GPT-5.6 Sol · Versa Azure');

    expect(screen.getByRole('button', { name: `About ${inUseCopy.section}` })).toBeInTheDocument();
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
      render(<InUseSection setView={vi.fn()} />);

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
      render(<InUseSection setView={vi.fn()} />);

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
      const { container } = render(<InUseSection setView={vi.fn()} />);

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
      const html = renderToString(<InUseSection setView={vi.fn()} />);

      expect(html).toContain('GPT-5.6 Sol · Versa Azure');
      expect(html).not.toContain('data-slot="skeleton"');

      mocks.providersList = [];
      expect(renderToString(<InUseSection setView={vi.fn()} />)).toContain('data-slot="skeleton"');
    });

    it('keeps the same value on screen when the daemon then answers with the same words', async () => {
      mocks.providersList = [provider('versa_azure', 'Versa Azure')];
      const { container } = render(<InUseSection setView={vi.fn()} />);
      const value = screen.getByText('GPT-5.6 Sol · Versa Azure');

      await vi.waitFor(() => expect(mocks.getCurrentProviderDisplayName).toHaveBeenCalled());
      await Promise.resolve();
      // The same node, not a skeleton and then a new one.
      expect(screen.getByText('GPT-5.6 Sol · Versa Azure')).toBe(value);
      expect(skeletons(container)).toHaveLength(0);
    });

    it('waits on a skeleton only when the app cannot say yet, then shows the daemon’s answer', async () => {
      mocks.providersList = [];
      const { container } = render(<InUseSection setView={vi.fn()} />);

      expect(skeletons(container)).toHaveLength(1);
      expect(await screen.findByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();
      expect(skeletons(container)).toHaveLength(0);
    });

    it('waits on a skeleton for a provider the list does not know, not half a sentence', () => {
      mocks.providersList = [provider('anthropic', 'Anthropic')];
      daemonSilent();
      const { container } = render(<InUseSection setView={vi.fn()} />);

      expect(skeletons(container)).toHaveLength(1);
      expect(screen.queryByText(/GPT-5\.6 Sol/)).not.toBeInTheDocument();
    });

    it('changes the words at once when the model in force changes, never the old model beside the new', () => {
      mocks.providersList = [
        provider('versa_azure', 'Versa Azure'),
        provider('anthropic', 'Anthropic'),
      ];
      daemonSilent();
      const { rerender, container } = render(<InUseSection setView={vi.fn()} />);
      expect(screen.getByText('GPT-5.6 Sol · Versa Azure')).toBeInTheDocument();

      mocks.currentModel = 'claude-opus-5';
      mocks.currentProvider = 'anthropic';
      rerender(<InUseSection setView={vi.fn()} />);

      expect(screen.getByText('Claude Opus 5 · Anthropic')).toBeInTheDocument();
      expect(screen.queryByText(/GPT-5\.6 Sol/)).not.toBeInTheDocument();
      expect(skeletons(container)).toHaveLength(0);
    });
  });
});
