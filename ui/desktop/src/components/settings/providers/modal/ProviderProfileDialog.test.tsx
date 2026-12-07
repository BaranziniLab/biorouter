import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProviderProfile, ProviderProfileProvider } from '../../../../api';
import { ProviderProfileDialog } from './ProviderProfileDialog';

const mocks = vi.hoisted(() => ({
  deleteProviderProfile: vi.fn(),
  upsertProviderProfile: vi.fn(),
  onChange: vi.fn(),
  onRemoved: vi.fn(),
  onCheck: vi.fn(),
  onChoose: vi.fn(),
  onClose: vi.fn(),
  userActionHeaders: vi.fn(),
  checkProvider: vi.fn(),
  getSetupFields: vi.fn(),
}));

vi.mock('../../../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../../api')>()),
  deleteProviderProfile: mocks.deleteProviderProfile,
  upsertProviderProfile: mocks.upsertProviderProfile,
  checkProvider: mocks.checkProvider,
  getSetupFields: mocks.getSetupFields,
}));

vi.mock('../../../../utils/userAction', () => ({
  userActionHeaders: mocks.userActionHeaders,
}));

const openai: ProviderProfileProvider = {
  provider: 'openai',
  native: false,
  config_keys: [
    { name: 'OPENAI_API_KEY', required: true, secret: true, oauth_flow: false },
    { name: 'OPENAI_HOST', required: false, secret: false, oauth_flow: false },
  ],
};

const work: ProviderProfile = {
  provider: 'openai',
  alias: 'work',
  selector: 'openai@work',
  configured_secrets: ['OPENAI_API_KEY'],
  settings: { OPENAI_HOST: 'https://work.example' },
};

function showDialog(props: Partial<Parameters<typeof ProviderProfileDialog>[0]> = {}) {
  render(
    <ProviderProfileDialog
      provider={openai}
      providerName="OpenAI"
      existingAliases={['work']}
      available={false}
      hostManaged={false}
      onChange={mocks.onChange}
      onRemoved={mocks.onRemoved}
      onCheck={mocks.onCheck}
      onChoose={mocks.onChoose}
      onClose={mocks.onClose}
      {...props}
    />
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.upsertProviderProfile.mockResolvedValue({ data: work });
  mocks.onCheck.mockResolvedValue(true);
  mocks.userActionHeaders.mockResolvedValue({ 'X-User-Action': 'proof' });
  mocks.checkProvider.mockResolvedValue({ data: {} });
  mocks.getSetupFields.mockResolvedValue({ data: { difference: null } });
});

describe('provider profile configuration', () => {
  it('keeps a saved API key out of settings edits and chooses the exact account', async () => {
    showDialog({ initialProfile: work, available: true });

    expect(screen.getByLabelText(/api key/i, { selector: 'input' })).toHaveValue('');
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    fireEvent.change(screen.getByRole('textbox', { name: /host/i }), {
      target: { value: 'https://new.example' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.onChoose).toHaveBeenCalledWith('openai@work'));
    expect(mocks.upsertProviderProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        body: {
          provider: 'openai',
          alias: 'work',
          values: { OPENAI_HOST: 'https://new.example' },
        },
      })
    );
  });

  it('writes a replacement key only to the profile being edited', async () => {
    showDialog({ initialProfile: work, available: true });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'new-profile-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.onChoose).toHaveBeenCalledWith('openai@work'));
    expect(mocks.upsertProviderProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        body: { provider: 'openai', alias: 'work', values: { OPENAI_API_KEY: 'new-profile-key' } },
        headers: { 'X-User-Action': 'proof' },
      })
    );
  });

  it('prevents an existing alias from being overwritten from the add form', () => {
    showDialog();
    fireEvent.change(screen.getByRole('textbox', { name: 'Profile name' }), {
      target: { value: 'work' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'another-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    expect(screen.getByText('A profile with this name already exists.')).toBeInTheDocument();
    expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
  });

  it('rechecks the native alias after directing sign-in to its own terminal command', async () => {
    showDialog({
      provider: { provider: 'codex', native: true, config_keys: [] },
      providerName: 'Codex',
      initialProfile: { ...work, provider: 'codex', selector: 'codex@work' },
    });

    expect(screen.getByText('biorouter models profile login codex@work')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Choose model' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Check sign-in' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Choose model' }));

    expect(mocks.onCheck).toHaveBeenCalledWith('codex@work');
    expect(mocks.onChoose).toHaveBeenCalledWith('codex@work');
  });

  it('confirms removal and sends the exact profile identity', async () => {
    showDialog({ initialProfile: work, available: true });
    fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
    expect(mocks.deleteProviderProfile).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Remove profile' }));

    await waitFor(() => expect(mocks.onClose).toHaveBeenCalled());
    expect(mocks.deleteProviderProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        path: { provider: 'openai', alias: 'work' },
        headers: { 'X-User-Action': 'proof' },
      })
    );
  });

  it('checks a new account in its own candidate scope before saving it', async () => {
    showDialog();
    fireEvent.change(screen.getByRole('textbox', { name: 'Profile name' }), {
      target: { value: 'lab' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'lab-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.upsertProviderProfile).toHaveBeenCalled());
    expect(mocks.checkProvider).toHaveBeenCalledWith(
      expect.objectContaining({
        body: {
          provider: 'openai',
          live: true,
          candidate: { OPENAI_API_KEY: 'lab-key' },
          account: 'new',
        },
      })
    );
    expect(mocks.checkProvider.mock.invocationCallOrder[0]).toBeLessThan(
      mocks.upsertProviderProfile.mock.invocationCallOrder[0]
    );
  });

  it('saves nothing when the candidate check refuses the key', async () => {
    mocks.checkProvider.mockRejectedValue('The provider refused this key.');
    showDialog();
    fireEvent.change(screen.getByRole('textbox', { name: 'Profile name' }), {
      target: { value: 'lab' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'bad-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    expect(await screen.findByText('The provider refused this key.')).toBeInTheDocument();
    expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
  });

  it('asks what the first setup asks: the key above, defaults behind Advanced, no hidden field', async () => {
    mocks.getSetupFields.mockResolvedValue({
      data: { difference: 'A second account needs its own key.' },
    });
    showDialog({
      providerName: 'Versa API Azure',
      provider: {
        provider: 'versa_azure',
        native: false,
        config_keys: [
          { name: 'VERSA_AZURE_API_KEY', required: true, secret: true, place: 'main' },
          {
            name: 'VERSA_AZURE_DEPLOYMENT_NAME',
            required: false,
            secret: false,
            place: 'hidden',
          },
          {
            name: 'VERSA_AZURE_ENDPOINT',
            required: false,
            secret: false,
            default: 'https://unified-api.ucsf.edu/general',
            place: 'advanced',
          },
          {
            name: 'VERSA_AZURE_API_VERSION',
            required: false,
            secret: false,
            default: '2025-01-01-preview',
            place: 'advanced',
          },
        ],
      } as ProviderProfileProvider,
    });

    expect(screen.queryByRole('textbox', { name: /endpoint/i })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    expect(screen.getByRole('textbox', { name: /endpoint/i })).toHaveValue(
      'https://unified-api.ucsf.edu/general'
    );
    expect(screen.getByDisplayValue('2025-01-01-preview')).toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: /deployment/i })).not.toBeInTheDocument();
    expect(await screen.findByText('A second account needs its own key.')).toBeInTheDocument();
    expect(mocks.getSetupFields).toHaveBeenCalledWith(
      expect.objectContaining({ path: { target: 'versa_azure' }, query: { account: 'new' } })
    );
  });
});
