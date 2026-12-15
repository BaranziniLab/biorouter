import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';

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
// The pickers and the footer are mocked by path; their insides are tested where they live.
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MentionPopover', async () => ({
  ...(await vi.importActual<typeof import('./MentionPopover')>('./MentionPopover')),
  default: () => null,
}));
vi.mock('../api', () => ({
  getSession: vi.fn(async () => ({ data: null })),
  llamacppStatus: vi.fn(async () => ({ data: {} })),
  updateWorkingDir: vi.fn(async () => ({ data: {} })),
}));

import ChatInput from './ChatInput';
import { askAboutFigure, useAnswerDraft } from '../a2ui/composerDraft';
import { useQuickLooks } from '../a2ui/figureLooks';
import { ChatState } from '../types/chatState';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';
import { resetComposerQueuesForTests } from '../utils/composerQueues';

beforeEach(() => {
  vi.clearAllMocks();
  resetComposerDraftsForTests();
  resetComposerQueuesForTests();
  Object.assign(window, {
    appConfig: { get: () => '/tmp/biorouter-workdir' },
    electron: { logInfo: vi.fn(), on: vi.fn(), off: vi.fn() },
  });
});

const group = () => screen.queryByRole('group', { name: 'About Yield' });
const chip = (name: string) => within(group()!).getByRole('button', { name });

it('opens on the figure with its chips above the field, and sends nothing', async () => {
  const asked = renderHook(() => useAnswerDraft('session-42', undefined, true)).result.current;
  const looks = renderHook(() => useQuickLooks('fig-1'));
  const send = vi.fn(async () => true);
  render(
    <ChatInput
      sessionId="session-42"
      answerEditor={asked.editor}
      handleSubmit={send}
      chatState={ChatState.Idle}
      onStop={vi.fn()}
      initialValue=""
      setView={vi.fn()}
      totalTokens={0}
      accumulatedInputTokens={0}
      accumulatedOutputTokens={0}
      droppedFiles={[]}
      onFilesProcessed={vi.fn()}
      messagesLength={2}
      toolCount={0}
      onWorkingDirChange={vi.fn()}
    />
  );
  const field = screen.getByTestId('chat-input') as HTMLTextAreaElement;
  const type = (value: string) =>
    fireEvent.change(field, {
      target: { value, selectionStart: value.length, selectionEnd: value.length },
    });
  type('First this.');
  expect(group()).toBeNull();

  act(() => {
    askAboutFigure(asked.prompt!, { id: 'fig-1', key: 'fig:x', title: 'Yield', looks: ['larger'] });
  });
  await waitFor(() => expect(group()).not.toBeNull());
  expect(field.value).toBe('First this.\n\nAbout “Yield”: ');
  expect(group()!.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

  fireEvent.click(chip('Larger text'));
  expect(looks.result.current).toEqual(['larger']);
  expect(chip('Larger text')).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(chip('Explain it'));
  await waitFor(() => expect(field.value).toContain('Explain what this figure shows'));
  expect(field).toHaveFocus();
  expect(screen.queryByRole('button', { name: 'Explain it' })).toBeNull();

  type('Something else.');
  expect(group()).toBeNull();
  expect(send).not.toHaveBeenCalled();
});
