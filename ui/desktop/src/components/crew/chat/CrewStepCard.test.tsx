import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import BioRouterMessage from '../../BioRouterMessage';
import type { Message } from '../../../api';
import CrewStepCard from './CrewStepCard';
import { dismissStep } from './CrewStepFrame';
import { crewStepCopy } from './CrewStepCard.copy';
import { crewSignInStepCopy } from './CrewSignInStep.copy';
import { crewVaultStepCopy } from './CrewVaultStep.copy';
import { crewHostKeyStepCopy } from './CrewHostKeyStep.copy';
import {
  noteCardEnded,
  noteStreamedCrewStep,
  resetStreamedCrewStepsForTests,
} from './streamedCrewSteps';

interface DialogProps {
  open: boolean;
  host: string;
  onSignedIn: () => void;
  onClose: () => void;
}

const mocks = vi.hoisted(() => ({
  dismissCrewStep: vi.fn(),
  dialogs: [] as DialogProps[],
}));

vi.mock('../../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  dismissCrewStep: mocks.dismissCrewStep,
}));
vi.mock('../../MarkdownContent', () => ({ default: () => null }));
// The window's name is the daemon's read (signInWindowName.test.ts); no daemon here.
vi.mock('./signInWindowName', () => ({ useSignInWindowName: () => 'daemon-name' }));
vi.mock('../auth/SignInDialog', () => ({
  SignInDialog: (props: DialogProps) => {
    mocks.dialogs.push(props);
    return props.open ? <div data-testid="sign-in-window" /> : null;
  },
}));

const SESSION = 'crew-step-fixture';
const originalElectron = window.electron;

beforeEach(() => {
  mocks.dismissCrewStep.mockReset().mockResolvedValue({ data: { status: 'dismissed' } });
  mocks.dialogs.length = 0;
  resetStreamedCrewStepsForTests();
});

afterEach(() => {
  window.electron = originalElectron;
});

let nextId = 0;

/** A card message as the daemon publishes it: user-only, never stored. */
function card(step: unknown): Message {
  return {
    id: `crew-step-message-${nextId++}`,
    role: 'assistant',
    created: 1,
    metadata: { userVisible: true, agentVisible: false },
    content: [
      {
        type: 'actionRequired',
        data: { actionType: 'crewStep', id: `card-${nextId++}`, step },
      },
    ],
  } as Message;
}

/** A card this window received on the chat's live stream, as the chat stream notes it. */
function streamed(step: unknown): Message {
  const message = card(step);
  noteStreamedCrewStep(SESSION, message);
  return message;
}

const signIn = {
  kind: 'signIn',
  target: { kind: 'setup', jobId: 'job-1' },
  server: 'hpc.example.edu',
  login: 'you@hpc.example.edu',
};

function inMessage(message: Message, turnActive?: boolean) {
  return (
    <BioRouterMessage
      sessionId={SESSION}
      message={message}
      messages={[message]}
      toolCallNotifications={new Map()}
      onRunInTerminal={null}
      onOpenArtifact={vi.fn()}
      turnActive={turnActive}
    />
  );
}

function standalone(message: Message, turnActive = true) {
  const content = message.content[0] as Parameters<typeof CrewStepCard>[0]['actionRequiredContent'];
  return (
    <CrewStepCard sessionId={SESSION} actionRequiredContent={content} turnActive={turnActive} />
  );
}

/** No surface on a card can take a value: no field, no editable region. */
function expectNoInput(container: HTMLElement) {
  expect(container.querySelector('input, textarea, select, [contenteditable]')).toBeNull();
}

/** The one fixed line, with no button and nothing the card carried. */
function expectOnlyTheFixedLine(container: HTMLElement) {
  expect(screen.getByTestId('crew-step-ended')).toHaveTextContent(crewStepCopy.notWaiting);
  expect(screen.queryByTestId('crew-step-card')).toBeNull();
  expect(screen.queryAllByRole('button')).toEqual([]);
  expect(container.textContent).not.toContain('hpc.example.edu');
  expectNoInput(container);
}

function withSignInWindow() {
  window.electron = {
    createCrewAuthentication: vi.fn(),
    createCrewSetupAuthentication: vi.fn(),
  } as unknown as typeof window.electron;
}

describe('a Crew step card in a chat', () => {
  it('is drawn by the message that carries it', () => {
    const view = render(inMessage(streamed(signIn), true));
    const drawn = screen.getByTestId('crew-step-card');
    expect(drawn).toHaveAttribute('data-crew-step', 'signIn');
    expect(screen.getByText(crewSignInStepCopy.title('you@hpc.example.edu'))).toBeInTheDocument();
    expect(screen.getByText(crewStepCopy.actsAsYou)).toBeInTheDocument();
    expectNoInput(view.container);
  });

  it('keeps Crew setup tied to the live card and ignores supplied decision fields', () => {
    withSignInWindow();
    const message = streamed({
      ...signIn,
      component: 'Decision',
      question: 'Untrusted question',
      choices: [{ label: 'Untrusted action', value: 'signIn' }],
    });
    const view = render(standalone(message));
    const group = screen.getByRole('group', { name: 'Crew setup' });
    expect(group).toContainElement(screen.getByTestId('crew-step-card'));
    const signInLabel = crewSignInStepCopy.signInLabel(signIn.login, signIn.server);
    expect(screen.getByRole('button', { name: signInLabel })).toHaveAttribute(
      'data-a2ui-component',
      'Button'
    );
    expect(group).not.toHaveTextContent('Untrusted');
    expectNoInput(group);
    expect(screen.queryByTestId('sign-in-window')).toBeNull();
    expect(mocks.dismissCrewStep).not.toHaveBeenCalled();

    view.rerender(standalone(message, false));
    expect(screen.queryByRole('group', { name: 'Crew setup' })).toBeNull();
    expectOnlyTheFixedLine(view.container);
    expect(mocks.dismissCrewStep).not.toHaveBeenCalled();
  });

  it('draws each step in fixed words with the daemon’s values sanitized', () => {
    const sneaky = render(
      standalone(streamed({ ...signIn, login: 'you\u202E@hpc.example.edu\u200B' }))
    );
    expect(screen.getByText(crewSignInStepCopy.title('you@hpc.example.edu'))).toBeInTheDocument();
    expect(screen.getByText(crewSignInStepCopy.fallback)).toBeInTheDocument();
    expectNoInput(sneaky.container);
    sneaky.unmount();

    const unlock = render(standalone(streamed({ kind: 'vault', action: 'unlock' })));
    expect(screen.getByText(crewVaultStepCopy.unlockTitle)).toBeInTheDocument();
    expect(screen.getByText(crewVaultStepCopy.fallbackWarning)).toBeInTheDocument();
    expectNoInput(unlock.container);
    unlock.unmount();

    const init = render(standalone(streamed({ kind: 'vault', action: 'init' })));
    expect(screen.getByText(crewVaultStepCopy.initTitle)).toBeInTheDocument();
    init.unmount();

    // The host-key card's own behaviour (its buttons, the terminal, Not now) is
    // CrewHostKeyStep.test.tsx's; here only that each kind draws its card.
    const offered = 'SHA256:' + 'A'.repeat(43);
    const unknownKey = render(
      standalone(
        streamed({
          kind: 'hostKey',
          host: 'hpc.example.edu',
          port: 22,
          login: 'you',
          offered,
          changed: false,
        })
      )
    );
    expect(
      screen.getByText(crewHostKeyStepCopy.unknownTitle('hpc.example.edu'))
    ).toBeInTheDocument();
    expect(unknownKey.container.textContent).toContain(offered);
    expectNoInput(unknownKey.container);
    unknownKey.unmount();

    const changed = render(
      standalone(
        streamed({
          kind: 'hostKey',
          host: 'hpc.example.edu',
          port: 22,
          login: 'you',
          changed: true,
        })
      )
    );
    expect(
      screen.getByText(crewHostKeyStepCopy.changedTitle('hpc.example.edu'))
    ).toBeInTheDocument();
    expect(
      screen
        .getAllByRole('button')
        .filter((button) => !button.getAttribute('aria-label')?.startsWith('About '))
        .map((button) => button.textContent)
    ).toEqual(['Copy details for IT']);
    changed.unmount();
  });

  it('draws a step it does not know in fixed words, never an input', () => {
    const view = render(
      inMessage(streamed({ kind: 'somethingNewer', prompt: 'Type your password' }), true)
    );
    expect(screen.getByTestId('crew-step-card')).toHaveAttribute('data-crew-step', 'unknown');
    // A short title, the warning in view, and what the step is behind the title's info tip
    // (owner, 2026-11-13; design.md 9.16).
    expect(screen.getByText(crewStepCopy.unknownTitle)).toBeInTheDocument();
    expect(crewStepCopy.unknownTitle).toBe('A Crew step needs you.');
    expect(screen.getByText(crewStepCopy.unknownWarning)).not.toHaveClass('sr-only');
    expect(crewStepCopy.unknownWarning).toBe(
      'Never type a password, code or passphrase into the chat.'
    );
    expect(
      screen.getByRole('button', { name: `About ${crewStepCopy.unknownHelpLabel}` })
    ).toHaveAccessibleDescription(
      'This chat needs a step only you can take in Crew. Open Crew to finish it.'
    );
    expect(screen.getByText(crewStepCopy.unknownHelp)).toHaveClass('sr-only');
    expect(screen.queryByText('Type your password')).toBeNull();
    expectNoInput(view.container);
  });

  it('dismisses with the card and its chat, and nothing else', async () => {
    expect(await dismissStep('chat-1', 'card-1')).toBe(true);
    // The headers are the person's proof (CrewStepFrame.test.tsx pins them).
    expect(mocks.dismissCrewStep).toHaveBeenCalledWith({
      headers: expect.any(Object),
      body: { id: 'card-1', session_id: 'chat-1', outcome: 'dismiss' },
    });
    mocks.dismissCrewStep.mockResolvedValueOnce({ error: { status: 'unknown' } });
    expect(await dismissStep('chat-1', 'gone')).toBe(false);
  });
});

describe('a Crew step card nothing waits on', () => {
  it('draws one fixed line in a saved transcript, which passes no running turn', () => {
    withSignInWindow();
    // History and every other read-only replay render the message with no turn state.
    const view = render(inMessage(streamed(signIn)));
    expectOnlyTheFixedLine(view.container);
    expect(screen.getByTestId('crew-step-ended')).toHaveAttribute('data-crew-step', 'signIn');
    expect(mocks.dialogs).toEqual([]);
  });

  it('draws one fixed line for a card read from stored rows, even while a turn runs', () => {
    withSignInWindow();
    // An imported or forged session file: the card's words are whatever the file says, and the
    // daemon never stored a step card, so this one waits on nothing.
    for (const step of [
      signIn,
      { kind: 'vault', action: 'unlock' },
      { kind: 'hostKey', host: 'hpc.example.edu', port: 22, login: 'you', changed: false },
      { kind: 'somethingNewer', prompt: 'Type your password' },
    ]) {
      const view = render(inMessage(card(step), true));
      expectOnlyTheFixedLine(view.container);
      expect(view.container.textContent).not.toContain('Type your password');
      view.unmount();
    }
    expect(mocks.dialogs).toEqual([]);
  });

  it('turns into the fixed line once the chat’s turn ends', () => {
    withSignInWindow();
    const message = streamed(signIn);
    const view = render(standalone(message, true));
    expect(screen.getByRole('button', { name: /^Sign in to/ })).toBeInTheDocument();
    view.rerender(standalone(message, false));
    expectOnlyTheFixedLine(view.container);
  });

  it('keeps an open Sign in window until the person closes it, then draws the fixed line', () => {
    withSignInWindow();
    const message = streamed(signIn);
    const view = render(standalone(message, true));
    fireEvent.click(screen.getByRole('button', { name: /^Sign in to/ }));
    expect(screen.getByTestId('sign-in-window')).toBeInTheDocument();
    // The call timed out while the person was typing: the window is not pulled from under them.
    view.rerender(standalone(message, false));
    expect(screen.getByTestId('sign-in-window')).toBeInTheDocument();
    expect(screen.getByTestId('crew-step-card')).toBeInTheDocument();
    act(() => mocks.dialogs[mocks.dialogs.length - 1].onClose());
    expectOnlyTheFixedLine(view.container);
  });
});

/** The card ID a fixture message carries. */
function cardIdOf(message: Message): string {
  return (message.content[0] as { data: { id: string } }).data.id;
}

const changedKey = {
  kind: 'hostKey',
  host: 'hpc.example.edu',
  port: 22,
  login: 'you',
  offered: 'SHA256:' + 'B'.repeat(43),
  known: 'SHA256:' + 'C'.repeat(43),
  changed: true,
};

describe('a Crew step card the daemon ends (WI-17)', () => {
  it('draws how it ended the moment the daemon says so, while the turn still runs', () => {
    withSignInWindow();
    for (const [ending, words] of Object.entries(crewStepCopy.ended)) {
      const message = streamed(signIn);
      const view = render(standalone(message, true));
      expect(screen.getByRole('button', { name: /^Sign in to/ })).toBeInTheDocument();
      act(() => noteCardEnded(SESSION, cardIdOf(message), ending));
      const line = screen.getByTestId('crew-step-ended');
      expect(line).toHaveTextContent(words);
      expect(line).toHaveAttribute('data-ending', ending);
      expect(screen.queryByTestId('crew-step-card')).toBeNull();
      expect(screen.queryAllByRole('button')).toEqual([]);
      expect(view.container.textContent).not.toContain('hpc.example.edu');
      expectNoInput(view.container);
      view.unmount();
    }
    expect(mocks.dismissCrewStep).not.toHaveBeenCalled();
  });

  it('draws a card ended when its end came first, and never another chat’s end', () => {
    withSignInWindow();
    const early = card(signIn);
    noteCardEnded(SESSION, cardIdOf(early), 'dismissed');
    noteStreamedCrewStep(SESSION, early);
    const view = render(standalone(early, true));
    expect(screen.getByTestId('crew-step-ended')).toHaveTextContent(crewStepCopy.ended.dismissed);
    view.unmount();

    const mine = streamed(signIn);
    noteCardEnded('another-chat', cardIdOf(mine), 'withdrawn');
    render(standalone(mine, true));
    expect(screen.getByRole('button', { name: /^Sign in to/ })).toBeInTheDocument();
  });

  it('keeps an open Sign in window through an end, then says how it ended', () => {
    withSignInWindow();
    const message = streamed(signIn);
    render(standalone(message, true));
    fireEvent.click(screen.getByRole('button', { name: /^Sign in to/ }));
    act(() => noteCardEnded(SESSION, cardIdOf(message), 'withdrawn'));
    expect(screen.getByTestId('sign-in-window')).toBeInTheDocument();
    act(() => mocks.dialogs[mocks.dialogs.length - 1].onClose());
    expect(screen.getByTestId('crew-step-ended')).toHaveTextContent(crewStepCopy.ended.withdrawn);
  });

  it('names nothing for a stored card, even one this window saw end elsewhere', () => {
    const stored = card(signIn);
    noteCardEnded(SESSION, cardIdOf(stored), 'timed_out');
    const view = render(inMessage(stored, true));
    expectOnlyTheFixedLine(view.container);
    expect(screen.getByTestId('crew-step-ended')).not.toHaveAttribute('data-ending');
  });
});

describe('a changed host key, kept as a notice (WI-17)', () => {
  it('draws its details when streamed, whatever ends or the turn does', () => {
    const message = streamed(changedKey);
    const view = render(standalone(message, false));
    expect(
      screen.getByText(crewHostKeyStepCopy.changedTitle('hpc.example.edu'))
    ).toBeInTheDocument();
    act(() => noteCardEnded(SESSION, cardIdOf(message), 'withdrawn'));
    expect(
      screen.getByText(crewHostKeyStepCopy.changedTitle('hpc.example.edu'))
    ).toBeInTheDocument();
    expectNoInput(view.container);
  });

  it('draws one fixed notice when read back, naming no host and no fingerprint', () => {
    const view = render(inMessage(card(changedKey), false));
    const line = screen.getByTestId('crew-step-ended');
    expect(line).toHaveTextContent(crewStepCopy.changedKeyNotice);
    expect(line).toHaveAttribute('data-crew-step', 'hostKey');
    // The refusal is the line; what it means for the server is its info tip, word for word, and
    // that icon is the only button: nothing here acts (owner, 2026-11-13; design.md 9.16).
    const about = screen.getByRole('button', {
      name: `About ${crewStepCopy.changedKeyNoticeHelpLabel}`,
    });
    expect(about).toHaveAccessibleDescription(
      "Nothing connects to it until the server's IT team confirms the change."
    );
    expect(screen.getByText(crewStepCopy.changedKeyNoticeHelp)).toHaveClass('sr-only');
    expect(screen.queryAllByRole('button')).toEqual([about]);
    expect(view.container.textContent).not.toContain('hpc.example.edu');
    expect(view.container.textContent).not.toContain('SHA256:');
    expectNoInput(view.container);
  });
});

describe('the Crew step copy', () => {
  it('says computer, never device, and uses no dashes', () => {
    const words = [
      crewStepCopy.unknownTitle,
      crewStepCopy.unknownHelpLabel,
      crewStepCopy.unknownHelp,
      crewStepCopy.unknownWarning,
      crewStepCopy.actsAsYou,
      crewStepCopy.notWaiting,
      crewStepCopy.changedKeyNotice,
      crewStepCopy.changedKeyNoticeHelpLabel,
      crewStepCopy.changedKeyNoticeHelp,
      ...Object.values(crewStepCopy.ended),
      crewSignInStepCopy.title('x'),
      crewSignInStepCopy.fallback,
      crewSignInStepCopy.fallbackHow,
      crewSignInStepCopy.windowFallback,
      crewVaultStepCopy.unlockTitle,
      crewVaultStepCopy.initTitle,
      crewVaultStepCopy.fallbackWarning,
      crewVaultStepCopy.unlockHow,
      crewVaultStepCopy.initHow,
      crewHostKeyStepCopy.unknownTitle('x'),
      crewHostKeyStepCopy.changedTitle('x'),
      crewHostKeyStepCopy.read,
      crewHostKeyStepCopy.goesOn,
      crewHostKeyStepCopy.notNow,
      crewHostKeyStepCopy.dismissed,
      crewHostKeyStepCopy.dismissedHelp,
      crewHostKeyStepCopy.ended,
    ];
    for (const text of words) {
      expect(text).not.toMatch(/\bdevices?\b/i);
      expect(text).not.toMatch(/[–—]/);
    }
  });
});
