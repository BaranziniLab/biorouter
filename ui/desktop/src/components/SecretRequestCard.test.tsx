import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ActionRequired } from '../api';

/**
 * Issue #117. **The point of this suite is what does NOT happen.**
 *
 * A passing render test would prove nothing here: the defect the feature exists
 * to prevent is a secret reaching the transcript, and a card that both renders
 * correctly and appends the value would pass every ordinary assertion. So these
 * tests assert the negative — no message is created, the value never appears in
 * anything the conversation can carry, and the source tree contains no
 * response-message constructor that could carry one.
 */

const submitSecrets = vi.hoisted(() => vi.fn());
vi.mock('../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../api')>()),
  submitSecrets,
}));

const userActionHeaders = vi.hoisted(() => vi.fn(async () => ({ 'X-User-Action': 'proof' })));
vi.mock('../utils/userAction', () => ({ userActionHeaders }));

import SecretRequestCard from './SecretRequestCard';

const SECRET = 'sk-live-do-not-leak-me';

function card(
  keys: Array<{ key: string; label: string; required?: boolean; description?: string }>
): ActionRequired & { type: 'actionRequired' } {
  return {
    type: 'actionRequired',
    data: {
      actionType: 'secretRequest',
      id: 'card-1',
      prompt: 'SPOKE Agent needs 1 value before it can run.',
      keys,
      destination: { kind: 'extensionEnv', extensionName: 'spokeagent' },
    },
  };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('SecretRequestCard — issue #117', () => {
  it('sends the value to the daemon with the proof-of-user header, and creates no message', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({
      data: { status: 'configured', configuredKeys: ['PASSCODE'] },
    });

    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    await user.type(screen.getByLabelText('PASSCODE'), SECRET);
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    await waitFor(() => expect(submitSecrets).toHaveBeenCalled());
    const call = submitSecrets.mock.calls[0][0];
    expect(call.body).toEqual({ id: 'card-1', values: { PASSCODE: SECRET } });
    // DR-16: without this the model could satisfy its own credential card.
    expect(call.headers).toEqual({ 'X-User-Action': 'proof' });
    expect(userActionHeaders).toHaveBeenCalled();
  });

  /**
   * ⚠ The component takes no `append`, no `onSubmit` and no session id — it
   * cannot put anything into the conversation even if it tried. This asserts
   * the consequence: after a successful save, the only thing on screen is the
   * key's NAME.
   */
  it('reports the key name and never the value once configured', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({
      data: { status: 'configured', configuredKeys: ['PASSCODE'] },
    });

    const { container } = render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    await user.type(screen.getByLabelText('PASSCODE'), SECRET);
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    expect(
      await screen.findByText(/Credentials configured for spokeagent: PASSCODE/)
    ).toBeInTheDocument();
    expect(container.innerHTML).not.toContain(SECRET);
  });

  it('masks by default and reveals only on an explicit click', async () => {
    const user = userEvent.setup();
    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    const input = screen.getByLabelText('PASSCODE');
    expect(input).toHaveAttribute('type', 'password');
    // Never pre-filled: a default would have to be read back out of the
    // credential store.
    expect(input).toHaveValue('');

    await user.click(screen.getByRole('button', { name: 'Show PASSCODE' }));
    expect(screen.getByLabelText('PASSCODE')).toHaveAttribute('type', 'text');
  });

  it('gates Save on the required fields and separates the optional ones', async () => {
    const user = userEvent.setup();
    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([
          { key: 'PASSCODE', label: 'PASSCODE', required: true },
          { key: 'SPOKE_HOST', label: 'SPOKE_HOST' },
        ])}
      />
    );

    // Optional fields are marked in their label, not filed under a heading.
    expect(screen.getByLabelText('SPOKE_HOST (optional)')).toBeInTheDocument();
    expect(screen.queryByText('Required')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Save and continue' })).toBeDisabled();

    await user.type(screen.getByLabelText('PASSCODE'), 'x');
    expect(screen.getByRole('button', { name: 'Save and continue' })).toBeEnabled();
  });

  it('cancel posts a dismissal rather than an empty set of values', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({ data: { status: 'cancelled' } });

    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(submitSecrets).toHaveBeenCalled());
    expect(submitSecrets.mock.calls[0][0].body).toEqual({ id: 'card-1', cancelled: true });
    // The two spellings on these two lines are both correct and are not the same
    // kind of thing: `cancelled` above is the daemon's wire value, `canceled` below
    // is copy, which is American English (design.md §3.10).
    expect(await screen.findByText(/canceled/i)).toBeInTheDocument();
  });

  /**
   * The daemon is the authority on what is required — the card only knows what
   * the manifest declared when it was published. When the two disagree the
   * dialog stays open with the field flagged, because releasing the install on a
   * disagreement would turn it into a rollback the user has to start over from.
   */
  it('a daemon "incomplete" keeps the dialog open instead of losing the install', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({ data: { status: 'incomplete', missing: ['PASSCODE'] } });

    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([
          { key: 'PASSCODE', label: 'PASSCODE', required: true },
          { key: 'SPOKE_HOST', label: 'SPOKE_HOST' },
        ])}
      />
    );

    await user.type(screen.getByLabelText('PASSCODE'), 'typed-but-rejected');
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    expect(await screen.findByText(/Still needed: PASSCODE/)).toBeInTheDocument();
    // The form is still there to correct.
    expect(screen.getByLabelText('PASSCODE')).toBeInTheDocument();
  });

  /** The client's own gate, before the daemon's. */
  it('will not submit at all while a required field is blank', async () => {
    const user = userEvent.setup();
    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    await user.type(screen.getByLabelText('PASSCODE'), '   ');
    expect(screen.getByRole('button', { name: 'Save and continue' })).toBeDisabled();
    expect(submitSecrets).not.toHaveBeenCalled();
  });

  it('says so when the install stopped waiting, instead of spinning forever', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({ data: { status: 'unknown' } });

    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );

    await user.type(screen.getByLabelText('PASSCODE'), 'x');
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    expect(await screen.findByText(/no longer waiting for an answer/i)).toBeInTheDocument();
  });
});

/**
 * A structural assertion, because the defect it guards against is one line of
 * plausible code away.
 *
 * `createElicitationResponseMessage` is the pattern every other card follows,
 * and a `createSecretResponseMessage` beside it would look like the obvious
 * next step — while putting the credential into an `agentVisible` message that
 * the agent forwards verbatim to the parked request. There is no daemon-side
 * `SecretResponse` variant for it to serialise into, and there must be no
 * renderer-side constructor for one either.
 */
describe('the conversation transport has no way to carry a credential', () => {
  const src = (rel: string) => readFileSync(path.join(__dirname, rel), 'utf8');

  it('defines no secret-response message constructor', () => {
    // Declarations only — the file deliberately *names* the constructor that
    // must not exist, in the comment explaining why, so a bare substring match
    // would fail on the very documentation that guards it.
    const messageTs = src('../types/message.ts');
    expect(messageTs).not.toMatch(/export function createSecret\w*Response/);
    expect(messageTs).not.toMatch(/actionType:\s*['"]secretResponse['"]/);
  });

  it('the card takes no append/onSubmit seam a value could travel out through', () => {
    const card = src('./SecretRequestCard.tsx');
    const props = card.slice(card.indexOf('interface Props'), card.indexOf('type Status'));
    expect(props).not.toMatch(/append|onSubmit|sessionId/);
  });
});

describe('SecretRequestCard shape (spec 3.6 cards)', () => {
  it('asks in the one card recipe with one visible reassurance line', () => {
    const { container } = render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([{ key: 'PASSCODE', label: 'PASSCODE', required: true }])}
      />
    );
    const root = container.querySelector<HTMLElement>('.biorouter-message-content')!;
    expect(root).toHaveClass('br-action-card');
    expect(screen.getByRole('group', { name: 'Private setup' })).toContainElement(root);
    expect(screen.getByRole('button', { name: 'Save and continue' })).toHaveAttribute(
      'data-a2ui-component',
      'Button'
    );
    expect(screen.getByLabelText('PASSCODE')).not.toHaveAttribute('data-a2ui-component');
    // A filled card (R-27): its fields step back to the page ground.
    expect(root).toHaveClass('br-fill-surface');
    expect(root.className).not.toContain('rounded-2xl');
    expect(screen.getByText('Saved on this machine. The model never sees it.')).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'About Credential storage' })
    ).toHaveAccessibleDescription(expect.stringContaining('credential store'));
  });

  it('gives a field description once, as help the field points at', () => {
    render(
      <SecretRequestCard
        isCancelledMessage={false}
        actionRequiredContent={card([
          {
            key: 'PASSCODE',
            label: 'PASSCODE',
            required: true,
            description: 'From the SPOKE credentials page.',
          },
        ])}
      />
    );
    const input = screen.getByLabelText('PASSCODE');
    expect(input).not.toHaveAttribute('placeholder', 'From the SPOKE credentials page.');
    expect(input).toHaveAccessibleDescription('From the SPOKE credentials page.');
    expect(screen.getByRole('button', { name: 'About PASSCODE' })).toBeInTheDocument();
  });
});

/**
 * Models PR 4: the provider credential card. The same card, the same password box and the same
 * proof, with a provider line saying who the key is for and where it goes, an address field
 * shown in clear, and the candidate check's two refusals as quiet notes that keep it open.
 */
describe('SecretRequestCard as a provider card (Models PR 4)', () => {
  function providerCard(): ActionRequired & { type: 'actionRequired' } {
    return {
      type: 'actionRequired',
      data: {
        actionType: 'secretRequest',
        id: 'provider-card-1',
        prompt: 'Set up Versa',
        keys: [
          {
            key: 'VERSA_API_KEY',
            label: 'API key',
            required: true,
            hint: { kind: 'secret' },
          },
          {
            key: 'VERSA_ENDPOINT',
            label: 'Endpoint',
            required: true,
            hint: {
              kind: 'address',
              value: 'https://versa.example.edu',
              defaultValue: 'https://versa.example.edu',
            },
          },
        ],
        destination: {
          kind: 'provider',
          provider: 'versa_azure',
          line: {
            displayName: 'Versa',
            tier: 'private',
            institutions: ['UCSF'],
            host: 'versa.example.edu',
          },
        },
      },
    } as ActionRequired & { type: 'actionRequired' };
  }

  it('names the provider, its tier, its institution and where the key goes', () => {
    render(<SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />);
    expect(screen.getByText('Versa (Private, UCSF)')).toBeInTheDocument();
    expect(screen.getByText('Sends requests to versa.example.edu.')).toBeInTheDocument();
    expect(screen.queryByText(/not versa\.example\.edu/)).not.toBeInTheDocument();
  });

  it('masks the key, shows the address in clear and prefilled, and never prefills the key', () => {
    render(<SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />);
    const key = screen.getByLabelText('API key');
    expect(key).toHaveAttribute('type', 'password');
    expect(key).toHaveValue('');
    const endpoint = screen.getByLabelText('Endpoint');
    expect(endpoint).not.toHaveAttribute('type', 'password');
    expect(endpoint).toHaveValue('https://versa.example.edu');
  });

  it('warns, following the edit, while the address is not the default', async () => {
    const user = userEvent.setup();
    render(<SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />);
    const endpoint = screen.getByLabelText('Endpoint');
    await user.clear(endpoint);
    await user.type(endpoint, 'https://elsewhere.example.com/v1');
    expect(screen.getByText('Sends requests to elsewhere.example.com.')).toBeInTheDocument();
    expect(
      screen.getByText('Sends your key to elsewhere.example.com, not versa.example.edu.')
    ).toBeInTheDocument();

    await user.clear(endpoint);
    await user.type(endpoint, 'https://versa.example.edu');
    expect(screen.queryByText(/Sends your key to/)).not.toBeInTheDocument();
  });

  it('keeps the card open with a quiet note when the provider refuses the key', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({
      data: {
        status: 'rejected',
        sentence: 'Versa did not accept this key. Nothing was saved.',
        detail: '401 Unauthorized',
      },
    });
    const { container } = render(
      <SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />
    );
    await user.type(screen.getByLabelText('API key'), SECRET);
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    expect(
      await screen.findByText('Versa did not accept this key. Nothing was saved.')
    ).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'About What the provider said' })
    ).toBeInTheDocument();
    // Still open, the key still in its box to correct, and never on the page as text.
    expect(screen.getByLabelText('API key')).toBeInTheDocument();
    expect(container.textContent).not.toContain(SECRET);
    expect(submitSecrets.mock.calls[0][0].body).toEqual({
      id: 'provider-card-1',
      values: { VERSA_API_KEY: SECRET, VERSA_ENDPOINT: 'https://versa.example.edu' },
    });
  });

  it('offers Save anyway and Try again when the address did not answer', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValueOnce({
      data: {
        status: 'unreachable',
        sentence: 'versa.example.edu did not answer. Nothing was saved.',
        address: 'versa.example.edu',
      },
    });
    submitSecrets.mockResolvedValueOnce({
      data: { status: 'configured', configuredKeys: ['VERSA_API_KEY', 'VERSA_ENDPOINT'] },
    });
    render(<SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />);
    await user.type(screen.getByLabelText('API key'), SECRET);
    await user.click(screen.getByRole('button', { name: 'Save and continue' }));

    expect(
      await screen.findByText('versa.example.edu did not answer. Nothing was saved.')
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Try again' })).toBeEnabled();
    await user.click(screen.getByRole('button', { name: 'Save anyway' }));

    await waitFor(() => expect(submitSecrets).toHaveBeenCalledTimes(2));
    expect(submitSecrets.mock.calls[1][0].body).toEqual({
      id: 'provider-card-1',
      values: { VERSA_API_KEY: SECRET, VERSA_ENDPOINT: 'https://versa.example.edu' },
      saveAnyway: true,
    });
    expect(
      await screen.findByText('Credentials configured for Versa: VERSA_API_KEY, VERSA_ENDPOINT')
    ).toBeInTheDocument();
  });

  it('a canceled provider card says nothing was saved', async () => {
    const user = userEvent.setup();
    submitSecrets.mockResolvedValue({ data: { status: 'cancelled' } });
    render(<SecretRequestCard isCancelledMessage={false} actionRequiredContent={providerCard()} />);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(await screen.findByText('Versa setup canceled. Nothing was saved.')).toBeInTheDocument();
  });
});
