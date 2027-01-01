/**
 * ADVERSARIAL probes against the live-turn-stream renderer half.
 *
 * Each test here is written to FAIL against the current implementation and to
 * describe, in its assertion, the user-visible symptom it proves.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatStreamRegistry } from './chatStreamStore';
import type { Message, MessageEvent, Session, TokenState } from '../api';
import { reply, resumeAgent } from '../api';

vi.mock('../api', async () => {
  return {
    cancelTurn: vi.fn(async () => ({ data: { cancelled: true } })),
    editMessage: vi.fn(),
    getSession: vi.fn(async () => ({ data: null })),
    interrupt: vi.fn(),
    listSessions: vi.fn(async () => ({ data: { sessions: [] } })),
    observeSessionEvents: vi.fn(),
    reply: vi.fn(),
    resumeAgent: vi.fn(),
    updateFromSession: vi.fn(async () => ({ data: {} })),
    updateSessionUserWorkflowValues: vi.fn(async () => ({ data: {} })),
  };
});

const TURN = 'turn-under-test';
let sessionSeq = 0;
let SID = 's0';

const tokenState: TokenState = {
  accumulatedInputTokens: 0,
  accumulatedOutputTokens: 0,
  accumulatedTotalTokens: 0,
  inputTokens: 0,
  outputTokens: 0,
  totalTokens: 0,
};

function session(id: string, conversation: Message[] = []): Session {
  return {
    id,
    name: `Session ${id}`,
    working_dir: '/tmp',
    conversation,
    message_count: conversation.length,
    total_tokens: 0,
    created_at: '',
    updated_at: '',
    extension_data: {},
    user_set_name: false,
  } as Session;
}

function userMessage(id: string, text: string): Message {
  return {
    id,
    role: 'user',
    created: 1,
    content: [{ type: 'text', text }],
    metadata: { userVisible: true, agentVisible: true },
  };
}

function assistantMessage(id: string, text: string): Message {
  return {
    id,
    role: 'assistant',
    created: 1,
    content: [{ type: 'text', text }],
    metadata: { userVisible: true, agentVisible: true },
  };
}

type WireFrame = MessageEvent & { seq?: number; turn_id?: string; replay?: true };

function envelope(event: MessageEvent, seq: number, turnId: string, replay?: true): WireFrame {
  return { ...event, seq, turn_id: turnId, ...(replay ? { replay } : {}) } as unknown as WireFrame;
}
const replayed = (seq: number, e: MessageEvent) => envelope(e, seq, TURN, true);
const live = (seq: number, e: MessageEvent) => envelope(e, seq, TURN);

function messageFrame(id: string, text: string): MessageEvent {
  return {
    type: 'Message',
    message: assistantMessage(id, text),
    token_state: tokenState,
  } as MessageEvent;
}
const finishFrame = { type: 'Finish', reason: 'stop', token_state: tokenState } as MessageEvent;

/** Yield each frame after its own delay, so frames land in separate macrotasks. */
function servingPaced(frames: { frame: WireFrame; delayMs: number }[]) {
  vi.mocked(reply).mockResolvedValue({
    stream: (async function* () {
      for (const { frame, delayMs } of frames) {
        await new Promise((resolve) => setTimeout(resolve, delayMs));
        yield frame as MessageEvent;
      }
    })(),
  } as never);
}

beforeEach(() => {
  SID = `adv-s${++sessionSeq}`;
  vi.mocked(resumeAgent).mockReset();
  vi.mocked(reply).mockReset();
  Object.assign(window, { electron: { showNotification: vi.fn(), logInfo: vi.fn() } });
});

afterEach(() => {
  vi.useRealTimers();
});

describe('the live tail after a replay hold', () => {
  /**
   * DEFECT: `flushNotify()` returns EARLY when `notifySuspendDepth > 0` without
   * clearing `notifyScheduled`. A replay hold that outlives the rAF **and** the
   * `NOTIFY_FALLBACK_MS` timeout armed before it therefore consumes both arms of
   * the race and leaves `notifyScheduled === true` forever. From then on every
   * `scheduleNotify()` early-returns, so React is never told about anything
   * again: the snapshot keeps advancing, the screen does not.
   *
   * The user-visible symptom: re-attach to a running turn, watch the backlog
   * paint, then watch the transcript FREEZE for the rest of the turn. Everything
   * appears at once when `Finish` arrives (`finishCurrentStream` calls
   * `flushNotify` with the hold released, which unlatches it).
   */
  it('keeps notifying React after the backlog commits', async () => {
    const registry = new ChatStreamRegistry();
    vi.mocked(resumeAgent).mockResolvedValue({
      data: { session: session(SID, [userMessage('u1', 'go')]) },
    } as never);

    // 60 ms is longer than one rAF (~16 ms) AND longer than NOTIFY_FALLBACK_MS
    // (32 ms), so the hold opened by the replay frame swallows both arms of the
    // notification race that `attachToTurn` armed just before it.
    servingPaced([
      { frame: replayed(0, messageFrame('a1', 'backlog')), delayMs: 0 },
      { frame: live(1, messageFrame('a2', ' one')), delayMs: 60 },
      { frame: live(2, messageFrame('a2', ' two')), delayMs: 60 },
      { frame: live(3, messageFrame('a2', ' three')), delayMs: 60 },
      { frame: live(4, finishFrame), delayMs: 60 },
    ]);

    const controller = registry.getController(SID);
    await controller.loadSession();

    let notifications = 0;
    const unsubscribe = controller.subscribe(() => {
      notifications += 1;
    });

    // Count only what happens AFTER the hold has released — i.e. while the live
    // tail is streaming. Sample midway through the turn, not at its end.
    let duringLiveTail = 0;
    const sample = setTimeout(() => {
      notifications = 0;
    }, 100);
    const measure = setTimeout(() => {
      duringLiveTail = notifications;
    }, 230);

    await controller.attachToTurn(TURN);
    clearTimeout(sample);
    clearTimeout(measure);
    unsubscribe();

    expect(
      duringLiveTail,
      'the live tail after a replay hold must still reach React; 0 means the transcript is frozen until the turn ends'
    ).toBeGreaterThan(0);
  });

  /**
   * CONTROL for the test above: the identical stream with NO replay frame — so
   * no hold is ever opened — does notify during the live tail. Proves the
   * freeze is caused by the replay hold and not by the pacing of the harness.
   */
  it('control: an all-live stream notifies during its tail', async () => {
    const registry = new ChatStreamRegistry();
    vi.mocked(resumeAgent).mockResolvedValue({
      data: { session: session(SID, [userMessage('u1', 'go')]) },
    } as never);
    servingPaced([
      { frame: live(0, messageFrame('a1', 'backlog')), delayMs: 0 },
      { frame: live(1, messageFrame('a2', ' one')), delayMs: 60 },
      { frame: live(2, messageFrame('a2', ' two')), delayMs: 60 },
      { frame: live(3, messageFrame('a2', ' three')), delayMs: 60 },
      { frame: live(4, finishFrame), delayMs: 60 },
    ]);

    const controller = registry.getController(SID);
    await controller.loadSession();
    let notifications = 0;
    const unsubscribe = controller.subscribe(() => {
      notifications += 1;
    });
    let duringLiveTail = 0;
    const sample = setTimeout(() => {
      notifications = 0;
    }, 100);
    const measure = setTimeout(() => {
      duringLiveTail = notifications;
    }, 230);
    await controller.attachToTurn(TURN);
    clearTimeout(sample);
    clearTimeout(measure);
    unsubscribe();
    expect(duringLiveTail).toBeGreaterThan(0);
  });
});

/**
 * A command the daemon answers without the model (`/effort`, a refused `/multiplex`) sends the
 * person's stored message back under the id the page already shows. Read as a delta, it doubled
 * the words in the bubble until a reload.
 */
it('shows a sent command once when its stored copy comes back', async () => {
  const registry = new ChatStreamRegistry();
  const sent = userMessage('u1', '/effort');
  vi.mocked(resumeAgent).mockResolvedValue({ data: { session: session(SID, [sent]) } } as never);
  const echo = { type: 'Message', message: { ...sent, created: 2 }, token_state: tokenState };
  servingPaced([
    { frame: live(0, echo as MessageEvent), delayMs: 0 },
    { frame: live(1, messageFrame('a1', 'Effort is normal.')), delayMs: 0 },
    { frame: live(2, finishFrame), delayMs: 0 },
  ]);

  const controller = registry.getController(SID);
  await controller.loadSession();
  await controller.attachToTurn(TURN);

  expect(
    controller
      .getSnapshot()
      .messages.map(({ id, content }) => [id, (content[0] as { text: string }).text])
  ).toEqual([
    ['u1', '/effort'],
    ['a1', 'Effort is normal.'],
  ]);
});

describe('rejoining a MULTI-ROUND turn after a reload', () => {
  /**
   * DEFECT: the completed-turn path exists because "the client has already read
   * the turn back from the session store, so replaying it would re-render the
   * whole turn as duplicates" (`.stream-contract-wire.md`, outcome 3). The very
   * same overlap exists for a RUNNING turn and nothing handles it.
   *
   * `agent.rs` persists each agent-loop ITERATION's rows as it goes
   * (`add_message` per iteration, then `MessagesPersisted`). So a window that
   * reloads during round 2 of a tool-using turn reads a transcript that already
   * contains round 1 — and then attaches with `from_seq: 0` (its high-water
   * mark is -1, it has rendered nothing) and is replayed round 1's frames on
   * top of the copy it just loaded.
   *
   * `pushMessage` cannot save it: the replayed frames are DELTAS of a message
   * whose text is already complete in the transcript, so neither the
   * `startsWith` nor the `endsWith` guard matches and the delta is APPENDED.
   *
   * User-visible: the reloaded window shows the first half of the answer twice.
   */
  it('does not re-render the part of the turn the store already gave it', async () => {
    const registry = new ChatStreamRegistry();
    // What the store holds mid-turn: the prompt and the FIRST round's
    // assistant message, already persisted and already complete.
    vi.mocked(resumeAgent).mockResolvedValue({
      data: {
        session: session(SID, [
          userMessage('u1', 'go'),
          assistantMessage('a1', 'I loaded the data.'),
        ]),
        active_turn: { turn_id: TURN },
      },
    } as never);
    // What the server replays: the turn from seq 0, i.e. round 1's deltas again.
    vi.mocked(reply).mockResolvedValue({
      stream: (async function* () {
        yield replayed(0, messageFrame('a1', 'I loaded ')) as MessageEvent;
        yield replayed(1, messageFrame('a1', 'the data.')) as MessageEvent;
        yield live(2, messageFrame('a2', 'Round two.')) as MessageEvent;
        yield live(3, finishFrame) as MessageEvent;
      })(),
    } as never);

    const controller = registry.getController(SID);
    await controller.loadSession();
    await vi.waitFor(() => expect(vi.mocked(reply).mock.calls.length).toBeGreaterThan(0));
    await vi.waitFor(() =>
      expect(
        controller
          .getSnapshot()
          .messages.flatMap((m) => m.content.flatMap((c) => (c.type === 'text' ? [c.text] : [])))
          .join('|')
      ).toContain('Round two.')
    );

    const texts = controller
      .getSnapshot()
      .messages.flatMap((m) => m.content.flatMap((c) => (c.type === 'text' ? [c.text] : [])));
    expect(texts, `transcript was: ${JSON.stringify(texts)}`).toEqual([
      'go',
      'I loaded the data.',
      'Round two.',
    ]);
  });

  /**
   * The same overlap for rows that carry structure (live check F8): a question reloaded while it
   * waits. The store holds the rejected first call, its error and the question, which it keeps the
   * moment it is asked; the replay sends all of them again, then the retried call. Each structured
   * frame used to be appended a second time, because `pushMessage` merges into the last row only:
   * a second Failed row and a second card, one of them dead ("Ready when the reply ends").
   */
  it('does not draw a stored call, its result or a stored question a second time', async () => {
    const registry = new ChatStreamRegistry();
    const call = (id: string, tool: string): Message => ({
      id: `a-${id}`,
      role: 'assistant',
      created: 1,
      content: [
        { type: 'thinking', thinking: '', signature: `sig-${id}` },
        {
          type: 'toolRequest',
          id,
          toolCall: { status: 'success', value: { name: tool, arguments: {} } },
        },
      ],
      metadata: { userVisible: true, agentVisible: true },
    });
    const result: Message = {
      id: 'r-t1',
      role: 'user',
      created: 1,
      content: [
        {
          type: 'toolResponse',
          id: 't1',
          toolResult: { status: 'error', error: 'Expected an A2UI Express literal' },
        },
      ],
      metadata: { userVisible: true, agentVisible: true },
    };
    const question: Message = {
      id: 'q1',
      role: 'assistant',
      created: 1,
      content: [
        {
          type: 'actionRequired',
          data: {
            actionType: 'elicitation',
            id: 'ask-1',
            message: 'Which sites?',
            requested_schema: { type: 'object', properties: {} },
            server: 'a2ui',
          },
        },
      ],
      metadata: { userVisible: true, agentVisible: true },
    } as Message;
    const frame = (message: Message) =>
      ({ type: 'Message', message, token_state: tokenState }) as MessageEvent;
    vi.mocked(resumeAgent).mockResolvedValue({
      data: {
        session: session(SID, [
          userMessage('u1', 'Ask me which sites'),
          call('t1', 'a2ui__present_surface'),
          result,
          question,
        ]),
        active_turn: { turn_id: TURN },
      },
    } as never);
    vi.mocked(reply).mockResolvedValue({
      stream: (async function* () {
        yield replayed(0, frame(call('t1', 'a2ui__present_surface'))) as MessageEvent;
        yield replayed(1, frame(result)) as MessageEvent;
        yield replayed(2, frame(call('t2', 'a2ui__present_surface'))) as MessageEvent;
        yield replayed(3, frame(question)) as MessageEvent;
        yield live(4, messageFrame('a-end', 'Waiting for your answer.')) as MessageEvent;
      })(),
    } as never);

    const controller = registry.getController(SID);
    await controller.loadSession();
    await vi.waitFor(() => {
      const { messages } = controller.getSnapshot();
      expect(messages[messages.length - 1]?.id).toBe('a-end');
    });
    const rows = controller
      .getSnapshot()
      .messages.map((m) => `${m.id}:${m.content.map((c) => c.type).join('+')}`);
    expect(rows, `transcript was: ${JSON.stringify(rows)}`).toEqual([
      'u1:text',
      'a-t1:thinking+toolRequest',
      'r-t1:toolResponse',
      'q1:actionRequired',
      'a-t2:thinking+toolRequest',
      'a-end:text',
    ]);
  });
});
