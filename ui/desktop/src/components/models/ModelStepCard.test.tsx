import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../../api';
import BioRouterMessage from '../BioRouterMessage';
import {
  noteCardEnded,
  noteStreamedCrewStep,
  resetStreamedCrewStepsForTests,
} from '../crew/chat/streamedCrewSteps';
import ModelStepCard from './ModelStepCard';
import { modelStepCopy } from './ModelStepCard.copy';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';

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
    dismissModelStep: vi.fn(),
    agents: null as unknown,
    Terminal: FakeTerminal,
    fetchAccountStatus: vi.fn(),
    runInTerminal: vi.fn(),
  };
});

vi.mock('@xterm/xterm', () => ({ Terminal: mocks.Terminal }));
vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class {
    fit = vi.fn();
  },
}));
vi.mock('../onboarding/codingAgentStatus', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../onboarding/codingAgentStatus')>()),
  fetchAccountStatus: mocks.fetchAccountStatus,
}));
vi.mock('../../utils/terminalRunChannel', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../utils/terminalRunChannel')>()),
  runInTerminal: mocks.runInTerminal,
}));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  dismissModelStep: mocks.dismissModelStep,
}));
vi.mock('../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'the-person' }),
}));
vi.mock('../MarkdownContent', () => ({ default: () => null }));
vi.mock('../crew/onboarding/parts', () => ({
  EmbeddedTerminal: () => <div data-testid="embedded-terminal" />,
}));
// The coding agent's own body is codingAgentControls.test.tsx's; here only that the card draws it.
vi.mock('../onboarding/codingAgentControls', () => ({
  CommandBlock: ({ command }: { command: string }) => <code>{command}</code>,
  CodingAgentBody: ({ agent }: { agent: { loginCommand: string } }) => (
    <div data-testid="agent-body">{agent.loginCommand}</div>
  ),
  useCodingAgents: () => ({ agents: mocks.agents }),
}));

const SESSION = 'model-step-fixture';
const originalElectron = window.electron;

/** Main's own entry for each tool, as `dep:check` answers it on this computer. */
const MAIN_CODEX = {
  name: 'codex',
  displayName: 'Codex',
  version: null,
  installed: false,
  installCmd: 'npm install -g @openai/codex@latest',
  requiresSudo: false,
  downloadUrl: '',
};

let installDependency: ReturnType<typeof vi.fn>;
let checkDependencies: ReturnType<typeof vi.fn>;
let openExternal: ReturnType<typeof vi.fn>;
let startAccountSignIn: ReturnType<typeof vi.fn>;
let accountSignInLine: ReturnType<typeof vi.fn>;

/** A window whose main process started the daemon (`local`) or not, answering `deps`. */
function desktop(local: boolean, deps: unknown[]) {
  installDependency = vi.fn(async () => ({ started: true }));
  checkDependencies = vi.fn(async () => deps);
  openExternal = vi.fn(async () => undefined);
  startAccountSignIn = vi.fn(async () => ({
    success: true,
    sessionId: 'pane-1',
    cwd: '/Users/someone',
    backend: 'pty',
    line: 'shown only',
  }));
  accountSignInLine = vi.fn(async (account: string) => ({
    available: true,
    line: `/Applications/Biorouter.app/bin/biorouter models profile login ${account}`,
  }));
  window.electron = {
    checkDependencies,
    installDependency,
    openExternal,
    startAccountSignIn,
    accountSignInLine,
    disposeTerminalSession: vi.fn(async () => ({ success: true })),
    resizeTerminalSession: vi.fn(async () => ({ success: true })),
    writeTerminalSession: vi.fn(async () => ({ success: true })),
    onTerminalData: vi.fn(() => () => {}),
    onTerminalExit: vi.fn(() => () => {}),
    on: vi.fn(() => () => {}),
  } as unknown as typeof window.electron;
  vi.stubGlobal('appConfig', {
    get: (key: string) => (key === 'BIOROUTER_LOCAL_BACKEND' ? local : undefined),
    getAll: () => ({}),
  });
}

beforeEach(() => {
  mocks.dismissModelStep.mockReset().mockResolvedValue({ data: { status: 'dismissed' } });
  mocks.agents = null;
  mocks.fetchAccountStatus.mockReset().mockResolvedValue({
    account: 'claude_code@lab',
    provider: 'claude_code',
    displayName: 'Claude Code (Lab)',
    main: false,
    state: 'not_signed_in',
    loginCommand: 'biorouter models profile login claude_code@lab',
  });
  mocks.runInTerminal.mockReset();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe = vi.fn();
      disconnect = vi.fn();
    }
  );
  resetStreamedCrewStepsForTests();
  desktop(true, [MAIN_CODEX]);
});

afterEach(() => {
  window.electron = originalElectron;
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.biorouterSurface;
});

let nextId = 0;

/** A card message as the daemon publishes it: user-only, never stored. */
function card(step: unknown): Message {
  return {
    id: `model-step-message-${nextId++}`,
    role: 'assistant',
    created: 1,
    metadata: { userVisible: true, agentVisible: false },
    content: [
      {
        type: 'actionRequired',
        data: { actionType: 'modelStep', id: `card-${nextId++}`, step },
      },
    ],
  } as Message;
}

/** A card this window received on the chat's live stream. */
function streamed(step: unknown): Message {
  const message = card(step);
  noteStreamedCrewStep(SESSION, message);
  return message;
}

function idOf(message: Message): string {
  return (message.content[0] as { data: { id: string } }).data.id;
}

function standalone(message: Message, turnActive = true) {
  const content = message.content[0] as Parameters<
    typeof ModelStepCard
  >[0]['actionRequiredContent'];
  return (
    <ModelStepCard sessionId={SESSION} actionRequiredContent={content} turnActive={turnActive} />
  );
}

const codexInstall = {
  kind: 'install',
  target: 'codex',
  displayName: 'Codex',
  requiresSudo: false,
  // The daemon's own command differs here on purpose: the card must show main's.
  commandForServer: 'npm install -g @openai/codex@daemon',
};

function expectNoInput(container: HTMLElement) {
  expect(container.querySelector('input, textarea, select, [contenteditable]')).toBeNull();
}

function buttonNames(): string[] {
  return screen
    .queryAllByRole('button')
    .filter((button) => !button.getAttribute('aria-label')?.startsWith('About '))
    .map((button) => button.textContent ?? '');
}

describe('a model step card', () => {
  it('is drawn by the message that carries it', async () => {
    const message = streamed(codexInstall);
    render(
      <BioRouterMessage
        sessionId={SESSION}
        message={message}
        messages={[message]}
        toolCallNotifications={new Map()}
        onRunInTerminal={null}
        onOpenArtifact={vi.fn()}
        turnActive
      />
    );
    expect(await screen.findByTestId('model-step-card')).toHaveAttribute(
      'data-model-step',
      'install'
    );
  });

  it('keeps setup actions local and drops them on withdrawal without acting', async () => {
    const message = streamed({
      ...codexInstall,
      component: 'Decision',
      question: 'Untrusted question',
      choices: [{ label: 'Untrusted action', value: 'install' }],
    });
    render(standalone(message));
    const group = screen.getByRole('group', { name: 'Model setup' });
    const install = await screen.findByTestId('model-step-install');
    expect(group).toContainElement(install);
    expect(install).toHaveAttribute('data-a2ui-component', 'Button');
    expect(group).not.toHaveTextContent('Untrusted');
    expectNoInput(group);
    expect(buttonNames()).toEqual([modelStepCopy.install, modelStepCopy.notNow]);

    act(() => noteCardEnded(SESSION, idOf(message), 'withdrawn'));
    expect(screen.queryByRole('group', { name: 'Model setup' })).toBeNull();
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(installDependency).not.toHaveBeenCalled();
    expect(mocks.dismissModelStep).not.toHaveBeenCalled();
    expect(openExternal).not.toHaveBeenCalled();
  });

  it('shows main’s own command and runs main’s entry by name, never a command line', async () => {
    const view = render(standalone(streamed(codexInstall)));
    expect(screen.getByText(modelStepCopy.installTitle('Codex'))).toBeInTheDocument();
    expect(await screen.findByText(modelStepCopy.runsHere)).toBeInTheDocument();
    expect(checkDependencies).toHaveBeenCalledWith({ names: ['codex'] });
    expect(view.container.textContent).toContain(MAIN_CODEX.installCmd);
    expect(view.container.textContent).not.toContain('@daemon');
    expectNoInput(view.container);
    fireEvent.click(screen.getByTestId('model-step-install'));
    await waitFor(() => expect(installDependency).toHaveBeenCalledWith('codex'));
    expect(installDependency).toHaveBeenCalledTimes(1);
  });

  it('with a daemon on another computer shows the daemon’s command and no Install', async () => {
    desktop(false, [MAIN_CODEX]);
    const view = render(standalone(streamed(codexInstall)));
    expect(await screen.findByText(modelStepCopy.runItYourself)).toBeInTheDocument();
    expect(view.container.textContent).toContain(codexInstall.commandForServer);
    expect(checkDependencies).not.toHaveBeenCalled();
    expect(screen.queryByTestId('model-step-install')).toBeNull();
    expect(buttonNames()).toEqual([modelStepCopy.notNow]);
  });

  it('in a biorouter serve browser shows the daemon’s command only, and asks main nothing', async () => {
    // A served page has no main process of its own: even with the flag a desktop would carry,
    // the card never offers to run anything.
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const view = render(standalone(streamed(codexInstall)));
    expect(await screen.findByText(modelStepCopy.runItYourself)).toBeInTheDocument();
    expect(view.container.textContent).toContain(codexInstall.commandForServer);
    expect(checkDependencies).not.toHaveBeenCalled();
    expect(screen.queryByTestId('model-step-install')).toBeNull();
    expect(buttonNames()).toEqual([modelStepCopy.notNow]);
  });

  it('where main has no entry for the target, shows the daemon’s command and no Install', async () => {
    desktop(true, []);
    const view = render(standalone(streamed(codexInstall)));
    expect(await screen.findByText(modelStepCopy.runItYourself)).toBeInTheDocument();
    expect(view.container.textContent).toContain(codexInstall.commandForServer);
    expect(screen.queryByTestId('model-step-install')).toBeNull();
  });

  it('installs Node.js by the name main’s list gives it, node or npm', async () => {
    // Main's own probes, used when the bundled CLI cannot answer, call Node.js `npm`.
    desktop(true, [
      {
        ...MAIN_CODEX,
        name: 'npm',
        displayName: 'Node.js',
        installCmd: 'brew install node',
      },
    ]);
    render(
      standalone(
        streamed({
          kind: 'install',
          target: 'node',
          displayName: 'Node.js (npx)',
          requiresSudo: false,
          commandForServer: 'brew install node',
        })
      )
    );
    fireEvent.click(await screen.findByTestId('model-step-install'));
    await waitFor(() => expect(installDependency).toHaveBeenCalledWith('npm'));
  });

  it('never runs a command that needs sudo: it offers a terminal instead', async () => {
    desktop(true, [
      {
        ...MAIN_CODEX,
        name: 'ollama',
        displayName: 'Ollama',
        installCmd: 'curl -fsSL https://ollama.com/install.sh | sh',
        requiresSudo: true,
        downloadUrl: 'https://ollama.com/download',
      },
    ]);
    const view = render(
      standalone(
        streamed({
          kind: 'install',
          target: 'ollama',
          displayName: 'Ollama',
          requiresSudo: true,
          downloadUrl: 'https://ollama.com/download',
          commandForServer: 'curl -fsSL https://ollama.com/install.sh | sh',
        })
      )
    );
    expect(await screen.findByText(modelStepCopy.runItYourself)).toBeInTheDocument();
    expect(view.container.textContent).toContain('install.sh | sh');
    expect(screen.queryByTestId('model-step-install')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: modelStepCopy.openTerminal }));
    expect(screen.getByTestId('embedded-terminal')).toBeInTheDocument();
    expect(installDependency).not.toHaveBeenCalled();
  });

  it('for Ollama on macOS or Windows opens the download page', async () => {
    desktop(true, [
      {
        ...MAIN_CODEX,
        name: 'ollama',
        displayName: 'Ollama',
        installCmd: '',
        downloadUrl: 'https://ollama.com/download',
      },
    ]);
    render(
      standalone(
        streamed({
          kind: 'install',
          target: 'ollama',
          displayName: 'Ollama',
          requiresSudo: false,
          downloadUrl: 'https://ollama.com/download',
        })
      )
    );
    expect(await screen.findByText(modelStepCopy.downloadLead)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: modelStepCopy.openDownloadPage }));
    await waitFor(() => expect(openExternal).toHaveBeenCalledWith('https://ollama.com/download'));
    expect(installDependency).not.toHaveBeenCalled();
  });

  it('Not now dismisses with the person’s proof and says so', async () => {
    const message = streamed(codexInstall);
    render(standalone(message));
    await screen.findByText(modelStepCopy.runsHere);
    fireEvent.click(screen.getByRole('button', { name: modelStepCopy.notNow }));
    expect(await screen.findByText(modelStepCopy.dismissed)).toBeInTheDocument();
    expect(mocks.dismissModelStep).toHaveBeenCalledWith({
      headers: { 'X-User-Action': 'the-person' },
      body: { id: idOf(message), session_id: SESSION },
    });
    expect(installDependency).not.toHaveBeenCalled();
  });

  it('read back from a transcript draws one fixed line and no button', () => {
    const view = render(standalone(card(codexInstall)));
    expect(screen.getByTestId('model-step-ended')).toHaveTextContent(modelStepCopy.notWaiting);
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(view.container.textContent).not.toContain('npm install');
    expect(checkDependencies).not.toHaveBeenCalled();
  });

  it('draws one fixed line once the turn ends, or once the daemon ends the card', () => {
    const idle = render(standalone(streamed(codexInstall), false));
    expect(screen.getByTestId('model-step-ended')).toHaveTextContent(modelStepCopy.notWaiting);
    idle.unmount();

    const message = streamed(codexInstall);
    render(standalone(message));
    act(() => noteCardEnded(SESSION, idOf(message), 'withdrawn'));
    expect(screen.getByTestId('model-step-ended')).toHaveTextContent(modelStepCopy.ended.withdrawn);
    expect(screen.queryAllByRole('button')).toEqual([]);
  });

  it('a sign-in card draws the coding agent’s signed-out body on this computer', async () => {
    mocks.agents = [
      {
        kind: 'codex',
        providerId: 'codex',
        displayName: 'Codex',
        loginCommand: 'codex login',
        auth: { state: 'signed_out' },
      },
    ];
    const view = render(standalone(streamed({ kind: 'signIn', agent: 'codex' })));
    expect(screen.getByText(modelStepCopy.signInTitle('Codex'))).toBeInTheDocument();
    expect(screen.getByTestId('agent-body')).toHaveTextContent('codex login');
    expect(buttonNames()).toEqual([modelStepCopy.notNow]);
    expectNoInput(view.container);
  });

  it('a sign-in card for a daemon on another computer shows only the command', () => {
    desktop(false, []);
    mocks.agents = [
      {
        kind: 'claude_code',
        providerId: 'claude_code',
        displayName: 'Claude Code',
        loginCommand: 'claude auth login',
        auth: { state: 'signed_out' },
      },
    ];
    const view = render(standalone(streamed({ kind: 'signIn', agent: 'claude_code' })));
    expect(screen.queryByTestId('agent-body')).toBeNull();
    expect(screen.getByText(modelStepCopy.runItYourself)).toBeInTheDocument();
    expect(view.container.textContent).toContain('claude auth login');
  });

  it('a sign-in card for an account names it, shows its command, and signs in by its id alone', async () => {
    const view = render(
      standalone(streamed({ kind: 'signIn', agent: 'claude_code', account: 'claude_code@lab' }))
    );
    expect(
      await screen.findByText(modelStepCopy.signInTitle('Claude Code (Lab)'))
    ).toBeInTheDocument();
    expect(
      await screen.findByText(
        '/Applications/Biorouter.app/bin/biorouter models profile login claude_code@lab'
      )
    ).toBeInTheDocument();
    expect(accountSignInLine).toHaveBeenCalledWith('claude_code@lab');
    fireEvent.click(await screen.findByRole('button', { name: 'Sign in' }));

    await waitFor(() => expect(startAccountSignIn).toHaveBeenCalled());
    expect(startAccountSignIn.mock.calls[0][0]).toBe('claude_code@lab');
    expect(mocks.runInTerminal).not.toHaveBeenCalled();
    expect(mocks.fetchAccountStatus).toHaveBeenCalledWith('claude_code@lab');
    expectNoInput(view.container);
  });

  it('a sign-in card for an account on a daemon elsewhere shows the command and no button', async () => {
    desktop(false, []);
    render(standalone(streamed({ kind: 'signIn', agent: 'codex', account: 'codex@work' })));
    expect(
      await screen.findByText('biorouter models profile login codex@work')
    ).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Sign in' })).toBeNull();
    expect(accountSignInLine).not.toHaveBeenCalled();
  });

  it('a sign-in card whose account is not an account id draws fixed words and runs nothing', () => {
    render(
      standalone(streamed({ kind: 'signIn', agent: 'codex', account: 'codex@lab; rm -rf ~' }))
    );
    expect(screen.getByText(modelStepCopy.unknownTitle)).toBeInTheDocument();
    expect(document.body.textContent).not.toContain('rm -rf');
    expect(accountSignInLine).not.toHaveBeenCalled();
    expect(mocks.fetchAccountStatus).not.toHaveBeenCalled();
  });

  it('an account sign-in card read back from a transcript draws one fixed line', () => {
    render(standalone(card({ kind: 'signIn', agent: 'codex', account: 'codex@work' })));
    expect(screen.getByTestId('model-step-ended')).toHaveTextContent(modelStepCopy.notWaiting);
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(mocks.fetchAccountStatus).not.toHaveBeenCalled();
  });

  it('a step this app does not know draws fixed words', () => {
    render(standalone(streamed({ kind: 'somethingNew', secret: 'x' })));
    expect(screen.getByText(modelStepCopy.unknownTitle)).toBeInTheDocument();
    expect(document.body.textContent).not.toContain('secret');
  });
});
