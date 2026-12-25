import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  ChatTurnError,
  hasVisibleTurnErrorMessage,
  presentChatTurnError,
  presentStoredTurnError,
  turnErrorNoticeMessage,
} from './ChatTurnError';
import type { Message } from '../../api';
import type { ChatTurnErrorData } from '../../types/turnError';
import { transcriptCopy } from '../transcript/copy';

const QUOTA_ERROR =
  'Stream error: provider_failure: Request failed: Stream decode error: Responses API error: Object {"type": String("insufficient_quota"), "code": String("insufficient_quota"), "message": String("You exceeded your current quota, please check your plan and billing details."), "param": Null}';

function error(overrides: Partial<ChatTurnErrorData> = {}): ChatTurnErrorData {
  return {
    message: 'Provider rejected the request',
    code: 'provider_failure',
    scope: 'provider',
    retryable: false,
    ...overrides,
  };
}

describe('ChatTurnError', () => {
  it('presents known provider categories without depending on raw provider wording', () => {
    expect(presentChatTurnError(error({ providerKind: 'quota' }))).toMatchObject({
      title: 'Model quota exceeded',
      message: 'Provider rejected the request',
    });
    expect(presentChatTurnError(error({ providerKind: 'auth' }))).toMatchObject({
      title: 'Model authentication failed',
    });
  });

  it('extracts a provider message from the reported legacy quota payload', () => {
    expect(
      presentChatTurnError(error({ message: QUOTA_ERROR, technicalDetails: QUOTA_ERROR }))
    ).toEqual({
      title: 'Model quota exceeded',
      message: 'You exceeded your current quota, please check your plan and billing details.',
      details: QUOTA_ERROR,
    });
  });

  it('renders unknown future errors with a safe generic fallback', () => {
    render(
      <ChatTurnError
        error={error({
          providerKind: 'brand_new_rejection',
          message: 'A future provider-specific rejection',
        })}
      />
    );

    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('Model request failed');
    expect(alert).toHaveTextContent('A future provider-specific rejection');
  });

  it('keeps long technical details wrapped in a collapsed expandable region', () => {
    const details = `provider_failure: ${'very-long-provider-payload'.repeat(20)}`;
    render(
      <ChatTurnError
        error={error({
          providerKind: 'unknown',
          technicalDetails: details,
        })}
      />
    );

    // The shared Disclosure, labelled "Details": closed, the payload is not
    // mounted at all; opened, it wraps however long the payload is.
    const trigger = screen.getByRole('button', { name: transcriptCopy.turn.details });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText(details)).toBeNull();
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');

    const detailBody = screen.getByText(details);
    expect(detailBody).toHaveClass('break-words');
    expect(detailBody).toHaveClass('[overflow-wrap:anywhere]');
    // One well, as a tool call's expanded body is (R-27: a fill, no frame).
    expect(detailBody).toHaveClass('rounded-element', 'bg-background-well', 'p-3');
    expect(detailBody.className).not.toMatch(/\bborder\b/);
  });

  it('labels a transient backend-unreachable failure distinctly from a provider failure', () => {
    const presentation = presentChatTurnError(
      error({
        message: 'Failed to fetch',
        code: 'session_load_unreachable',
        scope: 'transport',
        retryable: true,
        technicalDetails: 'Failed to fetch',
      })
    );

    // Backend (biorouterd) down reads as its own thing — not "check provider
    // settings", which would send the user hunting for a key that is fine.
    expect(presentation.title).toBe('Backend unreachable');
    expect(presentation.message).toContain('backend is restarting');
    expect(presentation.message).not.toContain('provider settings');
  });

  // Owner, 2026-11-13: the error's first sentence stays on the row; the advice after it is the
  // info icon beside it, and still its accessible description.
  it('shows the first sentence of a long message and puts the advice behind the info icon', () => {
    render(
      <ChatTurnError
        error={error({
          message: 'Failed to fetch',
          code: 'session_load_unreachable',
          scope: 'transport',
          retryable: true,
        })}
        onRetry={vi.fn()}
      />
    );
    expect(screen.getByText("Biorouter's backend is restarting or unreachable.")).toHaveClass(
      'text-secondary',
      'text-text-muted'
    );
    expect(screen.getByRole('button', { name: 'About this error' })).toHaveAccessibleDescription(
      'Your chat is safe. Retry in a moment, or check that the app is running.'
    );
    // The whole message still reaches a screen reader with the alert.
    expect(screen.getByRole('alert')).toHaveTextContent(
      "Biorouter's backend is restarting or unreachable. Your chat is safe."
    );
  });

  it('folds a long tail into Details beside the raw payload, word for word', () => {
    const advice =
      'Retrying will not help until the key or sign-in is fixed. Once it is, send your message again. This chat reads the new credentials with its next message.';
    render(
      <ChatTurnError
        error={error({ message: `Authentication failed. ${advice}`, technicalDetails: 'raw 401' })}
      />
    );
    expect(screen.getByText('Authentication failed.')).toBeInTheDocument();
    expect(screen.queryByText(advice)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: transcriptCopy.turn.details }));
    expect(screen.getByText(advice)).toBeInTheDocument();
    expect(screen.getByText('raw 401')).toBeInTheDocument();
  });

  it('labels a dropped stream as a mid-response interruption', () => {
    const presentation = presentChatTurnError(
      error({
        message: 'stream closed',
        code: 'stream_interrupted',
        scope: 'transport',
        retryable: true,
      })
    );
    expect(presentation.title).toBe('Connection dropped');
    expect(presentation.message).toContain('dropped before the response finished');
  });

  // Live QA, 2026-11-11: five identical `decisions__decide` calls ended the turn
  // under a red "Model request failed" carrying the guard's text for the agent.
  describe('a turn the repetition guard stopped', () => {
    const AGENT_TEXT =
      "Biorouter stopped this tool call: 'decisions__decide' has now been called with " +
      'identical arguments 5 times without a changed result. The user did NOT decline it; ' +
      'this is an automatic repetition guard.';
    const NOTICE = 'Biorouter stopped the agent repeating the same step (decide, 5 times).';
    const loop = (message: string) =>
      error({ message, code: 'tool_loop', scope: 'inference', retryable: false });

    it('is a plain notice, from the sentence the daemon sends or the agent text it used to', () => {
      for (const message of [NOTICE, AGENT_TEXT]) {
        expect(presentChatTurnError(loop(message))).toEqual({
          title: 'Stopped a repeated step',
          message: NOTICE,
        });
      }
      expect(presentChatTurnError(loop('')).message).toBe(
        'Biorouter stopped the agent repeating the same step.'
      );
    });

    it('renders as one quiet status line: no alert, no failure title, no agent text', () => {
      render(<ChatTurnError error={loop(AGENT_TEXT)} onRetry={vi.fn()} />);

      expect(screen.queryByRole('alert')).toBeNull();
      const line = screen.getByRole('status');
      expect(line).toHaveTextContent(NOTICE);
      for (const raw of ['Model request failed', 'did NOT decline', 'decisions__decide']) {
        expect(line).not.toHaveTextContent(raw);
      }
      expect(screen.getByTestId('chat-turn-loop-stop')).toBeInTheDocument();
      expect(screen.queryByTestId('chat-turn-error-retry')).toBeNull();
    });
  });

  it('renders a Retry action for a retryable error and invokes onRetry once', () => {
    const onRetry = vi.fn();
    render(
      <ChatTurnError
        error={error({ code: 'submit_error', scope: 'transport', retryable: true })}
        onRetry={onRetry}
      />
    );

    const retry = screen.getByTestId('chat-turn-error-retry');
    expect(retry).toHaveAccessibleName(transcriptCopy.turn.retry);
    fireEvent.click(retry);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('is a transcript row: a warning glyph, a title and a muted message, no toast surface', () => {
    const { container } = render(
      <ChatTurnError
        error={error({ message: 'boom', scope: 'internal', retryable: true })}
        onRetry={vi.fn()}
      />
    );
    const alert = screen.getByRole('alert');
    expect(alert).toHaveAttribute('data-testid', 'chat-turn-error');
    expect(alert.querySelector('svg.text-text-danger')).not.toBeNull();
    expect(screen.getByText('Model turn ended unexpectedly')).toHaveClass('text-label');
    expect(screen.getByText('boom')).toHaveClass('text-secondary', 'text-text-muted');
    // The one secondary button, not a hand-rolled 13px link.
    expect(screen.getByTestId('chat-turn-error-retry').className).not.toMatch(/text-\[13px\]/);
    expect(container.querySelector('[data-testid="notification-surface"]')).toBeNull();
  });

  it('omits the Retry action when the error is not retryable', () => {
    render(<ChatTurnError error={error({ retryable: false })} onRetry={vi.fn()} />);
    expect(screen.queryByTestId('chat-turn-error-retry')).toBeNull();
  });

  it('omits the Retry action when no handler is provided', () => {
    render(<ChatTurnError error={error({ retryable: true })} />);
    expect(screen.queryByTestId('chat-turn-error-retry')).toBeNull();
  });

  it('uses connection-specific recovery copy without dropping technical details', () => {
    const presentation = presentChatTurnError(
      error({
        message: 'Failed to fetch',
        scope: 'transport',
        technicalDetails: 'Submit error: Failed to fetch',
      })
    );

    expect(presentation).toMatchObject({
      title: 'Model connection failed',
      message: expect.stringContaining('Check your connection and provider settings'),
      details: 'Submit error: Failed to fetch',
    });
  });

  /**
   * M2 — the daemon synthesizes `stream_ended_without_terminal` for any turn
   * whose writers produced no ending, INCLUDING one the user stopped. Read as
   * an ordinary internal failure it says "Model turn ended unexpectedly", which
   * blames the model for an ending the user asked for. The store re-codes the
   * two stop-shaped endings; the presentation has to name them.
   */
  it('names a user-requested ending instead of blaming the model', () => {
    const presentation = presentChatTurnError(
      error({
        message: 'You stopped this turn, so it ended without a result.',
        code: 'turn_stopped_by_user',
        scope: 'internal',
        retryable: false,
        technicalDetails: 'The stream for this turn ended without a result. Please retry.',
      })
    );

    expect(presentation.title).toBe('Turn stopped');
    expect(presentation.title).not.toBe('Model turn ended unexpectedly');
    expect(presentation.message).toContain('You stopped this turn');
  });

  it('names a stop the backend never confirmed', () => {
    const presentation = presentChatTurnError(
      error({
        message:
          'Biorouter could not stop this turn. It may still be running on the backend. HTTP 504',
        code: 'stop_not_confirmed',
        scope: 'internal',
        retryable: false,
      })
    );

    expect(presentation.title).toBe('Stop not confirmed');
    expect(presentation.message).toContain('may still be running');
  });

  it('still blames nothing but the model for an ordinary internal failure', () => {
    expect(
      presentChatTurnError(
        error({
          message: 'The stream for this turn ended without a result. Please retry.',
          code: 'stream_ended_without_terminal',
          scope: 'internal',
          retryable: true,
        })
      ).title
    ).toBe('Model turn ended unexpectedly');
  });

  /**
   * Q2-08 (live QA round 2): a chat with Crew access whose connection was down failed as "Model
   * request failed · Crew connection is disconnected; authenticate and connect in Crew" — the model
   * blamed for Crew's outage. The daemon's words are `crates/biorouter/src/crew/mod.rs`'s.
   */
  it('says that a message refused by a busy chat was not sent, and leaves the model out', () => {
    const presentation = presentChatTurnError(
      error({
        message: 'This conversation was busy, so nothing was sent.',
        code: 'chat_is_busy',
        scope: 'session',
      })
    );
    expect(presentation).toEqual({
      title: 'Message not sent',
      message: 'This conversation was busy, so nothing was sent.',
      details: undefined,
    });
    expect(presentChatTurnError(error({ code: 'agent_load_failed', scope: 'session' })).title).toBe(
      'Model could not be prepared'
    );
  });

  it('names a Crew connection that is down instead of blaming the model', () => {
    const daemon = 'Crew connection is disconnected; authenticate and connect in Crew';
    for (const failure of [
      error({ message: daemon, code: 'provider_failure', scope: 'provider' }),
      error({ message: `Stream error: ${daemon}`, code: 'stream_error', scope: 'internal' }),
      error({ message: 'Tool call failed', technicalDetails: `crew: ${daemon}` }),
      error({ message: daemon, providerKind: 'server' }),
    ]) {
      const presentation = presentChatTurnError(failure);
      expect(presentation.title).toBe('Crew is offline');
      expect(presentation.message).toBe(
        "This chat's Crew connection is offline. Open Crew and connect, then retry."
      );
      expect(presentation.title).not.toMatch(/Model/);
    }

    render(<ChatTurnError error={error({ message: daemon })} />);
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('Crew is offline');
    expect(alert).not.toHaveTextContent('Model request failed');
  });

  it('does not take any other Crew failure for a disconnected connection', () => {
    expect(
      presentChatTurnError(error({ message: 'Crew run was revoked; request a fresh human grant' }))
        .title
    ).toBe('Model request failed');
  });

  /**
   * Final acceptance D-1: a chat whose grant a workspace policy change ended showed "Model request
   * failed" with the workspace's JSON envelope. The daemon now says a sentence; an older daemon's
   * envelope is read as the same sentence. Never the model's title, never the JSON, no Retry.
   */
  describe('a turn refused for its Crew access (D-1)', () => {
    const ENVELOPE =
      'Crew broker refused request: {"code":"grant_expired","message":"grant_expired: run revoked, expired or policy changed"}';
    const SETTINGS =
      'Crew settings changed since access was granted. Grant access again from Crew.';

    it.each([
      ['the workspace’s envelope (a daemon from before D-1)', ENVELOPE],
      ['the daemon’s sentence', SETTINGS],
    ])('reads %s as the settings sentence', (_what, message) => {
      const refused = error({
        message,
        technicalDetails: ENVELOPE,
        code: 'inference_start_failed',
        scope: 'inference',
      });
      expect(presentChatTurnError(refused)).toEqual({
        title: 'Crew access ended',
        message: SETTINGS,
      });
      render(<ChatTurnError error={{ ...refused, retryable: true }} onRetry={vi.fn()} />);
      const alert = screen.getByRole('alert');
      expect(alert).toHaveTextContent('Crew access ended');
      expect(alert).toHaveTextContent(SETTINGS);
      expect(alert).not.toHaveTextContent('Model request failed');
      expect(alert).not.toHaveTextContent(/grant_expired|\{|"code"/);
      expect(screen.queryByRole('button', { name: transcriptCopy.turn.details })).toBeNull();
      // Retrying would be refused the same way: the chat's Crew bar is the way on.
      expect(screen.queryByTestId('chat-turn-error-retry')).toBeNull();
    });

    it('names a revoke as removed access, in the daemon’s words', () => {
      const message =
        "This chat's Crew access was removed. Start a new chat, or grant access again from Crew.";
      expect(presentChatTurnError(error({ message, scope: 'inference' }))).toEqual({
        title: 'Crew access removed',
        message,
      });
    });

    it('names a grant that ran out as ended', () => {
      const message =
        "This chat's Crew access has ended. Grant access again from Crew to continue.";
      expect(presentChatTurnError(error({ message, scope: 'inference' }))).toEqual({
        title: 'Crew access ended',
        message,
      });
    });

    it('leaves every other broker refusal to the ordinary presentation', () => {
      const other =
        'Crew broker refused request: {"code":"forbidden","message":"forbidden: channel unavailable"}';
      expect(presentChatTurnError(error({ message: other })).title).toBe('Model request failed');
    });
  });

  it('does not duplicate a backend error message that is already in the transcript', () => {
    const turnError = error({ message: 'Authentication failed. Status: 401 Unauthorized' });
    const messages = [
      {
        role: 'assistant',
        content: [
          {
            type: 'text',
            text: 'Ran into this error: Authentication failed. Status: 401 Unauthorized.',
          },
        ],
        metadata: { userVisible: true, agentVisible: true },
      },
    ] as Message[];

    expect(hasVisibleTurnErrorMessage(turnError, messages)).toBe(true);
    expect(hasVisibleTurnErrorMessage(error({ message: 'Failed to fetch' }), messages)).toBe(false);
  });

  // Live QA, 2026-11-11: a decision monitor's marker landed after the stored
  // notice, and reading only the last row drew the one failure twice.
  describe('the notice of the failed turn', () => {
    const FAILURE =
      'Server error: Provider content filter failed (content_filter_error). Retry the request or contact your provider administrator.';
    const row = (
      id: string,
      role: 'user' | 'assistant',
      text: string,
      userVisible = true
    ): Message =>
      ({
        id,
        role,
        created: 1,
        content: [{ type: 'text', text }],
        metadata: { userVisible, agentVisible: true },
      }) as Message;
    const notice = row('notice', 'assistant', `Ran into this error: ${FAILURE}\n\nPlease retry.`);

    it('is found when rows landed after it in the same turn', () => {
      const messages = [
        row('prompt', 'user', 'list the claims'),
        notice,
        row('marker', 'assistant', 'Monitor checked 3 times, quiet'),
        row('hint', 'user', 'model-only retry note', false),
      ];
      expect(turnErrorNoticeMessage(error({ message: FAILURE }), messages)).toBe(notice);
      expect(hasVisibleTurnErrorMessage(error({ message: FAILURE }), messages)).toBe(true);
    });

    it('is not taken from an earlier turn', () => {
      const messages = [
        row('old-prompt', 'user', 'first try'),
        notice,
        row('prompt', 'user', 'second try'),
        row('answer', 'assistant', 'Working on it.'),
      ];
      expect(turnErrorNoticeMessage(error({ message: FAILURE }), messages)).toBeNull();
    });
  });

  // Vision V2-07: the daemon's stored notice ("Ran into this error: …", from
  // `stop_notice` in agents/mistakes.rs) is the same failure the live row draws,
  // so it is presented the same way, with the raw response under Details.
  describe('the stored turn-ending notice', () => {
    const AUTH_ADVICE =
      'Retrying will not help until the key or sign-in is fixed. Once it is, send your message again: this chat reads the new credentials with its next message.';

    it('names an authentication failure and keeps the raw response under Details', () => {
      const raw =
        'Authentication error: Authentication failed. Status: 401 Unauthorized. Response: {"error":"Invalid client id or secret"}.';
      expect(presentStoredTurnError(`Ran into this error: ${raw}\n\n${AUTH_ADVICE}`)).toEqual({
        title: 'Model authentication failed',
        message: `Authentication failed. Status: 401 Unauthorized. ${AUTH_ADVICE}`,
        details: raw,
      });
    });

    it('keeps a bare status with its kind, and needs no Details when nothing was hidden', () => {
      expect(
        presentStoredTurnError(
          'Ran into this error: Server error: 502.\n\nPlease retry if you think this is a transient or recoverable error. Biorouter already retried it 2 times.'
        )
      ).toEqual({
        title: 'Model provider unavailable',
        message:
          'Server error: 502. Please retry if you think this is a transient or recoverable error. Biorouter already retried it 2 times.',
        details: undefined,
      });
    });

    it('keeps an actionable vendor sentence in view', () => {
      const presentation = presentStoredTurnError(
        "Ran into this error: Request failed: The 'gpt-6-astra' model requires a newer version of Codex.\n\nRetrying will not help: this one returns the same way until its cause changes."
      );
      expect(presentation?.title).toBe('Model request failed');
      expect(presentation?.message).toBe(
        "The 'gpt-6-astra' model requires a newer version of Codex. Retrying will not help: this one returns the same way until its cause changes."
      );
    });

    it('names a failed compaction as such', () => {
      expect(
        presentStoredTurnError(
          'Ran into this error trying to compact: Context length exceeded: too long.\n\nPlease try again or create a new chat'
        )
      ).toEqual({
        title: 'Could not compact this chat',
        message: 'Too long. Please try again or create a new chat.',
        details: undefined,
      });
    });

    it('leaves every other answer to markdown', () => {
      expect(presentStoredTurnError('Here is the answer.')).toBeNull();
      expect(presentStoredTurnError('I ran into this error: nothing.')).toBeNull();
      expect(presentStoredTurnError('Ran into this error: \n\nadvice')).toBeNull();
    });
  });
});
