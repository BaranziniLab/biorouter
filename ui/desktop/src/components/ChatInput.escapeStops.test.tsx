/**
 * Escape stops the running answer, unless something nearer wants the key: one case for each.
 *
 * The composer is the real one, in the frame `BaseChat` draws, beside the real thing that is nearer
 * wherever jsdom can open it. `shortcuts/useStopKey.ts` holds the rules.
 */
import React from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ getProviders: vi.fn(async () => []), read: vi.fn(async () => null) }),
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
vi.mock('../hooks/useDiverge', () => ({ useDiverge: () => ({ diverge: vi.fn() }) }));
vi.mock('./bottom_menu/toolsLists', () => ({
  useToolsLists: () => ({ shown: null, clearQueries: () => {} }),
  ToolsListPanel: () => null,
}));
vi.mock('./bottom_menu/ModelEffortChip', () => ({ ModelEffortChip: () => null }));
vi.mock('./bottom_menu/ComposerFooter', () => ({ ComposerFooter: () => null }));
vi.mock('./MentionPopover', () => {
  const MentionPopoverMock = React.forwardRef<unknown, { isOpen: boolean }>(({ isOpen }, ref) => {
    React.useImperativeHandle(ref, () => ({ getDisplayFiles: () => [], selectFile: () => {} }));
    return isOpen ? <div data-testid="mentions" /> : null;
  });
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
import { resetComposerQueuesForTests } from '../utils/composerQueues';
import { resetComposerDraftsForTests } from '../utils/composerDrafts';
import AnnotationOverlay from './artifacts/AnnotationOverlay';
import { useTabDragReorder } from './chatGroups/useTabDragReorder';
import type { CaptureOptions } from './dictation/capture';
import type { StreamRequest } from './dictation/dictationApi';
import { resetDictationSessionForTests } from './dictation/dictationSession';
import { resetDictationStoreForTests } from './dictation/dictationStore';
import {
  FakeCapture,
  FakeStream,
  fakeStatusApi,
  secureMediaPage,
  speechStatus,
} from './dictation/dictationTestKit';
import { resetPrivateDraftsForTests } from './dictation/privateDraft';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from './ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from './ui/dropdown-menu';
import { FilterInput } from './ui/filter-input';
import { Popover, PopoverContent, PopoverTrigger } from './ui/popover';
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/Tooltip';

let captures: FakeCapture[] = [];

const onPlatform = (platform: string) => Object.assign(window.electron, { platform });

beforeEach(() => {
  resetComposerQueuesForTests();
  captures = [];
  secureMediaPage();
  resetDictationStoreForTests(fakeStatusApi(() => speechStatus()).api);
  resetDictationSessionForTests({
    startCapture: (options: CaptureOptions) => {
      const capture = new FakeCapture(options);
      captures.push(capture);
      return Promise.resolve(capture);
    },
    createStream: (request: StreamRequest) => new FakeStream(request),
  });
  Object.assign(window, {
    appConfig: { get: () => '/tmp/workdir' },
    electron: {
      platform: 'darwin',
      directoryChooser: vi.fn(),
      addRecentDir: vi.fn(),
      logInfo: vi.fn(),
      on: vi.fn(),
      off: vi.fn(),
      deleteTempFile: vi.fn(),
    },
  });
});

afterEach(() => {
  cleanup();
  resetDictationSessionForTests();
  resetDictationStoreForTests();
  resetPrivateDraftsForTests();
  resetComposerDraftsForTests();
});

/** One pane as `BaseChat` draws it: the transcript, the composer, and what a case adds to each. */
function renderChat({
  transcript,
  beside,
  chatState = ChatState.Streaming,
  inert = false,
}: {
  transcript?: React.ReactNode;
  beside?: React.ReactNode;
  chatState?: ChatState;
  inert?: boolean;
} = {}) {
  const onStop = vi.fn(async () => true);
  render(
    <>
      {beside}
      <div data-preview-area="column" inert={inert}>
        <div data-preview-transcript="" tabIndex={-1}>
          <p>The answer so far.</p>
          <button>Copy</button>
          {transcript}
        </div>
        <ChatInput
          sessionId="chat-1"
          handleSubmit={vi.fn(async () => true)}
          chatState={chatState}
          onStop={onStop}
          initialValue=""
          setView={vi.fn()}
          totalTokens={0}
          accumulatedInputTokens={0}
          accumulatedOutputTokens={0}
          droppedFiles={[]}
          onFilesProcessed={vi.fn()}
          messagesLength={1}
          toolCount={0}
        />
      </div>
    </>
  );
  return onStop;
}

const field = () => screen.getByTestId('chat-input') as HTMLTextAreaElement;

/** Lets what a press set in motion finish, the listener's own turn included. */
const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 5)));

const press = async (init: globalThis.KeyboardEventInit = { key: 'Escape', code: 'Escape' }) => {
  fireEvent.keyDown(document.activeElement ?? document.body, init);
  await settle();
};

const focus = (element: HTMLElement) => act(() => element.focus());

describe('Escape with an answer running', () => {
  it('stops it from the message box, and the draft stays', async () => {
    const onStop = renderChat();
    fireEvent.change(field(), { target: { value: 'and then the second table' } });
    focus(field());
    await press();
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(field()).toHaveValue('and then the second table');
  });

  it('stops it from the transcript', async () => {
    const onStop = renderChat();
    focus(screen.getByRole('button', { name: 'Copy' }));
    await press();
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('stops it after a click on the words of the answer, which leaves focus on the page', async () => {
    const onStop = renderChat();
    fireEvent.pointerDown(screen.getByText('The answer so far.'));
    act(() => (document.activeElement as HTMLElement | null)?.blur());
    expect(document.activeElement).toBe(document.body);
    await press();
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('counts a held key once', async () => {
    const onStop = renderChat();
    focus(field());
    await press();
    await press({ key: 'Escape', code: 'Escape', repeat: true });
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('has ⌘. as well on a Mac, and nowhere else', async () => {
    const onStop = renderChat();
    focus(field());
    await press({ key: '.', code: 'Period', metaKey: true });
    expect(onStop).toHaveBeenCalledTimes(1);
    onPlatform('win32');
    await press({ key: '.', code: 'Period', ctrlKey: true });
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('does nothing when no answer is running', async () => {
    const onStop = renderChat({ chatState: ChatState.Idle });
    focus(field());
    await press();
    expect(onStop).not.toHaveBeenCalled();
  });

  it('does nothing in a pane that is hidden', async () => {
    const onStop = renderChat({ inert: true });
    focus(field());
    await press();
    expect(onStop).not.toHaveBeenCalled();
  });

  it('does nothing from outside the pane', async () => {
    const onStop = renderChat({ beside: <button>Somewhere else</button> });
    focus(screen.getByRole('button', { name: 'Somewhere else' }));
    await press();
    expect(onStop).not.toHaveBeenCalled();
  });
});

/** A popover that stays open while the person is back in the message box. */
const Tools = () => (
  <Popover defaultOpen>
    <PopoverTrigger>Tools</PopoverTrigger>
    <PopoverContent onFocusOutside={(event) => event.preventDefault()}>Extensions</PopoverContent>
  </Popover>
);

describe('a tooltip is not nearer', () => {
  it('hides and the answer stops, on one press', async () => {
    const user = userEvent.setup();
    const onStop = renderChat();
    focus(field());
    await user.hover(screen.getByRole('button', { name: 'Stop response' }));
    expect(await screen.findByRole('tooltip')).toHaveTextContent('Stop · Esc');
    await press();
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('gives way to a popover that is open beside it', async () => {
    const onStop = renderChat({
      beside: (
        <>
          <Tooltip open>
            <TooltipTrigger>Context</TooltipTrigger>
            <TooltipContent>Half full</TooltipContent>
          </Tooltip>
          <Tools />
        </>
      ),
    });
    focus(field());
    await press();
    expect(onStop).not.toHaveBeenCalled();
  });
});

/** The second press, with the nearer thing out of the way. */
const thenStops = async (onStop: ReturnType<typeof vi.fn>) => {
  expect(onStop).not.toHaveBeenCalled();
  focus(field());
  await press();
  expect(onStop).toHaveBeenCalledTimes(1);
};

describe('Escape goes first to what is nearer', () => {
  it('an input method that is composing', async () => {
    const onStop = renderChat();
    focus(field());
    fireEvent.compositionStart(field());
    await press();
    expect(onStop).not.toHaveBeenCalled();
    await press({ key: 'Escape', code: 'Escape', isComposing: true });
    fireEvent.compositionEnd(field());
    await thenStops(onStop);
  });

  it('an open menu', async () => {
    const onStop = renderChat({
      transcript: (
        <DropdownMenu defaultOpen>
          <DropdownMenuTrigger asChild>
            <Button>More</Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent>
            <DropdownMenuItem>Copy</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ),
    });
    await press();
    expect(screen.queryByRole('menu')).toBeNull();
    await thenStops(onStop);
  });

  it('an open popover', async () => {
    const onStop = renderChat({ beside: <Tools /> });
    focus(field());
    expect(screen.getByRole('dialog')).toHaveTextContent('Extensions');
    await press();
    expect(screen.queryByRole('dialog')).toBeNull();
    await thenStops(onStop);
  });

  it('a card that only shows something, even when it stays', async () => {
    const onStop = renderChat({ beside: <div role="dialog" aria-label="Context" /> });
    focus(field());
    await press();
    expect(onStop).not.toHaveBeenCalled();
  });

  it('an open dialog', async () => {
    const onStop = renderChat({
      beside: (
        <Dialog defaultOpen>
          <DialogContent>
            <DialogTitle>Delete this chat?</DialogTitle>
            <DialogDescription>It cannot be undone.</DialogDescription>
          </DialogContent>
        </Dialog>
      ),
    });
    await press();
    expect(screen.queryByRole('dialog')).toBeNull();
    await thenStops(onStop);
  });

  it('the list of mentions and commands', async () => {
    const onStop = renderChat();
    focus(field());
    fireEvent.change(field(), { target: { value: '@', selectionStart: 1 } });
    expect(await screen.findByTestId('mentions')).toBeInTheDocument();
    await press();
    expect(screen.queryByTestId('mentions')).toBeNull();
    await thenStops(onStop);
  });

  it('a recording', async () => {
    const onStop = renderChat();
    fireEvent.pointerDown(screen.getByTestId('dictation-button'), { button: 0 });
    await settle();
    act(() => captures[0].live());
    act(() => captures[0].speak(1));
    focus(field());
    await press();
    await thenStops(onStop);
  });

  it('an area being selected for the chat', async () => {
    Element.prototype.setPointerCapture = vi.fn();
    function Selecting() {
      const [selecting, setSelecting] = React.useState(true);
      return selecting ? (
        <AnnotationOverlay onSelect={vi.fn()} onCancel={() => setSelecting(false)} />
      ) : null;
    }
    const onStop = renderChat({ beside: <Selecting /> });
    focus(field());
    await press();
    expect(screen.queryByTestId('annotation-overlay')).toBeNull();
    await thenStops(onStop);
  });

  it('a tab being dragged', async () => {
    Object.assign(document, { elementFromPoint: () => null });
    function Tab() {
      const { beginDrag, draggedTabId } = useTabDragReorder({ onReorder: vi.fn() });
      return (
        <div className="br-tab" data-dragged={draggedTabId ?? ''}>
          <button
            data-testid="tab"
            onPointerDown={(event) => beginDrag(event, 'tab-1', 'Second table', 'grp-1')}
          />
        </div>
      );
    }
    const onStop = renderChat({ beside: <Tab /> });
    focus(field());
    fireEvent.pointerDown(screen.getByTestId('tab'), { button: 0, pointerId: 1, clientX: 10 });
    fireEvent.pointerMove(window, { pointerId: 1, clientX: 80, clientY: 0 });
    expect(document.querySelector('[data-dragged="tab-1"]')).not.toBeNull();
    await press();
    expect(document.querySelector('[data-dragged="tab-1"]')).toBeNull();
    await thenStops(onStop);
  });

  it('the find bar, its buttons included', async () => {
    const onStop = renderChat({
      transcript: (
        <div data-search-ui="">
          <input aria-label="Find" />
          <button>Next match</button>
        </div>
      ),
    });
    for (const inBar of [screen.getByLabelText('Find'), screen.getByText('Next match')]) {
      focus(inBar);
      await press();
    }
    await thenStops(onStop);
  });

  it('a filter', async () => {
    const onStop = renderChat({
      transcript: <FilterInput label="Filter rows" value="" onValueChange={vi.fn()} />,
    });
    focus(screen.getByLabelText('Filter rows'));
    await press();
    await thenStops(onStop);
  });

  it('a name being edited', async () => {
    const onStop = renderChat({ transcript: <input aria-label="Chat name" /> });
    focus(screen.getByLabelText('Chat name'));
    await press();
    await thenStops(onStop);
  });

  it('a message being edited, its buttons included', async () => {
    const onStop = renderChat({
      transcript: (
        <div data-message-editor="">
          <textarea aria-label="Edit message" />
          <button>Save</button>
        </div>
      ),
    });
    for (const inEditor of [screen.getByLabelText('Edit message'), screen.getByText('Save')]) {
      focus(inEditor);
      await press();
    }
    await thenStops(onStop);
  });

  it('a question about a figure', async () => {
    const onStop = renderChat({
      transcript: (
        <div data-a2ui-editor="">
          <button>Ask</button>
        </div>
      ),
    });
    focus(screen.getByText('Ask'));
    await press();
    await thenStops(onStop);
  });

  it('the side panel and the conversations, which are not in the pane', async () => {
    const onStop = renderChat({
      beside: (
        <>
          <aside>
            <div role="tree" aria-label="Files" tabIndex={0} />
          </aside>
          <nav>
            <button>Yesterday</button>
          </nav>
        </>
      ),
    });
    for (const outside of [screen.getByRole('tree'), screen.getByText('Yesterday')]) {
      focus(outside);
      await press();
    }
    await thenStops(onStop);
  });

  it('the terminal', async () => {
    const onStop = renderChat({
      transcript: (
        <section data-testid="in-app-terminal-dock">
          <textarea aria-label="Terminal" />
        </section>
      ),
    });
    focus(screen.getByLabelText('Terminal'));
    await press();
    await thenStops(onStop);
  });
});
