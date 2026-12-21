/**
 * A question in an answer, from the press to the person's own message: section by section what can
 * happen to it in a live chat. The composer's own half (its checks, its queue, the answers above the
 * field) is in `components/ChatInput.ask.test.tsx`.
 */
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import BioRouterMessage from '../components/BioRouterMessage';
import { TURN_STOPPED_NOTICE } from '../components/conversation/turnStoppedNotice';
import { testAskPane } from '../test/askPane';
import { CATALOG_ID, MIME } from './protocol';

vi.mock('../api', async (original) => ({
  ...(await original<typeof import('../api')>()),
  getSession: vi.fn(async () => ({ data: { extension_data: {} } })),
}));

const row = (id: string, role: 'user' | 'assistant', ...content: unknown[]) =>
  ({
    id,
    role,
    created: 1,
    content,
    metadata: { userVisible: true, agentVisible: true },
  }) as unknown as Message;
const text = (words: string) => ({ type: 'text', text: words });
const said = (id: string, words: string) => row(id, 'user', text(words));
const ask = (question: string, options: string, id = 'asked') =>
  row(id, 'assistant', text(`<a2ui>\nroot = Question("${question}", [${options}])\n</a2ui>`));

const form = (field: Record<string, unknown>) =>
  row(
    'form',
    'assistant',
    text(`<a2ui>\nroot = Form("Plot settings", [${JSON.stringify(field)}])\n</a2ui>`)
  );

const START = said('start', 'Clean up the counts.');
const ASKED = ask('Delete the old counts?', '"Delete them", "Only the copies"');

let chat = testAskPane();
/** One answer of the chat as it is drawn, in a chat with these messages. */
const draw = (messages: Message[], { of = ASKED, running = false, live = true } = {}) => {
  const answer = (
    <BioRouterMessage
      key={of.id}
      sessionId="chat"
      message={of}
      messages={messages}
      toolCallNotifications={new Map()}
      liveChat={live}
      turnActive={running}
      onA2UIPrompt={live ? chat.parts.prompt : undefined}
      onRunInTerminal={null}
      onOpenArtifact={vi.fn()}
    />
  );
  return live ? chat.inChat(answer, 'closed') : answer;
};
const send = () => screen.getByRole('button', { name: 'Send' });
const choose = (name: string) => fireEvent.click(screen.getByRole('radio', { name }));
const isOpen = () => screen.queryAllByRole('radio').length > 0;

beforeEach(() => {
  chat = testAskPane();
});
afterEach(() => vi.restoreAllMocks());

describe('answering a question the turn ended with', () => {
  it('sends the words of the choice as the person’s own message, then is closed by it', async () => {
    const view = render(draw([START, ASKED]));
    expect(send()).toBeDisabled();
    choose('Only the copies');
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toEqual(['Only the copies']);
    view.rerender(draw([START, ASKED, said('answer', 'Only the copies')]));
    expect(isOpen()).toBe(false);
    expect(screen.getByText('Delete the old counts?')).toBeVisible();
    expect(screen.getByText('Delete them, Only the copies')).toBeVisible();
  });

  it('skips a prose question without handing an answer to the chat or a tool', async () => {
    const messages = [START, ASKED];
    const view = render(draw(messages));
    expect(isOpen()).toBe(true);
    const skip = screen.getByRole('button', { name: 'Skip' });
    expect(skip).toBeEnabled();
    await act(async () => void fireEvent.click(skip));

    view.rerender(draw(messages));
    expect(isOpen()).toBe(false);
    expect(screen.queryByRole('button', { name: 'Send' })).toBeNull();
    expect(screen.getByText('Delete the old counts?')).toBeVisible();
    expect(chat.parts.prompt).not.toHaveBeenCalled();
    expect(chat.parts.draft).not.toHaveBeenCalled();
    expect(chat.parts.steer).not.toHaveBeenCalled();
    expect(chat.parts.answerWaiting).not.toHaveBeenCalled();
  });

  it('shows a neutral card when reloaded after unrelated typed text', () => {
    render(draw([START, ASKED, said('typed', 'Show the audit log first.')]));
    expect(isOpen()).toBe(false);
    expect(screen.getByText('Delete them, Only the copies')).toBeVisible();
    expect(screen.queryByText(/^(Answered|Skipped)$/)).toBeNull();
    expect(chat.sent()).toEqual([]);
  });

  it('sends once for two fast presses', async () => {
    render(draw([START, ASKED]));
    choose('Only the copies');
    await act(async () => {
      fireEvent.click(send());
      fireEvent.click(send());
    });
    expect(chat.sent()).toEqual(['Only the copies']);
  });

  it('sends nothing once another window answered: the question is closed', () => {
    const view = render(draw([START, ASKED]));
    choose('Delete them');
    const pressed = send();
    view.rerender(draw([START, ASKED, said('other', 'Only the copies')]));
    fireEvent.click(pressed);
    expect(isOpen()).toBe(false);
    expect(chat.sent()).toEqual([]);
  });

  it('can be sent again after the answer was only added to a draft, a file or a queue', async () => {
    chat.composer.empty = false;
    render(draw([START, ASKED]));
    choose('Only the copies');
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toHaveLength(1);
    await waitFor(() => expect(send()).toBeEnabled());
    chat.composer.empty = true;
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toHaveLength(2);
    expect(send()).toBeDisabled();
  });

  it('can be filled in while the reply is written, and sent when it ends', async () => {
    const view = render(draw([START, ASKED], { running: true }));
    choose('Only the copies');
    expect(screen.getByText('Ready when the reply ends')).toBeVisible();
    fireEvent.click(send());
    fireEvent.keyDown(screen.getByRole('radio', { name: 'Only the copies' }), {
      key: 'Enter',
      metaKey: true,
    });
    expect(chat.sent()).toEqual([]);
    view.rerender(draw([START, ASKED]));
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toEqual(['Only the copies']);
  });

  it('closes when the person types something else instead', () => {
    const view = render(draw([START, ASKED]));
    view.rerender(draw([START, ASKED, said('typed', 'Leave the counts. Plot the arms.')]));
    expect(isOpen()).toBe(false);
  });

  it('stays closed when the person edits the answer: the edit is the new answer', () => {
    const edited = said('answer', 'Delete them');
    render(draw([START, ASKED, edited, row('next', 'assistant', text('Deleted.'))]));
    expect(isOpen()).toBe(false);
  });

  it('is open again when the chat was taken back to it', () => {
    const answer = said('answer', 'Only the copies');
    const view = render(draw([START, ASKED, answer]));
    expect(isOpen()).toBe(false);
    view.rerender(draw([START, ASKED]));
    expect(isOpen()).toBe(true);
  });

  it('leaves the private and key checks to the composer, and stays when those held the words', async () => {
    chat.parts.prompt.mockReturnValue(false);
    render(draw([START, ASKED]));
    choose('Only the copies');
    await act(async () => void fireEvent.click(send()));
    // Handed over as a message would be: the composer asks its questions about it.
    expect(chat.parts.prompt).toHaveBeenCalledExactlyOnceWith(
      'Only the copies',
      expect.anything(),
      'submit'
    );
    await waitFor(() => expect(send()).toBeEnabled());
    expect(screen.getByRole('radio', { name: 'Only the copies' })).toBeChecked();
  });

  it('can be answered once in each copy of a diverged chat', () => {
    const first = render(draw([START, ASKED, said('answer', 'Only the copies')]));
    expect(isOpen()).toBe(false);
    first.unmount();
    render(draw([START, ASKED]));
    expect(isOpen()).toBe(true);
  });

  it('leaves a message that did not go out to that message’s own Retry', () => {
    // The message is stored before the request fails, so the question stays answered.
    const failed = row('error', 'assistant', text('Ran into this error: Server error: offline.'));
    render(draw([START, ASKED, said('answer', 'Only the copies'), failed]));
    expect(isOpen()).toBe(false);
  });

  it('keeps two questions in one answer open until one is sent, then closes both', () => {
    const two = row(
      'asked',
      'assistant',
      text(
        '<a2ui>\nroot = Question("Delete the old counts?", ["Delete them", "Keep them"])\n</a2ui>\n\n' +
          'One more thing.\n\n' +
          '<a2ui>\nroot = Question("Remove the plots?", ["Remove them", "Keep the plots"])\n</a2ui>'
      )
    );
    const view = render(draw([START, two], { of: two }));
    expect(screen.getAllByRole('button', { name: 'Send' })).toHaveLength(2);
    view.rerender(draw([START, two, said('answer', 'Keep them')], { of: two }));
    expect(isOpen()).toBe(false);
  });

  it('closes when the turn was stopped', () => {
    render(draw([START, ASKED, row('stop', 'assistant', text(TURN_STOPPED_NOTICE))]));
    expect(isOpen()).toBe(false);
  });
});

describe('answering a prose form with model suggestions', () => {
  it.each([
    ['older', 'root = TextField("Cohort", "July")', 'Cohort: July'],
    [
      'mixed',
      'root = Column([cohort, plot])\ncohort = TextField("Cohort", "July")\nplot = Form("Plot settings", [{name:"size", label:"Size", type:"number", value:7}])',
      'Cohort: July\nSize: 7',
    ],
  ])('requires confirmation for suggestions in a %s surface', async (_, source, expected) => {
    const asked = row('settings', 'assistant', text(`<a2ui>\n${source}\n</a2ui>`));
    render(draw([START, asked], { of: asked }));
    expect(screen.getByDisplayValue('July')).toBeVisible();
    expect(send()).toBeDisabled();
    fireEvent.keyDown(screen.getByDisplayValue('July'), { key: 'Enter', ctrlKey: true });
    expect(chat.sent()).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Confirm suggested values' }));
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toEqual([expected]);
  });

  it.each([
    { type: 'text', value: 'July cohort' },
    { type: 'choice', value: 'Bars', options: ['Bars', 'Points'] },
    { type: 'number', value: 7 },
    { type: 'boolean', value: false },
  ])('does not send an untouched $type suggestion', async (suggestion) => {
    const asked = form({ name: 'setting', label: 'Setting', required: true, ...suggestion });
    render(draw([START, asked], { of: asked }));
    const settings = screen.getByRole('group', { name: 'Plot settings' });

    expect(send()).toBeDisabled();
    await act(async () => {
      fireEvent.click(send());
      fireEvent.keyDown(settings, { key: 'Enter', ctrlKey: true });
    });
    expect(chat.parts.prompt).not.toHaveBeenCalled();
  });

  it('lets the person explicitly accept the displayed suggestion', async () => {
    const asked = form({ name: 'run', label: 'Run name', type: 'text', value: 'July cohort' });
    render(draw([START, asked], { of: asked }));
    fireEvent.click(screen.getByRole('button', { name: 'Confirm suggested values' }));
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toEqual(['Run name: July cohort']);
  });

  it('sends the person’s replacement for a model suggestion', async () => {
    const asked = form({
      name: 'run',
      label: 'Run name',
      type: 'text',
      required: true,
      value: 'July cohort',
    });
    render(draw([START, asked], { of: asked }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Run name' }), {
      target: { value: 'August cohort' },
    });

    expect(send()).toBeEnabled();
    await act(async () => void fireEvent.click(send()));
    expect(chat.sent()).toEqual(['Run name: August cohort']);
  });
});

describe('where a view may ask', () => {
  const CALL = 'call';
  const view = {
    type: 'resource',
    annotations: { audience: ['user'] },
    resource: {
      uri: 'ui://biorouter/a2ui/8c00e805-3589-4e4e-9060-a4294fc2ea55',
      mimeType: MIME,
      text: JSON.stringify([
        {
          version: '1.0',
          createSurface: {
            surfaceId: '8c00e805-3589-4e4e-9060-a4294fc2ea55',
            catalogId: CATALOG_ID,
            components: [
              {
                id: 'root',
                component: 'Question',
                question: 'Delete the old counts?',
                options: ['Delete them', 'Only the copies'],
              },
            ],
          },
        },
      ]),
    },
  };
  const called = (name: string) =>
    row('tool', 'assistant', {
      type: 'toolRequest',
      id: CALL,
      toolCall: { status: 'success', value: { name, arguments: {} } },
    });
  const result = row('result', 'user', {
    type: 'toolResponse',
    id: CALL,
    toolResult: { status: 'success', value: { content: [view] } },
  });

  it('is an answer’s own text and what present_surface returned, with a live chat around it', () => {
    const tool = called('a2ui__present_surface');
    const drawn = render(draw([START, tool, result], { of: tool }));
    expect(isOpen()).toBe(true);
    drawn.rerender(draw([START, tool, result], { of: tool, live: false }));
    expect(isOpen()).toBe(false);
    expect(screen.getByText('Delete the old counts?')).toBeVisible();
  });

  it.each(['a2ui__render_figure', 'a2ui__render_dashboard'])(
    'is never a result of %s: its question is words alone',
    (name) => {
      const tool = called(name);
      render(draw([START, tool, result], { of: tool }));
      expect(screen.getByText('Delete the old counts?')).toBeVisible();
      expect(isOpen()).toBe(false);
      expect(screen.queryByRole('button', { name: 'Send' })).toBeNull();
    }
  );

  it('asks nothing in History or a shared chat, and nothing in the words of a person', () => {
    const { unmount } = render(draw([START, ASKED], { live: false }));
    expect(isOpen()).toBe(false);
    expect(screen.getByText('Delete the old counts?')).toBeVisible();
    unmount();
    const replayed = {
      ...ASKED,
      metadata: { ...ASKED.metadata, provenance: { kind: 'harness_replay' } },
    } as Message;
    render(draw([START, replayed], { of: replayed }));
    expect(isOpen()).toBe(false);
  });
});

describe('a stored chat', () => {
  it('opens its last question alone, and keeps the words of those before it', () => {
    const first = ask(
      'Which cohort?',
      '"The whole cohort of 2024", "Only those with a visit"',
      'q1'
    );
    const messages = [START, first, said('a1', 'The whole cohort of 2024'), ASKED];
    const earlier = render(draw(messages, { of: first }));
    expect(isOpen()).toBe(false);
    expect(screen.getByText('Which cohort?')).toBeVisible();
    earlier.unmount();
    render(draw(messages));
    expect(isOpen()).toBe(true);
  });
});
