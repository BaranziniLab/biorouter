/**
 * The one way a waiting question is answered or passed from the chat
 * (`ChatStreamController.answerWaitingQuestion`): what the daemon is told, and which refusal means
 * that the agent had gone on.
 */
import { beforeEach, expect, it, vi } from 'vitest';
import { respondToElicitation, resumeAgent, type Session } from '../api';
import { ChatStreamRegistry } from './chatStreamStore';

vi.mock('../api', () => ({
  cancelTurn: vi.fn(),
  getSession: vi.fn(async () => ({ data: null })),
  listSessions: vi.fn(async () => ({ data: { sessions: [] } })),
  observeSessionEvents: vi.fn(),
  reply: vi.fn(),
  respondToElicitation: vi.fn(),
  resumeAgent: vi.fn(),
  updateFromSession: vi.fn(async () => ({ data: {} })),
}));

const respond = vi.mocked(respondToElicitation);
let chats = 0;
let chat = '';
const controller = () => new ChatStreamRegistry().getController(chat);

beforeEach(() => {
  chat = `waiting-${++chats}`;
  respond.mockReset();
  vi.mocked(resumeAgent).mockResolvedValue({
    data: { session: { id: chat, conversation: [], extension_data: {} } as unknown as Session },
  } as never);
  Object.assign(window, { electron: { showNotification: vi.fn(), logInfo: vi.fn() } });
});

it('sends the values, and passes a question as today when there are none', async () => {
  respond.mockResolvedValue({ data: { status: 'delivered' } } as never);
  const answers = controller();

  await expect(answers.answerWaitingQuestion('q1', { arm: 'Stage II' })).resolves.toBe('taken');
  await expect(answers.answerWaitingQuestion('q1', null)).resolves.toBe('taken');

  expect(respond.mock.calls.map(([options]) => options.body)).toEqual([
    { session_id: chat, id: 'q1', data: { arm: 'Stage II' } },
    { session_id: chat, id: 'q1', cancelled: true },
  ]);
});

it('says the agent went on when the wait had ended, and throws when it cannot tell', async () => {
  const answers = controller();
  for (const status of ['unknown', 'recorded_not_delivered']) {
    respond.mockRejectedValueOnce({ status, error: 'gone' });
    await expect(answers.answerWaitingQuestion('q1', { arm: 'x' })).resolves.toBe('gone');
  }
  for (const failure of [new TypeError('Failed to fetch'), { status: 'persistence_failed' }]) {
    respond.mockRejectedValueOnce(failure);
    await expect(answers.answerWaitingQuestion('q1', { arm: 'x' })).rejects.toBe(failure);
  }
});
