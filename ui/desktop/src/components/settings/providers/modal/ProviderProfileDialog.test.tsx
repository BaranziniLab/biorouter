import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProviderProfile, ProviderProfileProvider } from '../../../../api';
import { ProviderProfileDialog } from './ProviderProfileDialog';
import { ACCOUNT_NAME_RULE } from '../accountName';
import { BROWSER_SURFACE_MARKER } from '../../../../utils/surface';

const mocks = vi.hoisted(() => ({
  deleteProviderProfile: vi.fn(),
  upsertProviderProfile: vi.fn(),
  renameProviderAccount: vi.fn(),
  onChange: vi.fn(),
  onRemoved: vi.fn(),
  onCheck: vi.fn(),
  onChoose: vi.fn(),
  onClose: vi.fn(),
  userActionHeaders: vi.fn(),
  checkProvider: vi.fn(),
  getSetupFields: vi.fn(),
  listProviderProfiles: vi.fn(),
  fetchAccountStatus: vi.fn(),
  removeAccount: vi.fn(),
}));

vi.mock('../../../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../../api')>()),
  deleteProviderProfile: mocks.deleteProviderProfile,
  upsertProviderProfile: mocks.upsertProviderProfile,
  renameProviderAccount: mocks.renameProviderAccount,
  checkProvider: mocks.checkProvider,
  getSetupFields: mocks.getSetupFields,
  listProviderProfiles: mocks.listProviderProfiles,
}));

vi.mock('../../../../utils/userAction', () => ({
  userActionHeaders: mocks.userActionHeaders,
}));

vi.mock('../../../onboarding/codingAgentStatus', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../onboarding/codingAgentStatus')>()),
  fetchAccountStatus: mocks.fetchAccountStatus,
  removeAccount: mocks.removeAccount,
}));

const codexAccount = (state: string, over: Record<string, unknown> = {}) => ({
  account: 'codex@work',
  provider: 'codex',
  displayName: 'Codex (work)',
  main: false,
  state,
  loginCommand: 'biorouter models profile login codex@work',
  ...over,
});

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
  reduced: false,
  chats: 0,
};

function showDialog(props: Partial<Parameters<typeof ProviderProfileDialog>[0]> = {}) {
  render(
    <ProviderProfileDialog
      provider={openai}
      providerName="OpenAI"
      takenNames={['work', 'Home']}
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
  mocks.renameProviderAccount.mockResolvedValue({});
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

  it('refuses a name the provider already has, in any case, before anything is sent', () => {
    showDialog();
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
      target: { value: 'WORK' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'another-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    expect(screen.getByText('You already have an OpenAI account named WORK.')).toBeInTheDocument();
    expect(mocks.checkProvider).not.toHaveBeenCalled();
    expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
  });

  it('refuses a name that breaks the rule', () => {
    showDialog();
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
      target: { value: 'bad (name)' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'lab-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    expect(screen.getByText(ACCOUNT_NAME_RULE)).toBeInTheDocument();
    expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
  });

  it('sends a new account by its name, and lets the daemon derive its id', async () => {
    showDialog();
    expect(screen.getByRole('dialog', { name: 'Add another OpenAI account' })).toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
      target: { value: '  Wet   Lab ' },
    });
    fireEvent.change(screen.getByLabelText(/api key/i, { selector: 'input' }), {
      target: { value: 'lab-key' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.upsertProviderProfile).toHaveBeenCalled());
    expect(mocks.upsertProviderProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        body: { provider: 'openai', name: 'Wet Lab', values: { OPENAI_API_KEY: 'lab-key' } },
      })
    );
  });

  it('renames a saved account without touching its settings, its id or its key', async () => {
    showDialog({ initialProfile: { ...work, name: 'Work' }, available: true });
    expect(screen.getByRole('dialog', { name: 'Configure OpenAI (Work)' })).toBeInTheDocument();
    const name = screen.getByRole('textbox', { name: 'Name' });
    expect(name).toHaveValue('Work');
    expect(screen.queryByRole('button', { name: 'Save' })).not.toBeInTheDocument();

    fireEvent.change(name, { target: { value: 'Day job' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.renameProviderAccount).toHaveBeenCalled());
    expect(mocks.renameProviderAccount).toHaveBeenCalledWith(
      expect.objectContaining({
        body: { target: 'openai@work', name: 'Day job' },
        headers: { 'X-User-Action': 'proof' },
      })
    );
    expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
    expect(mocks.checkProvider).not.toHaveBeenCalled();
    await waitFor(() => expect(mocks.onChange).toHaveBeenCalled());
    expect(
      await screen.findByRole('dialog', { name: 'Configure OpenAI (Day job)' })
    ).toBeInTheDocument();
  });

  it('shows the daemon refusal of a taken name in its words', async () => {
    mocks.renameProviderAccount.mockRejectedValue('You already have an OpenAI account named Lab.');
    showDialog({ initialProfile: work, available: true, takenNames: [] });
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
      target: { value: 'Lab' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));

    expect(
      await screen.findByText('You already have an OpenAI account named Lab.')
    ).toBeInTheDocument();
  });

  it('shows a native account its own sign-in, and offers a model once it reads signed in', async () => {
    mocks.fetchAccountStatus
      .mockResolvedValueOnce(codexAccount('not_signed_in'))
      .mockResolvedValueOnce(codexAccount('signed_in', { hint: 'a…@example.com', plan: 'plus' }));
    showDialog({
      provider: { provider: 'codex', native: true, config_keys: [] },
      providerName: 'Codex',
      initialProfile: { ...work, provider: 'codex', selector: 'codex@work' },
    });

    expect(screen.getByText('biorouter models profile login codex@work')).toBeInTheDocument();
    expect(await screen.findByText('Not signed in')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Choose model' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Check again' }));
    expect(await screen.findByText('Signed in as a…@example.com · Plus')).toBeInTheDocument();
    fireEvent.click(await screen.findByRole('button', { name: 'Choose model' }));

    expect(mocks.fetchAccountStatus).toHaveBeenCalledWith('codex@work');
    expect(mocks.onCheck).not.toHaveBeenCalled();
    expect(mocks.onChoose).toHaveBeenCalledWith('codex@work');
  });

  it('adds a Claude Code account with one name field, then shows its sign-in', async () => {
    mocks.upsertProviderProfile.mockResolvedValue({
      data: {
        provider: 'claude_code',
        alias: 'lab',
        name: 'Lab',
        selector: 'claude_code@lab',
        configured_secrets: [],
        settings: {},
        reduced: false,
        chats: 0,
      },
    });
    mocks.fetchAccountStatus.mockResolvedValue({
      ...codexAccount('not_signed_in'),
      account: 'claude_code@lab',
      provider: 'claude_code',
      displayName: 'Claude Code (Lab)',
    });
    showDialog({
      provider: { provider: 'claude_code', native: true, config_keys: [] },
      providerName: 'Claude Code',
      takenNames: [],
    });

    expect(
      screen.getByRole('dialog', { name: 'Add another Claude Code account' })
    ).toBeInTheDocument();
    expect(screen.getByPlaceholderText('For example, Lab')).toBeInTheDocument();
    expect(
      screen.getByText(
        "Biorouter keeps this account in its own folder. You sign in on Claude's own page."
      )
    ).toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), { target: { value: 'Lab' } });
    fireEvent.click(screen.getByRole('button', { name: 'Add and sign in' }));

    expect(
      await screen.findByText('biorouter models profile login claude_code@lab')
    ).toBeInTheDocument();
    expect(mocks.upsertProviderProfile).toHaveBeenCalledWith(
      expect.objectContaining({ body: { provider: 'claude_code', name: 'Lab', values: {} } })
    );
    expect(mocks.onCheck).not.toHaveBeenCalled();
  });

  /**
   * SV-6 of checkpoint 2's preview 2: a browser connected to `biorouter serve` cannot run the
   * sign-in, so a new Claude Code account is added in a terminal on the computer running Biorouter.
   * The dialog shows that command, echoing the typed name, and Check again; never "Add and sign
   * in" (several-accounts.md, "Signing in").
   */
  it('on a served page, shows the add command and Check again instead of Add and sign in', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    try {
      mocks.listProviderProfiles.mockResolvedValueOnce({ data: { profiles: [], providers: [] } });
      mocks.listProviderProfiles.mockResolvedValueOnce({
        data: {
          profiles: [
            {
              provider: 'claude_code',
              alias: 'wet-lab',
              name: 'Wet lab',
              selector: 'claude_code@wet-lab',
              configured_secrets: [],
              settings: {},
              reduced: false,
              chats: 0,
            },
          ],
          providers: [],
        },
      });
      mocks.fetchAccountStatus.mockResolvedValue({
        ...codexAccount('not_signed_in'),
        account: 'claude_code@wet-lab',
        provider: 'claude_code',
        displayName: 'Claude Code (Wet lab)',
      });
      showDialog({
        provider: { provider: 'claude_code', native: true, config_keys: [] },
        providerName: 'Claude Code',
        takenNames: [],
      });

      expect(screen.queryByRole('button', { name: 'Add and sign in' })).toBeNull();
      expect(screen.getByTestId('account-add-command')).toHaveTextContent(
        'Run this in a terminal on the computer running Biorouter.'
      );
      fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
        target: { value: 'Wet lab' },
      });
      expect(
        screen.getByText("biorouter models profile set claude_code --name 'Wet lab'")
      ).toBeInTheDocument();

      // Enter in the name field adds nothing from the page.
      fireEvent.submit(screen.getByRole('textbox', { name: 'Name' }).closest('form')!);
      expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();

      // Not added yet: said, and the command stays.
      fireEvent.click(screen.getByRole('button', { name: 'Check again' }));
      expect(await screen.findByRole('alert')).toHaveTextContent(
        'No account named Wet lab yet. Run the command above, then choose Check again.'
      );

      // Added on the host: the dialog shows the account and its own sign-in command.
      fireEvent.click(screen.getByRole('button', { name: 'Check again' }));
      expect(
        await screen.findByText('biorouter models profile login claude_code@wet-lab')
      ).toBeInTheDocument();
      expect(
        screen.getByRole('dialog', { name: 'Configure Claude Code (Wet lab)' })
      ).toBeInTheDocument();
      expect(screen.queryByTestId('account-add-command')).toBeNull();
      expect(screen.queryByRole('button', { name: 'Sign in' })).toBeNull();
      expect(mocks.upsertProviderProfile).not.toHaveBeenCalled();
      expect(mocks.onChange).toHaveBeenCalled();
    } finally {
      delete document.documentElement.dataset.biorouterSurface;
    }
  });

  it('offers Remove anyway when a native account could not be signed out', async () => {
    mocks.fetchAccountStatus.mockResolvedValue(codexAccount('signed_in'));
    mocks.removeAccount
      .mockResolvedValueOnce({
        removed: false,
        message: 'Codex did not confirm the sign-out.',
        mayRemoveAnyway: true,
      })
      .mockResolvedValueOnce({ removed: true });
    showDialog({
      provider: { provider: 'codex', native: true, config_keys: [] },
      providerName: 'Codex',
      initialProfile: { ...work, provider: 'codex', selector: 'codex@work' },
    });

    fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
    fireEvent.click(screen.getByRole('button', { name: 'Remove account' }));
    expect(await screen.findByText('Codex did not confirm the sign-out.')).toBeInTheDocument();
    expect(
      screen.getByText(
        'The sign-in may keep working until it ends; you can end it from your ChatGPT account settings.'
      )
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Remove anyway' }));

    await waitFor(() => expect(mocks.onClose).toHaveBeenCalled());
    expect(mocks.removeAccount).toHaveBeenNthCalledWith(1, 'codex@work', false);
    expect(mocks.removeAccount).toHaveBeenNthCalledWith(2, 'codex@work', true);
    expect(mocks.deleteProviderProfile).not.toHaveBeenCalled();
  });

  it('confirms removal and sends the exact profile identity', async () => {
    showDialog({ initialProfile: { ...work, chats: 3 }, available: true });
    fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
    expect(mocks.deleteProviderProfile).not.toHaveBeenCalled();
    // The confirmation counts the saved chats on the account, and names none of them.
    expect(
      screen.getByText(/Chats on it \(3\) will ask you to choose another model\./)
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Remove account' }));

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
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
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
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), {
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
