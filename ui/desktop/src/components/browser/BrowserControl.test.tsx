import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BrowserControl } from './BrowserControl';
import type { BrowserStatus } from './browserApi';

const mocks = vi.hoisted(() => ({
  status: vi.fn(),
  allow: vi.fn(),
  stop: vi.fn(),
  NotApplicable: class BrowserNotApplicable extends Error {},
}));
vi.mock('./browserApi', () => ({
  browserStatus: mocks.status,
  allowBrowser: mocks.allow,
  stopBrowser: mocks.stop,
  BrowserNotApplicable: mocks.NotApplicable,
}));

const base: BrowserStatus = {
  enabled: true,
  available: true,
  session_id: 'chat-a',
  provider: 'public-provider',
  model: 'model-a',
  destination: 'https://provider.example/api',
  public_model: true,
  state: 'approval_required',
  requested: 'act',
  act: null,
  challenge_id: 'challenge-a',
  disclosure:
    'Let Biorouter open websites, click, type and submit forms in the Biorouter Browser, also in the pages you have open in this chat, using public-provider/model-a? Stop cannot undo changes already made.',
  activity_id: 'activity-a',
};

beforeEach(() => {
  vi.clearAllMocks();
  mocks.status.mockResolvedValue(base);
  mocks.allow.mockImplementation(async (_status: BrowserStatus, act: 'request' | 'chat') => ({
    ...base,
    state: 'active',
    requested: null,
    act,
  }));
  mocks.stop.mockResolvedValue({ ...base, state: 'stopped', requested: null });
});
afterEach(() => vi.useRealTimers());

describe('BrowserControl (BB-17, BB-18)', () => {
  it('asks to act with the full consent, the model and the destination', async () => {
    render(<BrowserControl sessionId="chat-a" />);
    expect(
      await screen.findByText('Biorouter Browser wants to open or act on websites')
    ).toBeInTheDocument();
    expect(screen.getByText(/using public-provider\/model-a/)).toBeInTheDocument();
    expect(screen.getByText('Data destination: https://provider.example/api')).toBeInTheDocument();
    // The consequence is part of the consent text, shown once and in full.
    expect(screen.getAllByText(/Stop cannot undo changes already made\./)).toHaveLength(1);
    // Acting is the one grant: nothing here asks to read.
    expect(screen.getAllByRole('button', { name: /allow/i })).toHaveLength(2);
    expect(screen.queryByRole('button', { name: /read/i })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Allow for this request' }));
    await waitFor(() => expect(mocks.allow).toHaveBeenCalledWith(base, 'request'));
    expect(await screen.findByText('· for this request')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Stop' })).toBeInTheDocument();
  });

  it('is answered from the keyboard, for the request, for the chat or not at all', async () => {
    const user = userEvent.setup();
    // The daemon answers the poll with what was decided, as it does.
    const decided = { current: base as BrowserStatus };
    mocks.status.mockImplementation(async () => decided.current);
    mocks.allow.mockImplementation(async (_status: BrowserStatus, act: 'request' | 'chat') => {
      decided.current = { ...base, state: 'active', requested: null, act };
      return decided.current;
    });

    const first = render(<BrowserControl sessionId="chat-a" />);
    await screen.findByRole('button', { name: 'Allow for this request' });
    const order: (string | null)[] = [];
    for (let step = 0; step < 4; step += 1) {
      await user.tab();
      order.push(
        document.activeElement?.getAttribute('aria-label') || document.activeElement!.textContent
      );
    }
    expect(order.slice(1)).toEqual(['Allow for this request', 'Allow for this chat', 'Cancel']);
    await user.tab({ shift: true });
    expect(screen.getByRole('button', { name: 'Allow for this chat' })).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(mocks.allow).toHaveBeenCalledWith(base, 'chat');
    expect(await screen.findByText('· for this chat')).toBeInTheDocument();
    first.unmount();

    decided.current = base;
    render(<BrowserControl sessionId="chat-a" />);
    (await screen.findByRole('button', { name: 'Cancel' })).focus();
    await user.keyboard(' ');
    expect(mocks.stop).toHaveBeenCalledWith('chat-a');
    expect(mocks.allow).toHaveBeenCalledTimes(1);
  });

  it('says under the active line, not inside it, that Stop did not work', async () => {
    mocks.status.mockResolvedValue({ ...base, state: 'active', act: 'request' });
    mocks.stop.mockRejectedValue(new Error('Biorouter could not stop the browser. Try again.'));
    render(<BrowserControl sessionId="chat-a" />);
    fireEvent.click(await screen.findByRole('button', { name: 'Stop' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Biorouter could not stop the browser. Try again.');
    // In the row with the status it squeezed the status to a letter a line.
    expect(screen.getByRole('status').parentElement).not.toContainElement(alert);
    expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  });

  it('says what went wrong and stays open when the answer does not reach the daemon', async () => {
    mocks.allow.mockRejectedValue(new Error('The request changed. Review it again.'));
    render(<BrowserControl sessionId="chat-a" />);
    fireEvent.click(await screen.findByRole('button', { name: 'Allow for this chat' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The request changed. Review it again.'
    );
    expect(screen.getByRole('button', { name: 'Allow for this request' })).toBeEnabled();
  });

  it('cancels and stops through the one revoke', async () => {
    render(<BrowserControl sessionId="chat-a" />);
    fireEvent.click(await screen.findByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(mocks.stop).toHaveBeenCalledWith('chat-a'));
  });

  it('keeps Stop in view while a grant is held', async () => {
    mocks.status.mockResolvedValue({ ...base, state: 'active', requested: null, act: 'request' });
    render(<BrowserControl sessionId="chat-a" />);
    expect(await screen.findByRole('status')).toHaveTextContent(
      'Biorouter Browser active · for this request'
    );
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
    await waitFor(() => expect(mocks.stop).toHaveBeenCalledWith('chat-a'));
  });

  it('shows nothing when idle, where no desktop hosts the browser, or in Chat mode', async () => {
    mocks.status.mockResolvedValue({ ...base, state: 'idle', requested: null, activity_id: null });
    const idle = render(<BrowserControl sessionId="chat-a" />);
    await waitFor(() => expect(mocks.status).toHaveBeenCalled());
    expect(idle.container).toBeEmptyDOMElement();
    idle.unmount();

    mocks.status.mockResolvedValue({ ...base, available: false });
    const serve = render(<BrowserControl sessionId="chat-a" />);
    await waitFor(() => expect(mocks.status).toHaveBeenCalled());
    expect(serve.container).toBeEmptyDOMElement();
    serve.unmount();

    mocks.status.mockRejectedValue(
      new mocks.NotApplicable('Chat mode does not run Biorouter Browser tools')
    );
    const chat = render(<BrowserControl sessionId="chat-a" />);
    await waitFor(() => expect(mocks.status).toHaveBeenCalled());
    expect(chat.container).toBeEmptyDOMElement();
  });
});
