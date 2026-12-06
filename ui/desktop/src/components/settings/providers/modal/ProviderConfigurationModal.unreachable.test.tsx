import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import type { ProviderDetails } from '../../../../api';
import ProviderConfigurationModal from './ProviderConfiguationModal';
import { UnreachableProviderError } from './subcomponents/handlers/unreachable';
import { providerSetupCopy } from '../copy';

/**
 * The provider dialog when the live check cannot reach the address (models page design PR 2,
 * "Changed: the provider dialog"): nothing is saved, and the person chooses **Save anyway** or
 * **Try again**. And the line under the address field, which names where the key goes and warns
 * while that is not the provider's own address.
 */

vi.mock('../../../../utils/providerSecret', () => ({
  SECRET_MASK: '••••••••',
  loadProviderSecretPreview: async () => null,
  removeProviderSecret: vi.fn(),
}));

const mocks = vi.hoisted(() => ({ submit: vi.fn(), read: vi.fn(), upsert: vi.fn() }));
vi.mock('./subcomponents/handlers/DefaultSubmitHandler', () => ({
  providerConfigSubmitHandler: mocks.submit,
}));
vi.mock('../../../ConfigContext', () => ({
  useConfig: () => ({ read: mocks.read, upsert: mocks.upsert, remove: vi.fn() }),
}));
vi.mock('../../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({ getCurrentModelAndProvider: vi.fn() }),
}));

const GATEWAY: ProviderDetails = {
  name: 'lab_gateway',
  is_configured: false,
  provider_type: 'Builtin',
  metadata: {
    name: 'lab_gateway',
    display_name: 'Lab Gateway',
    description: '',
    default_model: '',
    known_models: [],
    model_doc_link: '',
    config_keys: [
      { name: 'LAB_GATEWAY_API_KEY', required: true, secret: true, oauth_flow: false },
      {
        name: 'LAB_GATEWAY_HOST',
        required: true,
        secret: false,
        oauth_flow: false,
        default: 'https://gateway.example.edu',
      },
    ],
  },
} as ProviderDetails;

async function open(onConfigured = vi.fn()) {
  render(
    <ProviderConfigurationModal provider={GATEWAY} onClose={vi.fn()} onConfigured={onConfigured} />
  );
  await screen.findByDisplayValue('https://gateway.example.edu');
  return onConfigured;
}

/** The key field, by the id the form gives it (its label also names a Show button). */
function typeKey() {
  const field = document.getElementById('provider-config-LAB_GATEWAY_API_KEY');
  if (!field) throw new Error('no key field');
  fireEvent.change(field, { target: { value: 'test-value' } });
}

async function saveIntoUnreachable(onConfigured = vi.fn()) {
  await open(onConfigured);
  typeKey();
  fireEvent.click(screen.getByRole('button', { name: providerSetupCopy.save }));
  return screen.findByTestId('provider-unreachable');
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.submit.mockReset();
  mocks.read.mockResolvedValue(null);
});

it('says nothing was saved, and offers Save anyway and Try again', async () => {
  mocks.submit.mockRejectedValueOnce(new UnreachableProviderError('rate_limit'));
  const onConfigured = vi.fn();
  const body = await saveIntoUnreachable(onConfigured);

  expect(
    screen.getByRole('heading', { name: providerSetupCopy.unreachableTitle('Lab Gateway') })
  ).toBeInTheDocument();
  expect(body).toHaveTextContent(providerSetupCopy.unreachable('Lab Gateway'));
  expect(body).toHaveTextContent(providerSetupCopy.unreachableClass('rate_limit'));
  expect(screen.getByTestId('provider-unreachable-try-again')).toHaveTextContent(
    providerSetupCopy.tryAgainAction
  );
  expect(screen.getByTestId('provider-unreachable-save-anyway')).toHaveTextContent(
    providerSetupCopy.saveAnyway
  );
  expect(onConfigured).not.toHaveBeenCalled();
});

it('saves on Save anyway, telling the handler so', async () => {
  mocks.submit
    .mockRejectedValueOnce(new UnreachableProviderError('network'))
    .mockResolvedValueOnce(undefined);
  const onConfigured = vi.fn();
  await saveIntoUnreachable(onConfigured);

  fireEvent.click(screen.getByTestId('provider-unreachable-save-anyway'));
  await waitFor(() => expect(onConfigured).toHaveBeenCalledWith(GATEWAY));
  expect(mocks.submit).toHaveBeenCalledTimes(2);
  expect(mocks.submit).toHaveBeenLastCalledWith(
    mocks.upsert,
    GATEWAY,
    expect.objectContaining({ LAB_GATEWAY_API_KEY: 'test-value' }),
    expect.any(Function),
    { saveAnyway: true }
  );
});

it('checks again on Try again, as an ordinary save', async () => {
  mocks.submit
    .mockRejectedValueOnce(new UnreachableProviderError('server'))
    .mockResolvedValueOnce(undefined);
  const onConfigured = vi.fn();
  await saveIntoUnreachable(onConfigured);

  fireEvent.click(screen.getByTestId('provider-unreachable-try-again'));
  await waitFor(() => expect(onConfigured).toHaveBeenCalledWith(GATEWAY));
  expect(mocks.submit).toHaveBeenLastCalledWith(
    mocks.upsert,
    GATEWAY,
    expect.objectContaining({ LAB_GATEWAY_API_KEY: 'test-value' }),
    expect.any(Function)
  );
});

it('keeps an ordinary refusal’s dialog, with no Save anyway', async () => {
  mocks.submit.mockRejectedValueOnce('The provider rejected the key.');
  await open();
  typeKey();
  fireEvent.click(screen.getByRole('button', { name: providerSetupCopy.save }));
  expect(await screen.findByText(/rejected the key/)).toBeInTheDocument();
  expect(screen.queryByTestId('provider-unreachable-save-anyway')).toBeNull();
});

it('names where the key goes under the address field, and warns once it is not the default', async () => {
  await open();
  const line = screen.getByTestId('provider-address-line');
  expect(within(line).getByTestId('provider-address-line-address')).toHaveTextContent(
    'gateway.example.edu'
  );
  expect(screen.queryByTestId('provider-address-line-warning')).toBeNull();

  fireEvent.change(screen.getByDisplayValue('https://gateway.example.edu'), {
    target: { value: 'https://proxy.example.org/v1' },
  });
  expect(screen.getByTestId('provider-address-line-address')).toHaveTextContent(
    'proxy.example.org'
  );
  expect(screen.getByTestId('provider-address-line-warning')).toHaveTextContent(
    'Sends your key to proxy.example.org, not gateway.example.edu.'
  );
});
