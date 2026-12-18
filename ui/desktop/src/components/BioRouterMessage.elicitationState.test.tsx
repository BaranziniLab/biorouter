import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import BioRouterMessage from './BioRouterMessage';
import type { Message } from '../api';
import { createElicitationResponseMessage } from '../types/message';
import { testAskPane } from '../test/askPane';
import { TURN_STOPPED_NOTICE } from './conversation/turnStoppedNotice';

vi.mock('./MarkdownContent', () => ({ default: () => null }));

let chat = testAskPane();

function request(id = 'elicitation-1'): Message {
  return {
    id: `message-${id}`,
    role: 'assistant',
    created: 1,
    metadata: { userVisible: true, agentVisible: false },
    content: [
      {
        type: 'actionRequired',
        data: {
          actionType: 'elicitation',
          id,
          message: 'Which synthetic cohort?',
          requested_schema: {
            type: 'object',
            properties: { cohort: { type: 'string', title: 'Cohort' } },
            required: ['cohort'],
          },
        },
      },
    ],
  };
}

function stopped(): Message {
  return {
    id: 'stop-message',
    role: 'assistant',
    created: 3,
    metadata: { userVisible: true, agentVisible: true },
    content: [{ type: 'text', text: TURN_STOPPED_NOTICE }],
  };
}

function newTurn(): Message {
  return {
    id: 'next-user-message',
    role: 'user',
    created: 4,
    metadata: { userVisible: true, agentVisible: true },
    content: [{ type: 'text', text: 'Ask another question.' }],
  };
}

/** The asking message as the chat draws it. While the turn runs, its call waits for the answer. */
const draw = (message: Message, messages: Message[], running = true) =>
  chat.inChat(
    <BioRouterMessage
      sessionId="elicitation-state-fixture"
      message={message}
      messages={messages}
      toolCallNotifications={new Map()}
      liveChat
      turnActive={running}
      onA2UIPrompt={running ? undefined : vi.fn()}
      onRunInTerminal={null}
      onOpenArtifact={vi.fn()}
    />
  );
const controls = () => [
  ...screen.queryAllByRole('button', { name: /^(Send|Skip)$/ }),
  ...screen.queryAllByRole('textbox'),
];

beforeEach(() => {
  chat = testAskPane();
});

describe('a waiting question, read from the stored transcript', () => {
  it('stays closed after an answer, through a reload, without repeating what was answered', () => {
    const message = request();
    const answer = createElicitationResponseMessage('elicitation-1', {
      cohort: 'synthetic stored answer',
    });
    render(draw(message, [message, answer]));
    expect(screen.getByText('Which synthetic cohort?')).toBeVisible();
    expect(controls()).toEqual([]);
    expect(screen.queryByText('synthetic stored answer')).toBeNull();
  });

  it('closes in front of the person when its answer is stored, from here or another window', () => {
    const message = request();
    const view = render(draw(message, [message]));
    expect(controls()).toHaveLength(3);
    const answer = createElicitationResponseMessage('elicitation-1', { cohort: 'synthetic' });
    view.rerender(draw(message, [message, answer]));
    expect(controls()).toEqual([]);
  });

  it('closes at Stop, before a late answer can be sent', () => {
    const message = request();
    const view = render(draw(message, [message]));
    fireEvent.change(screen.getByRole('textbox', { name: 'Cohort' }), {
      target: { value: 'synthetic late answer' },
    });
    view.rerender(draw(message, [message, stopped()]));
    expect(controls()).toEqual([]);
    expect(chat.parts.answerWaiting).not.toHaveBeenCalled();
  });

  it('says Skipped once the agent went on without an answer', () => {
    const message = request();
    const passed = {
      ...createElicitationResponseMessage('elicitation-1', {}),
      content: [
        {
          type: 'actionRequired',
          data: { actionType: 'elicitationResponse', id: 'elicitation-1', user_data: null },
        },
      ],
    } as Message;
    const on = { ...stopped(), id: 'on', content: [{ type: 'text', text: 'I took both.' }] };
    render(draw(message, [message, passed, on as Message]));
    expect(screen.getByText('Skipped')).toBeVisible();
    expect(controls()).toEqual([]);
  });

  it('is not closed by the answer to another question, nor by an earlier turn’s Stop', () => {
    const old = request('old-elicitation');
    const message = request('fresh-elicitation');
    const oldAnswer = createElicitationResponseMessage('old-elicitation', { cohort: 'synthetic' });
    render(draw(message, [old, oldAnswer, stopped(), newTurn(), message]));
    expect(screen.getByRole('button', { name: 'Skip' })).toBeEnabled();
    expect(screen.queryByText('Skipped')).toBeNull();
  });

  it('closes when the turn ended or the person wrote on: no call is left to answer', () => {
    const message = request();
    const view = render(draw(message, [message], false));
    expect(controls()).toEqual([]);
    view.rerender(draw(message, [message, newTurn()]));
    expect(controls()).toEqual([]);
  });

  it('is only read where its chat has no pane', () => {
    const message = request();
    render(
      <BioRouterMessage
        sessionId="elicitation-state-fixture"
        message={message}
        messages={[message]}
        toolCallNotifications={new Map()}
        onRunInTerminal={null}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(controls()).toEqual([]);
  });
});
