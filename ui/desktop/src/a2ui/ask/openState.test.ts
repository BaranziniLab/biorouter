import { describe, expect, it } from 'vitest';
import type { Message } from '../../api';
import {
  TURN_ENDED_NOTICE,
  TURN_STOPPED_NOTICE,
} from '../../components/conversation/turnStoppedNotice';
import { askState, continueFits, wasSkipped } from './openState';

let next = 0;
const row = (
  role: 'user' | 'assistant',
  content: unknown[],
  metadata = { userVisible: true, agentVisible: true }
) => ({ id: `m${++next}`, created: next, role, content, metadata }) as unknown as Message;
const says = (text: string) => row('assistant', [{ type: 'text', text }]);
const person = (text: string) => row('user', [{ type: 'text', text }]);
const call = (id: string) =>
  row('assistant', [{ type: 'toolRequest', id, toolCall: { status: 'success', value: {} } }]);
const result = (id: string) =>
  row('user', [{ type: 'toolResponse', id, toolResult: { status: 'success', value: {} } }]);
const asks = (id: string) =>
  row('assistant', [
    {
      type: 'actionRequired',
      data: { actionType: 'elicitation', id, message: 'Which?', requested_schema: {} },
    },
  ]);
const answers = (id: string, user_data: unknown) =>
  row(
    'user',
    [{ type: 'actionRequired', data: { actionType: 'elicitationResponse', id, user_data } }],
    {
      userVisible: false,
      agentVisible: true,
    }
  );
const notice = (msg: string) =>
  row('assistant', [{ type: 'systemNotification', notificationType: 'inlineMessage', msg }]);

const at = (messages: Message[], asked: Message, live = true, running = false) =>
  askState(messages, messages.indexOf(asked), live, running);

describe('a question the turn ended with', () => {
  const question = says('<a2ui>Which?</a2ui>');
  const chat = [person('Compare them'), question];

  it('can be answered, also after a reload or in a second window', () => {
    expect(at(chat, question)).toBe('open');
    // A tool's result is stored as a user row and is not the person's word.
    expect(at([...chat, call('t'), result('t')], question)).toBe('open');
  });

  it('is closed in History, in a shared chat and in a subagent', () => {
    expect(at(chat, question, false)).toBe('closed');
    expect(askState(chat, 9, true, false)).toBe('closed');
  });

  it('can be filled in while the reply is still written', () => {
    expect(at(chat, question, true, true)).toBe('soon');
  });

  it('is closed by anything the person said after it, a steer in the turn included', () => {
    expect(at([...chat, person('Stage III')], question)).toBe('closed');
    expect(at([...chat, person('Only stage III'), says('Right.')], question, true, true)).toBe(
      'closed'
    );
  });

  it('is closed when the turn was stopped', () => {
    expect(at([...chat, says(TURN_STOPPED_NOTICE)], question)).toBe('closed');
    expect(at([...chat, notice(TURN_ENDED_NOTICE)], question)).toBe('closed');
  });

  it('is open again after a rewind, and once in each copy of a diverged chat', () => {
    const answered = [...chat, person('Stage III'), says('Here.')];
    expect(at(answered, question)).toBe('closed');
    expect(at(answered.slice(0, 2), question)).toBe('open');
    const copy = structuredClone(chat);
    expect(at(copy, copy[1])).toBe('open');
    expect(at([...copy, person('Stage II')], copy[1])).toBe('closed');
  });
});

describe('a question the agent waits for', () => {
  const turn = () => {
    const question = asks('e');
    return { question, chat: [person('Go'), call('t'), question] };
  };

  it('waits while its call has no result', () => {
    const { question, chat } = turn();
    expect(at(chat, question, true, true)).toBe('waiting');
    expect(at([...chat, result('t')], question, true, true)).toBe('soon');
    expect(at([...chat, result('t'), says('I went on.')], question)).toBe('open');
  });

  it('waits for a bridged call, which has no row, until the agent goes on', () => {
    const question = asks('e');
    const chat = [person('Go'), question];
    expect(at(chat, question, true, true)).toBe('waiting');
    expect(at([...chat, says('I went on.')], question, true, true)).toBe('soon');
  });

  it('is not still waiting after the daemon was started again', () => {
    const { question, chat } = turn();
    expect(at(chat, question, true, false)).toBe('open');
  });

  it('is closed by its answer or its skip', () => {
    const { question, chat } = turn();
    expect(at([...chat, answers('e', { a: 'Puno' })], question, true, true)).toBe('closed');
    expect(at([...chat, answers('e', null)], question, true, true)).toBe('closed');
    expect(at([...chat, answers('other', null)], question, true, true)).toBe('waiting');
  });

  it('says Skipped only once the agent went on without words from the person', () => {
    const { question, chat } = turn();
    const index = chat.indexOf(question);
    expect(wasSkipped(chat, index)).toBe(false);
    const skipped = [...chat, answers('e', null), result('t')];
    expect(wasSkipped(skipped, index)).toBe(false);
    expect(wasSkipped([...skipped, says('I used Puno.')], index)).toBe(true);
    expect(wasSkipped([...skipped, person('Lima'), says('Lima.')], index)).toBe(false);
    expect(wasSkipped([...skipped, says(TURN_STOPPED_NOTICE)], index)).toBe(false);
    expect(wasSkipped([...chat, answers('e', { a: 'Puno' }), says('Puno.')], index)).toBe(false);
  });
});

describe('Continue', () => {
  it('fits a turn that was stopped or that ended with no words', () => {
    expect(continueFits([person('Go'), says('One'), says(TURN_STOPPED_NOTICE)])).toBe(true);
    expect(continueFits([person('Go'), says('First.'), call('t'), result('t')])).toBe(true);
    expect(continueFits([person('Go'), call('t')])).toBe(true);
  });

  it('does not fit an answer, a message of the person or an empty chat', () => {
    expect(continueFits([person('Go'), call('t'), result('t'), says('Done.')])).toBe(false);
    expect(continueFits([person('Go')])).toBe(false);
    expect(continueFits([])).toBe(false);
  });

  it('does not fit a failed turn, which has its own Retry', () => {
    const failed = says(
      'Ran into this error: Server error: 502.\n\nPlease retry if you think this is a transient or recoverable error.'
    );
    expect(continueFits([person('Go'), call('t'), result('t'), failed])).toBe(false);
  });
});
