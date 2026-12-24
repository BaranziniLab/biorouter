import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CATALOG_ID, type Component } from '../a2ui/protocol';
import { testAskPane } from '../test/askPane';
import { BROWSER_SURFACE_MARKER } from '../utils/surface';
import { toastWarning } from '../toasts';
import ElicitationRequest from './ElicitationRequest';

vi.mock('../toasts', () => ({ toastWarning: vi.fn() }));

type Request = Parameters<typeof ElicitationRequest>[0]['request'];

/** What another server asks: a JSON Schema, and the extension's name. */
const form: Request = {
  actionType: 'elicitation',
  id: 'request-7',
  message: 'Choose a display.',
  server: 'github',
  requested_schema: {
    type: 'object',
    properties: {
      name: { type: 'string', title: 'Label', minLength: 2 },
      axis: {
        type: 'string',
        title: 'Axis',
        oneOf: [
          { const: 'a', title: 'Horizontal' },
          { const: 'b', title: 'Vertical' },
        ],
      },
      legend: { type: 'boolean', title: 'Show legend' },
      size: { type: 'integer', title: 'Size', minimum: 1, maximum: 5 },
    },
    required: ['name'],
  },
};

/** What `present_surface` asks: the schema for a terminal, and the view that was drawn. */
const own = (...components: Component[]): Request => ({
  actionType: 'elicitation',
  id: 'request-8',
  message: 'Which patients next?',
  requested_schema: {
    type: 'object',
    properties: { next: { type: 'string', title: 'Which patients next?' } },
  },
  surface: [
    {
      version: '1.0',
      createSurface: { surfaceId: 'wait', catalogId: CATALOG_ID, components },
    },
  ] as unknown as Request['surface'],
});
const stages = own({
  id: 'root',
  component: 'Question',
  question: 'Delete the old counts?',
  options: ['Delete them', 'Only the copies'],
});

const button = (name: string | RegExp) => screen.getByRole('button', { name });
let chat = testAskPane();

beforeEach(() => {
  chat = testAskPane();
  vi.mocked(toastWarning).mockClear();
});
afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  vi.restoreAllMocks();
});

describe('a question of another extension, while its call waits', () => {
  it('draws no box for a password, says why, and can be skipped', async () => {
    const user = userEvent.setup();
    const login: Request = {
      ...form,
      message: 'Sign in to the archive.',
      requested_schema: {
        type: 'object',
        properties: { password: { type: 'string', title: 'Password', format: 'password' } },
        required: ['password'],
      },
    };
    render(chat.inChat(<ElicitationRequest request={login} />, 'waiting'));
    expect(screen.getByRole('group', { name: 'Sign in to the archive.' })).toBeVisible();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Send' })).toBeNull();
    expect(screen.getByText(/^Not asked here: Password\./)).toBeVisible();
    await user.click(button('Skip'));
    await waitFor(() =>
      expect(chat.parts.answerWaiting).toHaveBeenCalledExactlyOnceWith('request-7', null)
    );
  });

  it('says who asks, and returns the typed values to that call alone', async () => {
    const user = userEvent.setup();
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    expect(screen.getByRole('group', { name: 'Choose a display.' })).toBeVisible();
    // Exactly as written: the `github` key once read "Asked by the Github extension".
    expect(screen.getByText('Asked by the GitHub extension')).toBeVisible();
    expect(button('Send')).toBeDisabled();
    await user.type(screen.getByRole('textbox', { name: 'Label' }), 'Example');
    await user.click(screen.getByRole('radio', { name: 'Vertical' }));
    await user.click(screen.getByRole('checkbox', { name: 'Show legend' }));
    const size = screen.getByRole('slider', { name: /Size/ });
    fireEvent.keyDown(size, { key: 'Home' });
    fireEvent.keyDown(size, { key: 'ArrowRight' });
    fireEvent.keyDown(size, { key: 'ArrowRight' });
    await user.click(button('Send'));
    await waitFor(() =>
      expect(chat.parts.answerWaiting).toHaveBeenCalledExactlyOnceWith('request-7', {
        name: 'Example',
        axis: 'b',
        legend: true,
        size: 3,
      })
    );
    expect(chat.parts.steer).not.toHaveBeenCalled();
    expect(chat.parts.prompt).not.toHaveBeenCalled();
  });

  it('never offers its answers as buttons that send at once', () => {
    render(
      chat.inChat(
        <ElicitationRequest
          request={{
            ...form,
            requested_schema: {
              type: 'object',
              properties: { go: { type: 'string', title: 'Go on?', enum: ['Yes', 'No'] } },
              required: ['go'],
            },
          }}
        />,
        'waiting'
      )
    );
    expect(screen.queryByRole('button', { name: 'Yes' })).toBeNull();
    expect(screen.getByRole('radio', { name: 'Yes' })).not.toBeChecked();
  });

  it('is passed with Skip, which answers with nothing', async () => {
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    fireEvent.click(button('Skip'));
    await waitFor(() =>
      expect(chat.parts.answerWaiting).toHaveBeenCalledExactlyOnceWith('request-7', null)
    );
  });

  it('keeps what was filled in when the answer did not arrive, and says why', async () => {
    chat.parts.answerWaiting.mockRejectedValueOnce({
      error: 'Verified human authority is required to answer this request',
    });
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    const label = screen.getByRole('textbox', { name: 'Label' });
    fireEvent.change(label, { target: { value: 'Example' } });
    fireEvent.click(button('Send'));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/^Biorouter did not get the answer\. /);
    expect(alert).toHaveTextContent('Verified human authority is required');
    expect(alert).not.toHaveTextContent('[object Object]');
    // Said once, beside the form, and not again in a toast.
    expect(toastWarning).not.toHaveBeenCalled();
    expect(label).toHaveValue('Example');
    expect(button('Send')).toBeEnabled();
    fireEvent.click(button('Send'));
    await waitFor(() => expect(chat.parts.answerWaiting).toHaveBeenCalledTimes(2));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('says once, beside the question, when a Skip did not arrive', async () => {
    chat.parts.answerWaiting.mockRejectedValueOnce(new Error('The chat is not running'));
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    fireEvent.click(button('Skip'));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Biorouter did not get the answer. The chat is not running'
    );
    expect(toastWarning).not.toHaveBeenCalled();
    expect(button('Skip')).toBeEnabled();
  });

  it('says in one plain sentence that the background service restarted, and keeps the question', async () => {
    // What the desktop's proxy answers once the service it was talking to is gone.
    const restarted = {
      error: "Biorouter's background service restarted.",
      message: "Biorouter's background service restarted.",
      code: 'daemon_restarted',
    };
    chat.parts.answerWaiting.mockRejectedValueOnce(restarted);
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    fireEvent.click(screen.getByRole('radio', { name: 'Delete them' }));
    fireEvent.click(button('Send'));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toBe(
      'Biorouter did not get the answer because its background service restarted.'
    );
    expect(alert.textContent).not.toMatch(/=|code|daemon_/);
    expect(toastWarning).not.toHaveBeenCalled();
    // The question and its choices stay, to be sent again.
    expect(screen.getByRole('group', { name: 'Delete the old counts?' })).toBeVisible();
    expect(screen.getByRole('radio', { name: 'Delete them' })).toBeChecked();
    expect(screen.getByRole('radio', { name: 'Only the copies' })).toBeEnabled();
    expect(button('Send')).toBeEnabled();
  });

  it.for([
    {
      what: 'an unreachable service',
      failure: { error: 'x', message: 'x', code: 'daemon_unavailable' },
    },
    { what: 'a request that never left', failure: new TypeError('Failed to fetch') },
  ])('says plainly that $what could not be reached', async ({ failure }) => {
    chat.parts.answerWaiting.mockRejectedValueOnce(failure);
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    fireEvent.click(button('Skip'));
    expect((await screen.findByRole('alert')).textContent).toBe(
      'Biorouter did not get the answer because it could not reach its background service.'
    );
  });

  it('says a refusal’s own words once, without the names of its fields', async () => {
    chat.parts.answerWaiting.mockRejectedValueOnce({
      error: 'The question was already answered.',
      message: 'The question was already answered.',
      code: 'conflict',
    });
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    fireEvent.click(button('Skip'));
    expect((await screen.findByRole('alert')).textContent).toBe(
      'Biorouter did not get the answer. The question was already answered.'
    );
  });

  it('closes once its call is over: nobody else can take its answer', () => {
    const { rerender } = render(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    for (const state of ['soon', 'open', 'closed'] as const) {
      rerender(chat.inChat(<ElicitationRequest request={form} />, state));
      expect(screen.queryByRole('button')).toBeNull();
      expect(screen.queryByRole('textbox')).toBeNull();
      expect(screen.getByText('Choose a display.')).toBeVisible();
    }
    rerender(chat.inChat(<ElicitationRequest request={form} skipped />, 'closed'));
    expect(screen.getByText('Skipped')).toBeVisible();
  });
});

describe('a question of Biorouter’s own, while its call waits', () => {
  it('is the same block as in an answer, with its words sent under the part’s own name', async () => {
    render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    expect(screen.getByRole('group', { name: 'Delete the old counts?' })).toBeVisible();
    expect(screen.queryByText(/^Asked by/)).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: 'Only the copies' }));
    fireEvent.click(button('Send'));
    await waitFor(() =>
      expect(chat.parts.answerWaiting).toHaveBeenCalledExactlyOnceWith('request-8', {
        root: 'Only the copies',
      })
    );
    expect(chat.parts.prompt).not.toHaveBeenCalled();
  });

  const elsewhere = async (words: string) => {
    const user = userEvent.setup();
    await user.click(screen.getByRole('radio', { name: 'Something else' }));
    await user.type(await screen.findByRole('textbox', { name: 'Something else' }), words);
    await user.click(button('Send'));
  };

  it('sends other words to the running turn, and only then ends the wait without an answer', async () => {
    render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    await elsewhere('Ask me after the backup');
    await waitFor(() =>
      expect(chat.parts.answerWaiting).toHaveBeenCalledExactlyOnceWith('request-8', null)
    );
    expect(chat.parts.steer).toHaveBeenCalledExactlyOnceWith('Ask me after the backup');
    expect(chat.parts.steer.mock.invocationCallOrder[0]).toBeLessThan(
      chat.parts.answerWaiting.mock.invocationCallOrder[0]
    );
  });

  it('is left as it was when the turn does not take the words', async () => {
    chat.parts.steer.mockResolvedValueOnce(false);
    render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    await elsewhere('Ask me after the backup');
    expect(chat.parts.steer).toHaveBeenCalledOnce();
    expect(chat.parts.answerWaiting).not.toHaveBeenCalled();
    expect(screen.getByRole('textbox', { name: 'Something else' })).toHaveValue(
      'Ask me after the backup'
    );
    await waitFor(() => expect(button('Send')).toBeEnabled());
  });

  it('hands the words to the composer when the agent went on in that moment', async () => {
    chat.parts.answerWaiting.mockResolvedValueOnce('gone');
    render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    fireEvent.click(screen.getByRole('radio', { name: 'Only the copies' }));
    fireEvent.click(button('Send'));
    await waitFor(() =>
      expect(chat.parts.draft).toHaveBeenCalledExactlyOnceWith('Only the copies')
    );
  });

  it('can be answered as a message once the agent stopped waiting, with what was filled in', async () => {
    const { rerender } = render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    fireEvent.click(screen.getByRole('radio', { name: 'Only the copies' }));
    rerender(chat.inChat(<ElicitationRequest request={stages} />, 'soon'));
    expect(button('Send')).toBeDisabled();
    expect(screen.getByText('Ready when the reply ends')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Skip' })).toBeNull();
    rerender(chat.inChat(<ElicitationRequest request={stages} />, 'open'));
    fireEvent.click(button('Send'));
    await waitFor(() => expect(chat.sent()).toEqual(['Only the copies']));
    expect(chat.parts.answerWaiting).not.toHaveBeenCalled();
  });

  it('draws the whole view that asked, and moves nothing but the question', () => {
    render(
      chat.inChat(
        <ElicitationRequest
          request={own(
            { id: 'root', component: 'Column', children: ['words', 'ask'] },
            { id: 'words', component: 'Text', text: 'Two folders hold the same counts.' },
            { id: 'ask', component: 'Question', question: 'Which one stays?', options: ['A', 'B'] }
          )}
        />,
        'waiting'
      )
    );
    expect(screen.getByText('Two folders hold the same counts.')).toBeVisible();
    expect(screen.getByRole('group', { name: 'Which one stays?' })).toBeVisible();
  });

  it('is read from its schema when the view cannot be drawn', () => {
    const broken = { ...stages, surface: [{ version: '9' }] } as unknown as Request;
    render(chat.inChat(<ElicitationRequest request={broken} />, 'waiting'));
    expect(screen.getAllByText('Which patients next?').length).toBeGreaterThan(0);
    expect(screen.getByRole('textbox')).toBeEnabled();
  });
});

describe('where a wait cannot be ended', () => {
  it('waits for the reply in a served page, and is sent there as a message', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const { rerender } = render(chat.inChat(<ElicitationRequest request={stages} />, 'waiting'));
    fireEvent.click(screen.getByRole('radio', { name: 'Delete them' }));
    expect(button('Send')).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Skip' })).toBeNull();
    rerender(chat.inChat(<ElicitationRequest request={stages} />, 'open'));
    await act(async () => void fireEvent.click(button('Send')));
    expect(chat.sent()).toEqual(['Delete them']);

    rerender(chat.inChat(<ElicitationRequest request={form} />, 'waiting'));
    expect(screen.queryByRole('button')).toBeNull();
    expect(chat.parts.answerWaiting).not.toHaveBeenCalled();
  });

  it('is words alone in History, in a shared chat and in a tab that is only read', () => {
    for (const request of [stages, form]) {
      const { unmount, container } = render(<ElicitationRequest request={request} />);
      expect(screen.queryByRole('button')).toBeNull();
      expect(screen.queryByRole('radio')).toBeNull();
      expect(container.querySelector('[data-state="closed"]')).toBeVisible();
      unmount();
    }
  });
});
