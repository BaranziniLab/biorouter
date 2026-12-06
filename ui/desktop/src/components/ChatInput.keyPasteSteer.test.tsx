import React from 'react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

/**
 * Models PR 4, decision 8, on every way the composer sends while a turn runs.
 *
 * `ChatInput.keyPaste.test.tsx` holds a key-shaped message on Send while the chat is idle. The
 * same message could still leave by three other paths, which fix round 2 of PR 4 closed: the
 * steer chord (Cmd/Ctrl+Enter, the message reaches the model at once), the queue a send joins
 * while a turn runs (it is sent later with no composer in the way), and an edit to a message
 * already queued. These drive the REAL composer and the REAL queue, like
 * `ChatInput.steerShortcut.test.tsx`.
 */

vi.mock('./ConfigContext', () => ({
  useConfig: () => ({
    getProviders: vi.fn(async () => []),
    read: vi.fn(async () => null),
  }),
}));
vi.mock('./ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    getCurrentModelAndProvider: vi.fn(async () => ({ model: null, provider: null })),
    currentModel: null,
    currentProvider: null,
    currentModelSupportsVision: true,
    currentModelSupportedInputMimeTypes: null,
  }),
}));
vi.mock('../hooks/useDiverge', () => ({
  useDiverge: () => ({ diverge: vi.fn() }),
}));
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MentionPopover', () => {
  const MentionPopoverMock = React.forwardRef(() => null);
  MentionPopoverMock.displayName = 'MentionPopoverMock';
  return { default: MentionPopoverMock };
});
vi.mock('../api', () => ({
  getSession: vi.fn(async () => ({ data: null })),
  llamacppStatus: vi.fn(async () => ({ data: {} })),
  updateWorkingDir: vi.fn(async () => ({ data: {} })),
}));
vi.mock('../toasts', () => ({
  toastWarning: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
  toastSuccess: vi.fn(),
  toastLoading: vi.fn(),
}));

import ChatInput from './ChatInput';
import { ChatState } from '../types/chatState';
import { resetComposerQueuesForTests } from '../utils/composerQueues';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';
import { COMPOSER_COPY } from './composer/copy';

// Built, never literal: a repository scanner would flag a key-shaped literal.
const KEY_MESSAGE = `here is my key sk-ant-${'a'.repeat(30)}`;
const PLAIN_TEXT = 'summarise the second table too';

beforeEach(() => {
  vi.clearAllMocks();
  resetComposerQueuesForTests();
  resetComposerDraftsForTests();
  Object.assign(window, {
    appConfig: {
      get: (key: string) => (key === 'BIOROUTER_WORKING_DIR' ? '/tmp/workdir' : undefined),
    },
    electron: {
      directoryChooser: vi.fn(async () => ({ canceled: true, filePaths: [] })),
      addRecentDir: vi.fn(),
      logInfo: vi.fn(),
      getPathForFile: vi.fn(() => ''),
      on: vi.fn(),
      off: vi.fn(),
      readTempImageAsBase64: vi.fn(async () => ({ data: 'cGl4ZWxz', mimeType: 'image/png' })),
      deleteTempFile: vi.fn(),
    },
  });
});

const composer = () => screen.getByTestId('chat-input') as HTMLTextAreaElement;

/** How many messages the queue holds, collapsed or expanded (see the steer shortcut test). */
const queueLength = () => {
  const expander = screen.queryByRole('button', { name: /queued\. Expand queue\./i });
  if (expander) {
    return Number(/^(\d+) message/.exec(expander.getAttribute('aria-label') ?? '')?.[1] ?? 0);
  }
  return screen.queryAllByLabelText('Drag to reorder').length;
};

const pressSteerChord = () =>
  fireEvent.keyDown(composer(), { key: 'Enter', metaKey: true, ctrlKey: true });
const submit = () => fireEvent.submit(composer().closest('form')!);

function renderRunningTurn(onSteer: (text: string) => Promise<boolean>) {
  const handleSubmit = vi.fn();
  render(
    <ChatInput
      sessionId="session-key-steer"
      handleSubmit={handleSubmit}
      chatState={ChatState.Streaming}
      onStop={vi.fn()}
      onSteer={onSteer}
      initialValue=""
      setView={vi.fn()}
      totalTokens={0}
      accumulatedInputTokens={0}
      accumulatedOutputTokens={0}
      droppedFiles={[]}
      onFilesProcessed={vi.fn()}
      messagesLength={2}
      sessionCosts={undefined}
      toolCount={0}
    />
  );
  return handleSubmit;
}

describe('a key-shaped message while a turn runs', () => {
  it('is held on the steer chord, and Send anyway steers it as typed', async () => {
    const onSteer = vi.fn(async () => true);
    renderRunningTurn(onSteer);
    fireEvent.change(composer(), { target: { value: KEY_MESSAGE } });

    pressSteerChord();

    const notice = await screen.findByTestId('composer-key-paste-notice');
    expect(notice).toHaveTextContent('This looks like a key for Anthropic.');
    expect(onSteer).not.toHaveBeenCalled();
    expect(queueLength()).toBe(0);
    expect(composer().value).toBe(KEY_MESSAGE);

    fireEvent.click(screen.getByRole('button', { name: 'Send anyway' }));

    // Send anyway repeats the send it held: a steer stays a steer, never a queued message.
    await waitFor(() => expect(onSteer).toHaveBeenCalledWith(KEY_MESSAGE));
    expect(queueLength()).toBe(0);
  });

  it('is held before it joins the queue, and Send anyway queues it', async () => {
    const onSteer = vi.fn(async () => true);
    const handleSubmit = renderRunningTurn(onSteer);
    fireEvent.change(composer(), { target: { value: KEY_MESSAGE } });

    submit();

    expect(await screen.findByTestId('composer-key-paste-notice')).toBeInTheDocument();
    expect(queueLength()).toBe(0);
    expect(composer().value).toBe(KEY_MESSAGE);

    fireEvent.click(screen.getByRole('button', { name: 'Send anyway' }));

    await waitFor(() => expect(queueLength()).toBe(1));
    expect(onSteer).not.toHaveBeenCalled();
    expect(handleSubmit).not.toHaveBeenCalled();
  });

  it('queues and steers an ordinary message with no notice', async () => {
    const onSteer = vi.fn(async () => true);
    renderRunningTurn(onSteer);
    fireEvent.change(composer(), { target: { value: PLAIN_TEXT } });
    submit();
    await waitFor(() => expect(queueLength()).toBe(1));

    fireEvent.change(composer(), { target: { value: 'plot the residuals instead' } });
    pressSteerChord();
    await waitFor(() => expect(onSteer).toHaveBeenCalledWith('plot the residuals instead'));
    expect(screen.queryByTestId('composer-key-paste-notice')).not.toBeInTheDocument();
  });

  it('is held when an edit puts it into a queued message, and Save anyway saves it', async () => {
    const user = userEvent.setup();
    const onSteer = vi.fn(async () => true);
    renderRunningTurn(onSteer);
    fireEvent.change(composer(), { target: { value: PLAIN_TEXT } });
    submit();
    await waitFor(() => expect(queueLength()).toBe(1));

    await user.click(screen.getByRole('button', { name: /queued\. Expand queue\./i }));
    await user.click(screen.getByText(PLAIN_TEXT));
    fireEvent.change(screen.getByLabelText(COMPOSER_COPY.queue.fallbackLabel), {
      target: { value: KEY_MESSAGE },
    });
    await user.click(screen.getByRole('button', { name: COMPOSER_COPY.queue.save }));

    const notice = await screen.findByTestId('queue-edit-key-paste-notice');
    expect(notice).toHaveTextContent('This looks like a key for Anthropic.');
    // Still editing: the queued message keeps its old text until the person decides.
    expect(screen.getByLabelText(COMPOSER_COPY.queue.fallbackLabel)).toHaveValue(KEY_MESSAGE);
    expect(screen.queryByText(PLAIN_TEXT)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Save anyway' }));

    await waitFor(() =>
      expect(screen.queryByLabelText(COMPOSER_COPY.queue.fallbackLabel)).not.toBeInTheDocument()
    );
    expect(screen.getByText(KEY_MESSAGE)).toBeInTheDocument();
    expect(queueLength()).toBe(1);
  });

  it('saves an ordinary queued edit with no notice', async () => {
    const user = userEvent.setup();
    renderRunningTurn(vi.fn(async () => true));
    fireEvent.change(composer(), { target: { value: PLAIN_TEXT } });
    submit();
    await waitFor(() => expect(queueLength()).toBe(1));

    await user.click(screen.getByRole('button', { name: /queued\. Expand queue\./i }));
    await user.click(screen.getByText(PLAIN_TEXT));
    fireEvent.change(screen.getByLabelText(COMPOSER_COPY.queue.fallbackLabel), {
      target: { value: 'a different plain message' },
    });
    await user.click(screen.getByRole('button', { name: COMPOSER_COPY.queue.save }));

    expect(await screen.findByText('a different plain message')).toBeInTheDocument();
    expect(screen.queryByTestId('queue-edit-key-paste-notice')).not.toBeInTheDocument();
  });
});
