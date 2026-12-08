import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import InstitutionalSetupCard from './InstitutionalSetupCard';
import { institutionalCopy } from './copy';
import type { ProviderDetails } from '../../api';

/**
 * The two Versa rows as the daemon serves them: the setup fields (`providers/setup_fields.rs`)
 * carry the endpoint and version defaults, taken from the provider modules' own constants.
 */
const versaRow = (name: string, keys: Array<[string, boolean, string | null]>) =>
  ({
    name,
    is_configured: false,
    provider_type: 'Builtin',
    metadata: {
      name,
      display_name: name,
      description: '',
      default_model: '',
      known_models: [],
      model_doc_link: '',
      config_keys: keys.map(([key, secret, value]) => ({
        name: key,
        required: value === null,
        secret,
        default: value,
        place: value === null ? 'main' : 'advanced',
      })),
    },
  }) as unknown as ProviderDetails;
const VERSA_AZURE = versaRow('versa_azure', [
  ['VERSA_AZURE_API_KEY', true, null],
  ['VERSA_AZURE_ENDPOINT', false, 'https://unified-api.ucsf.edu/general'],
  ['VERSA_AZURE_API_VERSION', false, '2025-01-01-preview'],
]);
const VERSA_BEDROCK = versaRow('versa_bedrock', [
  ['VERSA_BEDROCK_ACCESS_KEY_ID', true, null],
  ['VERSA_BEDROCK_SECRET_ACCESS_KEY', true, null],
  ['VERSA_BEDROCK_ENDPOINT', false, 'https://unified-api.ucsf.edu/general/awsai'],
  ['VERSA_BEDROCK_REGION', false, 'us-west-2'],
]);

const mockUpsert = vi.fn();
const mockCheckProvider = vi.fn();

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ upsert: (...args: unknown[]) => mockUpsert(...args) }),
}));
vi.mock('../../api', () => ({
  checkProvider: (...args: unknown[]) => mockCheckProvider(...args),
}));
vi.mock('react-router-dom', () => ({ useNavigate: () => vi.fn() }));

/** The three keys that belong to the PUBLIC `azure_openai` provider. */
const PUBLIC_AZURE_KEYS = [
  'AZURE_OPENAI_ENDPOINT',
  'AZURE_OPENAI_DEPLOYMENT_NAME',
  'AZURE_OPENAI_API_VERSION',
];

/** Types a key, optionally edits Advanced, and waits for the connect to finish. */
async function connectVersaAzure(advanced: { endpoint?: string; apiVersion?: string } = {}) {
  const onSuccess = vi.fn();
  render(<InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={onSuccess} />);
  fireEvent.change(screen.getByLabelText(/API Key/i), { target: { value: 'a-key' } });
  if (advanced.endpoint !== undefined || advanced.apiVersion !== undefined) {
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
  }
  if (advanced.endpoint !== undefined) {
    fireEvent.change(screen.getByDisplayValue('https://unified-api.ucsf.edu/general'), {
      target: { value: advanced.endpoint },
    });
  }
  if (advanced.apiVersion !== undefined) {
    fireEvent.change(screen.getByDisplayValue('2025-01-01-preview'), {
      target: { value: advanced.apiVersion },
    });
  }
  fireEvent.click(screen.getByRole('button', { name: institutionalCopy.connect }));
  // Past `checkProvider`, so every write the connect makes has been recorded.
  await waitFor(() => expect(onSuccess).toHaveBeenCalledWith('versa_azure'));
}

async function connectVersaBedrock() {
  const onSuccess = vi.fn();
  render(
    <InstitutionalSetupCard flavor="bedrock" provider={VERSA_BEDROCK} onSuccess={onSuccess} />
  );
  fireEvent.change(screen.getByLabelText(/Access Key ID/i), { target: { value: 'an-id' } });
  fireEvent.change(screen.getByLabelText(/Secret Access Key/i), { target: { value: 'a-secret' } });
  fireEvent.click(screen.getByRole('button', { name: institutionalCopy.connect }));
  // Past `checkProvider`, so every write the connect makes has been recorded.
  await waitFor(() => expect(onSuccess).toHaveBeenCalledWith('versa_bedrock'));
}

const writtenKeys = () => mockUpsert.mock.calls.map((c) => c[0] as string);

describe('InstitutionalSetupCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockUpsert.mockResolvedValue(undefined);
    mockCheckProvider.mockResolvedValue({ data: {} });
  });

  it('never writes the public Azure provider keys when connecting UCSF Versa', async () => {
    // Connecting UCSF's PRIVATE Versa used to write the PUBLIC `azure_openai`
    // card's own three keys, with values identical to the defaults Versa
    // already falls back to. The write changed nothing for Versa and made
    // `check_provider_configured` report a Public provider the user never set
    // up as Configured, one row away in the same grid.
    await connectVersaAzure();
    for (const key of PUBLIC_AZURE_KEYS) {
      expect(writtenKeys()).not.toContain(key);
    }
  });

  it('never writes a deployment: the model a chat picks chooses it', async () => {
    // `versa_azure` posts each model to its own deployment. A configured
    // `VERSA_AZURE_DEPLOYMENT_NAME` that names a catalog deployment is ignored,
    // and any other value pins EVERY model to that one deployment while the
    // chat still shows the model it picked. Writing the shipped default was
    // the first case on every connect; the box that let a user write anything
    // else was the second.
    await connectVersaAzure();
    expect(writtenKeys()).not.toContain('VERSA_AZURE_DEPLOYMENT_NAME');
  });

  it('writes the endpoint and the API version, then the key, then selects the provider', async () => {
    // Settings first: a daemon that cannot prove a person refuses a moved
    // endpoint, and the refusal must come before any key is saved.
    await connectVersaAzure();
    expect(mockUpsert.mock.calls).toEqual([
      ['VERSA_AZURE_ENDPOINT', 'https://unified-api.ucsf.edu/general', false],
      ['VERSA_AZURE_API_VERSION', '2025-01-01-preview', false],
      ['VERSA_AZURE_API_KEY', 'a-key', true],
      ['BIOROUTER_PROVIDER', 'versa_azure', false],
    ]);
  });

  it('writes the endpoint and API version typed into Advanced', async () => {
    await connectVersaAzure({
      endpoint: ' https://gateway.example.edu/general ',
      apiVersion: '2024-10-21',
    });
    expect(mockUpsert).toHaveBeenCalledWith(
      'VERSA_AZURE_ENDPOINT',
      'https://gateway.example.edu/general',
      false
    );
    expect(mockUpsert).toHaveBeenCalledWith('VERSA_AZURE_API_VERSION', '2024-10-21', false);
  });

  it('offers the endpoint and API version in Advanced, and no deployment', () => {
    render(<InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    // Fields named in words; the config key each one writes is the label's InfoTip, so a screen
    // reader still hears it when it reaches the field.
    expect(screen.getByLabelText('Endpoint')).toHaveAccessibleDescription(
      'Saved as VERSA_AZURE_ENDPOINT.'
    );
    expect(screen.getByLabelText('API version')).toHaveAccessibleDescription(
      'Saved as VERSA_AZURE_API_VERSION.'
    );
    // Neither a field nor a mention in the collapsed label.
    expect(screen.queryAllByText(/deployment/i)).toHaveLength(0);
  });

  it('never writes a key in the public AWS namespace when connecting UCSF Versa Bedrock', async () => {
    // Connecting UCSF's PRIVATE Versa Bedrock used to write `AWS_REGION` and
    // `AWS_ENDPOINT_URL_BEDROCK`. The public `aws_bedrock` card declares
    // `AWS_REGION`, so the write marked that card Configured and replaced its
    // region; and `bedrock.rs` exports every `AWS_*` key into the process
    // environment, which is how the UCSF gateway became the public provider's
    // endpoint.
    await connectVersaBedrock();
    const written = mockUpsert.mock.calls.map((c) => c[0] as string);
    expect(written.filter((key) => key.startsWith('AWS_'))).toEqual([]);
  });

  it('writes the Versa Bedrock overrides, then the credentials, then selects the provider', async () => {
    await connectVersaBedrock();
    expect(mockUpsert.mock.calls).toEqual([
      ['VERSA_BEDROCK_ENDPOINT', 'https://unified-api.ucsf.edu/general/awsai', false],
      ['VERSA_BEDROCK_REGION', 'us-west-2', false],
      ['VERSA_BEDROCK_ACCESS_KEY_ID', 'an-id', true],
      ['VERSA_BEDROCK_SECRET_ACCESS_KEY', 'a-secret', true],
      ['BIOROUTER_PROVIDER', 'versa_bedrock', false],
    ]);
  });

  /**
   * W2-PRV-2: the key was saved over the working one and only then checked.
   * It is now checked as a candidate first, and a refusal saves nothing and
   * shows the daemon's sentence.
   */
  it('checks the key as a candidate before saving anything', async () => {
    await connectVersaAzure();
    expect(mockCheckProvider.mock.calls[0][0]).toMatchObject({
      body: { provider: 'versa_azure', live: true, candidate: { VERSA_AZURE_API_KEY: 'a-key' } },
    });
    expect(mockCheckProvider.mock.invocationCallOrder[0]).toBeLessThan(
      mockUpsert.mock.invocationCallOrder[0]
    );
  });

  it('saves nothing when the key is refused, and says why', async () => {
    mockCheckProvider.mockRejectedValueOnce(
      'Versa API Azure rejected these credentials: Invalid client id or secret'
    );
    const onSuccess = vi.fn();
    render(<InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={onSuccess} />);
    fireEvent.change(screen.getByLabelText(/API Key/i), { target: { value: 'a-key' } });
    fireEvent.click(screen.getByRole('button', { name: institutionalCopy.connect }));
    expect(
      await screen.findByText(
        'Could not connect: Versa API Azure rejected these credentials: Invalid client id or secret'
      )
    ).toBeInTheDocument();
    expect(mockUpsert).not.toHaveBeenCalled();
    expect(onSuccess).not.toHaveBeenCalled();
  });

  // FR-R1-6 / FR-S-6: the row that opens this form is the gateway, so the form has no switch of
  // its own; and the button kept only a spinner while it worked, losing its name and its width.
  it('sets up the gateway its row names, with no gateway switch of its own', () => {
    render(
      <InstitutionalSetupCard flavor="bedrock" provider={VERSA_BEDROCK} onSuccess={vi.fn()} />
    );
    expect(screen.queryByRole('radiogroup')).toBeNull();
    expect(screen.getByLabelText(institutionalCopy.accessKeyId)).toBeInTheDocument();
    expect(screen.queryByLabelText(institutionalCopy.apiKey)).toBeNull();
  });

  // FR-R2-5: an empty form's Connect was the coral primary at half opacity (pale coral in light,
  // a muddy brown in dark) beside Public's grey "Detect provider". The same rule now: secondary
  // until it can act, coral once the keys it needs are in.
  it('keeps Connect secondary until both Bedrock keys are in', () => {
    render(
      <InstitutionalSetupCard flavor="bedrock" provider={VERSA_BEDROCK} onSuccess={vi.fn()} />
    );
    const connect = screen.getByRole('button', { name: institutionalCopy.connect });
    expect(connect).toBeDisabled();
    expect(connect.className).not.toContain('bg-background-accent');
    fireEvent.change(screen.getByLabelText(institutionalCopy.accessKeyId), {
      target: { value: 'an-id' },
    });
    // One of two keys is not enough to act on.
    expect(connect).toBeDisabled();
    expect(connect.className).not.toContain('bg-background-accent');
    fireEvent.change(screen.getByLabelText(/Secret Access Key/i), {
      target: { value: 'a-secret' },
    });
    expect(connect).toBeEnabled();
    expect(connect.className).toContain('bg-background-accent');
  });

  it('keeps Connect secondary until the Azure key is in', () => {
    render(<InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={vi.fn()} />);
    const connect = screen.getByRole('button', { name: institutionalCopy.connect });
    expect(connect.className).not.toContain('bg-background-accent');
    fireEvent.change(screen.getByLabelText(/API Key/i), { target: { value: 'a-key' } });
    expect(connect.className).toContain('bg-background-accent');
  });

  it('keeps its words while it connects', async () => {
    let settle!: () => void;
    mockCheckProvider.mockReturnValueOnce(new Promise<void>((resolve) => (settle = resolve)));
    render(<InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={vi.fn()} />);
    fireEvent.change(screen.getByLabelText(/API Key/i), { target: { value: 'a-key' } });
    fireEvent.click(screen.getByRole('button', { name: institutionalCopy.connect }));
    const busy = await screen.findByRole('button', { name: institutionalCopy.connecting });
    expect(busy).toBeDisabled();
    settle();
    await waitFor(() => expect(mockUpsert).toHaveBeenCalled());
  });
});

// Vision V4-R7-5: the Advanced fields hold an endpoint URL, an API version and a region, which are
// machine strings. On the first-run path Chromium drew a red dotted misspelling line under a
// correct `https://unified-api.ucsf.edu/general`, and the platform could "correct" or capitalise
// what a person typed. The key fields are passwords and are not spellchecked anyway.
describe('InstitutionalSetupCard: machine strings are not spellchecked (V4-R7-5)', () => {
  const MACHINE_ATTRIBUTES = { spellcheck: 'false', autocorrect: 'off', autocapitalize: 'off' };

  function expectEveryAdvancedFieldIsMachine(container: HTMLElement, expected: number) {
    const fields = Array.from(container.querySelectorAll<HTMLInputElement>('input[type="text"]'));
    expect(fields).toHaveLength(expected);
    for (const field of fields) {
      for (const [attribute, value] of Object.entries(MACHINE_ATTRIBUTES)) {
        expect(field, `${field.id} ${attribute}`).toHaveAttribute(attribute, value);
      }
    }
  }

  it('leaves the Azure endpoint and API version alone', () => {
    const { container } = render(
      <InstitutionalSetupCard flavor="azure" provider={VERSA_AZURE} onSuccess={vi.fn()} />
    );
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    expectEveryAdvancedFieldIsMachine(container, 2);
  });

  it('leaves the Bedrock endpoint and region alone', () => {
    const { container } = render(
      <InstitutionalSetupCard flavor="bedrock" provider={VERSA_BEDROCK} onSuccess={vi.fn()} />
    );
    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    expectEveryAdvancedFieldIsMachine(container, 2);
  });
});
