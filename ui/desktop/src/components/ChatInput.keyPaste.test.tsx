import React from 'react';
import { describe, expect, it, vi, beforeEach, type Mock } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

// Models PR 4, decision 8: a message holding something shaped like a provider key is held
// with a warning and a Send anyway, because a key sent as a message is saved in the chat and
// read by the model. The person decides; the composer never refuses outright.

vi.mock('../toasts', () => ({
  toastWarning: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
  toastInfo: vi.fn(),
  toastService: { error: vi.fn(), configure: vi.fn() },
}));
vi.mock('./ConfigContext', () => ({
  useConfig: () => ({
    getProviders: vi.fn(async () => []),
    read: vi.fn(async () => null),
  }),
}));
vi.mock('./ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    getCurrentModelAndProvider: vi.fn(async () => ({ model: 'gpt-5.5', provider: 'versa_azure' })),
    currentModel: 'gpt-5.5',
    currentProvider: 'versa_azure',
    modelConfigStatus: 'ready',
    currentModelSupportsVision: false,
    currentModelSupportedInputMimeTypes: null,
  }),
}));
vi.mock('../hooks/useDiverge', () => ({ useDiverge: () => ({ diverge: vi.fn() }) }));
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MessageQueue', () => ({ default: () => null, canSteerMessage: () => false }));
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

import ChatInput from './ChatInput';
import { ChatState } from '../types/chatState';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';

beforeEach(() => {
  vi.clearAllMocks();
  resetComposerDraftsForTests();
  Object.assign(window, {
    appConfig: { get: () => '/tmp/biorouter-workdir' },
    electron: {
      directoryChooser: vi.fn(),
      addRecentDir: vi.fn(),
      logInfo: vi.fn(),
      getPathForFile: vi.fn(() => ''),
      on: vi.fn(),
      off: vi.fn(),
      deleteTempFile: vi.fn(),
    },
  });
});

type SubmitFn = (event: React.FormEvent) => void | Promise<boolean | void>;

const renderComposer = () => {
  const handleSubmit = vi.fn<SubmitFn>(async () => true);
  render(
    <ChatInput
      sessionId="session-key"
      handleSubmit={handleSubmit}
      chatState={ChatState.Idle}
      onStop={vi.fn()}
      initialValue=""
      setView={vi.fn()}
      totalTokens={0}
      accumulatedInputTokens={0}
      accumulatedOutputTokens={0}
      droppedFiles={[]}
      onFilesProcessed={vi.fn()}
      messagesLength={0}
      toolCount={0}
      onWorkingDirChange={vi.fn()}
    />
  );
  return handleSubmit;
};

const composer = () => screen.getByTestId('chat-input') as HTMLTextAreaElement;
const typeProse = (value: string) =>
  fireEvent.change(composer(), {
    target: { value, selectionStart: value.length, selectionEnd: value.length },
  });
const submit = () => fireEvent.submit(composer().closest('form')!);
const submitted = (handleSubmit: Mock<SubmitFn>) => {
  const calls = handleSubmit.mock.calls;
  return (calls[calls.length - 1][0] as unknown as CustomEvent).detail.value as string;
};

// Built, never literal: a repository scanner would flag a key-shaped literal.
const KEY_MESSAGE = `here is my key sk-ant-${'a'.repeat(30)}`;

describe('a message holding a provider key shape', () => {
  it('is held with a warning that names the provider', async () => {
    const handleSubmit = renderComposer();
    typeProse(KEY_MESSAGE);
    submit();

    const notice = await screen.findByTestId('composer-key-paste-notice');
    expect(notice).toHaveTextContent('This looks like a key for Anthropic.');
    expect(handleSubmit).not.toHaveBeenCalled();
    expect(composer().value).toBe(KEY_MESSAGE);
  });

  it('is sent as typed after Send anyway', async () => {
    const handleSubmit = renderComposer();
    typeProse(KEY_MESSAGE);
    submit();
    fireEvent.click(await screen.findByRole('button', { name: 'Send anyway' }));

    await waitFor(() => expect(handleSubmit).toHaveBeenCalled());
    expect(submitted(handleSubmit)).toBe(KEY_MESSAGE);
  });

  it('asks again once the message changes, and the warning goes with the edit', async () => {
    const handleSubmit = renderComposer();
    typeProse(KEY_MESSAGE);
    submit();
    await screen.findByTestId('composer-key-paste-notice');

    typeProse(`${KEY_MESSAGE} please`);
    expect(screen.queryByTestId('composer-key-paste-notice')).not.toBeInTheDocument();
    submit();
    expect(await screen.findByTestId('composer-key-paste-notice')).toBeInTheDocument();
    expect(handleSubmit).not.toHaveBeenCalled();
  });

  it.each([
    ['Hugging Face', `download it with hf_${'a'.repeat(34)}`],
    ['GitHub', `push with ghp_${'a'.repeat(36)}`],
    ['GitHub', `push with github_pat_${'a'.repeat(22)}_${'b'.repeat(59)}`],
  ])('holds a typed %s token with a warning', async (provider, message) => {
    const handleSubmit = renderComposer();
    typeProse(message);
    submit();

    const notice = await screen.findByTestId('composer-key-paste-notice');
    expect(notice).toHaveTextContent(`This looks like a key for ${provider}.`);
    expect(handleSubmit).not.toHaveBeenCalled();
  });

  it('leaves an ordinary message alone', async () => {
    const handleSubmit = renderComposer();
    typeProse('set up Versa for me');
    submit();

    await waitFor(() => expect(handleSubmit).toHaveBeenCalled());
    expect(screen.queryByTestId('composer-key-paste-notice')).not.toBeInTheDocument();
  });
});
