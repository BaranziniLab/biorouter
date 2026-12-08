import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import {
  CODING_AGENT_CHECK_FAILED,
  CODING_AGENT_STATUS_REUSE_MS,
  CODING_AGENT_TERMINAL_HEIGHT_PX,
  CODING_AGENT_TERMINAL_RESERVE_PX,
  CodingAgentBody,
  CodingAgentLoadError,
  CodingAgentProvenance,
  StatusPill,
  agentPlanName,
  agentVersionNumber,
  pillFor,
  useCodingAgents,
} from './codingAgentControls';
import { agentCopy } from './copy';
import type { CodingAgentAuth, CodingAgentAvailability } from './codingAgentStatus';

const mockFetchStatus = vi.fn();
vi.mock('./codingAgentStatus', async () => {
  const actual = await vi.importActual<typeof import('./codingAgentStatus')>('./codingAgentStatus');
  return {
    ...actual,
    fetchCodingAgentStatus: (...args: unknown[]) => mockFetchStatus(...args),
  };
});

vi.mock('react-router-dom', () => ({
  useNavigate: () => vi.fn(),
}));

const mockUpsert = vi.fn();
vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ upsert: mockUpsert }),
}));

const mockToastError = vi.fn();
const mockToastSuccess = vi.fn();
vi.mock('../../toasts', () => ({
  toastService: {
    error: (...args: unknown[]) => mockToastError(...args),
    success: (...args: unknown[]) => mockToastSuccess(...args),
  },
}));

const mockCodingAgentUpdate = vi.fn();
vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  codingAgentUpdate: (...args: unknown[]) => mockCodingAgentUpdate(...args),
}));

const mockIsBrowserSurface = vi.fn(() => false);
vi.mock('../../utils/surface', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/surface')>()),
  isBrowserSurface: () => mockIsBrowserSurface(),
}));

vi.mock('../../utils/userAction', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/userAction')>()),
  userActionHeaders: async () => ({ 'X-User-Action': 'the-person' }),
}));

// The real dock wires xterm and the terminal:create IPC, neither of which exists
// in jsdom. Every other suite in the repo mocks it the same way.
vi.mock('../InAppTerminalDock', () => ({
  default: () => <div data-testid="in-app-terminal-dock" />,
}));

const claude = (auth: CodingAgentAuth, over: Partial<CodingAgentAvailability> = {}) =>
  ({
    kind: 'claude_code',
    providerId: 'claude_code',
    displayName: 'Claude Code',
    path: null,
    version: null,
    auth,
    loginCommand: 'claude auth login',
    installHint: 'npm install -g @anthropic-ai/claude-code@latest',
    ...over,
  }) satisfies CodingAgentAvailability;

const codex = (auth: CodingAgentAuth, over: Partial<CodingAgentAvailability> = {}) =>
  ({
    kind: 'codex',
    providerId: 'codex',
    displayName: 'Codex',
    path: null,
    version: null,
    auth,
    loginCommand: 'codex login',
    installHint: 'npm install -g @openai/codex@latest',
    ...over,
  }) satisfies CodingAgentAvailability;

const respondWith = (...agents: CodingAgentAvailability[]) =>
  mockFetchStatus.mockResolvedValue({ agents });

/**
 * The agent controls, hosted the way the provider catalog hosts them: one probe for the surface,
 * then per agent its pill, its version line and its state's body. (This suite used to drive a
 * standalone onboarding card that nothing rendered; the catalog's Public tab is the one host now,
 * FR-S-12, and `ProviderCatalog.test.tsx` covers the rows around these controls.)
 */
function AgentsHost({ onSuccess }: { onSuccess: (providerId: string) => void }) {
  const controls = useCodingAgents(onSuccess);
  if (controls.isChecking) return <p>Checking</p>;
  if (controls.loadError && !controls.agents) {
    return <CodingAgentLoadError message={controls.loadError} controls={controls} />;
  }
  return (
    <div>
      {(controls.agents ?? []).map((agent) => {
        const pill = pillFor(agent.auth);
        return (
          <div key={agent.providerId} data-testid={`coding-agent-row-${agent.providerId}`}>
            <p>{agent.displayName}</p>
            <StatusPill tone={pill.tone}>{pill.label}</StatusPill>
            <CodingAgentProvenance agent={agent} />
            <CodingAgentBody agent={agent} controls={controls} />
          </div>
        );
      })}
    </div>
  );
}

describe('the coding-agent controls', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockUpsert.mockResolvedValue(undefined);
    respondWith(claude({ state: 'not_installed' }), codex({ state: 'not_installed' }));
  });

  /**
   * ⚠ **A successful connect must re-enable the buttons.**
   *
   * `connect` sets `connectingProviderId` on entry and used to clear it only in
   * the catch arm, on the reasoning that a success hands off and never comes
   * back. It does come back: `ProviderGuard` opens the Choose Model modal
   * BESIDE the still-mounted onboarding tree rather than unmounting it, and
   * closing that modal without picking a model returns the user to this card.
   *
   * Both buttons are `disabled={connectingProviderId !== null}` and `connect`
   * early-returns while it is set, so the card wedged: "Connecting…" forever on
   * the one they clicked, greyed out on the other, no re-check path that resets
   * it. And because the config write already happened, relaunching skips
   * onboarding rather than offering a second chance.
   */
  it('re-enables both agents after a successful connect, since the card stays mounted', async () => {
    respondWith(
      claude({ state: 'signed_in_subscription' }),
      codex({ state: 'signed_in_subscription' })
    );
    const onSuccess = vi.fn();
    render(<AgentsHost onSuccess={onSuccess} />);

    const use = await screen.findByRole('button', { name: /Use Claude Code/i });
    fireEvent.click(use);

    await waitFor(() => expect(onSuccess).toHaveBeenCalledWith('claude_code'));

    // The user closes the model modal without choosing; this card never
    // unmounted, so both buttons have to be usable again.
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Use Claude Code/i })).toBeEnabled()
    );
    expect(screen.getByRole('button', { name: /Use Codex/i })).toBeEnabled();
  });

  it('renders a row for every agent the daemon reports', async () => {
    render(<AgentsHost onSuccess={vi.fn()} />);
    expect(await screen.findByTestId('coding-agent-row-claude_code')).toBeInTheDocument();
    expect(screen.getByTestId('coding-agent-row-codex')).toBeInTheDocument();
    // Display names come from the wire, never from a literal in the component.
    expect(screen.getByText('Claude Code')).toBeInTheDocument();
    expect(screen.getByText('Codex')).toBeInTheDocument();
  });

  describe('not_installed', () => {
    it('shows the install hint as a copyable command, and no Install where main did not start the daemon', async () => {
      respondWith(claude({ state: 'not_installed' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      expect(
        await screen.findByText('npm install -g @anthropic-ai/claude-code@latest')
      ).toBeInTheDocument();
      expect(screen.getByText('Not installed')).toBeInTheDocument();
      // This window's main did not start the daemon (no BIOROUTER_LOCAL_BACKEND), so it could
      // only install on the wrong computer: no button offers to (the Install button's own
      // tests below cover the window that may).
      for (const button of screen.getAllByRole('button')) {
        expect(button.textContent ?? '').not.toMatch(/^install/i);
      }
      // Nor does it tell a user with no binary to sign in.
      expect(screen.queryByText('claude auth login')).not.toBeInTheDocument();
      // A shell is still offered — the user typing the install line is the user
      // installing it; only Biorouter running it is out of bounds.
      expect(screen.getByTestId('coding-agent-terminal-toggle-claude_code')).toBeInTheDocument();
    });

    it('copies the install hint to the clipboard', async () => {
      respondWith(claude({ state: 'not_installed' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      const copy = await screen.findByRole('button', {
        name: 'Copy npm install -g @anthropic-ai/claude-code@latest',
      });
      fireEvent.click(copy);

      await waitFor(() =>
        expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
          'npm install -g @anthropic-ai/claude-code@latest'
        )
      );
    });

    it('re-fetches status from "Check again"', async () => {
      respondWith(claude({ state: 'not_installed' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      const recheck = await screen.findByTestId('coding-agent-recheck-claude_code');
      expect(recheck).toHaveTextContent('Check again');

      mockFetchStatus.mockResolvedValue({
        agents: [claude({ state: 'signed_in_subscription', plan: 'max', account: null })],
      });
      fireEvent.click(recheck);

      expect(await screen.findByTestId('coding-agent-connect-claude_code')).toBeInTheDocument();
      expect(mockFetchStatus).toHaveBeenCalledTimes(2);
      // The mount read may take the daemon's recent answer; the person's
      // re-check asks the CLIs now.
      expect(mockFetchStatus).toHaveBeenNthCalledWith(1, { refresh: false });
      expect(mockFetchStatus).toHaveBeenNthCalledWith(2, { refresh: true });
    });
  });

  describe('signed_out', () => {
    it('shows the login command and says Biorouter never brokers the credential', async () => {
      respondWith(claude({ state: 'signed_out' }, { path: '/opt/homebrew/bin/claude' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      expect(await screen.findByText('claude auth login')).toBeInTheDocument();
      expect(screen.getByText('Installed · not signed in')).toBeInTheDocument();
      expect(
        screen.getByText(/never passes through Biorouter/i, { exact: false })
      ).toBeInTheDocument();
      // The re-check reads as an acknowledgement here, not a poll.
      expect(screen.getByTestId('coding-agent-recheck-claude_code')).toHaveTextContent(
        "I've signed in"
      );
    });

    it('offers an in-app terminal alongside the copyable command, not instead of it', async () => {
      respondWith(claude({ state: 'signed_out' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      const toggle = await screen.findByTestId('coding-agent-terminal-toggle-claude_code');
      expect(screen.queryByTestId('in-app-terminal-dock')).not.toBeInTheDocument();

      fireEvent.click(toggle);

      expect(screen.getByTestId('in-app-terminal-dock')).toBeInTheDocument();
      // The command stays reachable with the terminal open.
      expect(screen.getByText('claude auth login')).toBeInTheDocument();

      fireEvent.click(screen.getByTestId('coding-agent-terminal-toggle-claude_code'));
      expect(screen.queryByTestId('in-app-terminal-dock')).not.toBeInTheDocument();
    });

    it('mounts the dock in a box taller than the visible region by exactly the reserve', async () => {
      respondWith(claude({ state: 'signed_out' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      fireEvent.click(await screen.findByTestId('coding-agent-terminal-toggle-claude_code'));

      // The dock sizes itself as `calc(100% - 200px)` of its parent, so the mount
      // box must be that much taller than what the user sees, and the outer box
      // clips the difference. A drifted reserve silently shrinks the terminal.
      const visible = screen.getByTestId('coding-agent-terminal-claude_code');
      expect(visible).toHaveStyle({ height: `${CODING_AGENT_TERMINAL_HEIGHT_PX}px` });
      expect(visible.firstElementChild).toHaveStyle({
        height: `${CODING_AGENT_TERMINAL_HEIGHT_PX + CODING_AGENT_TERMINAL_RESERVE_PX}px`,
      });
    });
  });

  describe('signed_in_with_api_key', () => {
    it('is not presented as a failure, and names both ways out', async () => {
      respondWith(claude({ state: 'signed_in_with_api_key' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      // Reads as a billing mismatch, not an error: no "not installed"/"failed"
      // framing, and the info dot rather than the warning one.
      expect(await screen.findByText('Signed in with an API key')).toBeInTheDocument();
      // One instruction, with the reason in its InfoTip (FR-S-3): reachable without a hover.
      expect(screen.getByText(agentCopy.apiKeyLead, { exact: false })).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: `About ${agentCopy.apiKeyTipLabel}` })
      ).toHaveAccessibleDescription(agentCopy.apiKeyTip);

      // Way out 1: sign in with the subscription.
      expect(screen.getByText('claude auth login')).toBeInTheDocument();
      // Way out 2: use the vendor's metered provider instead.
      expect(screen.getByText('Anthropic')).toBeInTheDocument();

      // Not selectable — this state cannot serve a turn.
      expect(screen.queryByTestId('coding-agent-connect-claude_code')).not.toBeInTheDocument();
    });

    it('names the right metered sibling for Codex', async () => {
      respondWith(codex({ state: 'signed_in_with_api_key' }));
      render(<AgentsHost onSuccess={vi.fn()} />);

      expect(await screen.findByText('OpenAI')).toBeInTheDocument();
      expect(screen.queryByText('Anthropic')).not.toBeInTheDocument();
    });
  });

  describe('signed_in_subscription', () => {
    it('shows plan, account, version and path when present', async () => {
      respondWith(
        claude(
          { state: 'signed_in_subscription', plan: 'max', account: 'ada@example.edu' },
          {
            version: '2.1.4 (Claude Code)',
            path: '/opt/homebrew/bin/claude',
          }
        )
      );
      render(<AgentsHost onSuccess={vi.fn()} />);

      expect(await screen.findByText('Max plan · ada@example.edu')).toBeInTheDocument();
      // The version is the line; where the CLI lives is a path, behind that line's tooltip
      // (principle 10), so it is not drawn on the card. The raw "--version" output is not either:
      // the number alone, in mono (FR-R3-6).
      const version = screen.getByTestId('coding-agent-version-claude_code');
      expect(version).toHaveTextContent(/^Version 2\.1\.4$/);
      expect(version.querySelector('.font-mono')).toHaveTextContent(/^2\.1\.4$/);
      expect(version.querySelector('.font-mono')).toHaveClass('text-code');
      expect(version.closest('p')).toHaveTextContent(
        /^Version 2\.1\.4 · Max plan · ada@example\.edu$/
      );
      expect(screen.queryByText(/\/opt\/homebrew\/bin\/claude/)).toBeNull();
      expect(screen.getByText('Ready · signed in on your subscription')).toBeInTheDocument();
    });

    it('opens the CLI path from the version line, by keyboard', async () => {
      respondWith(
        claude(
          { state: 'signed_in_subscription', plan: null, account: null },
          { version: '2.1.4 (Claude Code)', path: '/opt/homebrew/bin/claude' }
        )
      );
      render(<AgentsHost onSuccess={vi.fn()} />);

      const version = await screen.findByTestId('coding-agent-version-claude_code');
      // The line is a Tab stop only because it has something to open.
      expect(version).toHaveAttribute('tabindex', '0');
      // The tooltip opens on focus that arrived by Tab (a programmatic focus never opens it).
      const user = userEvent.setup();
      for (let i = 0; i < 6 && document.activeElement !== version; i += 1) await user.tab();
      expect(version).toHaveFocus();
      const tooltip = await screen.findByRole('tooltip', { name: /\/opt\/homebrew\/bin\/claude/ });
      expect(tooltip).toBeInTheDocument();
      // Where the CLI lives is a place, not code (design.md D-42): no mono anywhere in the tip.
      const content = document.querySelector('[data-path="/opt/homebrew/bin/claude"]');
      expect(content).not.toBeNull();
      expect(content?.closest('.font-mono')).toBeNull();
    });

    it('says the CLI was found when the probe read a path and no version', async () => {
      respondWith(
        claude(
          { state: 'signed_in_subscription', plan: null, account: null },
          { version: null, path: '/opt/homebrew/bin/claude' }
        )
      );
      render(<AgentsHost onSuccess={vi.fn()} />);
      expect(await screen.findByTestId('coding-agent-version-claude_code')).toHaveTextContent(
        'Installed'
      );
    });

    it('persists the defaulted command key, and only that, then hands off', async () => {
      const onSuccess = vi.fn();
      respondWith(claude({ state: 'signed_in_subscription', plan: null, account: null }));
      render(<AgentsHost onSuccess={onSuccess} />);

      fireEvent.click(await screen.findByTestId('coding-agent-connect-claude_code'));

      await waitFor(() => expect(onSuccess).toHaveBeenCalledWith('claude_code'));
      // Writing the defaulted key is what makes check_provider_configured report
      // the provider as configured — the whole reason this call exists.
      expect(mockUpsert).toHaveBeenNthCalledWith(1, 'CLAUDE_CODE_COMMAND', 'claude', false);
      // W2-PRV-5: NOT the model every new chat starts on. That moved on this
      // click, before any model was chosen; the model step that follows writes
      // the provider and model together, to the scope picked there.
      expect(mockUpsert).toHaveBeenCalledTimes(1);
      expect(mockUpsert).not.toHaveBeenCalledWith('BIOROUTER_PROVIDER', expect.anything(), false);
      // The command name, never the resolved absolute path.
      expect(mockUpsert).not.toHaveBeenCalledWith(
        'CLAUDE_CODE_COMMAND',
        expect.stringContaining('/'),
        false
      );
      expect(mockToastSuccess).toHaveBeenCalled();
    });

    it('writes CODEX_COMMAND for Codex', async () => {
      const onSuccess = vi.fn();
      respondWith(codex({ state: 'signed_in_subscription', plan: 'plus', account: null }));
      render(<AgentsHost onSuccess={onSuccess} />);

      fireEvent.click(await screen.findByTestId('coding-agent-connect-codex'));

      await waitFor(() => expect(onSuccess).toHaveBeenCalledWith('codex'));
      expect(mockUpsert).toHaveBeenNthCalledWith(1, 'CODEX_COMMAND', 'codex', false);
    });

    it('surfaces a failed config write instead of claiming success', async () => {
      const onSuccess = vi.fn();
      respondWith(claude({ state: 'signed_in_subscription', plan: null, account: null }));
      mockUpsert.mockRejectedValueOnce(new Error('keyring locked'));
      render(<AgentsHost onSuccess={onSuccess} />);

      fireEvent.click(await screen.findByTestId('coding-agent-connect-claude_code'));

      await waitFor(() => expect(mockToastError).toHaveBeenCalled());
      expect(onSuccess).not.toHaveBeenCalled();
    });
  });

  describe('indeterminate', () => {
    it('shows the detail and does NOT tell a possibly-signed-in user to sign in', async () => {
      respondWith(
        claude({ state: 'indeterminate', detail: 'credentials.json parsed but had no plan field' })
      );
      render(<AgentsHost onSuccess={vi.fn()} />);

      expect(await screen.findByTestId('coding-agent-detail-claude_code')).toHaveTextContent(
        'credentials.json parsed but had no plan field'
      );
      expect(screen.getByText('Status unclear')).toBeInTheDocument();
      // The one thing this arm must not do.
      expect(screen.queryByText('claude auth login')).not.toBeInTheDocument();
      expect(screen.getByTestId('coding-agent-recheck-claude_code')).toHaveTextContent(
        'Check again'
      );
    });
  });

  it('offers a retry when the status route itself fails', async () => {
    mockFetchStatus.mockRejectedValueOnce(new Error('404 Not Found'));
    render(<AgentsHost onSuccess={vi.fn()} />);

    expect(await screen.findByTestId('coding-agent-load-error')).toHaveTextContent('404 Not Found');

    respondWith(claude({ state: 'signed_out' }));
    fireEvent.click(screen.getByTestId('coding-agent-retry'));

    expect(await screen.findByText('claude auth login')).toBeInTheDocument();
  });

  it('reads the message of a failed status that arrives as a parsed body, never "[object Object]"', async () => {
    // What the generated client throws for a non-2xx status: the response body, not an Error.
    mockFetchStatus.mockRejectedValueOnce({ message: 'The probe timed out.' });
    const { unmount } = render(<AgentsHost onSuccess={vi.fn()} />);
    expect(await screen.findByTestId('coding-agent-load-error')).toHaveTextContent(
      'The probe timed out.'
    );
    unmount();

    // A body with no message says so in words rather than printing the object.
    mockFetchStatus.mockRejectedValueOnce({ code: 500 });
    render(<AgentsHost onSuccess={vi.fn()} />);
    const line = await screen.findByTestId('coding-agent-load-error');
    expect(line).toHaveTextContent(CODING_AGENT_CHECK_FAILED);
    expect(line).not.toHaveTextContent('[object Object]');
  });
});

/**
 * Vision FR-R3-6: each agent's panel printed its CLI's raw `--version` line, in two shapes ("2.1.283
 * (Claude Code) · Plan: max · Account: …", the row's name again, and "codex-cli 0.157.1"). Both read
 * "Version <number>" now, the number in mono, then the plan and the account in the line's face.
 */
describe('the agent version line has one shape', () => {
  it('takes the number out of either vendor’s --version output', () => {
    expect(agentVersionNumber('2.1.283 (Claude Code)')).toBe('2.1.283');
    expect(agentVersionNumber('codex-cli 0.157.1')).toBe('0.157.1');
    expect(agentVersionNumber('codex-cli 0.158.0-alpha.2')).toBe('0.158.0-alpha.2');
    expect(agentVersionNumber('dev build')).toBe('dev build');
  });

  it('names a plan in words', () => {
    expect(agentPlanName('max')).toBe('Max plan');
    expect(agentPlanName('team_premium')).toBe('Team premium plan');
  });

  const agent = (
    over: Partial<CodingAgentAvailability> & { auth: CodingAgentAuth }
  ): CodingAgentAvailability => ({
    kind: 'codex',
    providerId: 'codex',
    displayName: 'Codex',
    path: '/opt/homebrew/bin/codex',
    version: 'codex-cli 0.157.1',
    loginCommand: 'codex login',
    installHint: 'npm install -g @openai/codex',
    ...over,
  });

  it('draws Codex as "Version 0.157.1" with the number in mono', () => {
    render(<CodingAgentProvenance agent={agent({ auth: { state: 'signed_in_subscription' } })} />);
    const version = screen.getByTestId('coding-agent-version-codex');
    expect(version.closest('p')).toHaveTextContent(/^Version 0\.157\.1$/);
    expect(version.querySelector('.font-mono')).toHaveTextContent(/^0\.157\.1$/);
    expect(screen.queryByText(/codex-cli/)).toBeNull();
  });

  it('draws Claude Code in the same shape, plan and account after the number', () => {
    render(
      <CodingAgentProvenance
        agent={agent({
          kind: 'claude_code',
          providerId: 'claude_code',
          displayName: 'Claude Code',
          version: '2.1.283 (Claude Code)',
          auth: { state: 'signed_in_subscription', plan: 'max', account: 'ada@example.edu' },
        })}
      />
    );
    const line = screen.getByTestId('coding-agent-version-claude_code').closest('p');
    expect(line).toHaveTextContent(/^Version 2\.1\.283 · Max plan · ada@example\.edu$/);
    expect(line).not.toHaveTextContent(/Plan:|Account:|\(Claude Code\)/);
  });
});

describe('the Update button', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockIsBrowserSurface.mockReturnValue(false);
  });

  it('is offered only where the CLI was found', async () => {
    respondWith(
      claude({ state: 'not_installed' }),
      codex({ state: 'signed_in_subscription' }, { path: '/opt/homebrew/bin/codex' })
    );
    render(<AgentsHost onSuccess={vi.fn()} />);

    expect(await screen.findByTestId('coding-agent-update-codex')).toBeEnabled();
    expect(screen.queryByTestId('coding-agent-update-claude_code')).not.toBeInTheDocument();
  });

  it('sends the person’s proof, shows the daemon’s sentence and reads the status again', async () => {
    respondWith(codex({ state: 'signed_out' }, { path: '/opt/homebrew/bin/codex' }));
    mockCodingAgentUpdate.mockResolvedValue({
      data: { summary: 'Updated to codex-cli 0.175.0.', report: {} },
    });
    render(<AgentsHost onSuccess={vi.fn()} />);

    fireEvent.click(await screen.findByTestId('coding-agent-update-codex'));

    expect(await screen.findByTestId('coding-agent-update-outcome-codex')).toHaveTextContent(
      'Updated to codex-cli 0.175.0.'
    );
    expect(mockCodingAgentUpdate).toHaveBeenCalledTimes(1);
    expect(mockCodingAgentUpdate).toHaveBeenCalledWith(
      expect.objectContaining({
        path: { provider: 'codex' },
        headers: { 'X-User-Action': 'the-person' },
      })
    );
    await waitFor(() => expect(mockFetchStatus).toHaveBeenCalledTimes(2));
    // The version moved, so the read after an update asks the CLI now.
    expect(mockFetchStatus).toHaveBeenLastCalledWith({ refresh: true });
  });

  it('says what went wrong when the daemon refuses', async () => {
    respondWith(codex({ state: 'signed_out' }, { path: '/opt/homebrew/bin/codex' }));
    mockCodingAgentUpdate.mockRejectedValue(
      new Error('Only the person using Biorouter can update a coding-agent CLI.')
    );
    render(<AgentsHost onSuccess={vi.fn()} />);

    fireEvent.click(await screen.findByTestId('coding-agent-update-codex'));

    expect(await screen.findByTestId('coding-agent-update-outcome-codex')).toHaveTextContent(
      /update/i
    );
  });

  it('is disabled in a served browser, with the reason, and never sends a request', async () => {
    mockIsBrowserSurface.mockReturnValue(true);
    respondWith(codex({ state: 'signed_in_subscription' }, { path: '/usr/bin/codex' }));
    render(<AgentsHost onSuccess={vi.fn()} />);

    const button = await screen.findByTestId('coding-agent-update-codex');
    expect(button).toBeDisabled();
    fireEvent.click(button);
    expect(mockCodingAgentUpdate).not.toHaveBeenCalled();
    await userEvent.hover(button.parentElement as HTMLElement);
    expect(
      (await screen.findAllByText(agentCopy.updateUnavailableInBrowser)).length
    ).toBeGreaterThan(0);
  });
});

describe('a catalog mount reads a recent status; a re-check probes', () => {
  /** The catalog's way of hosting the controls (`mountProbe`), with its Recheck control. */
  function ProbeHost({ mountProbe }: { mountProbe?: 'fresh' | 'recent' }) {
    const controls = useCodingAgents(vi.fn(), undefined, undefined, mountProbe);
    if (controls.isChecking) return <p>Checking</p>;
    return (
      <div>
        <p data-testid="agents">
          {controls.loadError ?? (controls.agents ?? []).map((agent) => agent.auth.state).join(',')}
        </p>
        <button type="button" onClick={() => void controls.refresh(false)}>
          Recheck
        </button>
      </div>
    );
  }

  beforeEach(() => {
    vi.clearAllMocks();
    vi.useRealTimers();
  });

  it('reuses a status probed moments ago when the catalog mounts again', async () => {
    respondWith(claude({ state: 'signed_in_subscription' }));
    const first = render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    first.unmount();

    // A second Models visit inside the window: no second spawn of the CLIs.
    render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    expect(mockFetchStatus).toHaveBeenCalledTimes(1);
  });

  it('joins a probe already out rather than starting a second one', async () => {
    let answer: (value: { agents: CodingAgentAvailability[] }) => void = () => {};
    mockFetchStatus.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve;
      })
    );
    render(
      <>
        <ProbeHost mountProbe="recent" />
        <ProbeHost mountProbe="recent" />
      </>
    );
    answer({ agents: [claude({ state: 'signed_out' })] });
    await waitFor(() => expect(screen.getAllByTestId('agents')).toHaveLength(2));
    expect(mockFetchStatus).toHaveBeenCalledTimes(1);
  });

  it('probes again once the shared status is older than the window', async () => {
    const now = vi.spyOn(Date, 'now');
    now.mockReturnValue(1_000_000);
    respondWith(claude({ state: 'signed_out' }));
    const first = render(<ProbeHost mountProbe="recent" />);
    await waitFor(() => expect(screen.getByTestId('agents')).toHaveTextContent('signed_out'));
    first.unmount();

    now.mockReturnValue(1_000_000 + CODING_AGENT_STATUS_REUSE_MS);
    respondWith(claude({ state: 'signed_in_subscription' }));
    render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    expect(mockFetchStatus).toHaveBeenCalledTimes(2);
    now.mockRestore();
  });

  it('always probes on Recheck, even inside the window', async () => {
    respondWith(claude({ state: 'signed_out' }));
    render(<ProbeHost mountProbe="recent" />);
    await waitFor(() => expect(screen.getByTestId('agents')).toHaveTextContent('signed_out'));

    respondWith(claude({ state: 'signed_in_subscription' }));
    fireEvent.click(screen.getByRole('button', { name: 'Recheck' }));
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    expect(mockFetchStatus).toHaveBeenCalledTimes(2);
  });

  it('probes on every mount of any other surface', async () => {
    respondWith(claude({ state: 'signed_out' }));
    const first = render(<ProbeHost />);
    await waitFor(() => expect(screen.getByTestId('agents')).toHaveTextContent('signed_out'));
    first.unmount();

    render(<ProbeHost />);
    await waitFor(() => expect(screen.getByTestId('agents')).toHaveTextContent('signed_out'));
    expect(mockFetchStatus).toHaveBeenCalledTimes(2);
  });

  it('keeps no failed probe, even one that failed while a later probe was out', async () => {
    const first = (() => {
      let reject: (error: Error) => void = () => {};
      const promise = new Promise<never>((_resolve, fail) => {
        reject = fail;
      });
      return { promise, reject };
    })();
    const second = (() => {
      let reject: (error: Error) => void = () => {};
      const promise = new Promise<never>((_resolve, fail) => {
        reject = fail;
      });
      return { promise, reject };
    })();
    mockFetchStatus.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const early = render(<ProbeHost mountProbe="recent" />);
    const late = render(<ProbeHost />);
    expect(mockFetchStatus).toHaveBeenCalledTimes(2);

    first.reject(new Error('the CLI hung'));
    second.reject(new Error('the CLI hung again'));
    await waitFor(() =>
      expect(screen.getAllByTestId('agents').map((line) => line.textContent)).toEqual([
        'the CLI hung',
        'the CLI hung again',
      ])
    );
    early.unmount();
    late.unmount();

    respondWith(claude({ state: 'signed_in_subscription' }));
    render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    expect(mockFetchStatus).toHaveBeenCalledTimes(3);
  });

  it('keeps the earlier status when a later probe fails', async () => {
    respondWith(claude({ state: 'signed_in_subscription' }));
    const first = render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );

    mockFetchStatus.mockRejectedValueOnce(new Error('the CLI hung'));
    fireEvent.click(screen.getByRole('button', { name: 'Recheck' }));
    await waitFor(() => expect(mockFetchStatus).toHaveBeenCalledTimes(2));
    first.unmount();

    // The failed probe is not what the next mount reads: the status before it is.
    render(<ProbeHost mountProbe="recent" />);
    await waitFor(() =>
      expect(screen.getByTestId('agents')).toHaveTextContent('signed_in_subscription')
    );
    expect(mockFetchStatus).toHaveBeenCalledTimes(2);
  });
});

describe('the Install button', () => {
  const originalElectron = window.electron;
  let install: ReturnType<typeof vi.fn>;
  let emit: ((payload: unknown) => void) | null;

  /** A window whose main started the daemon, answering `dep:check` with `entry` (or entries). */
  function onThisComputer(entry: Record<string, unknown> | Record<string, unknown>[] | null) {
    install = vi.fn(async () => ({ started: true }));
    emit = null;
    const entries = entry === null ? [] : Array.isArray(entry) ? entry : [entry];
    window.electron = {
      checkDependencies: vi.fn(async () => entries),
      installDependency: install,
      on: vi.fn((channel: string, callback: (event: unknown, payload: unknown) => void) => {
        if (channel === 'dependency-event') emit = (payload) => callback({}, payload);
        return () => {};
      }),
    } as unknown as typeof window.electron;
    vi.stubGlobal('appConfig', {
      get: (key: string) => (key === 'BIOROUTER_LOCAL_BACKEND' ? true : undefined),
      getAll: () => ({}),
    });
  }

  const mainClaude = {
    name: 'claude',
    displayName: 'Claude Code',
    version: null,
    installed: false,
    installCmd: 'npm install -g @anthropic-ai/claude-code@latest',
    requiresSudo: false,
    downloadUrl: '',
  };

  beforeEach(() => {
    vi.clearAllMocks();
    mockIsBrowserSurface.mockReturnValue(false);
    respondWith(claude({ state: 'not_installed' }));
  });

  afterEach(() => {
    window.electron = originalElectron;
    vi.unstubAllGlobals();
  });

  it('runs main’s entry by name after the click, then reads the status again', async () => {
    onThisComputer(mainClaude);
    render(<AgentsHost onSuccess={vi.fn()} />);

    const button = await screen.findByTestId('coding-agent-install-claude_code');
    expect(button).toHaveTextContent(agentCopy.install);
    expect(install).not.toHaveBeenCalled();
    fireEvent.click(button);
    await waitFor(() => expect(install).toHaveBeenCalledWith('claude'));
    expect(install).toHaveBeenCalledTimes(1);

    act(() => emit?.({ type: 'install-done', dep: 'claude', installed: true, version: '2.1.0' }));
    await waitFor(() => expect(mockFetchStatus).toHaveBeenCalledTimes(2));
  });

  it('sits on the not-installed row only, and Update on the installed row: never both', async () => {
    onThisComputer([
      mainClaude,
      {
        ...mainClaude,
        name: 'codex',
        displayName: 'Codex',
        installed: true,
        installCmd: 'npm install -g @openai/codex@latest',
      },
    ]);
    respondWith(
      claude({ state: 'not_installed' }),
      codex({ state: 'signed_out' }, { path: '/opt/homebrew/bin/codex' })
    );
    render(<AgentsHost onSuccess={vi.fn()} />);

    expect(await screen.findByTestId('coding-agent-update-codex')).toBeInTheDocument();
    expect(await screen.findByTestId('coding-agent-install-claude_code')).toBeInTheDocument();
    expect(screen.queryByTestId('coding-agent-install-codex')).not.toBeInTheDocument();
    expect(screen.queryByTestId('coding-agent-update-claude_code')).not.toBeInTheDocument();
  });

  it('is not drawn when main would run a different command than the row shows', async () => {
    onThisComputer({ ...mainClaude, installCmd: 'curl -fsSL https://claude.ai/install.sh | bash' });
    render(<AgentsHost onSuccess={vi.fn()} />);
    await screen.findByText('npm install -g @anthropic-ai/claude-code@latest');
    await waitFor(() => expect(window.electron.checkDependencies).toHaveBeenCalled());
    expect(screen.queryByTestId('coding-agent-install-claude_code')).not.toBeInTheDocument();
  });

  it('is not drawn for a command that needs sudo', async () => {
    onThisComputer({ ...mainClaude, requiresSudo: true });
    render(<AgentsHost onSuccess={vi.fn()} />);
    await waitFor(() => expect(window.electron.checkDependencies).toHaveBeenCalled());
    expect(screen.queryByTestId('coding-agent-install-claude_code')).not.toBeInTheDocument();
  });

  it('is not drawn in a served browser, which shows the command alone', async () => {
    onThisComputer(mainClaude);
    mockIsBrowserSurface.mockReturnValue(true);
    render(<AgentsHost onSuccess={vi.fn()} />);
    expect(
      await screen.findByText('npm install -g @anthropic-ai/claude-code@latest')
    ).toBeInTheDocument();
    expect(screen.queryByTestId('coding-agent-install-claude_code')).not.toBeInTheDocument();
    expect(window.electron.checkDependencies).not.toHaveBeenCalled();
  });
});
