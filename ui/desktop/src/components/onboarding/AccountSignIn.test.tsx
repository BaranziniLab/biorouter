import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AccountSignIn, SIGN_IN_POLL_MS, accountStateLine } from './AccountSignIn';
import { accountSignInCopy } from './copy';
import type { CodingAgentAccount } from './codingAgentStatus';

const mocks = vi.hoisted(() => {
  class FakeTerminal {
    cols = 80;
    rows = 14;
    options: Record<string, unknown> = {};
    open = vi.fn();
    loadAddon = vi.fn();
    focus = vi.fn();
    dispose = vi.fn();
    write = vi.fn();
    onData = vi.fn(() => ({ dispose: vi.fn() }));
  }
  return {
    Terminal: FakeTerminal,
    fetchAccountStatus: vi.fn(),
    signOutAccount: vi.fn(),
    installsHere: vi.fn(() => true),
    browser: vi.fn(() => false),
    runInTerminal: vi.fn(),
    startAccountSignIn: vi.fn(),
    accountSignInLine: vi.fn(),
    disposeTerminalSession: vi.fn().mockResolvedValue(undefined),
  };
});

vi.mock('@xterm/xterm', () => ({ Terminal: mocks.Terminal }));
vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class {
    fit = vi.fn();
  },
}));
vi.mock('./codingAgentStatus', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./codingAgentStatus')>()),
  fetchAccountStatus: mocks.fetchAccountStatus,
  signOutAccount: mocks.signOutAccount,
}));
vi.mock('../../utils/onRequestInstall', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/onRequestInstall')>()),
  installsOnTheDaemonsComputer: () => mocks.installsHere(),
}));
vi.mock('../../utils/surface', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/surface')>()),
  isBrowserSurface: () => mocks.browser(),
}));
// The channel that types a string into whatever a pane runs. A sign-in must never use it.
vi.mock('../../utils/terminalRunChannel', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/terminalRunChannel')>()),
  runInTerminal: mocks.runInTerminal,
}));

class ResizeObserverStub {
  observe = vi.fn();
  disconnect = vi.fn();
}

const lab = (state: CodingAgentAccount['state'], over: Partial<CodingAgentAccount> = {}) =>
  ({
    account: 'claude_code@lab',
    provider: 'claude_code',
    displayName: 'Claude Code (Lab)',
    name: 'Lab',
    main: false,
    state,
    loginCommand: 'biorouter models profile login claude_code@lab',
    ...over,
  }) satisfies CodingAgentAccount;

function show(initialStatus?: CodingAgentAccount) {
  return render(
    <AccountSignIn
      account="claude_code@lab"
      name="Claude Code (Lab)"
      provider="claude_code"
      initialStatus={initialStatus}
    />
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal('ResizeObserver', ResizeObserverStub);
  mocks.installsHere.mockReturnValue(true);
  mocks.browser.mockReturnValue(false);
  mocks.accountSignInLine.mockResolvedValue({
    available: true,
    line: "'/Applications/Biorouter.app/bin/biorouter' models profile login claude_code@lab",
  });
  mocks.startAccountSignIn.mockResolvedValue({
    success: true,
    sessionId: 'pane-1',
    cwd: '/Users/someone',
    backend: 'pty',
    line: 'shown only',
  });
  window.electron = {
    accountSignInLine: mocks.accountSignInLine,
    startAccountSignIn: mocks.startAccountSignIn,
    disposeTerminalSession: mocks.disposeTerminalSession,
    resizeTerminalSession: vi.fn().mockResolvedValue(undefined),
    writeTerminalSession: vi.fn().mockResolvedValue(undefined),
    onTerminalData: vi.fn(() => vi.fn()),
    onTerminalExit: vi.fn(() => vi.fn()),
  } as unknown as typeof window.electron;
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('an account state line', () => {
  it('names the hint and the plan, and never more than the daemon gave', () => {
    expect(accountStateLine(lab('signed_in', { hint: 'a…@example.com', plan: 'max' }))).toBe(
      'Signed in as a…@example.com · Max'
    );
    expect(accountStateLine(lab('signed_in'))).toBe('Signed in as your account');
    expect(accountStateLine(lab('not_signed_in'))).toBe('Not signed in');
  });

  it('says what an API key sign-in means for each agent', () => {
    expect(accountStateLine(lab('signed_in_api_key'))).toBe(
      'Signed in with an API key. Claude Code accounts in Biorouter use your Claude plan; sign out and sign in with your plan.'
    );
    expect(accountStateLine(lab('signed_in_api_key', { provider: 'codex' }))).toBe(
      'Signed in with an API key. Codex accounts in Biorouter use your ChatGPT plan; sign out and sign in with your plan.'
    );
  });
});

describe('the account sign-in body', () => {
  it('signs in by sending main the account id only, never a command or a typed line', async () => {
    mocks.fetchAccountStatus
      .mockResolvedValueOnce(lab('not_signed_in'))
      .mockResolvedValue(lab('signed_in', { address: 'ada@example.com', plan: 'max' }));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    show();

    expect(await screen.findByText('Not signed in')).toBeInTheDocument();
    expect(
      await screen.findByText(
        "'/Applications/Biorouter.app/bin/biorouter' models profile login claude_code@lab"
      )
    ).toBeInTheDocument();
    fireEvent.click(await screen.findByRole('button', { name: accountSignInCopy.signIn }));

    const dialog = await screen.findByRole('dialog', {
      name: accountSignInCopy.dialogTitle('Claude Code (Lab)'),
    });
    await waitFor(() => expect(mocks.startAccountSignIn).toHaveBeenCalled());
    expect(mocks.startAccountSignIn).toHaveBeenCalledWith('claude_code@lab', {
      cols: 80,
      rows: 14,
    });
    expect(mocks.runInTerminal).not.toHaveBeenCalled();

    // The pane's wait reads this one account every few seconds.
    await act(async () => {
      vi.advanceTimersByTime(SIGN_IN_POLL_MS);
    });
    expect(
      await within(dialog).findByText('Signed in as ada@example.com · Max')
    ).toBeInTheDocument();
    for (const call of mocks.fetchAccountStatus.mock.calls)
      expect(call).toEqual(['claude_code@lab']);
  });

  it('shows the command as text, with no button, where the terminal cannot run it', async () => {
    mocks.installsHere.mockReturnValue(false);
    show(lab('not_signed_in'));

    expect(await screen.findByText(accountSignInCopy.runItYourself)).toBeInTheDocument();
    expect(screen.getByText('biorouter models profile login claude_code@lab')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: accountSignInCopy.signIn })).toBeNull();
    expect(screen.getByRole('button', { name: accountSignInCopy.recheck })).toBeInTheDocument();
    expect(mocks.accountSignInLine).not.toHaveBeenCalled();
  });

  it('has no button on a served page either', async () => {
    mocks.browser.mockReturnValue(true);
    show(lab('not_signed_in'));
    expect(await screen.findByText(accountSignInCopy.runItYourself)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: accountSignInCopy.signIn })).toBeNull();
  });

  it('has no button where this copy has no bundled CLI', async () => {
    mocks.accountSignInLine.mockResolvedValue({ available: false });
    show(lab('not_signed_in'));
    expect(await screen.findByText(accountSignInCopy.runItYourself)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: accountSignInCopy.signIn })).toBeNull();
  });

  it('warns about the same vendor account twice and offers a sign-out', async () => {
    mocks.signOutAccount.mockResolvedValue(lab('not_signed_in'));
    show(lab('signed_in', { hint: 'a…@example.com', sameAccountAs: 'Claude Code' }));

    expect(screen.getByText('Same account as Claude Code.')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: accountSignInCopy.signOut }));
    expect(
      screen.getByText(accountSignInCopy.signOutMessage('Claude Code (Lab)'))
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: accountSignInCopy.signOutConfirm }));

    await waitFor(() => expect(mocks.signOutAccount).toHaveBeenCalledWith('claude_code@lab'));
    expect(await screen.findByText('Not signed in')).toBeInTheDocument();
  });

  it('offers a sign-out for an API key sign-in, and none for a plan sign-in', async () => {
    const { unmount } = show(lab('signed_in_api_key'));
    await waitFor(() => expect(mocks.accountSignInLine).toHaveBeenCalledTimes(1));
    expect(screen.getByRole('button', { name: accountSignInCopy.signOut })).toBeInTheDocument();
    unmount();
    show(lab('signed_in', { hint: 'a…@example.com' }));
    await waitFor(() => expect(mocks.accountSignInLine).toHaveBeenCalledTimes(2));
    expect(screen.queryByRole('button', { name: accountSignInCopy.signOut })).toBeNull();
    expect(screen.queryByRole('button', { name: accountSignInCopy.signIn })).toBeNull();
  });
});
