import { describe, expect, it } from 'vitest';
import type { Message } from '../../api';
import { inCallOrder } from './callOrder';

const seen = { userVisible: true, agentVisible: true };

const person = (id: string, text: string, created: number): Message => ({
  id,
  role: 'user',
  created,
  content: [{ type: 'text', text }],
  metadata: seen,
});
const call = (id: string, tool: string, created: number): Message => ({
  id: `a-${id}`,
  role: 'assistant',
  created,
  content: [
    {
      type: 'toolRequest',
      id,
      toolCall: { status: 'success', value: { name: tool, arguments: {} } },
    },
  ],
  metadata: seen,
});
const result = (id: string, created: number): Message => ({
  id: `r-${id}`,
  role: 'user',
  created,
  content: [
    { type: 'toolResponse', id, toolResult: { status: 'success', value: { content: [] } } },
  ],
  metadata: seen,
});
const question = (created: number, server = 'a2ui'): Message =>
  ({
    id: 'q',
    role: 'assistant',
    created,
    content: [
      {
        type: 'actionRequired',
        data: {
          actionType: 'elicitation',
          id: 'ask-1',
          message: 'Which sites?',
          requested_schema: {},
          server,
        },
      },
    ],
    metadata: seen,
  }) as Message;
const answered = (created: number): Message =>
  ({
    id: 'q-answer',
    role: 'user',
    created,
    content: [
      {
        type: 'actionRequired',
        data: { actionType: 'elicitationResponse', id: 'ask-1', user_data: { root: 'Lima' } },
      },
    ],
    metadata: { userVisible: false, agentVisible: true },
  }) as Message;
const ids = (messages: Message[]) => messages.map(({ id }) => id);

describe('a question and the call that asked it', () => {
  it('stand as they came after a reload, the answer and the rest after them', () => {
    // As the daemon keeps them: the question at once, its call when that step ended.
    const stored = [
      person('u', 'Ask me which sites', 700),
      call('t1', 'a2ui__present_surface', 705),
      result('t1', 705),
      question(715),
      answered(735),
      person('words', 'Lima', 735),
      call('t2', 'a2ui__present_surface', 715),
      result('t2', 715),
      person('next', 'Thanks', 760),
    ];
    expect(ids(inCallOrder(stored))).toEqual([
      'u',
      'a-t1',
      'r-t1',
      'a-t2',
      'q',
      'q-answer',
      'words',
      'r-t2',
      'next',
    ]);
  });

  it('stand as they came while the question waits and the turn is replayed', () => {
    const held = [
      person('u', 'Ask me', 700),
      question(715),
      call('t2', 'a2ui__present_surface', 715),
    ];
    expect(ids(inCallOrder(held))).toEqual(['u', 'a-t2', 'q']);
  });

  it('are left alone when they already came in order', () => {
    const live = [
      person('u', 'Ask me', 700),
      call('t2', 'a2ui__present_surface', 715),
      question(715),
    ];
    expect(inCallOrder(live)).toBe(live);
  });

  it('never take a later call, nor a call of another extension', () => {
    const later = [
      person('u', 'Ask me', 700),
      call('t2', 'a2ui__present_surface', 715),
      question(716),
      answered(735),
      person('words', 'Lima', 735),
      call('t3', 'a2ui__present_surface', 740),
    ];
    expect(inCallOrder(later)).toBe(later);
    const elsewhere = [
      person('u', 'Ask me', 700),
      question(715),
      call('t4', 'github__issues', 715),
    ];
    expect(inCallOrder(elsewhere)).toBe(elsewhere);
  });
});
